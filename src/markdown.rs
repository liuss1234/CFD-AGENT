//! 轻量 Markdown 渲染
//!
//! 对话区助手消息常见 `**粗体**`、`` `代码` ``、``` 代码块、标题与列表。
//! 这里不引入第三方解析器，只做够用的行级解析，避免把标记原样显示给用户。
//! 支持：代码块、# 标题、- / * 列表、**粗体**、`行内代码`、--- 分隔线。

use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontFamily, FontId, RichText, Ui};
use std::sync::atomic::{AtomicBool, Ordering};

/// 是否成功加载粗体字族；未加载时用强调色代替粗体
pub static BOLD_OK: AtomicBool = AtomicBool::new(false);

/// 渲染样式：由调用方按当前主题色板传入
pub struct MdStyle {
    /// 正文颜色
    pub text: Color32,
    /// 次要文字（备用，留给未来的弱化文本渲染）
    #[allow(dead_code)]
    pub muted: Color32,
    /// 强调色：标题与粗体回退色
    pub accent: Color32,
    /// 代码块 / 行内代码底色
    pub code_bg: Color32,
    /// 代码块边框色
    pub stroke: Color32,
    /// 正文字号
    pub size: f32,
}

/// 渲染一段 Markdown 文本
pub fn render(ui: &mut Ui, text: &str, st: &MdStyle) {
    let mut in_code = false;
    let mut code = String::new();

    for raw in text.split('\n') {
        let line = raw.trim_end();
        let trimmed = line.trim_start();

        // 代码块围栏
        if trimmed.starts_with("```") {
            if in_code {
                code_block(ui, st, &code);
                code.clear();
                in_code = false;
            } else {
                in_code = true;
            }
            continue;
        }
        if in_code {
            if !code.is_empty() {
                code.push('\n');
            }
            code.push_str(line);
            continue;
        }

        // 空行
        if trimmed.is_empty() {
            ui.add_space(4.0);
            continue;
        }
        // 分隔线
        if trimmed == "---" || trimmed == "***" {
            ui.add_space(2.0);
            ui.separator();
            ui.add_space(2.0);
            continue;
        }
        // 标题 # / ## / ###
        let hashes = trimmed.chars().take_while(|c| *c == '#').count();
        if (1..=4).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let body = trimmed[hashes..].trim();
            ui.add_space(3.0);
            paragraph(ui, body, st, st.size + 2.0, st.accent, 0.0);
            ui.add_space(1.0);
            continue;
        }
        // 列表项：统一替换为圆点并缩进
        if let Some(body) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            paragraph(ui, &format!("• {}", body), st, st.size, st.text, 10.0);
            ui.add_space(1.0);
            continue;
        }
        paragraph(ui, line, st, st.size, st.text, 0.0);
    }

    // 流式输出时围栏可能尚未闭合，仍按代码块显示
    if in_code && !code.is_empty() {
        code_block(ui, st, &code);
    }
}

/// 普通段落：行内粗体 / 行内代码 + 自动换行、可选中复制
fn paragraph(ui: &mut Ui, text: &str, st: &MdStyle, size: f32, color: Color32, indent: f32) {
    let job = inline_job(text, st, size, color, ui.available_width(), indent);
    ui.add(egui::Label::new(job).wrap().selectable(true));
}

/// 代码块：等宽字、浅底、自动换行（不产生横向滚动）
fn code_block(ui: &mut Ui, st: &MdStyle, code: &str) {
    ui.add_space(2.0);
    egui::Frame::default()
        .fill(st.code_bg)
        .stroke(egui::Stroke::new(1.0_f32, st.stroke))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new(code)
                        .font(FontId::monospace((st.size - 1.0).max(8.0)))
                        .color(st.text),
                )
                .wrap()
                .selectable(true),
            );
        });
    ui.add_space(2.0);
}

/// 行内解析：`**粗体**` 与 `` `代码` ``，其余按正文
fn inline_job(
    text: &str,
    st: &MdStyle,
    size: f32,
    color: Color32,
    width: f32,
    indent: f32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    job.wrap.max_width = width.max(40.0);
    let mut first = true;
    let mut rest = text;

    while !rest.is_empty() {
        let bold_at = rest.find("**");
        let code_at = rest.find('`');
        let next = match (bold_at, code_at) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some(i) = next else {
            push(&mut job, rest, st, size, color, indent, &mut first);
            break;
        };
        if i > 0 {
            push(&mut job, &rest[..i], st, size, color, indent, &mut first);
            rest = &rest[i..];
            continue;
        }
        if let Some(body) = rest.strip_prefix("**") {
            if let Some(end) = body.find("**") {
                let leading = take_leading(indent, &mut first);
                job.append(&body[..end], leading, bold_fmt(st, size, color));
                rest = &body[end + 2..];
                continue;
            }
        } else if let Some(body) = rest.strip_prefix('`') {
            if let Some(end) = body.find('`') {
                let leading = take_leading(indent, &mut first);
                job.append(&body[..end], leading, code_fmt(st, size));
                rest = &body[end + 1..];
                continue;
            }
        }
        // 标记未闭合：原样输出，避免吞掉正文
        push(&mut job, rest, st, size, color, indent, &mut first);
        break;
    }
    job
}

/// 追加普通文本段（缩进只作用于首个段）
fn push(
    job: &mut LayoutJob,
    text: &str,
    st: &MdStyle,
    size: f32,
    color: Color32,
    indent: f32,
    first: &mut bool,
) {
    let leading = take_leading(indent, first);
    job.append(text, leading, plain_fmt(st, size, color));
}

fn take_leading(indent: f32, first: &mut bool) -> f32 {
    if *first {
        *first = false;
        indent
    } else {
        0.0
    }
}

fn plain_fmt(_st: &MdStyle, size: f32, color: Color32) -> TextFormat {
    TextFormat {
        font_id: FontId::new(size, FontFamily::Proportional),
        color,
        ..Default::default()
    }
}

fn bold_fmt(st: &MdStyle, size: f32, color: Color32) -> TextFormat {
    if BOLD_OK.load(Ordering::Relaxed) {
        TextFormat {
            font_id: FontId::new(size, FontFamily::Name("bold".into())),
            color,
            ..Default::default()
        }
    } else {
        // 没有粗体字体时用强调色表示强调
        TextFormat {
            font_id: FontId::new(size, FontFamily::Proportional),
            color: st.accent,
            ..Default::default()
        }
    }
}

fn code_fmt(st: &MdStyle, size: f32) -> TextFormat {
    TextFormat {
        font_id: FontId::new((size - 0.5).max(8.0), FontFamily::Monospace),
        color: st.text,
        background: st.code_bg,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style() -> MdStyle {
        MdStyle {
            text: Color32::WHITE,
            muted: Color32::GRAY,
            accent: Color32::BLUE,
            code_bg: Color32::BLACK,
            stroke: Color32::GRAY,
            size: 12.5,
        }
    }

    #[test]
    fn strips_inline_markers() {
        let st = style();
        let job = inline_job("**问题**：`CurvesList` 缺括号", &st, 12.0, st.text, 300.0, 0.0);
        // 标记不应出现在渲染文本里
        assert!(!job.text.contains("**"), "{}", job.text);
        assert!(!job.text.contains('`'), "{}", job.text);
        assert!(job.text.contains("CurvesList"));
        // 粗体 + 正文 + 代码 + 正文
        assert!(job.sections.len() >= 3, "{}", job.sections.len());
    }

    #[test]
    fn unclosed_marker_kept_as_text() {
        let st = style();
        let job = inline_job("未闭合 ** 粗体标记", &st, 12.0, st.text, 300.0, 0.0);
        assert!(job.text.contains("**"), "{}", job.text);
    }
}
