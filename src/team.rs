//! 每轮一次单项或批量派单。主控指定交付方式，专家只能提交对应角色的产物。
mod batch;
pub(crate) mod delivery;
pub const BATCH: &str = "delegate_batch";

pub(crate) fn case_lock(case: &str) -> Result<std::fs::File> {
    let root = std::path::Path::new(case.trim());
    ensure!(
        !case.trim().is_empty() && root.is_dir(),
        "请先创建或打开案例"
    );
    crate::case_history::exclusive_lock(&root.join(".qagent-engineering.lock"))
        .map_err(|e| anyhow::anyhow!("案例正在执行任务或无法加锁，未执行本次操作：{e}"))
}
use crate::llm::{self, Msg, ToolDef, Usage};
use crate::tools::{ToolCtx, ToolOut};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::atomic::Ordering;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub enabled: bool,
    pub run_scripts: bool,
    pub parallel: u8,
    pub calls: u32,
    pub tokens: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled: false,
            run_scripts: false,
            parallel: 1,
            calls: 15,
            tokens: 50000,
        }
    }
}

pub const TOOL: &str = "delegate_task";
const ROLES: [&str; 5] = ["geometry", "mesh", "solver", "post", "optimization"];

pub fn definition(run_scripts: bool) -> ToolDef {
    let permission = if run_scripts {
        "run 可执行几何和网格脚本、核验求解输入。"
    } else {
        "run 仅可核验求解输入，禁止运行专家脚本。"
    };
    ToolDef {
        name: TOOL.into(),
        description: format!("每轮最多派单一次。先建立案例。优先 save 直接生成几何 py、网格 geo、求解验收清单 JSON、后处理 py 或优化方案 JSON。复用已批准的 geometry、mesh、solver 用 reuse，不重跑，不传 input 或 dimension。仅明确要求执行时用 run。{permission} advice 仅限简短建议。按回执汇报，不复述代码、不重复执行。"),
        parameters: json!({"type":"object","additionalProperties":false,
            "properties":{"role":{"type":"string","enum":ROLES},
            "action":{"type":"string","enum":["advice","save","run","reuse"]},
            "input":{"type":"string","description":"仅 solver/run 需要，案例内已有工程或网格相对路径"},
            "dimension":{"type":"integer","enum":[2,3],"description":"仅 mesh/run，默认 3"},
            "task":{"type":"string","maxLength":2000,"description":"具体交付物、必要参数和约束，不含凭据或完整日志"}},
            "required":["role","task","action"]}),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    #[serde(default)]
    action: Action,
    input: Option<String>,
    dimension: Option<u8>,
    role: String,
    task: String,
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Action {
    #[default]
    Advice,
    Reuse,
    Save,
    Run,
}

fn request(args: &str) -> Result<(Task, [Msg; 2])> {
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
    let goal = if job.action == Action::Advice {
        "无工具，仅简短建议，不输出完整代码。"
    } else {
        "只调用一次所提供的交付工具，提交完整文件正文，不加 Markdown 围栏。不得自行启动外部命令或修改案例外文件。"
    };
    let messages = [
        Msg::system(format!(
            "你是{}专家。{goal} 不讨论、不派单、不声称已验收。",
            names[index]
        )),
        Msg::user(text),
    ];
    Ok((job, messages))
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

    pub fn batch_definition(&self) -> Option<ToolDef> {
        if !self.available() || self.settings.parallel < 2 {
            return None;
        }
        let count = self.settings.calls.saturating_sub(self.calls + 2).min(3);
        (count >= 2).then(|| batch::definition(self.settings.run_scripts, count))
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
        ctx: &mut ToolCtx,
        name: &str,
        args: &str,
        usage: &mut Usage,
    ) -> Result<ToolOut> {
        ensure!(
            self.settings.enabled && !self.delegated,
            "本轮未启用协作或已派过单，请直接完成任务"
        );
        ensure!(
            self.calls.saturating_add(2) <= self.settings.calls,
            "调用余量不足，保留主控收尾机会"
        );
        if name == BATCH {
            return self.run_batch(ctx, args, usage);
        }
        let (job, messages) = request(args)?;
        let _lock = (job.action != Action::Advice)
            .then(|| case_lock(&ctx.wf.case_dir))
            .transpose()?;
        if job.action == Action::Reuse {
            ensure!(
                job.input.is_none() && job.dimension.is_none(),
                "复用不接受参数修改"
            );
            let receipt = crate::review::reuse(ctx.wf, ctx.cfg, &job.role)?;
            self.delegated = true;
            return Ok(ToolOut {
                ok: true,
                content: receipt.to_string(),
            });
        }
        let plan = delivery::Plan::prepare(&job, ctx, self.settings.run_scripts)?;
        let tools: Vec<_> = plan.iter().map(delivery::Plan::tool).collect();
        self.delegated = true;
        let before = self.tokens;
        let limit = self.reserve(&messages, &tools, true)?;
        let out = llm::chat_limited(
            &ctx.cfg.llm,
            &messages,
            &tools,
            ctx.cancel,
            limit,
            &mut |_| {},
        )?;
        *usage = out.usage;
        self.settle(before, &out);
        ensure!(!ctx.cancel.load(Ordering::SeqCst), "派单已取消");
        ensure!(!out.truncated, "专家输出被截断，未写入文件");
        if let Some(plan) = plan {
            return plan.commit(ctx, &out.tool_calls);
        }
        ensure!(
            out.tool_calls.is_empty() && !out.content.trim().is_empty(),
            "专家未返回有效草稿，禁止嵌套调用"
        );
        ensure!(out.content.len() <= 7500, "专家草稿过长，已拒绝截断执行");
        Ok(ToolOut {
            ok: true,
            content: format!("专家建议（未经执行和验证）\n{}", out.content.trim()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enabled() -> Turn {
        Turn::new(&Settings {
            enabled: true,
            run_scripts: false,
            parallel: 1,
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
