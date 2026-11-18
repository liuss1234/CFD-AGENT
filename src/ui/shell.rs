//! 窗口外壳：标题栏、折叠态、阶段条与提示浮层。
//!
//! 拆分自 `ui.rs`，仅做位置搬移，行为保持不变。

use super::*;
use super::widgets::*;

impl App {
    // -----------------------------------------------------------------------
    // 界面
    // -----------------------------------------------------------------------
    pub(super) fn title_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let width = ui.available_width();
        const BAR_H: f32 = 46.0;
        let full = egui::Rect::from_min_size(ui.cursor().min, Vec2::new(width, BAR_H));
        let mut pin_toggle = false;
        let mut collapse_toggle = false;
        let mut minimize = false;
        let mut close = false;
        let mut set_view: Option<View> = None;

        ui.allocate_ui_with_layout(
            Vec2::new(width, BAR_H),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add_space(12.0);
                // 品牌区单独布局：把默认 item_spacing 设为 2px，避免间距被默认值再次放大
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    // 品牌图标：优先使用 assets/QFlux-AI-v2.png，解码失败则回退到绘制的蓝色方块
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::hover());
                    if let Some(tex) = &self.logo {
                        ui.painter().image(
                            tex.id(),
                            rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        ui.painter()
                            .rect_filled(rect, CornerRadius::same(7), pal.accent);
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            "Q",
                            FontId::new(12.0, FontFamily::Proportional),
                            pal.on_accent,
                        );
                    }
                    // 标题只保留品牌名，给右侧导航留足宽度，避免「对话」压到文字
                    ui.label(RichText::new("QAgent").size(13.5).strong().color(pal.text));
                });
                ui.add_space(6.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(8.0);
                    if icon_button(ui, "×", pal).clicked() {
                        close = true;
                    }
                    if icon_button(ui, "—", pal).clicked() {
                        minimize = true;
                    }
                    if chrome_button(ui, "收起", pal).clicked() {
                        collapse_toggle = true;
                    }
                    let pin_label = if self.cfg.always_on_top { "置顶 开" } else { "置顶 关" };
                    if chrome_button(ui, pin_label, pal).clicked() {
                        pin_toggle = true;
                    }
                    // 竖分隔线
                    let (r, _) =
                        ui.allocate_exact_size(Vec2::new(9.0, 18.0), egui::Sense::hover());
                    ui.painter()
                        .vline(r.center().x, r.y_range().shrink(2.0), Stroke::new(1.0_f32, pal.stroke));
                    if nav_seg(ui, "设置", self.view == View::Settings, pal) {
                        set_view = Some(View::Settings);
                    }
                    if nav_seg(ui, "历史", self.view == View::History, pal) {
                        set_view = Some(View::History);
                    }
                    if nav_seg(ui, "对话", self.view == View::Chat, pal) {
                        set_view = Some(View::Chat);
                    }
                });
            },
        );

        // 拖拽区（避开右侧全部按钮与页签，否则「对话」会被拖拽层吃掉点击）
        let drag_end_x = (full.max.x - 350.0).max(full.min.x + 40.0);
        let drag_rect = egui::Rect::from_min_max(full.min, egui::pos2(drag_end_x, full.max.y));
        let resp = ui.interact(drag_rect, ui.id().with("title-drag"), egui::Sense::click_and_drag());
        if resp.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if resp.double_clicked() {
            collapse_toggle = true;
        }

        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if minimize {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
        }
        if pin_toggle {
            self.cfg.always_on_top = !self.cfg.always_on_top;
            self.apply_on_top(ctx);
            let _ = self.cfg.save();
        }
        if collapse_toggle {
            self.set_collapsed(ctx, !self.collapsed);
        }
        if let Some(target) = set_view {
            if target != self.view {
                if target == View::Settings {
                    self.draft = self.cfg.clone();
                }
                if target == View::History {
                    // 每次进入历史页都重新扫描，避免看到过期的案例列表
                    self.history = crate::store::scan_cases(&self.cfg.workspace);
                    self.history_open = None;
                    self.history_msgs.clear();
                }
                self.view = target;
            }
        }
    }

    pub(super) fn collapsed_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let rect = ui.max_rect();
        let resp = ui.interact(rect, ui.id().with("collapsed-drag"), egui::Sense::drag());
        if resp.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        ui.horizontal_centered(|ui| {
            ui.add_space(10.0);
            if self.busy {
                ui.spinner();
            } else {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.5, pal.accent);
            }
            ui.add_space(4.0);
            ui.label(RichText::new(&self.stage).size(12.0).color(pal.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                if chrome_button(ui, "×", pal).clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if chrome_button(ui, "展开", pal).clicked() {
                    self.set_collapsed(ctx, false);
                }
            });
        });
    }

    pub(super) fn stage_bar(&self, ui: &mut Ui) {
        let pal = self.pal;
        let active = stage_index(&self.stage);
        // 最近一次结果失败的环节（若正是当前环节，进度条用红色标出）
        let failed = self
            .stage_notes
            .last()
            .filter(|(_, ok)| !ok)
            .and_then(|(label, _)| stage_index(label));
        let width = ui.available_width();
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(width, 44.0), egui::Sense::hover());
        let painter = ui.painter();
        let pad = 14.0;
        let col_w = (width - pad * 2.0) / STEPS.len() as f32;
        let cy = rect.center().y;
        for (i, name) in STEPS.iter().enumerate() {
            let cx = rect.left() + pad + col_w * i as f32 + 9.0;
            let done = active.map_or(false, |a| i < a);
            let on = active == Some(i);
            let label_color = if failed == Some(i) {
                pal.err
            } else if on || done {
                pal.text
            } else {
                pal.muted
            };
            // 先测量文字宽度，连接线从文字右侧开始，避免压字
            let galley = painter.layout_no_wrap(
                name.to_string(),
                FontId::new(10.5, FontFamily::Proportional),
                label_color,
            );
            let label_w = galley.size().x;
            if i + 1 < STEPS.len() {
                let nx = rect.left() + pad + col_w * (i + 1) as f32 + 9.0;
                let line = if done || on {
                    pal.accent.gamma_multiply(0.45)
                } else {
                    pal.stroke
                };
                let x0 = cx + 13.0 + label_w + 6.0;
                let x1 = nx - 10.0;
                if x1 > x0 {
                    painter.line_segment(
                        [egui::pos2(x0, cy), egui::pos2(x1, cy)],
                        Stroke::new(1.0_f32, line),
                    );
                }
            }
            let center = egui::pos2(cx, cy);
            if failed == Some(i) {
                // 当前环节最近一次执行失败：红色实心圈 + 感叹号
                painter.circle_filled(center, 9.0, pal.err);
                painter.text(
                    center,
                    Align2::CENTER_CENTER,
                    "!",
                    FontId::new(10.0, FontFamily::Proportional),
                    Color32::WHITE,
                );
            } else if on {
                painter.circle_filled(center, 9.0, pal.accent);
                painter.text(
                    center,
                    Align2::CENTER_CENTER,
                    format!("{}", i + 1),
                    FontId::new(9.5, FontFamily::Proportional),
                    pal.on_accent,
                );
            } else if done {
                // 用绘制勾代替「✓」字符（微软雅黑缺该字形，会显示成方框）
                painter.circle_filled(center, 9.0, pal.ok);
                let s = Stroke::new(1.6_f32, Color32::WHITE);
                painter.line_segment(
                    [center + egui::vec2(-3.6, 0.2), center + egui::vec2(-1.0, 2.8)],
                    s,
                );
                painter.line_segment(
                    [center + egui::vec2(-1.0, 2.8), center + egui::vec2(3.8, -3.0)],
                    s,
                );
            } else {
                painter.circle_stroke(center, 8.5, Stroke::new(1.0_f32, pal.stroke));
                painter.text(
                    center,
                    Align2::CENTER_CENTER,
                    format!("{}", i + 1),
                    FontId::new(9.0, FontFamily::Proportional),
                    pal.muted,
                );
            }
            painter.galley(
                egui::pos2(cx + 13.0, cy - galley.size().y * 0.5),
                galley,
                label_color,
            );
        }
    }


    pub(super) fn notice_overlay(&self, ctx: &egui::Context) {
        let Some((text, _, error)) = &self.notice else {
            return;
        };
        let pal = self.pal;
        egui::Area::new(egui::Id::new("toast"))
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -14.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                let color = if *error { pal.err } else { pal.ok };
                egui::Frame::default()
                    .fill(pal.card)
                    .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.35)))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(12, 8))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 4],
                        blur: 18,
                        spread: 0,
                        color: Color32::from_black_alpha(if pal.dark { 72 } else { 26 }),
                    })
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (bar, _) =
                                ui.allocate_exact_size(Vec2::new(3.0, 14.0), egui::Sense::hover());
                            ui.painter().rect_filled(bar, CornerRadius::same(2), color);
                            ui.add_space(2.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(text)
                                        .size(11.0)
                                        .color(if *error { pal.err } else { pal.text }),
                                )
                                .wrap(),
                            );
                        });
                    });
            });
    }
}
