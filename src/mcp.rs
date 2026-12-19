//! 外部 MCP 服务器（stdio / JSON-RPC 2.0）
//!
//! 每个启用的服务器启动一个子进程，握手后拉取 tools/list，
//! 工具名统一暴露为 `mcp__{server}__{tool}`，模型可直接调用。

mod catalog;

use crate::config::McpServer;
use crate::llm::ToolDef;
use anyhow::{bail, Context, Result};
use base64::Engine;
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::Duration;

/// 单次请求等待上限（秒）；求解型工具可能较慢
const REQUEST_TIMEOUT_SECS: u64 = 60;
/// 不限时请求在用户取消后的宽限期（秒）：发出取消通知后仍需收尾，不能无限占住通道
const CANCEL_GRACE_SECS: u64 = 30;
/// MCP 协议版本（客户端声明）
const PROTOCOL_VERSION: &str = "2024-11-05";

/// 判断错误是否属于「等待响应超时」。
/// 宿主长时间计算或排队时会出现该错误，调用方据此改为继续等待，而不是判定失败。
pub fn is_timeout_error(error: &anyhow::Error) -> bool {
    format!("{error:#}").contains("响应超时")
}

#[cfg(test)]
#[path = "mcp_control_tests.rs"]
mod control_tests;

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
        if s.command.trim() != path || !std::path::Path::new(s.command.trim()).is_file() {
            s.command = path;
            // 保留用户显式关闭的状态，只同步安装根目录对应的组件路径。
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
    // 仅对真实本地 QFLUX 侧车启用声明校验，不干预其他 MCP 服务。
    catalog_root: Option<PathBuf>,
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

        let catalog_root = if name == "qflux-mcp" && Path::new(command).file_name().is_some_and(|v| v.eq_ignore_ascii_case("qflux-mcp.exe")) {
            Path::new(command).parent().and_then(Path::parent).map(Path::to_owned)
        } else { None };
        let client = Self {
            catalog_root,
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
        let mut stdin = self
            .stdin
            .lock()
            .map_err(|_| anyhow::anyhow!("stdin 锁失败"))?;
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
        self.request_controlled(method, params, timeout_secs, None)
    }

    /// 请求取消后仍等原调用返回，防止外部服务尚在执行时启动相冲突的新操作。
    fn request_controlled(
        &self,
        method: &str,
        params: Value,
        timeout_secs: u64,
        cancel: Option<&AtomicBool>,
    ) -> Result<Value> {
        if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
            bail!("操作已取消，未向 MCP 发送新请求（{method}）");
        }
        let mut cancellation_sent = false;
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.send(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))?;

        // timeout_secs == 0 表示不限时（求解可能持续很久），仅由用户取消结束；
        // 取消后仍给出宽限期收尾，避免通道被永久占住。
        let deadline = if timeout_secs == 0 {
            None
        } else {
            Some(std::time::Instant::now() + Duration::from_secs(timeout_secs))
        };
        let mut cancel_deadline: Option<std::time::Instant> = None;
        let rx = self
            .rx
            .lock()
            .map_err(|_| anyhow::anyhow!("stdout 锁失败"))?;
        loop {
            if !cancellation_sent && cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                self.send(&json!({"jsonrpc":"2.0","method":"notifications/cancelled",
                    "params":{"requestId":id,"reason":"用户要求中断并插入新指令"}}))?;
                cancellation_sent = true;
                if deadline.is_none() {
                    cancel_deadline =
                        Some(std::time::Instant::now() + Duration::from_secs(CANCEL_GRACE_SECS));
                }
            }
            let now = std::time::Instant::now();
            let effective_deadline = deadline.or(cancel_deadline);
            if effective_deadline.is_some_and(|deadline| now >= deadline) {
                bail!("MCP 服务器 {} 响应超时（{method}）", self.name);
            }
            // 不限时等待时以 100 毫秒为步长空转，便于及时响应取消标记
            let wait = effective_deadline
                .map(|deadline| deadline.saturating_duration_since(now))
                .unwrap_or(Duration::from_secs(3600));
            match rx.recv_timeout(wait.min(Duration::from_millis(100))) {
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
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => {
                    bail!("MCP 服务器 {} 已退出（{method}）", self.name);
                }
            }
        }
    }

    /// 调用工具（full 为加前缀后的名字）
    fn call_with_assets(
        &self,
        full: &str,
        args_json: &str,
        directory: Option<&Path>,
        cancel: Option<&AtomicBool>,
    ) -> Result<(String, Vec<PathBuf>)> {
        self.call_with_assets_timeout(full, args_json, directory, cancel, REQUEST_TIMEOUT_SECS)
    }

    /// 状态轮询使用短超时，避免每次轮询都叠加默认一分钟等待。
    fn call_with_assets_timeout(
        &self,
        full: &str,
        args_json: &str,
        directory: Option<&Path>,
        cancel: Option<&AtomicBool>,
        timeout_secs: u64,
    ) -> Result<(String, Vec<PathBuf>)> {
        let idx = self
            .defs
            .iter()
            .position(|d| d.name == full)
            .with_context(|| format!("MCP 工具不存在：{full}"))?;
        let origin = self.origin[idx].clone();
        let mut arguments: Value = if args_json.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(args_json).unwrap_or_else(|_| json!({}))
        };
        if let Some(root) = &self.catalog_root {
            if origin == "get_qflux_skill" && catalog::is_index(&arguments) {
                let reply = self.request_controlled(
                    "tools/call", json!({"name":"list_qfx_api_modules","arguments":{}}), timeout_secs, cancel,
                )?;
                if reply["isError"] == true { bail!("MCP 查询实际模块失败，请检查侧车连接"); }
                let modules = match reply.get("structuredContent").filter(|v| !v.is_null()) {
                    Some(v) => v.clone(),
                    None => serde_json::from_str(&mcp_content_text(&reply, None).0)
                        .context("模块清单格式未知，请更新侧车后重试")?,
                };
                return Ok((catalog::for_agent(root, &modules, &arguments)?.to_string(), Vec::new()));
            }
            if matches!(origin.as_str(), "search_qfx_api" | "get_qfx_api_symbol" | "read_qfx_api_declaration" | "read_qfx_api_stub") {
                if let Some(name) = arguments["module"].as_str().filter(|s| matches!(*s, "qxcmd" | "qxapp" | "qxmod") || s.starts_with("qxmod.")) {
                    arguments["module"] = json!(format!("qfxPyApi.{name}"));
                }
            }
        }
        let result = self.request_controlled(
            "tools/call",
            json!({"name": origin, "arguments": arguments}),
            timeout_secs,
            cancel,
        )?;

        let (text, images) = mcp_content_text(&result, directory);
        let is_error = result
            .get("isError")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if is_error {
            bail!("MCP 工具 {} 报告执行失败：\n{text}", origin);
        }
        Ok((
            if text.trim().is_empty() {
                format!("MCP 工具 {origin} 已完成（无文本输出）")
            } else {
                text
            },
            images,
        ))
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
fn mcp_content_text(result: &Value, directory: Option<&Path>) -> (String, Vec<PathBuf>) {
    let mut out = String::new();
    let mut images = Vec::new();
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
                Some("image") if directory.is_some() && images.len() < 8 => {
                    match save_mcp_image(item, directory.unwrap()) {
                        Ok(path) => {
                            out.push_str(&format!("\n![MCP 结果图片](<{}>)", path.display()));
                            images.push(path);
                        }
                        Err(error) => out.push_str(&format!("\n图片保存失败：{error}")),
                    }
                }
                Some("resource_link") => {
                    if let Some(uri) = item.get("uri").and_then(Value::as_str) {
                        let name = item
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("结果文件");
                        out.push_str(&format!("\n[{name}](<{uri}>)"));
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
    (out, images)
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
                    notes.push(if c.name == "qflux-mcp" {
                        format!("QFLUX MCP 通道已连接，工具 {n} 个；宿主尚未核验，首次控制时检查")
                    } else { format!("MCP「{}」已连接，工具 {n} 个", c.name) });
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
    #[allow(dead_code)]
    pub fn call(&self, full: &str, args_json: &str) -> Result<String> {
        self.call_with_assets(full, args_json, None)
            .map(|(text, _)| text)
    }

    /// 宿主状态查询最多等待两秒，支持当前任务取消；不启动任何宿主。
    pub fn call_status(&self, full: &str, args_json: &str, cancel: &AtomicBool) -> Result<String> {
        for client in &self.clients {
            if client.defs.iter().any(|definition| definition.name == full) {
                return client.call_with_assets_timeout(full, args_json, None, Some(cancel), 2)
                    .map(|(text, _)| text);
            }
        }
        bail!("没有 MCP 服务器提供工具：{full}")
    }

    /// 长时操作（如宿主拉起）使用默认请求超时，不做两秒状态短询。
    pub fn call_long(&self, full: &str, args_json: &str, cancel: &AtomicBool) -> Result<String> {
        for client in &self.clients {
            if client.defs.iter().any(|definition| definition.name == full) {
                return client.call_with_assets_timeout(full, args_json, None, Some(cancel), REQUEST_TIMEOUT_SECS)
                    .map(|(text, _)| text);
            }
        }
        bail!("没有 MCP 服务器提供工具：{full}")
    }

    /// 判断指定全名工具是否已由任一已连接服务器提供。
    pub fn has_tool(&self, full: &str) -> bool {
        self.clients.iter().any(|c| c.defs.iter().any(|d| d.name == full))
    }

    /// 带显式超时的受控调用：求解排队或 GUI 长时间忙碌时，
    /// 控制类工具需要比默认一分钟更长的窗口，避免误报失败。
    pub fn call_controlled_timeout(
        &self,
        full: &str,
        args_json: &str,
        directory: Option<&Path>,
        cancel: Option<&AtomicBool>,
        timeout_secs: u64,
    ) -> Result<(String, Vec<PathBuf>)> {
        for client in &self.clients {
            if client.defs.iter().any(|definition| definition.name == full) {
                return client.call_with_assets_timeout(full, args_json, directory, cancel, timeout_secs);
            }
        }
        bail!("没有 MCP 服务器提供工具：{full}")
    }

    /// 重新连接指定 MCP 服务器：旧客户端随移除被结束（Drop 会终止子进程），
    /// 再按当前配置重新握手。用于运行期恢复工具缺失的连接
    /// （例如 QFLUX 安装目录变更后 qflux-mcp.exe 旧路径失效）。
    /// 配置中找不到该服务器或重连失败时返回 None；成功返回新工具数。
    pub fn reconnect(&mut self, name: &str, servers: &[McpServer]) -> Option<usize> {
        let srv = servers.iter().find(|s| s.name == name && s.enabled)?;
        self.clients.retain(|c| c.name != name);
        let client = McpClient::start(srv).ok()?;
        let count = client.defs.len();
        self.clients.push(client);
        Some(count)
    }

    /// 原生截图以图片文件交给 UI，不再丢弃为“image 内容”占位符。
    #[allow(dead_code)]
    pub fn call_with_assets(
        &self,
        full: &str,
        args_json: &str,
        directory: Option<&Path>,
    ) -> Result<(String, Vec<PathBuf>)> {
        self.call_with_assets_controlled(full, args_json, directory, None)
    }

    pub fn call_with_assets_controlled(
        &self,
        full: &str,
        args_json: &str,
        directory: Option<&Path>,
        cancel: Option<&AtomicBool>,
    ) -> Result<(String, Vec<PathBuf>)> {
        for client in &self.clients {
            if client.defs.iter().any(|definition| definition.name == full) {
                return client.call_with_assets(full, args_json, directory, cancel);
            }
        }
        bail!("没有 MCP 服务器提供工具：{full}")
    }
}

/// 将标准 MCP 图片内容落盘，只接受受支持 MIME、限制大小且不覆盖已有文件。
fn save_mcp_image(item: &Value, directory: &Path) -> Result<PathBuf> {
    const MAX_BASE64: usize = 28 * 1024 * 1024;
    static IMAGE_SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let extension = match item.get("mimeType").and_then(Value::as_str) {
        Some("image/png") => "png",
        Some("image/jpeg") => "jpg",
        Some("image/webp") => "webp",
        Some("image/gif") => "gif",
        Some("image/bmp") => "bmp",
        _ => bail!("不支持的图片类型"),
    };
    let data = item
        .get("data")
        .and_then(Value::as_str)
        .context("图片缺少 base64 数据")?;
    if data.len() > MAX_BASE64 {
        bail!("MCP 图片超过预览大小限制");
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(data)
        .context("图片 base64 数据无效")?;
    std::fs::create_dir_all(directory)?;
    let name = format!(
        "mcp-{}-{}.{extension}",
        chrono::Local::now().format("%Y%m%d-%H%M%S%.3f"),
        IMAGE_SEQUENCE.fetch_add(1, Ordering::Relaxed)
    );
    let path = directory.join(name);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&path)?;
    file.write_all(&data)?;
    Ok(path)
}

#[cfg(test)]
mod image_tests {
    use super::*;
    #[test]
    fn mcp_images_become_real_files_and_markdown_links() {
        let directory =
            std::env::temp_dir().join(format!("agent-mcp-image-{}", std::process::id()));
        let bytes = include_bytes!("../assets/user.png");
        let result = json!({"content":[{"type":"text","text":"截图完成"},{"type":"image","mimeType":"image/png","data":base64::engine::general_purpose::STANDARD.encode(bytes)}]});
        let (text, files) = mcp_content_text(&result, Some(&directory));
        assert_eq!(files.len(), 1);
        assert!(text.contains("![MCP 结果图片]"));
        assert_eq!(std::fs::read(&files[0]).unwrap(), bytes);
        std::fs::remove_file(&files[0]).unwrap();
        std::fs::remove_dir(directory).unwrap();
    }
    #[test]
    fn invalid_mcp_image_is_reported_without_losing_text() {
        let result = json!({"content":[{"type":"text","text":"保留说明"},{"type":"image","mimeType":"image/png","data":"invalid!!"}]});
        let (text, files) = mcp_content_text(&result, Some(&std::env::temp_dir()));
        assert!(text.contains("保留说明") && text.contains("图片保存失败"));
        assert!(files.is_empty());
    }
}
