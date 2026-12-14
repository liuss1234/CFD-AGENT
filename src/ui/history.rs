//! 历史管理操作与确认窗口；目录清理在工作线程执行，不阻塞界面或与 Agent 排队任务并发。
use super::*;
use crate::case_history::Target;

pub(super) use crate::case_history::Action as HistoryAction;

pub(super) struct HistoryJob {
    target: Target,
    action: HistoryAction,
    receiver: Receiver<crate::case_history::Reply>,
    detach_current: bool,
    started: Instant,
}

impl App {
    pub(super) fn history_job_elapsed(&self) -> Option<u64> {
        self.history_job
            .as_ref()
            .map(|job| job.started.elapsed().as_secs())
    }

    pub(super) fn refresh_history(&mut self) {
        if let Err(error) = crate::case_history::load(std::path::Path::new(&self.cfg.workspace)) {
            self.toast(format!("无法读取历史列表：{error:#}"), true);
            return;
        }
        self.history =
            crate::store::scan_cases_with_archived(&self.cfg.workspace, self.history_archived);
    }

    /// 删除先只建立确认请求；归档和恢复不改案例文件，可直接执行。
    pub(super) fn request_history_action(
        &mut self,
        item: &crate::store::HistoryItem,
        action: HistoryAction,
    ) {
        if self.busy || self.history_job.is_some() {
            self.toast(
                "任务运行或案例管理期间不能操作历史案例，请先等待完成或停止任务。".into(),
                true,
            );
            return;
        }
        match Target::capture(&self.cfg.workspace, item) {
            Ok(target) if action == HistoryAction::Delete => {
                self.history_delete_confirm = Some(target)
            }
            Ok(target) => self.start_history_job(target, action),
            Err(error) => self.toast(format!("无法管理该案例：{error:#}"), true),
        }
    }

    pub(super) fn start_history_job(&mut self, target: Target, action: HistoryAction) {
        if self.busy || self.history_job.is_some() {
            self.toast("当前有任务执行中，案例操作未启动。".into(), true);
            return;
        }
        // 即使用户切到对话页，也不能自动派发已绑定到待删除目录的旧消息。
        self.queue_paused = true;
        let (tx, receiver) = std::sync::mpsc::channel();
        let detach_current = self
            .case_dir
            .as_ref()
            .is_some_and(|path| crate::case_history::same_case(path, &target.item.dir));
        if self
            .cmd_tx
            .send(AgentCmd::ManageHistory {
                target: target.clone(),
                action,
                reply: tx,
            })
            .is_err()
        {
            self.toast(
                "案例操作未启动：执行线程已断开，原文件未清理。".into(),
                true,
            );
            return;
        }
        self.history_job = Some(HistoryJob {
            target,
            action,
            receiver,
            detach_current,
            started: Instant::now(),
        });
    }

    /// 将该案例与当前聊天解耦；不读取或重新创建已经删除的文件夹。
    fn detach_history_case(&mut self, target: &Target, force: bool) {
        let directory = &target.item.dir;
        if self
            .history_open
            .as_ref()
            .is_some_and(|item| crate::case_history::same_case(&item.dir, directory))
        {
            self.history_open = None;
            self.history_msgs.clear();
        }
        if force
            || self
                .case_dir
                .as_ref()
                .is_some_and(|path| crate::case_history::same_case(path, directory))
        {
            self.case_dir = None;
            self.bubbles.clear();
            self.experience_dialog=None;
            self.result_files.clear();
            self.output_viewer = crate::markdown::Viewer::default();
            self.tool_groups_open.clear();
            self.process_closed.clear();
            self.completed_stages = [false; 4];
            self.stage = "待开始".into();
            self.stage_notes.clear();
            self.live_log.clear();
            self.turn_tools = 0;
            self.turn_failures = 0;
            self.last_event_at = None;
            self.preview_state = None;
            self.turn_started = None;
            self.usage = (0, 0, 0, 0);
        }
    }

    pub(super) fn poll_history_job(&mut self) {
        let Some(job) = &self.history_job else {
            return;
        };
        let reply = match job.receiver.try_recv() {
            Ok(reply) => reply,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => crate::case_history::Reply {
                result: Err("案例管理线程已退出，未确认操作完成，请检查原目录。".into()),
                detached: false,
            },
        };
        let job = self.history_job.take().unwrap();
        let result = reply.result;
        // 删除失败也可能已经移除部分文件，退出当前案例以免新消息写回残留目录。
        if job.action == HistoryAction::Delete
            || (job.action == HistoryAction::Archive && result.is_ok())
        {
            self.detach_history_case(&job.target, job.detach_current || reply.detached);
        }
        self.refresh_history();
        match result {
            Ok(()) => {
                let text = match job.action {
                    HistoryAction::Archive => "已归档，原文件保留；可在“已归档”中恢复",
                    HistoryAction::Restore => "已恢复到历史案例列表",
                    HistoryAction::Delete => "案例目录及其中的文件已删除",
                };
                self.toast(
                    format!(
                        "{}：{}{}",
                        text,
                        job.target.item.name,
                        if self.pending.is_empty() {
                            ""
                        } else {
                            "；待发送队列已暂停"
                        }
                    ),
                    false,
                );
            }
            Err(error) => {
                // 失败原因常驻，避免浮层消失后误认为已经删除成功。
                self.history_error = Some(error.clone());
                self.toast(error, true);
            }
        }
    }

    pub(super) fn history_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(target) = self.history_delete_confirm.clone() else {
            return;
        };
        let pal = self.pal;
        let mut cancel = false;
        let mut confirm = false;
        let focus_key = egui::Id::new("history-delete-cancel-focused");
        let first_frame = !ctx.data_mut(|data| data.get_temp::<bool>(focus_key).unwrap_or(false));
        let response = egui::Modal::new(egui::Id::new("delete-history-case")).show(ctx, |ui| {
            ui.set_width((ctx.screen_rect().width() - 64.0).clamp(220.0, 460.0));
            ui.heading("永久删除案例？");
            ui.label(RichText::new(&target.item.name).strong().color(pal.text));
            ui.label("将删除以下案例目录及其全部内容，包括模型、网格、工程、结果和对话记录。此操作不可恢复。");
            egui::ScrollArea::vertical().max_height(90.0).show(ui, |ui| {
                ui.add(egui::Label::new(RichText::new(crate::case_history::display_path(&target.item.dir)).monospace()).wrap().selectable(true));
            });
            ui.label("请先停止外部计算、关闭占用文件。若只想从列表隐藏，请取消后选择“归档”。");
            ui.add_space(8.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let confirm_button = ui.add_enabled(!self.busy && self.history_job.is_none(), egui::Button::new(RichText::new("永久删除").color(pal.on_accent)).fill(pal.err));
                crate::harness::on(
                    "h:history.delete_dialog.confirm",
                    crate::harness::Role::Button,
                    &confirm_button,
                    "永久删除",
                );
                if confirm_button.clicked() { confirm = true; }
                let cancel_button = ui.button("取消");
                crate::harness::on(
                    "h:history.delete_dialog.cancel",
                    crate::harness::Role::Button,
                    &cancel_button,
                    "取消",
                );
                if first_frame { cancel_button.request_focus(); }
                if cancel_button.clicked() { cancel = true; }
            });
        });
        ctx.data_mut(|data| data.insert_temp(focus_key, true));
        if confirm {
            ctx.data_mut(|data| data.remove::<bool>(focus_key));
            self.history_delete_confirm = None;
            self.history_error = None;
            self.start_history_job(target, HistoryAction::Delete);
        } else if cancel || response.should_close() {
            ctx.data_mut(|data| data.remove::<bool>(focus_key));
            self.history_delete_confirm = None;
        }
    }
}
