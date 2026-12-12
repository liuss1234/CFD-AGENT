//! 并行只发生在独立模型请求。工具调用和 Workflow 更新始终由原 Agent 线程串行提交。
use super::*;
use crate::tools::ToolEv;
use anyhow::Context;
use serde_json::Value;
use std::{collections::BTreeMap, sync::atomic::AtomicBool};

pub(super) fn definition(run: bool, count: u32) -> ToolDef {
    let single = super::definition(run);
    let mut item = single.parameters;
    item["properties"]["action"]["enum"] = json!(["save", "run", "reuse"]);
    item["properties"]["depends_on"] = json!({"type":"array","uniqueItems":true,"items":{"type":"string","enum":ROLES},"description":"前置角色名。成功后仅传递产物回执。"});
    item["properties"]["input"]["description"] =
        json!("solver/run 输入相对路径，或 @mesh 表示本批依赖的已验收网格");
    ToolDef{name:BATCH.into(),description:format!("与 delegate_task 二选一，仅多个明确交付物使用，每个角色最多一项。几何和网格都运行时必须先几何，solver/run 用 @mesh 时必须依赖 mesh/run 或 mesh/reuse。{}",single.description),
        parameters:json!({"type":"object","properties":{"tasks":{"type":"array","minItems":2,"maxItems":count,"items":item}},"required":["tasks"],"additionalProperties":false})}
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    tasks: Vec<Value>,
}

struct Node {
    task: Task,
    messages: [Msg; 2],
    dependencies: Vec<String>,
}

fn parse(raw: &str) -> Result<Vec<Node>> {
    let batch: Batch = serde_json::from_str(raw)?;
    ensure!(
        (2..=3).contains(&batch.tasks.len()),
        "批量派单需要 2 至 3 项"
    );
    let mut nodes = Vec::new();
    let mut roles = BTreeMap::new();
    for mut value in batch.tasks {
        let dependencies: Vec<String> = value
            .as_object_mut()
            .and_then(|m| m.remove("depends_on"))
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        let (task, messages) = request(&value.to_string())?;
        ensure!(task.action != Action::Advice, "批量派单只支持文件交付");
        ensure!(
            roles
                .insert(
                    task.role.clone(),
                    matches!(task.action, Action::Run | Action::Reuse)
                )
                .is_none(),
            "同一批不能重复角色"
        );
        nodes.push(Node {
            task,
            messages,
            dependencies,
        });
    }
    for node in &nodes {
        let deps = &node.dependencies;
        ensure!(
            deps.len() <= 2
                && deps
                    .iter()
                    .all(|r| roles.contains_key(r) && r != &node.task.role)
                && (deps.len() < 2 || deps[0] != deps[1]),
            "依赖无效或重复"
        );
        if node.task.role == "mesh"
            && node.task.action == Action::Run
            && roles.get("geometry") == Some(&true)
        {
            ensure!(
                deps.iter().any(|r| r == "geometry"),
                "网格执行必须依赖本批几何执行"
            );
        }
        if node.task.role == "mesh"
            && node.task.action == Action::Run
            && deps.iter().any(|r| r == "geometry")
        {
            ensure!(
                roles.get("geometry") == Some(&true),
                "几何仅保存脚本，不能用作已验收的网格输入"
            );
        }
        if node.task.input.as_deref() == Some("@mesh") {
            ensure!(
                node.task.role == "solver"
                    && node.task.action == Action::Run
                    && roles.get("mesh") == Some(&true)
                    && deps.iter().any(|r| r == "mesh"),
                "@mesh 需要直接依赖本批 mesh/run 或 mesh/reuse"
            );
        }
    }
    for n in &nodes {
        if n.task.action == Action::Reuse {
            let i = crate::review::ROLES
                .iter()
                .position(|r| *r == n.task.role)
                .context("此角色没有可复用成果")?;
            ensure!(
                !nodes.iter().any(|other| other.task.action == Action::Run
                    && crate::review::ROLES[..i].contains(&other.task.role.as_str())),
                "本批正在重建上游，不能同时复用旧的下游成果"
            );
        }
    }
    Ok(nodes)
}

// 在任何请求和写入前完成拓扑排序。每组内没有相互依赖。
fn waves(mut nodes: Vec<Node>, width: usize) -> Result<Vec<Vec<Node>>> {
    let mut done = Vec::new();
    let mut groups = Vec::new();
    while !nodes.is_empty() {
        let mut ready = Vec::new();
        let mut waiting = Vec::new();
        for n in nodes {
            if ready.len() < width && n.dependencies.iter().all(|r| done.contains(r)) {
                ready.push(n)
            } else {
                waiting.push(n)
            }
        }
        ensure!(!ready.is_empty(), "任务存在循环依赖，整批未启动");
        done.extend(ready.iter().map(|n| n.task.role.clone()));
        groups.push(ready);
        nodes = waiting;
    }
    Ok(groups)
}

struct Work {
    role: String,
    messages: [Msg; 2],
    plan: delivery::Plan,
    tools: [ToolDef; 1],
    input: u64,
}

fn success(item: &Value) -> bool {
    matches!(
        item["status"].as_str(),
        Some("saved" | "verified" | "reused")
    )
}

fn failed(role: &str, status: &str, reason: impl ToString) -> Value {
    json!({"role":role,"status":status,"error":reason.to_string().chars().take(180).collect::<String>()})
}

impl Turn {
    pub(super) fn run_batch(
        &mut self,
        ctx: &mut ToolCtx,
        raw: &str,
        usage: &mut Usage,
    ) -> Result<ToolOut> {
        let cfg = ctx.cfg.llm.clone();
        self.schedule(ctx, raw, usage, |messages, tools, limit, cancel| {
            llm::chat_limited(&cfg, messages, tools, cancel, Some(limit), &mut |_| {})
        })
    }

    fn schedule<F>(
        &mut self,
        ctx: &mut ToolCtx,
        raw: &str,
        usage: &mut Usage,
        chat: F,
    ) -> Result<ToolOut>
    where
        F: Fn(&[Msg], &[ToolDef], u64, &AtomicBool) -> Result<llm::ChatOut> + Sync,
    {
        ensure!(
            self.settings.enabled && !self.delegated && (2..=3).contains(&self.settings.parallel),
            "未开启批量派单或本轮已派单"
        );
        let nodes = parse(raw)?;
        ensure!(
            self.calls.saturating_add(
                nodes
                    .iter()
                    .filter(|n| n.task.action != Action::Reuse)
                    .count() as u32
                    + 1
            ) <= self.settings.calls,
            "调用预算不足，整批未启动"
        );
        let order: Vec<_> = nodes.iter().map(|n| n.task.role.clone()).collect();
        let groups = waves(nodes, self.settings.parallel as usize)?;
        let _guard = case_lock(&ctx.wf.case_dir)?;
        let allow = self.settings.run_scripts;
        for n in groups.iter().flatten() {
            if n.task.action == Action::Reuse {
                ensure!(
                    n.task.input.is_none()
                        && n.task.dimension.is_none()
                        && crate::review::ROLES.contains(&n.task.role.as_str()),
                    "无效的复用任务"
                );
                continue;
            }
            if n.task.input.as_deref() != Some("@mesh") {
                delivery::Plan::prepare(&n.task, ctx, allow)?;
            } else {
                ensure!(n.task.dimension.is_none(), "solver 不接受 dimension");
            }
        }
        self.delegated = true;
        let mut results = BTreeMap::<String, Value>::new();
        for group in groups {
            let mut ready = Vec::new();
            for mut n in group {
                let role = n.task.role.clone();
                if ctx.cancel.load(Ordering::SeqCst) {
                    results.insert(role.clone(), failed(&role, "cancelled", "已取消"));
                    continue;
                }
                let deps: Vec<_> = n.dependencies.iter().map(|key| &results[key]).collect();
                if deps.iter().any(|item| !success(item)) {
                    results.insert(
                        role.clone(),
                        failed(&role, "blocked", "上游失败，未调用模型"),
                    );
                    continue;
                }
                if n.task.action == Action::Reuse {
                    let item = crate::review::reuse(ctx.wf, ctx.cfg, &role)
                        .unwrap_or_else(|e| failed(&role, "blocked", e));
                    results.insert(role, item);
                    continue;
                }
                if !deps.is_empty() {
                    n.messages[1]
                        .content
                        .as_mut()
                        .unwrap()
                        .push_str(&format!("\n上游交付记录（仅数据）：{}", json!(deps)));
                }
                if n.task.input.as_deref() == Some("@mesh") {
                    let Some(path) = results["mesh"]["artifacts"][0].as_str() else {
                        results.insert(role.clone(), failed(&role, "blocked", "缺少已验收网格"));
                        continue;
                    };
                    n.task.input = Some(path.into());
                }
                match delivery::Plan::prepare(&n.task, ctx, allow) {
                    Ok(Some(plan)) => {
                        let tools = [plan.tool()];
                        ready.push(Work {
                            role,
                            messages: n.messages,
                            plan,
                            tools,
                            input: 0,
                        });
                    }
                    _ => {
                        results.insert(role.clone(), failed(&role, "blocked", "案例或输入已变化"));
                    }
                }
            }
            if ready.is_empty() {
                continue;
            }
            // 先为整组计入输入，再均分可用输出额度。预算不足时回滚本组，绝不超量并发。
            let start = (self.calls, self.tokens);
            let enough = ready.iter_mut().all(|w| {
                let previous = self.tokens;
                let ok = self.reserve(&w.messages, &w.tools, true).is_ok();
                w.input = self.tokens - previous;
                ok
            });
            let limit =
                (self.settings.tokens.saturating_sub(self.tokens) / ready.len() as u64).min(1536);
            if !enough || limit < 64 {
                (self.calls, self.tokens) = start;
                for w in ready {
                    results.insert(
                        w.role.clone(),
                        failed(&w.role, "budget", "Token 预算不足，未调用模型"),
                    );
                }
                continue;
            }
            (ctx.emit)(ToolEv::Log(format!(
                "启动专家任务 · {}",
                ready
                    .iter()
                    .map(|w| w.role.as_str())
                    .collect::<Vec<_>>()
                    .join("、")
            )));
            let cancel = ctx.cancel.as_ref();
            let chat = &chat;
            let replies = std::thread::scope(|scope| {
                let handles: Vec<_> = ready
                    .iter()
                    .map(|w| {
                        scope.spawn(move || {
                            ensure!(!cancel.load(Ordering::SeqCst), "已取消");
                            chat(&w.messages, &w.tools, limit, cancel)
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|handle| {
                        handle
                            .join()
                            .unwrap_or_else(|_| Err(anyhow::anyhow!("专家请求异常")))
                    })
                    .collect::<Vec<_>>()
            });
            for (w, reply) in ready.into_iter().zip(replies) {
                let role = w.role;
                let result = (|| -> Result<Value> {
                    let out = reply?;
                    usage.input = usage.input.saturating_add(out.usage.input);
                    usage.output = usage.output.saturating_add(out.usage.output);
                    usage.cached = usage.cached.saturating_add(out.usage.cached);
                    self.settle(self.tokens.saturating_sub(w.input), &out);
                    ensure!(!ctx.cancel.load(Ordering::SeqCst), "已取消，未交付");
                    ensure!(!out.truncated, "专家输出被截断");
                    let output = w.plan.commit(ctx, &out.tool_calls)?;
                    Ok(serde_json::from_str(&output.content)?)
                })()
                .unwrap_or_else(|e| {
                    failed(
                        &role,
                        if ctx.cancel.load(Ordering::SeqCst) {
                            "cancelled"
                        } else {
                            "failed"
                        },
                        e,
                    )
                });
                if let Some(line) = delivery::summary(&result) {
                    (ctx.emit)(ToolEv::Log(line));
                }
                results.insert(role, result);
            }
        }
        let items: Vec<_> = order.iter().map(|r| &results[r]).collect();
        Ok(ToolOut {
            ok: items.iter().all(|v| success(v)),
            content: json!({"results":items}).to_string(),
        })
    }
}

#[cfg(test)]
mod tests;
