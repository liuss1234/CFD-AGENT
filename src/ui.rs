//! 悬浮窗界面：聊天、设置、折叠态
//!
//! - 风格可切换：深色 / 亮色（微软雅黑），统一由 [`Palette`] 定义
//! - 对话区默认只展示最终结果，中间过程（模型推理文本 + 工具卡片）折叠可展开
//! - 设置页选择目录即可自动关联 FreeCAD / Gmsh / QFLUX 可执行文件

use crate::adapters;
use crate::agent::{self, AgentCmd, AgentEv};
use crate::config::{Config, Provider, Theme, MODEL_PRESETS};
use crate::skill;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Layout, Margin, RichText,
    ScrollArea, Stroke, TextEdit, Ui, Vec2,
};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// 尺寸参数（统一调整）
// ---------------------------------------------------------------------------
const WIN_W: f32 = 440.0;
const WIN_H: f32 = 690.0;
const COLLAPSED_W: f32 = 300.0;
const COLLAPSED_H: f32 = 58.0;
/// 窗口为直角，内部卡片统一 8px 圆角
const RADIUS: u8 = 0;

const STEPS: [&str; 5] = ["几何", "网格", "前处理", "求解", "后处理"];

// ---------------------------------------------------------------------------
// 主题色板
// ---------------------------------------------------------------------------
/// 单套配色，所有界面颜色统一从这里取
#[derive(Clone, Copy)]
struct Palette {
    theme: Theme,
    /// 窗口底色
    bg: Color32,
    /// 输入区 / 次级面板
    panel: Color32,
    /// 卡片底色
    card: Color32,
    card_hover: Color32,
    text: Color32,
    muted: Color32,
    accent: Color32,
    /// 强调色的浅色底（chip / 选中态）
    accent_soft: Color32,
    /// 强调色上的文字颜色
    on_accent: Color32,
    /// 用户消息气泡
    user_bg: Color32,
    ok: Color32,
    err: Color32,
    warn: Color32,
    stroke: Color32,
    /// 输入框 / 日志块底色
    input_bg: Color32,
    /// 是否深色底（用于派生 egui 基础视觉）
    dark: bool,
}

impl Palette {
    /// 深色（原版视觉）
    const DARK: Palette = Palette {
        theme: Theme::Dark,
        bg: Color32::from_rgb(11, 18, 32),
        panel: Color32::from_rgb(17, 24, 39),
        card: Color32::from_rgb(22, 30, 46),
        card_hover: Color32::from_rgb(30, 41, 59),
        text: Color32::from_rgb(229, 231, 235),
        muted: Color32::from_rgb(148, 163, 184),
        accent: Color32::from_rgb(56, 189, 248),
        accent_soft: Color32::from_rgb(12, 74, 110),
        on_accent: Color32::from_rgb(8, 17, 31),
        user_bg: Color32::from_rgb(30, 58, 95),
        ok: Color32::from_rgb(52, 211, 153),
        err: Color32::from_rgb(248, 113, 113),
        warn: Color32::from_rgb(251, 191, 36),
        stroke: Color32::from_rgb(31, 41, 55),
        input_bg: Color32::from_rgb(15, 23, 42),
        dark: true,
    };

    /// QFLUX 风格：浅灰底 + 白卡片 + 品牌蓝点缀（瑞士极简）
    const QFLUX: Palette = Palette {
        theme: Theme::Qflux,
        bg: Color32::from_rgb(248, 250, 252),
        panel: Color32::from_rgb(255, 255, 255),
        card: Color32::from_rgb(255, 255, 255),
        card_hover: Color32::from_rgb(241, 245, 249),
        text: Color32::from_rgb(15, 23, 42),
        muted: Color32::from_rgb(71, 85, 105),
        accent: Color32::from_rgb(3, 105, 161),
        accent_soft: Color32::from_rgb(224, 242, 254),
        on_accent: Color32::from_rgb(255, 255, 255),
        user_bg: Color32::from_rgb(219, 234, 254),
        ok: Color32::from_rgb(4, 120, 87),
        err: Color32::from_rgb(185, 28, 28),
        warn: Color32::from_rgb(180, 83, 9),
        stroke: Color32::from_rgb(226, 232, 240),
        input_bg: Color32::from_rgb(255, 255, 255),
        dark: false,
    };

    fn of(theme: Theme) -> Self {
        match theme {
            Theme::Dark => Self::DARK,
            Theme::Qflux => Self::QFLUX,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Chat,
    History,
    Settings,
}

/// 设置页「扩展」区的选项卡
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtTab {
    Skills,
    Mcp,
}

/// 浏览按钮的选取方式
#[derive(Clone, Copy, PartialEq, Eq)]
enum PickMode {
    /// 只能选文件
    File,
    /// 只能选目录
    Folder,
}

enum Bubble {
    /// 用户消息；`files` 为附件文件名（含截图）
    User {
        text: String,
        files: Vec<String>,
    },
    /// 助手文本；`process` 为真表示该段属于中间过程（推理/过渡语）
    Assistant { text: String, process: bool },
    Tool(ToolCard),
    Notice {
        text: String,
        error: bool,
    },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToolStatus {
    Running,
    Ok,
    Err,
}

struct ToolCard {
    name: String,
    detail: String,
    logs: Vec<String>,
    status: ToolStatus,
    summary: String,
    expanded: bool,
}

/// 悬浮窗应用状态
pub struct App {
    cfg: Config,
    draft: Config,
    view: View,
    input: String,
    bubbles: Vec<Bubble>,
    cmd_tx: Sender<AgentCmd>,
    ev_rx: Receiver<AgentEv>,
    cancel: Arc<AtomicBool>,
    busy: bool,
    stage: String,
    collapsed: bool,
    notice: Option<(String, Instant, bool)>,
    test_rx: Option<Receiver<Result<String, String>>>,
    startup_warning: Option<String>,
    pal: Palette,
    /// 已手动展开「中间过程」的轮次（键 = 该轮首个进程气泡下标）
    process_open: Vec<usize>,
    /// 待发送附件（截图与文件共用）
    attachments: Vec<PathBuf>,
    /// 已安装技能
    skills: Vec<skill::SkillMeta>,
    /// 标题栏 Logo 纹理（assets/QFlux.png，解码失败时为 None）
    logo: Option<egui::TextureHandle>,
    /// 用户头像纹理（assets/user.png，解码失败时回退到绘制剪影）
    user_icon: Option<egui::TextureHandle>,
    /// 技能 / MCP 选项卡
    ext_tab: ExtTab,
    /// API Key 是否明文显示
    key_visible: bool,
    /// 上一帧 Ctrl+V 是否处于按下（用于边沿触发）
    prev_ctrl_v: bool,
    /// 输入区实测高度（按内容测量，避免附件/多行把对话区挤掉）
    input_h: f32,
    /// 本轮各环节的最新结果（环节名, 是否成功），用于逐条展示与进度条着色
    stage_notes: Vec<(String, bool)>,
    /// 正在执行命令的最新一行输出（实时显示在「正在处理」下方）
    live_log: String,
    /// 历史案例列表（进入历史页时扫描工作目录）
    history: Vec<crate::store::HistoryItem>,
    /// 正在回看的历史案例
    history_open: Option<crate::store::HistoryItem>,
    /// 正在回看的历史案例会话记录
    history_msgs: Vec<crate::store::SessionMsg>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, cfg: Config, warning: Option<String>) -> Self {
        setup_fonts(&cc.egui_ctx);
        let pal = Palette::of(cfg.theme);
        apply_style(&cc.egui_ctx, pal);
        let (cmd_tx, ev_rx, cancel) = agent::spawn(cfg.clone());
        let first_run = cfg.llm.api_key.trim().is_empty() && cfg.llm.provider == Provider::OpenAi;
        Self {
            draft: cfg.clone(),
            cfg,
            view: if first_run { View::Settings } else { View::Chat },
            input: String::new(),
            bubbles: Vec::new(),
            cmd_tx,
            ev_rx,
            cancel,
            busy: false,
            stage: "待开始".into(),
            stage_notes: Vec::new(),
            live_log: String::new(),
            collapsed: false,
            notice: None,
            test_rx: None,
            startup_warning: warning,
            pal,
            process_open: Vec::new(),
            logo: crate::media::logo_texture(&cc.egui_ctx),
            user_icon: crate::media::user_texture(&cc.egui_ctx),
            ext_tab: ExtTab::Skills,
            key_visible: false,
            prev_ctrl_v: false,
            input_h: 118.0,
            attachments: Vec::new(),
            skills: skill::list(),
            history: Vec::new(),
            history_open: None,
            history_msgs: Vec::new(),
        }
    }

    // -----------------------------------------------------------------------
    // 事件处理
    // -----------------------------------------------------------------------
    fn pump(&mut self) {
        loop {
            match self.ev_rx.try_recv() {
                Ok(ev) => self.on_event(ev),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => break,
            }
        }
        if let Some(rx) = &self.test_rx {
            match rx.try_recv() {
                Ok(Ok(msg)) => {
                    self.toast(format!("连接成功：{msg}"), false);
                    self.test_rx = None;
                }
                Ok(Err(e)) => {
                    self.toast(format!("连接失败：{e}"), true);
                    self.test_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.test_rx = None,
            }
        }
        if let Some((_, at, _)) = &self.notice {
            if at.elapsed() > Duration::from_secs(5) {
                self.notice = None;
            }
        }
        if let Some(w) = self.startup_warning.take() {
            self.toast(w, true);
        }
    }

    fn on_event(&mut self, ev: AgentEv) {
        match ev {
            AgentEv::Busy(b) => {
                if b && !self.busy {
                    // 新一轮开始：清空上一轮的环节状态
                    self.stage_notes.clear();
                    self.live_log.clear();
                }
                self.busy = b
            }
            AgentEv::AssistantStart => self.bubbles.push(Bubble::Assistant {
                text: String::new(),
                process: false,
            }),
            AgentEv::Delta(d) => {
                match self.bubbles.last_mut() {
                    Some(Bubble::Assistant { text, .. }) => text.push_str(&d),
                    _ => self.bubbles.push(Bubble::Assistant {
                        text: d,
                        process: false,
                    }),
                }
            }
            AgentEv::AssistantEnd => {
                let empty = matches!(
                    self.bubbles.last(),
                    Some(Bubble::Assistant { text, .. }) if text.trim().is_empty()
                );
                if empty {
                    self.bubbles.pop();
                }
            }
            AgentEv::ToolStart { name, detail } => {
                // 工具介入说明上一段模型文本只是过渡语，归入中间过程
                if let Some(Bubble::Assistant { process, .. }) = self.bubbles.last_mut() {
                    *process = true;
                }
                self.bubbles.push(Bubble::Tool(ToolCard {
                    name,
                    detail,
                    logs: Vec::new(),
                    status: ToolStatus::Running,
                    summary: String::new(),
                    expanded: false,
                }));
            }
            AgentEv::ToolLog(line) => {
                self.live_log = line.trim().to_string();
                for b in self.bubbles.iter_mut().rev() {
                    if let Bubble::Tool(card) = b {
                        if card.status == ToolStatus::Running {
                            if card.logs.len() >= 400 {
                                card.logs.remove(0);
                            }
                            card.logs.push(line);
                            break;
                        }
                    }
                }
            }
            AgentEv::ToolEnd { name, ok, summary } => {
                for b in self.bubbles.iter_mut().rev() {
                    if let Bubble::Tool(card) = b {
                        if card.status == ToolStatus::Running && card.name == name {
                            card.status = if ok { ToolStatus::Ok } else { ToolStatus::Err };
                            card.summary = summary;
                            break;
                        }
                    }
                }
                // 记录「哪个环节成功/失败」：同一环节只保留最新一次结果
                if stage_index(&self.stage).is_some() {
                    let label = self.stage.clone();
                    match self.stage_notes.last_mut() {
                        Some(last) if last.0 == label => last.1 = ok,
                        _ => {
                            self.stage_notes.push((label, ok));
                            if self.stage_notes.len() > 6 {
                                self.stage_notes.remove(0);
                            }
                        }
                    }
                }
            }
            AgentEv::Config(cfg) => {
                self.cfg = cfg.clone();
                if self.view != View::Settings {
                    self.draft = cfg;
                }
                // Agent 通过 configure 工具改的配置要落盘，否则下次启动仍用旧值
                let _ = self.cfg.save();
            }
            AgentEv::Stage(s) => self.stage = s,
            AgentEv::Error(e) => self.bubbles.push(Bubble::Notice {
                text: e,
                error: true,
            }),
            AgentEv::Toast(t) => self.toast(t, false),
        }
    }

    fn toast(&mut self, text: String, error: bool) {
        self.notice = Some((text, Instant::now(), error));
    }

    /// 配置里的主题变化后同步色板（保存设置 / 工具改配置都会走到这里）
    fn sync_theme(&mut self, ctx: &egui::Context) {
        let pal = Palette::of(self.cfg.theme);
        if pal.theme != self.pal.theme {
            self.pal = pal;
            apply_style(ctx, pal);
        }
    }

    // -----------------------------------------------------------------------
    // 动作
    // -----------------------------------------------------------------------
    fn send_input(&mut self) {
        let text = self.input.trim().to_string();
        if (text.is_empty() && self.attachments.is_empty()) || self.busy {
            return;
        }
        let files = std::mem::take(&mut self.attachments);
        self.input.clear();
        self.send_text(text, files);
    }

    /// 发送消息；附件按图片/文件拆分后交给 Agent
    fn send_text(&mut self, text: String, files: Vec<PathBuf>) {
        let names: Vec<String> = files
            .iter()
            .map(|p| {
                p.file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| p.display().to_string())
            })
            .collect();
        self.bubbles.push(Bubble::User {
            text: text.clone(),
            files: names,
        });
        let (images, docs): (Vec<PathBuf>, Vec<PathBuf>) = files
            .into_iter()
            .partition(|p| crate::media::is_image(p));
        let _ = self.cmd_tx.send(AgentCmd::User {
            text,
            images,
            files: docs,
        });
    }

    /// 把剪贴板图片保存为临时 PNG 并加入附件
    fn grab_clipboard(&mut self) {
        self.clipboard_shot(false);
    }

    /// Ctrl+V 粘贴截图：仅当剪贴板有图片且没有文字时接管，避免影响普通文本粘贴
    fn paste_image_if_pure(&mut self) {
        self.clipboard_shot(true);
    }

    /// 读取剪贴板图片为附件；`pure_only` 时若剪贴板有文字则不接管，交给文本框正常粘贴
    fn clipboard_shot(&mut self, pure_only: bool) {
        let mut cb = match arboard::Clipboard::new() {
            Ok(c) => c,
            Err(e) => {
                if !pure_only {
                    self.toast(format!("无法读取剪贴板：{e}"), true);
                }
                return;
            }
        };
        if pure_only {
            match cb.get_text() {
                Ok(text) => {
                    if !text.trim().is_empty() {
                        return;
                    }
                }
                // 剪贴板只有图片时读取文本会报格式不支持，继续走图片分支
                Err(_) => {}
            }
        }
        let shot = match cb.get_image() {
            Ok(img) => img,
            Err(_) => {
                if !pure_only {
                    self.toast(
                        "剪贴板里没有图片：按 Ctrl+V 粘贴，或先用 Win+Shift+S 截图".into(),
                        true,
                    );
                }
                return;
            }
        };
        let dir = std::env::temp_dir().join("qflux-agent");
        if std::fs::create_dir_all(&dir).is_err() {
            if !pure_only {
                self.toast("无法创建临时目录".into(), true);
            }
            return;
        }
        let path = dir.join(format!(
            "shot-{}.png",
            chrono::Local::now().format("%Y%m%d-%H%M%S-%3f")
        ));
        let saved = image::RgbaImage::from_raw(
            shot.width as u32,
            shot.height as u32,
            shot.bytes.into_owned(),
        )
        .map(|buf| buf.save(&path).is_ok())
        .unwrap_or(false);
        if saved {
            self.attachments.push(path);
            self.toast("已添加剪贴板截图".into(), false);
        } else if !pure_only {
            self.toast("截图保存失败".into(), true);
        }
    }

    fn stop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.toast("正在停止…".into(), false);
    }

    fn set_collapsed(&mut self, ctx: &egui::Context, collapsed: bool) {
        self.collapsed = collapsed;
        let size = if collapsed {
            Vec2::new(COLLAPSED_W, COLLAPSED_H)
        } else {
            Vec2::new(WIN_W, WIN_H)
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(size));
    }

    fn apply_on_top(&self, ctx: &egui::Context) {
        let level = if self.cfg.always_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level));
    }

    // -----------------------------------------------------------------------
    // 路径自动关联：选中目录 / 文件后自动定位可执行程序
    // -----------------------------------------------------------------------
    fn link_geometry(&mut self) {
        let picked = self.draft.geometry.exe.clone();
        match adapters::detect_exe(&picked, adapters::GEOMETRY_EXE_NAMES) {
            Some(p) => {
                let name = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.draft.geometry.exe = p.to_string_lossy().to_string();
                if self.draft.geometry.name.trim().is_empty() {
                    self.draft.geometry.name = "FreeCAD".into();
                }
                self.toast(format!("已关联几何工具：{name}"), false);
            }
            None => self.toast(
                "未在该路径找到 FreeCAD（freecadcmd.exe），请重新选择".into(),
                true,
            ),
        }
    }

    fn link_mesh(&mut self) {
        let picked = self.draft.mesh.exe.clone();
        match adapters::detect_exe(&picked, adapters::MESH_EXE_NAMES) {
            Some(p) => {
                let name = p
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                self.draft.mesh.exe = p.to_string_lossy().to_string();
                if self.draft.mesh.name.trim().is_empty() {
                    self.draft.mesh.name = "Gmsh".into();
                }
                self.toast(format!("已关联网格软件：{name}"), false);
            }
            None => self.toast(
                "未在该路径找到 Gmsh（gmsh.exe），请重新选择".into(),
                true,
            ),
        }
    }

    fn link_qflux(&mut self) {
        let found = adapters::detect_qflux(&self.draft.qflux.root);
        let mut names: Vec<&str> = Vec::new();
        if let Some(s) = &found.ui_to_core {
            self.draft.qflux.ui_to_core = s.clone();
            names.push("uiToCore");
        }
        if let Some(s) = &found.partition {
            self.draft.qflux.partition = s.clone();
            names.push("partition");
        }
        if let Some(s) = &found.qcore {
            self.draft.qflux.qcore = s.clone();
            names.push("qcore");
        }
        if let Some(s) = &found.recombine {
            self.draft.qflux.recombine = s.clone();
            names.push("recombine");
        }
        if found.any() {
            if self.draft.qflux.env_script.trim().is_empty() {
                if let Some(s) = &found.env_script {
                    self.draft.qflux.env_script = s.clone();
                }
            }
            self.toast(format!("已自动关联 QFLUX 命令：{}", names.join(" / ")), false);
        } else {
            self.toast(
                "未在所选目录找到 QFLUX 可执行文件（uiToCore / partition / qcore / recombine）".into(),
                true,
            );
        }
    }

    // -----------------------------------------------------------------------
    // 界面
    // -----------------------------------------------------------------------
    fn title_bar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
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
                    // 品牌图标：优先使用 assets/QFlux.png，解码失败则回退到绘制的蓝色方块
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
                        .vline(r.center().x, r.y_range().shrink(2.0), Stroke::new(1.0, pal.stroke));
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

    fn collapsed_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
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

    fn stage_bar(&self, ui: &mut Ui) {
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
                        Stroke::new(1.0, line),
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
                let s = Stroke::new(1.6, Color32::WHITE);
                painter.line_segment(
                    [center + egui::vec2(-3.6, 0.2), center + egui::vec2(-1.0, 2.8)],
                    s,
                );
                painter.line_segment(
                    [center + egui::vec2(-1.0, 2.8), center + egui::vec2(3.8, -3.0)],
                    s,
                );
            } else {
                painter.circle_stroke(center, 8.5, Stroke::new(1.0, pal.stroke));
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

    fn chat_ui(&mut self, ui: &mut Ui) -> Option<String> {
        let pal = self.pal;
        let mut example: Option<String> = None;
        let busy = self.busy;
        let show_all = self.cfg.show_process;
        let logo = self.logo.clone();
        let user_icon = self.user_icon.clone();

        if self.bubbles.is_empty() {
            ui.add_space(28.0);
            ui.vertical_centered(|ui| {
                // 标志：圆角方块内三条流程条，暗示「流程编排」
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, CornerRadius::same(14), pal.accent_soft);
                for (i, w) in [24.0_f32, 16.0, 20.0].into_iter().enumerate() {
                    let y = rect.center().y + (i as f32 - 1.0) * 9.0;
                    painter.rect_filled(
                        egui::Rect::from_center_size(
                            egui::pos2(rect.center().x, y),
                            Vec2::new(w, 3.0),
                        ),
                        CornerRadius::same(2),
                        pal.accent,
                    );
                }
                ui.add_space(14.0);
                ui.label(
                    RichText::new("从一句话，到完整 CFD 结果")
                        .size(17.0)
                        .strong()
                        .color(pal.text),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("几何 → 网格 → 前处理 → 求解 → 后处理，全过程由智能体编排")
                        .size(11.0)
                        .color(pal.muted),
                );
                ui.add_space(22.0);
            });

            // 快速开始：小标题 + 细分割线
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                ui.label(
                    RichText::new("快速开始")
                        .size(10.0)
                        .strong()
                        .color(pal.muted),
                );
                let (r, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
                ui.painter()
                    .hline(r.x_range(), r.center().y, Stroke::new(1.0, pal.stroke));
            });
            ui.add_space(8.0);

            let examples = [
                (
                    "新建案例 naca0012-2d：弦长 1 m、计算域 10c，用 FreeCAD 建 NACA0012 并导出 STEP",
                    "几何",
                ),
                (
                    "对 naca0012-2d 划网格：翼面 4 mm、远场 0.3 m、边界层 8 层，导出后检查负体积与边界组",
                    "网格",
                ),
                (
                    "对 naca0012-2d 设来流 20 m/s、迎角 4°、8 核求解，残差 1e-5 后输出 Cl/Cd 与压力云图",
                    "求解+后处理",
                ),
                (
                    "从零跑通圆柱绕流：D=0.1 m、U=0.03 m/s（Re=200），建几何、划网格、求解到出现涡街并出涡量云图",
                    "完整流程",
                ),
            ];
            for (text, tag) in examples {
                let resp = egui::Frame::default()
                    .fill(pal.card)
                    .stroke(Stroke::new(1.0, pal.stroke))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            egui::Frame::default()
                                .fill(pal.accent_soft)
                                .corner_radius(4)
                                .inner_margin(Margin::symmetric(6, 2))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(tag)
                                            .size(9.0)
                                            .strong()
                                            .color(pal.accent),
                                    );
                                });
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(text).size(11.5).color(pal.text),
                                )
                                .wrap(),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("›").size(15.0).color(pal.muted));
                            });
                        });
                    })
                    .response;
                let resp = resp.interact(egui::Sense::click());
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.clicked() {
                    example = Some(text.to_string());
                }
                ui.add_space(7.0);
            }
        }

        // 按「轮」渲染：用户消息开启一轮，其后是过程气泡与最终回答
        let len = self.bubbles.len();
        let mut i = 0usize;
        while i < len {
            if let Bubble::User { text, files } = &self.bubbles[i] {
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                    draw_avatar_user(ui, pal, &user_icon);
                    ui.add_space(7.0);
                    let max_w = (ui.available_width() - 8.0) * 0.82;
                    egui::Frame::default()
                        .fill(pal.user_bg)
                        .stroke(Stroke::new(1.0, pal.accent.gamma_multiply(0.20)))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width(max_w);
                            // 气泡内改为自上而下、左对齐排版，长文本才会按左对齐换行
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.set_max_width(max_w);
                                if !text.trim().is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(text.as_str()).size(12.5).color(pal.text),
                                        )
                                        .wrap(),
                                    );
                                }
                                if !files.is_empty() {
                                    ui.add_space(2.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("附件：{}", files.join("、 ")))
                                                .size(9.5)
                                                .color(pal.muted),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                        });
                });
                i += 1;
                continue;
            }

            let seg_end = self.bubbles[i..]
                .iter()
                .position(|b| matches!(*b, Bubble::User { .. }))
                .map_or(len, |p| i + p);

            let proc_n = self.bubbles[i..seg_end]
                .iter()
                .filter(|b| match *b {
                    Bubble::Assistant { process, .. } => *process,
                    Bubble::Tool(_) => true,
                    _ => false,
                })
                .count();

            if proc_n > 0 && !show_all {
                let open = self.process_open.contains(&i);
                ui.add_space(6.0);
                let label = if open {
                    format!("收起中间过程 · {proc_n} 步")
                } else {
                    format!("展开中间过程 · {proc_n} 步")
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).size(10.0).color(pal.muted))
                            .fill(if open { pal.accent_soft } else { pal.card })
                            .stroke(Stroke::new(1.0, pal.stroke))
                            .corner_radius(20),
                    )
                    .clicked()
                {
                    if open {
                        self.process_open.retain(|k| *k != i);
                    } else {
                        self.process_open.push(i);
                    }
                }
            }

            let open = show_all || self.process_open.contains(&i);
            for k in i..seg_end {
                let is_last = k + 1 == len;
                match &mut self.bubbles[k] {
                    Bubble::User { .. } => {}
                    Bubble::Assistant { text, process } => {
                        if *process && !open {
                            continue;
                        }
                        ui.add_space(7.0);
                        let mut shown = text.clone();
                        if busy && is_last {
                            shown.push_str(" ▍");
                        }
                        // 助手回答按 Markdown 排版，不套重卡片（贴近 Codex / Trae 的对话区）
                        ui.horizontal_top(|ui| {
                            draw_avatar_logo(ui, &logo, pal);
                            ui.add_space(8.0);
                            let body_w = (ui.available_width() - 4.0).max(80.0);
                            egui::Frame::default()
                                .inner_margin(Margin::symmetric(2, 3))
                                .show(ui, |ui| {
                                    ui.set_max_width(body_w);
                                    let st = crate::markdown::MdStyle {
                                        text: pal.text,
                                        muted: pal.muted,
                                        accent: pal.accent,
                                        code_bg: pal.input_bg,
                                        stroke: pal.stroke,
                                        size: 12.5,
                                    };
                                    // 必须改用纵向布局：外层是 horizontal_top，
                                    // 若沿用横向布局，后续段落会并排挤在右侧并被压成竖排单字。
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.set_max_width(body_w);
                                        crate::markdown::render(ui, &shown, &st);
                                    });
                                });
                        });
                    }
                    Bubble::Tool(card) => {
                        if !open {
                            continue;
                        }
                        ui.add_space(6.0);
                        draw_tool_card(ui, card, pal);
                    }
                    Bubble::Notice { text, error } => {
                        ui.add_space(6.0);
                        let color = if *error { pal.err } else { pal.warn };
                        egui::Frame::default()
                            .fill(pal.card)
                            .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
                            .corner_radius(8)
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let (r, _) = ui.allocate_exact_size(
                                        Vec2::new(14.0, 14.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter()
                                        .circle_filled(r.center(), 6.0, color.gamma_multiply(0.16));
                                    ui.painter().text(
                                        r.center(),
                                        Align2::CENTER_CENTER,
                                        "!",
                                        FontId::new(9.0, FontFamily::Proportional),
                                        color,
                                    );
                                    ui.add_space(2.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(text.as_str()).size(11.5).color(color),
                                        )
                                        .wrap(),
                                    );
                                });
                            });
                    }
                }
            }
            i = seg_end;
        }

        if self.busy {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(6.0);
                let text = if self.stage.trim().is_empty() || self.stage == "待开始" {
                    "正在处理…".to_string()
                } else {
                    format!("正在处理 · {}", self.stage)
                };
                ui.label(RichText::new(text).size(11.0).color(pal.muted));
            });
            // 最新一行命令输出（实时刷新，便于观察求解迭代等长任务）
            if !self.live_log.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(self.live_log.as_str())
                                .size(10.0)
                                .color(pal.muted),
                        )
                        .truncate(),
                    );
                });
            }
            // 环节级结果逐行展示：保持最新状态，成功的也保留
            for (label, ok) in &self.stage_notes {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(
                        RichText::new(format!("{} {}", label, if *ok { "成功" } else { "失败" }))
                            .size(10.5)
                            .color(if *ok { pal.ok } else { pal.err }),
                    );
                });
            }
        }
        ui.add_space(8.0);
        example
    }

    // -----------------------------------------------------------------------
    // 历史案例页：列表 → 只读回看 → 继续对话
    // -----------------------------------------------------------------------
    fn history_ui(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let busy = self.busy;
        let mut back = false;
        let mut refresh = false;
        let mut continue_case: Option<crate::store::HistoryItem> = None;
        let mut open_case: Option<crate::store::HistoryItem> = None;

        if let Some(item) = self.history_open.clone() {
            ui.horizontal(|ui| {
                if chrome_button(ui, "‹ 返回", pal).clicked() {
                    back = true;
                }
                ui.add_space(2.0);
                ui.label(
                    RichText::new(item.name.as_str())
                        .size(13.0)
                        .strong()
                        .color(pal.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(
                                RichText::new("继续对话").size(10.5).strong().color(pal.accent),
                            )
                            .fill(pal.accent_soft)
                            .stroke(Stroke::new(1.0, pal.accent.gamma_multiply(0.45)))
                            .corner_radius(20)
                            .min_size(Vec2::new(0.0, 22.0)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_disabled_hover_text("当前任务执行中，结束后再继续历史对话")
                        .clicked()
                    {
                        continue_case = Some(item.clone());
                    }
                });
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!(
                    "{} · {} · 更新 {}",
                    item.stamp, item.stage, item.updated
                ))
                .size(9.5)
                .color(pal.muted),
            );
            ui.add_space(4.0);

            let msgs = self.history_msgs.clone();
            if msgs.is_empty() {
                ui.add_space(12.0);
                ui.label(
                    RichText::new("该案例暂无会话记录").size(11.0).color(pal.muted),
                );
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height((ui.available_height() - 4.0).max(60.0))
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for m in &msgs {
                        match m.role.as_str() {
                            "user" => {
                                ui.add_space(8.0);
                                ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                                    let max_w = (ui.available_width() - 8.0) * 0.86;
                                    egui::Frame::default()
                                        .fill(pal.user_bg)
                                        .stroke(Stroke::new(
                                            1.0,
                                            pal.accent.gamma_multiply(0.20),
                                        ))
                                        .corner_radius(8)
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            ui.set_max_width(max_w);
                                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                                ui.set_max_width(max_w);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(m.text.as_str())
                                                            .size(11.5)
                                                            .color(pal.text),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                        });
                                });
                            }
                            "assistant" => {
                                if m.text.trim().is_empty() {
                                    continue;
                                }
                                ui.add_space(7.0);
                                let st = crate::markdown::MdStyle {
                                    text: pal.text,
                                    muted: pal.muted,
                                    accent: pal.accent,
                                    code_bg: pal.input_bg,
                                    stroke: pal.stroke,
                                    size: 11.5,
                                };
                                ui.horizontal_top(|ui| {
                                    ui.add_space(2.0);
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.set_max_width(ui.available_width() - 4.0);
                                        crate::markdown::render(ui, &m.text, &st);
                                    });
                                });
                            }
                            "tool" => {
                                ui.add_space(2.0);
                                let mark = if m.ok { "✓" } else { "✗" };
                                let color = if m.ok { pal.ok } else { pal.err };
                                let time = m.ts.split(' ').nth(1).unwrap_or("");
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(time)
                                            .size(8.5)
                                            .color(pal.muted),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "{} {} {}",
                                                m.name, mark, m.summary
                                            ))
                                            .size(9.5)
                                            .color(color),
                                        )
                                        .truncate(),
                                    );
                                });
                            }
                            _ => {}
                        }
                    }
                    ui.add_space(12.0);
                });
        } else {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("历史案例")
                        .size(13.0)
                        .strong()
                        .color(pal.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chrome_button(ui, "刷新", pal).clicked() {
                        refresh = true;
                    }
                });
            });
            ui.label(
                RichText::new(format!("工作目录：{}", self.cfg.workspace))
                    .size(9.5)
                    .color(pal.muted),
            );
            ui.add_space(6.0);

            let items = self.history.clone();
            if items.is_empty() {
                ui.add_space(18.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("暂无历史案例")
                            .size(12.0)
                            .strong()
                            .color(pal.text),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("完成一次仿真对话后，案例目录下会生成 00_agent/session.jsonl")
                            .size(10.0)
                            .color(pal.muted),
                    );
                });
                return;
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height((ui.available_height() - 2.0).max(60.0))
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (idx, item) in items.iter().enumerate() {
                        let resp = ui
                            .push_id(idx, |ui| {
                                egui::Frame::default()
                                    .fill(pal.card)
                                    .stroke(Stroke::new(1.0, pal.stroke))
                                    .corner_radius(8)
                                    .inner_margin(Margin::symmetric(10, 8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(item.name.as_str())
                                                        .size(12.0)
                                                        .strong()
                                                        .color(pal.text),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(item.stage.as_str())
                                                                .size(9.0)
                                                                .color(pal.accent),
                                                        );
                                                    },
                                                );
                                            });
                                            ui.add_space(2.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} · {} 轮 · {}",
                                                    item.stamp, item.turns, item.updated
                                                ))
                                                .size(9.0)
                                                .color(pal.muted),
                                            );
                                            if !item.first_user.is_empty() {
                                                ui.add_space(3.0);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(item.first_user.as_str())
                                                            .size(10.0)
                                                            .color(pal.muted),
                                                    )
                                                    .truncate(),
                                                );
                                            }
                                        });
                                    })
                                    .response
                            })
                            .inner
                            .interact(egui::Sense::click());
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            open_case = Some(item.clone());
                        }
                        ui.add_space(6.0);
                    }
                });
        }

        if back {
            self.history_open = None;
            self.history_msgs.clear();
        }
        if refresh {
            self.history = crate::store::scan_cases(&self.cfg.workspace);
        }
        if let Some(item) = open_case {
            let session = item
                .dir
                .join(crate::store::DIR_AGENT)
                .join(crate::store::SESSION_FILE);
            self.history_msgs = crate::store::load_session(&session);
            self.history_open = Some(item);
        }
        if let Some(item) = continue_case {
            self.resume_case(&item);
        }
    }

    /// 载入历史案例到对话区，并让 Agent 恢复上下文
    fn resume_case(&mut self, item: &crate::store::HistoryItem) {
        let session = item
            .dir
            .join(crate::store::DIR_AGENT)
            .join(crate::store::SESSION_FILE);
        let msgs = crate::store::load_session(&session);
        self.bubbles = msgs
            .iter()
            .filter_map(|m| match m.role.as_str() {
                "user" => Some(Bubble::User {
                    text: m.text.clone(),
                    files: Vec::new(),
                }),
                "assistant" if !m.text.trim().is_empty() => Some(Bubble::Assistant {
                    text: m.text.clone(),
                    process: false,
                }),
                "tool" => Some(Bubble::Tool(ToolCard {
                    name: m.name.clone(),
                    detail: String::new(),
                    logs: Vec::new(),
                    status: if m.ok { ToolStatus::Ok } else { ToolStatus::Err },
                    summary: m.summary.clone(),
                    expanded: false,
                })),
                _ => None,
            })
            .collect();
        self.process_open.clear();
        self.stage_notes.clear();
        self.live_log.clear();
        self.stage = item.stage.clone();
        let case_dir = item.dir.display().to_string();
        let _ = self.cmd_tx.send(AgentCmd::Resume {
            case_dir,
            session: session.display().to_string(),
        });
        self.history_open = None;
        self.history_msgs.clear();
        self.view = View::Chat;
        self.toast(format!("已载入历史案例：{}", item.name), false);
    }

    fn input_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let mut do_send = false;
        let mut do_stop = false;
        let mut model_changed = false;
        // 本帧输入区起始位置，用于测量实际高度
        let start_top = ui.cursor().top();

        // 输入区顶部分隔线
        let (line, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter()
            .hline(line.x_range(), line.center().y, Stroke::new(1.0, pal.stroke));
        ui.add_space(9.0);

        let active = !self.input.trim().is_empty() || !self.attachments.is_empty();
        egui::Frame::default()
            .fill(pal.card)
            .stroke(Stroke::new(
                1.0,
                if active {
                    pal.accent.gamma_multiply(0.55)
                } else {
                    pal.stroke
                },
            ))
            .corner_radius(8)
            .inner_margin(Margin::symmetric(12, 10))
            .shadow(egui::epaint::Shadow {
                offset: [0, 3],
                blur: 14,
                spread: 0,
                color: Color32::from_black_alpha(if pal.dark { 64 } else { 18 }),
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                // 待发送附件（图片用蓝色浅底，文件用中性底）
                if !self.attachments.is_empty() {
                    let names: Vec<String> = self
                        .attachments
                        .iter()
                        .map(|p| {
                            p.file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_else(|| p.display().to_string())
                        })
                        .collect();
                    let mut remove: Option<usize> = None;
                    // 固定单行、超出后横向滚动：无论粘贴多少截图都不会撑高输入区
                    ScrollArea::horizontal()
                        .max_height(26.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for (idx, name) in names.iter().enumerate() {
                                    let is_img = crate::media::is_image(&self.attachments[idx]);
                                    let (fill, fg) = if is_img {
                                        (pal.accent_soft, pal.accent)
                                    } else {
                                        (pal.card_hover, pal.text)
                                    };
                                    let label = format!(
                                        "{} {}   ×",
                                        if is_img { "截图" } else { "文件" },
                                        name
                                    );
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(label).size(9.5).color(fg),
                                            )
                                            .fill(fill)
                                            .stroke(Stroke::new(1.0, pal.stroke))
                                            .corner_radius(20),
                                        )
                                        .clicked()
                                    {
                                        remove = Some(idx);
                                    }
                                }
                            });
                        });
                    if let Some(i) = remove {
                        self.attachments.remove(i);
                    }
                    ui.add_space(7.0);
                }

                // 固定 2 行高度：文本过长时在框内滚动，不再向上挤压对话区
                let resp = ui.add_sized(
                    [ui.available_width(), 44.0],
                    TextEdit::multiline(&mut self.input)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .hint_text(
                            RichText::new("描述你的目标，支持 Ctrl+V 粘贴截图或附件")
                                .color(hint_color(pal)),
                        )
                        .frame(false),
                );
                if resp.has_focus()
                    && ctx.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.ctrl)
                {
                    do_send = true;
                }
                // Ctrl+V：egui-winit 会把该组合键转成粘贴事件并吞掉按键事件，只能用系统按键状态检测。
                // 只在窗口处于前台时响应，并按 120ms 补采一帧，确保松手后能复位边沿状态。
                let focused = ui.ctx().input(|i| i.focused);
                let ctrl_v = focused && ctrl_v_down();
                if ctrl_v && !self.prev_ctrl_v {
                    self.paste_image_if_pure();
                }
                if ctrl_v || self.prev_ctrl_v {
                    ui.ctx()
                        .request_repaint_after(Duration::from_millis(120));
                }
                self.prev_ctrl_v = ctrl_v;
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let chip = |ui: &mut Ui, text: &str| -> egui::Response {
                        ui.add(
                            egui::Button::new(RichText::new(text).size(10.0).color(pal.text))
                                .fill(pal.card_hover)
                                .stroke(Stroke::new(1.0, pal.stroke))
                                .corner_radius(8),
                        )
                    };
                    if chip(ui, "＋ 附件")
                        .on_hover_text("添加本地文件（图片会作为截图发送）")
                        .clicked()
                    {
                        if let Some(files) = rfd::FileDialog::new().pick_files() {
                            self.attachments.extend(files);
                        }
                    }
                    if shot_chip(ui, pal).on_hover_text("粘贴剪贴板截图").clicked() {
                        self.grab_clipboard();
                    }
                    ui.label(RichText::new("Ctrl+Enter 发送").size(9.0).color(pal.muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_send = !self.busy
                            && (!self.input.trim().is_empty() || !self.attachments.is_empty());
                        if ui
                            .add_enabled(
                                can_send,
                                egui::Button::new(
                                    RichText::new("发送").size(11.5).strong().color(pal.on_accent),
                                )
                                .fill(pal.accent)
                                .corner_radius(18)
                                .min_size(Vec2::new(56.0, 26.0)),
                            )
                            .clicked()
                        {
                            do_send = true;
                        }
                        if self.busy {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("停止").size(10.5).color(pal.err),
                                    )
                                    .fill(pal.card)
                                    .stroke(Stroke::new(1.0, pal.stroke))
                                    .corner_radius(18),
                                )
                                .clicked()
                            {
                                do_stop = true;
                            }
                        }
                        // 模型可直接在对话页切换（OpenAI 兼容取预设，Ollama 显示本地模型名）
                        if self.cfg.llm.provider == Provider::OpenAi {
                            egui::ComboBox::from_id_salt("chat-model")
                                .selected_text(
                                    RichText::new(self.cfg.llm.active_model())
                                        .size(9.0)
                                        .color(pal.muted),
                                )
                                .width(104.0)
                                .show_ui(ui, |ui| {
                                    for m in MODEL_PRESETS {
                                        if ui
                                            .selectable_label(
                                                self.cfg.llm.model == m,
                                                RichText::new(m).size(10.0),
                                            )
                                            .clicked()
                                        {
                                            self.cfg.llm.model = m.to_string();
                                            model_changed = true;
                                        }
                                    }
                                });
                        } else {
                            egui::Frame::default()
                                .fill(pal.card_hover)
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(self.cfg.llm.active_model())
                                            .size(9.0)
                                            .color(pal.muted),
                                    );
                                });
                        }
                    });
                });
            });
        ui.add_space(9.0);
        // 记录输入区实际高度，下一帧据此为对话区留出空间
        let used = ui.cursor().top() - start_top;
        if (used - self.input_h).abs() > 0.5 {
            self.input_h = used;
            ctx.request_repaint();
        }
        if model_changed {
            let _ = self.cfg.save();
            let _ = self.cmd_tx.send(AgentCmd::Config(self.cfg.clone()));
        }
        if do_send {
            self.send_input();
        }
        if do_stop {
            self.stop();
        }
    }

    fn settings_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let mut save = false;
        let mut back = false;
        let mut test = false;

        // 顶部固定操作栏：保存/取消始终可见，不随长内容滚走
        ui.horizontal(|ui| {
            ui.add_space(2.0);
            ui.label(RichText::new("设置").size(14.0).strong().color(pal.text));
            ui.add_space(6.0);
            ui.label(
                RichText::new("模型 · 工具 · 扩展")
                    .size(9.5)
                    .color(pal.muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("保存").size(11.0).strong().color(pal.on_accent),
                        )
                        .fill(pal.accent)
                        .corner_radius(8)
                        .min_size(Vec2::new(62.0, 24.0)),
                    )
                    .clicked()
                {
                    save = true;
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("取消").size(11.0).color(pal.muted))
                            .fill(pal.card)
                            .stroke(Stroke::new(1.0, pal.stroke))
                            .corner_radius(8)
                            .min_size(Vec2::new(54.0, 24.0)),
                    )
                    .clicked()
                {
                    back = true;
                }
            });
        });
        ui.add_space(5.0);
        let (hline_rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().hline(
            hline_rect.x_range(),
            hline_rect.center().y,
            Stroke::new(1.0, pal.stroke),
        );
        ui.add_space(8.0);

        let height = (ui.available_height() - 6.0).max(120.0);
        ScrollArea::vertical()
            .drag_to_scroll(false)
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                egui::Frame::default()
                    .fill(pal.card)
                    .stroke(Stroke::new(1.0, pal.stroke))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                section(ui, "界面风格", pal);
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.draft.theme, Theme::Dark, Theme::Dark.label());
                    ui.radio_value(&mut self.draft.theme, Theme::Qflux, Theme::Qflux.label());
                });
                ui.checkbox(
                    &mut self.draft.show_process,
                    RichText::new("对话区展示中间过程").size(11.0),
                );

                section(ui, "AI 引擎", pal);
                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.draft.llm.provider, Provider::OpenAi, "OpenAI 兼容");
                    ui.radio_value(&mut self.draft.llm.provider, Provider::Ollama, "Ollama 本地");
                });
                match self.draft.llm.provider {
                    Provider::OpenAi => {
                        labeled(
                            ui,
                            "Base URL",
                            &mut self.draft.llm.base_url,
                            "https://api.deepseek.com/v1",
                            pal,
                        );
                        // 密钥默认掩码显示，点「显示」才临时明文展示
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [82.0, 20.0],
                                egui::Label::new(
                                    RichText::new("API Key").size(10.0).color(pal.muted),
                                ),
                            );
                            let w = (ui.available_width() - 42.0).max(80.0);
                            ui.add(
                                TextEdit::singleline(&mut self.draft.llm.api_key)
                                    .password(!self.key_visible)
                                    .hint_text(RichText::new("sk-...").color(hint_color(pal)))
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(w),
                            );
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(if self.key_visible {
                                            "隐藏"
                                        } else {
                                            "显示"
                                        })
                                        .size(9.0)
                                        .color(pal.muted),
                                    )
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE),
                                )
                                .clicked()
                            {
                                self.key_visible = !self.key_visible;
                            }
                        });
                        model_row(
                            ui,
                            "模型",
                            &mut self.draft.llm.model,
                            &MODEL_PRESETS,
                            pal,
                        );
                    }
                    Provider::Ollama => {
                        labeled(
                            ui,
                            "服务地址",
                            &mut self.draft.llm.ollama_base_url,
                            "http://127.0.0.1:11434",
                            pal,
                        );
                        labeled(ui, "模型", &mut self.draft.llm.ollama_model, "qwen2.5:7b", pal);
                        ui.label(
                            RichText::new(
                                "需先启动 ollama serve，并已 ollama pull 该模型（需支持工具调用）",
                            )
                            .size(9.5)
                            .color(pal.muted),
                        );
                    }
                }
                // 用「严谨 / 平衡 / 灵活」替代温度数值，避免滚动误改与术语困惑
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [82.0, 20.0],
                        egui::Label::new(
                            RichText::new("回答风格").size(10.0).color(pal.muted),
                        ),
                    );
                    let cur = if self.draft.llm.temperature < 0.25 {
                        0
                    } else if self.draft.llm.temperature < 0.6 {
                        1
                    } else {
                        2
                    };
                    for (i, (label, value)) in
                        [("严谨", 0.1_f32), ("平衡", 0.4), ("灵活", 0.8)].iter().enumerate()
                    {
                        let active = cur == i;
                        let btn = egui::Button::new(
                            RichText::new(*label).size(10.0).color(if active {
                                pal.accent
                            } else {
                                pal.muted
                            }),
                        )
                        .fill(if active {
                            pal.accent_soft
                        } else {
                            Color32::TRANSPARENT
                        })
                        .stroke(Stroke::new(
                            1.0,
                            if active {
                                pal.accent.gamma_multiply(0.4)
                            } else {
                                pal.stroke
                            },
                        ))
                        .corner_radius(6)
                        .min_size(Vec2::new(0.0, 20.0));
                        if ui.add(btn).clicked() {
                            self.draft.llm.temperature = *value;
                        }
                    }
                    if ui.small_button("测试连接").clicked() {
                        test = true;
                    }
                });

                section(ui, "几何工具", pal);
                if path_row(
                    ui,
                    "安装路径",
                    &mut self.draft.geometry.exe,
                    PickMode::File,
                    pal,
                ) {
                    self.link_geometry();
                }

                section(ui, "网格软件", pal);
                if path_row(
                    ui,
                    "安装路径",
                    &mut self.draft.mesh.exe,
                    PickMode::File,
                    pal,
                ) {
                    self.link_mesh();
                }

                section(ui, "QFLUX", pal);
                if path_row(
                    ui,
                    "安装根目录",
                    &mut self.draft.qflux.root,
                    PickMode::Folder,
                    pal,
                ) {
                    self.link_qflux();
                }
                ui.label(
                    RichText::new("选定安装目录后自动识别所需可执行文件，无需逐项填写")
                        .size(9.0)
                        .color(pal.muted),
                );

                section(ui, "工作目录", pal);
                path_row(ui, "案例根目录", &mut self.draft.workspace, PickMode::Folder, pal);

                // ---------------- 技能 & MCP 扩展 ----------------
                section(ui, "技能与 MCP", pal);
                ui.horizontal(|ui| {
                    if tab_label(ui, "技能", self.ext_tab == ExtTab::Skills, pal) {
                        self.ext_tab = ExtTab::Skills;
                    }
                    if tab_label(ui, "MCP", self.ext_tab == ExtTab::Mcp, pal) {
                        self.ext_tab = ExtTab::Mcp;
                    }
                });
                ui.add_space(6.0);
                if self.ext_tab == ExtTab::Skills {
                let mut any = false;
                let mut toggle_skill: Option<(String, bool)> = None;
                for meta in self.skills.clone() {
                    any = true;
                    let title = if meta.title.trim().is_empty() {
                        meta.name.clone()
                    } else {
                        meta.title.clone()
                    };
                    let enabled = self
                        .draft
                        .enabled_skills
                        .iter()
                        .any(|n| n == &meta.name);
                    egui::Frame::default()
                        .fill(pal.card)
                        .stroke(Stroke::new(1.0, pal.stroke))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(&title).size(11.5).color(pal.text));
                                ui.with_layout(
                                    Layout::right_to_left(Align::Center),
                                    |ui| {
                                        if switch(ui, enabled, pal).clicked() {
                                            toggle_skill =
                                                Some((meta.name.clone(), !enabled));
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(5.0);
                }
                if !any {
                    empty_hint(
                        ui,
                        "暂无已安装的技能",
                        "技能由 AI 自动部署，部署后会在此列出",
                        pal,
                    );
                }
                if let Some((name, on)) = toggle_skill {
                    if on {
                        if !self.draft.enabled_skills.iter().any(|x| x == &name) {
                            self.draft.enabled_skills.push(name);
                        }
                    } else {
                        self.draft.enabled_skills.retain(|x| x != &name);
                    }
                }
                } else {
                    let mut any = false;
                    let mut toggle_mcp: Option<(usize, bool)> = None;
                    for idx in 0..self.draft.mcp_servers.len() {
                        let name = {
                            let s = &self.draft.mcp_servers[idx];
                            if s.name.trim().is_empty() {
                                format!("MCP {}", idx + 1)
                            } else {
                                s.name.clone()
                            }
                        };
                        let enabled = self.draft.mcp_servers[idx].enabled;
                        any = true;
                        egui::Frame::default()
                            .fill(pal.card)
                            .stroke(Stroke::new(1.0, pal.stroke))
                            .corner_radius(8)
                            .inner_margin(Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(&name).size(11.5).color(pal.text));
                                    ui.with_layout(
                                        Layout::right_to_left(Align::Center),
                                        |ui| {
                                            if switch(ui, enabled, pal).clicked() {
                                                toggle_mcp = Some((idx, !enabled));
                                            }
                                        },
                                    );
                                });
                            });
                        ui.add_space(5.0);
                    }
                    if !any {
                        empty_hint(
                            ui,
                            "暂无已安装的 MCP",
                            "MCP 工具由 AI 自动接入，接入后会在此列出",
                            pal,
                        );
                    }
                    if let Some((i, on)) = toggle_mcp {
                        self.draft.mcp_servers[i].enabled = on;
                    }
                }

                ui.add_space(8.0);
                    });
            });

        if test {
            let cfg = self.draft.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            self.test_rx = Some(rx);
            std::thread::spawn(move || {
                let r = crate::llm::test_connection(&cfg.llm).map_err(|e| format!("{e:#}"));
                let _ = tx.send(r);
            });
            self.toast("正在测试连接…".into(), false);
        }
        if save {
            self.cfg = self.draft.clone();
            if let Err(e) = self.cfg.save() {
                self.toast(format!("保存配置失败：{e}"), true);
            } else {
                let _ = self.cmd_tx.send(AgentCmd::Config(self.cfg.clone()));
                self.toast("配置已保存".into(), false);
            }
            self.apply_on_top(ctx);
            self.view = View::Chat;
        }
        if back {
            self.draft = self.cfg.clone();
            self.view = View::Chat;
        }
    }

    fn notice_overlay(&self, ctx: &egui::Context) {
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
                    .stroke(Stroke::new(1.0, color.gamma_multiply(0.35)))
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

// ---------------------------------------------------------------------------
// 绘制辅助
// ---------------------------------------------------------------------------
/// 用户头像：内置人形剪影（白色笔画 + 透明底，按主题文字色 tint）
fn draw_avatar_user(ui: &mut Ui, pal: Palette, tex: &Option<egui::TextureHandle>) {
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
    p.rect_filled(rect, CornerRadius::same(11), Color32::from_rgb(226, 232, 240));
    p.rect_stroke(
        rect,
        CornerRadius::same(11),
        Stroke::new(1.0, pal.stroke),
        egui::epaint::StrokeKind::Inside,
    );
    let ink = Color32::from_rgb(30, 41, 59);
    p.circle_filled(egui::pos2(rect.center().x, rect.top() + 8.0), 3.2, ink);
    let clip = p.with_clip_rect(rect.shrink(1.5));
    clip.circle_filled(egui::pos2(rect.center().x, rect.bottom() + 2.0), 8.0, ink);
}

/// 助手头像：软件图标
fn draw_avatar_logo(ui: &mut Ui, tex: &Option<egui::TextureHandle>, pal: Palette) {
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

fn draw_tool_card(ui: &mut Ui, card: &mut ToolCard, pal: Palette) {
    let (label, color) = match card.status {
        ToolStatus::Running => ("运行中", pal.warn),
        ToolStatus::Ok => ("完成", pal.ok),
        ToolStatus::Err => ("失败", pal.err),
    };
    let has_body = !card.logs.is_empty() || !card.summary.is_empty();
    egui::Frame::default()
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.stroke))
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
                    ui.label(
                        RichText::new(tool_title(&card.name))
                            .size(11.5)
                            .strong()
                            .color(pal.text),
                    );
                    // 关键参数：单行省略，不再换行铺满卡片
                    if !card.detail.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(&card.detail).size(9.5).color(pal.muted),
                            )
                            .truncate(),
                        );
                    }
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

            if card.expanded {
                // 展开：命令行 + 最近日志，统一装进限高的等宽块
                ui.add_space(4.0);
                egui::Frame::default()
                    .fill(pal.input_bg)
                    .stroke(Stroke::new(1.0, pal.stroke))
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
                    egui::Label::new(RichText::new(line).size(10.0).color(pal.muted))
                        .truncate(),
                );
            }
        });
}

/// 工具名 → 用户可读的动作名
fn tool_title(name: &str) -> &str {
    match name {
        "run_geometry" => "几何建模",
        "run_mesh" => "网格划分",
        "qflux_run" => "QFLUX 运行",
        "get_output" => "读取运行输出",
        "stop" => "停止执行",
        "write_file" => "写入文件",
        "read_file" => "读取文件",
        "list_files" => "浏览目录",
        "run_command" => "执行命令",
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

fn chrome_button(ui: &mut Ui, label: &str, pal: Palette) -> egui::Response {
    let btn = egui::Button::new(RichText::new(label).size(10.0).color(pal.muted))
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .corner_radius(5)
        .min_size(Vec2::new(0.0, 22.0));
    let resp = ui.add(btn);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// 标题栏分段导航：选中项用浅蓝实底 + 蓝字
fn nav_seg(ui: &mut Ui, label: &str, active: bool, pal: Palette) -> bool {
    let (fill, fg, stroke) = if active {
        (
            pal.accent_soft,
            pal.accent,
            Stroke::new(1.0, pal.accent.gamma_multiply(0.45)),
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
fn icon_button(ui: &mut Ui, glyph: &str, pal: Palette) -> egui::Response {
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

fn section(ui: &mut Ui, title: &str, pal: Palette) {
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        let (bar, _) = ui.allocate_exact_size(Vec2::new(3.0, 12.0), egui::Sense::hover());
        ui.painter().rect_filled(bar, CornerRadius::same(2), pal.accent);
        ui.add_space(2.0);
        ui.label(RichText::new(title).size(11.0).strong().color(pal.text));
        let remaining = ui.available_width();
        let (rect, _) = ui.allocate_exact_size(Vec2::new(remaining, 1.0), egui::Sense::hover());
        ui.painter()
            .hline(rect.x_range(), rect.center().y, Stroke::new(1.0, pal.stroke));
    });
    ui.add_space(3.0);
}

/// 选项卡标签：选中项文字加深，下方画一条蓝色短线
fn tab_label(ui: &mut Ui, text: &str, active: bool, pal: Palette) -> bool {
    let resp = ui.add(
        egui::Button::new(
            RichText::new(text)
                .size(11.5)
                .strong()
                .color(if active { pal.text } else { pal.muted }),
        )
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
            Stroke::new(2.0, pal.accent),
        );
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
}

/// 开启/关闭开关（清单式扩展列表右侧使用）
fn switch(ui: &mut Ui, on: bool, pal: Palette) -> egui::Response {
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
fn empty_hint(ui: &mut Ui, title: &str, sub: &str, pal: Palette) {
    egui::Frame::default()
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.stroke))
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
fn ctrl_v_down() -> bool {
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
fn ctrl_v_down() -> bool {
    false
}

/// 输入框占位文字颜色（比正文明显浅一档）
fn hint_color(pal: Palette) -> Color32 {
    if pal.dark {
        Color32::from_rgb(100, 116, 139)
    } else {
        Color32::from_rgb(148, 163, 184)
    }
}

/// 模型行：预设下拉 + 自定义输入，两者绑定同一字段
fn model_row(ui: &mut Ui, label: &str, value: &mut String, presets: &[&str], pal: Palette) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [82.0, 20.0],
            egui::Label::new(RichText::new(label).size(10.0).color(pal.muted)),
        );
        egui::ComboBox::from_id_salt("model-preset")
            .selected_text(RichText::new(value.as_str()).size(9.5).color(pal.text))
            .width(118.0)
            .show_ui(ui, |ui| {
                for m in presets {
                    if ui
                        .selectable_label(value.as_str() == *m, RichText::new(*m).size(10.0))
                        .clicked()
                    {
                        *value = (*m).to_string();
                    }
                }
            });
        let width = (ui.available_width() - 2.0).max(56.0);
        ui.add(
            TextEdit::singleline(value)
                .hint_text(RichText::new("自定义模型名").color(hint_color(pal)))
                .font(egui::TextStyle::Monospace)
                .desired_width(width),
        );
    });
    ui.add_space(2.0);
}

/// 截图按钮：自绘小图标（不依赖字体符号，避免缺字显示为方框）
fn shot_chip(ui: &mut Ui, pal: Palette) -> egui::Response {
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
        Stroke::new(1.0, pal.stroke),
        egui::epaint::StrokeKind::Inside,
    );
    // 图标：相框 + 山峰 + 太阳
    let inner = egui::Rect::from_center_size(rect.center(), Vec2::new(13.0, 10.0));
    p.rect_stroke(
        inner,
        CornerRadius::same(2),
        Stroke::new(1.0, pal.text),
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

fn labeled(ui: &mut Ui, label: &str, value: &mut String, hint: &str, pal: Palette) {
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
fn path_row(ui: &mut Ui, label: &str, value: &mut String, mode: PickMode, pal: Palette) -> bool {
    let mut picked: Option<PathBuf> = None;
    ui.horizontal(|ui| {
        ui.add_sized(
            [82.0, 20.0],
            egui::Label::new(RichText::new(label).size(10.0).color(pal.muted)),
        );
        let width = (ui.available_width() - 58.0).max(60.0);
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

fn stage_index(label: &str) -> Option<usize> {
    match label {
        "几何建模" => Some(0),
        "网格划分" => Some(1),
        "前处理" | "前处理（uiToCore）" | "分区" => Some(2),
        "求解中" | "求解" => Some(3),
        "后处理" | "已完成" => Some(4),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// 字体与样式
// ---------------------------------------------------------------------------
fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    if let Some(bytes) = load_cjk_font() {
        fonts
            .font_data
            .insert("cjk".to_owned(), Arc::new(egui::FontData::from_owned(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, "cjk".to_owned());
        }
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
fn apply_style(ctx: &egui::Context, pal: Palette) {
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
    style.visuals.window_stroke = Stroke::new(1.0, pal.stroke);
    style.visuals.hyperlink_color = pal.accent;
    style.visuals.warn_fg_color = pal.warn;
    style.visuals.error_fg_color = pal.err;
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.stroke);
    style.visuals.widgets.inactive.bg_fill = pal.card;
    style.visuals.widgets.inactive.weak_bg_fill = pal.card;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.stroke);
    style.visuals.widgets.hovered.bg_fill = pal.card_hover;
    style.visuals.widgets.hovered.weak_bg_fill = pal.card_hover;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, pal.accent.gamma_multiply(0.45));
    style.visuals.widgets.active.bg_fill = pal.accent;
    style.visuals.widgets.active.weak_bg_fill = pal.accent;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0, pal.accent);
    style.visuals.selection.bg_fill = pal.accent.gamma_multiply(0.35);
    style.visuals.selection.stroke = Stroke::new(1.0, pal.accent);
    // 浅色主题下显式设置前景色，避免单选/复选框文字偏浅
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.text);
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.text);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, pal.text);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0, pal.on_accent);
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
    ctx.set_style(style);
}

// ---------------------------------------------------------------------------
// eframe App
// ---------------------------------------------------------------------------
impl eframe::App for App {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // 窗口直角不透明背景，与内部统一为「外方内圆」
        let c = self.pal.bg;
        [
            c.r() as f32 / 255.0,
            c.g() as f32 / 255.0,
            c.b() as f32 / 255.0,
            1.0,
        ]
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.sync_theme(ctx);
        self.pump();

        let pal = self.pal;
        let frame = egui::Frame::default()
            .fill(pal.bg)
            .corner_radius(CornerRadius::same(RADIUS))
            .stroke(Stroke::new(1.0, pal.stroke))
            .inner_margin(Margin::ZERO);

        let mut example: Option<String> = None;
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            if self.collapsed {
                self.collapsed_ui(ui, ctx);
                return;
            }
            // 整窗空白区域均可拖动窗口：必须在标题栏和正文之前登记，
            // 这样后绘制的控件（标签页、按钮、卡片、输入框）都盖在它上面，
            // 点击一律优先给控件，只有真正的空白处才由它接管拖动。
            let bg = ui.max_rect();
            let bg_resp = ui.interact(
                bg,
                egui::Id::new("window-bg-drag"),
                egui::Sense::click_and_drag(),
            );
            if bg_resp.hovered() && bg_resp.drag_started() {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }

            self.title_bar(ui, ctx);
            self.stage_bar(ui);
            let (rect, _) = ui.allocate_exact_size(
                Vec2::new(ui.available_width(), 1.0),
                egui::Sense::hover(),
            );
            ui.painter()
                .hline(rect.x_range(), rect.center().y, Stroke::new(1.0, pal.stroke));

            match self.view {
                View::Chat => {
                    // 输入区高度取上一帧实测值：附件增删、换行都不会把对话区挤掉
                    let avail = ui.available_height();
                    let reserved = self.input_h.clamp(96.0, (avail - 80.0).max(96.0));
                    let chat_h = (avail - reserved).max(80.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(ui.available_width(), chat_h),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ScrollArea::vertical()
                                .drag_to_scroll(false)
                                .max_height(chat_h)
                                .auto_shrink([false, false])
                                .stick_to_bottom(true)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    example = self.chat_ui(ui);
                                });
                        },
                    );
                    self.input_ui(ui, ctx);
                }
                View::History => {
                    egui::Frame::default()
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            self.history_ui(ui);
                        });
                }
                View::Settings => {
                    egui::Frame::default()
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            self.settings_ui(ui, ctx);
                        });
                }
            }
        });

        if let Some(text) = example {
            self.send_text(text, Vec::new());
        }

        self.notice_overlay(ctx);

        if self.busy {
            ctx.request_repaint_after(Duration::from_millis(120));
        } else if self.notice.is_some() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        if self.test_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }
}
