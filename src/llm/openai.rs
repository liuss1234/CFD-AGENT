//! OpenAI 兼容协议客户端（DeepSeek / 通义 / Kimi / vLLM 等）
//!
//! 采用 SSE 流式读取：文本增量通过回调实时上屏，工具调用增量在结束时合并。

use super::{truncate, ChatOut, Msg, ToolCall, ToolDef};
use crate::config::LlmConfig;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::time::Duration;

/// 请求整体超时（秒），推理模型首字可能较慢
const REQUEST_TIMEOUT_SECS: u64 = 600;
const CONNECT_TIMEOUT_SECS: u64 = 20;

pub fn chat(
    cfg: &LlmConfig,
    msgs: &[Msg],
    tools: &[ToolDef],
    on_delta: &mut dyn FnMut(&str),
) -> Result<ChatOut> {
    let base = cfg.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        bail!("未配置 LLM 接口地址（设置 → AI 引擎 → Base URL）");
    }
    if cfg.model.trim().is_empty() {
        bail!("未配置模型名（设置 → AI 引擎 → 模型）");
    }
    let url = format!("{base}/chat/completions");

    let mut body = json!({
        "model": cfg.model,
        "messages": msgs.iter().map(msg_json).collect::<Vec<_>>(),
        "temperature": cfg.temperature,
        "stream": true,
    });
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.iter().map(tool_json).collect());
    }

    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .build()
        .context("创建 HTTP 客户端失败")?;

    let mut last_err: Option<anyhow::Error> = None;
    // 网络类错误与 5xx/429 自动重试一次；4xx 直接报错
    for attempt in 0..2 {
        let mut req = client.post(&url).json(&body);
        if !cfg.api_key.trim().is_empty() {
            req = req.bearer_auth(cfg.api_key.trim());
        }
        match req.send() {
            Ok(resp) => {
                let status = resp.status();
                if status.is_success() {
                    return parse_stream(resp, on_delta);
                }
                let text = resp.text().unwrap_or_default();
                let message = format!("LLM 接口返回 {status}：{}", truncate(&text, 600));
                let retryable = status.is_server_error() || status.as_u16() == 429;
                if !retryable || attempt == 1 {
                    bail!("{message}");
                }
                last_err = Some(anyhow::anyhow!(message));
            }
            Err(e) => {
                let ctx = format!("无法连接 LLM 接口：{url}（请检查网络、代理或 Base URL）");
                let err = anyhow::Error::from(e).context(ctx);
                if attempt == 1 {
                    return Err(err);
                }
                last_err = Some(err);
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("LLM 请求失败")))
}

/// 逐行解析 SSE（同时兼容非流式的完整响应）
fn parse_stream(
    resp: reqwest::blocking::Response,
    on_delta: &mut dyn FnMut(&str),
) -> Result<ChatOut> {
    let reader = BufReader::new(resp);
    let mut content = String::new();
    let mut calls: Vec<ToolCall> = Vec::new();

    for line in reader.lines() {
        let line = match line {
            Ok(l) => l,
            Err(_) => continue, // 连接提前关闭时忽略残行
        };
        let line = line.trim();
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        let data = line.strip_prefix("data:").map(str::trim).unwrap_or(line);
        if data == "[DONE]" {
            break;
        }
        let v: Value = match serde_json::from_str(data) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if let Some(err) = api_error(&v) {
            bail!("LLM 错误：{err}");
        }
        let Some(choice) = v
            .get("choices")
            .and_then(|c| c.as_array())
            .and_then(|a| a.first())
        else {
            continue;
        };

        if let Some(delta) = choice.get("delta") {
            if let Some(t) = delta.get("content").and_then(|x| x.as_str()) {
                if !t.is_empty() {
                    content.push_str(t);
                    on_delta(t);
                }
            }
            if let Some(tcs) = delta.get("tool_calls").and_then(|x| x.as_array()) {
                for (i, tc) in tcs.iter().enumerate() {
                    let idx = tc
                        .get("index")
                        .and_then(|x| x.as_u64())
                        .unwrap_or(i as u64) as usize;
                    merge_tool_call(&mut calls, idx, tc);
                }
            }
        }
        // 非流式完整消息兜底
        if let Some(msg) = choice.get("message") {
            if let Some(t) = msg.get("content").and_then(|x| x.as_str()) {
                if !t.is_empty() && !content.contains(t) {
                    content.push_str(t);
                    on_delta(t);
                }
            }
            if let Some(tcs) = msg.get("tool_calls").and_then(|x| x.as_array()) {
                for (i, tc) in tcs.iter().enumerate() {
                    merge_tool_call(&mut calls, i, tc);
                }
            }
        }
    }

    let mut final_calls = Vec::new();
    for (i, mut c) in calls.into_iter().enumerate() {
        if c.name.trim().is_empty() {
            continue;
        }
        if c.id.trim().is_empty() {
            c.id = format!("call_{i}");
        }
        if c.arguments.trim().is_empty() {
            c.arguments = "{}".into();
        }
        final_calls.push(c);
    }

    Ok(ChatOut {
        content,
        tool_calls: final_calls,
    })
}

/// 合并流式工具调用分片
fn merge_tool_call(calls: &mut Vec<ToolCall>, idx: usize, tc: &Value) {
    while calls.len() <= idx {
        calls.push(ToolCall::default());
    }
    let slot = &mut calls[idx];
    if let Some(id) = tc.get("id").and_then(|x| x.as_str()) {
        if !id.is_empty() {
            slot.id = id.to_string();
        }
    }
    if let Some(f) = tc.get("function") {
        if let Some(n) = f.get("name").and_then(|x| x.as_str()) {
            if !n.is_empty() {
                slot.name = n.to_string();
            }
        }
        if let Some(a) = f.get("arguments") {
            match a {
                Value::String(s) => slot.arguments.push_str(s),
                Value::Null => {}
                other => slot.arguments = other.to_string(),
            }
        }
    }
}

fn api_error(v: &Value) -> Option<String> {
    v.get("error").map(|e| {
        e.get("message")
            .and_then(|m| m.as_str())
            .map(str::to_string)
            .unwrap_or_else(|| e.to_string())
    })
}

fn msg_json(m: &Msg) -> Value {
    let mut o = serde_json::Map::new();
    o.insert("role".into(), json!(m.role));
    // 多模态：用户消息带图片时 content 改为 [{type:"image_url"...}, {type:"text"...}]
    if m.role == "user" && !m.images.is_empty() {
        let mut parts: Vec<Value> = Vec::new();
        for uri in &m.images {
            parts.push(json!({"type": "image_url", "image_url": {"url": uri}}));
        }
        parts.push(json!({
            "type": "text",
            "text": m.content.clone().unwrap_or_default(),
        }));
        o.insert("content".into(), Value::Array(parts));
    } else {
        match &m.content {
            Some(c) => {
                o.insert("content".into(), json!(c));
            }
            None => {
                if m.tool_calls.is_empty() {
                    o.insert("content".into(), json!(""));
                }
            }
        }
    }
    if !m.tool_calls.is_empty() {
        let tcs: Vec<Value> = m
            .tool_calls
            .iter()
            .map(|tc| {
                json!({
                    "id": tc.id,
                    "type": "function",
                    "function": { "name": tc.name, "arguments": tc.arguments }
                })
            })
            .collect();
        o.insert("tool_calls".into(), Value::Array(tcs));
    }
    if let Some(id) = &m.tool_call_id {
        o.insert("tool_call_id".into(), json!(id));
    }
    Value::Object(o)
}

fn tool_json(t: &ToolDef) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": t.name,
            "description": t.description,
            "parameters": t.parameters,
        }
    })
}
