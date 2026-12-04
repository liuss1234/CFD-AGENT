//! 结果图片缓存、文件预览与打开入口。解码在后台执行，避免阻塞聊天流式输出。
use super::{render, MdStyle};
use egui::{ColorImage, Margin, RichText, Stroke, TextureHandle, Ui, Vec2};
use std::{
    collections::{HashMap, HashSet},
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver},
    sync::Arc,
    time::SystemTime,
};

const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_TEXT_BYTES: u64 = 1024 * 1024;
const MAX_IMAGE_SIDE: u32 = 2048;
const CACHE_CAPACITY: usize = 24;
/// 独立预览窗口的缩放范围（倍数）：0.25x ~ 8x
const MIN_ZOOM: f32 = 0.25;
const MAX_ZOOM: f32 = 8.0;

#[derive(Default)]
pub struct Viewer {
    images: HashMap<PathBuf, CachedImage>,
    preview: Option<PathBuf>,
    text: Option<(PathBuf, Receiver<Result<String, String>>)>,
    text_result: Option<Result<Arc<str>, String>>,
    zoom: f32,
    /// 独立预览窗口的平移偏移（像素）
    pan: Vec2,
    /// 首次打开 / 点击「适应窗口」时按窗口大小自适应一次
    fit: bool,
    open_error: Option<String>,
    document: Option<egui::Id>,
    picture_pass: u64,
    seen_pictures: HashSet<(egui::Id, PathBuf)>,
}
struct CachedImage {
    stamp: Option<(SystemTime, u64)>,
    used: u64,
    state: ImageState,
}
enum ImageState {
    Loading(Receiver<Result<ColorImage, String>>),
    Ready(TextureHandle),
    Failed(String),
}

/// 支持绝对路径、相对案例路径、带空格/中文的 file URI；不猜测不存在的产物。
pub fn resolve_local(target: &str, bases: &[PathBuf]) -> Option<PathBuf> {
    let raw = target.trim().trim_matches(['<', '>']);
    let path = if raw.starts_with("file:") {
        url::Url::parse(raw).ok()?.to_file_path().ok()?
    } else {
        if raw.contains("://") {
            return None;
        }
        PathBuf::from(raw)
    };
    if path.is_absolute() {
        return Some(path);
    }
    bases
        .iter()
        .map(|base| base.join(&path))
        .find(|p| p.is_file())
        .or_else(|| bases.first().map(|base| base.join(&path)))
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = path.metadata().ok()?;
    Some((meta.modified().ok()?, meta.len()))
}
fn read_image(path: &Path) -> Result<ColorImage, String> {
    if path.metadata().map_err(|e| e.to_string())?.len() > MAX_IMAGE_BYTES {
        return Err("图片超过 20 MB，请使用原图文件查看".into());
    }
    let mut reader = image::ImageReader::open(path)
        .map_err(|e| e.to_string())?
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(128 * 1024 * 1024);
    limits.max_image_width = Some(24000);
    limits.max_image_height = Some(24000);
    reader.limits(limits);
    let mut image = reader.decode().map_err(|e| format!("图片解码失败：{e}"))?;
    if image.width().max(image.height()) > MAX_IMAGE_SIDE {
        image = image.thumbnail(MAX_IMAGE_SIDE, MAX_IMAGE_SIDE);
    }
    let image = image.to_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied(
        [image.width() as usize, image.height() as usize],
        image.as_raw(),
    ))
}

impl Viewer {
    /// 一轮对话共用图片去重作用域；下一轮再次引用同一图时仍可正常展示。
    pub fn begin_document(&mut self, id: egui::Id) {
        self.document = Some(id);
    }

    fn first_picture(&mut self, ui: &Ui, path: &Path) -> bool {
        let pass = ui.ctx().cumulative_pass_nr();
        if self.picture_pass != pass {
            self.picture_pass = pass;
            self.seen_pictures.clear();
        }
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.seen_pictures
            .insert((self.document.unwrap_or_else(|| ui.id()), path))
    }

    /// 表格内链接使用单个紧凑入口，图片在独立预览中打开。
    pub fn open_target(&mut self, ui: &Ui, target: &str, bases: &[PathBuf]) {
        if target.starts_with("https://") || target.starts_with("http://") {
            ui.ctx().open_url(egui::OpenUrl::new_tab(target));
        } else if let Some(path) = resolve_local(target, bases) {
            if crate::media::is_image(&path) || crate::media::is_text_like(&path) {
                self.preview = Some(path);
                self.text = None;
                self.text_result = None;
                self.zoom = 1.0;
                self.pan = Vec2::ZERO;
                self.fit = true;
            } else {
                self.open_error = open_path(&path).err();
            }
        }
    }

    /// 缓存按文件修改时间刷新；超过上限时释放旧纹理，内存不会随会话无限增长。
    fn image_state(&mut self, ui: &Ui, path: &Path) -> &ImageState {
        let current = stamp(path);
        let reload = self
            .images
            .get(path)
            .map_or(true, |cached| cached.stamp != current);
        if reload {
            if self.images.len() >= CACHE_CAPACITY && !self.images.contains_key(path) {
                if let Some(oldest) = self
                    .images
                    .iter()
                    .min_by_key(|(_, cached)| cached.used)
                    .map(|(path, _)| path.clone())
                {
                    self.images.remove(&oldest);
                }
            }
            let file = path.to_path_buf();
            let ctx = ui.ctx().clone();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let _ = tx.send(read_image(&file));
                ctx.request_repaint();
            });
            self.images.insert(
                path.to_path_buf(),
                CachedImage {
                    stamp: current,
                    used: ui.ctx().cumulative_pass_nr(),
                    state: ImageState::Loading(rx),
                },
            );
        }
        let cached = self.images.get_mut(path).unwrap();
        cached.used = ui.ctx().cumulative_pass_nr();
        if let ImageState::Loading(rx) = &cached.state {
            match rx.try_recv() {
                Ok(Ok(image)) => {
                    cached.state = ImageState::Ready(ui.ctx().load_texture(
                        path.to_string_lossy(),
                        image,
                        egui::TextureOptions::LINEAR,
                    ))
                }
                Ok(Err(error)) => cached.state = ImageState::Failed(error),
                Err(mpsc::TryRecvError::Disconnected) => {
                    cached.state = ImageState::Failed("图片加载线程已断开".into())
                }
                Err(mpsc::TryRecvError::Empty) => {}
            }
        }
        &cached.state
    }

    pub fn picture(
        &mut self,
        ui: &mut Ui,
        title: &str,
        target: &str,
        bases: &[PathBuf],
        st: &MdStyle,
    ) {
        let Some(path) = resolve_local(target, bases) else {
            ui.label(RichText::new(format!("图片：{title}")).color(st.muted));
            if target.starts_with("https://") || target.starts_with("http://") {
                ui.hyperlink_to("在浏览器查看图片", target);
            }
            return;
        };
        if !self.first_picture(ui, &path) {
            // 已展示过缩略图时只保留文件操作，链接不再生成第二张图片。
            self.file_actions(ui, title, &path, st);
            return;
        }
        // 滚动区外的历史图片不解码、不启动后台线程，避免大量图片时反复加载。
        let placeholder =
            egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 320.0));
        if !ui.is_rect_visible(placeholder) {
            ui.allocate_space(placeholder.size());
            return;
        }
        let state = self.image_state(ui, &path);
        match state {
            ImageState::Ready(texture) => {
                // 克隆句柄，便于回调内修改 self 而不与借用冲突。
                let texture = texture.clone();
                let image_size = texture.size_vec2();
                let scale = (ui.available_width() / image_size.x)
                    .min(280.0 / image_size.y)
                    .min(1.0);
                let mut clicked = false;
                // 单图缩略：1px 细边框 + 2px 内衬，与卡片圆角呼应。
                egui::Frame::NONE
                    .stroke(Stroke::new(1.0_f32, st.stroke))
                    .corner_radius(6)
                    .inner_margin(Margin::same(2))
                    .show(ui, |ui| {
                        clicked = ui
                            .add(
                                egui::Image::new(&texture)
                                    .fit_to_exact_size(image_size * scale)
                                    .sense(egui::Sense::click()),
                            )
                            .on_hover_text("点击放大查看（独立窗口，可滚轮缩放、拖拽平移）")
                            .clicked();
                    });
                if clicked {
                    self.preview = Some(path.clone());
                    self.pan = Vec2::ZERO;
                    self.fit = true;
                }
            }
            ImageState::Loading(_) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("正在加载图片…");
                });
            }
            ImageState::Failed(error) => {
                ui.label(RichText::new(format!("图片暂不可预览：{error}")).color(st.muted));
            }
        }
        self.file_actions(ui, title, &path, st);
    }

    pub fn link(
        &mut self,
        ui: &mut Ui,
        title: &str,
        target: &str,
        bases: &[PathBuf],
        st: &MdStyle,
    ) {
        if target.starts_with("https://") || target.starts_with("http://") {
            ui.hyperlink_to(title, target);
        } else if let Some(path) = resolve_local(target, bases) {
            // 普通 Markdown 链接只显示文件入口，![图片] 才负责内嵌缩略图。
            self.file_actions(ui, title, &path, st);
        } else {
            ui.label(title);
        }
    }

    fn file_actions(&mut self, ui: &mut Ui, title: &str, path: &Path, st: &MdStyle) {
        let exists = path.is_file();
        ui.horizontal_wrapped(|ui| {
            let label = if title.is_empty() {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            } else {
                title.to_owned()
            };
            ui.add(egui::Label::new(RichText::new(label).color(st.accent)).wrap())
                .on_hover_text(path.display().to_string());
            if exists {
                if (crate::media::is_image(path) || crate::media::is_text_like(path))
                    && ui.small_button("预览").clicked()
                {
                    self.preview = Some(path.to_path_buf());
                    self.text = None;
                    self.text_result = None;
                    self.zoom = 1.0;
                    self.pan = Vec2::ZERO;
                    self.fit = true;
                }
                // 脚本仅在内置预览中阅读；数据、图片和文档可交由系统关联软件打开。
                let ext = path
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_ascii_lowercase();
                if matches!(
                    ext.as_str(),
                    "png"
                        | "jpg"
                        | "jpeg"
                        | "webp"
                        | "gif"
                        | "bmp"
                        | "pdf"
                        | "txt"
                        | "csv"
                        | "xlsx"
                        | "docx"
                        | "pptx"
                        | "step"
                        | "stp"
                        | "msh"
                        | "qfx"
                        | "vtk"
                        | "vtu"
                        | "dat"
                ) && ui.small_button("打开文件").clicked()
                {
                    self.open_error = open_path(path).err();
                }
                if ui.small_button("所在文件夹").clicked() {
                    self.open_error = open_path(path.parent().unwrap_or(path)).err();
                }
            } else {
                ui.label(RichText::new("文件不存在").color(st.muted));
            }
        });
    }

    /// 图片放大为独立原生窗口（可拖出主窗口）；文本 / CSV 仍用内嵌预览窗口。
    pub fn show_preview(&mut self, ctx: &egui::Context, st: &MdStyle) {
        if let Some(error) = self.open_error.clone() {
            let mut show = true;
            egui::Window::new("打开文件失败")
                .open(&mut show)
                .show(ctx, |ui| {
                    ui.label(error);
                });
            if !show {
                self.open_error = None;
            }
        }
        let Some(path) = self.preview.clone() else {
            return;
        };
        if crate::media::is_image(&path) {
            self.show_image_viewport(ctx, &path, st);
            return;
        }
        if self.text.as_ref().map(|(p, _)| p) != Some(&path) {
            let file = path.clone();
            let ctx = ctx.clone();
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || {
                let result = (|| -> Result<String, String> {
                    let file = std::fs::File::open(&file).map_err(|e| e.to_string())?;
                    let mut bytes = Vec::new();
                    file.take(MAX_TEXT_BYTES + 1)
                        .read_to_end(&mut bytes)
                        .map_err(|e| e.to_string())?;
                    if bytes.len() as u64 > MAX_TEXT_BYTES {
                        return Err("文件超过 1 MB，请从所在文件夹打开原文件".into());
                    }
                    if let Ok(text) = String::from_utf8(bytes.clone()) {
                        return Ok(text);
                    }
                    let (text, _, _) = encoding_rs::GBK.decode(&bytes);
                    Ok(text.into_owned())
                })();
                let _ = tx.send(result);
                ctx.request_repaint();
            });
            self.text = Some((path.clone(), rx));
            self.text_result = None;
        }
        if let Some((_, rx)) = &self.text {
            match rx.try_recv() {
                Ok(result) => self.text_result = Some(result.map(Arc::from)),
                Err(mpsc::TryRecvError::Disconnected) if self.text_result.is_none() => {
                    self.text_result = Some(Err("预览线程已断开".into()))
                }
                _ => {}
            }
        }
        let mut open = true;
        egui::Window::new("结果预览")
            .id(egui::Id::new("result-preview"))
            .open(&mut open)
            .default_size([640.0, 480.0])
            .max_size(ctx.input(|i| i.screen_rect().size() - Vec2::splat(24.0)))
            .show(ctx, |ui| {
                ui.add(
                    egui::Label::new(path.display().to_string())
                        .wrap()
                        .selectable(true),
                );
                let result = self.text_result.clone();
                egui::ScrollArea::both()
                    .id_salt("text-preview")
                    .show(ui, |ui| match result {
                        Some(Ok(text))
                            if path
                                .extension()
                                .is_some_and(|ext| ext == "md" || ext == "txt") =>
                        {
                            self.begin_document(egui::Id::new(("file-preview", &path)));
                            render(
                                ui,
                                &text,
                                st,
                                self,
                                &[path.parent().unwrap_or(Path::new(".")).to_path_buf()],
                            )
                        }
                        Some(Ok(text)) if path.extension().is_some_and(|ext| ext == "csv") => {
                            ui.label("表格预览最多显示前 200 行；完整数据请打开原文件。");
                            let rows = csv_rows(&text);
                            if let Some((header, body)) = rows.split_first() {
                                super::table(
                                    ui,
                                    st,
                                    header,
                                    body,
                                    self,
                                    &[path.parent().unwrap_or(Path::new(".")).to_path_buf()],
                                    None,
                                );
                            }
                        }
                        Some(Ok(text)) => {
                            ui.add(
                                egui::Label::new(RichText::new(text.as_ref()).monospace())
                                    .selectable(true),
                            );
                        }
                        Some(Err(error)) => {
                            ui.label(error);
                        }
                        None => {
                            ui.spinner();
                        }
                    });
            });
        if !open {
            self.preview = None;
            self.text = None;
            self.text_result = None;
        }
    }

    /// 独立原生窗口预览图片：滚轮以光标为锚点缩放、拖拽平移、右上角关闭。
    ///
    /// 使用 `show_viewport_immediate`：eframe 桌面后端（glow）会创建独立系统窗口，
    /// 且回调允许直接借用 `&mut self`，无需 Arc/Mutex。
    fn show_image_viewport(&mut self, ctx: &egui::Context, path: &Path, st: &MdStyle) {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "结果预览".to_owned());
        let viewport_id = egui::ViewportId::from_hash_of(("qflux-result-preview", path));
        let builder = egui::ViewportBuilder::default()
            .with_title(format!("结果预览 — {file_name}"))
            .with_inner_size([860.0, 640.0])
            .with_min_inner_size([320.0, 240.0])
            .with_resizable(true);
        let path_owned = path.to_path_buf();
        ctx.show_viewport_immediate(viewport_id, builder, |ctx, _class| {
            // 用户直接关闭独立窗口
            if ctx.input(|i| i.viewport().close_requested()) {
                self.preview = None;
                self.pan = Vec2::ZERO;
                return;
            }
            let mut close = false;
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(st.code_bg))
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        if ui.button("-").on_hover_text("缩小").clicked() {
                            self.zoom = (self.zoom / 1.2).clamp(MIN_ZOOM, MAX_ZOOM);
                        }
                        ui.label(format!("{:.0}%", self.zoom * 100.0));
                        if ui.button("+").on_hover_text("放大").clicked() {
                            self.zoom = (self.zoom * 1.2).clamp(MIN_ZOOM, MAX_ZOOM);
                        }
                        if ui.button("100%").clicked() {
                            self.zoom = 1.0;
                            self.pan = Vec2::ZERO;
                        }
                        if ui.button("适应窗口").clicked() {
                            self.fit = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("关闭").clicked() {
                                close = true;
                            }
                            if ui.button("打开文件").clicked() {
                                let _ = open_path(&path_owned);
                            }
                            ui.label(RichText::new(&file_name).color(st.muted));
                        });
                    });
                    ui.add_space(4.0);
                    let avail = ui.available_size();
                    let (rect, response) =
                        ui.allocate_exact_size(avail, egui::Sense::click_and_drag());
                    let painter = ui.painter_at(rect);
                    painter.rect_filled(rect, 0.0, st.code_bg);
                    // 克隆纹理句柄，避免在下方修改 self 时与借用冲突。
                    let texture = match self.image_state(ui, &path_owned) {
                        ImageState::Ready(texture) => Some(texture.clone()),
                        ImageState::Loading(_) => {
                            ui.put(rect, egui::Spinner::new());
                            None
                        }
                        ImageState::Failed(error) => {
                            painter.text(
                                rect.center(),
                                egui::Align2::CENTER_CENTER,
                                error,
                                egui::FontId::proportional(14.0),
                                st.muted,
                            );
                            None
                        }
                    };
                    if let Some(texture) = texture {
                        let image_size = texture.size_vec2();
                        if self.zoom <= 0.0 {
                            self.zoom = 1.0;
                        }
                        // 首次打开 / 点击「适应窗口」：按窗口大小自适应一次
                        if self.fit && image_size.x > 0.0 && image_size.y > 0.0 {
                            let fit_zoom = ((rect.width() - 24.0) / image_size.x)
                                .min((rect.height() - 24.0) / image_size.y)
                                .clamp(MIN_ZOOM, MAX_ZOOM);
                            self.zoom = fit_zoom;
                            self.pan = Vec2::ZERO;
                            self.fit = false;
                        }
                        // 滚轮缩放：保持光标下的图像点不动
                        if response.hovered() {
                            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
                            if scroll.abs() > 0.5 {
                                let old = self.zoom;
                                let new_zoom =
                                    (old * (scroll * 0.0015).exp()).clamp(MIN_ZOOM, MAX_ZOOM);
                                if let Some(cursor) = response.hover_pos() {
                                    let anchor = (cursor - (rect.center() + self.pan)) / old;
                                    self.pan = cursor - anchor * new_zoom - rect.center();
                                }
                                self.zoom = new_zoom;
                            }
                        }
                        // 拖拽平移
                        if response.dragged() {
                            self.pan += response.drag_delta();
                            ctx.request_repaint();
                        }
                        let draw_rect =
                            egui::Rect::from_center_size(rect.center() + self.pan, image_size * self.zoom);
                        painter.image(
                            texture.id(),
                            draw_rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            egui::Color32::WHITE,
                        );
                    }
                });
            if close {
                self.preview = None;
                self.pan = Vec2::ZERO;
            }
        });
    }
}

/// 通过平台关联程序打开文件/文件夹；不拼接 shell 命令。
pub(crate) fn open_path(path: &Path) -> Result<(), String> {
    let path = std::fs::canonicalize(path).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    let mut command = std::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = std::process::Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = std::process::Command::new("xdg-open");
    // Windows Explorer 不接受扩展路径前缀（\\?\）；还原本地路径或 UNC 路径。
    #[cfg(windows)]
    let path = {
        let raw = path.to_string_lossy();
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            PathBuf::from(format!(r"\\{unc}"))
        } else {
            PathBuf::from(raw.strip_prefix(r"\\?\").unwrap_or(&raw))
        }
    };
    command.arg(path).spawn().map_err(|e| e.to_string())?;
    Ok(())
}

/// CSV 的引号字段可包含逗号、双引号和换行；预览限行但不改变原文件。
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '"' if quoted && chars.peek() == Some(&'"') => {
                cell.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => {
                row.push(std::mem::take(&mut cell));
            }
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
                if rows.len() >= 201 {
                    return normalize_csv_rows(rows);
                }
            }
            '\r' if !quoted => {}
            _ => cell.push(ch),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    normalize_csv_rows(rows)
}
fn normalize_csv_rows(mut rows: Vec<Vec<String>>) -> Vec<Vec<String>> {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    for row in &mut rows {
        row.resize(columns, String::new());
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn artifact_markdown_image_and_original_link_paint_one_thumbnail_per_turn() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/user.png");
        let ctx = egui::Context::default();
        let mut viewer = Viewer::default();
        let style = MdStyle {
            text: egui::Color32::WHITE,
            muted: egui::Color32::GRAY,
            accent: egui::Color32::LIGHT_BLUE,
            code_bg: egui::Color32::BLACK,
            stroke: egui::Color32::GRAY,
            size: 14.0,
        };
        let mut output = None;
        let mut texture = None;
        for _ in 0..80 {
            let frame = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(600.0, 900.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        // 先确认本帧开始时纹理已就绪，避免后台恰在帧末完成而误检查加载占位帧。
                        if let ImageState::Ready(handle) = viewer.image_state(ui, &path) {
                            texture = Some(handle.id());
                        }
                        viewer.begin_document(egui::Id::new("turn-1"));
                        viewer.picture(ui, "工具截图", path.to_str().unwrap(), &[], &style);
                        viewer.picture(ui, "最终回答图", path.to_str().unwrap(), &[], &style);
                        viewer.link(ui, "原图", path.to_str().unwrap(), &[], &style);
                    });
                },
            );
            if texture.is_some() {
                output = Some(frame);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let frame = output.expect("图片未加载");
        let meshes = ctx.tessellate(frame.shapes, frame.pixels_per_point);
        let triangles: usize = meshes
            .iter()
            .filter_map(|clipped| match &clipped.primitive {
                egui::epaint::Primitive::Mesh(mesh) if Some(mesh.texture_id) == texture => {
                    Some(mesh.indices.len() / 3)
                }
                _ => None,
            })
            .sum();
        let baseline = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(600.0, 900.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    viewer.begin_document(egui::Id::new("turn-1"));
                    viewer.picture(ui, "单张基准", path.to_str().unwrap(), &[], &style);
                });
            },
        );
        let expected: usize = ctx
            .tessellate(baseline.shapes, baseline.pixels_per_point)
            .iter()
            .filter_map(|clipped| match &clipped.primitive {
                egui::epaint::Primitive::Mesh(mesh) if Some(mesh.texture_id) == texture => {
                    Some(mesh.indices.len() / 3)
                }
                _ => None,
            })
            .sum();
        assert!(expected > 0, "基准缩略图未绘制");
        assert_eq!(triangles, expected, "同轮引用三次时应只绘制一张缩略图");

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                viewer.begin_document(egui::Id::new("turn-1"));
                assert!(viewer.first_picture(ui, &path));
                assert!(!viewer.first_picture(ui, &path));
                viewer.begin_document(egui::Id::new("turn-2"));
                assert!(viewer.first_picture(ui, &path));
            });
        });
    }

    #[test]
    fn csv_preview_keeps_quoted_commas_quotes_and_newlines() {
        let text = "name,value\r\n\"outlet,1\",12\r\n\"a\"\"b\nnext\",4\r\n";
        let rows = csv_rows(text);
        assert_eq!(rows[1], ["outlet,1", "12"]);
        assert_eq!(rows[2], ["a\"b\nnext", "4"]);
    }

    #[test]
    fn resolves_relative_results_and_file_uri() {
        let root = std::env::temp_dir().join(format!("agent-viewer-{}", std::process::id()));
        std::fs::create_dir_all(root.join("04_results")).unwrap();
        let image = root.join("04_results/速度 (1).png");
        std::fs::write(&image, b"test").unwrap();
        assert_eq!(
            resolve_local("04_results/速度 (1).png", &[root.clone()]),
            Some(image.clone())
        );
        let uri = url::Url::from_file_path(&image).unwrap().to_string();
        assert_eq!(resolve_local(&uri, &[]), Some(image.clone()));
        assert_eq!(resolve_local("https://example.com/image.png", &[]), None);
        std::fs::remove_file(image).unwrap();
        std::fs::remove_dir(root.join("04_results")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn decodes_real_png_and_jpeg_and_rejects_corrupt_image() {
        let root = std::env::temp_dir().join(format!("agent-codec-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        for name in ["picture.png", "picture.jpg"] {
            let path = root.join(name);
            image::RgbImage::from_pixel(12, 8, image::Rgb([30, 100, 200]))
                .save(&path)
                .unwrap();
            assert_eq!(read_image(&path).unwrap().size, [12, 8]);
            std::fs::remove_file(path).unwrap();
        }
        let bad = root.join("bad.png");
        std::fs::write(&bad, b"not an image").unwrap();
        assert!(read_image(&bad).is_err());
        std::fs::remove_file(bad).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
}
