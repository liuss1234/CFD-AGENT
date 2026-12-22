//! Agent 主循环（运行在独立线程）
//!
//! UI 线程通过 mpsc 发送用户消息，Agent 线程完成「LLM → 工具调用 → LLM」多轮循环，
//! 并把流式文本、工具进度、阶段变化回传 UI。

mod context;
mod host;
pub(crate) use host::pid_alive;
mod gui_job;
#[cfg(all(test, windows))]
mod pipe_live;
mod recovery;
mod tools_ui;
mod turn;

use crate::config::Config;
use crate::experience;
use crate::llm::{self, Msg};
use crate::mcp::McpRegistry;
use crate::prompt;
use crate::store;
use crate::tools::{self, ToolCtx, ToolEv};
use crate::workflow::{Stage, StepRecord, StepStatus, Workflow};
use context::*;
use host::*;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use tools_ui::*;

/// QFLUX 控制类 MCP 工具的单次调用超时（秒）。
/// 求解排队或 GUI 长时间计算时可能长时间无响应，默认一分钟会误报失败；
/// 普通 MCP 工具仍使用 mcp.rs 内的默认一分钟。
const QFLUX_TOOL_TIMEOUT_SECS: u64 = 300;

/// 首次探测宿主时的快速失败预算（秒）。
///
/// 还没有任何已绑定宿主时，只等 20 秒，避免真没装 QFLUX 时把整轮拖死；
/// 一旦本轮已绑定过宿主，超时按「GUI 正在导入/保存/计算」处理并继续等待，
/// 不再用这个短预算误判离线（见 [`HOST_CONFIRM_WAIT_SECS`]）。
const HOST_STATUS_WAIT_SECS: u64 = 20;

/// 已发现宿主后的控制确认预算（秒）。
///
/// 导入大模型、保存工程会占满 GUI 消息循环，侧车在此期间可能查不到宿主；
/// 这类「忙」不是离线，给足 10 分钟再判定失败。
const HOST_CONFIRM_WAIT_SECS: u64 = 600;

/// 发送给 Agent 的命令
pub enum AgentCmd {
    /// 只读当前生效配置和已注册工具，不重连、不启动宿主。
    Diagnose(Sender<Vec<String>>),
    /// 用户明确点击整理后才请求模型生成草稿；不执行其中任何工具调用。
    DraftExperience { source: PathBuf, skill: String },
    /// 用户消息：文本 + 图片（截图）路径 + 其它附件路径
    User {
        text: String,
        /// 本轮可临时覆盖几何/网格窗口设置，不写入全局配置。
        preview: Option<bool>,
        images: Vec<PathBuf>,
        files: Vec<PathBuf>,
    },
    /// 设置面板保存的新配置
    Config(Config),
    /// 载入历史案例并继续对话（案例目录 + session.jsonl 路径）
    Resume { case_dir: String, session: String },
    /// 案例归档/删除后退出对应会话，避免后续消息重新建立已移除目录。
    ManageHistory {
        target: crate::case_history::Target,
        action: crate::case_history::Action,
        reply: Sender<crate::case_history::Reply>,
    },
}

/// Agent 回传 UI 的事件
#[derive(Clone, Debug)]
pub enum AgentEv {
    ExperienceReady(experience::TaskPrompt),
    ExperienceDraft {
        source: PathBuf,
        result: Result<experience::Review, String>,
    },
    Busy(bool),
    /// 轮次终态用于决定队列是否自动继续；中断不会把半成品标记完成。
    TurnFinished {
        failed: bool,
        interrupted: bool,
    },
    /// 外部调用取消结果不确定时暂停队列，防止与仍在运行的外部任务重叠。
    QueueHold(String),
    /// 真实工作流验收结果，界面不可仅凭阶段先后推断完成。
    Progress([bool; 4]),
    CaseDir(String),
    Artifact(PathBuf),
    /// 新的助手消息开始
    AssistantStart,
    /// 流式文本增量
    Delta(String),
    /// 助手消息结束
    AssistantEnd,
    /// 本轮分段耗时摘要（模型等待/生成、工具、宿主、产物校验）
    Timing {
        summary: String,
    },
    /// 会话累计用量：未缓存输入 / 输出 / 缓存命中 / 当前上下文字符数
    Usage {
        input: u64,
        output: u64,
        cached: u64,
        ctx_chars: usize,
    },
    /// 工具开始执行
    ToolStart {
        name: String,
        detail: String,
        /// 本次调用的目的（一句话），用于让用户判断是否走偏
        purpose: String,
    },
    /// 执行计划更新（由 update_plan 工具触发）
    Plan(Vec<PlanStep>),
    /// 工具输出行
    ToolLog(String),
    /// 工具结束
    ToolEnd {
        name: String,
        ok: bool,
        summary: String,
    },
    /// 配置被工具修改
    Config(Config),
    /// 工作流阶段变化
    Stage(String),
    Error(String),
    Toast(String),
}

/// 计划步骤状态（由模型通过 update_plan 更新）
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlanStatus {
    Pending,
    Active,
    Done,
    Failed,
}

/// 面向用户的执行计划步骤
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlanStep {
    pub title: String,
    pub status: PlanStatus,
}

/// 启动 Agent 线程，返回命令通道、事件通道与停止标志
pub fn spawn(cfg: Config) -> (Sender<AgentCmd>, Receiver<AgentEv>, Arc<AtomicBool>) {
    let (cmd_tx, cmd_rx) = channel();
    let (ev_tx, ev_rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_ret = Arc::clone(&cancel);

    std::thread::spawn(move || {
        // MCP 启动可能较慢，放在 Agent 线程里避免卡住界面
        let (mcp, notes) = McpRegistry::new(&cfg.mcp_servers);
        for note in notes {
            let _ = ev_tx.send(AgentEv::Toast(note));
        }
        // 宿主入口 / MCP 组件版本自检：连接成功不代表能跑通流程，提前把缺口说清楚，
        // 避免用户以为「软件装好了却什么都不能做」。
        for note in qflux_env_notes(&cfg, &mcp) {
            let _ = ev_tx.send(AgentEv::Toast(note));
        }
        let mut agent = Agent {
            cfg,
            wf: Workflow::default(),
            history: Vec::new(),
            cancel,
            ev: ev_tx,
            cmd_rx,
            mcp,
            host_tried: false,
            rebind_retried: false,
            bound_gui_host: None,
            rebind_note: None,
            usage_in: 0,
            usage_out: 0,
            usage_cached: 0,
            turn_seq: 0,
        };
        agent.reset_history();
        agent.run();
    });

    (cmd_tx, ev_rx, cancel_ret)
}

struct Agent {
    cfg: Config,
    wf: Workflow,
    history: Vec<Msg>,
    cancel: Arc<AtomicBool>,
    ev: Sender<AgentEv>,
    cmd_rx: Receiver<AgentCmd>,
    /// 外部 MCP 工具注册表
    mcp: McpRegistry,
    /// 会话累计用量（token）
    usage_in: u64,
    usage_out: u64,
    usage_cached: u64,
    /// 本轮是否已尝试自动拉起 QFLUX 宿主（每轮只试一次，避免重复开进程）
    host_tried: bool,
    /// 本轮唯一宿主被关闭后，是否已额外拉起过一次；用于避免同一轮反复开进程
    rebind_retried: bool,
    /// 会话内固定的 GUI 目标；宿主消失时不自动跳到另一个窗口。
    bound_gui_host: Option<String>,
    /// 唯一宿主离线后由程序自动拉起并改绑时，写入一次性说明交给模型，
    /// 避免模型把「程序拉起的新窗口」误判成「用户的其他窗口」而中断。
    rebind_note: Option<String>,
    /// 会话内轮次序号，用于耗时账本对齐
    turn_seq: u64,
}

impl Agent {
    /// 只发布已通过产物/求解校验的环节完成状态。
    fn publish_progress(&self) {
        let _ = self.ev.send(AgentEv::CaseDir(self.wf.case_dir.clone()));
        let _ = self.ev.send(AgentEv::Progress([
            self.wf.geometry_done,
            self.wf.mesh_done,
            self.wf.solve_done,
            self.wf.post_done,
        ]));
    }

    fn run(&mut self) {
        while let Ok(cmd) = self.cmd_rx.recv() {
            match cmd {
                AgentCmd::Diagnose(reply) => {
                    let cfg = self.cfg.clone();
                    let names = self.mcp.defs().into_iter().map(|tool| tool.name).collect();
                    std::thread::spawn(move || {
                        let _ = reply.send(crate::diagnostics::report(&cfg, names));
                    });
                }
                AgentCmd::DraftExperience { source, skill } => {
                    let _ = self.ev.send(AgentEv::Busy(true));
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        experience::draft(&self.cfg, &source, &skill, &self.cancel)
                    }))
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("整理线程发生异常，Skill 未修改")))
                    .map_err(|error| format!("{error:#}"));
                    let _ = self.ev.send(AgentEv::ExperienceDraft { source, result });
                    self.cancel.store(false, Ordering::SeqCst);
                    let _ = self.ev.send(AgentEv::Busy(false));
                }
                AgentCmd::User {
                    text,
                    preview,
                    images,
                    files,
                } => {
                    if text.trim().is_empty() && images.is_empty() && files.is_empty() {
                        continue;
                    }
                    self.host_tried = false;
                    self.rebind_retried = false;
                    // 整轮兜底：工具或渲染逻辑 panic 时也要把 Busy 状态复位，避免 UI 假死
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        self.turn(&text, &images, &files, preview)
                    }));
                    if result.is_err() {
                        let _ = self.ev.send(AgentEv::Error(
                            "本轮执行发生内部错误，已中止；输入已保留，可直接重发".into(),
                        ));
                        let _ = self.ev.send(AgentEv::AssistantEnd);
                        let _ = self.ev.send(AgentEv::TurnFinished {
                            failed: true,
                            interrupted: false,
                        });
                        let _ = self.ev.send(AgentEv::Busy(false));
                        // 维持 user/assistant 交替，否则下一轮请求会被服务端拒绝
                        if self
                            .history
                            .last()
                            .map(|m| m.role == "user")
                            .unwrap_or(false)
                        {
                            self.history.push(Msg::assistant("（本轮因内部错误中止）"));
                        }
                    }
                }
                AgentCmd::Resume { case_dir, session } => {
                    self.resume(case_dir, session);
                }
                AgentCmd::ManageHistory {
                    target,
                    action,
                    reply,
                } => {
                    let active = crate::case_history::same_case(
                        Path::new(&self.wf.case_dir),
                        &target.item.dir,
                    );
                    // 与 Resume/User/Config 串行处理，不能让未处理的恢复请求在删除后重建目录。
                    let mut detached = active && action == crate::case_history::Action::Delete;
                    if detached {
                        self.wf = Workflow::default();
                        self.reset_history();
                    }
                    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        crate::case_history::apply(&target, action)
                    }));
                    let result = match outcome {
                        Ok(result) => result.map_err(|error| format!("{error:#}")),
                        Err(_) => Err("案例管理发生内部错误；未确认删除完成，请检查目录。".into()),
                    };
                    if active && action == crate::case_history::Action::Archive && result.is_ok() {
                        self.wf = Workflow::default();
                        self.reset_history();
                        detached = true;
                    }
                    if detached {
                        self.publish_progress();
                        let _ = self.ev.send(AgentEv::Stage(self.wf.stage.label().into()));
                    }
                    let _ = reply.send(crate::case_history::Reply { result, detached });
                }
                AgentCmd::Config(cfg) => {
                    if self.cfg.qflux.live_gui != cfg.qflux.live_gui
                        || self.cfg.qflux.root != cfg.qflux.root
                    {
                        self.bound_gui_host = None;
                    }
                    self.cfg = cfg;
                    if !self.wf.case_dir.is_empty() && crate::reuse::flags(&self.wf).contains(&true)
                    {
                        let root = PathBuf::from(&self.wf.case_dir);
                        crate::reuse::restore(&self.cfg, &root, &mut self.wf);
                        self.persist_case_state();
                        self.publish_progress();
                    }
                    // 配置变更后重建 MCP 连接（启用的服务器可能变化）
                    let (mcp, notes) = McpRegistry::new(&self.cfg.mcp_servers);
                    self.mcp = mcp;
                    for n in notes {
                        let _ = self.ev.send(AgentEv::Toast(n));
                    }
                    self.refresh_system();
                }
            }
        }
    }

    fn reset_history(&mut self) {
        self.history.clear();
        self.history.push(Msg::system(prompt::stable(&self.cfg)));
    }

    /// 只重建稳定段系统消息；阶段/进度等动态信息随用户消息发送，
    /// 保证系统消息在多轮之间字节一致，模型端前缀缓存才能命中。
    fn refresh_system(&mut self) {
        let sys = Msg::system(prompt::stable(&self.cfg));
        if self.history.is_empty() {
            self.history.push(sys);
        } else {
            self.history[0] = sys;
        }
    }

    /// 非原生 GUI 启动路径必须已有可验收的核心 CASE。
    /// 没有 03_project 的外部工程不在门禁范围内，避免误伤手工打开的 GUI 工程。
    fn gui_solve_gate(&self, code: &str) -> Option<String> {
        if !gui_launches_solver(code) {
            return None;
        }
        let case = self.wf.case_dir.trim();
        if case.is_empty() {
            return Some("求解准入未通过：尚未创建案例目录，请先完成几何、网格与前处理。".into());
        }
        let project = Path::new(case).join(crate::tools::DIR_PROJECT);
        if !project.is_dir() {
            return None;
        }
        let dir = match crate::run_store::active(&project) {
            Ok(dir) => dir,
            Err(error) => {
                return Some(format!(
                    "求解准入未通过：{error:#}。请先完成并验收前处理，再启动 GUI 求解。"
                ))
            }
        };
        let core_case = dir.join(crate::adapters::CORE_SUBDIR).join("case");
        if let Err(error) = crate::adapters::resolve_core_memory(&core_case) {
            return Some(format!(
                "求解准入未通过：{error:#}。当前没有可求解的核心 CASE，请先完成前处理/分区。"
            ));
        }
        None
    }
}

/// 仅接受明确在界面启动的官方指令。普通外部求解、非 UI 分支和混合调用仍走核心 CASE 检查。
fn native_gui_start(code: &str) -> bool {
    let mut calls = 0;
    for line in code.lines().map(str::trim).filter(|s| !s.starts_with('#')) {
        if !gui_launches_solver(line) {
            continue;
        }
        let statement = line.split_once('#').map_or(line, |(code, _)| code);
        let compact: String = statement.chars().filter(|c| !c.is_whitespace()).collect();
        let Some((module, params)) = compact.split_once(".ICmdStartSolver(") else {
            return false;
        };
        if module.is_empty() || !module.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            || !matches!(params, "True)" | "True,1)" | "True,2)" | "UI=True)" | "UI=True,RecalcDecision=1)" | "UI=True,RecalcDecision=2)")
        {
            return false;
        }
        calls += 1;
    }
    calls == 1
}

/// GUI 自行从已保存的工程生成核心 CASE，不能先要求上一次离线计算的 memory 文件。
/// 预检仍由调用方执行。只允许 03_project 下的明确 QFX，并在已选窗口内复核当前工程。
fn checked_gui_start(root: &Path, code: &str) -> anyhow::Result<String> {
    use anyhow::{ensure, Context};
    let (_, setup) = crate::precheck::latest_setup(root).context("缺少求解设置")?;
    let file = setup.pointer("/files/QFlux").and_then(|v| v.as_str())
        .context("请在 setup 的 files.QFlux 中填写已保存的 GUI 工程路径")?;
    let path = root.join(file);
    let project = root.join(crate::tools::DIR_PROJECT).canonicalize()?;
    let full = path.canonicalize().context("GUI 工程未保存或路径无效")?;
    ensure!(project.starts_with(root.canonicalize()?) && full.starts_with(&project)
        && full.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("qfx"))
        && is_real_qflux_project_file(&full, "project.qfx"), "GUI 工程须为当前案例 03_project 内的有效 QFX");
    ensure!(!project.join(crate::adapters::CORE_SUBDIR).exists(), "原生 GUI 工程不能与离线 core 目录混用，请使用独立案例");
    ensure!(full.parent() == Some(project.as_path())
        && crate::run_store::input_for_run(&project)?.canonicalize()? == full,
        "GUI 原生求解需要 03_project 根目录中唯一的源 QFX");
    ensure!(!project.join("active_run.json").exists(), "已有离线运行记录，请使用独立的 GUI 案例以免混用末场");
    let expected = serde_json::to_string(&full)?;
    let output_dir = serde_json::to_string(&project)?;
    let guard = format!(
        "from qfxPyApi.qxmod import runtime as _qfa_runtime\n\
         from pathlib import Path as _QfaPath\n\
         _qfa_current = _qfa_runtime.getActiveModel()\n\
         if not _qfa_current.currentCase or not _QfaPath(_qfa_current.currentCase).samefile({expected}) or not len(_qfa_current.qxZoneMng) or not _QfaPath(_qfa_current.solverSet.iteration.folder).samefile({output_dir}):\n    raise RuntimeError('当前 GUI 工程、网格或求解目录与预检不一致，请确认输出目录为 03_project，未启动求解')\n"
    );
    // 在提交处检查，避免同一段脚本先切换工程；保持脚本原有缩进。
    let mut checked = String::new();
    for line in code.lines() {
        if !line.trim_start().starts_with('#') && gui_launches_solver(line) {
            let indent = &line[..line.len() - line.trim_start().len()];
            for guard_line in guard.lines() {
                checked.push_str(indent);
                checked.push_str(guard_line);
                checked.push('\n');
            }
        }
        checked.push_str(line);
        checked.push('\n');
    }
    Ok(checked)
}

#[cfg(test)]
mod robustness_tests;
#[cfg(test)]
mod tests;
