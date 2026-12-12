//! LLM 统一客户端
//!
//! - OpenAI 兼容协议（DeepSeek / 通义 / Kimi / vLLM ...）
//! - Ollama 原生 `/api/chat`
//!
//! 使用可取消的 reqwest 流读取，界面和 Agent 调用仍保持同步接口。

#[cfg(test)]
mod control_tests;
pub mod ollama;
pub mod openai;
mod transport;
use std::sync::atomic::AtomicBool;
pub use transport::Cancelled;

use crate::config::{LlmConfig, Provider};
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

/// 一次工具调用
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    /// JSON 字符串形式的参数
    pub arguments: String,
}

/// 对话消息（同时兼容 OpenAI 与 Ollama 的字段差异）
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Msg {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// 多模态图片（data URI: data:image/png;base64,...）
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<String>,
}

impl Msg {
    pub fn system(text: impl Into<String>) -> Self {
        Self {
            role: "system".into(),
            content: Some(text.into()),
            ..Default::default()
        }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(text.into()),
            ..Default::default()
        }
    }

    /// 带图片的用户消息
    pub fn user_with_images(text: impl Into<String>, images: Vec<String>) -> Self {
        Self {
            role: "user".into(),
            content: Some(text.into()),
            images,
            ..Default::default()
        }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self {
            role: "assistant".into(),
            content: Some(text.into()),
            ..Default::default()
        }
    }

    /// 带工具调用的 assistant 消息
    pub fn assistant_with_calls(text: Option<String>, calls: Vec<ToolCall>) -> Self {
        Self {
            role: "assistant".into(),
            content: text,
            tool_calls: calls,
            ..Default::default()
        }
    }

    /// 工具执行结果消息
    pub fn tool(call: &ToolCall, content: impl Into<String>) -> Self {
        Self {
            role: "tool".into(),
            content: Some(content.into()),
            tool_call_id: Some(call.id.clone()),
            tool_name: Some(call.name.clone()),
            ..Default::default()
        }
    }
}

/// 提供给模型的工具定义（JSON Schema）
#[derive(Clone, Debug)]
pub struct ToolDef {
    pub name: String,
    pub description: String,
    pub parameters: serde_json::Value,
}

/// 用量统计（部分服务端不返回 usage，此时全为 0）
#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    /// 未命中缓存的输入 token
    pub input: u64,
    /// 输出 token
    pub output: u64,
    /// 命中缓存的输入 token
    pub cached: u64,
}

/// 一轮模型返回
#[derive(Clone, Debug, Default)]
pub struct ChatOut {
    /// 文本内容（流式累计后仍完整返回）
    pub content: String,
    /// 需要执行的工具调用
    pub tool_calls: Vec<ToolCall>,
    /// 本轮用量
    pub usage: Usage,
    pub truncated: bool,
}

/// 按配置分发到具体后端
pub fn chat(
    cfg: &LlmConfig,
    msgs: &[Msg],
    tools: &[ToolDef],
    on_delta: &mut dyn FnMut(&str),
) -> Result<ChatOut> {
    chat_with_cancel(cfg, msgs, tools, &AtomicBool::new(false), on_delta)
}

/// 模型请求和本地 CFD 任务共用本轮取消信号，插入指令无需等待网络超时。
pub fn chat_with_cancel(
    cfg: &LlmConfig,
    msgs: &[Msg],
    tools: &[ToolDef],
    cancel: &AtomicBool,
    on_delta: &mut dyn FnMut(&str),
) -> Result<ChatOut> {
    chat_limited(cfg, msgs, tools, cancel, None, on_delta)
}

pub fn chat_limited(
    cfg: &LlmConfig,
    msgs: &[Msg],
    tools: &[ToolDef],
    cancel: &AtomicBool,
    output_limit: Option<u64>,
    on_delta: &mut dyn FnMut(&str),
) -> Result<ChatOut> {
    match cfg.provider {
        Provider::OpenAi => openai::chat(cfg, msgs, tools, cancel, output_limit, on_delta),
        Provider::Ollama => ollama::chat(cfg, msgs, tools, cancel, output_limit, on_delta),
    }
}

/// 连接测试：发送一条极短消息，返回模型回复摘要
pub fn test_connection(cfg: &LlmConfig) -> Result<String> {
    let msgs = vec![Msg::user("请只回复四个字：连接正常")];
    let out = chat(cfg, &msgs, &[], &mut |_| {})?;
    if out.content.trim().is_empty() && !out.tool_calls.is_empty() {
        return Ok("工具调用通道正常".into());
    }
    let t = out.content.trim().to_string();
    if t.is_empty() {
        bail!("模型返回为空，请检查模型名与接口地址");
    }
    Ok(t.chars().take(80).collect())
}

/// 截断过长文本，避免错误信息刷屏
pub(crate) fn truncate(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    format!("{cut}…（已截断）")
}
