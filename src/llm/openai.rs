//! OpenAI 兼容协议客户端（DeepSeek / 通义 / Kimi / vLLM 等）
//!
//! 采用 SSE 流式读取：文本增量通过回调实时上屏，工具调用增量在结束时合并。

use super::{truncate, ChatOut, Msg, ToolCall, ToolDef, Usage};
use crate::config::LlmConfig;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader};
use std::time::Duration;

/// 请求整体超时（秒），推理模型首字可能较慢
const REQUEST_TIMEOUT_SECS: u64 = 600;
const CONNECT_TIMEOUT_SECS: u64 = 20;
/// 流空闲超时：服务端 90 秒不吐任何字节即视为卡死
const IDLE_TIMEOUT_SECS: u64 = 90;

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
        // 要求服务端在流末尾附带 usage；不支持的实现会自动忽略
        "stream_options": { "include_usage": true },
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
    // 记录已上屏字符数：重试时若已有文本流出，则不再重放，避免内容重复
    let mut emitted = 0usize;
    for attempt in 0..2 {
        let mut emit = |s: &str| {
            emitted += s.chars().count();
            on_delta(s);
        };
        match request_once(&client, &url, cfg, &body, &mut emit) {
            Ok(out) => return Ok(out),
            Err(e) => {
                // 非瞬时错误、或已流出文本时不重试
                if attempt == 1 || emitted > 0 || !is_transient(&e) {
                    return Err(e);
                }
                last_err = Some(e);
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("LLM 请求失败")))
}

/// 判定错误是否值得重试（网络中断 / 空闲超时）
fn is_transient(e: &anyhow::Error) -> bool {
    for cause in e.chain() {
        if let Some(re) = cause.downcast_ref::<reqwest::Error>() {
            return re.is_timeout() || re.is_connect() || re.is_request();
        }
    }
    format!("{e:#}").contains("空闲超时")
}

/// 单次请求：发送并解析流
fn request_once(
    client: &reqwest::blocking::Client,
    url: &str,
    cfg: &LlmConfig,
    body: &Value,
    on_delta: &mut dyn FnMut(&str),
) -> Result<ChatOut> {
    let mut req = client.post(url).json(body);
    if !cfg.api_key.trim().is_empty() {
        req = req.bearer_auth(cfg.api_key.trim());
    }
    let resp = req
        .send()
        .with_context(|| format!("无法连接 LLM 接口：{url}（请检查网络、代理或 Base URL）"))?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().unwrap_or_default();
        bail!("LLM 接口返回 {status}：{}", truncate(&text, 600));
    }
    parse_stream(resp, on_delta)
}

/// 逐行解析 SSE（同时兼容非流式的完整响应）
fn parse_stream(
    resp: reqwest::blocking::Response,
    on_delta: &mut dyn FnMut(&str),
) -> Result<ChatOut> {
    // 读线程只负责按行搬运，主线程用 recv_timeout 实现空闲看门狗
    let (tx, rx) = std::sync::mpsc::channel::<std::io::Result<String>>();
    std::thread::spawn(move || {
        let mut reader = BufReader::new(resp);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) => break,
                Ok(_) => {
                    if tx.send(Ok(line)).is_err() {
                        break;
                    }
                }
                Err(e) => {
                    let _ = tx.send(Err(e));
                    break;
                }
            }
        }
    });

    let mut content = String::new();
    let mut calls: Vec<ToolCall> = Vec::new();
    let mut usage = Usage::default();

    loop {
        let raw = match rx.recv_timeout(Duration::from_secs(IDLE_TIMEOUT_SECS)) {
            Ok(Ok(l)) => l,
            Ok(Err(_)) => continue, // 连接提前关闭时忽略残行
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                // 服务端发完响应头后静默：中止并让上层按瞬时错误处理
                bail!("LLM 流空闲超时（{IDLE_TIMEOUT_SECS} 秒无数据），已中止本次请求");
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let line = raw.trim();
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
        // usage 通常在最后一个 chunk（choices 为空）或非流式响应里返回
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            usage = parse_usage(u);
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
        usage,
    })
}

/// 把 OpenAI / DeepSeek 两种 usage 语义归一为「未缓存输入 + 缓存命中」
fn parse_usage(u: &Value) -> Usage {
    let prompt = u.get("prompt_tokens").and_then(|x| x.as_u64()).unwrap_or(0);
    let output = u
        .get("completion_tokens")
        .and_then(|x| x.as_u64())
        .unwrap_or(0);
    // DeepSeek 直接给 prompt_cache_hit_tokens；OpenAI 放在 prompt_tokens_details.cached_tokens
    let cached = u
        .get("prompt_cache_hit_tokens")
        .and_then(|x| x.as_u64())
        .or_else(|| {
            u.get("prompt_tokens_details")
                .and_then(|d| d.get("cached_tokens"))
                .and_then(|x| x.as_u64())
        })
        .unwrap_or(0)
        .min(prompt);
    Usage {
        input: prompt.saturating_sub(cached),
        output,
        cached,
    }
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

#[cfg(test)]
mod usage_tests {
    use super::*;

    /// DeepSeek：prompt_tokens 是全量，命中数单独给，必须相减
    #[test]
    fn parses_deepseek_cache_hit() {
        let u = json!({
            "prompt_tokens": 2418,
            "completion_tokens": 120,
            "prompt_cache_hit_tokens": 2304
        });
        let parsed = parse_usage(&u);
        assert_eq!(parsed.cached, 2304);
        assert_eq!(parsed.input, 114);
        assert_eq!(parsed.output, 120);
    }

    /// OpenAI：缓存命中放在 prompt_tokens_details.cached_tokens
    #[test]
    fn parses_openai_cached_tokens() {
        let u = json!({
            "prompt_tokens": 1000,
            "completion_tokens": 50,
            "prompt_tokens_details": { "cached_tokens": 600 }
        });
        let parsed = parse_usage(&u);
        assert_eq!(parsed.cached, 600);
        assert_eq!(parsed.input, 400);
    }

    /// 缺失 usage 时不能算出负数
    #[test]
    fn missing_usage_is_zero() {
        let parsed = parse_usage(&json!({}));
        assert_eq!(parsed.input, 0);
        assert_eq!(parsed.output, 0);
        assert_eq!(parsed.cached, 0);
    }
}
