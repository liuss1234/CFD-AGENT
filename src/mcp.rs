//! 外部 MCP 服务器（stdio / JSON-RPC 2.0）
//!
//! 每个启用的服务器启动一个子进程，握手后拉取 tools/list，
//! 工具名统一暴露为 `mcp__{server}__{tool}`，模型可直接调用。

use crate::config::McpServer;
use crate::llm::ToolDef;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::Duration;

/// 单次请求等待上限（秒）；求解型工具可能较慢
const REQUEST_TIMEOUT_SECS: u64 = 60;
/// MCP 协议版本（客户端声明）
const PROTOCOL_VERSION: &str = "2024-11-05";

/// 自动登记本机 QFLUX 自带的 MCP 服务端（<QFLUX根目录>\qflux-mcp\qflux-mcp.exe）
///
/// 找不到组件、或已在配置里登记过时返回 None；成功则返回服务器名。
pub fn autodetect(cfg: &mut crate::config::Config) -> Option<String> {
    let root = cfg.qflux.root.trim();
    if root.is_empty() {
        return None;
    }
    let exe = std::path::Path::new(root)
        .join("qflux-mcp")
        .join("qflux-mcp.exe");
    if !exe.is_file() {
        return None;
    }
    let path = exe.to_string_lossy().to_string();
    // 已登记过：路径失效（换了安装目录）时更新，否则不重复添加
    if let Some(s) = cfg.mcp_servers.iter_mut().find(|s| s.name == "qflux-mcp") {
        if !std::path::Path::new(s.command.trim()).is_file() {
            s.command = path;
            s.enabled = true;
            return Some("qflux-mcp".into());
        }
        return None;
    }
    if cfg.mcp_servers.iter().any(|s| s.command.trim() == path) {
        return None;
    }
    cfg.mcp_servers.push(McpServer {
        name: "qflux-mcp".into(),
        command: path,
        args: Vec::new(),
        env: Vec::new(),
        enabled: true,
    });
    Some("qflux-mcp".into())
}

// ---------------------------------------------------------------------------
// 单个 MCP 服务器客户端
// ---------------------------------------------------------------------------
struct McpClient {
    /// 服务器标识
    name: String,
    child: Child,
    stdin: Mutex<ChildStdin>,
    rx: Mutex<Receiver<Value>>,
    next_id: AtomicU64,
    /// 暴露给模型的工具定义（名字已加前缀）
    defs: Vec<ToolDef>,
    /// 对应的原始工具名
    origin: Vec<String>,
}

impl McpClient {
    fn start(srv: &McpServer) -> Result<Self> {
        let name = srv.name.trim().to_string();
        if name.is_empty() {
            bail!("MCP 服务器名称为空");
        }
        let command = srv.command.trim();
        if command.is_empty() {
            bail!("MCP 服务器 {name} 未配置启动命令");
        }

        let mut cmd = Command::new(command);
        cmd.args(&srv.args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for pair in &srv.env {
            if let Some((k, v)) = pair.split_once('=') {
                if !k.trim().is_empty() {
                    cmd.env(k.trim(), v.trim());
                }
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("无法启动 MCP 服务器 {name}（命令：{command}）"))?;
        let stdin = child.stdin.take().context("MCP 进程无 stdin")?;
        let stdout = child.stdout.take().context("MCP 进程无 stdout")?;
        // stderr 单独读取并丢弃，避免管道写满阻塞子进程
        if let Some(err) = child.stderr.take() {
            std::thread::spawn(move || {
                let reader = BufReader::new(err);
                for _line in reader.lines() {}
            });
        }

        let (tx, rx): (Sender<Value>, Receiver<Value>) = mpsc::channel();
        std::thread::spawn(move || read_stdout(stdout, tx));

        let client = Self {
            name: name.clone(),
            child,
            stdin: Mutex::new(stdin),
            rx: Mutex::new(rx),
            next_id: AtomicU64::new(1),
            defs: Vec::new(),
            origin: Vec::new(),
        };

        // 握手：initialize → notifications/initialized → tools/list
        client.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "qflux-agent", "version": env!("CARGO_PKG_VERSION")}
            }),
            20,
        )?;
        client.notify("notifications/initialized", json!({}))?;
        let tools = client.request("tools/list", json!({}), 20)?;
        Ok(client.with_tools(tools))
    }

    /// 解析 tools/list 结果，生成带前缀的工具定义
    fn with_tools(mut self, result: Value) -> Self {
        let Some(list) = result.get("tools").and_then(|t| t.as_array()) else {
            return self;
        };
        for t in list {
            let Some(origin) = t.get("name").and_then(|n| n.as_str()) else {
                continue;
            };
            let desc = t
                .get("description")
                .and_then(|d| d.as_str())
                .unwrap_or("")
                .to_string();
            let params = t
                .get("inputSchema")
                .cloned()
                .unwrap_or_else(|| json!({"type": "object", "properties": {}}));
            self.defs.push(ToolDef {
                name: format!("mcp__{}__{}", sanitize(&self.name), sanitize(origin)),
                description: format!("[MCP:{}] {}", self.name, desc),
                parameters: params,
            });
            self.origin.push(origin.to_string());
        }
        self
    }

    fn send(&self, msg: &Value) -> Result<()> {
        let text = serde_json::to_string(msg)?;
        let mut stdin = self.stdin.lock().map_err(|_| anyhow::anyhow!("stdin 锁失败"))?;
        stdin
            .write_all(text.as_bytes())
            .and_then(|_| stdin.write_all(b"\n"))
            .and_then(|_| stdin.flush())
            .with_context(|| format!("向 MCP 服务器 {} 写入失败", self.name))?;
        Ok(())
    }

    fn notify(&self, method: &str, params: Value) -> Result<()> {
        self.send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// 发送请求并等待同 id 的响应
    fn request(&self, method: &str, params: Value, timeout_secs: u64) -> Result<Value> {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;

        let deadline = std::time::Instant::now() + Duration::from_secs(timeout_secs.max(1));
        let rx = self.rx.lock().map_err(|_| anyhow::anyhow!("stdout 锁失败"))?;
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                bail!("MCP 服务器 {} 响应超时（{method}）", self.name);
            }
            match rx.recv_timeout(left) {
                Ok(v) => {
                    if v.get("id").and_then(|x| x.as_u64()) != Some(id) {
                        continue; // 通知或其他请求的响应，忽略
                    }
                    if let Some(err) = v.get("error") {
                        let msg = err
                            .get("message")
                            .and_then(|m| m.as_str())
                            .unwrap_or("")
                            .to_string();
                        bail!(
                            "MCP 服务器 {} 返回错误（{method}）：{}",
                            self.name,
                            if msg.is_empty() { err.to_string() } else { msg }
                        );
                    }
                    return Ok(v.get("result").cloned().unwrap_or_else(|| json!({})));
                }
                Err(RecvTimeoutError::Timeout) => {
                    bail!("MCP 服务器 {} 响应超时（{method}）", self.name);
                }
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("MCP 服务器 {} 已退出（{method}）", self.name);
                }
            }
        }
    }

    /// 调用工具（full 为加前缀后的名字）
    fn call(&self, full: &str, args_json: &str) -> Result<String> {
        let idx = self
            .defs
            .iter()
            .position(|d| d.name == full)
            .with_context(|| format!("MCP 工具不存在：{full}"))?;
        let origin = self.origin[idx].clone();
        let arguments: Value = if args_json.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(args_json).unwrap_or_else(|_| json!({}))
        };
        let result = self.request(
            "tools/call",
            json!({"name": origin, "arguments": arguments}),
            REQUEST_TIMEOUT_SECS,
        )?;

        let text = mcp_content_text(&result);
        let is_error = result
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if is_error {
            return Ok(format!("MCP 工具 {} 报告执行失败：\n{text}", origin));
        }
        Ok(if text.trim().is_empty() {
            format!("MCP 工具 {origin} 已完成（无文本输出）")
        } else {
            text
        })
    }
}

impl Drop for McpClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn read_stdout(stdout: std::process::ChildStdout, tx: Sender<Value>) {
    let reader = BufReader::new(stdout);
    for line in reader.lines() {
        let Ok(line) = line else { break };
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(line) {
            if tx.send(v).is_err() {
                break;
            }
        }
    }
}

/// 提取 tools/call 结果中的文本（content 数组）
fn mcp_content_text(result: &Value) -> String {
    let mut out = String::new();
    if let Some(items) = result.get("content").and_then(|c| c.as_array()) {
        for item in items {
            match item.get("type").and_then(|t| t.as_str()) {
                Some("text") => {
                    if let Some(t) = item.get("text").and_then(|x| x.as_str()) {
                        if !out.is_empty() {
                            out.push('\n');
                        }
                        out.push_str(t);
                    }
                }
                Some(other) => {
                    if !out.is_empty() {
                        out.push('\n');
                    }
                    out.push_str(&format!("[{other} 内容]"));
                }
                None => {}
            }
        }
    }
    if out.trim().is_empty() {
        out = result.to_string();
    }
    out
}

/// 工具名合法化（OpenAI Function Calling 允许字母数字/下划线/短横线）
fn sanitize(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
            out.push(c);
        } else {
            out.push('_');
        }
    }
    if out.is_empty() {
        "mcp".into()
    } else {
        out
    }
}

// ---------------------------------------------------------------------------
// 注册表
// ---------------------------------------------------------------------------
/// 所有启用 MCP 服务器的聚合
pub struct McpRegistry {
    clients: Vec<McpClient>,
}

impl Default for McpRegistry {
    fn default() -> Self {
        Self {
            clients: Vec::new(),
        }
    }
}

impl McpRegistry {
    /// 按配置启动所有启用服务器；失败的服务器以提示信息返回
    pub fn new(servers: &[McpServer]) -> (Self, Vec<String>) {
        let mut clients = Vec::new();
        let mut notes = Vec::new();
        for srv in servers {
            if !srv.enabled {
                continue;
            }
            if srv.command.trim().is_empty() {
                notes.push(format!("MCP「{}」未配置启动命令，已跳过", srv.name));
                continue;
            }
            match McpClient::start(srv) {
                Ok(c) => {
                    let n = c.defs.len();
                    notes.push(format!("MCP「{}」已连接，工具 {n} 个", c.name));
                    clients.push(c);
                }
                Err(e) => notes.push(format!("MCP「{}」连接失败：{e:#}", srv.name)),
            }
        }
        (Self { clients }, notes)
    }

    /// 供 LLM 的工具定义
    pub fn defs(&self) -> Vec<ToolDef> {
        self.clients.iter().flat_map(|c| c.defs.clone()).collect()
    }

    /// 工具总数（状态栏展示用）
    #[allow(dead_code)]
    pub fn tool_count(&self) -> usize {
        self.clients.iter().map(|c| c.defs.len()).sum()
    }

    /// 按全名调用工具
    pub fn call(&self, full: &str, args_json: &str) -> Result<String> {
        for c in &self.clients {
            if c.defs.iter().any(|d| d.name == full) {
                return c.call(full, args_json);
            }
        }
        bail!("没有 MCP 服务器提供工具：{full}")
    }
}
