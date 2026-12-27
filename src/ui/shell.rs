//! 窗口外壳：标题栏、折叠态、阶段条与提示浮层。
//!
//! 拆分自 `ui.rs`，仅做位置搬移，行为保持不变。

use super::widgets::*;
use super::*;

impl App {
    /// 无边框窗口提供明确的右下角缩放手柄。
    pub(super) fn resize_grip(&self, ctx: &egui::Context) {
        let screen = ctx.input(|i| i.screen_rect());
        egui::Area::new(egui::Id::new("window-resize"))
            .fixed_pos(screen.right_bottom() - Vec2::splat(16.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (rect, response) =
                    ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::drag());
                for offset in [4.0, 8.0] {
                    ui.painter().line_segment(
                        [
                            rect.right_bottom() - Vec2::new(offset + 2.0, 2.0),
                            rect.right_bottom() - Vec2::new(2.0, offset + 2.0),
                        ],
                        Stroke::new(1.2_f32, self.pal.muted),
                    );
                }
                if response.drag_started() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(
                        egui::ResizeDirection::SouthEast,
                    ));
                }
                response
                    .on_hover_cursor(egui::CursorIcon::ResizeNwSe)
                    .on_hover_text("拖动调整窗口大小");
            });
    }

    // -----------------------------------------------------------------------
    // 界面
    // -----------------------------------------------------------------------
    pub(super) fn title_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let width = ui.available_width();
        let mode = LayoutMode::for_width(ctx.screen_rect().width());
        let wide = mode != LayoutMode::Floating;
        let mut set_view = None;
        let mut collapse = false;
        let mut pin = false;
        let mut toggle_max = false;
        // 版本号文本区域：点击它打开「关于」窗口（所在区域同时承担标题栏拖动）。
        let mut version_rect = egui::Rect::NOTHING;
        // 无边框窗口最大化后 Windows 会忽略 BeginResize，右下角手柄必然失效；
        // 因此提供显式的「最大化/还原」入口，并在最大化时隐藏手柄。
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        // 窗口操作独占一行，导航不再和品牌、置顶、关闭争抢宽度。
        let header = ui
            .horizontal(|ui| {
                ui.set_min_height(40.0);
                // 系统缩放后，标题版本号与右侧窗口按钮仍需留出间隔。
                if width < 400.0 {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.spacing_mut().button_padding.x = 5.0;
                }
                ui.add_space(12.0);
                if wide {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(25., 25.), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, 6., Color32::from_rgb(32, 92, 218));
                    for n in 0..3 {
                        ui.painter().add(egui::Shape::line(
                            (0..18)
                                .map(|i| {
                                    rect.min
                                        + egui::vec2(
                                            4. + i as f32,
                                            7.5 + n as f32 * 5.
                                                + (i as f32 * 0.30 + 1.).sin() * 1.9,
                                        )
                                })
                                .collect(),
                            Stroke::new(1.6_f32, Color32::WHITE),
                        ));
                    }
                } else if width >= 325.0 {
                    draw_avatar_logo(ui, &self.logo, pal);
                }
                // 品牌名紧跟编译期版本号，形如 仿真助手-v0.1.26；间距置零避免中间出现空隙。
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.label(
                        RichText::new(if wide { "CFD Agent" } else { "仿真助手" })
                            .size(if wide { 16. } else { 14. })
                            .strong()
                            .color(if wide { pal.accent } else { pal.text }),
                    );
                    version_rect = ui
                        .label(
                            RichText::new(format!("   v{}", crate::VERSION))
                                .size(10.0)
                                .color(pal.muted),
                        )
                        .rect;
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(8.0);
                    if icon_button(ui, "×", pal)
                        .on_hover_text("关闭窗口")
                        .clicked()
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                    if icon_button(ui, "—", pal).on_hover_text("最小化").clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                    toggle_max = chrome_button_ex(
                        ui,
                        if maximized { "还原" } else { "最大化" },
                        pal,
                        Some("h:widgets.window.maximize"),
                    )
                    .on_hover_text("最大化 / 还原窗口（也可双击标题栏）")
                    .clicked();
                    collapse = chrome_button_ex(ui, "收起", pal, Some("h:widgets.window.collapse"))
                        .clicked();
                    pin = chrome_button_ex(
                        ui,
                        if self.cfg.always_on_top {
                            "置顶 开"
                        } else {
                            "置顶 关"
                        },
                        pal,
                        Some("h:widgets.window.always_on_top"),
                    )
                    .on_hover_text("切换窗口是否始终置顶")
                    .clicked();
                    if wide {
                        if chrome_button_ex(ui, "悬浮窗", pal, Some("h:widgets.window.float"))
                            .clicked()
                        {
                            if maximized {
                                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
                            }
                            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(
                                WIN_W, WIN_H,
                            )));
                            if self.view == View::Workbench {
                                set_view = Some(View::Chat);
                            }
                        }
                        let button = if self.view == View::Chat {
                            if mode == LayoutMode::Desktop {
                                "隐藏助手"
                            } else {
                                "返回工作台"
                            }
                        } else {
                            "仿真助手"
                        };
                        let id = if mode == LayoutMode::Split {
                            "h:widgets.window.advisor"
                        } else {
                            "h:widgets.nav.chat"
                        };
                        if chrome_button_ex(ui, button, pal, Some(id)).clicked() {
                            set_view = Some(if self.view == View::Chat {
                                View::Workbench
                            } else {
                                View::Chat
                            });
                        }
                        if width >= 1000. {
                            let dark = matches!(self.cfg.theme, Theme::Dark);
                            if chrome_button_ex(
                                ui,
                                if dark { "浅色" } else { "深色" },
                                pal,
                                Some("h:studio.theme"),
                            )
                            .on_hover_text("切换当前界面主题")
                            .clicked()
                            {
                                self.cfg.theme = if dark { Theme::Qflux } else { Theme::Dark };
                                self.draft.theme = self.cfg.theme;
                            }
                        }
                        if self.busy && !self.stopping && ui.small_button("停止").clicked() {
                            self.stop();
                        }
                        ui.colored_label(
                            if self.busy { pal.accent } else { pal.muted },
                            if self.stopping {
                                "停止中"
                            } else if self.busy || self.board.flow.busy() {
                                "任务执行中"
                            } else {
                                "就绪"
                            },
                        );
                    }
                });
            })
            .response
            .rect;
        // 仅标题左半区可拖动，正文选字或编辑输入时不会误拖窗口。
        let drag_rect = egui::Rect::from_min_max(
            header.min,
            egui::pos2(
                header.left() + (width - if wide { 490.0 } else { 245.0 }).max(100.0),
                header.bottom(),
            ),
        );
        let resp = ui.interact(
            drag_rect,
            ui.id().with("title-drag"),
            egui::Sense::click_and_drag(),
        );
        // 点击版本号打开「关于」；该区域在拖动热区内，需在此处单独判定命中。
        let hit_version = resp
            .clicked()
            .then(|| resp.interact_pointer_pos())
            .flatten()
            .is_some_and(|pos| version_rect.contains(pos));
        if hit_version {
            self.about_open = true;
        }
        if resp.drag_started() && !maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        if resp.double_clicked() && !hit_version {
            // 双击标题栏切换最大化/还原（与系统窗口行为一致），收起仍由「收起」按钮触发。
            toggle_max = true;
        }
        if toggle_max {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
        }
        if pin {
            self.cfg.always_on_top = !self.cfg.always_on_top;
            self.apply_on_top(ctx);
            if let Err(e) = self.cfg.save() {
                self.toast(format!("置顶设置保存失败：{e}"), true);
            }
        }
        if collapse {
            self.set_collapsed(ctx, true);
        }
        if !wide {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                ui.add_space(if width < 400.0 { 4.0 } else { 12.0 });
                let with_icon = width >= 510.0;
                for (view, label, icon) in [
                    (View::Chat, "对话", NavIcon::Chat),
                    (View::Workbench, "工程", NavIcon::Progress),
                    (View::History, "项目库", NavIcon::History),
                    (View::Results, "任务", NavIcon::Results),
                    (View::Plans, "方案", NavIcon::Plans),
                    (View::Settings, "设置", NavIcon::Settings),
                ] {
                    if nav_seg(ui, label, icon, self.view == view, with_icon, pal) {
                        set_view = Some(view);
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(6.0);
                    if chrome_button_ex(ui, "工作台", pal, Some("h:widgets.window.workbench"))
                        .on_hover_text("展开多求解器工作台")
                        .clicked()
                    {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
                        if self.view == View::Workbench {
                            set_view = Some(View::Chat);
                        }
                    }
                    if width >= 400.0 && self.busy {
                        ui.colored_label(
                            pal.accent,
                            if self.stopping {
                                "停止中"
                            } else {
                                "执行中"
                            },
                        );
                    }
                });
            });
            ui.add_space(4.0);
        }
        if let Some(target) = set_view {
            self.navigate(target);
        }
    }

    pub(super) fn collapsed_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let mut rect = ui.max_rect();
        // 保留右侧点击区；停止、展开和关闭不参与窗口拖动。
        rect.max.x -= if self.busy { 142.0 } else { 92.0 };
        let resp = ui.interact(rect, ui.id().with("collapsed-drag"), egui::Sense::drag());
        if resp.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }
        ui.horizontal_centered(|ui| {
            ui.add_space(10.0);
            // 透明底 Q/AI 图标，折叠后仍能识别程序，不额外加底色。
            draw_avatar_logo(ui, &self.logo, pal);
            ui.add_space(6.0);
            // 运行状态：空闲 / 运行中 / 停止中，停止中不再误显示为运行中。
            let (label, color) = if self.busy {
                if self.stopping {
                    ("停止中", pal.warn)
                } else {
                    ("运行中", pal.accent)
                }
            } else {
                ("就绪", pal.muted)
            };
            if self.busy {
                ui.spinner();
            } else {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                ui.painter().circle_filled(r.center(), 4.5, pal.accent);
            }
            ui.add_space(4.0);
            ui.label(RichText::new(label).size(11.0).color(color));
            ui.add_space(6.0);
            // 右侧按钮固定占位，阶段文本吃剩余宽度并截断，避免折叠窗口内溢出。
            let chrome = if self.busy { 142.0 } else { 92.0 };
            let stage_w = (ui.available_width() - chrome).max(0.0);
            ui.add_sized(
                [stage_w, 20.0],
                egui::Label::new(RichText::new(&self.stage).size(12.0).color(pal.text)).truncate(),
            )
            .on_hover_text(&self.stage);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(8.0);
                if chrome_button_ex(ui, "×", pal, Some("h:widgets.window.close")).clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                if self.busy && !self.stopping && ui.small_button("停止").clicked() {
                    self.stop();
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
        let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 44.0), egui::Sense::hover());
        let painter = ui.painter();
        let pad = 14.0;
        let col_w = (width - pad * 2.0) / STEPS.len() as f32;
        let cy = rect.center().y;
        for (i, name) in STEPS.iter().enumerate() {
            let cx = rect.left() + pad + col_w * i as f32 + 9.0;
            // 按用户确认的流程语义补齐前序阶段；不改求解验收与归档条件。
            let done = self.display_completed_stages()[i];
            let on = active == Some(i) && !done;
            let label_color = if failed == Some(i) && !done {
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
            if failed == Some(i) && !done {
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
                    [
                        center + egui::vec2(-3.6, 0.2),
                        center + egui::vec2(-1.0, 2.8),
                    ],
                    s,
                );
                painter.line_segment(
                    [
                        center + egui::vec2(-1.0, 2.8),
                        center + egui::vec2(3.8, -3.0),
                    ],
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

    /// 「关于」窗口：点击标题栏版本号打开，展示作者、版本与项目说明。
    pub(super) fn about_dialog(&mut self, ctx: &egui::Context) {
        if !self.about_open {
            return;
        }
        let pal = self.pal;
        let mut open = true;
        egui::Window::new("关于 仿真助手")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(320.0);
                ui.add_space(2.0);
                ui.label(
                    RichText::new("仿真助手")
                        .size(18.0)
                        .strong()
                        .color(pal.text),
                );
                ui.label(
                    RichText::new(format!("版本 v{}", crate::VERSION))
                        .size(12.0)
                        .color(pal.muted),
                );
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("作者").size(12.0).color(pal.muted));
                    ui.label(RichText::new("liuss").size(12.0).strong().color(pal.text));
                });
                ui.add_space(6.0);
                ui.label(
                    RichText::new("QFLUX CFD 全流程 AI 智能体（桌面悬浮窗）")
                        .size(12.0)
                        .color(pal.text),
                );
                ui.add_space(10.0);
                ui.label(
                    RichText::new(format!(
                        "© {} liuss. 保留所有权利。",
                        chrono::Local::now().format("%Y")
                    ))
                    .size(10.5)
                    .color(pal.muted),
                );
            });
        if !open {
            self.about_open = false;
        }
    }

    pub(super) fn notice_overlay(&self, ctx: &egui::Context) {
        let Some((text, _, error)) = &self.notice else {
            return;
        };
        let pal = self.pal;
        egui::Area::new(egui::Id::new("toast"))
            .anchor(Align2::CENTER_BOTTOM, Vec2::new(0.0, -210.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                ui.set_max_width((ctx.input(|i| i.screen_rect().width()) - 32.0).max(240.0));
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
                                egui::Label::new(RichText::new(text).size(11.0).color(if *error {
                                    pal.err
                                } else {
                                    pal.text
                                }))
                                .wrap(),
                            );
                        });
                    });
            });
    }
}
