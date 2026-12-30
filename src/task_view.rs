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
    Star { job_id: String },
    Background {
        job_id: String,
    },
    /// 仅原始文件，不存在可认领的 Agent 作业编号。
    Standalone,
    /// run_store 的直算批次不属于后台 worker，绝不按 job_id 处置。
    Direct {
        run_id: String,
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
    StarFieldVerified,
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

/// 只从重新审计通过的 GUI 结果中摘取，绝不把后台退出码当作物理量签收。
#[derive(Debug, Serialize)]
pub(crate) struct VerifiedMetrics {
    pub pressure_drop_pa: f64,
    pub mass_imbalance_pct: f64,
    pub residual_limit: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conditions: Option<ReferenceConditions>,
}

/// 来自同一份签收工况的数值白名单。路径、备注、脚本和自由文本不进入核对单。
#[derive(Debug, Serialize)]
pub(crate) struct ReferenceConditions {
    pub size_m: [f64; 3],
    pub cells: u64,
    pub density_kg_m3: f64,
    pub viscosity_pa_s: f64,
    pub inlet_m_s: f64,
    pub outlet_gauge_pa: f64,
}

/// 数值来自同一监测表的末十个连续步。不是判定是否稳定的通用阈值。
#[derive(Debug, Serialize)]
pub(crate) struct MonitorWindow {
    pub file: String,
    pub column: &'static str,
    pub last: f64,
    pub span_pct: f64,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_hint: Option<qflux::FailureHint>,
    pub iteration: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_residual: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verified_metrics: Option<VerifiedMetrics>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub last_ten: Vec<MonitorWindow>,
    /// Independent advisory finding; never changes execution, signatures or action rights.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fan_diagnosis: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub star_field: Option<serde_json::Value>,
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
            failure_hint: None,
            iteration: None,
            max_residual: None,
            verified_metrics: None,
            last_ten: vec![],
            fan_diagnosis: None,
            star_field: None,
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
            Origin::Star { .. } => "核对 STAR 任务与独立重开记录；不得按 QFlux 任务处置。",
            Origin::Standalone => "人工核查：核对 QFX、求解日志、同一步残差与实际 DAT，勿混用或重投。",
            Origin::Direct { .. } => {
                "人工核查：核对本批次 run.json、core/data、退出记录与末场。前处理就绪不是求解成功，勿重投。"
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

    /// 复用的是核对方法与对照值，不是结果文件或重新提交的许可。
    pub fn reference(&self) -> Option<String> {
        if self.next != Next::ViewResult || self.acceptance != Acceptance::GuiResultVerified {
            return None;
        }
        let m = self.verified_metrics.as_ref()?;
        let c = m.conditions.as_ref()?;
        let [x, y, z] = c.size_m;
        Some(format!(
            "同工况对照 · 第 {} 步：静压差 {:.6} Pa，质量不平衡 {:.4e}%，最大残差 {:.4e}（限值 {:.2e}）。\n包围盒 {x:.6} × {y:.6} × {z:.6} m · {} 个单元 · 入口 {} m/s · 出口表压 {} Pa\n密度 {} kg/m³ · 动力黏度 {} Pa·s。先核对几何尺寸、网格与单位、物性、边界和离散格式，再比较同末步残差、质量守恒与压差。不同工况须重新验收，以上数值不是通用阈值。",
            self.iteration?, m.pressure_drop_pa, m.mass_imbalance_pct, self.max_residual?, m.residual_limit,
            c.cells, c.inlet_m_s, c.outlet_gauge_pa, c.density_kg_m3, c.viscosity_pa_s,
        ))
    }

    /// T01 的“下一步”只有读操作，即使可核实为运行中也不授予停止权限。
    pub(crate) fn finish(&mut self) {
        use Execution::*;
        self.next = match (self.execution, self.acceptance) {
            _ if self.manual_review.is_some() && self.execution != CancelPending => {
                Next::InspectEvidence
            }
            (_, Acceptance::Conflict) | (ReviewRequired, _) => Next::InspectEvidence,
            (Ended, Acceptance::GuiResultVerified | Acceptance::BackgroundArtifactsVerified | Acceptance::StarFieldVerified)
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
    if view.tasks.is_empty() && view.unreadable == 0 && !view.truncated {
        match solver_job::standalone::observe(&case) {
            Ok(Some(row)) => view.tasks.push(row),
            Ok(None) => {}
            Err(_) => view.unreadable += 1,
        }
    }
    crate::star::append(&case, &mut view);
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
