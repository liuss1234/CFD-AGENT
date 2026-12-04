//! 工具内部结果与证据记录；模型仍只接收原有 ToolOut 文本。

use super::context::ToolOut;
use crate::workflow::Stage;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

// 仅这些工具记录本阶段的结构化结果；不扩展工具 Schema 或工作流规则。
pub(super) const RECORDED_TOOLS: &[&str] =
    &["run_geometry", "run_mesh", "qflux_run", "qflux_validate"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum ToolStatus {
    Succeeded,
    Failed,
    Cancelled,
    TimedOut,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Artifact {
    /// 规范化后的案例内相对路径，不允许用绝对路径或 .. 伪装案例产物。
    pub path: String,
    pub kind: String,
    pub size: u64,
    pub sha256: String,
    /// 已有输入和未更新的旧文件没有本次生产阶段，明确记为 None。
    pub producer_stage: Option<Stage>,
    pub verified: bool,
    /// 来自既有快照比较，与 verified 独立，不能据此放宽阶段验收。
    pub created_or_updated: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct ToolOutcome {
    pub status: ToolStatus,
    /// 参数无效、尚未识别操作时不猜测阶段，JSON 中为 null。
    pub stage: Option<Stage>,
    pub metrics: Map<String, Value>,
    pub artifacts: Vec<Artifact>,
    pub message: String,
    pub error: Option<String>,
    pub workflow: Option<crate::workflow_config::WorkflowRun>,
}

impl ToolOutcome {
    pub fn new(stage: Option<Stage>) -> Self {
        Self {
            status: ToolStatus::Succeeded,
            stage,
            metrics: Map::new(),
            artifacts: Vec::new(),
            message: String::new(),
            error: None,
            workflow: None,
        }
    }

    /// 直接记录进程结构，不从中文日志或错误字符串反推中断原因。
    pub fn process(&mut self, purpose: &str, process: &crate::process::Outcome) {
        let mut record = json!({
            "purpose":purpose,"success":process.success,"total_lines":process.total_lines,
            "cancelled":process.cancelled,"timed_out":process.timed_out,
        });
        if let Some(code) = process.code {
            record["exit_code"] = json!(code);
        }
        self.metrics.entry("processes").or_insert_with(|| json!([]))
            .as_array_mut().expect("processes 由记录器维护").push(record);
        if process.timed_out {
            self.status = ToolStatus::TimedOut;
        } else if process.cancelled {
            self.status = ToolStatus::Cancelled;
        }
    }

    /// 保留原始 JSON 类型及失败报告；只有接受的报告才提供顶层便捷指标。
    pub fn report(&mut self, path: &Path, kind: &str, report: &Value, accepted: bool) {
        self.metrics.entry("validation_reports").or_insert_with(|| json!([]))
            .as_array_mut().expect("validation_reports 由记录器维护").push(json!({
                "input":path,"kind":kind,"accepted":accepted,"report":report,
            }));
        if accepted {
            for key in ["faces", "solids", "closed", "nodes", "cells", "min_sicn", "dimension",
                "bbox", "physical_groups", "units", "zones", "native_residual_limits"] {
                if let Some(value) = report.get(key) {
                    self.metrics.insert(key.into(), value.clone());
                }
            }
        }
    }

    /// 证据读取失败单独呈现，不替换原工具结论，也不静默忽略。
    pub fn evidence_error(&mut self, error: impl ToString) {
        self.metrics.entry("evidence_errors").or_insert_with(|| json!([]))
            .as_array_mut().expect("evidence_errors 由记录器维护").push(json!(error.to_string()));
    }

    /// 只有当前文件哈希与已接受的回读报告一致，才记录 verified=true。
    pub fn artifact(
        &mut self, root: &Path, path: &Path, kind: &str,
        producer_stage: Option<Stage>, fresh: bool, verified_digest: Option<&str>,
    ) {
        let record = (|| -> Result<Artifact> {
            let relative = path.canonicalize()?.strip_prefix(root.canonicalize()?)?
                .to_string_lossy().replace('\\', "/");
            let stamp = crate::validation::stamp(path)?;
            let verified = match verified_digest {
                Some(digest) if digest == stamp.digest => true,
                Some(_) => bail!("证据记录期间产物与已接受的回读报告不一致：{}", path.display()),
                None => false,
            };
            Ok(Artifact {
                path:relative, kind:kind.into(), size:stamp.bytes, sha256:stamp.digest,
                producer_stage:if fresh { producer_stage } else { None },
                verified, created_or_updated:fresh,
            })
        })();
        match record {
            Ok(record) => {
                if let Some(old) = self.artifacts.iter_mut().find(|old| old.path == record.path) {
                    *old = record;
                } else {
                    self.artifacts.push(record);
                }
            }
            Err(error) => {
                // 曾记录的产物如已改变，先撤销其验证标志，不能保留旧的通过证据。
                if let (Ok(path), Ok(root)) = (path.canonicalize(), root.canonicalize()) {
                    if let Ok(relative) = path.strip_prefix(root) {
                        let relative = relative.to_string_lossy().replace('\\', "/");
                        self.artifacts.retain(|old| old.path != relative);
                    }
                }
                self.evidence_error(format!("产物 {} 的结构化证据未记录：{error:#}", path.display()));
            }
        }
    }

    /// 不将只读回读误记为生成；沿用同一次调用已记录的快照来源。
    pub fn verify_artifact(&mut self, root: &Path, path: &Path, kind: &str, digest: &str) {
        let fresh = path.canonicalize().ok().zip(root.canonicalize().ok())
            .and_then(|(path, root)| path.strip_prefix(root).ok().map(|p| p.to_string_lossy().replace('\\', "/")))
            .and_then(|relative| self.artifacts.iter().find(|a| a.path == relative))
            .is_some_and(|artifact| artifact.created_or_updated);
        self.artifact(root, path, kind, self.stage, fresh, Some(digest));
    }

    /// 完整沿用旧入口格式化的文本，中断状态只来自明确的进程/取消分支。
    pub fn finish(&mut self, output: ToolOut) {
        if output.ok {
            self.status = ToolStatus::Succeeded;
        } else {
            if !matches!(self.status, ToolStatus::Cancelled | ToolStatus::TimedOut) {
                self.status = ToolStatus::Failed;
            }
            self.error = Some(output.content.clone());
        }
        self.message = output.content;
        if let Some(errors) = self.metrics.get("evidence_errors").and_then(Value::as_array) {
            for error in errors.iter().filter_map(Value::as_str) {
                self.message.push_str(&format!("\n结构化证据未完整记录：{error}"));
            }
        }
    }

    /// 结果目录使用既有 00_agent 常量；未知阶段明确归入 unknown，不新造阶段语义。
    pub fn persist(&self, root: &Path, run_id: &str) -> Result<PathBuf> {
        if !root.is_dir() {
            bail!("案例根目录不存在，不能保存结构化结果：{}", root.display());
        }
        let stage = match self.stage {
            Some(stage) => serde_json::to_value(stage)?.as_str().context("阶段编码不是字符串")?.to_owned(),
            None => "unknown".into(),
        };
        let directory = root.join(crate::store::DIR_AGENT).join("runs")
            .join(run_id).join("stages").join(stage);
        let resolved = crate::tools::common::paths::real_path(&directory);
        if !resolved.starts_with(crate::tools::common::paths::real_path(root)) {
            bail!("结构化结果目录通过链接越出当前案例：{}", directory.display());
        }
        std::fs::create_dir_all(&directory)?;
        let result = directory.join("result.json");
        crate::run_store::write_json(&result, &serde_json::to_value(self)?)?;
        Ok(result)
    }

    pub fn render(self) -> ToolOut {
        ToolOut { ok:self.status == ToolStatus::Succeeded, content:self.message }
    }
}

#[cfg(test)]
mod tests;
