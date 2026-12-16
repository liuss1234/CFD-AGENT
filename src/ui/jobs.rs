//! 结果页「求解任务」面板：只读任务视图、中止与异常处置。
//!
//! 边界：面板不提交任务、不写 `state.json`；中止与标记失败通过 `solver_job` 的
//! 显式接口执行，只读操作只取 `state.json` 与残差文件尾部。

use super::*;
use crate::solver_job::{state_label, JobRow};
use std::sync::mpsc::TryRecvError;

/// 标题里 job_id 的显示上限：超长编号截断，避免 440px 下横向溢出。
const JOB_TITLE_ID_CHARS: usize = 26;

fn short_id(id: &str) -> String {
    if id.chars().count() <= JOB_TITLE_ID_CHARS {
        return id.to_string();
    }
    let cut: String = id.chars().take(JOB_TITLE_ID_CHARS - 1).collect();
    format!("{cut}…")
}

/// 自动刷新最短间隔：2 秒，避免轮询拖慢界面。
const JOBS_AUTO_REFRESH_MS: u64 = 2000;
/// 面板最大高度，超出后在面板内部滚动。
const JOBS_PANEL_MAX_H: f32 = 260.0;

fn abnormal_state(state: &str) -> bool {
    matches!(state, "unknown" | "untracked")
}

fn stoppable(state: &str) -> bool {
    matches!(state, "queued" | "running")
}

impl App {
    /// 刷新任务列表；`force=false` 时受 2 秒节流限制。
    ///
    /// 目录扫描与残差读取放在后台线程，UI 线程只取回结果，避免长案例卡顿。
    pub(super) fn refresh_jobs(&mut self, force: bool) {
        if !force
            && self
                .jobs_refreshed
                .is_some_and(|at| at.elapsed() < Duration::from_millis(JOBS_AUTO_REFRESH_MS))
        {
            return;
        }
        self.jobs_refreshed = Some(Instant::now());
        self.jobs_refresh_count += 1;
        let Some(case) = self.case_dir.clone() else {
            self.jobs.clear();
            self.jobs_unreadable = 0;
            return;
        };
        if self.jobs_rx.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::solver_job::list(&case));
        });
        self.jobs_rx = Some(rx);
    }

    /// 取回后台任务列表（每帧调用；未就绪时保持上一份结果）。
    pub(super) fn poll_jobs_list(&mut self) {
        let Some(rx) = &self.jobs_rx else {
            return;
        };
        match rx.try_recv() {
            Ok(list) => {
                self.jobs = list.rows;
                self.jobs_unreadable = list.unreadable;
                if self.jobs_expanded.is_none() {
                    self.jobs_expanded = self.jobs.first().map(|job| job.job_id.clone());
                }
                self.jobs_rx = None;
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.jobs_rx = None,
        }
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

    /// 结果页顶部区块：状态、进度、模式引导与异常处置入口。
    pub(super) fn jobs_ui(&mut self, ui: &mut Ui) {
        // 先取回后台列表，保证渲染看到的是最新一次读取结果。
        self.poll_jobs_list();
        let pal = self.pal;
        ui.horizontal(|ui| {
            ui.heading("求解任务");
            let resp = ui.button("刷新");
            crate::harness::on(
                "h:chat.results.jobs.refresh",
                crate::harness::Role::Button,
                &resp,
                "刷新",
            );
            if resp.clicked() {
                self.refresh_jobs(true);
            }
            ui.label(
                RichText::new("只读视图")
                    .size(9.5)
                    .color(pal.muted),
            );
        });
        if self.cfg.qflux.live_gui {
            ui.label(
                RichText::new(
                    "当前为实时 GUI 模式，不能提交离线任务；如需后台求解，请在设置关闭「实时操作 QFLUX 窗口」",
                )
                .size(10.5)
                .color(pal.accent),
            )
            .on_hover_text("设置项名称：实时操作 QFLUX 窗口");
        }
        if self.case_dir.is_none() {
            ui.label("请先创建或恢复案例，之后可在这里查看本案例的求解任务。");
            return;
        }
        self.evidence_ui(ui);
        ui.separator();
        if self.jobs.is_empty() {
            ui.label(
                RichText::new("本案例暂无离线求解任务。任务仍由对话或 qflux_job 发起。")
                    .size(11.0)
                    .color(pal.muted),
            );
        }
        let jobs = self.jobs.clone();
        ScrollArea::vertical()
            .id_salt("jobs-panel")
            .max_height(JOBS_PANEL_MAX_H)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for job in jobs.iter() {
                    let expanded = self.jobs_expanded.as_deref() == Some(job.job_id.as_str());
                    self.job_card(ui, job, expanded);
                }
            });
        if self.jobs_unreadable > 0 {
            ui.label(
                RichText::new(format!("{} 个任务记录无法读取", self.jobs_unreadable))
                    .size(10.0)
                    .color(pal.accent),
            );
        }
        if let Some(error) = &self.jobs_error {
            ui.label(RichText::new(error).size(10.0).color(pal.accent));
        }
        self.jobs_auto_refresh(ui.ctx());
    }

    /// 单条任务卡片；最新任务默认展开，其余折叠。
    fn job_card(&mut self, ui: &mut Ui, job: &JobRow, expanded: bool) {
        let pal = self.pal;
        let abnormal = abnormal_state(&job.state);
        let title = format!(
            "{} · {}{}",
            short_id(&job.job_id),
            state_label(&job.state),
            if abnormal { "（需核查）" } else { "" }
        );
        if abnormal {
            ui.label(
                RichText::new("该任务状态异常：先核查记录与产物，再决定标记失败。")
                    .size(10.0)
                    .color(pal.accent),
            );
        }
        let header = egui::CollapsingHeader::new(RichText::new(title).size(11.5).color(
            if abnormal {
                pal.accent
            } else {
                pal.text
            },
        ))
        .id_salt(("job-item", &job.job_id))
        .default_open(expanded)
        .show(ui, |ui| {
            ui.add(
                egui::Label::new(RichText::new(format!(
                    "PID：{}    提交：{}",
                    job.pid
                        .map(|pid| pid.to_string())
                        .unwrap_or_else(|| "未启动".into()),
                    if job.submitted.is_empty() {
                        "未知"
                    } else {
                        job.submitted.as_str()
                    }
                ))
                .size(10.0)
                .color(pal.muted)).wrap(),
            );
            let elapsed = job
                .elapsed_s
                .map(|value| format!("{:.0} 秒", value))
                .unwrap_or_else(|| "—".into());
            ui.add(
                egui::Label::new(RichText::new(format!(
                    "耗时：{}    当前迭代：{}",
                    elapsed,
                    job.iteration
                        .map(|step| step.to_string())
                        .unwrap_or_else(|| "—".into())
                ))
                .size(10.0)
                .color(pal.muted)).wrap(),
            );
            if job.residual.is_empty() {
                ui.label(RichText::new("最新残差：暂无").size(10.0).color(pal.muted));
            } else {
                let text = job
                    .residual
                    .iter()
                    .map(|(name, value)| format!("{name}={value:.3e}"))
                    .collect::<Vec<_>>()
                    .join("  ");
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("最新残差：{text}"))
                            .size(10.0)
                            .color(pal.muted),
                    )
                    .wrap(),
                );
            }
            let converged = match job.residual_converged {
                Some(true) => "残差收敛标记：已收敛",
                Some(false) => "残差收敛标记：未收敛",
                None => "残差收敛标记：—",
            };
            ui.add(egui::Label::new(RichText::new(converged).size(10.0).color(pal.muted)).wrap());
            if let Some(warning) = &job.warning {
                ui.add(egui::Label::new(RichText::new(warning).size(10.0).color(pal.accent)).wrap());
            }
            if let Some(error) = &job.error {
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("错误：{}", error.chars().take(200).collect::<String>()))
                            .size(10.0)
                            .color(pal.accent),
                    )
                    .wrap(),
                );
            }
            ui.horizontal(|ui| {
                let busy = self.jobs_task.is_some();
                if stoppable(&job.state) {
                    let resp = ui.add_enabled(!busy, egui::Button::new("中止"));
                    crate::harness::on(
                        &format!("h:chat.results.jobs.stop.{}", job.job_id),
                        crate::harness::Role::Button,
                        &resp,
                        "中止",
                    );
                    if resp.clicked() {
                        self.jobs_pending_stop = Some(job.job_id.clone());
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
                        let case = self.case_dir.clone().unwrap_or_default();
                        self.jobs_inspect = Some((
                            job.job_id.clone(),
                            crate::solver_job::inspect(&case, &job.job_id)
                                .map_err(|error| format!("{error:#}")),
                        ));
                    }
                    let resolve = ui.add_enabled(!busy, egui::Button::new("标记为失败（保留产物）"));
                    crate::harness::on(
                        &format!("h:chat.results.jobs.resolve.{}", job.job_id),
                        crate::harness::Role::Button,
                        &resolve,
                        "标记为失败",
                    );
                    if resolve.clicked() {
                        self.jobs_pending_resolve = Some(job.job_id.clone());
                        self.jobs_resolve_reason.clear();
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
            if self
                .jobs_inspect
                .as_ref()
                .is_some_and(|(id, _)| id == &job.job_id)
            {
                if let Some((_, detail)) = &self.jobs_inspect {
                    let text = match detail {
                        Ok(value) => render_detail(value),
                        Err(error) => format!("核查失败：{error}"),
                    };
                    ui.label(
                        RichText::new(text)
                            .size(9.5)
                            .color(pal.muted)
                            .monospace(),
                    );
                }
            }
        });
        crate::harness::on(
            &format!("h:chat.results.jobs.item.{}", job.job_id),
            crate::harness::Role::Collapse,
            &header.header_response,
            &job.job_id,
        );
        ui.add_space(3.0);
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

    /// 页面可见且存在非终态任务时自动刷新；离开页面后不再调用。
    fn jobs_auto_refresh(&mut self, ctx: &egui::Context) {
        if !self
            .jobs
            .iter()
            .any(|job| stoppable(&job.state))
        {
            return;
        }
        self.refresh_jobs(false);
        ctx.request_repaint_after(Duration::from_millis(JOBS_AUTO_REFRESH_MS));
    }

    /// 轮询中止/标记失败的后台结果（每帧调用，页签切走也能收尾）。
    pub(super) fn poll_jobs_task(&mut self) {
        let Some(rx) = &self.jobs_task else {
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                self.jobs_task = None;
                self.jobs_pending_stop = None;
                self.jobs_pending_resolve = None;
                self.jobs_resolve_reason.clear();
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
                // 结果可能改变状态，强制刷新一次。
                self.jobs_inspect = None;
                self.refresh_jobs(true);
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => self.jobs_task = None,
        }
    }

    pub(super) fn spawn_job_action(&mut self, action: &'static str, job_id: String, reason: String) {
        let Some(case) = self.case_dir.clone() else {
            self.toast("请先创建或恢复案例".into(), true);
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let id = job_id.clone();
        std::thread::spawn(move || {
            let result = match action {
                "stop" => crate::solver_job::stop(&case, &id)
                    .map(|state| {
                        let message = state["notice"]
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| format!("已中止 {id}（状态 {}）", state["state"]));
                        format!("{message}；任务目录、日志与末场保留，不会自动重投")
                    }),
                _ => crate::solver_job::resolve_failed(&case, &id, &reason)
                    .map(|_| format!("已将 {id} 标记为失败（保留产物）")),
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
            .jobs
            .iter()
            .find(|job| job.job_id == job_id)
            .map(|job| job.directory.display().to_string())
            .unwrap_or_else(|| "未知".into());
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Window::new("确认中止任务")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(format!("任务编号：{job_id}"));
                ui.label(RichText::new(format!("任务目录：{directory}")).size(10.5).color(pal.muted));
                ui.label("中止只结束本任务的监督进程与 QSolver 进程树；不删除结果，不会自动重算。");
                if self.jobs_task.is_some() {
                    ui.label(RichText::new("正在中止…").color(pal.accent));
                }
                ui.horizontal(|ui| {
                    let confirm = ui.add_enabled(self.jobs_task.is_none(), egui::Button::new("确认中止"));
                    crate::harness::on(
                        "h:chat.results.jobs.stop_confirm.confirm",
                        crate::harness::Role::Button,
                        &confirm,
                        "确认中止",
                    );
                    if confirm.clicked() {
                        confirmed = true;
                    }
                    let cancel = ui.button("取消");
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
        if confirmed && self.jobs_task.is_none() {
            // 保留待确认项，弹窗在后台执行期间显示「正在中止…」并禁用按钮；
            // poll_jobs_task 收到回执后再清除。
            self.spawn_job_action("stop", job_id, String::new());
        } else if cancelled && self.jobs_task.is_none() {
            self.jobs_pending_stop = None;
        }
    }

    /// 「标记为失败」确认：原因必填，1-200 字。
    pub(super) fn resolve_confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(job_id) = self.jobs_pending_resolve.clone() else {
            return;
        };
        let pal = self.pal;
        let directory = self
            .jobs
            .iter()
            .find(|job| job.job_id == job_id)
            .map(|job| job.directory.display().to_string())
            .unwrap_or_else(|| "未知".into());
        let length = self.jobs_resolve_reason.trim().chars().count();
        let valid = resolve_reason_valid(&self.jobs_resolve_reason);
        let mut confirmed = false;
        let mut cancelled = false;
        egui::Window::new("标记为失败（保留产物）")
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.label(format!("任务编号：{job_id}"));
                ui.label(RichText::new(format!("任务目录：{directory}")).size(10.5).color(pal.muted));
                ui.label("只把异常记录收口为失败，不删除、不移动任何文件，也不启动或结束进程。");
                ui.label(RichText::new("失败原因（必填，1-200 字）").size(10.5).color(pal.muted));
                let input = ui.add(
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
                if !valid {
                    ui.label(
                        RichText::new(format!("当前 {length} 字，必须为 1-200 字"))
                            .size(10.0)
                            .color(pal.accent),
                    );
                }
                ui.horizontal(|ui| {
                    let confirm = ui.add_enabled(valid && self.jobs_task.is_none(), egui::Button::new("确认标记失败"));
                    crate::harness::on(
                        "h:chat.results.jobs.resolve_confirm.confirm",
                        crate::harness::Role::Button,
                        &confirm,
                        "确认标记失败",
                    );
                    if confirm.clicked() {
                        confirmed = true;
                    }
                    let cancel = ui.button("取消");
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
        if confirmed && self.jobs_task.is_none() {
            let reason = self.jobs_resolve_reason.trim().to_string();
            // 同上：执行期间保留弹窗与输入，收尾后统一清理。
            self.spawn_job_action("resolve", job_id, reason);
        } else if cancelled && self.jobs_task.is_none() {
            self.jobs_pending_resolve = None;
            self.jobs_resolve_reason.clear();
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
        format!("状态：{}（{}）", value["state"].as_str().unwrap_or("?"), state_label(value["state"].as_str().unwrap_or(""))),
        format!(
            "监督进程：{}（{}）；求解进程：{}（{}）",
            value["worker_pid"],
            if alive("worker_alive") { "存活" } else { "已退出" },
            value["pid"],
            if alive("pid_alive") { "存活" } else { "已退出" },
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
            lines.push(format!(
                "末场：{}（步 {}）",
                if field["exists"].as_bool().unwrap_or(false) {
                    field["path"].as_str().unwrap_or("—")
                } else {
                    "未发现"
                },
                field["iteration"].as_u64().unwrap_or(0)
            ));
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
    if let Some(warning) = value["warning"].as_str() {
        lines.push(format!("告警：{warning}"));
    }
    if let Some(error) = value["error"].as_str() {
        lines.push(format!("错误：{error}"));
    }
    lines.join("\n")
}
