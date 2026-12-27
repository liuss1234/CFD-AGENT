//! 后台原有二次确认的适用范围；不为原生窗口或任务列表添加执行能力。
use super::*;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::ui) enum Action {
    Stop,
    Resolve,
}

impl Action {
    /// 不能把来源不明、进程身份未核实的 running 当作可中止的 running。
    pub(super) fn eligible(self, execution: Execution, state: &str) -> bool {
        match self {
            Self::Stop => matches!(
                (execution, state),
                (Execution::Queued, "queued") | (Execution::Running, "running")
            ),
            Self::Resolve => execution == Execution::ReviewRequired && abnormal_state(state),
        }
    }
}

/// 确认期间固定请求目录、规范化任务键及原目录，防止同号串用。
/// 提交时间仅作额外的失效条件，不能用时间推测任务归属。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Offer {
    pub(super) request_case: PathBuf,
    pub(super) key: Key,
    pub(super) directory: PathBuf,
    submitted: Option<String>,
    kind: Action,
}

impl Offer {
    /// 点击确认后仍在后台线程复读当前记录，不在 UI 线程访问磁盘或等待进程。
    /// 此处只会提前拒绝，实际动作仍经过原后端的身份、终态与进程保护。
    pub(super) fn recheck(&self, action: &str, id: &str) -> Result<(), String> {
        use crate::tools::common::paths::real_path;
        let changed = || "操作已失效，请刷新后重新核查任务".to_owned();
        if !matches!(&self.key.origin, Origin::Background { job_id } if job_id == id)
            || real_path(&self.request_case) != self.key.case
            || real_path(&self.directory) != self.directory
        {
            return Err(changed());
        }
        let detail = crate::solver_job::inspect(&self.key.case, id).map_err(|_| changed())?;
        let state = detail["state"].as_str().ok_or_else(changed)?;
        let allowed = match (self.kind, action) {
            (Action::Stop, "stop") => {
                matches!(state, "queued" | "running") && detail["identity_warning"] == false
            }
            (Action::Resolve, "resolve") => {
                state == "unknown"
                    && detail["recorded_state"] == "unknown"
                    && detail["worker_alive"] == false
                    && detail["pid_alive"] == false
            }
            _ => false,
        };
        if !allowed
            || self
                .submitted
                .as_deref()
                .is_some_and(|at| detail["submitted"] != at)
        {
            return Err(changed());
        }
        Ok(())
    }
}

impl App {
    /// 读详情、生成提示、刷新和确认都使用同一份后台附属记录，不按短编号单独查找。
    pub(super) fn background_job(&self, key: &Key) -> Option<&JobRow> {
        let Origin::Background { job_id } = &key.origin else {
            return None;
        };
        let directory = key
            .case
            .join(crate::tools::DIR_PROJECT)
            .join("qflux_runs")
            .join(format!("job-{job_id}"));
        self.jobs
            .iter()
            .find(|j| &j.job_id == job_id && j.directory == directory)
    }

    fn current_offer(&self, kind: Action) -> Option<Offer> {
        let panel = &self.task_panel;
        if self.reviewing_case() || panel.error.is_some() || panel.case != self.case_dir {
            return None;
        }
        let key = panel.selected.as_ref()?;
        let task = panel.rows.iter().find(|t| &t.key == key)?;
        let job = self.background_job(key)?;
        if task.manual_review.is_some() || !kind.eligible(task.execution, &job.state) {
            return None;
        }
        Some(Offer {
            kind,
            key: key.clone(),
            request_case: self.case_dir.clone()?,
            directory: job.directory.clone(),
            submitted: task.submitted_at.clone(),
        })
    }

    pub(super) fn open_job_offer(&mut self, kind: Action) {
        if self.jobs_task.is_some() || self.jobs_rx.is_some() {
            return;
        }
        self.clear_job_offer();
        let Some(offer) = self.current_offer(kind) else {
            return;
        };
        let Origin::Background { job_id } = &offer.key.origin else {
            return;
        };
        match kind {
            Action::Stop => self.jobs_pending_stop = Some(job_id.clone()),
            Action::Resolve => self.jobs_pending_resolve = Some(job_id.clone()),
        }
        self.task_panel.offer = Some(offer);
    }

    /// 尚未发送才允许撤销。发送后的弹窗和接收端必须一直保留到回执收尾。
    pub(super) fn clear_job_offer(&mut self) {
        if self.jobs_task.is_some() {
            return;
        }
        self.task_panel.offer = None;
        self.jobs_pending_stop = None;
        self.jobs_pending_resolve = None;
        self.jobs_resolve_reason.clear();
    }

    pub(super) fn reconcile_job_offer(&mut self) {
        if let Some(offer) = &self.task_panel.offer {
            if self.current_offer(offer.kind).as_ref() != Some(offer) {
                self.clear_job_offer();
            }
        }
    }

    /// 刷新未返回时保留待确认视图和输入，但不沿用上一份快照的操作资格。
    pub(in crate::ui) fn can_confirm(&self, kind: Action, id: &str) -> bool {
        if self.jobs_task.is_some() || self.jobs_rx.is_some() {
            return false;
        }
        let Some(offer) = &self.task_panel.offer else {
            return false;
        };
        let pending = match kind {
            Action::Stop => self.jobs_pending_stop.as_deref(),
            Action::Resolve => self.jobs_pending_resolve.as_deref(),
        };
        pending == Some(id)
            && matches!(&offer.key.origin, Origin::Background { job_id } if job_id == id)
            && self.current_offer(kind).as_ref() == Some(offer)
    }

    pub(super) fn select_task(&mut self, key: &Key) {
        if self.task_panel.selected.as_ref() != Some(key) {
            self.clear_job_offer();
            self.clear_inspection();
            self.task_panel.selected = Some(key.clone());
        }
    }

    /// 失效时同时断开旧通道和清除已到达内容，避免同键旧消息后来覆盖新核查。
    pub(super) fn clear_inspection(&mut self) {
        self.task_panel.review_open = false;
        self.task_panel.inspect_rx = None;
        self.jobs_inspect = None;
    }

    pub(super) fn can_inspect(&self, key: &Key) -> bool {
        self.jobs_rx.is_none()
            && self
                .current_offer(Action::Resolve)
                .is_some_and(|v| v.key == *key)
    }
}

/// 仅复读夹具验证确认时的最后一道保护，不调用停止或标记失败函数。
#[test]
fn disk_recheck_rejects_replaced_or_completed_record_before_dispatch() {
    let request_case = std::env::temp_dir().join(crate::run_store::unique_id());
    std::fs::create_dir_all(&request_case).unwrap();
    let case = crate::tools::common::paths::real_path(&request_case);
    let directory = case
        .join(crate::tools::DIR_PROJECT)
        // 与后台 state.json 的逐字路径校验一致，不在 Windows 夹具中混入斜杠。
        .join("qflux_runs")
        .join("job-1");
    std::fs::create_dir_all(&directory).unwrap();
    let target = Offer {
        key: Key {
            case,
            origin: Origin::Background {
                job_id: "1".to_owned(),
            },
        },
        request_case,
        directory,
        submitted: Some("2026-12-15 09:00:00".into()),
        kind: Action::Resolve,
    };
    let path = target.directory.join("state.json");
    let set = |state: &str, at: &str| {
        crate::run_store::write_json(
            &path,
            &serde_json::json!({
                "job_id":"1","directory":target.directory,"state":state,"submitted":at
            }),
        )
        .unwrap();
    };
    set("unknown", "2026-12-15 09:00:00");
    assert!(target.recheck("resolve", "1").is_ok());
    assert!(target.recheck("stop", "1").is_err());
    assert!(target.recheck("resolve", "2").is_err());
    set("unknown", "2026-12-15 10:00:00");
    assert!(target.recheck("resolve", "1").is_err());
    set("finished", "2026-12-15 09:00:00");
    assert!(target.recheck("resolve", "1").is_err());
    std::fs::remove_dir_all(&target.request_case).unwrap();
    assert!(target.recheck("resolve", "1").is_err());
}
