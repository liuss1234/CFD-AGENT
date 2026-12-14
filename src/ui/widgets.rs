//! 自绘控件与绘制辅助函数（全部为无状态自由函数）。
//!
//! 拆分自 `ui.rs`，仅做位置搬移，行为保持不变。

use super::*;

// ---------------------------------------------------------------------------
// 测试桩语义 ID 辅助
// ---------------------------------------------------------------------------
/// 文本 → 小写 ASCII 的 ID 片段：字母数字保留，空白/连字符转下划线，其余字符写成 u<码位>。
pub(super) fn id_slug(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        // 保留中文等字母数字，ID 对中文使用者可读；标点符号才转义。
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        } else if ch.is_ascii_whitespace() || ch == '_' || ch == '-' || ch == '.' {
            out.push('_');
        } else {
            out.push_str(&format!("u{:x}", ch as u32));
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "x".to_string()
    } else {
        trimmed
    }
}

/// 通用辅助控件没有调用方传入的业务键：用控件自身自动 ID 取稳定且帧内唯一的后缀。
fn auto_key(resp: &egui::Response) -> String {
    format!("{:08x}", resp.id.value() as u32)
}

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
            // 头部整行可展开/收起详情，按卡片自身 ID 注册
            crate::harness::on(
                &format!("h:widgets.tool_card.{}", auto_key(&head)),
                crate::harness::Role::Collapse,
                &head,
                tool_title(&card.name),
            );
            if head.clicked() && has_body {
                card.expanded = !card.expanded;
            }

            if !card.purpose.is_empty() {
                // 先说明这次调用要做什么，再展开命令与日志，便于判断是否走偏
                ui.add(
                    egui::Label::new(
                        RichText::new(format!("目的：{}", card.purpose))
                            .size(10.0)
                            .color(pal.muted),
                    )
                    .truncate(),
                )
                .on_hover_text(&card.purpose);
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
    let resp = egui::Frame::default()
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
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    // 整行摘要可点击展开明细，按分组自身 ID 注册
    crate::harness::on(
        &format!("h:widgets.tool_summary.{}", auto_key(&resp)),
        crate::harness::Role::Collapse,
        &resp,
        title,
    );
    resp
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
    chrome_button_ex(ui, label, pal, None)
}

/// 同一个字形（如「×」）可能在多处出现，调用方可指定语义 ID 避免撞号；
/// 指定后不再注册按字形推导的默认 ID。
pub(super) fn chrome_button_ex(
    ui: &mut Ui,
    label: &str,
    pal: Palette,
    id: Option<&str>,
) -> egui::Response {
    let btn = egui::Button::new(RichText::new(label).size(10.0).color(pal.muted))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(5)
        .min_size(Vec2::new(0.0, 22.0));
    let resp = ui.add(btn);
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let id = id
        .map(str::to_string)
        .unwrap_or_else(|| format!("h:widgets.chrome.{}", id_slug(label)));
    crate::harness::on(&id, crate::harness::Role::Button, &resp, label);
    resp
}

/// 顶部导航页签的图标类型（painter 自绘，不引入图标字体库）
#[derive(Clone, Copy)]
pub(super) enum NavIcon {
    Chat,
    History,
    Results,
    Settings,
}

/// 在 `rect` 内自绘页签小图标，线宽 1.2，与文字同色。
fn nav_icon(p: &egui::Painter, rect: egui::Rect, color: Color32, icon: NavIcon) {
    let s = rect.width();
    let c = rect.center();
    let stroke = Stroke::new(1.2_f32, color);
    match icon {
        NavIcon::Chat => {
            let bubble = egui::Rect::from_center_size(
                egui::pos2(c.x, c.y - s * 0.10),
                Vec2::new(s * 0.86, s * 0.60),
            );
            p.rect_stroke(
                bubble,
                CornerRadius::same(2),
                stroke,
                egui::epaint::StrokeKind::Inside,
            );
            // 气泡尾巴
            p.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(bubble.left() + s * 0.16, bubble.bottom() - 0.5),
                    egui::pos2(bubble.left() + s * 0.38, bubble.bottom() - 0.5),
                    egui::pos2(bubble.left() + s * 0.16, bubble.bottom() + s * 0.22),
                ],
                color,
                Stroke::NONE,
            ));
        }
        NavIcon::History => {
            p.circle_stroke(c, s * 0.40, stroke);
            p.line_segment([c, egui::pos2(c.x, c.y - s * 0.24)], stroke);
            p.line_segment([c, egui::pos2(c.x + s * 0.19, c.y + s * 0.07)], stroke);
        }
        NavIcon::Results => {
            let page =
                egui::Rect::from_center_size(c, Vec2::new(s * 0.64, s * 0.84));
            p.rect_stroke(
                page,
                CornerRadius::same(2),
                stroke,
                egui::epaint::StrokeKind::Inside,
            );
            for i in 1..=2 {
                let y = page.top() + page.height() * (0.36 + 0.24 * i as f32);
                p.line_segment(
                    [
                        egui::pos2(page.left() + s * 0.13, y),
                        egui::pos2(page.right() - s * 0.13, y),
                    ],
                    stroke,
                );
            }
        }
        NavIcon::Settings => {
            p.circle_stroke(c, s * 0.20, stroke);
            for i in 0..8 {
                let a = std::f32::consts::TAU * i as f32 / 8.0;
                let (sin, cos) = a.sin_cos();
                p.line_segment(
                    [
                        egui::pos2(c.x + cos * s * 0.28, c.y + sin * s * 0.28),
                        egui::pos2(c.x + cos * s * 0.44, c.y + sin * s * 0.44),
                    ],
                    stroke,
                );
            }
        }
    }
}

/// 标题栏分段导航：选中项用浅蓝实底 + 蓝字；`with_icon` 为真时「图标 + 文字」。
/// 窄窗口由调用方传入 `false` 退回纯文字，避免四个页签挤出右边界。
pub(super) fn nav_seg(
    ui: &mut Ui,
    label: &str,
    icon: NavIcon,
    active: bool,
    with_icon: bool,
    pal: Palette,
) -> bool {
    let (fill, fg, stroke) = if active {
        (
            pal.accent_soft,
            pal.accent,
            Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.45)),
        )
    } else {
        (Color32::TRANSPARENT, pal.muted, Stroke::NONE)
    };
    let font = FontId::proportional(10.5);
    let text_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), font.clone(), fg)
        .size()
        .x;
    let icon_w = if with_icon { 12.0 } else { 0.0 };
    let gap = if with_icon { 5.0 } else { 0.0 };
    let pad = 9.0;
    let width = pad * 2.0 + icon_w + gap + text_w;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 22.0), egui::Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(11), fill);
    if active {
        painter.rect_stroke(
            rect,
            CornerRadius::same(11),
            stroke,
            egui::epaint::StrokeKind::Inside,
        );
    }
    let mut x = rect.left() + pad;
    if with_icon {
        let icon_rect = egui::Rect::from_min_size(
            egui::pos2(x, rect.center().y - icon_w * 0.5),
            Vec2::splat(icon_w),
        );
        nav_icon(painter, icon_rect, fg, icon);
        x += icon_w + gap;
    }
    painter.text(
        egui::pos2(x, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font,
        fg,
    );
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    // 页签按视图语义命名，避免中文标签被转成码位
    let key = match label {
        "对话" => "chat".to_string(),
        "历史案例" => "history".to_string(),
        "结果文件" => "results".to_string(),
        "设置" => "settings".to_string(),
        other => id_slug(other),
    };
    crate::harness::on_val(
        &format!("h:widgets.nav.{key}"),
        crate::harness::Role::Radio,
        &resp,
        label,
        label,
    );
    resp.clicked()
}

/// 窗口控制图标按钮（最小化 / 关闭）
pub(super) fn icon_button(ui: &mut Ui, glyph: &str, pal: Palette) -> egui::Response {
    // 关闭按钮的 × 比最小化更大，便于点击
    let is_close = glyph == "×";
    let size = if is_close { 15.0 } else { 11.0 };
    let box_size = if is_close { 26.0 } else { 22.0 };
    let resp = ui
        .add(
            egui::Button::new(RichText::new(glyph).size(size).color(pal.muted))
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::NONE)
                .corner_radius(6)
                .min_size(Vec2::splat(box_size)),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    // 窗口控制按钮按语义固定命名，避免随图标字符变化
    let key = if is_close { "close" } else { "minimize" };
    crate::harness::on(
        &format!("h:widgets.window_icon.{key}"),
        crate::harness::Role::Button,
        &resp,
        glyph,
    );
    resp
}

/// 设置页分组图标类型（painter 自绘，不引入图标字体库）
#[derive(Clone, Copy)]
pub(super) enum GroupIcon {
    /// 界面风格：半明半暗双圆
    Theme,
    /// AI 引擎：三角节点网络
    Engine,
    /// 几何工具：三角轮廓
    Geometry,
    /// QFLUX：播放三角
    Qflux,
    /// 工作目录：文件夹
    Folder,
    /// 技能与 MCP：四宫格
    Extend,
}

/// 在 `rect` 内自绘分组图标（全部用基础图形，避免缺字显示成方框）。
fn group_icon(p: &egui::Painter, rect: egui::Rect, color: Color32, icon: GroupIcon) {
    let s = rect.width();
    let c = rect.center();
    let stroke = Stroke::new(1.3_f32, color);
    match icon {
        GroupIcon::Theme => {
            p.circle_filled(egui::pos2(c.x - s * 0.06, c.y), s * 0.25, color);
            p.circle_stroke(egui::pos2(c.x + s * 0.08, c.y), s * 0.22, stroke);
        }
        GroupIcon::Engine => {
            let a = egui::pos2(c.x, c.y - s * 0.24);
            let b = egui::pos2(c.x - s * 0.24, c.y + s * 0.18);
            let d = egui::pos2(c.x + s * 0.24, c.y + s * 0.18);
            p.line_segment([a, b], stroke);
            p.line_segment([b, d], stroke);
            p.line_segment([d, a], stroke);
            for n in [a, b, d] {
                p.circle_filled(n, s * 0.09, color);
            }
        }
        GroupIcon::Geometry => {
            let a = egui::pos2(c.x, c.y - s * 0.26);
            let b = egui::pos2(c.x - s * 0.26, c.y + s * 0.22);
            let d = egui::pos2(c.x + s * 0.26, c.y + s * 0.22);
            p.add(egui::Shape::closed_line(vec![a, b, d], stroke));
        }
        GroupIcon::Qflux => {
            p.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(c.x - s * 0.17, c.y - s * 0.25),
                    egui::pos2(c.x + s * 0.25, c.y),
                    egui::pos2(c.x - s * 0.17, c.y + s * 0.25),
                ],
                color,
                Stroke::NONE,
            ));
        }
        GroupIcon::Folder => {
            let r = egui::Rect::from_center_size(
                egui::pos2(c.x, c.y + s * 0.05),
                Vec2::new(s * 0.52, s * 0.36),
            );
            p.rect_filled(r, CornerRadius::same(2), color.gamma_multiply(0.35));
            p.rect_stroke(
                r,
                CornerRadius::same(2),
                stroke,
                egui::epaint::StrokeKind::Inside,
            );
            let tab = egui::Rect::from_min_size(
                egui::pos2(r.left(), r.top() - s * 0.11),
                Vec2::new(s * 0.22, s * 0.11),
            );
            p.rect_filled(tab, CornerRadius::same(1), color.gamma_multiply(0.35));
        }
        GroupIcon::Extend => {
            let half = s * 0.09;
            let off = s * 0.16;
            for (dx, dy) in [(-1.0_f32, -1.0_f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let q = egui::Rect::from_center_size(
                    egui::pos2(c.x + dx * off, c.y + dy * off),
                    Vec2::splat(half * 2.0),
                );
                p.rect_filled(q, CornerRadius::same(2), color);
            }
        }
    }
}

/// 设置页分组卡片：彩色图标 chip + 彩色加粗标题 + 柔和阴影，内容区自动铺满宽度。
pub(super) fn card_group(
    ui: &mut Ui,
    pal: Palette,
    title: &str,
    color: Color32,
    icon: GroupIcon,
    add: impl FnOnce(&mut Ui),
) {
    egui::Frame::default()
        .fill(pal.card)
        .stroke(Stroke::new(1.0_f32, pal.stroke))
        .corner_radius(10)
        .shadow(egui::epaint::Shadow {
            offset: [0, 2],
            blur: 10,
            spread: 0,
            color: Color32::from_black_alpha(if pal.dark { 70 } else { 16 }),
        })
        .inner_margin(Margin::symmetric(12, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (chip, _) = ui.allocate_exact_size(Vec2::splat(20.0), egui::Sense::hover());
                ui.painter()
                    .rect_filled(chip, CornerRadius::same(6), color.gamma_multiply(0.16));
                group_icon(ui.painter(), chip.shrink(2.0), color, icon);
                ui.add_space(7.0);
                ui.label(RichText::new(title).size(12.0).strong().color(color));
            });
            ui.add_space(7.0);
            add(ui);
        });
    ui.add_space(10.0);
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
    let key = match text {
        "技能" => "skills".to_string(),
        "MCP" => "mcp".to_string(),
        "知识库" => "kb".to_string(),
        other => id_slug(other),
    };
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    crate::harness::on_val(
        &format!("h:widgets.tab.{key}"),
        crate::harness::Role::Radio,
        &resp,
        text,
        text,
    );
    resp.clicked()
}

/// 开启/关闭开关（清单式扩展列表右侧使用）
pub(super) fn switch(
    ui: &mut Ui,
    on: bool,
    pal: Palette,
    id: Option<&str>,
    label: &str,
) -> egui::Response {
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
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    let id = id
        .map(str::to_string)
        .unwrap_or_else(|| format!("h:widgets.switch.{}", auto_key(&resp)));
    crate::harness::on_val(
        &id,
        crate::harness::Role::Toggle,
        &resp,
        label,
        if on { "on" } else { "off" },
    );
    resp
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
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    crate::harness::on(
        "h:widgets.shot",
        crate::harness::Role::Button,
        &resp,
        "截图",
    );
    resp
}

pub(super) fn labeled(ui: &mut Ui, label: &str, value: &mut String, hint: &str, pal: Palette) {
    // 标签与输入框同一行，长表单高度减半
    ui.horizontal(|ui| {
        ui.add_sized(
            [82.0, 20.0],
            egui::Label::new(RichText::new(label).size(10.0).color(pal.muted)),
        );
        let resp = ui.add(
            TextEdit::singleline(value)
                .hint_text(RichText::new(hint).color(hint_color(pal)))
                .font(egui::TextStyle::Monospace)
                .desired_width(ui.available_width()),
        );
        crate::harness::on_val(
            &format!("h:widgets.field.{}", id_slug(label)),
            crate::harness::Role::Input,
            &resp,
            label,
            value.as_str(),
        );
    });
    ui.add_space(2.0);
}

/// 路径输入行：返回是否点击了“选程序 / 选目录”。
///
/// 对话框由调用方通过 `App::start_pick` 异步发起，避免阻塞 UI 线程。
pub(super) fn path_row(
    ui: &mut Ui,
    label: &str,
    value: &mut String,
    mode: PickMode,
    pal: Palette,
) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.add_sized(
            [82.0, 20.0],
            egui::Label::new(RichText::new(label).size(10.0).color(pal.muted)),
        );
        // 预留选择按钮和控件间距；窄窗时避免按钮越过设置面板右边界。
        let width = (ui.available_width() - 70.0).max(56.0);
        let resp = ui.add(
            TextEdit::singleline(value)
                .hint_text(RichText::new("路径").color(hint_color(pal)))
                .font(egui::TextStyle::Monospace)
                .desired_width(width),
        );
        crate::harness::on_val(
            &format!("h:widgets.path_input.{}", id_slug(label)),
            crate::harness::Role::Input,
            &resp,
            label,
            value.as_str(),
        );
        let button = |ui: &mut Ui, text: &str| -> bool {
            let resp = ui.add(
                egui::Button::new(RichText::new(text).size(10.0).color(pal.text))
                    .fill(pal.card_hover)
                    .corner_radius(6),
            );
            crate::harness::on(
                &format!("h:widgets.path_pick.{}", id_slug(label)),
                crate::harness::Role::Button,
                &resp,
                text,
            );
            resp.clicked()
        };
        if mode == PickMode::File && button(ui, "选程序") {
            clicked = true;
        }
        if mode == PickMode::Folder && button(ui, "选目录") {
            clicked = true;
        }
    });
    ui.add_space(2.0);
    clicked
}

/// 自动关联路径行：只读展示识别结果，识别失败时才提示手动选择。
///
/// 返回是否点击了右侧“选择 / 更换”按钮（对话框仍由调用方异步发起）。
pub(super) fn auto_path_row(ui: &mut Ui, label: &str, value: &str, resolved: bool, pal: Palette) -> bool {
    let mut clicked = false;
    ui.horizontal(|ui| {
        ui.add_sized(
            [82.0, 20.0],
            egui::Label::new(RichText::new(label).size(10.0).color(pal.muted)),
        );
        let width = (ui.available_width() - 52.0).max(56.0);
        let (text, color) = if resolved {
            (elide_path(value, 56), pal.muted)
        } else {
            ("未检测到，请手动选择".to_string(), pal.warn)
        };
        let resp = ui.add_sized(
            [width, 20.0],
            egui::Label::new(RichText::new(text).size(10.0).monospace().color(color)).truncate(),
        );
        if resolved && !value.trim().is_empty() {
            resp.on_hover_text(value);
        }
        let text = if resolved { "更换" } else { "选择" };
        let resp = ui.add(
            egui::Button::new(RichText::new(text).size(10.0).color(pal.text))
                .fill(pal.card_hover)
                .corner_radius(6),
        );
        crate::harness::on(
            &format!("h:widgets.auto_path_pick.{}", id_slug(label)),
            crate::harness::Role::Button,
            &resp,
            text,
        );
        if resp.clicked() {
            clicked = true;
        }
    });
    ui.add_space(2.0);
    clicked
}

/// 路径过长时保留盘符与末尾两级，避免撑破窄面板
fn elide_path(path: &str, max: usize) -> String {
    if path.chars().count() <= max {
        return path.to_string();
    }
    let parts: Vec<&str> = path.split(['\\', '/']).collect();
    if parts.len() >= 3 {
        let tail = format!("{}\\{}", parts[parts.len() - 2], parts[parts.len() - 1]);
        let s = format!("{}\\…\\{}", parts[0], tail);
        if s.chars().count() <= max {
            return s;
        }
    }
    let cut: String = path.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut)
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
