//! 字体与全局样式：集中管理 CJK / 粗体字体加载和 egui 主题。
//!
//! 拆分自 `ui.rs`，仅做位置搬移，行为保持不变。

use eframe::egui::{self, CornerRadius, FontFamily, FontId, Margin, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::Arc;

use super::Palette;

/// 注册中文与粗体字体（粗体缺失时由 Markdown 渲染层回退到强调色）
pub(super) fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(bytes) = load_cjk_font() {
        fonts.font_data.insert(
            "cjk".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "cjk".to_owned());
        // 等宽族先使用真正的等宽英数字，只有中文字符回退到微软雅黑。
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .push("cjk".to_owned());
    }
    // 英文与数字使用系统 Segoe UI，中文由微软雅黑回退，避免各区域字体杂乱。
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        fonts.font_data.insert(
            "ui-latin".into(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "ui-latin".into());
    }
    // 粗体字族：用于 Markdown 的 **强调**；缺字体时由渲染层回退到强调色
    if let Some(bytes) = load_bold_font() {
        fonts.font_data.insert(
            "cjk_bold".to_owned(),
            Arc::new(egui::FontData::from_owned(bytes)),
        );
        let mut families = fonts
            .families
            .get(&FontFamily::Proportional)
            .cloned()
            .unwrap_or_default();
        families.insert(0, "cjk_bold".to_owned());
        if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\seguisb.ttf") {
            fonts.font_data.insert(
                "ui-semibold".into(),
                Arc::new(egui::FontData::from_owned(bytes)),
            );
            families.insert(0, "ui-semibold".into());
        }
        let _ = fonts
            .families
            .insert(FontFamily::Name("bold".into()), families);
        crate::markdown::BOLD_OK.store(true, std::sync::atomic::Ordering::Relaxed);
    }
    ctx.set_fonts(fonts);
}

/// 粗体字体（微软雅黑 Bold；其他平台回退到常见中文黑体）
fn load_bold_font() -> Option<Vec<u8>> {
    for name in [
        r"C:\Windows\Fonts\msyhbd.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Bold.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
    ] {
        if let Ok(bytes) = std::fs::read(name) {
            if !bytes.is_empty() {
                return Some(bytes);
            }
        }
    }
    None
}

/// 优先加载 Windows 自带微软雅黑（msyh.ttc），其余平台回退到常见中文黑体
fn load_cjk_font() -> Option<Vec<u8>> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("QFLUX_AGENT_FONT") {
        candidates.push(PathBuf::from(p));
    }
    // Windows（微软雅黑 → 黑体 → 宋体 → 等线）
    for name in [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyhbd.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        r"C:\Windows\Fonts\simsun.ttc",
        r"C:\Windows\Fonts\Deng.ttf",
    ] {
        candidates.push(PathBuf::from(name));
    }
    // Linux / macOS
    for name in [
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-zenhei.ttc",
        "/usr/share/fonts/truetype/arphic/uming.ttc",
        "/System/Library/Fonts/PingFang.ttc",
    ] {
        candidates.push(PathBuf::from(name));
    }
    for p in candidates {
        if let Ok(bytes) = std::fs::read(&p) {
            if !bytes.is_empty() {
                return Some(bytes);
            }
        }
    }
    None
}

/// 按色板生成 egui 全局样式（主题切换时重新调用）
pub(super) fn apply_style(ctx: &egui::Context, pal: Palette) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(7.0, 6.0);
    style.spacing.button_padding = Vec2::new(9.0, 4.0);
    style.spacing.menu_margin = Margin::same(8);
    style.visuals = if pal.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    style.visuals.panel_fill = pal.bg;
    style.visuals.window_fill = pal.bg;
    style.visuals.extreme_bg_color = pal.input_bg;
    style.visuals.faint_bg_color = pal.panel;
    style.visuals.override_text_color = Some(pal.text);
    style.visuals.window_stroke = Stroke::new(1.0_f32, pal.stroke);
    style.visuals.hyperlink_color = pal.accent;
    style.visuals.warn_fg_color = pal.warn;
    style.visuals.error_fg_color = pal.err;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.stroke);
    style.visuals.widgets.inactive.bg_fill = pal.card;
    style.visuals.widgets.inactive.weak_bg_fill = pal.card;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.stroke);
    style.visuals.widgets.hovered.bg_fill = pal.card_hover;
    style.visuals.widgets.hovered.weak_bg_fill = pal.card_hover;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.45));
    style.visuals.widgets.active.bg_fill = pal.accent;
    style.visuals.widgets.active.weak_bg_fill = pal.accent;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, pal.accent);
    style.visuals.selection.bg_fill = pal.accent.gamma_multiply(0.35);
    style.visuals.selection.stroke = Stroke::new(1.0_f32, pal.accent);
    // 浅色主题下显式设置前景色，避免单选/复选框文字偏浅
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text);
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, pal.text);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, pal.on_accent);
    for w in [
        &mut style.visuals.widgets.inactive,
        &mut style.visuals.widgets.hovered,
        &mut style.visuals.widgets.active,
        &mut style.visuals.widgets.noninteractive,
    ] {
        w.corner_radius = CornerRadius::same(8);
    }
    for (name, size, family) in [
        (egui::TextStyle::Heading, 16.0_f32, FontFamily::Proportional),
        (egui::TextStyle::Body, 12.5, FontFamily::Proportional),
        (egui::TextStyle::Button, 11.0, FontFamily::Proportional),
        (egui::TextStyle::Small, 10.0, FontFamily::Proportional),
        (egui::TextStyle::Monospace, 10.5, FontFamily::Monospace),
    ] {
        style.text_styles.insert(name, FontId::new(size, family));
    }
    // egui 0.31 把样式按主题分槽保存（dark_style / light_style），而 `set_style`
    // 只写入“当前活动主题”对应的那一套。主题偏好默认跟随系统，而系统主题
    // （RawInput.system_theme）首帧前为空、之后才由窗口事件回填，活动主题可能在
    // 启动后被切换到另一套槽位；未写入的槽位仍是 egui 默认样式，于是 ComboBox、
    // Button、输入光标等内置控件退回浅色底 / 亮蓝激活态，与自定义暗色色板冲突。
    // 这里固定主题偏好，并把同一套样式同时写入两个槽位，保证任何主题下配色一致。
    ctx.set_theme(if pal.dark {
        egui::Theme::Dark
    } else {
        egui::Theme::Light
    });
    ctx.set_style_of(egui::Theme::Dark, style.clone());
    ctx.set_style_of(egui::Theme::Light, style);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 样式必须同时写入 dark / light 两个槽位，避免内置控件退回 egui 默认浅色。
    #[test]
    fn style_is_written_to_both_theme_slots() {
        for pal in [Palette::DARK, Palette::QFLUX] {
            let ctx = egui::Context::default();
            apply_style(&ctx, pal);
            for theme in [egui::Theme::Dark, egui::Theme::Light] {
                let style = ctx.style_of(theme);
                assert_eq!(style.visuals.panel_fill, pal.bg);
                assert_eq!(style.visuals.widgets.inactive.bg_fill, pal.card);
                assert_eq!(style.visuals.widgets.active.bg_fill, pal.accent);
            }
            assert_eq!(
                ctx.theme(),
                if pal.dark {
                    egui::Theme::Dark
                } else {
                    egui::Theme::Light
                }
            );
        }
    }
}
