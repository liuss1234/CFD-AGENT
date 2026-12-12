//! Ollama 原生 `/api/chat` 客户端（流式 + 工具调用）

use super::{ChatOut, Msg, ToolCall, ToolDef};
use crate::config::LlmConfig;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// 请求整体超时（秒）
const REQUEST_TIMEOUT_SECS: u64 = 600;
const CONNECT_TIMEOUT_SECS: u64 = 10;
/// 本地模型可能需要较长时间预填充上下文，再返回第一段结果。
const FIRST_DATA_TIMEOUT_SECS: u64 = 300;
/// 模型已开始输出后，用较短空闲阈值识别真正的流中断。
const STREAM_IDLE_TIMEOUT_SECS: u64 = 90;

pub fn chat(
    cfg: &LlmConfig,
    msgs: &[Msg],
    tools: &[ToolDef],
    cancel: &AtomicBool,
    output_limit: Option<u64>,
    on_delta: &mut dyn FnMut(&str),
) -> Result<ChatOut> {
    let base = cfg.ollama_base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        bail!("未配置 Ollama 服务地址（设置 → AI 引擎）");
    }
    if cfg.ollama_model.trim().is_empty() {
        bail!("未配置 Ollama 模型名");
    }
    let url = format!("{base}/api/chat");

    let mut body = json!({
        "model": cfg.ollama_model,
        "messages": msgs.iter().map(msg_json).collect::<Vec<_>>(),
        "stream": true,
        "options": { "temperature": cfg.temperature },
    });
    if let Some(limit) = output_limit {
        body["options"]["num_predict"] = json!(limit);
    }
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools.iter().map(tool_json).collect());
    }

    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
        .build()
        .context("创建 HTTP 客户端失败")?;

    let request = client.post(&url).json(&body);
    let mut truncated = false;
    let mut usage = super::Usage::default();
    let mut content = String::new();
    let mut calls: Vec<ToolCall> = Vec::new();

    super::transport::lines(
        request,
        cancel,
        Duration::from_secs(FIRST_DATA_TIMEOUT_SECS),
        Duration::from_secs(STREAM_IDLE_TIMEOUT_SECS),
        |line| {
            let line = line.trim();
            if line.is_empty() {
                return Ok(true);
            }
            let v: Value = match serde_json::from_str(line) {
                Ok(v) => v,
                Err(_) => return Ok(true),
            };
            if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
                bail!("Ollama 错误：{err}");
            }
            if let Some(m) = v.get("message") {
                if let Some(t) = m.get("content").and_then(|x| x.as_str()) {
                    if !t.is_empty() {
                        content.push_str(t);
                        on_delta(t);
                    }
                }
                if let Some(tcs) = m.get("tool_calls").and_then(|x| x.as_array()) {
                    for tc in tcs {
                        let f = &tc["function"];
                        let name = f.get("name").and_then(|x| x.as_str()).unwrap_or("");
                        if name.is_empty() {
                            continue;
                        }
                        let args_val = f.get("arguments").cloned().unwrap_or_else(|| json!({}));
                        let arguments = match args_val {
                            Value::String(s) => s,
                            other => other.to_string(),
                        };
                        calls.push(ToolCall {
                            id: format!("call_{}", calls.len()),
                            name: name.to_string(),
                            arguments,
                        });
                    }
                }
            }
            if v.get("done").and_then(|d| d.as_bool()).unwrap_or(false) {
                truncated = v["done_reason"] == "length";
                usage.input = v["prompt_eval_count"].as_u64().unwrap_or_default();
                usage.output = v["eval_count"].as_u64().unwrap_or_default();
                return Ok(false);
            }
            Ok(true)
        },
    )?;

    Ok(ChatOut {
        content,
        tool_calls: calls,
        truncated,
        usage,
    })
}

fn msg_json(m: &Msg) -> Value {
    let mut o = serde_json::Map::new();
    o.insert("role".into(), json!(m.role));
    o.insert(
        "content".into(),
        json!(m.content.clone().unwrap_or_default()),
    );
    // Ollama 多模态：images 为纯 base64 数组（不带 data URI 前缀）
    if !m.images.is_empty() {
        let imgs: Vec<String> = m
            .images
            .iter()
            .map(|u| crate::media::strip_data_uri(u).to_string())
            .collect();
        o.insert(
            "images".into(),
            Value::Array(imgs.into_iter().map(Value::String).collect()),
        );
    }

    if !m.tool_calls.is_empty() {
        let tcs: Vec<Value> = m
            .tool_calls
            .iter()
            .map(|tc| {
                // Ollama 要求 arguments 是对象而非字符串
                let args: Value = serde_json::from_str(&tc.arguments).unwrap_or_else(|_| json!({}));
                json!({
                    "function": { "name": tc.name, "arguments": args }
                })
            })
            .collect();
        o.insert("tool_calls".into(), Value::Array(tcs));
    }
    if let Some(name) = &m.tool_name {
        o.insert("tool_name".into(), json!(name));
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
