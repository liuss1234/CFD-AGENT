//! 结果页「求解任务」面板：只读任务视图与进度。
//!
//! 边界：面板不提交任务、不写 `state.json`，只读 `state.json` 与残差文件尾部。

use super::*;
use crate::solver_job::{state_label, JobRow};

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
        let list = crate::solver_job::list(&case);
        self.jobs = list.rows;
        self.jobs_unreadable = list.unreadable;
        if self.jobs_expanded.is_none() {
            self.jobs_expanded = self.jobs.first().map(|job| job.job_id.clone());
        }
    }

    /// 结果页顶部区块：状态、进度、模式引导与异常处置入口。
    pub(super) fn jobs_ui(&mut self, ui: &mut Ui) {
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

}
