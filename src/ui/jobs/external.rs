//! 旁路查看另一个案例的任务记录。选择只在当前结果页生效，不能恢复会话或继承操作权。
use super::*;

impl TaskPanel {
    pub(super) fn source(&self) -> Option<&PathBuf> {
        self.review_root.as_ref().or(self.case.as_ref())
    }
}

impl App {
    pub(in crate::ui) fn reviewing_case(&self) -> bool {
        self.task_panel.review_root.is_some()
    }

    fn can_pick_review(&self) -> bool {
        self.view == View::Results
            && self.jobs_task.is_none()
            && self.jobs_pending_stop.is_none()
            && self.jobs_pending_resolve.is_none()
            && self.task_panel.case == self.case_dir
    }

    pub(in crate::ui) fn begin_review_pick(&mut self) -> bool {
        if self.pick.is_some() || self.task_panel.picking_review || !self.can_pick_review() {
            return false;
        }
        self.task_panel.picking_review = true;
        true
    }

    pub(super) fn review_picker_ui(&mut self, ui: &mut Ui) {
        let label = if self.reviewing_case() {
            "另选案例"
        } else {
            "只读打开案例"
        };
        let response = ui
            .add_enabled(
                self.pick.is_none() && self.can_pick_review(),
                egui::Button::new(label),
            )
            .on_hover_text(
                "选择 Agent 案例根目录，或单个 QFX 的原始输出目录（残差及末场在本层或 dat/）。只读，不切换对话。",
            );
        crate::harness::on(
            "h:chat.results.jobs.open_readonly",
            crate::harness::Role::Button,
            &response,
            label,
        );
        if response.clicked() && self.begin_review_pick() {
            self.start_pick(ui.ctx(), picker::Target::ReviewCase);
        }
    }

    /// 当前案例改变、离开结果页、或另一个操作进入确认时，丢弃迟到的目录选择。
    pub(in crate::ui) fn finish_review_pick(&mut self, path: Option<PathBuf>) {
        if !std::mem::take(&mut self.task_panel.picking_review) || !self.can_pick_review() {
            return;
        }
        let Some(path) = path.filter(|p| p.is_absolute()) else {
            return;
        };
        self.reset_job_panel();
        self.task_panel.review_root = Some(path);
        self.refresh_jobs(true);
    }

    pub(super) fn review_banner(&mut self, ui: &mut Ui) {
        let Some(path) = self.task_panel.review_root.as_ref() else {
            return;
        };
        let path = path.display().to_string();
        let pal = self.pal;
        egui::Frame::NONE
            .fill(pal.accent_soft)
            .corner_radius(7)
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(RichText::new("只读核查").strong().color(pal.accent));
                    let back = ui.button("退出只读");
                    crate::harness::on(
                        "h:chat.results.jobs.exit_readonly",
                        crate::harness::Role::Button,
                        &back,
                        "退出只读",
                    );
                    if back.clicked() {
                        self.reset_job_panel();
                        self.refresh_jobs(true);
                    }
                    ui.add(
                        egui::Label::new(RichText::new(&path).size(11.).color(pal.text)).truncate(),
                    )
                    .on_hover_text(&path);
                });
                view::line(
                    ui,
                    "仅查看本地记录，按需手动刷新。不会切换对话、启动计算或修改任务。",
                    pal.text,
                );
            });
    }
}
