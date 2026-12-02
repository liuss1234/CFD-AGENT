//! 自绘控件与绘制辅助函数（全部为无状态自由函数）。
//!
//! 拆分自 `ui.rs`，仅做位置搬移，行为保持不变。

use super::*;

// ---------------------------------------------------------------------------
// 绘制辅助
// ---------------------------------------------------------------------------
/// 用户头像：内置人形剪影（白色笔画 + 透明底，按主题文字色 tint）
pub(super) fn draw_avatar_user(ui: &mut Ui, pal: Palette, tex: &Option<egui::TextureHandle>) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::hover());
    if let Some(t) = tex {
        // 图片本身是白色笔画 + 透明底，用正文色 tint：深色主题下浅色、亮色主题下深色
        ui.painter().image(
            t.id(),
            rect.shrink(1.0),
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            pal.text,
        );
        return;
    }
    // 图片缺失时的兜底：浅色圆底 + 深色剪影
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(11),
        Color32::from_rgb(226, 232, 240),
    );
    p.rect_stroke(
        rect,
        CornerRadius::same(11),
        Stroke::new(1.0_f32, pal.stroke),
        egui::epaint::StrokeKind::Inside,
    );
    let ink = Color32::from_rgb(30, 41, 59);
    p.circle_filled(egui::pos2(rect.center().x, rect.top() + 8.0), 3.2, ink);
    let clip = p.with_clip_rect(rect.shrink(1.5));
    clip.circle_filled(egui::pos2(rect.center().x, rect.bottom() + 2.0), 8.0, ink);
}

/// 助手头像：软件图标
pub(super) fn draw_avatar_logo(ui: &mut Ui, tex: &Option<egui::TextureHandle>, pal: Palette) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::hover());
    if let Some(t) = tex {
        ui.painter().image(
            t.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        ui.painter()
            .rect_filled(rect, CornerRadius::same(11), pal.accent_soft);
    }
}

pub(super) fn draw_tool_card(ui: &mut Ui, card: &mut ToolCard, pal: Palette) {
    let (label, color) = match card.status {
        ToolStatus::Running => ("运行中", pal.warn),
        ToolStatus::Ok => ("完成", pal.ok),
        ToolStatus::Err => ("失败", pal.err),
        ToolStatus::Interrupted => ("已中断", pal.warn),
    };
    let has_body = !card.logs.is_empty() || !card.summary.is_empty();
    egui::Frame::default()
        .fill(pal.card)
        .stroke(Stroke::new(1.0_f32, pal.stroke))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            // 头部整行可点：展开 / 收起详情
            let head = ui
                .horizontal(|ui| {
                    if card.status == ToolStatus::Running {
                        ui.spinner();
                    } else {
                        // 用绘制圆点而不是字形，避免字体缺字显示成方框
                        let (r, _) =
                            ui.allocate_exact_size(Vec2::splat(12.0), egui::Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, color);
                    }
                    ui.add_sized(
                        [(ui.available_width() - 105.0).max(60.0), 22.0],
                        egui::Label::new(
                            RichText::new(tool_title(&card.name))
                                .size(12.0)
                                .strong()
                                .color(pal.text),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&card.name);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        egui::Frame::default()
                            .fill(color.gamma_multiply(0.14))
                            .corner_radius(20)
                            .inner_margin(Margin::symmetric(7, 2))
                            .show(ui, |ui| {
                                ui.label(RichText::new(label).size(8.5).strong().color(color));
                            });
                        if has_body {
                            ui.label(
                                RichText::new(if card.expanded { "收起" } else { "详情" })
                                    .size(9.0)
                                    .color(pal.muted),
                            );
                        }
                    });
                })
                .response
                .interact(egui::Sense::click());
            if head.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if head.clicked() && has_body {
                card.expanded = !card.expanded;
            }

            if !card.detail.is_empty() {
                ui.add(
                    egui::Label::new(RichText::new(&card.detail).size(11.0).color(pal.muted))
                        .truncate(),
                )
                .on_hover_text(&card.detail);
            }
            if card.expanded {
                // 展开：命令行 + 最近日志，统一装进限高的等宽块
                ui.add_space(4.0);
                egui::Frame::default()
                    .fill(pal.input_bg)
                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                    .corner_radius(6)
                    .inner_margin(Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ScrollArea::vertical()
                            .max_height(150.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let mut text = String::new();
                                // summary 首行为执行命令，直接放在等宽块里
                                if !card.summary.is_empty() {
                                    text.push_str(&card.summary);
                                }
                                if !card.logs.is_empty() {
                                    if !text.is_empty() {
                                        text.push('\n');
                                    }
                                    let start = card.logs.len().saturating_sub(30);
                                    text.push_str(&card.logs[start..].join("\n"));
                                }
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(text)
                                            .font(FontId::monospace(9.5))
                                            .color(pal.muted),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            });
                    });
            } else if let Some(line) = brief_summary(&card.summary) {
                ui.add(
                    egui::Label::new(RichText::new(line).size(10.0).color(pal.muted)).truncate(),
                );
            }
        });
}

/// 多条工具调用的单行摘要；失败和中断状态常驻，点击后查看逐项信息。
pub(super) fn draw_tool_group_summary(
    ui: &mut Ui,
    title: &str,
    status: &str,
    status_color: Color32,
    running: bool,
    expanded: bool,
    pal: Palette,
) -> egui::Response {
    egui::Frame::default()
        .fill(pal.card)
        .stroke(Stroke::new(1.0_f32, pal.stroke))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(10, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if running {
                    ui.spinner();
                } else {
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(12.0), egui::Sense::hover());
                    ui.painter().circle_filled(rect.center(), 4.0, status_color);
                }
                ui.add(
                    egui::Label::new(
                        RichText::new(title)
                            .size(11.0)
                            .strong()
                            .color(pal.text),
                    )
                    .truncate(),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(
                        RichText::new(if expanded { "收起" } else { "详情" })
                            .size(9.0)
                            .color(pal.muted),
                    );
                    egui::Frame::default()
                        .fill(status_color.gamma_multiply(0.14))
                        .corner_radius(20)
                        .inner_margin(Margin::symmetric(7, 2))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new(status)
                                    .size(8.5)
                                    .strong()
                                    .color(status_color),
                            );
                        });
                });
            });
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 工具名 → 用户可读的动作名
pub(super) fn tool_title(name: &str) -> &str {
    match name {
        "run_geometry" => "几何建模",
        "run_mesh" => "网格划分",
        "qflux_run" => "QFLUX 后台计算",
        "qflux_execute" => "QFLUX 实时操作",
        "qflux_validate" => "QFLUX 独立验收（后台）",
        "get_output" => "读取运行输出",
        "stop" => "停止执行",
        "write_file" => "写入文件",
        "read_file" => "读取文件",
        "list_files" => "浏览目录",
        "run_command" => "执行外部命令",
        "configure" => "更新配置",
        "create_case" => "创建案例",
        "get_state" => "读取状态",
        other => other,
    }
}

/// 折叠态下的一句话摘要：命令行本身不展示（展开后在等宽块里看）
fn brief_summary(summary: &str) -> Option<String> {
    let line = summary.lines().find(|l| !l.trim().is_empty())?.trim();
    if line.starts_with("命令：") || line.starts_with("Command:") {
        return None;
    }
    let mut out: String = line.chars().take(80).collect();
    if line.chars().count() > 80 {
        out.push('…');
    }
    Some(out)
}

pub(super) fn chrome_button(ui: &mut Ui, label: &str, pal: Palette) -> egui::Response {
    let btn = egui::Button::new(RichText::new(label).size(10.0).color(pal.muted))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(5)
        .min_size(Vec2::new(0.0, 22.0));
    let resp = ui.add(btn);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 标题栏分段导航：选中项用浅蓝实底 + 蓝字
pub(super) fn nav_seg(ui: &mut Ui, label: &str, active: bool, pal: Palette) -> bool {
    let (fill, fg, stroke) = if active {
        (
            pal.accent_soft,
            pal.accent,
            Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.45)),
        )
    } else {
        (Color32::TRANSPARENT, pal.muted, Stroke::NONE)
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(10.5).strong().color(fg))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(20)
            .min_size(Vec2::new(0.0, 22.0)),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

/// 窗口控制图标按钮（最小化 / 关闭）
pub(super) fn icon_button(ui: &mut Ui, glyph: &str, pal: Palette) -> egui::Response {
    // 关闭按钮的 × 比最小化更大，便于点击
    let is_close = glyph == "×";
    let size = if is_close { 15.0 } else { 11.0 };
    let box_size = if is_close { 26.0 } else { 22.0 };
    ui.add(
        egui::Button::new(RichText::new(glyph).size(size).color(pal.muted))
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::NONE)
            .corner_radius(6)
            .min_size(Vec2::splat(box_size)),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn section(ui: &mut Ui, title: &str, pal: Palette) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let (bar, _) = ui.allocate_exact_size(Vec2::new(3.0, 12.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(bar, CornerRadius::same(2), pal.accent);
        ui.add_space(2.0);
        ui.label(RichText::new(title).size(11.0).strong().color(pal.text));
        let remaining = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(remaining, 1.0), egui::Sense::hover());
        ui.painter().hline(
            rect.x_range(),
            rect.center().y,
            Stroke::new(1.0_f32, pal.stroke),
        );
    });
    ui.add_space(3.0);
}

/// 选项卡标签：选中项文字加深，下方画一条蓝色短线
pub(super) fn tab_label(ui: &mut Ui, text: &str, active: bool, pal: Palette) -> bool {
    let resp = ui.add(
        egui::Button::new(RichText::new(text).size(11.5).strong().color(if active {
            pal.text
        } else {
            pal.muted
        }))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(4)
        .min_size(Vec2::new(0.0, 22.0)),
    );
    if active {
        let r = resp.rect;
        ui.painter().hline(
            egui::Rangef::new(r.left() + 3.0, r.right() - 3.0),
            r.max.y + 1.0,
            Stroke::new(2.0_f32, pal.accent),
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// 开启/关闭开关（清单式扩展列表右侧使用）
pub(super) fn switch(ui: &mut Ui, on: bool, pal: Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(34.0, 18.0), egui::Sense::click());
    let bg = if on {
        pal.accent
    } else if pal.dark {
        pal.card_hover
    } else {
        Color32::from_rgb(203, 213, 225)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(9), bg);
    let cx = if on {
        rect.right() - 9.0
    } else {
        rect.left() + 9.0
    };
    ui.painter()
        .circle_filled(egui::pos2(cx, rect.center().y), 6.0, Color32::WHITE);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 空状态提示卡（左对齐，避免文字被挤到卡片右缘）
pub(super) fn empty_hint(ui: &mut Ui, title: &str, sub: &str, pal: Palette) {
    egui::Frame::default()
        .fill(pal.card)
        .stroke(Stroke::new(1.0_f32, pal.stroke))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(12, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).size(11.5).strong().color(pal.text));
            ui.add_space(3.0);
            ui.label(RichText::new(sub).size(9.5).color(pal.muted));
        });
}

/// 检测 Ctrl+V 是否按下（egui-winit 会吞掉该组合键，只能查系统按键状态）
#[cfg(windows)]
pub(super) fn ctrl_v_down() -> bool {
    #[link(name = "user32")]
    extern "system" {
        fn GetAsyncKeyState(vkey: i32) -> i16;
    }
    unsafe {
        let ctrl = GetAsyncKeyState(0x11) < 0; // VK_CONTROL
        let v = GetAsyncKeyState(0x56) < 0; // V
        ctrl && v
    }
}

#[cfg(not(windows))]
pub(super) fn ctrl_v_down() -> bool {
    false
}

/// 输入框占位文字颜色（比正文明显浅一档）
pub(super) fn hint_color(pal: Palette) -> Color32 {
    if pal.dark {
        Color32::from_rgb(100, 116, 139)
    } else {
        Color32::from_rgb(148, 163, 184)
    }
}

/// 截图按钮：自绘小图标（不依赖字体符号，避免缺字显示为方框）
pub(super) fn shot_chip(ui: &mut Ui, pal: Palette) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, 22.0), egui::Sense::click());
    let bg = if resp.hovered() {
        pal.card_hover
    } else {
        pal.card
    };
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(8), bg);
    p.rect_stroke(
        rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, pal.stroke),
        egui::epaint::StrokeKind::Inside,
    );
    // 图标：相框 + 山峰 + 太阳
    let inner = egui::Rect::from_center_size(rect.center(), Vec2::new(13.0, 10.0));
    p.rect_stroke(
        inner,
        CornerRadius::same(2),
        Stroke::new(1.0_f32, pal.text),
        egui::epaint::StrokeKind::Inside,
    );
    p.add(egui::Shape::convex_polygon(
        vec![
            egui::pos2(inner.left() + 2.0, inner.bottom() - 2.0),
            egui::pos2(inner.left() + 5.5, inner.bottom() - 6.0),
            egui::pos2(inner.left() + 9.5, inner.bottom() - 2.0),
        ],
        pal.text,
        Stroke::NONE,
    ));
    p.circle_filled(
        egui::pos2(inner.right() - 3.0, inner.top() + 3.0),
        1.2,
        pal.text,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

pub(super) fn labeled(ui: &mut Ui, label: &str, value: &mut String, hint: &str, pal: Palette) {
    // 标签与输入框同一行，长表单高度减半
    ui.horizontal(|ui| {
        ui.add_sized(
            [82.0, 20.0],
            egui::Label::new(RichText::new(label).size(10.0).color(pal.muted)),
        );
        ui.add(
            TextEdit::singleline(value)
                .hint_text(RichText::new(hint).color(hint_color(pal)))
                .font(egui::TextStyle::Monospace)
                .desired_width(ui.available_width()),
        );
    });
    ui.add_space(2.0);
}

/// 路径输入行：支持选文件 / 选目录；返回是否刚刚选择了新路径
pub(super) fn path_row(
    ui: &mut Ui,
    label: &str,
    value: &mut String,
    mode: PickMode,
    pal: Palette,
) -> bool {
    let mut picked: Option<PathBuf> = None;
    ui.horizontal(|ui| {
        ui.add_sized(
            [82.0, 20.0],
            egui::Label::new(RichText::new(label).size(10.0).color(pal.muted)),
        );
        // 预留选择按钮和控件间距；窄窗时避免按钮越过设置面板右边界。
        let width = (ui.available_width() - 70.0).max(56.0);
        ui.add(
            TextEdit::singleline(value)
                .hint_text(RichText::new("路径").color(hint_color(pal)))
                .font(egui::TextStyle::Monospace)
                .desired_width(width),
        );
        let button = |ui: &mut Ui, text: &str| -> bool {
            ui.add(
                egui::Button::new(RichText::new(text).size(10.0).color(pal.text))
                    .fill(pal.card_hover)
                    .corner_radius(6),
            )
            .clicked()
        };
        if mode == PickMode::File && button(ui, "选程序") {
            if let Some(p) = rfd::FileDialog::new().pick_file() {
                picked = Some(p);
            }
        }
        if mode == PickMode::Folder && button(ui, "选目录") {
            if let Some(p) = rfd::FileDialog::new().pick_folder() {
                picked = Some(p);
            }
        }
    });
    ui.add_space(2.0);
    if let Some(p) = picked {
        *value = p.to_string_lossy().to_string();
        true
    } else {
        false
    }
}

pub(super) fn stage_index(label: &str) -> Option<usize> {
    match label {
        "几何建模" | "几何" => Some(0),
        "网格划分" | "网格" => Some(1),
        // 前处理（qfx→case）、分区、求解都属于第 3 环节
        "求解计算"
        | "求解"
        | "求解中"
        | "前处理"
        | "前处理（uiToCore）"
        | "分区"
        | "QFLUX 分区"
        | "QFLUX 求解"
        | "结果合并"
        | "QFLUX 结果核验（串行）" => Some(2),
        "后处理" | "已完成" => Some(3),
        _ => None,
    }
}
