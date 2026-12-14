//! 知识库检索工具：仅在设置页开启「知识库」总开关时下发并允许调用。

use crate::config::Config;
use crate::tools::common::get_str;
use crate::tools::ToolCtx;
use anyhow::{bail, Context, Result};
use serde_json::Value;

/// 入口统一校验总开关：即使模型从历史记录中拿到工具名，关闭时也直接拒绝。
fn ensure_enabled(cfg: &Config) -> Result<()> {
    if !cfg.kb_enabled {
        bail!("知识库未启用：请在设置页「技能与 MCP → 知识库」打开总开关后重试");
    }
    Ok(())
}

/// 检索本地知识库，返回命中的文档片段、来源与行号。
pub(super) fn tool_search_kb(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    ensure_enabled(ctx.cfg)?;
    let query = get_str(args, "query").context("缺少检索内容 query")?;
    let limit = args
        .get("limit")
        .and_then(Value::as_u64)
        .unwrap_or(5)
        .clamp(1, 8) as usize;
    Ok(crate::kb::search(ctx.cfg, &query, limit))
}

/// 读取知识库文档原文，按行分段返回。
pub(super) fn tool_read_kb(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    ensure_enabled(ctx.cfg)?;
    let doc = get_str(args, "doc").context("缺少文档名 doc")?;
    let offset = args
        .get("offset_lines")
        .and_then(Value::as_u64)
        .unwrap_or(0) as usize;
    let max_lines = args
        .get("max_lines")
        .and_then(Value::as_u64)
        .unwrap_or(120)
        .clamp(1, 400) as usize;
    crate::kb::read_doc(ctx.cfg, &doc, offset, max_lines)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 总开关关闭时，工具入口必须直接拒绝（防止历史会话遗留下的工具名穿透）。
    #[test]
    fn entry_is_rejected_when_disabled() {
        let cfg = Config::default();
        let error = ensure_enabled(&cfg).unwrap_err().to_string();
        assert!(error.contains("知识库未启用"), "实际错误：{error}");
    }

    /// 总开关开启后入口放行。
    #[test]
    fn entry_passes_when_enabled() {
        let mut cfg = Config::default();
        assert!(!cfg.kb_enabled, "默认必须是关闭状态");
        cfg.kb_enabled = true;
        assert!(ensure_enabled(&cfg).is_ok());
    }

    /// 工具下发清单与总开关严格联动。
    #[test]
    fn tools_are_only_delivered_when_enabled() {
        let mut cfg = Config::default();
        let mut tools = crate::tools::defs();
        crate::tools::retain_enabled_kb(&mut tools, &cfg);
        assert!(tools
            .iter()
            .all(|tool| tool.name != "search_kb" && tool.name != "read_kb"));

        cfg.kb_enabled = true;
        let mut tools = crate::tools::defs();
        crate::tools::retain_enabled_kb(&mut tools, &cfg);
        assert!(tools.iter().any(|tool| tool.name == "search_kb"));
        assert!(tools.iter().any(|tool| tool.name == "read_kb"));
    }
}
