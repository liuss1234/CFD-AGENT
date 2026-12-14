//! 轻量 Markdown 渲染
//!
//! 对话区助手消息常见 `**粗体**`、`` `代码` ``、``` 代码块、标题与列表。
//! 在本地解析常用 Markdown；图片在后台解码，文件路径相对当前案例解析。
//! 支持：表格、图片预览、文件/网页链接、标题、重点引用、列表、粗体与可复制代码块。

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

mod assets;
pub use assets::Viewer;
pub(crate) use assets::open_path;
use std::path::PathBuf;

/// 表格宽度参数：小窗口内横向滚动，单元格自动换行，不把聊天页面整体撑宽。
const TABLE_MIN_COLUMN: f32 = 66.0;
const TABLE_ROW_MIN: f32 = 34.0;
const TABLE_PAD_X: f32 = 9.0;
const TABLE_PAD_Y: f32 = 6.0;
const BODY_LINE_HEIGHT: f32 = 1.45;
/// 上限适度放宽：宽窗口下把多余宽度交给内容列，减少长文本被压成多行。
const TABLE_MAX_COLUMN: f32 = 420.0;

#[derive(Debug, PartialEq)]
enum Block {
    Line(String),
    Heading(usize, String),
    Quote(String),
    Rule,
    Code(String, String),
    Table(Vec<String>, Vec<Vec<String>>, Vec<Option<egui::Align>>),
}

/// 拆分表格行，保留代码中的竖线与转义竖线。
fn table_cells(line: &str) -> Vec<String> {
    let line = line.trim().trim_start_matches('|');
    let line = if line.ends_with('|') && !line.ends_with("\\|") {
        &line[..line.len() - 1]
    } else {
        line
    };
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut code = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                cell.push('|');
                chars.next();
            }
            '`' => {
                code = !code;
                cell.push(c);
            }
            '|' if !code => {
                cells.push(cell.trim().to_owned());
                cell.clear();
            }
            _ => cell.push(c),
        }
    }
    cells.push(cell.trim().to_owned());
    cells
}
fn is_table_separator(line: &str, columns: usize) -> bool {
    let cells = table_cells(line);
    cells.len() == columns
        && cells.iter().all(|cell| {
            let body = cell.trim_matches(':');
            body.len() >= 3 && body.bytes().all(|b| b == b'-')
        })
}
fn blocks(text: &str) -> Vec<Block> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i].trim();
        if let Some(language) = line.strip_prefix("```") {
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with("```") {
                code.push(lines[i]);
                i += 1;
            }
            out.push(Block::Code(language.trim().to_owned(), code.join("\n")));
            i += 1;
            continue;
        }
        if i + 1 < lines.len() && line.contains('|') {
            let header = table_cells(line);
            if header.len() > 1 && is_table_separator(lines[i + 1], header.len()) {
                let alignment = table_cells(lines[i + 1])
                    .iter()
                    .map(|cell| match (cell.starts_with(':'), cell.ends_with(':')) {
                        (true, true) => Some(egui::Align::Center),
                        (false, true) => Some(egui::Align::RIGHT),
                        (true, false) => Some(egui::Align::LEFT),
                        _ => None,
                    })
                    .collect();
                i += 2;
                let mut rows = Vec::new();
                while i < lines.len() && lines[i].contains('|') && !lines[i].trim().is_empty() {
                    let mut row = table_cells(lines[i]);
                    row.resize(header.len(), String::new());
                    row.truncate(header.len());
                    rows.push(row);
                    i += 1;
                }
                out.push(Block::Table(header, rows, alignment));
                continue;
            }
        }
        let level = line.bytes().take_while(|b| *b == b'#').count();
        if (1..=6).contains(&level) && line[level..].starts_with(' ') {
            out.push(Block::Heading(level, line[level..].trim().to_owned()));
        } else if let Some(body) = line.strip_prefix("> ") {
            out.push(Block::Quote(body.to_owned()));
        } else if matches!(line, "---" | "***" | "___") {
            out.push(Block::Rule);
        } else {
            out.push(Block::Line(lines[i].to_owned()));
        }
        i += 1;
    }
    out
}

/// Markdown 的链接目标允许中文、空格、Windows 路径及嵌套括号；原生文件打开不经 shell。
fn link_at(text: &str, start: usize) -> Option<(usize, String, String, bool)> {
    let image = text[start..].starts_with("![");
    let offset = start + if image { 2 } else { 1 };
    let end = offset + text[offset..].find(']')?;
    if !text[end + 1..].starts_with('(') {
        return None;
    }
    let target_start = end + 2;
    let mut depth = 1;
    for (index, ch) in text[target_start..].char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            let target = text[target_start..target_start + index]
                .trim()
                .trim_matches(['<', '>'])
                .to_owned();
            return Some((
                target_start + index + 1,
                text[offset..end].to_owned(),
                target,
                image,
            ));
        }
    }
    None
}

/// 渲染回答；同一个 Viewer 复用纹理与放大预览状态。
pub fn render(ui: &mut Ui, text: &str, st: &MdStyle, viewer: &mut Viewer, bases: &[PathBuf]) {
    for (index, block) in blocks(text).into_iter().enumerate() {
        ui.push_id(index, |ui| match block {
            Block::Code(language, code) => code_block(ui, st, &language, &code),
            Block::Table(header, rows, alignment) => {
                table(ui, st, &header, &rows, viewer, bases, Some(&alignment))
            }
            Block::Rule => {
                ui.separator();
            }
            Block::Heading(level, body) => {
                ui.add_space(if level <= 2 { 10.0 } else { 5.0 });
                let size = st.size
                    + match level {
                        1 => 5.0,
                        2 => 3.0,
                        _ => 1.0,
                    };
                paragraph(ui, &format!("**{body}**"), st, size, st.accent, 0.0);
            }
            Block::Quote(body) => {
                egui::Frame::NONE
                    .fill(st.code_bg)
                    .stroke(egui::Stroke::new(1.0_f32, st.stroke))
                    .corner_radius(6)
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        rich_line(ui, &body, st, viewer, bases);
                    });
            }
            Block::Line(line) => {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    ui.add_space(5.0);
                } else if let Some(body) = trimmed
                    .strip_prefix("- ")
                    .or_else(|| trimmed.strip_prefix("* "))
                {
                    rich_line(ui, &format!("• {body}"), st, viewer, bases);
                } else {
                    rich_line(ui, &line, st, viewer, bases);
                }
            }
        });
    }
}

fn rich_line(ui: &mut Ui, text: &str, st: &MdStyle, viewer: &mut Viewer, bases: &[PathBuf]) {
    let mut start = 0;
    let mut index = 0;
    let mut code = false;
    while index < text.len() {
        let ch = text[index..].chars().next().unwrap();
        if ch == '`' {
            code = !code;
        }
        if !code && (ch == '[' || text[index..].starts_with("![")) {
            if let Some((end, title, target, image)) = link_at(text, index) {
                if start < index {
                    paragraph(ui, &text[start..index], st, st.size, st.text, 0.0);
                }
                if image {
                    viewer.picture(ui, &title, &target, bases, st);
                } else {
                    viewer.link(ui, &title, &target, bases, st);
                }
                index = end;
                start = end;
                continue;
            }
        }
        index += ch.len_utf8();
    }
    if start < text.len() {
        paragraph(ui, &text[start..], st, st.size, st.text, 0.0);
    }
}

/// 普通段落支持选择复制；行内代码不改变脚本/路径的内容。
fn paragraph(ui: &mut Ui, text: &str, st: &MdStyle, size: f32, color: Color32, indent: f32) {
    let job = inline_job(text, st, size, color, ui.available_width(), indent);
    ui.add(egui::Label::new(job).wrap().selectable(true));
}

/// 表格使用已测量的行高与单元格矩形；短文本在多行旁仍保持上下居中。
fn table(
    ui: &mut Ui,
    st: &MdStyle,
    header: &[String],
    rows: &[Vec<String>],
    viewer: &mut Viewer,
    bases: &[PathBuf],
    explicit: Option<&[Option<egui::Align>]>,
) {
    if header.is_empty() {
        return;
    }
    let widths = table_widths(ui, st, header, rows);
    let numeric: Vec<bool> = (0..header.len())
        .map(|column| {
            let values: Vec<_> = rows
                .iter()
                .filter_map(|row| row.get(column))
                .filter(|cell| !matches!(cell.trim(), "" | "—" | "-" | "N/A"))
                .collect();
            !values.is_empty()
                && values
                    .iter()
                    .all(|cell| is_numeric_cell(&cell_text(cell).0))
        })
        .collect();
    let alignment: Vec<_> = numeric
        .iter()
        .enumerate()
        .map(|(i, numeric)| {
            explicit
                .and_then(|values| values.get(i))
                .copied()
                .flatten()
                .unwrap_or(if *numeric {
                    egui::Align::RIGHT
                } else {
                    egui::Align::LEFT
                })
        })
        .collect();
    ui.horizontal(|ui| {
        // 工具栏与表格同宽，窄表时右侧「复制表格」仍贴着表格边缘。
        ui.set_max_width(widths.iter().sum::<f32>().min(ui.available_width()));
        ui.label(
            RichText::new(format!("{} 项结果", rows.len()))
                .size(12.0)
                .color(st.muted),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("复制表格")
                .on_hover_text("复制为可粘贴到 Excel 的表格")
                .clicked()
            {
                let text = std::iter::once(header.to_vec())
                    .chain(rows.iter().cloned())
                    .map(|row| {
                        row.iter()
                            .map(|cell| {
                                let value = inline_job(
                                    &cell_text(cell).0,
                                    st,
                                    st.size,
                                    st.text,
                                    f32::INFINITY,
                                    0.0,
                                )
                                .text;
                                if value.contains(['\t', '\n', '"']) {
                                    format!("\"{}\"", value.replace('"', "\"\""))
                                } else {
                                    value
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("\t")
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                ui.ctx().copy_text(text);
            }
        });
    });
    egui::ScrollArea::horizontal()
        .id_salt("table-scroll")
        .auto_shrink([false, true])
        .show(ui, |ui| {
            let start = ui.cursor().min;
            table_row(
                ui, st, header, &widths, &alignment, &numeric, true, false, viewer, bases,
            );
            for (index, row) in rows.iter().enumerate() {
                table_row(
                    ui,
                    st,
                    row,
                    &widths,
                    &alignment,
                    &numeric,
                    false,
                    index % 2 == 1,
                    viewer,
                    bases,
                );
            }
            let rect = egui::Rect::from_min_max(
                start,
                egui::pos2(start.x + widths.iter().sum::<f32>(), ui.min_rect().bottom()),
            );
            ui.painter().rect_stroke(
                rect,
                6,
                egui::Stroke::new(1.0_f32, st.stroke),
                egui::StrokeKind::Inside,
            );
        });
}

/// 按内容估算列宽，窄窗保留最小列宽并局部滚动，宽窗按内容权重分配空间。
fn table_widths(ui: &Ui, st: &MdStyle, header: &[String], rows: &[Vec<String>]) -> Vec<f32> {
    let desired: Vec<f32> = header
        .iter()
        .enumerate()
        .map(|(column, title)| {
            let width = std::iter::once(title)
                .chain(rows.iter().take(60).filter_map(|row| row.get(column)))
                .map(|cell| {
                    ui.fonts(|fonts| {
                        fonts
                            .layout_no_wrap(
                                cell_text(cell).0,
                                FontId::proportional(st.size),
                                st.text,
                            )
                            .size()
                            .x
                    })
                })
                .fold(0.0_f32, f32::max);
            (width + TABLE_PAD_X * 2.0).clamp(TABLE_MIN_COLUMN, TABLE_MAX_COLUMN)
        })
        .collect();
    // 内容自适应：内容总宽未占满可用宽度时按实际内容显示，避免单列数字表被拉宽；
    // 超出可用宽度时等比收缩（保留最小可读列宽），由外层横向滚动承接。
    let total = desired.iter().sum::<f32>();
    let available = ui
        .available_width()
        .max(TABLE_MIN_COLUMN * header.len() as f32);
    if total <= available {
        desired
    } else {
        let scale = available / total;
        desired
            .iter()
            .map(|width| (width * scale).max(TABLE_MIN_COLUMN * 0.7))
            .collect()
    }
}

fn is_numeric_cell(text: &str) -> bool {
    let text = text.trim().trim_matches(['*', '`']).replace('−', "-");
    let first = text
        .split_whitespace()
        .next()
        .unwrap_or("")
        .trim_end_matches(['%', '％'])
        .replace(',', "");
    first.parse::<f64>().is_ok_and(f64::is_finite)
}

/// 提取链接可读名称；表格里使用紧凑链接，不在单元格里塞进缩略图和多排按钮。
fn cell_text(text: &str) -> (String, Option<String>) {
    let mut out = String::new();
    let mut target = None;
    let mut index = 0;
    while index < text.len() {
        if text[index..].starts_with('[') || text[index..].starts_with("![") {
            if let Some((end, title, link, _)) = link_at(text, index) {
                out.push_str(&title);
                if target.is_none() {
                    target = Some(link);
                }
                index = end;
                continue;
            }
        }
        let ch = text[index..].chars().next().unwrap();
        out.push(ch);
        index += ch.len_utf8();
    }
    (
        out.replace("<br>", "\n")
            .replace("<br/>", "\n")
            .replace("<br />", "\n"),
        target,
    )
}

fn mix_color(a: Color32, b: Color32, amount: f32) -> Color32 {
    let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * amount).round() as u8;
    Color32::from_rgb(
        channel(a.r(), b.r()),
        channel(a.g(), b.g()),
        channel(a.b(), b.b()),
    )
}

#[allow(clippy::too_many_arguments)]
fn table_row(
    ui: &mut Ui,
    st: &MdStyle,
    cells: &[String],
    widths: &[f32],
    align: &[egui::Align],
    numeric: &[bool],
    header: bool,
    striped: bool,
    viewer: &mut Viewer,
    bases: &[PathBuf],
) {
    let jobs: Vec<_> = widths
        .iter()
        .enumerate()
        .map(|(i, width)| {
            let (text, link) = cell_text(cells.get(i).map(String::as_str).unwrap_or(""));
            let body = if header { format!("**{text}**") } else { text };
            let mut job = inline_job(
                &body,
                st,
                st.size,
                if link.is_some() { st.accent } else { st.text },
                width - TABLE_PAD_X * 2.0,
                0.0,
            );
            if numeric[i] && !header {
                for section in &mut job.sections {
                    section.format.font_id.family = FontFamily::Monospace;
                }
            }
            let galley = ui.fonts(|fonts| fonts.layout_job(job.clone()));
            (job, galley, link)
        })
        .collect();
    let height = jobs
        .iter()
        .map(|(_, galley, _)| galley.size().y + TABLE_PAD_Y * 2.0)
        .fold(TABLE_ROW_MIN, f32::max)
        .ceil();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(widths.iter().sum(), height),
        egui::Sense::hover(),
    );
    let fill = if header {
        mix_color(st.code_bg, st.stroke, 0.55)
    } else if striped {
        mix_color(st.code_bg, st.stroke, 0.16)
    } else {
        st.code_bg
    };
    ui.painter().rect_filled(rect, 0, fill);
    let mut left = rect.left();
    for (i, (job, galley, link)) in jobs.into_iter().enumerate() {
        // 表头：数值列与显式对齐列沿用列对齐（保证表头与数值右边缘一致），其余居中；
        // 数据行第一列左对齐，其余列保留数值右对齐/文本左对齐。
        let cell_align = if header {
            if numeric[i] || align[i] != egui::Align::LEFT {
                align[i]
            } else {
                egui::Align::Center
            }
        } else if i == 0 {
            egui::Align::Min
        } else {
            align[i]
        };
        let x = match cell_align {
            egui::Align::Min => left + TABLE_PAD_X,
            egui::Align::Center => left + (widths[i] - galley.size().x) / 2.0,
            egui::Align::Max => left + widths[i] - TABLE_PAD_X - galley.size().x,
        };
        let text_rect = egui::Rect::from_min_size(
            egui::pos2(x, rect.center().y - galley.size().y / 2.0),
            galley.size(),
        );
        let mut cell_ui = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(i)
                .max_rect(text_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let response = cell_ui.add(
            egui::Label::new(job)
                .wrap()
                .selectable(link.is_none())
                .sense(if link.is_some() {
                    egui::Sense::click()
                } else {
                    egui::Sense::hover()
                }),
        );
        if let Some(target) = link {
            if response
                .on_hover_text(&target)
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                viewer.open_target(ui, &target, bases);
            }
        }
        left += widths[i];
    }
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        egui::Stroke::new(1.0_f32, st.stroke),
    );
    // 每行已经包含内边距，不再添加 Grid 的额外间距。
    ui.add_space(-ui.spacing().item_spacing.y);
}

/// 代码保留原始缩进与换行，可横向滚动并整段复制。
fn code_block(ui: &mut Ui, st: &MdStyle, language: &str, code: &str) {
    egui::Frame::NONE
        .fill(st.code_bg)
        .stroke(egui::Stroke::new(1.0_f32, st.stroke))
        .corner_radius(6)
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if language.is_empty() {
                        "代码"
                    } else {
                        language
                    })
                    .size(st.size - 1.0)
                    .color(st.muted),
                );
                // 复制按钮靠右上角对齐
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .small_button("复制代码")
                        .on_hover_text("复制整段代码")
                        .clicked()
                    {
                        ui.ctx().copy_text(code.to_owned());
                    }
                });
            });
            egui::ScrollArea::horizontal()
                .id_salt("code-scroll")
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(code)
                                .font(FontId::monospace(st.size - 0.5))
                                .color(st.text),
                        )
                        .selectable(true),
                    );
                });
        });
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
        line_height: Some(size * BODY_LINE_HEIGHT),
        ..Default::default()
    }
}

fn bold_fmt(st: &MdStyle, size: f32, color: Color32) -> TextFormat {
    if BOLD_OK.load(Ordering::Relaxed) {
        TextFormat {
            font_id: FontId::new(size, FontFamily::Name("bold".into())),
            color,
            line_height: Some(size * BODY_LINE_HEIGHT),
            ..Default::default()
        }
    } else {
        // 没有粗体字体时用强调色表示强调
        TextFormat {
            font_id: FontId::new(size, FontFamily::Proportional),
            color: st.accent,
            line_height: Some(size * BODY_LINE_HEIGHT),
            ..Default::default()
        }
    }
}

fn code_fmt(st: &MdStyle, size: f32) -> TextFormat {
    TextFormat {
        font_id: FontId::new((size - 0.5).max(8.0), FontFamily::Monospace),
        color: st.text,
        line_height: Some(size * BODY_LINE_HEIGHT),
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
        let job = inline_job(
            "**问题**：`CurvesList` 缺括号",
            &st,
            12.0,
            st.text,
            300.0,
            0.0,
        );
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

#[cfg(test)]
mod result_tests {
    use super::*;
    #[test]
    fn parses_tables_with_alignment_and_keeps_unicode_and_units() {
        let doc = blocks("## 关键结果\n| 指标 | 结果 |\n| :--- | ---: |\n| **压降** | 12.3 Pa |\n| 流量 | 5 m³/h |\n\n下一步");
        assert!(
            matches!(&doc[1], Block::Table(header, rows, _) if header == &["指标", "结果"] && rows.len() == 2 && rows[0][1] == "12.3 Pa")
        );
    }
    #[test]
    fn pipes_in_code_and_escaped_pipes_do_not_split_columns() {
        assert_eq!(
            table_cells(r"| `a|b` | inlet\|outlet |"),
            vec!["`a|b`", "inlet|outlet"]
        );
    }
    #[test]
    fn fences_protect_table_like_code_and_render_partial_streams() {
        assert_eq!(
            blocks("```python\n  a = 'x|y'\n"),
            vec![Block::Code("python".into(), "  a = 'x|y'".into())]
        );
        assert!(
            matches!(&blocks("|a|b|\n|---|---|\n|1|")[0], Block::Table(_, rows, _) if rows[0] == ["1", ""])
        );
    }
    #[test]
    fn links_preserve_windows_spaces_unicode_and_balanced_parentheses() {
        let (_, label, target, image) = link_at("![速度](<C:/案例 A/图像 (1).png>)", 0).unwrap();
        assert_eq!(label, "速度");
        assert_eq!(target, "C:/案例 A/图像 (1).png");
        assert!(image);
        assert!(link_at("[未结束](C:/demo", 0).is_none());
    }
}
