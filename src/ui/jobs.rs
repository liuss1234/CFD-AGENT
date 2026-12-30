//! 结果页：GUI 和本机后台共享同一份只读快照。
//! 旧的后台中止/异常处置保留独立入口，不向 GUI 任务授予任何执行权限。

use super::*;
use crate::{
    solver_job::{state_label, JobRow},
    task_view::{self, Acceptance, Execution, Key, Next, Origin, Snapshot, Task},
};
use std::sync::mpsc::TryRecvError;

mod external;
mod guard;
mod view;
pub(super) use guard::Action;
use guard::Offer;

/// 后台刷新最短间隔从上次读取结束计时，大末场验算不会导致连续重扫。
const JOBS_AUTO_REFRESH_MS: u64 = 2000;
// 回信属于发起核查时的快照，键相同不表示证据仍然有效。
type InspectResult = (usize, Key, Result<serde_json::Value, String>);
pub(super) type ReadResult = Result<(Snapshot, Vec<JobRow>), &'static str>;

#[derive(Default)]
pub(super) struct TaskPanel {
    /// 请求时选中的目录。规范化路径由工作线程产生，UI 不查询文件系统。
    case: Option<PathBuf>,
    /// 只属于这个面板；不作为对话、操作、结果文件或历史记录的工作目录。
    review_root: Option<PathBuf>,
    picking_review: bool,
    rows: Arc<[Task]>,
    selected: Option<Key>,
    filter: view::TaskFilter,
    last_read: Option<String>,
    offer: Option<Offer>,
    /// 只在当前快照和选中任务下展开，不持久化核查状态。
    review_open: bool,
    truncated: bool,
    error: Option<&'static str>,
    pub(super) inspect_rx: Option<Receiver<InspectResult>>,
}

fn abnormal_state(state: &str) -> bool {
    matches!(state, "unknown" | "untracked")
}

impl App {
    /// 每个刷新使用独立的一次性通道。即使 A → B → A，先前 A 的接收端也已释放。
    pub(super) fn reset_job_panel(&mut self) {
        self.jobs_rx = None;
        self.clear_job_offer();
        self.jobs.clear();
        self.jobs_error = None;
        self.jobs_refreshed = None;
        self.jobs_unreadable = 0;
        self.jobs_inspect = None;
        self.task_panel = TaskPanel {
            case: self.case_dir.clone(),
            // 已发动作独立收尾，切换案例不丢接收端，也不借用新案例的目录。
            offer: self.task_panel.offer.take(),
            ..Default::default()
        };
    }

    pub(super) fn refresh_jobs(&mut self, force: bool) {
        let external = self.reviewing_case();
        self.request_job_read(force, move |root| {
            let (mut view, jobs) = task_view::snapshot_with_jobs(&root)
                .map_err(|_| "读取任务失败，请检查案例目录后刷新")?;
            if external && view.tasks.is_empty()
                && !root.join(crate::store::DIR_AGENT).is_dir()
                && !root.join(crate::tools::DIR_PROJECT).is_dir()
            {
                return Err("请选择原案例根目录，或只含一个 QFX 的 QSolver 输出目录（残差及末场在本层或 dat/，勿混放多批结果）。");
            }
            // 原生窗口单列，后台沿用最近提交在前；排序不参与身份判断或任务认领。
            view.tasks.sort_by(|a, b| {
                let local = |t: &Task| match t.key.origin {
                    Origin::Gui { .. } => 0,
                    Origin::Background { .. } => 1,
                    Origin::Direct { .. } => 2,
                    Origin::Standalone => 3,
                    Origin::Star { .. } => 4,
                };
                local(a)
                    .cmp(&local(b))
                    .then_with(|| b.submitted_at.cmp(&a.submitted_at))
            });
            Ok((view, jobs))
        });
    }

    /// 扫描、指纹和原生图校验均在工作线程完成。注入读取函数便于确定性验证迟到回复。
    pub(super) fn request_job_read(
        &mut self,
        force: bool,
        read: impl FnOnce(PathBuf) -> ReadResult + Send + 'static,
    ) {
        if self.task_panel.case != self.case_dir {
            self.reset_job_panel();
        }
        let Some(case) = self.task_panel.source().cloned() else {
            return;
        };
        if self.jobs_rx.is_some()
            || (!force
                && self
                    .jobs_refreshed
                    .is_some_and(|at| at.elapsed() < Duration::from_millis(JOBS_AUTO_REFRESH_MS)))
        {
            return;
        }
        self.jobs_refresh_count += 1;
        self.jobs_refreshed = Some(Instant::now());
        let (tx, rx) = std::sync::mpsc::channel();
        self.jobs_rx = Some(rx);
        // 创建线程失败时发送端也会释放，轮询统一显示读取失败，避免 UI panic。
        let _ = std::thread::Builder::new()
            .name("case-tasks".into())
            .spawn(move || {
                let _ = tx.send(read(case));
            });
    }

    pub(super) fn poll_jobs_list(&mut self) {
        if self.task_panel.case != self.case_dir
            || (self.view != View::Results
                && (self.reviewing_case() || self.task_panel.picking_review))
        {
            self.reset_job_panel();
            return;
        }
        if let Some(rx) = &self.task_panel.inspect_rx {
            match rx.try_recv() {
                Ok((revision, key, detail)) => {
                    self.task_panel.inspect_rx = None;
                    if revision == self.jobs_refresh_count && self.can_inspect(&key) {
                        if let Origin::Background { job_id } = key.origin {
                            self.jobs_inspect = Some((job_id, detail));
                        }
                    }
                }
                Err(TryRecvError::Disconnected) => self.task_panel.inspect_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        let Some(rx) = &self.jobs_rx else { return };
        let reply = match rx.try_recv() {
            Ok(v) => v,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("任务读取中断，请刷新"),
        };
        self.jobs_rx = None;
        self.jobs_refreshed = Some(Instant::now());
        self.clear_inspection();
        match reply {
            Ok((view, jobs)) => {
                self.jobs = jobs;
                self.jobs_unreadable = view.unreadable;
                self.task_panel.error = None;
                self.task_panel.truncated = view.truncated;
                self.task_panel.last_read =
                    Some(chrono::Local::now().format("%H:%M:%S").to_string());
                self.task_panel.rows = view.tasks.into();
                self.task_panel.select_visible();
                self.reconcile_job_offer();
            }
            Err(message) => {
                // 已失效的快照不得显示成当前任务或沿用其操作入口。
                self.clear_job_offer();
                self.jobs.clear();
                self.jobs_unreadable = 0;
                self.task_panel.rows = Default::default();
                self.task_panel.selected = None;
                self.task_panel.last_read = None;
                self.task_panel.truncated = false;
                self.task_panel.error = Some(message);
            }
        }
    }

    fn inspect_background(&mut self, key: &Key) {
        if !self.can_inspect(key) {
            return;
        }
        let revision = self.jobs_refresh_count;
        let Origin::Background { job_id } = &key.origin else {
            return;
        };
        let (key, id) = (key.clone(), job_id.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        self.jobs_inspect = None;
        self.task_panel.inspect_rx = Some(rx);
        std::thread::spawn(move || {
            let detail = crate::solver_job::inspect(&key.case, &id)
                .map_err(|_| "请核对原作业目录和状态文件".to_owned());
            let _ = tx.send((revision, key, detail));
        });
    }

    /// 后台扫描知识库并按预算预热 PDF，返回后替换列表；不阻塞界面。
    pub(super) fn start_kb_scan(&mut self) {
        if self.kb_docs_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::kb::list_docs_warm());
        });
        self.kb_docs_rx = Some(rx);
    }

    /// 取回后台知识库扫描结果（每帧调用）。
    pub(super) fn poll_kb_scan(&mut self) {
        let Some(rx) = &self.kb_docs_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(docs) => {
                self.kb_docs = docs;
                self.kb_docs_rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.kb_docs_rx = None,
        }
    }

    /// 结果页入口：任务和详情占用有上限的空间，下方仍是原来的预检与结果文件。
    pub(super) fn jobs_ui(&mut self, ui: &mut Ui) {
        self.poll_jobs_list();
        if self.jobs_refreshed.is_none() {
            self.refresh_jobs(false);
        }
        let pal = self.pal;
        let busy = self.jobs_rx.is_some();
        ui.horizontal_wrapped(|ui| {
            let compact = ui.available_width() < 520.;
            if compact {
                ui.spacing_mut().item_spacing.x = 5.;
                ui.spacing_mut().button_padding.x = 6.;
            }
            ui.heading("求解任务");
            let n = self.task_panel.rows.len();
            if n > 0 && !compact {
                ui.label(RichText::new(format!("{n} 项")).size(11.).color(pal.muted));
            }
            let resp = ui.add_enabled(
                !busy && self.task_panel.source().is_some(),
                egui::Button::new(if busy { "读取中…" } else { "刷新" }),
            );
            crate::harness::on(
                "h:chat.results.jobs.refresh",
                crate::harness::Role::Button,
                &resp,
                "刷新",
            );
            if resp.clicked() {
                self.refresh_jobs(true);
            }
            self.review_picker_ui(ui);
            if let Some(at) = &self.task_panel.last_read {
                let hint = if busy { "上次快照" } else { "读取于" };
                ui.label(
                    RichText::new(format!("{hint} {at}"))
                        .size(11.)
                        .color(pal.muted),
                )
                .on_hover_text("本机读取案例记录的时间，不是求解结束时间，也不代表宿主在线。");
            }
            if self.cfg.qflux.live_gui && !self.reviewing_case() {
                ui.label(
                    RichText::new("实时操作 QFLUX 窗口")
                        .size(10.5)
                        .color(pal.accent),
                )
                .on_hover_text("实时模式下不提交离线任务；切换模式不会隐藏已有任务。");
            }
        });
        if self.reviewing_case() {
            self.review_banner(ui);
        }
        if self.task_panel.source().is_none() {
            ui.label("请先创建或恢复案例，也可点“只读打开案例”核对已有任务。");
            return;
        }
        if let Some(error) = self.task_panel.error {
            view::line(ui, error, pal.err);
        } else if self.task_panel.rows.is_empty() {
            view::line(
                ui,
                if self.jobs_rx.is_some() {
                    "正在读取本案例的任务证据…"
                } else if self.jobs_unreadable > 0 || self.task_panel.truncated {
                    "未能确认任务列表是否完整，请核查原目录后刷新，勿重复提交。"
                } else {
                    "未发现原生窗口任务，暂无离线求解任务。"
                },
                pal.muted,
            );
        } else {
            self.task_list(ui);
        }
        if self.jobs_unreadable > 0 {
            view::line(
                ui,
                format!(
                    "{} 条任务记录无法完整读取，请核查原文件",
                    self.jobs_unreadable
                ),
                pal.warn,
            );
        }
        if self.task_panel.truncated {
            view::line(ui, "作业目录达到扫描上限，列表可能不完整。", pal.warn);
        }
        if let Some(message) = &self.jobs_error {
            view::line(ui, message, pal.err);
        }
        self.jobs_auto_refresh(ui.ctx());
    }

    /// 保留原后台处置入口，身份完整、来源为后台且状态匹配时才显示。GUI 不经此路径。
    fn background_actions(&mut self, ui: &mut Ui, task: &Task, job: &JobRow) {
        let pal = self.pal;
        let abnormal = Action::Resolve.eligible(task.execution, &job.state);
        if self.reviewing_case() || task.manual_review.is_some() {
            // 记录身份、监控状态或验收证据待核实时，唯一入口是只读人工核查。
            return;
        }
        if abnormal {
            view::line(
                ui,
                "状态不明（需核查） · 状态异常，请先核查原进程和产物",
                pal.warn,
            );
        }
        ui.horizontal_wrapped(|ui| {
            let busy = self.jobs_task.is_some() || self.jobs_rx.is_some();
            if Action::Stop.eligible(task.execution, &job.state) {
                let resp = ui.add_enabled(!busy, egui::Button::new("中止"));
                crate::harness::on(
                    &format!("h:chat.results.jobs.stop.{}", job.job_id),
                    crate::harness::Role::Button,
                    &resp,
                    "中止",
                );
                if resp.clicked() {
                    self.open_job_offer(Action::Stop);
                }
            }
            if abnormal {
                let inspect = ui.add_enabled(!busy, egui::Button::new("核查"));
                crate::harness::on(
                    &format!("h:chat.results.jobs.inspect.{}", job.job_id),
                    crate::harness::Role::Button,
                    &inspect,
                    "核查",
                );
                if inspect.clicked() {
                    self.inspect_background(&task.key);
                }
                let resolve = ui.add_enabled(!busy, egui::Button::new("标记为失败（保留产物）"));
                crate::harness::on(
                    &format!("h:chat.results.jobs.resolve.{}", job.job_id),
                    crate::harness::Role::Button,
                    &resolve,
                    "标记为失败",
                );
                if resolve.clicked() {
                    self.open_job_offer(Action::Resolve);
                }
            }
            let open = ui.button("打开任务目录");
            crate::harness::on(
                &format!("h:chat.results.jobs.open.{}", job.job_id),
                crate::harness::Role::Button,
                &open,
                "打开任务目录",
            );
            if open.clicked() {
                self.open_job_dir(job);
            }
        });
        if abnormal
            && self
                .jobs_inspect
                .as_ref()
                .is_some_and(|(id, _)| id == &job.job_id)
        {
            if let Some((_, detail)) = &self.jobs_inspect {
                let text = match detail {
                    Ok(value) => render_detail(value),
                    Err(error) => format!("核查失败：{error}"),
                };
                view::line(ui, text, pal.muted);
            }
        }
    }

    /// 仅展开受控说明或重新读取原件；不打开外部程序，不生成、修改或补发回执。
    fn review_ui(&mut self, ui: &mut Ui, task: &Task, review: &task_view::ManualReview) {
        let pal = self.pal;
        let busy = self.jobs_rx.is_some() || self.jobs_task.is_some();
        ui.horizontal_wrapped(|ui| {
            let toggle = ui.button(if self.task_panel.review_open {
                "收起核查"
            } else {
                "人工核查"
            });
            crate::harness::on(
                "h:chat.results.jobs.review",
                crate::harness::Role::Button,
                &toggle,
                "人工核查",
            );
            if toggle.clicked() {
                self.task_panel.review_open = !self.task_panel.review_open;
            }
            let refresh = ui.add_enabled(!busy, egui::Button::new("重新核查"));
            crate::harness::on(
                "h:chat.results.jobs.recheck",
                crate::harness::Role::Button,
                &refresh,
                "重新核查",
            );
            if refresh.clicked() && self.task_panel.selected.as_ref() == Some(&task.key) {
                self.refresh_jobs(true);
            }
            let copy = ui
                .add_enabled(!busy, egui::Button::new("复制核查摘要"))
                .on_hover_text("只复制状态、问题与核查建议，不含任务标识、路径、日志或配置。");
            crate::harness::on(
                "h:chat.results.jobs.copy_review",
                crate::harness::Role::Button,
                &copy,
                "复制核查摘要",
            );
            if copy.clicked() {
                ui.ctx().copy_text(view::review_summary(task, review));
                self.toast("已复制核查摘要，不含路径和日志".into(), false);
            }
        });
        view::line(
            ui,
            format!("{} · {}", review.file.display(), review.reason),
            pal.warn,
        );
        if let Some(hint) = &task.failure_hint {
            view::line(ui, hint.message(), pal.warn);
        }
        if self.task_panel.review_open {
            view::line(ui, review.next, pal.text);
            view::line(
                ui,
                "只读核查本地证据；修复原记录后点“重新核查”，不会启动计算。",
                pal.muted,
            );
        }
    }

    /// 打开任务目录：路径必须仍在当前案例内。
    fn open_job_dir(&mut self, job: &JobRow) {
        let case = self.case_dir.clone().unwrap_or_default();
        let allowed = crate::tools::common::paths::real_path(&case);
        let target = crate::tools::common::paths::real_path(&job.directory);
        if !target.starts_with(&allowed) {
            self.toast("任务目录不在当前案例内，已拒绝打开".into(), true);
            return;
        }
        if let Err(error) = crate::markdown::open_path(&target) {
            self.toast(format!("打开任务目录失败：{error}"), true);
        }
    }

    /// 只有结果页可见且有需要更新的任务才轮询；只看文件，不向 GUI 发状态请求。
    fn jobs_auto_refresh(&mut self, ctx: &egui::Context) {
        // 筛选只影响展示；隐藏的在途任务也必须继续更新。发起读取后及时收取结果。
        let watching = !self.reviewing_case()
            && !self.task_panel.review_open
            && self.task_panel.rows.iter().any(|t| t.next == Next::Refresh);
        if watching && self.task_panel.inspect_rx.is_none() {
            self.refresh_jobs(false);
        }
        if self.jobs_rx.is_some() || self.task_panel.inspect_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(100));
        } else if watching {
            ctx.request_repaint_after(Duration::from_millis(JOBS_AUTO_REFRESH_MS));
        }
    }

    /// 轮询中止/标记失败的后台结果（每帧调用，页签切走也能收尾）。
    pub(super) fn poll_jobs_task(&mut self) {
        let Some(rx) = &self.jobs_task else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(result) => result,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("操作回执中断，请核查原任务".to_owned()),
        };
        let same_case = self
            .task_panel
            .offer
            .as_ref()
            .is_none_or(|offer| self.case_dir.as_ref() == Some(&offer.request_case));
        self.jobs_task = None;
        self.clear_job_offer();
        if !same_case {
            // 旧案例只提示回执，不刷新或改写当前案例的列表、核查详情及错误。
            match result {
                Ok(message) => self.toast(format!("原案例：{message}"), false),
                Err(error) => self.toast(format!("原案例任务操作失败：{error}"), true),
            }
            return;
        }
        match result {
            Ok(message) => {
                self.jobs_error = None;
                self.toast(message, false);
            }
            Err(error) => {
                self.jobs_error = Some(error.clone());
                self.toast(format!("任务操作失败：{error}"), true);
            }
        }
        self.clear_inspection();
        self.jobs_rx = None;
        self.refresh_jobs(true);
    }

    /// 唯一的弹窗提交入口。这里重新核验选择、来源和资格，不复用绘制时的 enabled。
    fn confirm_job(&mut self, kind: Action, id: String) {
        if !self.can_confirm(kind, &id) {
            return;
        }
        match kind {
            Action::Stop => self.spawn_job_action("stop", id, String::new()),
            Action::Resolve if resolve_reason_valid(&self.jobs_resolve_reason) => {
                self.spawn_job_action("resolve", id, self.jobs_resolve_reason.trim().to_string());
            }
            Action::Resolve => {}
        }
    }

    /// 原后台工作线程入口。结果页只能经 confirm_job，不能按列表编号直接发起动作。
    pub(super) fn spawn_job_action(
        &mut self,
        action: &'static str,
        job_id: String,
        reason: String,
    ) {
        if self.reviewing_case() || self.jobs_task.is_some() || self.jobs_rx.is_some() {
            return;
        }
        let Some(case) = self.case_dir.clone() else {
            self.toast("请先创建或恢复案例".into(), true);
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let id = job_id;
        let offer = self.task_panel.offer.clone();
        std::thread::spawn(move || {
            // 结果页发出的动作使用确认时的规范目录。复读不通过就只返回原因。
            let case = if let Some(target) = offer {
                if let Err(error) = target.recheck(action, &id) {
                    let _ = tx.send(Err(error));
                    return;
                }
                target.key.case
            } else {
                case
            };
            let result = match action {
                "stop" => crate::solver_job::stop(&case, &id).map(|state| {
                    let message = state["notice"]
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("已中止 {id}（状态 {}）", state["state"]));
                    format!("{message}；任务目录、日志与末场保留，不会自动重投")
                }),
                "resolve" => crate::solver_job::resolve_failed(&case, &id, &reason)
                    .map(|_| format!("已将 {id} 标记为失败（保留产物）")),
                _ => Err(anyhow::anyhow!("未知的后台操作")),
            };
            let _ = tx.send(result.map_err(|error| format!("{error:#}")));
        });
        self.jobs_task = Some(rx);
    }

    /// 中止二次确认：展示 job_id 与目录，明确不删除结果、不自动重算。
    pub(super) fn stop_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(job_id) = self.jobs_pending_stop.clone() else {
            return;
        };
        let pal = self.pal;
        let directory = self
            .task_panel
            .offer
            .as_ref()
            .map(|offer| offer.directory.display().to_string())
            .unwrap_or_else(|| "操作已失效".into());
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Window::new("确认中止任务")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(format!("任务编号：{job_id}"));
                ui.label(
                    RichText::new(format!("任务目录：{directory}"))
                        .size(10.5)
                        .color(pal.muted),
                );
                ui.label("中止只结束本任务的监督进程与 QSolver 进程树；不删除结果，不会自动重算。");
                if self.jobs_task.is_some() {
                    ui.label(RichText::new("正在中止…").color(pal.accent));
                } else if self.jobs_rx.is_some() {
                    ui.label("正在刷新，暂不能确认");
                }
                ui.horizontal(|ui| {
                    let confirm = ui.add_enabled(
                        self.can_confirm(Action::Stop, &job_id),
                        egui::Button::new("确认中止"),
                    );
                    crate::harness::on(
                        "h:chat.results.jobs.stop_confirm.confirm",
                        crate::harness::Role::Button,
                        &confirm,
                        "确认中止",
                    );
                    if confirm.clicked() {
                        confirmed = true;
                    }
                    let cancel =
                        ui.add_enabled(self.jobs_task.is_none(), egui::Button::new("取消"));
                    crate::harness::on(
                        "h:chat.results.jobs.stop_confirm.cancel",
                        crate::harness::Role::Button,
                        &cancel,
                        "取消",
                    );
                    if cancel.clicked() {
                        cancelled = true;
                    }
                });
            });
        if confirmed {
            self.confirm_job(Action::Stop, job_id);
        } else if cancelled {
            self.clear_job_offer();
        }
    }

    /// 「标记为失败」确认：原因必填，1-200 字。
    pub(super) fn resolve_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(job_id) = self.jobs_pending_resolve.clone() else {
            return;
        };
        let pal = self.pal;
        let directory = self
            .task_panel
            .offer
            .as_ref()
            .map(|offer| offer.directory.display().to_string())
            .unwrap_or_else(|| "操作已失效".into());
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Window::new("标记为失败（保留产物）")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(format!("任务编号：{job_id}"));
                ui.label(
                    RichText::new(format!("任务目录：{directory}"))
                        .size(10.5)
                        .color(pal.muted),
                );
                ui.label("只把异常记录收口为失败，不删除、不移动任何文件，也不启动或结束进程。");
                ui.label(
                    RichText::new("失败原因（必填，1-200 字）")
                        .size(10.5)
                        .color(pal.muted),
                );
                let input = ui.add_enabled(
                    self.jobs_task.is_none(),
                    egui::TextEdit::singleline(&mut self.jobs_resolve_reason)
                        .desired_width(ui.available_width())
                        .hint_text("例如：求解进程异常退出，产物需人工核查"),
                );
                crate::harness::on_val(
                    "h:chat.results.jobs.resolve_reason",
                    crate::harness::Role::Input,
                    &input,
                    "失败原因",
                    &self.jobs_resolve_reason,
                );
                let length = self.jobs_resolve_reason.trim().chars().count();
                let valid = resolve_reason_valid(&self.jobs_resolve_reason);
                if self.jobs_task.is_some() {
                    ui.label(RichText::new("正在标记失败…").color(pal.accent));
                } else if self.jobs_rx.is_some() {
                    ui.label("正在刷新，暂不能确认");
                } else if !valid {
                    ui.label(
                        RichText::new(format!("当前 {length} 字，必须为 1-200 字"))
                            .size(10.0)
                            .color(pal.accent),
                    );
                }
                ui.horizontal(|ui| {
                    let confirm = ui.add_enabled(
                        valid && self.can_confirm(Action::Resolve, &job_id),
                        egui::Button::new("确认标记失败"),
                    );
                    crate::harness::on(
                        "h:chat.results.jobs.resolve_confirm.confirm",
                        crate::harness::Role::Button,
                        &confirm,
                        "确认标记失败",
                    );
                    if confirm.clicked() {
                        confirmed = true;
                    }
                    let cancel =
                        ui.add_enabled(self.jobs_task.is_none(), egui::Button::new("取消"));
                    crate::harness::on(
                        "h:chat.results.jobs.resolve_confirm.cancel",
                        crate::harness::Role::Button,
                        &cancel,
                        "取消",
                    );
                    if cancel.clicked() {
                        cancelled = true;
                    }
                });
            });
        if confirmed {
            self.confirm_job(Action::Resolve, job_id);
        } else if cancelled {
            self.clear_job_offer();
        }
    }
}

/// 标记失败的原因校验：去空白后 1-200 字，与工具侧规则一致。
pub(super) fn resolve_reason_valid(reason: &str) -> bool {
    let length = reason.trim().chars().count();
    (1..=200).contains(&length)
}

/// 核查详情：只渲染只读字段，不输出 token 或完整 state.json。
fn render_detail(value: &serde_json::Value) -> String {
    let alive = |key: &str| value[key].as_bool().unwrap_or(false);
    let mut lines = vec![
        format!(
            "状态：{}（{}）",
            value["state"].as_str().unwrap_or("?"),
            state_label(value["state"].as_str().unwrap_or(""))
        ),
        format!(
            "监督进程：{}（{}）；求解进程：{}（{}）",
            value["worker_pid"],
            if alive("worker_alive") {
                "存活"
            } else {
                "已退出"
            },
            value["pid"],
            if alive("pid_alive") {
                "存活"
            } else {
                "已退出"
            },
        ),
        format!(
            "提交：{}    开始：{}    结束：{}",
            value["submitted"].as_str().unwrap_or("—"),
            value["started"].as_str().unwrap_or("—"),
            value["ended"].as_str().unwrap_or("—"),
        ),
    ];
    if let Some(files) = value["files"].as_object() {
        for name in ["stdout.log", "stderr.log", "worker.log", "timeline.txt"] {
            if let Some(file) = files.get(name) {
                lines.push(format!(
                    "{name}：{}（{} 字节）",
                    if file["exists"].as_bool().unwrap_or(false) {
                        "存在"
                    } else {
                        "缺失"
                    },
                    file["size"].as_u64().unwrap_or(0)
                ));
            }
        }
        if let Some(field) = files.get("field") {
            if field["exists"].as_bool() == Some(true) {
                let step = field["iteration"]
                    .as_u64()
                    .map(|n| format!("步 {n}"))
                    .unwrap_or_else(|| "步号未知".into());
                lines.push(format!(
                    "末场：{}（{step}）",
                    field["path"].as_str().unwrap_or("—")
                ));
            } else {
                lines.push("末场：未发现".into());
            }
        }
    }
    if let Some(rows) = value["progress"].as_array() {
        if let Some(first) = rows.first() {
            if let Some(values) = first["values"].as_object() {
                let residual = values
                    .iter()
                    .filter_map(|(name, value)| value.as_f64().map(|v| format!("{name}={v:.3e}")))
                    .collect::<Vec<_>>()
                    .join("  ");
                lines.push(format!("最近残差：{residual}"));
            }
        }
    }
    // 不把日志、配置和原始错误串附加到任务详情。
    lines.join("\n")
}
