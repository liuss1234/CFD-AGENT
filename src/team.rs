//! 单轮协作调度。只允许主控使用工程工具，专家通过独立、无工具的请求交付草稿。
use crate::config::LlmConfig;
use crate::llm::{self, Msg, ToolDef, Usage};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::AtomicBool;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub calls: u32,
    pub tokens: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            calls: 15,
            tokens: 50000,
        }
    }
}

pub const TOOL: &str = "delegate_task";
const ROLES: [&str; 5] = ["geometry", "mesh", "solver", "post", "optimization"];

pub fn definition() -> ToolDef {
    ToolDef {
        name: TOOL.into(),
        description: "仅复杂子任务需要独立专业判断时派单。每轮最多一次。优先直接执行，禁止讨论。专家无工具和历史，仅返回草稿或参数，由你使用现有工具实施并验证。".into(),
        parameters: json!({"type":"object","additionalProperties":false,
            "properties":{"role":{"type":"string","enum":ROLES},
            "task":{"type":"string","maxLength":2000,"description":"具体交付物、必要参数和约束，不含凭据或完整日志"}},
            "required":["role","task"]}),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    role: String,
    task: String,
}

fn request(args: &str) -> Result<[Msg; 2]> {
    let job: Task = serde_json::from_str(args)?;
    let names = [
        "FreeCAD 参数化建模",
        "Gmsh 网格",
        "QFlux 求解设置",
        "CFD 后处理",
        "参数优化",
    ];
    let index = ROLES
        .iter()
        .position(|r| *r == job.role)
        .ok_or_else(|| anyhow::anyhow!("未知专业角色"))?;
    let text = job.task.trim();
    ensure!(
        !text.is_empty() && text.chars().count() <= 2000,
        "子任务应为 1 至 2000 字符"
    );
    Ok([Msg::system(format!("你是{}专家。只返回所需的可用脚本、参数或修复建议。标明必要假设，不讨论、不派单。无工具权限，不得声称已执行或验收。",names[index])),Msg::user(text)])
}

pub struct Turn {
    settings: Settings,
    calls: u32,
    tokens: u64,
    delegated: bool,
}

impl Turn {
    pub fn new(settings: &Settings) -> Self {
        Self {
            settings: settings.clone(),
            calls: 0,
            tokens: 0,
            delegated: false,
        }
    }

    pub fn available(&self) -> bool {
        self.settings.enabled
            && !self.delegated
            && self.calls.saturating_add(3) <= self.settings.calls
    }

    // Token 预算为估算门槛。模型服务可能采用不同分词方式或忽略输出上限。
    pub fn reserve(
        &mut self,
        history: &[Msg],
        tools: &[ToolDef],
        worker: bool,
    ) -> Result<Option<u64>> {
        if !self.settings.enabled {
            return Ok(None);
        }
        ensure!(
            self.calls < self.settings.calls,
            "已用完本轮 {} 次模型调用",
            self.calls
        );
        let input = history
            .iter()
            .map(|m| crate::agent::msg_tokens(m) + 6)
            .sum::<usize>()
            + tools
                .iter()
                .map(|t| {
                    crate::agent::estimate_tokens(&t.parameters.to_string())
                        + crate::agent::estimate_tokens(&t.description)
                        + t.name.len()
                        + 8
                })
                .sum::<usize>();
        let left = self
            .settings
            .tokens
            .saturating_sub(self.tokens)
            .saturating_sub(input as u64);
        ensure!(
            left >= 64,
            "本轮已计 {} Token，剩余预算不足以继续",
            self.tokens
        );
        self.calls += 1;
        self.tokens += input as u64;
        Ok(Some(if worker { left.min(1536) } else { left }))
    }

    pub fn settle(&mut self, before: u64, out: &llm::ChatOut) {
        if !self.settings.enabled {
            return;
        }
        let Usage {
            input,
            output,
            cached,
        } = out.usage;
        if input > 0 || cached > 0 {
            self.tokens = before.saturating_add(input).saturating_add(cached);
        }
        let generated = if output > 0 {
            output
        } else {
            crate::agent::estimate_tokens(&out.content) as u64
                + out
                    .tool_calls
                    .iter()
                    .map(|c| crate::agent::estimate_tokens(&c.arguments) as u64)
                    .sum::<u64>()
        };
        self.tokens = self.tokens.saturating_add(generated);
    }

    pub fn meter(&self) -> Option<String> {
        self.settings.enabled.then(|| {
            format!(
                "调用 {}/{} · Token {}/{}",
                self.calls, self.settings.calls, self.tokens, self.settings.tokens
            )
        })
    }

    pub fn used(&self) -> u64 {
        self.tokens
    }

    pub fn delegate(
        &mut self,
        cfg: &LlmConfig,
        args: &str,
        cancel: &AtomicBool,
        usage: &mut Usage,
    ) -> Result<String> {
        ensure!(
            self.settings.enabled && !self.delegated,
            "本轮未启用协作或已派过单，请直接完成任务"
        );
        ensure!(
            self.calls.saturating_add(2) <= self.settings.calls,
            "调用余量不足，保留主控收尾机会"
        );
        let messages = request(args)?;
        self.delegated = true;
        let before = self.tokens;
        let limit = self.reserve(&messages, &[], true)?;
        let out = llm::chat_limited(cfg, &messages, &[], cancel, limit, &mut |_| {})?;
        *usage = out.usage;
        self.settle(before, &out);
        ensure!(!out.truncated, "专家草稿达到输出上限，已拒绝使用");
        ensure!(
            out.tool_calls.is_empty() && !out.content.trim().is_empty(),
            "专家未返回有效草稿，禁止嵌套调用"
        );
        ensure!(out.content.len() <= 7500, "专家草稿过长，已拒绝截断执行");
        Ok(format!(
            "专家草稿（未经执行和验证）\n{}",
            out.content.trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled() -> Turn {
        Turn::new(&Settings {
            enabled: true,
            calls: 3,
            tokens: 1000,
        })
    }

    #[test]
    fn legacy_settings_leave_tools_and_limits_unchanged() {
        let cfg: crate::config::Config = serde_json::from_str("{}").unwrap();
        let mut turn = Turn::new(&cfg.team);
        assert!(!turn.available());
        assert_eq!(turn.reserve(&[], &[], false).unwrap(), None);
    }

    #[test]
    fn charge_cached_tokens_once_and_fallback_when_usage_absent() {
        let mut turn = enabled();
        turn.reserve(&[Msg::user("估算")], &[], false).unwrap();
        turn.settle(
            0,
            &llm::ChatOut {
                usage: Usage {
                    input: 10,
                    cached: 40,
                    output: 5,
                },
                ..Default::default()
            },
        );
        assert_eq!(turn.used(), 55);
        turn.reserve(&[Msg::user("正文")], &[], true).unwrap();
        turn.settle(
            55,
            &llm::ChatOut {
                content: "草稿".into(),
                ..Default::default()
            },
        );
        assert!(turn.used() > 55);
        assert!(turn
            .reserve(&[Msg::user("长".repeat(1000))], &[], false)
            .is_err());
        assert_eq!(turn.calls, 2);
        turn.reserve(&[], &[], false).unwrap();
        assert!(turn.reserve(&[], &[], false).is_err());
    }

    #[test]
    fn reject_unbounded_or_unknown_tasks() {
        for (role, task) in [
            ("root", "任务".to_owned()),
            ("mesh", " ".to_owned()),
            ("mesh", "字".repeat(2001)),
        ] {
            assert!(request(&json!({"role":role,"task":task}).to_string()).is_err());
        }
        assert!(request(r#"{"role":"solver","task":"示例","tools":["run_command"]}"#).is_err());
    }
}
