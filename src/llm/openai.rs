//! OpenAI 兼容协议客户端（DeepSeek / 通义 / Kimi / vLLM 等）
//!
//! 采用 SSE 流式读取：文本增量通过回调实时上屏，工具调用增量在结束时合并。

use super::{ChatOut, Msg, ToolCall, ToolDef, Usage};
use crate::config::LlmConfig;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    OnceLock,
};
use std::time::Duration;

const CONNECT_TIMEOUT_SECS: u64 = 20;
/// 慢模型首段数据等待上限，覆盖本地模型较长的上下文预填充。
const FIRST_DATA_TIMEOUT_SECS: u64 = 300;
/// 已开始输出后，连续无数据时间超过此值才视为流中断。
const STREAM_IDLE_TIMEOUT_SECS: u64 = 90;
/// 模型列表请求超时；列表查询不应长时间占用设置页后台线程。
const MODELS_TIMEOUT_SECS: u64 = 20;
/// 模型列表最多保留条数，避免异常服务端返回超大数组拖慢下拉。
const MAX_MODELS: usize = 500;

/// 聊天客户端进程内复用：每轮重建会重复 TLS 握手与连接池初始化。
fn chat_client() -> Result<&'static reqwest::Client> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client);
    }
    // 不设 client 级总超时：流式响应可能持续数十分钟且数据仍在流动，
    // 卡死判定交给 transport::controlled() 的首段超时与空闲超时。
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .build()
        .context("创建 HTTP 客户端失败")?;
    Ok(CLIENT.get_or_init(|| client))
}

pub fn chat(
    cfg: &LlmConfig,
    msgs: &[Msg],
    tools: &[ToolDef],
    cancel: &AtomicBool,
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

    let client = chat_client()?;

    let mut last_err: Option<anyhow::Error> = None;
    // 记录已上屏字符数：重试时若已有文本流出，则不再重放，避免内容重复
    let mut emitted = 0usize;
    for attempt in 0..2 {
        if cancel.load(Ordering::SeqCst) {
            return Err(super::Cancelled.into());
        }
        let mut emit = |s: &str| {
            emitted += s.chars().count();
            on_delta(s);
        };
        match request_once(client, &url, cfg, &body, cancel, &mut emit) {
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

/// 获取接口真实支持的模型列表（OpenAI 兼容 `GET {base}/models`）。
/// 只返回服务端实际返回的 id；失败时带上服务端错误，便于区分路径不支持、Key 无权限和模型名错误。
pub fn list_models(cfg: &LlmConfig) -> Result<Vec<String>> {
    let base = cfg.base_url.trim().trim_end_matches('/');
    if base.is_empty() {
        bail!("未配置 LLM 接口地址（设置 → AI 引擎 → Base URL）");
    }
    if cfg.api_key.trim().is_empty() {
        bail!("未配置 API Key，无法获取模型列表");
    }
    let url = format!("{base}/models");
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(MODELS_TIMEOUT_SECS))
        .build()
        .context("创建 HTTP 客户端失败")?;
    // 与 chat 一致：在独立运行时中执行异步请求，调用方无需处于 tokio 上下文。
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_all()
        .build()
        .context("创建 HTTP 运行时失败")?;
    let response = runtime
        .block_on(async { client.get(&url).bearer_auth(cfg.api_key.trim()).send().await })
        .with_context(|| format!("请求模型列表失败：{url}"))?;
    let status = response.status();
    let text = runtime
        .block_on(async { response.text().await })
        .unwrap_or_default();
    if !status.is_success() {
        let detail = serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|value| api_error(&value))
            .map(|message| format!("：{message}"))
            .unwrap_or_else(|| format!("：{}", super::truncate(&text, 200)));
        bail!("模型列表接口返回 {}{detail}", status.as_u16());
    }
    let value: Value = serde_json::from_str(&text).context("模型列表不是合法 JSON")?;
    parse_models(&value)
}

/// 解析 OpenAI 兼容模型列表：只接受 `data[].id`，去空、去重、排序并限制条数。
fn parse_models(value: &Value) -> Result<Vec<String>> {
    let items = value
        .get("data")
        .and_then(Value::as_array)
        .context("模型列表缺少 data 数组，该接口可能不支持 GET /models")?;
    let mut models: Vec<String> = items
        .iter()
        .filter_map(|item| item.get("id").and_then(Value::as_str))
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string)
        .collect();
    models.sort();
    models.dedup();
    models.truncate(MAX_MODELS);
    if models.is_empty() {
        bail!("模型列表为空：接口未返回可用模型 id");
    }
    Ok(models)
}

/// 判定错误是否值得重试（网络中断 / 空闲超时）
fn is_transient(e: &anyhow::Error) -> bool {
    for cause in e.chain() {
        if let Some(re) = cause.downcast_ref::<reqwest::Error>() {
            // 协议错误不能当成可重试连接错误，避免重复请求后掩盖已返回的工具计划。
            return re.is_timeout() || re.is_connect();
        }
    }
    format!("{e:#}").contains("空闲超时")
}

/// 单次请求：发送并解析流
fn request_once(
    client: &reqwest::Client,
    url: &str,
    cfg: &LlmConfig,
    body: &Value,
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<ChatOut> {
    let mut req = client.post(url).json(body);
    if !cfg.api_key.trim().is_empty() {
        req = req.bearer_auth(cfg.api_key.trim());
    }
    let mut content = String::new();
    let mut calls: Vec<ToolCall> = Vec::new();
    let mut usage = Usage::default();

    super::transport::lines(
        req,
        cancel,
        Duration::from_secs(FIRST_DATA_TIMEOUT_SECS),
        Duration::from_secs(STREAM_IDLE_TIMEOUT_SECS),
        |raw| {
            let line = raw.trim();
            if line.is_empty() || line.starts_with(':') {
                return Ok(true);
            }
            let data = line.strip_prefix("data:").map(str::trim).unwrap_or(line);
            if data == "[DONE]" {
                return Ok(false);
            }
            let v: Value = match serde_json::from_str(data) {
                Ok(v) => v,
                Err(_) => return Ok(true),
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
                return Ok(true);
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
                        let idx =
                            tc.get("index").and_then(|x| x.as_u64()).unwrap_or(i as u64) as usize;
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
            Ok(true)
        },
    )?;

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

    /// 聊天客户端必须进程内复用：地址相同即证明没有重复建连池。
    #[test]
    fn chat_client_is_reused_across_calls() {
        let first = chat_client().unwrap();
        let second = chat_client().unwrap();
        assert!(std::ptr::eq(first, second));
    }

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

    /// 模型列表只取 data[].id，去空并去重排序
    #[test]
    fn parses_model_list_and_removes_duplicates() {
        let models = parse_models(&json!({"data":[
            {"id":"deepseek-v3"},
            {"id":"deepseek-v3"},
            {"id":"  "},
            {"object":"model"},
            {"id":"doubao-seed-1.6"}
        ]}))
        .unwrap();
        assert_eq!(models, vec!["deepseek-v3".to_string(), "doubao-seed-1.6".to_string()]);
    }

    /// 缺少 data 数组时明确报错，不把空结果当成可用列表
    #[test]
    fn rejects_response_without_data_array() {
        let error = parse_models(&json!({"models":[]})).unwrap_err().to_string();
        assert!(error.contains("data"), "{error}");
    }

    /// 空列表必须失败，不能静默返回空下拉
    #[test]
    fn rejects_empty_model_list() {
        let error = parse_models(&json!({"data":[{"id":""}]}))
            .unwrap_err()
            .to_string();
        assert!(error.contains("为空"), "{error}");
    }
}
