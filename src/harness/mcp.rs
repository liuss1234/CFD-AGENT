//! stdio MCP 服务端（JSON-RPC 2.0，换行分隔）。
//!
//! 只做三件事：握手、列出 8 个 harness 工具、把调用转给 UI 线程并回执。
//! 任何日志都写 stderr，stdout 专供协议使用。

use std::io::{BufRead, Write};
use std::time::Duration;

use serde_json::{json, Value};

use super::submit;

const TIMEOUT: Duration = Duration::from_secs(20);

/// 在后台线程启动 stdio 服务；stdin 关闭时线程自行退出，不影响窗口。
pub fn spawn() {
    std::thread::Builder::new()
        .name("harness-mcp".into())
        .spawn(run)
        .expect("启动 harness MCP 线程失败");
}

fn run() {
    let stdin = std::io::stdin();
    let mut lines = stdin.lock().lines();
    while let Some(Ok(line)) = lines.next() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            write_json(&json!({
                "jsonrpc": "2.0",
                "id": Value::Null,
                "error": {"code": -32700, "message": "JSON 解析失败"}
            }));
            continue;
        };
        // 通知类消息没有 id，不回包。
        let Some(id) = msg.get("id").cloned() else {
            continue;
        };
        let method = msg.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let result = match method {
            "initialize" => Ok(json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {
                    "name": "qflux-harness",
                    "version": env!("CARGO_PKG_VERSION")
                }
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tool_defs()})),
            "tools/call" => call_tool(msg.get("params").cloned().unwrap_or(Value::Null)),
            other => Err((-32601, format!("不支持的方法 {other}"))),
        };
        match result {
            Ok(result) => write_json(&json!({"jsonrpc": "2.0", "id": id, "result": result})),
            Err((code, message)) => write_json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "error": {"code": code, "message": message}
            })),
        }
    }
}

fn call_tool(params: Value) -> Result<Value, (i64, String)> {
    let name = params
        .get("name")
        .and_then(|v| v.as_str())
        .ok_or((-32602, "缺少工具名".to_string()))?
        .to_string();
    let args = params.get("arguments").cloned().unwrap_or(json!({}));
    let rx = submit(&name, args);
    match rx.recv_timeout(TIMEOUT) {
        Ok(Ok(value)) => Ok(json!({
            "content": [{"type": "text", "text": value.to_string()}],
            "isError": false
        })),
        Ok(Err(message)) => Ok(json!({
            "content": [{"type": "text", "text": message}],
            "isError": true
        })),
        Err(_) => Ok(json!({
            "content": [{"type": "text", "text": format!("UI 线程 {TIMEOUT:?} 内未回执；窗口可能已关闭或卡住")}],
            "isError": true
        })),
    }
}

fn write_json(value: &Value) {
    let mut out = std::io::stdout().lock();
    let _ = serde_json::to_writer(&mut out, value);
    let _ = out.write_all(b"\n");
    let _ = out.flush();
}

fn tool_defs() -> Vec<Value> {
    vec![
        json!({
            "name": "harness_state",
            "description": "读取当前帧的语义控件树：id、角色、标签、矩形、可用/聚焦状态、窗口尺寸与重复 ID。",
            "inputSchema": {"type": "object", "properties": {
                "filter": {"type": "string", "description": "只返回 ID 包含该子串的节点"}
            }}
        }),
        json!({
            "name": "harness_screenshot",
            "description": "导出当前窗口 PNG，返回路径、像素尺寸、字节数与 sha256。",
            "inputSchema": {"type": "object", "properties": {
                "path": {"type": "string"},
                "scale": {"type": "number", "description": "缩放倍率，默认 1"},
                "crop": {"type": "array", "items": {"type": "number"}, "minItems": 4, "maxItems": 4,
                         "description": "[x,y,w,h]，单位 points"}
            }, "required": ["path"]}
        }),
        json!({
            "name": "harness_click",
            "description": "按语义 ID 或坐标点击；破坏性控件需 --allow-destructive。",
            "inputSchema": {"type": "object", "properties": {
                "id": {"type": "string"},
                "x": {"type": "number"}, "y": {"type": "number"},
                "button": {"type": "string", "enum": ["left", "right", "middle"]},
                "count": {"type": "integer", "minimum": 1, "maximum": 3}
            }}
        }),
        json!({
            "name": "harness_wheel",
            "description": "在目标控件或坐标处滚动滚轮（point 单位）。",
            "inputSchema": {"type": "object", "properties": {
                "id": {"type": "string"},
                "x": {"type": "number"}, "y": {"type": "number"},
                "dx": {"type": "number"}, "dy": {"type": "number"}
            }}
        }),
        json!({
            "name": "harness_type",
            "description": "向已聚焦的输入框输入文本；未聚焦会明确报错，不猜焦点。",
            "inputSchema": {"type": "object", "properties": {
                "id": {"type": "string"}, "text": {"type": "string"}
            }, "required": ["id", "text"]}
        }),
        json!({
            "name": "harness_key",
            "description": "发送一次按键（可带 ctrl/shift/alt/cmd）。",
            "inputSchema": {"type": "object", "properties": {
                "key": {"type": "string"},
                "modifiers": {"type": "array", "items": {"type": "string"}}
            }, "required": ["key"]}
        }),
        json!({
            "name": "harness_resize",
            "description": "设置窗口内尺寸，用于验证不同宽度下的布局与裁剪。",
            "inputSchema": {"type": "object", "properties": {
                "w": {"type": "number"}, "h": {"type": "number"}
            }, "required": ["w", "h"]}
        }),
        json!({
            "name": "harness_wait",
            "description": "等待 N 帧后返回状态树，用于等布局稳定或动画结束。",
            "inputSchema": {"type": "object", "properties": {
                "frames": {"type": "integer", "minimum": 1, "maximum": 600}
            }}
        }),
    ]
}
