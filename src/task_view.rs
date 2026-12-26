//! 当前案例的只读投影。没有持久化状态、发送回调或工作流推进权。
//! 执行状态表达“截至此证据的最后观察”，不代表 GUI 宿主此刻在线。
use crate::{pipeline::qflux, solver_job, tools::common::paths::real_path};
use anyhow::{ensure, Result};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

#[cfg(test)]
mod tests;

/// 任务键中不含 PID、排序位置或最近任务指针。迟到的厂商任务号不会改变原请求的身份。
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize)]
pub(crate) struct Key {
    pub case: PathBuf,
    #[serde(flatten)]
    pub origin: Origin,
}

#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub(crate) enum Origin {
    Gui {
        run_id: Option<String>,
        operation_id: Option<String>,
        host: Option<String>,
    },
    Background {
        job_id: String,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Execution {
    NotSent,
    Submitted,
    Queued,
    Running,
    CancelPending,
    Ended,
    Failed,
    TimedOut,
    Cancelled,
    ReviewRequired,
}

/// 列表显示的是本次观察到的进度问题，不能从整体验收冲突反推原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ResidualIssue {
    Missing,
    DifferentSteps,
}

/// 后台产物通过哈希和末步校验，不等于完成 GUI 的独立物理量签收。
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Acceptance {
    Unverified,
    BackgroundArtifactsVerified,
    GuiResultVerified,
    Conflict,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Next {
    Refresh,
    InspectEvidence,
    ViewResult,
}

#[derive(Debug, Serialize)]
pub(crate) struct Evidence {
    pub file: PathBuf,
    /// 此文件的实际修改时间，不拿当前时间替代缺失的提交或结束时间。
    pub modified_unix_ms: Option<u64>,
    /// 文件已发现但缺有效记录时，定位到具体证据；不暴露原始错误输出。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<&'static str>,
}

/// 只传递固定诊断和案例内相对位置，不透传错误栈、日志、厂商回信和命令。
#[derive(Debug, Serialize)]
pub(crate) struct ManualReview {
    pub file: PathBuf,
    pub reason: &'static str,
    pub next: &'static str,
}

/// 未知状态仍可保留短枚举名；拒绝把不可信的任意文本、凭据或错误串当成标签。
pub(crate) fn public_label(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    !s.is_empty()
        && s.len() <= 96
        && !lower.starts_with("sk-")
        && !lower.contains("-sk-")
        && !lower.contains("_sk-")
        && ![
            "secret",
            "token",
            "password",
            "passwd",
            "api_key",
            "apikey",
            "api-key",
            "bearer",
            "ghp_",
            "private_key",
        ]
        .iter()
        .any(|word| lower.contains(word))
        && !s.chars().any(char::is_control)
}

pub(crate) fn public_state(s: &str) -> Option<String> {
    (s.len() <= 32
        && public_label(s)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-')))
    .then(|| s.to_owned())
}

#[derive(Debug, Serialize)]
pub(crate) struct Task {
    pub key: Key,
    pub execution: Execution,
    pub raw_state: Option<String>,
    /// 仅来自可解析的本地作业记录；文件修改时间另列，不当作提交时间。
    pub submitted_at: Option<String>,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub submission: Option<String>,
    pub verified_native_task: Option<u64>,
    pub iteration: Option<u64>,
    /// 仅用于现有结果页，不改变只读 CLI 的字段契约和验收逻辑。
    #[serde(skip)]
    pub residual_issue: Option<ResidualIssue>,
    pub acceptance: Acceptance,
    pub native_images_verified: Option<bool>,
    pub evidence: Vec<Evidence>,
    pub note: Option<&'static str>,
    pub next: Next,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub manual_review: Option<ManualReview>,
}

impl Task {
    /// 默认值必须保守；任何未完成核验的记录都不会被当作运行中或已结束。
    pub fn new(case: &Path, origin: Origin) -> Self {
        Self {
            key: Key {
                case: case.to_owned(),
                origin,
            },
            execution: Execution::ReviewRequired,
            raw_state: None,
            submitted_at: None,
            started_at: None,
            ended_at: None,
            submission: None,
            verified_native_task: None,
            iteration: None,
            residual_issue: None,
            acceptance: Acceptance::Unverified,
            native_images_verified: None,
            evidence: vec![],
            note: None,
            next: Next::InspectEvidence,
            manual_review: None,
        }
    }

    /// 只公布案例相对文件名和修改时间，不转发日志、操作输出、整份配置或凭据。
    pub fn record(&mut self, relative: impl AsRef<Path>) {
        self.record_checked(relative, None);
    }

    pub fn record_checked(&mut self, relative: impl AsRef<Path>, problem: Option<&'static str>) {
        let file = relative.as_ref();
        if file
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| !public_label(name))
        {
            return;
        }
        let full = self.key.case.join(file);
        if real_path(&full) != full {
            return;
        }
        let time = full
            .symlink_metadata()
            .ok()
            .filter(|m| m.is_file())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| u64::try_from(d.as_millis()).ok());
        self.evidence.push(Evidence {
            file: file.to_owned(),
            modified_unix_ms: time,
            problem,
        });
    }

    /// 记录本次快照的首个阻断点。文件不存在也要告诉用户应核查哪个位置。
    pub fn review(&mut self, relative: impl AsRef<Path>, reason: &'static str) {
        let file = relative.as_ref().to_owned();
        if self.manual_review.is_some() {
            return;
        }
        let next = match self.key.origin {
            Origin::Gui { .. } => {
                "人工核查：核对原窗口、工程、操作回执与任务号；保留原件，勿删票或重投。"
            }
            Origin::Background { .. } => {
                "人工核查：核对原作业目录、状态记录与进程身份；保留日志及产物，勿重投。"
            }
        };
        // 已存在的文件标记到原证据；缺件只在指引中列出，不伪造文件与修改时间。
        if let Some(ev) = self.evidence.iter_mut().find(|ev| ev.file == file) {
            ev.problem.get_or_insert(reason);
        }
        self.manual_review = Some(ManualReview { file, reason, next });
        self.note = Some(reason);
    }

    /// T01 的“下一步”只有读操作，即使可核实为运行中也不授予停止权限。
    fn finish(&mut self) {
        use Execution::*;
        self.next = match (self.execution, self.acceptance) {
            _ if self.manual_review.is_some() && self.execution != CancelPending => {
                Next::InspectEvidence
            }
            (_, Acceptance::Conflict) | (ReviewRequired, _) => Next::InspectEvidence,
            (Ended, Acceptance::GuiResultVerified | Acceptance::BackgroundArtifactsVerified)
                if self.native_images_verified != Some(false) =>
            {
                Next::ViewResult
            }
            (Submitted | Queued | Running | CancelPending, _) => Next::Refresh,
            _ => Next::InspectEvidence,
        };
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Snapshot {
    pub case: PathBuf,
    pub tasks: Vec<Task>,
    pub truncated: bool,
    pub unreadable: usize,
    pub read_only: bool,
    pub executable: bool,
    pub auto_resubmit: bool,
}

/// 跨来源只并列、不去重；明确读取所选案例，不跟随 latest_job 或 GUI 最近任务。
pub(crate) fn snapshot(root: &Path) -> Result<Snapshot> {
    snapshot_with_jobs(root).map(|(view, _)| view)
}

/// 一次读盘同时生成任务快照和原后台面板所需的 PID、耗时、残差等字段。
/// 不从 latest 指针或第二次扫描拼接数据；附属信息不进入 CLI 和执行许可。
pub(crate) fn snapshot_with_jobs(root: &Path) -> Result<(Snapshot, Vec<solver_job::JobRow>)> {
    ensure!(
        !root.as_os_str().is_empty() && root.is_dir(),
        "案例根目录不存在"
    );
    let case = real_path(root);
    let mut view = Snapshot {
        case: case.clone(),
        tasks: vec![],
        truncated: false,
        unreadable: 0,
        read_only: true,
        executable: false,
        auto_resubmit: false,
    };
    if let Some(task) = qflux::tasks::project(&case) {
        if matches!(task.key.origin, Origin::Gui { run_id: None, .. }) {
            view.unreadable += 1;
        }
        view.tasks.push(task);
    }
    let mut jobs = Vec::new();
    solver_job::tasks::append(&case, &mut view, &mut jobs);
    for row in &mut view.tasks {
        row.finish();
    }
    Ok((view, jobs))
}

/// 离线入口在设置、模型和宿主加载之前返回，便于不依赖交互桌面的独立复验。
pub(crate) fn cli(args: &[std::ffi::OsString]) -> i32 {
    if let [root] = args {
        if let Ok(view) = snapshot(Path::new(root)) {
            if let Ok(text) = serde_json::to_string(&view) {
                println!("{text}");
                return 0;
            }
        }
    }
    println!(
        "{}",
        serde_json::json!({"read_only":true,"executable":false,"auto_resubmit":false,
        "error":"用法：--list-tasks 已存在的本机案例根目录"})
    );
    2
}
