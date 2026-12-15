//! ui profile 的替身：OpenAI 兼容 Mock LLM，以及 `--fake-mcp` 假宿主。
//!
//! 两者都只服务测试桩，不进入正常启动路径：
//! - Mock LLM 在进程内监听 127.0.0.1 随机端口，按固定脚本回放文本或一次工具调用；
//! - 假宿主是独立进程（`--fake-mcp`），由 App 的 MCP 客户端按普通 MCP 服务拉起。

use std::io::{BufRead, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;

use serde_json::{json, Value};

/// 回放场景：text 只出文本；tool 先发一次假宿主工具调用，再收尾。
static SCENARIO: Mutex<String> = Mutex::new(String::new());
static BASE: Mutex<String> = Mutex::new(String::new());

pub fn set_scenario(name: &str) {
    *SCENARIO.lock().unwrap() = name.to_string();
}

pub fn scenario() -> String {
    let s = SCENARIO.lock().unwrap().clone();
    if s.is_empty() {
        "text".to_string()
    } else {
        s
    }
}

/// 启动 Mock LLM，返回可写入 `llm.base_url` 的地址（含 /v1）。
pub fn start_llm() -> Result<String, String> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| format!("绑定 Mock LLM 失败：{e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    let base = format!("http://127.0.0.1:{}/v1", addr.port());
    *BASE.lock().unwrap() = base.clone();
    std::thread::Builder::new()
        .name("harness-mock-llm".into())
        .spawn(move || {
            // 显式 accept 循环：Windows 偶发 WSAEWOULDBLOCK(10035)/中断时重试，
            // 不让单个异常连接终止整个 Mock 服务。
            loop {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = handle_http(stream);
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) || error.raw_os_error() == Some(10035) =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(20)),
                }
            }
        })
        .map_err(|e| format!("启动 Mock LLM 线程失败：{e}"))?;
    Ok(base)
}

fn handle_http(mut stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(std::time::Duration::from_secs(15)))?;
    let mut reader = std::io::BufReader::new(stream.try_clone()?);
    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let mut content_length = 0usize;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            break;
        }
        if line == "\r\n" || line == "\n" {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body)?;
    }
    let path = request_line.split_whitespace().nth(1).unwrap_or("/").to_string();
    if path.ends_with("/models") {
        let payload = json!({"data": [{"id": "harness", "object": "model"}]}).to_string();
        return respond(&mut stream, &payload, "application/json");
    }
    let request: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let user_text = request
        .get("messages")
        .and_then(|m| m.as_array())
        .map(|list| {
            list.iter()
                .rev()
                .filter_map(|m| {
                    (m.get("role").and_then(|r| r.as_str()) == Some("user"))
                        .then(|| m.get("content").map(|c| c.to_string()).unwrap_or_default())
                })
                .next()
                .unwrap_or_default()
        })
        .unwrap_or_default();

    let mut sse = String::new();
    let mode = scenario();
    // tool 场景：先要求调用假宿主的 run_qfx_python，验证工具卡片与阶段流转。
    // 只有首轮（还没有工具结果）才发工具调用，避免无限循环。
    let has_tool_result = request
        .get("messages")
        .and_then(|m| m.as_array())
        .map(|list| list.iter().any(|m| m.get("role").and_then(|r| r.as_str()) == Some("tool")))
        .unwrap_or(false);
    if mode == "tool" && !has_tool_result {
        let call = json!({"choices": [{"index": 0, "delta": {"tool_calls": [{
            "index": 0,
            "id": "call_harness_1",
            "type": "function",
            "function": {"name": "mcp__qflux-mcp__run_qfx_python", "arguments": "{\"code\":\"print('harness')\"}"}
        }]}}]});
        sse.push_str(&format!("data: {call}\n\n"));
    } else if user_text.contains("slow") {
        std::thread::sleep(std::time::Duration::from_millis(800));
        sse.push_str("data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"slow-done\"}}]}\n\n");
    } else {
        let text = "测试桩回放：已收到指令。";
        for piece in [text] {
            let chunk = json!({"choices": [{"index": 0, "delta": {"content": piece}}]});
            sse.push_str(&format!("data: {chunk}\n\n"));
        }
    }
    sse.push_str("data: {\"usage\":{\"prompt_tokens\":12,\"completion_tokens\":6}}\n\n");
    sse.push_str("data: [DONE]\n\n");
    respond(&mut stream, &sse, "text/event-stream")
}

fn respond(stream: &mut TcpStream, body: &str, content_type: &str) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body.as_bytes())?;
    stream.flush()
}

/// `--fake-mcp`：以 stdio MCP 服务身份提供与真实宿主同名的少量工具。
/// 退出码：0 表示 stdin 正常关闭。
pub fn serve_fake_mcp() -> i32 {
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    let stdout = std::io::stdout();
    while let Some(Ok(line)) = lines.next() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "qflux-mcp", "version": "harness"}
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": fake_tools()})),
            "tools/call" => {
                let name = msg
                    .pointer("/params/name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let args = msg.pointer("/params/arguments").cloned().unwrap_or(json!({}));
                Ok(json!({
                    "content": [{"type": "text", "text": fake_call(&name, &args).to_string()}],
                    "isError": false
                }))
            }
            _ => Err(format!("不支持的方法 {method}")),
        };
        let payload = match result {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(message) => json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": -32601, "message": message}
            }),
        };
        let mut lock = stdout.lock();
        let _ = serde_json::to_writer(&mut lock, &payload);
        let _ = lock.write_all(b"\n");
        let _ = lock.flush();
    }
    0
}

pub(super) fn fake_tools() -> Vec<Value> {
    vec![
        json!({
            "name": "run_qfx_python",
            "description": "假宿主：执行 QFLUX GUI 内 Python（测试桩固定返回）",
            "inputSchema": {"type": "object", "properties": {"code": {"type": "string"}}}
        }),
        json!({
            "name": "get_case_info",
            "description": "假宿主：返回当前案例摘要（测试桩固定数据）",
            "inputSchema": {"type": "object", "properties": {}}
        }),
        json!({
            "name": "run_solver",
            "description": "假宿主：启动求解（测试桩固定返回）",
            "inputSchema": {"type": "object", "properties": {}}
        }),
        json!({
            "name": "get_solver_status",
            "description": "假宿主：查询求解状态（测试桩固定返回）",
            "inputSchema": {"type": "object", "properties": {}}
        }),
    ]
}

fn fake_call(name: &str, args: &Value) -> Value {
    match name {
        "run_qfx_python" => {
            let code = args.get("code").and_then(|v| v.as_str()).unwrap_or("");
            json!({"ok": true, "stdout": "harness-ok", "echo_chars": code.chars().count()})
        }
        "get_case_info" => json!({
            "ok": true,
            "case": "harness-case",
            "regions": [{"name": "fluidRegion-1", "zoneIds": [0, 2, 3, 1]}],
            "zones": [
                {"id": 0, "name": "in", "cells": 276355},
                {"id": 2, "name": "rotor", "cells": 1656170},
                {"id": 3, "name": "stator", "cells": 1115665},
                {"id": 1, "name": "out", "cells": 163069}
            ]
        }),
        "run_solver" => json!({"ok": true, "task": "harness-task-1", "state": "Running"}),
        "get_solver_status" => json!({"ok": true, "task": "harness-task-1", "state": "Finished", "iterations": 120}),
        other => json!({"ok": false, "error": format!("假宿主没有工具 {other}")}),
    }
}
