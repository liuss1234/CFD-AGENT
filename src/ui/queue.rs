//! 待发送消息只由 UI 调度，旧轮确认结束后才交给同一个 Agent，禁止并发修改案例。
use super::*;

const MAX_PENDING: usize = 32;

#[derive(Clone)]
pub(super) struct PendingMessage {
    pub text: String,
    pub files: Vec<PathBuf>,
    pub case_dir: Option<PathBuf>,
    pub immediate: bool,
    pub preview: Option<bool>,
}

/// 待发送行没有独立记录 ID：用附件名/案例目录名拼业务键，再带行号保证唯一。
fn pending_row_key(message: &PendingMessage, index: usize) -> String {
    let base = message
        .files
        .first()
        .or(message.case_dir.as_ref())
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let base: String = base
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let base = base.trim_matches('_');
    if base.is_empty() {
        format!("row_{index}")
    } else {
        format!("{base}_{index}")
    }
}

impl App {
    /// 将运行中的输入保留为可编辑队列，不提前写入已执行的会话记录。
    pub(super) fn enqueue(&mut self, text: String, files: Vec<PathBuf>) -> bool {
        if self.pending.len() >= MAX_PENDING {
            self.toast(
                "待发送消息已达 32 条，请先处理或删除一些消息；草稿已保留。".into(),
                true,
            );
            return false;
        }
        self.pending.push(PendingMessage {
            text,
            files,
            case_dir: self.case_dir.clone(),
            immediate: false,
            preview: self.preview_next,
        });
        self.scroll_to_latest = true;
        true
    }

    /// 点击拐弯箭头：提升指定消息优先级，但仍等待旧执行器确认结束。
    pub(super) fn insert_pending(&mut self, index: usize) {
        if self.history_job.is_some() {
            self.toast(
                "案例目录管理进行中，请等待完成；待发送消息已保留。".into(),
                false,
            );
            return;
        }
        if index >= self.pending.len() {
            return;
        }
        let mut message = self.pending.remove(index);
        if message.case_dir.is_some() && message.case_dir != self.case_dir {
            self.pending.insert(index, message);
            self.toast("这条消息属于其他案例，请先切回对应案例。".into(), true);
            return;
        }
        message.immediate = true;
        self.pending.insert(0, message);
        self.queue_paused = false;
        if self.busy {
            self.cancel.store(true, Ordering::SeqCst);
            self.stopping = true;
            self.toast(
                "正在中断当前操作，确认结束后立即处理插入消息…".into(),
                false,
            );
        } else {
            self.dispatch_pending();
        }
    }

    pub(super) fn insert_input(&mut self) {
        let text = self.input.trim().to_string();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        if self.enqueue(text, self.attachments.clone()) {
            self.input.clear();
            self.attachments.clear();
            self.insert_pending(self.pending.len() - 1);
        }
    }

    /// 仅收到 Busy(false) 并清空旧事件后派发下一条，防止旧事件污染新气泡。
    pub(super) fn dispatch_pending(&mut self) {
        if self.busy || self.history_job.is_some() || self.queue_paused || self.pending.is_empty() {
            return;
        }
        let message = self.pending[0].clone();
        if message.text.trim().is_empty() && message.files.is_empty() {
            self.queue_paused = true;
            self.toast("首条待发送消息为空，请编辑或删除后继续。".into(), true);
            return;
        }
        if message.case_dir.is_some() && message.case_dir != self.case_dir {
            self.queue_paused = true;
            self.toast(
                "队列已暂停：首条消息属于另一个案例，请切回后继续。".into(),
                true,
            );
            return;
        }
        if self.dispatch_text(message.text, message.files, message.preview) {
            self.pending.remove(0);
        } else {
            self.queue_paused = true;
            self.toast(
                "队列已暂停：上一条消息暂未派发成功，可稍后点击「继续队列」。".into(),
                true,
            );
        }
    }

    pub(super) fn queue_ui(&mut self, ui: &mut Ui) {
        if self.pending.is_empty() {
            return;
        }
        let mut promote = None;
        let mut remove = None;
        let mut move_up = None;
        let pal = self.pal;
        egui::Frame::default()
            .fill(pal.card)
            .stroke(Stroke::new(1.0_f32, pal.stroke))
            .corner_radius(8)
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("待发送 · {}", self.pending.len()))
                            .strong()
                            .size(11.0),
                    );
                    if self.queue_paused {
                        let resp = ui.small_button("继续队列");
                        crate::harness::on(
                            "h:queue.header.resume",
                            crate::harness::Role::Button,
                            &resp,
                            "继续队列",
                        );
                        if resp.clicked() {
                            self.queue_paused = false;
                        }
                    } else {
                        let resp = ui.small_button("暂停队列");
                        crate::harness::on(
                            "h:queue.header.pause",
                            crate::harness::Role::Button,
                            &resp,
                            "暂停队列",
                        );
                        if resp.clicked() {
                            self.queue_paused = true;
                        }
                    }
                });
                ScrollArea::vertical()
                    .id_salt("pending-messages")
                    .max_height(132.0)
                    .show(ui, |ui| {
                        for (index, message) in self.pending.iter_mut().enumerate() {
                            let row_key = pending_row_key(message, index);
                            ui.horizontal(|ui| {
                                ui.label(if message.immediate {
                                    "优先".into()
                                } else {
                                    format!("{}", index + 1)
                                });
                                // 尾部按钮先按从右到左布局占位，输入框再使用剩余宽度，
                                // 保证 440px 最小宽度下「×」不会越出窗口。
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let resp = ui.small_button("×").on_hover_text("删除待发送消息");
                                    crate::harness::on(
                                        &format!("h:queue.row.delete.{row_key}"),
                                        crate::harness::Role::Button,
                                        &resp,
                                        "删除待发送消息",
                                    );
                                    if resp.clicked() {
                                        remove = Some(index);
                                    }
                                    let resp = ui
                                        .add_enabled(index > 0, egui::Button::new("↑").small())
                                        .on_hover_text("上移");
                                    crate::harness::on(
                                        &format!("h:queue.row.move_up.{row_key}"),
                                        crate::harness::Role::Button,
                                        &resp,
                                        "上移",
                                    );
                                    if resp.clicked() {
                                        move_up = Some(index);
                                    }
                                    let resp = ui
                                        .small_button("↪")
                                        .on_hover_text("立即插入：中断当前操作，优先按此消息继续");
                                    crate::harness::on(
                                        &format!("h:queue.row.promote.{row_key}"),
                                        crate::harness::Role::Button,
                                        &resp,
                                        "立即插入",
                                    );
                                    if resp.clicked() {
                                        promote = Some(index);
                                    }
                                    let width = (ui.available_width() - 4.0).max(60.0);
                                    let resp = ui.add_sized(
                                        [width, 24.0],
                                        TextEdit::singleline(&mut message.text)
                                            .hint_text("可编辑待发送消息"),
                                    );
                                    crate::harness::on_val(
                                        &format!("h:queue.row.text.{row_key}"),
                                        crate::harness::Role::Input,
                                        &resp,
                                        "可编辑待发送消息",
                                        message.text.as_str(),
                                    );
                                });
                            });
                            if !message.files.is_empty() {
                                ui.label(
                                    RichText::new(format!(
                                        "附件：{}",
                                        message
                                            .files
                                            .iter()
                                            .filter_map(|f| f.file_name())
                                            .map(|f| f.to_string_lossy())
                                            .collect::<Vec<_>>()
                                            .join("、")
                                    ))
                                    .size(10.0)
                                    .color(pal.muted),
                                );
                            }
                        }
                    });
                if self.queue_paused {
                    ui.label(
                        RichText::new("队列已暂停，消息保留")
                            .size(10.0)
                            .color(pal.muted),
                    );
                }
            });
        if let Some(index) = remove {
            self.pending.remove(index);
        } else if let Some(index) = promote {
            self.insert_pending(index);
        } else if let Some(index) = move_up {
            self.pending.swap(index, index - 1);
        }
        self.dispatch_pending();
    }
}
