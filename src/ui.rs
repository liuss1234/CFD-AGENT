//! 悬浮窗界面：聊天、设置、折叠态
//!
//! - 风格可切换：深色 / 亮色（微软雅黑），统一由 [`Palette`] 定义
//! - 对话区直接展示中间过程（模型推理文本 + 工具卡片），不提供额外的中间过程按钮
//! - 设置页选择目录即可自动关联 FreeCAD / Gmsh / QFLUX 可执行文件

use crate::adapters;
use crate::agent::{self, AgentCmd, AgentEv, PlanStatus, PlanStep};
use crate::config::{Config, ExecScope, Provider, Theme, MODEL_PRESETS};
use crate::kb;
use crate::skill;

/// 字体与全局样式（拆分到子模块）
mod theme;
use theme::{apply_style, setup_fonts};

mod chat;
mod history;
mod evidence;
mod experience_ui;
mod jobs;
use experience_ui::ExperienceDialog;
use history::{HistoryAction, HistoryJob};
mod queue;
use queue::PendingMessage;
#[cfg(test)]
mod history_tests;
mod picker;
mod polish;
use polish::PolishJob;
mod settings;
#[cfg(windows)]
mod admin_shell;
mod shell;
#[cfg(test)]
mod snapshot;
#[cfg(test)]
mod tests;
mod widgets;
use widgets::*;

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
pub(crate) const WIN_W: f32 = 560.0;
pub(crate) const WIN_H: f32 = 780.0;
pub(crate) const MIN_WIN_W: f32 = 440.0;
pub(crate) const MIN_WIN_H: f32 = 600.0;
/// 长输入在编辑器内部滚动，最多占用窗口高度的 22%。
const INPUT_MIN_H: f32 = 58.0;
const INPUT_MAX_H: f32 = 150.0;
/// 输入区工具栏、边距与附件行的预留高度（逻辑像素）。
const COMPOSER_CHROME_H: f32 = 108.0;
const ATTACHMENT_ROW_H: f32 = 36.0;
const UI_POLL_MS: u64 = 120;
const COLLAPSED_W: f32 = 300.0;
const COLLAPSED_H: f32 = 58.0;
/// 窗口为直角，内部卡片统一 8px 圆角
const RADIUS: u8 = 0;

const STEPS: [&str; 4] = ["几何建模", "网格划分", "求解计算", "后处理"];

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
    /// 任务分类标识色（欢迎区入口卡片左侧色条）：几何青 / 网格琥珀 / 求解紫 / 完整流程绿
    cat_geometry: Color32,
    cat_mesh: Color32,
    cat_solve: Color32,
    cat_full: Color32,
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
        cat_geometry: Color32::from_rgb(34, 211, 238),
        cat_mesh: Color32::from_rgb(251, 191, 36),
        cat_solve: Color32::from_rgb(167, 139, 250),
        cat_full: Color32::from_rgb(52, 211, 153),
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
        cat_geometry: Color32::from_rgb(8, 145, 178),
        cat_mesh: Color32::from_rgb(217, 119, 6),
        cat_solve: Color32::from_rgb(124, 58, 237),
        cat_full: Color32::from_rgb(5, 150, 105),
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

    /// 按任务标签返回分类标识色；未识别标签回退主色。
    fn category(&self, tag: &str) -> Color32 {
        match tag {
            "几何" => self.cat_geometry,
            "网格" => self.cat_mesh,
            "求解" | "求解+后处理" => self.cat_solve,
            "完整流程" => self.cat_full,
            _ => self.accent,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Chat,
    History,
    Results,
    Settings,
}

/// 设置页「扩展」区的选项卡
#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtTab {
    Skills,
    Mcp,
    Kb,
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
    Experience(crate::experience::TaskPrompt),
    /// 工具原生图片始终可见，不归入默认折叠的工具日志。
    Artifact(PathBuf),
    /// 用户消息；`files` 为附件路径（含截图），用于渲染附件卡片并支持打开
    User {
        text: String,
        files: Vec<PathBuf>,
    },
    /// 助手文本；`process` 为真表示该段属于中间过程（推理/过渡语）
    Assistant {
        text: String,
        process: bool,
    },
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
    Interrupted,
}

struct ToolCard {
    name: String,
    /// 本次调用的目的（一句话），显示在标题下方，方便用户判断是否走偏
    purpose: String,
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
    pending: Vec<PendingMessage>,
    queue_paused: bool,
    preview_next: Option<bool>,
    preview_state: Option<PathBuf>,
    stage: String,
    collapsed: bool,
    /// 「关于」窗口是否打开（点击标题栏版本号触发）
    about_open: bool,
    notice: Option<(String, Instant, bool)>,
    /// 正在显示的提示不被打断，后到的提示排队依次播放；
    /// 启动时 MCP 连接提示会被「已载入历史对话」瞬间覆盖，工具数量根本看不到。
    notice_queue: Vec<(String, bool)>,
    test_rx: Option<Receiver<Result<String, String>>>,
    /// 启动诊断：文本 + 是否为错误（false 表示黄色警告，如配置漂移建议）
    startup_notes: Vec<(String, bool)>,
    /// 损坏配置只有在用户阅读确认后才允许备份并替换。
    config_recovery_confirm: bool,
    #[cfg(windows)]
    admin_shell: admin_shell::Session,
    pal: Palette,
    /// 已手动展开工具记录组的轮次（键 = 该组首个工具气泡下标）
    tool_groups_open: Vec<usize>,
    /// 已手动收起整轮过程的轮次（键 = 该轮首个非用户气泡下标）；默认展开，不在集合中即展开
    process_closed: Vec<usize>,
    /// 当前轮的执行计划（由 update_plan 推送）；新一轮发送时清空
    plan: Vec<PlanStep>,
    experience_dialog: Option<ExperienceDialog>,
    experience_generating: Option<PathBuf>,
    /// 待发送附件（截图与文件共用）
    attachments: Vec<PathBuf>,
    /// 进行中的文件 / 目录选择：对话框跑在后台线程，选择期间悬浮窗仍可拖动
    pick: Option<picker::Pending>,
    /// 已安装技能
    skills: Vec<skill::SkillMeta>,
    /// 已扫描到的知识库文档
    kb_docs: Vec<kb::DocMeta>,
    /// 技能安装地址输入框（GitHub 仓库）
    skill_install_input: String,
    /// 后台安装任务：完成后在设置页刷新列表并提示
    skill_job: Option<Receiver<Result<String, String>>>,
    /// 输入润色任务（后台调模型）；完成后替换输入框内容
    polish_job: Option<PolishJob>,
    diagnostic_rx: Option<Receiver<Vec<String>>>,
    diagnostic_lines: Vec<String>,
    /// 待二次确认删除的技能名
    skill_delete_confirm: Option<String>,
    /// 上一帧的页签：用于在进入设置页时重新扫描技能目录
    prev_view: View,
    /// 标题栏 Logo 纹理（assets/QFlux-AI-transparent.png，解码失败时为 None）
    logo: Option<egui::TextureHandle>,
    /// 用户头像纹理（assets/user.png，解码失败时回退到绘制剪影）
    user_icon: Option<egui::TextureHandle>,
    /// 技能 / MCP 选项卡
    ext_tab: ExtTab,
    /// API Key 是否明文显示
    key_visible: bool,
    /// 上一帧 Ctrl+V 是否处于按下（用于边沿触发）
    prev_ctrl_v: bool,
    /// 展开窗口尺寸、输入焦点与返回最新消息的请求。
    expanded_size: Vec2,
    focus_input: bool,
    scroll_to_latest: bool,
    /// 本轮计时与停止反馈；不把「已请求停止」误显示为「已停止」。
    turn_started: Option<Instant>,
    /// 本轮分段耗时摘要（模型等待/生成、工具、宿主、产物校验），随结束摘要一并展示。
    last_timing: Option<String>,
    stopping: bool,
    completed_stages: [bool; 4],
    /// 当前案例用于解析回答中的相对结果路径；查看历史时使用对应历史案例目录。
    case_dir: Option<PathBuf>,
    output_viewer: crate::markdown::Viewer,
    result_files: Vec<PathBuf>,
    /// 结果页「求解任务」面板：只读列表与刷新状态
    jobs: Vec<crate::solver_job::JobRow>,
    jobs_unreadable: usize,
    jobs_refreshed: Option<Instant>,
    /// 本次进入结果页后的刷新次数（用于验证离开页面不再自动刷新）
    jobs_refresh_count: usize,
    jobs_error: Option<String>,
    jobs_expanded: Option<String>,
    /// 结果页「预检与证据」卡片状态（按需刷新，不每帧读盘）
    evidence: Option<evidence::EvidenceView>,
    /// 后台任务列表读取（避免在 UI 线程扫描目录）
    jobs_rx: Option<Receiver<crate::solver_job::JobList>>,
    /// 后台知识库扫描/PDF 预热结果
    kb_docs_rx: Option<Receiver<Vec<kb::DocMeta>>>,
    /// 中止/标记失败的后台任务
    jobs_task: Option<Receiver<Result<String, String>>>,
    /// 待二次确认的中止任务
    jobs_pending_stop: Option<String>,
    /// 待二次确认的标记失败任务与原因输入
    jobs_pending_resolve: Option<String>,
    jobs_resolve_reason: String,
    /// 异常任务的只读核查详情
    jobs_inspect: Option<(String, Result<serde_json::Value, String>)>,
    /// 连接结果常驻设置页，避免浮层消失后找不到失败原因。
    connection_result: Option<Result<String, String>>,
    /// 结果校验运行时的导入测试结果（后台线程执行，避免阻塞界面）
    runtime_test_rx: Option<Receiver<Result<String, String>>>,
    runtime_test_result: Option<Result<String, String>>,
    /// 正在获取模型列表的后台结果
    models_rx: Option<Receiver<Result<Vec<String>, String>>>,
    /// 接口实际返回的模型名；与内置预设合并后供下拉选择
    model_options: Vec<String>,
    /// 本轮各环节的最新结果（环节名, 是否成功），用于逐条展示与进度条着色
    stage_notes: Vec<(String, bool)>,
    /// 正在执行命令的最新一行输出（实时显示在「正在处理」下方）
    live_log: String,
    /// 本轮已发起的工具调用次数（运行中进度显示）
    turn_tools: usize,
    /// 本轮工具失败次数（运行中进度与结束摘要）
    turn_failures: usize,
    /// 最近一次收到 Agent 事件的时间；长时间无事件说明模型仍在推理或外部工具无输出
    last_event_at: Option<Instant>,
    /// 历史案例列表（进入历史页时扫描工作目录）
    history: Vec<crate::store::HistoryItem>,
    history_archived: bool,
    history_delete_confirm: Option<crate::case_history::Target>,
    history_job: Option<HistoryJob>,
    history_error: Option<String>,
    /// 正在回看的历史案例
    history_open: Option<crate::store::HistoryItem>,
    /// 正在回看的历史案例会话记录
    history_msgs: Vec<crate::store::SessionMsg>,
    /// 会话累计用量：未缓存输入 / 输出 / 缓存命中 / 上下文字符数
    usage: (u64, u64, u64, usize),
}

impl App {
    /// 仅影响界面：处于某一阶段即表示前序环节已具备，实际产物校验由工作流独立负责。
    fn display_completed_stages(&self) -> [bool; 4] {
        let mut completed = self.completed_stages;
        if self.stage == "已完成" {
            return [true; 4];
        }
        if let Some(active) = stage_index(&self.stage) {
            // 处于某环节即视为前序已具备；后续环节必须真实完成，不能提前点亮。
            completed[..active].fill(true);
            if active + 1 < completed.len() {
                completed[active + 1..].fill(false);
            }
        }
        completed
    }

    pub fn new(
        cc: &eframe::CreationContext<'_>,
        cfg: Config,
        startup_notes: Vec<(String, bool)>,
    ) -> Self {
        setup_fonts(&cc.egui_ctx);
        let pal = Palette::of(cfg.theme);
        apply_style(&cc.egui_ctx, pal);
        let (cmd_tx, ev_rx, cancel) = agent::spawn(cfg.clone());
        let first_run = cfg.llm.api_key.trim().is_empty() && cfg.llm.provider == Provider::OpenAi;
        // 启动即加载上次获取的模型列表缓存（按接口地址匹配，换接口自动失效）
        let cached_models = crate::config::Config::load_model_cache(&cfg.llm.base_url);
        let mut app = Self {
            draft: cfg.clone(),
            cfg,
            view: if first_run {
                View::Settings
            } else {
                View::Chat
            },
            input: String::new(),
            bubbles: Vec::new(),
            cmd_tx,
            ev_rx,
            cancel,
            busy: false,
            pending: Vec::new(),
            queue_paused: false,
            preview_next: None,
            preview_state: None,
            stage: "待开始".into(),
            stage_notes: Vec::new(),
            live_log: String::new(),
            turn_tools: 0,
            turn_failures: 0,
            last_event_at: None,
            collapsed: false,
            about_open: false,
            notice: None,
            notice_queue: Vec::new(),
            test_rx: None,
            startup_notes,
            config_recovery_confirm: false,
            #[cfg(windows)]
            admin_shell: Default::default(),
            pal,
            tool_groups_open: Vec::new(),
            process_closed: Vec::new(),
            plan: Vec::new(),
            experience_dialog: None,
            experience_generating: None,
            logo: crate::media::logo_texture(&cc.egui_ctx),
            user_icon: crate::media::user_texture(&cc.egui_ctx),
            ext_tab: ExtTab::Skills,
            key_visible: false,
            prev_ctrl_v: false,
            expanded_size: Vec2::new(WIN_W, WIN_H),
            focus_input: !first_run,
            scroll_to_latest: true,
            turn_started: None,
            last_timing: None,
            stopping: false,
            completed_stages: [false; 4],
            case_dir: None,
            output_viewer: crate::markdown::Viewer::default(),
            result_files: Vec::new(),
            jobs: Vec::new(),
            jobs_unreadable: 0,
            jobs_refreshed: None,
            jobs_refresh_count: 0,
            jobs_error: None,
            jobs_expanded: None,
            evidence: None,
            jobs_rx: None,
            kb_docs_rx: None,
            jobs_task: None,
            jobs_pending_stop: None,
            jobs_pending_resolve: None,
            jobs_resolve_reason: String::new(),
            jobs_inspect: None,
            connection_result: None,
            runtime_test_rx: None,
            runtime_test_result: None,
            models_rx: None,
            model_options: cached_models,
            attachments: Vec::new(),
            pick: None,
            skills: skill::list(),
            kb_docs: kb::list_docs_light(),
            skill_install_input: String::new(),
            skill_job: None,
            polish_job: None,
            diagnostic_rx: None,
            diagnostic_lines: Vec::new(),
            skill_delete_confirm: None,
            prev_view: View::Chat,
            history: Vec::new(),
            history_archived: false,
            history_delete_confirm: None,
            history_job: None,
            history_error: None,
            history_open: None,
            history_msgs: Vec::new(),
            usage: (0, 0, 0, 0),
        };
        // 非首次启动时恢复最近一个案例，避免重启回到空白首页
        if !first_run {
            app.restore_last_case();
        }
        app.restore_experience_prompts();
        app
    }

    // -----------------------------------------------------------------------
    // 事件处理
    // -----------------------------------------------------------------------
    fn pump(&mut self) {
        loop {
            match self.ev_rx.try_recv() {
                Ok(ev) => self.on_event(ev),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    if self.busy {
                        self.busy = false;
                        self.queue_paused = true;
                        self.stopping = false;
                        self.bubbles.push(Bubble::Notice {
                            text: "执行线程已断开，请重新启动软件后重试。".into(),
                            error: true,
                        });
                    }
                    break;
                }
            }
        }
        self.poll_history_job();
        self.poll_jobs_task();
        self.poll_jobs_list();
        self.poll_kb_scan();
        self.dispatch_pending();
        if let Some(rx) = &self.test_rx {
            match rx.try_recv() {
                Ok(Ok(msg)) => {
                    self.toast(format!("连接成功：{msg}"), false);
                    self.connection_result = Some(Ok(msg));
                    self.test_rx = None;
                }
                Ok(Err(e)) => {
                    self.toast(format!("连接失败：{e}"), true);
                    self.connection_result = Some(Err(e));
                    self.test_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.test_rx = None,
            }
        }
        if let Some(rx) = &self.runtime_test_rx {
            match rx.try_recv() {
                Ok(result) => {
                    match &result {
                        Ok(message) => self.toast(format!("运行时可用：{message}"), false),
                        Err(error) => self.toast(format!("运行时不可用：{error}"), true),
                    }
                    self.runtime_test_result = Some(result);
                    self.runtime_test_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.runtime_test_rx = None,
            }
        }
        if let Some(rx) = &self.models_rx {
            match rx.try_recv() {
                Ok(Ok(models)) => {
                    let count = models.len();
                    // 只在模型名为空时自动选中首个，避免覆盖用户已确认的模型。
                    if self.draft.llm.model.trim().is_empty() {
                        self.draft.llm.model = models[0].clone();
                    }
                    // 持久化缓存（绑定当前接口地址），下次启动直接可用
                    crate::config::Config::save_model_cache(&self.cfg.llm.base_url, &models);
                    self.model_options = models;
                    self.toast(format!("已获取 {count} 个模型"), false);
                    self.models_rx = None;
                }
                Ok(Err(error)) => {
                    self.toast(format!("获取模型失败：{error}"), true);
                    self.connection_result = Some(Err(format!("获取模型列表失败：{error}")));
                    self.models_rx = None;
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.models_rx = None,
            }
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|(_, at, _)| at.elapsed() > Duration::from_secs(5))
        {
            // 当前提示播完后再接队首，保证每条提示都有完整的展示时间。
            self.notice = if self.notice_queue.is_empty() {
                None
            } else {
                let (text, error) = self.notice_queue.remove(0);
                Some((text, Instant::now(), error))
            };
        }
        for (text, error) in std::mem::take(&mut self.startup_notes) {
            // 配置漂移只是建议：仅弹窗告警，不写入会话，避免占掉欢迎页。
            // 配置读取失败属于错误，仍保留在会话中便于回看。
            if error {
                self.bubbles.push(Bubble::Notice {
                    text: text.clone(),
                    error,
                });
            }
            self.toast(text, error);
        }
    }

    fn on_event(&mut self, ev: AgentEv) {
        // 任何事件都算「有进展」，用于判断长时间无输出并提示用户仍在等待。
        self.last_event_at = Some(Instant::now());
        match ev {
            AgentEv::ExperienceReady(mut prompt) => {
                self.skills=skill::list();
                prompt.target=self.cfg.enabled_skills.iter().find(|name|self.skills.iter().any(|meta|&meta.name==*name))
                    .cloned().or_else(||self.skills.first().map(|meta|meta.name.clone())).unwrap_or_default();
                if !self.bubbles.iter().any(|bubble|matches!(bubble,Bubble::Experience(old) if old.id==prompt.id)) {
                    self.bubbles.push(Bubble::Experience(prompt));
                }
            }
            AgentEv::ExperienceDraft {source,result} => {
                self.experience_generating=None;
                if let Some(dialog)=self.experience_dialog.as_mut().filter(|dialog|dialog.source==source) {
                    dialog.generating=false;
                    match result {
                        Ok(review)=>{
                            dialog.plans=review.items.iter().map(|item|format!("{:?}|{}|{}",review.merge(item),item.title,item.scope)).collect();
                            dialog.selected=review.items.iter().map(|item|crate::experience::support(&review.evidence,item).is_ok()
                                && matches!(review.merge(item),crate::experience::Merge::Add)).collect();
                            dialog.review=Some(review);dialog.error=None;
                        }
                        Err(error)=>dialog.error=Some(error),
                    }
                }
            }
            AgentEv::Artifact(path) => self.bubbles.push(Bubble::Artifact(path)),
            AgentEv::Busy(b) => {
                if b && !self.busy {
                    // 新一轮开始：清空上一轮的环节状态与进度计数
                    self.stage_notes.clear();
                    self.live_log.clear();
                    self.turn_tools = 0;
                    self.turn_failures = 0;
                    self.turn_started = Some(Instant::now());
                    self.last_timing = None;
                }
                if !b {
                    self.stopping = false;
                }
                self.busy = b
            }
            AgentEv::TurnFinished {
                failed,
                interrupted,
            } => {
                // 上一轮失败不再自动暂停队列：CFD 长流程末尾工具失败/策略拒绝很常见，
                // 一失败就暂停会让队列里的后续消息永远不发送。这里只提示，队列继续派发；
                // 用户主动停止、外部调用结果不确定（QueueHold）与案例不匹配仍保持暂停语义。
                if failed && !interrupted && !self.pending.is_empty() {
                    self.toast("上一轮有失败，队列将继续发送下一条。".into(), false);
                }
                // 本轮结束给一条可回看的摘要，避免长任务结束后只看到一长串工具记录。
                if self.turn_tools > 0 {
                    let elapsed = self
                        .turn_started
                        .map(|t| t.elapsed().as_secs())
                        .unwrap_or(0);
                    let state = if interrupted {
                        "本轮已中断"
                    } else if failed {
                        "本轮失败"
                    } else {
                        "本轮完成"
                    };
                    let detail = if self.turn_failures > 0 {
                        format!(
                            "{}：{} 步 · {} 项失败 · 用时 {}:{:02}",
                            state,
                            self.turn_tools,
                            self.turn_failures,
                            elapsed / 60,
                            elapsed % 60
                        )
                    } else {
                        format!(
                            "{}：{} 步 · 用时 {}:{:02}",
                            state,
                            self.turn_tools,
                            elapsed / 60,
                            elapsed % 60
                        )
                    };
                    // 分段耗时由 Agent 在本轮结束时先推送，用于判断慢在模型、外部软件还是重复试错。
                    let detail = match self.last_timing.as_deref() {
                        Some(timing) => format!("{detail} · {timing}"),
                        None => detail,
                    };
                    self.toast(detail, failed && !interrupted);
                }
            }
            AgentEv::QueueHold(reason) => {
                self.queue_paused = true;
                self.toast(reason, true);
            }
            AgentEv::Progress(completed) => self.completed_stages = completed,
            AgentEv::CaseDir(path) => {
                let next = if path.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(path))
                };
                if self.case_dir != next {
                    if self.case_dir.is_none() {
                        for message in &mut self.pending {
                            if message.case_dir.is_none() {
                                message.case_dir = next.clone();
                            }
                        }
                    }
                    self.case_dir = next;
                    self.result_files.clear();
                    if self.view == View::Results {
                        self.refresh_results();
                    }
                }
            }
            AgentEv::Timing { summary } => self.last_timing = Some(summary),
            AgentEv::Usage {
                input,
                output,
                cached,
                ctx_chars,
            } => self.usage = (input, output, cached, ctx_chars),
            AgentEv::AssistantStart => self.bubbles.push(Bubble::Assistant {
                text: String::new(),
                process: false,
            }),
            AgentEv::Delta(d) => match self.bubbles.last_mut() {
                Some(Bubble::Assistant { text, .. }) => text.push_str(&d),
                _ => self.bubbles.push(Bubble::Assistant {
                    text: d,
                    process: false,
                }),
            },
            AgentEv::AssistantEnd => {
                let empty = matches!(
                    self.bubbles.last(),
                    Some(Bubble::Assistant { text, .. }) if text.trim().is_empty()
                );
                if empty {
                    self.bubbles.pop();
                }
            }
            AgentEv::ToolStart {
                name,
                detail,
                purpose,
            } => {
                // update_plan 只刷新计划卡，不产生工具记录，避免过程区被计划调用刷屏
                if name == "update_plan" {
                    return;
                }
                if matches!(name.as_str(), "run_geometry" | "run_mesh") {
                    self.preview_state = None;
                }
                self.live_log.clear();
                self.turn_tools += 1;
                // 工具介入说明上一段模型文本只是过渡语，归入中间过程
                if let Some(Bubble::Assistant { process, .. }) = self.bubbles.last_mut() {
                    *process = true;
                }
                self.bubbles.push(Bubble::Tool(ToolCard {
                    name,
                    purpose,
                    detail,
                    logs: Vec::new(),
                    status: ToolStatus::Running,
                    summary: String::new(),
                    expanded: false,
                }));
            }
            AgentEv::Plan(steps) => {
                // 模型每次提交完整计划，直接覆盖旧计划，避免追加造成噪声
                self.plan = steps;
            }
            AgentEv::ToolLog(line) => {
                if let Some(path) = line.strip_prefix("[PREVIEW_STATE] ") {
                    self.preview_state = Some(PathBuf::from(path.trim()));
                }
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
                // 本轮第一次真实失败：直接展开该工具卡片并提示，不用再点「详情」找问题。
                let first_failure = !ok && !self.stopping && self.turn_failures == 0;
                for b in self.bubbles.iter_mut().rev() {
                    if let Bubble::Tool(card) = b {
                        if card.status == ToolStatus::Running && card.name == name {
                            card.status = if ok {
                                ToolStatus::Ok
                            } else if self.stopping {
                                ToolStatus::Interrupted
                            } else {
                                ToolStatus::Err
                            };
                            card.summary = summary;
                            if first_failure {
                                card.expanded = true;
                            }
                            break;
                        }
                    }
                }
                if !ok && !self.stopping {
                    self.turn_failures += 1;
                    if first_failure {
                        self.toast(
                            format!("{}失败，已展开错误详情", tool_title(&name)),
                            true,
                        );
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
                if let Err(error) = self.cfg.save() {
                    self.bubbles.push(Bubble::Notice {
                        text: format!("本轮配置已在内存更新，但持久化失败：{error:#}。请到设置页重新保存；Key 不会回退为明文保存。"),
                        error: true,
                    });
                }
            }
            // 失败不改写当前阶段：保留正在使用的环节高亮，失败由工具卡与阶段红点表达。
            AgentEv::Stage(s) if s != "已失败" => self.stage = s,
            AgentEv::Stage(_) => {}
            AgentEv::Error(e) => self.bubbles.push(Bubble::Notice {
                text: e,
                error: true,
            }),
            AgentEv::Toast(t) => self.toast(t, false),
        }
    }

    /// 模型下拉选项：接口获取结果优先；当前配置的模型始终置顶
    /// （即使接口列表里没有）；内置预设只在没有任何接口结果时兜底，
    /// 换接口后不再把上一个接口的模型或无关预置混进下拉。
    fn model_options(&self) -> Vec<String> {
        let mut options = self.model_options.clone();
        let current = self.cfg.llm.model.trim().to_string();
        if !current.is_empty() && !options.iter().any(|model| model == &current) {
            options.insert(0, current);
        }
        if options.is_empty() {
            for preset in MODEL_PRESETS {
                options.push((*preset).to_string());
            }
        }
        options
    }

    fn toast(&mut self, text: String, error: bool) {
        if self.notice.is_some() {
            self.notice_queue.push((text, error));
            if self.notice_queue.len() > 3 {
                self.notice_queue.remove(0);
            }
            return;
        }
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
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        // 只有成功入队后才清空草稿，线程断开时仍能复制或重发。
        if self.send_text(text, self.attachments.clone()) {
            self.attachments.clear();
            self.input.clear();
            self.focus_input = true;
        }
    }

    /// 示例只填入草稿，已有内容保留；必须由用户再执行发送。
    fn insert_example(&mut self, text: String) {
        if !self.input.trim().is_empty() {
            self.input.push('\n');
        }
        self.input.push_str(&text);
        self.focus_input = true;
    }

    /// 发送消息；附件按图片/文件拆分后交给 Agent
    fn send_text(&mut self, text: String, files: Vec<PathBuf>) -> bool {
        if text.trim().is_empty() && files.is_empty() {
            return false;
        }
        if self.busy || self.history_job.is_some() || !self.pending.is_empty() {
            return self.enqueue(text, files);
        }
        self.queue_paused = false;
        self.dispatch_text(text, files, self.preview_next)
    }

    /// 单轮发送入口只供空闲执行器使用；附件和气泡在真正派发时建立。
    fn dispatch_text(&mut self, text: String, files: Vec<PathBuf>, preview: Option<bool>) -> bool {
        if self.busy || self.history_job.is_some() {
            return false;
        }
        // 气泡内保存原始路径，附件卡片据此渲染文件名、大小并可点击打开。
        let bubble_files = files.clone();
        let (images, docs): (Vec<PathBuf>, Vec<PathBuf>) =
            files.into_iter().partition(|p| crate::media::is_image(p));
        self.cancel.store(false, Ordering::SeqCst);
        if self
            .cmd_tx
            .send(AgentCmd::User {
                preview,
                text: text.clone(),
                images,
                files: docs,
            })
            .is_err()
        {
            self.toast(
                "发送失败：执行线程已断开，草稿已保留。请重新启动软件。".into(),
                true,
            );
            return false;
        }
        self.bubbles.push(Bubble::User { text, files: bubble_files });
        // 同一帧锁定发送，防止快速连点把请求重复排队。
        self.busy = true;
        self.stopping = false;
        self.turn_started = Some(Instant::now());
        self.last_timing = None;
        self.stage_notes.clear();
        self.live_log.clear();
        self.turn_tools = 0;
        self.turn_failures = 0;
        // 新一轮开始：上一轮的计划已无效，清空避免误导
        self.plan.clear();
        self.last_event_at = Some(Instant::now());
        self.scroll_to_latest = true;
        true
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
        if !self.busy || self.stopping {
            return;
        }
        self.stopping = true;
        self.queue_paused = true;
        self.cancel.store(true, Ordering::SeqCst);
        self.toast("正在停止，待发送消息将保留并暂停…".into(), false);
    }

    fn set_collapsed(&mut self, ctx: &egui::Context, collapsed: bool) {
        if collapsed == self.collapsed {
            return;
        }
        if collapsed {
            // 最大化状态下 InnerSize 不生效，先还原窗口再切折叠；
            // 同时保留最大化前记录的展开尺寸，避免折叠后丢失原窗口大小。
            let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
            if maximized {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
            } else {
                self.expanded_size = ctx.input(|i| i.screen_rect().size());
            }
        }
        self.collapsed = collapsed;
        let size = if collapsed {
            Vec2::new(COLLAPSED_W, COLLAPSED_H)
        } else {
            self.expanded_size
        };
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(if collapsed {
            Vec2::new(COLLAPSED_W, COLLAPSED_H)
        } else {
            Vec2::new(MIN_WIN_W, MIN_WIN_H)
        }));
        ctx.send_viewport_cmd(egui::ViewportCommand::Resizable(!collapsed));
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
    // 文件 / 目录选择：对话框在后台线程，选择期间悬浮窗保持可拖动
    // -----------------------------------------------------------------------
    /// 发起一次系统选择框；已有对话框未结束时忽略重复点击。
    fn start_pick(&mut self, ctx: &egui::Context, target: picker::Target) {
        if self.pick.is_some() {
            return;
        }
        self.pick = Some(picker::start(target));
        // 对话框自身不是置顶窗口：先把浮窗降为普通层，避免挡住对话框，结束再恢复
        if self.cfg.always_on_top {
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::Normal,
            ));
        }
        ctx.request_repaint();
    }

    /// 每帧轮询选择结果；未结束时保持低频重绘，保证拖动与按钮状态及时更新。
    fn poll_pick(&mut self, ctx: &egui::Context) {
        let Some(target) = self.pick.as_ref().map(|p| p.target()) else {
            return;
        };
        match self.pick.as_ref().and_then(|p| p.poll()) {
            Some(picked) => {
                self.pick = None;
                self.apply_pick(target, picked);
                self.apply_on_top(ctx);
                ctx.request_repaint();
            }
            None => ctx.request_repaint_after(std::time::Duration::from_millis(120)),
        }
    }

    /// 选择结果回填：聊天附件追加，设置页写入对应路径并触发自动关联。
    fn apply_pick(&mut self, target: picker::Target, picked: Option<Vec<PathBuf>>) {
        let Some(paths) = picked else {
            return;
        };
        if target == picker::Target::AttachFiles {
            self.attachments.extend(paths);
            return;
        }
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        let path = path.to_string_lossy().into_owned();
        match target {
            // 附件已在上面单独处理
            picker::Target::AttachFiles => {}
            picker::Target::GeometryExe => {
                self.draft.geometry.exe = path;
                self.link_geometry();
            }
            picker::Target::GeometryGui => self.draft.geometry.gui_exe = path,
            picker::Target::MeshExe => {
                self.draft.mesh.exe = path;
                self.link_mesh();
            }
            picker::Target::MeshGuiPython => self.draft.mesh.gui_python = path,
            picker::Target::GeometryCheck => self.draft.geometry.check_exe = path,
            picker::Target::MeshCheck => self.draft.mesh.check_exe = path,
            picker::Target::QfluxCheck => self.draft.qflux.check_exe = path,
            picker::Target::QfluxRoot => {
                self.draft.qflux.root = path;
                self.link_qflux();
            }
            picker::Target::Workspace => self.draft.workspace = path,
        }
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
            None => self.toast("未在该路径找到 Gmsh（gmsh.exe），请重新选择".into(), true),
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
            self.toast(
                format!("已自动关联 QFLUX 命令：{}", names.join(" / ")),
                false,
            );
        } else {
            self.toast(
                "未在所选目录找到 QFLUX 可执行文件（uiToCore / partition / qcore / recombine）"
                    .into(),
                true,
            );
        }
    }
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

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        // 测试桩注入点：必须在 begin_pass 之前写入 RawInput，指针/滚轮状态才与真实输入一致。
        crate::harness::raw_input_hook(ctx, raw_input);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // 后台扫描/列表读取未就绪时保持重绘，否则结果要等一次输入才刷新。
        if self.jobs_rx.is_some() || self.kb_docs_rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
        crate::harness::frame_begin();
        self.sync_theme(ctx);
        self.pump();
        self.poll_pick(ctx);
        self.poll_polish(ctx);
        #[cfg(windows)]
        self.poll_admin_shell(ctx);

        let pal = self.pal;
        let frame = egui::Frame::default()
            .fill(pal.bg)
            .corner_radius(CornerRadius::same(RADIUS))
            .stroke(Stroke::new(1.0_f32, pal.stroke))
            .inner_margin(Margin::ZERO);

        let mut example: Option<String> = None;
        egui::CentralPanel::default().frame(frame).show(ctx, |ui| {
            if self.collapsed {
                self.collapsed_ui(ui, ctx);
                return;
            }
            self.title_bar(ui, ctx);
            if self.view == View::Chat {
                self.stage_bar(ui);
            }
            let (rect, _) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
            ui.painter().hline(
                rect.x_range(),
                rect.center().y,
                Stroke::new(1.0_f32, pal.stroke),
            );

            match self.view {
                View::Chat => {
                    example = self.chat_panel(ui, ctx);
                }
                View::History => {
                    egui::Frame::default()
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            self.history_ui(ui);
                        });
                }
                View::Results => {
                    if self.prev_view != View::Results {
                        self.refresh_jobs(true);
                    }
                    egui::Frame::NONE
                        .inner_margin(Margin::symmetric(16, 8))
                        .show(ui, |ui| self.results_ui(ui));
                }
                View::Settings => {
                    // 进入设置页时重新扫描：Agent 可能在运行期间部署了新技能，
                    // 只在启动时扫描会让「技能」页签长期显示为空。
                    if self.prev_view != View::Settings {
                        self.skills = skill::list();
                        // 知识库扫描与 PDF 预热放到后台线程，不阻塞界面。
                        self.start_kb_scan();
                        // 打开设置页时自动关联本机工具，已识别的路径直接只读展示
                        crate::adapters::autodetect_config(&mut self.draft);
                    }
                    egui::Frame::default()
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            self.settings_ui(ui, ctx);
                        });
                }
            }
        });

        if let Some(text) = example {
            self.insert_example(text);
            ctx.request_repaint();
        }

        // 最大化时窗口尺寸由系统管理，BeginResize 会被忽略，直接隐藏手柄；
        // 还原后手柄重新可用。
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if !self.collapsed && !maximized {
            self.resize_grip(ctx);
        }

        self.history_delete_dialog(ctx);
        self.stop_confirm_dialog(ctx);
        self.resolve_confirm_dialog(ctx);
        self.experience_review_dialog(ctx);
        self.about_dialog(ctx);
        self.notice_overlay(ctx);
        if !self.collapsed {
            self.output_viewer.show_preview(
                ctx,
                &crate::markdown::MdStyle {
                    text: pal.text,
                    muted: pal.muted,
                    accent: pal.accent,
                    code_bg: pal.input_bg,
                    stroke: pal.stroke,
                    size: 14.0,
                },
            );
        }

        // mpsc 事件不会主动唤醒 egui：空闲时也定期拉取，首次发送与后台通知不再等鼠标移动。
        ctx.request_repaint_after(Duration::from_millis(UI_POLL_MS));

        self.prev_view = self.view;
        let view = match self.view {
            View::Chat => "chat",
            View::History => "history",
            View::Results => "results",
            View::Settings => "settings",
        };
        crate::harness::frame_end(ctx, view, true, self.busy, self.collapsed);
    }
}
