//! Agent 主循环（运行在独立线程）
//!
//! UI 线程通过 mpsc 发送用户消息，Agent 线程完成「LLM → 工具调用 → LLM」多轮循环，
//! 并把流式文本、工具进度、阶段变化回传 UI。

use crate::config::Config;
use crate::experience;
use crate::llm::{self, Msg};
use crate::mcp::McpRegistry;
use crate::prompt;
use crate::store;
use crate::tools::{self, ToolCtx, ToolEv};
use crate::workflow::{Stage, StepRecord, StepStatus, Workflow};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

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
    /// 用户明确点击整理后才请求模型生成草稿；不执行其中任何工具调用。
    DraftExperience { source:PathBuf, skill:String },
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
    ExperienceDraft { source:PathBuf, result:Result<experience::Review,String> },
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
    Timing { summary: String },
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

/// 启动自检：宿主入口缺失或 MCP 组件版本不匹配时，给出可操作的提示。
///
/// - 旧版 `qflux-mcp` 只暴露 list/inspect/stop 与工程脚本接口，缺
///   ensure/select/run_qfx_python，助手无法自动拉起宿主或在 GUI 导入/保存工程；
/// - 部分安装包只带 `TF-QFLUX.exe`，而侧车与旧启动器按 `QFlux.exe` 探测，
///   会直接判定宿主离线。
fn qflux_env_notes(cfg: &Config, mcp: &McpRegistry) -> Vec<String> {
    let mut notes = Vec::new();
    if !mcp.has_tool("mcp__qflux-mcp__list_qflux_hosts") {
        return notes;
    }

    let missing: Vec<&str> = [
        "mcp__qflux-mcp__ensure_qflux_host",
        "mcp__qflux-mcp__select_qflux_host",
        "mcp__qflux-mcp__run_qfx_python",
    ]
    .into_iter()
    .filter(|name| !mcp.has_tool(name))
    .collect();
    if !missing.is_empty() {
        notes.push(format!(
            "QFLUX MCP 组件版本不匹配：缺少 {}。助手无法自动拉起宿主或在 GUI 中导入/保存工程，请换成与本助手配套的 qflux-mcp 后再求解。",
            missing.join("、")
        ));
    }

    let root = cfg.qflux.root.trim();
    if !root.is_empty() {
        let dir = Path::new(root);
        if dir.is_dir()
            && !dir.join("QFlux.exe").exists()
            && dir.join("TF-QFLUX.exe").exists()
        {
            notes.push(
                "安装目录只有 TF-QFLUX.exe，没有旧启动器探测的 QFlux.exe。两者功能等价（TF-QFLUX 为 TenFong 实际发布名），无需手动创建别名：侧车探测会报缺失，但助手会自动回退拉起 TF-QFLUX.exe --lc 并核验注册。"
                    .into(),
            );
        }
    }
    notes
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
                AgentCmd::DraftExperience {source,skill} => {
                    let _=self.ev.send(AgentEv::Busy(true));
                    let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||
                        experience::draft(&self.cfg,&source,&skill,&self.cancel)
                    )).unwrap_or_else(|_|Err(anyhow::anyhow!("整理线程发生异常，Skill 未修改"))).map_err(|error|format!("{error:#}"));
                    let _=self.ev.send(AgentEv::ExperienceDraft {source,result});
                    self.cancel.store(false,Ordering::SeqCst);
                    let _=self.ev.send(AgentEv::Busy(false));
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
                    let case = Path::new(&case_dir);
                    let available =
                        crate::case_history::plain_directory(&case.join(store::DIR_AGENT))
                            && case
                                .parent()
                                .and_then(|root| crate::case_history::load(root).ok())
                                .is_some_and(|catalog| {
                                    !catalog.is_archived(case)
                                        && catalog.pending_item(case).is_none()
                                });
                    if !available {
                        let _ = self.ev.send(AgentEv::Error(
                            "无法恢复：案例已移除、已归档或删除未完成，请刷新列表。".into(),
                        ));
                        self.publish_progress();
                        continue;
                    }
                    // 切到历史案例：恢复工作流状态，再把过往问答载入上下文
                    self.wf.reset(case_dir.clone());
                    store::load_state_into(&mut self.wf, Path::new(&case_dir));
                    // 复用判定：对比输入、工具版本与产物指纹；输入变化时使下游环节失效，
                    // 结论写入状态并在后续提示词 / get_state 中展示，避免模型盲目沿用旧结果。
                    let before = [
                        self.wf.geometry_done,
                        self.wf.mesh_done,
                        self.wf.solve_done,
                        self.wf.post_done,
                    ];
                    let decision = crate::reuse::decide(&self.cfg, Path::new(&case_dir), before);
                    if decision.any_invalidated() {
                        if decision.invalidate[0] {
                            self.wf.geometry_done = false;
                        }
                        if decision.invalidate[1] {
                            self.wf.mesh_done = false;
                        }
                        if decision.invalidate[2] {
                            self.wf.solve_done = false;
                        }
                        if decision.invalidate[3] {
                            self.wf.post_done = false;
                        }
                        self.wf.steps.push(StepRecord {
                            title: "案例复用判定：必须重算".into(),
                            status: StepStatus::Err,
                            note: decision.text.clone(),
                        });
                    } else if decision.level != crate::reuse::Level::Reusable {
                        self.wf.steps.push(StepRecord {
                            title: format!("案例复用判定：{}", decision.level.label()),
                            status: StepStatus::Running,
                            note: decision.text.clone(),
                        });
                    }
                    self.wf.reuse_note = Some(decision.text.clone());
                    let _ = self.ev.send(AgentEv::Toast(format!(
                        "案例复用判定：{}",
                        decision.level.label()
                    )));
                    // 恢复时将旧版本漏记的后处理阶段同步回状态文件。
                    if let Err(error) =
                        store::write_state(Path::new(&case_dir), &self.wf, None, None)
                    {
                        let _ = self
                            .ev
                            .send(AgentEv::Error(format!("恢复案例状态写入失败：{error}")));
                    }
                    self.history.clear();
                    self.history
                        .push(Msg::system(prompt::stable(&self.cfg)));
                    for m in store::load_session(Path::new(&session)) {
                        match m.role.as_str() {
                            "user" if !m.text.trim().is_empty() => {
                                self.history.push(Msg::user(m.text))
                            }
                            "assistant" if !m.text.trim().is_empty() => {
                                self.history.push(Msg::assistant(m.text))
                            }
                            _ => {}
                        }
                    }
                    normalize_roles(&mut self.history);
                    self.trim_history();
                    self.refresh_system();
                    self.publish_progress();
                    let _ = self
                        .ev
                        .send(AgentEv::Stage(self.wf.stage.label().to_string()));
                    let _ = self
                        .ev
                        .send(AgentEv::Toast("已载入历史对话，可继续提问".into()));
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
                    if self.cfg.qflux.live_gui != cfg.qflux.live_gui || self.cfg.qflux.root != cfg.qflux.root {
                        self.bound_gui_host = None;
                    }
                    self.cfg = cfg;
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
        self.history
            .push(Msg::system(prompt::stable(&self.cfg)));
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

    /// 宿主控制工具是否放行：以求解前置证据为准，而不是模型的主观判断。
    fn qflux_host_ready(&self) -> bool {
        qflux_host_allowed(&self.wf, has_qflux_project(&qflux_case_root(&self.cfg, &self.wf)))
    }

    /// 门禁放行/拒绝不经过工具执行路径，需单独把步骤与状态落盘，
    /// 保证界面、历史案例与后续恢复都能看到门禁依据。
    fn persist_case_state(&self) {
        let case = self.wf.case_dir.trim();
        if case.is_empty() {
            return;
        }
        if let Err(error) = store::write_state(Path::new(case), &self.wf, None, None) {
            let _ = self
                .ev
                .send(AgentEv::Error(format!("案例状态写入失败：{error}")));
        }
    }

    /// 控制前核验宿主；只在真实注册后放行，进程启动成功不等于监听就绪。
    #[cfg(test)]
    fn ensure_qflux_host(&mut self, tool: &str) -> anyhow::Result<()> {
        self.ensure_qflux_target(tool, None, self.cfg.qflux.live_gui)
    }

    /// 列出当前 QFLUX 宿主；gui_only 时只保留 GUI 类型。每次调用即时借用，不跨重连持有。
    fn qflux_host_list(&self, gui_only: bool) -> anyhow::Result<Vec<String>> {
        let content = self.mcp.call_status("mcp__qflux-mcp__list_qflux_hosts", "{}", &self.cancel)?;
        if gui_only { qflux_gui_host_ids(&content) } else { qflux_host_ids(&content) }
    }

    /// 宿主空闲等待：状态查询超时说明宿主正在计算（长时运算属正常现象），
    /// 按 3 秒间隔继续轮询，而不是直接判定失败。
    /// `budget = None` 表示不限时（仅由用户取消结束）；其它错误立即返回。
    fn call_status_wait(
        &self,
        full: &str,
        args_json: &str,
        budget: Option<std::time::Duration>,
    ) -> anyhow::Result<String> {
        let started = std::time::Instant::now();
        let deadline = budget.map(|b| started + b);
        let mut noted_secs: Option<u64> = None;
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                anyhow::bail!("已取消等待 QFLUX 宿主空闲");
            }
            match self.mcp.call_status(full, args_json, &self.cancel) {
                Ok(text) => return Ok(text),
                Err(error) => {
                    // 「查不到宿主」在导入/保存大文件时也会出现，属于忙而非离线；
                    // 和超时一样进入等待，避免把正在写盘的 GUI 判成已关闭。
                    if !crate::mcp::is_timeout_error(&error) && !is_busy_status_error(&error) {
                        return Err(error);
                    }
                    if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                        let secs = budget.map(|b| b.as_secs()).unwrap_or(0);
                        anyhow::bail!(
                            "等待 QFLUX 宿主空闲超过 {secs} 秒，宿主可能正在计算、导入或保存文件；\
此工具调用已结束，未判定为离线，请勿连续重试。可先查看求解日志（solver.log）确认进度，\
待当前操作完成后再继续。底层错误：{error:#}"
                        );
                    }
                    let elapsed = started.elapsed().as_secs();
                    // 首次超时即提示；之后每 30 秒刷新已等待时长
                    if noted_secs.map_or(true, |last| elapsed >= last + 30) {
                        noted_secs = Some(elapsed);
                        let _ = self.ev.send(AgentEv::ToolLog(format!(
                            "QFLUX 正在计算、导入或保存文件，等待空闲后继续…（已等待 {elapsed} 秒）"
                        )));
                    }
                    // 轮询间隔 3 秒，期间保持可取消
                    let wake = std::time::Instant::now() + std::time::Duration::from_secs(3);
                    while std::time::Instant::now() < wake {
                        if self.cancel.load(Ordering::SeqCst) {
                            anyhow::bail!("已取消等待 QFLUX 宿主空闲");
                        }
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                }
            }
        }
    }

    /// 宿主列表查询的等待版本：宿主计算期间查询会超时，改为等待空闲。
    fn qflux_host_list_wait(
        &self,
        gui_only: bool,
        budget: Option<std::time::Duration>,
    ) -> anyhow::Result<Vec<String>> {
        let content =
            self.call_status_wait("mcp__qflux-mcp__list_qflux_hosts", "{}", budget)?;
        if gui_only { qflux_gui_host_ids(&content) } else { qflux_host_ids(&content) }
    }

    /// 选择目标 GUI 宿主并确认可响应。
    ///
    /// 侧车在 GUI 导入/保存大文件时会短暂返回「未找到指定宿主 / 当前可用宿主：无」，
    /// 这属于忙而不是离线。此处按 PID 判断进程是否仍存活：存活就持续等待（可取消），
    /// 只有进程退出或无法识别 PID 且超过确认预算时才判定失败。
    fn select_host_wait(&self, target: &str) -> anyhow::Result<()> {
        let started = std::time::Instant::now();
        // 无法从宿主 ID 解析 PID 时，退回固定预算，避免无限等待。
        let fallback_deadline =
            started + std::time::Duration::from_secs(HOST_CONFIRM_WAIT_SECS);
        let pid = host_id_pid(target);
        let mut noted_secs: Option<u64> = None;
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                anyhow::bail!("已取消等待 QFLUX 宿主空闲");
            }
            let args = serde_json::json!({"host_id": target}).to_string();
            match self.mcp.call_status(
                "mcp__qflux-mcp__select_qflux_host",
                &args,
                &self.cancel,
            ) {
                Ok(_) => return Ok(()),
                Err(error) => {
                    if !crate::mcp::is_timeout_error(&error) && !is_busy_status_error(&error) {
                        return Err(error);
                    }
                    if let Some(pid) = pid {
                        if !pid_alive(pid) {
                            anyhow::bail!(
                                "QFLUX 宿主 {target}（PID {pid}）进程已退出；\
未自动切换到其他窗口，请确认目标窗口后重试。底层错误：{error:#}"
                            );
                        }
                    } else if std::time::Instant::now() >= fallback_deadline {
                        anyhow::bail!(
                            "等待 QFLUX 宿主 {target} 恢复响应超过 {} 秒，\
未判定为离线；请确认窗口是否仍在导入/保存并稍后重试。底层错误：{error:#}",
                            HOST_CONFIRM_WAIT_SECS
                        );
                    }
                    let elapsed = started.elapsed().as_secs();
                    if noted_secs.map_or(true, |last| elapsed >= last + 30) {
                        noted_secs = Some(elapsed);
                        let _ = self.ev.send(AgentEv::ToolLog(format!(
                            "QFLUX 正在导入/保存/计算，等待目标窗口恢复响应…（已等待 {elapsed} 秒）"
                        )));
                    }
                    let wake = std::time::Instant::now() + std::time::Duration::from_secs(3);
                    while std::time::Instant::now() < wake {
                        if self.cancel.load(Ordering::SeqCst) {
                            anyhow::bail!("已取消等待 QFLUX 宿主空闲");
                        }
                        std::thread::sleep(std::time::Duration::from_millis(200));
                    }
                }
            }
        }
    }

    /// 已绑定宿主暂时不在列表中时，先按 PID 判活再决定是否视为离线。
    ///
    /// 导入/保存大文件会把 GUI 消息循环占满，侧车此时可能列出 0 个宿主；
    /// 只要宿主进程仍存活，就持续轮询等待其重新注册（可取消），
    /// 避免误判离线后自动拉起第二个窗口。进程退出则返回 `Ok(None)` 交由调用方处理。
    fn wait_host_reappear(&self, target: &str, gui_only: bool) -> anyhow::Result<Option<Vec<String>>> {
        let Some(pid) = host_id_pid(target) else {
            // 宿主 ID 无法解析出 PID 时不做长时间等待，保持原有快速失败行为。
            return Ok(None);
        };
        if !pid_alive(pid) {
            return Ok(None);
        }
        let started = std::time::Instant::now();
        let deadline = started + std::time::Duration::from_secs(HOST_CONFIRM_WAIT_SECS);
        let mut noted_secs: Option<u64> = None;
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                anyhow::bail!("已取消等待 QFLUX 宿主重新注册");
            }
            // 单次查询两秒，超时或报错都按「忙」处理，继续等待。
            match self.qflux_host_list(gui_only) {
                Ok(list) if list.iter().any(|host| host == target) => return Ok(Some(list)),
                Ok(_) => {}
                Err(_) => {}
            }
            if !pid_alive(pid) {
                return Ok(None);
            }
            if std::time::Instant::now() >= deadline {
                anyhow::bail!(
                    "等待 QFLUX 宿主 {target}（PID {pid}）重新注册超过 {} 秒，\
进程仍在但未恢复响应；请确认窗口是否仍在导入/保存，稍后重试。",
                    HOST_CONFIRM_WAIT_SECS
                );
            }
            let elapsed = started.elapsed().as_secs();
            if noted_secs.map_or(true, |last| elapsed >= last + 30) {
                noted_secs = Some(elapsed);
                let _ = self.ev.send(AgentEv::ToolLog(format!(
                    "QFLUX 宿主暂时查不到（可能正在导入/保存），进程仍在，等待重新注册…（已等待 {elapsed} 秒）"
                )));
            }
            let wake = std::time::Instant::now() + std::time::Duration::from_secs(3);
            while std::time::Instant::now() < wake {
                if self.cancel.load(Ordering::SeqCst) {
                    anyhow::bail!("已取消等待 QFLUX 宿主重新注册");
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        }
    }

    /// 实时模式只接受 GUI 类型宿主，并在整个会话内固定目标。
    fn ensure_qflux_target(&mut self, tool: &str, requested: Option<&str>, gui_only: bool) -> anyhow::Result<()> {
        let list_tool = "mcp__qflux-mcp__list_qflux_hosts";
        // 已发现过宿主时，超时按「GUI 正在导入/保存/计算」处理并持续等待；
        // 首次接触（尚未绑定）仍用 20 秒探测，避免真缺宿主时长时间卡住。
        let wait = Some(std::time::Duration::from_secs(HOST_CONFIRM_WAIT_SECS));
        let probe = if self.bound_gui_host.is_some() {
            None
        } else {
            Some(std::time::Duration::from_secs(HOST_STATUS_WAIT_SECS))
        };
        // 每次控制调用重新评估；上一轮遗留的改绑说明不能带到本轮
        self.rebind_note = None;
        // 记录「唯一宿主离线→自动拉起→改绑」的旧宿主，仅用于生成一次性说明
        let mut offline_rebind: Option<String> = None;
        // 首次列出宿主；只有「工具缺失」（qflux-mcp 未连接）才触发破坏性自动恢复
        // （重连/拉起宿主）。工具存在但调用超时（如 GUI 正在计算）只等待宿主空闲，
        // 绝不重启 sidecar 或关掉正在计算的宿主。
        let missing_tool = !self.mcp.has_tool(list_tool);
        let mut hosts = match self.qflux_host_list_wait(gui_only, probe) {
            Ok(hosts) => hosts,
            Err(first_error) => {
                if !missing_tool {
                    anyhow::bail!("{first_error:#}；宿主可能正忙（如计算中），未重启宿主或拉起新窗口，请等待当前操作空闲后重试。");
                }
                if !self.cfg.qflux.auto_host {
                    anyhow::bail!("{first_error:#}；自动启动宿主已关闭，请在设置页开启后重试，或先手动启动 QFLUX 监听。");
                }
                if self.host_tried {
                    anyhow::bail!("本轮已尝试自动恢复 QFLUX MCP 与宿主，仍不可用：{first_error:#}；请检查安装根目录、许可证与监听设置。");
                }
                self.host_tried = true;
                // 1) 先重连 qflux-mcp：安装目录变更后旧路径失效是最常见的工具缺失原因
                let reconnected = self.mcp.reconnect("qflux-mcp", &self.cfg.mcp_servers);
                if let Some(count) = reconnected {
                    let _ = self.ev.send(AgentEv::ToolLog(format!("qflux-mcp 已重连（工具 {count} 个），重新核验宿主")));
                }
                // 2) 重连成功后轮询宿主注册（最多 10 秒），工具缺失时立即结束轮询
                let mut found = Vec::new();
                if reconnected.is_some() {
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
                    found = poll_hosts_until(deadline, &self.cancel, || self.qflux_host_list(gui_only));
                }
                if !found.is_empty() {
                    // 恢复成功，落入下方统一的宿主选择与绑定逻辑
                    found
                } else {
                    // 3) 工具仍缺失或宿主未注册：直接拉起宿主进程（显式配置优先，其次 QFlux.exe / TF-QFLUX.exe --lc / qfxConsole.exe ui）
                    let (exe, args) = resolve_host_command(&self.cfg.qflux.root, &self.cfg.qflux.host_exe)
                        .map_err(|error| anyhow::anyhow!("QFLUX MCP 工具不可用（{first_error:#}），且{error}"))?;
                    let _ = self.ev.send(AgentEv::ToolLog(format!(
                        "QFLUX MCP 工具不可用，尝试拉起宿主：{} {}",
                        exe.display(),
                        args.join(" ")
                    )));
                    let mut cmd = std::process::Command::new(&exe);
                    cmd.args(&args).current_dir(exe.parent().unwrap_or(Path::new(".")))
                        // 宿主是 GUI 进程，不继承 Agent 的标准流，避免其句柄拖延本进程退出
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null());
                    #[cfg(windows)] {
                        use std::os::windows::process::CommandExt;
                        cmd.creation_flags(0x0800_0000);
                    }
                    if let Err(error) = cmd.spawn() {
                        anyhow::bail!("无法启动 QFLUX 宿主：{error}（MCP 工具不可用：{first_error:#}）");
                    }
                    // 4) 重连成功的场景：工具已恢复，拉起后继续轮询宿主注册（最多 15 秒）
                    if reconnected.is_some() {
                        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
                        let found = poll_hosts_until(deadline, &self.cancel, || self.qflux_host_list(gui_only));
                        if !found.is_empty() {
                            // 恢复成功，落入下方统一的宿主选择与绑定逻辑
                            found
                        } else {
                            anyhow::bail!("已自动拉起宿主并重连 qflux-mcp，但宿主仍未注册（原错误：{first_error:#}）；请检查监听、许可证后重试。");
                        }
                    } else {
                        anyhow::bail!("已尝试自动拉起宿主，但 qflux-mcp 仍未恢复（原错误：{first_error:#}）；请检查设置页 QFLUX 安装根目录与 qflux-mcp.exe 是否可用。");
                    }
                }
            }
        };
        // 已绑定宿主但本次列表没有它：若进程仍存活，先等待其重新注册（导入/保存期间常见），
        // 不能直接当成离线走「自动拉起」，否则会误开第二个窗口。
        if hosts.is_empty() {
            // 模型显式指定目标时也要按 PID 判活，避免导入/保存期间把「暂时查不到」当成目标失效。
            let candidate = self
                .bound_gui_host
                .clone()
                .or_else(|| requested.map(str::to_string));
            if let Some(target) = candidate {
                if let Some(list) = self.wait_host_reappear(&target, gui_only)? {
                    hosts = list;
                }
            }
        }
        if gui_only {
            if let Some(id) = requested {
                if !hosts.iter().any(|host| host == id) {
                    anyhow::bail!("指定的 GUI 宿主 {id} 不可用或不是 GUI 类型；未启动其他窗口，也未切换到后台。请重新列出并选择有效目标。");
                }
            }
        }
        if gui_only && requested.is_none() {
            if let Some(bound) = self.bound_gui_host.clone() {
                if !hosts.contains(&bound) {
                    if !hosts.is_empty() {
                        // 还有其他 GUI 在场：坚持不悄悄换窗口，交给用户明确选择
                        anyhow::bail!("原绑定的 QFLUX GUI 宿主 {bound} 已离线；不会自动改到其他窗口或后台进程。请列出宿主后明确选择目标。");
                    }
                    // 唯一宿主已被关闭：先解除旧绑定，允许落入下方「0 宿主」分支自动重新拉起。
                    // 拉起后必然是新宿主，不能沿用旧 id；仅在无其他 GUI 时解除，
                    // 避免把操作切换到另一个已打开的窗口。
                    offline_rebind = Some(bound.clone());
                    self.bound_gui_host = None;
                }
            }
        }
        if hosts.is_empty() {
            if !self.cfg.qflux.auto_host {
                anyhow::bail!("QFLUX MCP 已连接，但宿主为 0；自动启动已关闭。请启动 QFLUX 监听后重试，未执行本次控制操作。");
            }
            if self.host_tried {
                // 唯一宿主在本轮早些时候被关闭（旧绑定已解除）：允许再拉起一次。
                // 否则同一轮内关闭唯一窗口后，后续控制操作会被永久挡住。
                if offline_rebind.is_some() && !self.rebind_retried {
                    self.rebind_retried = true;
                } else {
                    anyhow::bail!("本轮已尝试启动 QFLUX，仍无可控制宿主；请检查监听与许可证，未重复启动进程。");
                }
            }
            // 已有 GUI 进程但没注册为宿主：再起一个 --lc 实例会被单实例机制顶掉，
            // 实测表现为「注册后立刻退出」，随后 select 报「当前可用宿主：无」。
            // 这里直接给出可操作提示，既不制造假宿主，也不占用本轮的一次性拉起配额。
            // 例外：原绑定宿主刚离线（offline_rebind）属于正常改绑，不能被其他窗口挡住。
            let existing = if offline_rebind.is_none() {
                running_qflux_processes()
            } else {
                Vec::new()
            };
            if !existing.is_empty() {
                let list = existing
                    .iter()
                    .map(|(pid, name)| format!("{name}(PID {pid})"))
                    .collect::<Vec<_>>()
                    .join("、");
                anyhow::bail!(
                    "检测到 {} 个 QFLUX 窗口正在运行，但都未注册为本地控制宿主：{}。\
这些窗口没有以 --lc 启动，直接再拉起会被单实例机制顶掉（实测会注册后立刻退出）。\
请先关闭这些窗口再重试，本程序会用 --lc 重新拉起；本次未启动新进程，也未执行控制操作。",
                    existing.len(),
                    list
                );
            }
            self.host_tried = true;
            // 优先让 qflux-mcp 侧车自行拉起宿主（它知道 QFLUX.exe 位置与 --lc 参数）；
            // 但部分侧车版本没有 ensure_qflux_host（只提供 list/inspect/select），缺省时
            // 直接走本地回退，避免把「工具不存在」误报成「可执行文件缺失」。
            let ensure_tool = "mcp__qflux-mcp__ensure_qflux_host";
            if self.mcp.defs().iter().any(|tool| tool.name == ensure_tool) {
                let _ = self.mcp.call_long(
                    ensure_tool,
                    &serde_json::json!({"wait_timeout_sec": 20}).to_string(),
                    &self.cancel,
                );
                hosts = self.qflux_host_list(gui_only).unwrap_or_default();
            }
            if hosts.is_empty() {
                // 回退：Agent 本地直接拉起（显式配置优先，其次 QFlux.exe / TF-QFLUX.exe --lc / qfxConsole.exe ui）
                let (exe, args) = resolve_host_command(&self.cfg.qflux.root, &self.cfg.qflux.host_exe)
                    .map_err(|error| anyhow::anyhow!("QFLUX MCP 已连接，但{error}"))?;
                let _ = self.ev.send(AgentEv::ToolLog(format!("尝试启动 QFLUX 监听：{} {}", exe.display(), args.join(" "))));
                let mut cmd = std::process::Command::new(&exe);
                cmd.args(&args).current_dir(exe.parent().unwrap_or(Path::new(".")))
                    // 宿主是 GUI 进程，不继承 Agent 的标准流，避免其句柄拖延本进程退出
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null());
                #[cfg(windows)] {
                    use std::os::windows::process::CommandExt;
                    cmd.creation_flags(0x0800_0000);
                }
                let mut child = cmd.spawn().map_err(|error| anyhow::anyhow!("无法启动 QFLUX 宿主：{error}"))?;
                // 每次状态查询限时两秒，总轮询受墙钟截止时间约束。
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
                let mut exit_status = None;
                while hosts.is_empty() && std::time::Instant::now() < deadline {
                    if self.cancel.load(Ordering::SeqCst) { anyhow::bail!("已取消 QFLUX 宿主就绪检查；已启动的 GUI 请自行核对状态"); }
                    std::thread::sleep(std::time::Duration::from_millis(500));
                    if exit_status.is_none() { exit_status = child.try_wait().ok().flatten(); }
                    hosts = self.qflux_host_list(gui_only)?;
                }
                if hosts.is_empty() {
                    // 区分“入口已退出（如 qfxConsole 转调失败）”与“进程还在但没监听”，
                    // 避免把退出码 0 误报成软件异常。
                    let reason = match exit_status {
                        Some(status) => format!(
                            "拉起进程已退出（{status}），该入口可能不支持监听；请在设置页指定 TF-QFLUX.exe 等带 --lc 的 GUI 入口"
                        ),
                        None => "拉起进程仍在运行，但未注册为宿主；请检查软件版本、许可证与本地控制监听设置".to_string(),
                    };
                    anyhow::bail!("QFLUX MCP 通道正常，但启动后仍未发现监听宿主。{reason}。已拦截本次控制操作，不代表求解器计算失败。");
                }
                let _ = self.ev.send(AgentEv::ToolLog("已核验 QFLUX 宿主注册成功".into()));
            }
        }
        if gui_only {
            let target = if let Some(id) = requested {
                if !hosts.iter().any(|host| host == id) {
                    anyhow::bail!("目标 {id} 不是当前可用的 QFLUX GUI 宿主；实时模式不能选择控制台宿主。可用 GUI：{}", hosts.join("、"));
                }
                id.to_string()
            } else if let Some(bound) = &self.bound_gui_host {
                bound.clone()
            } else if hosts.len() == 1 {
                hosts[0].clone()
            } else {
                anyhow::bail!("发现多个 QFLUX GUI：{}。请先调用 select_qflux_host 指定窗口，未执行操作。", hosts.join("、"));
            };
            if self.cancel.load(Ordering::SeqCst) { anyhow::bail!("已取消 GUI 绑定检查"); }
            // 选择并确认目标宿主；GUI 导入/保存期间会短暂查不到宿主，
            // 只要对应进程仍存活就持续等待，不按离线处理。
            self.select_host_wait(&target)?;
            self.call_status_wait("mcp__qflux-mcp__get_qflux_host_info", "{}", wait)?;
            let changed = self.bound_gui_host.as_deref() != Some(target.as_str());
            self.bound_gui_host = Some(target.clone());
            if let Some(old) = offline_rebind {
                if old != target {
                    // 明确告知模型：新宿主是本程序为接续任务自动拉起的，不是用户的其他窗口
                    self.rebind_note = Some(format!(
                        "原绑定的宿主 {old} 已离线，且当时没有其他 QFLUX GUI；本程序已自动重新拉起并绑定新宿主 {target}。\
该窗口不是用户原有窗口，可直接继续操作；但它是空工程，需重新打开工程文件后继续，\
并在回复中用一句话说明原窗口已关闭及新宿主 PID。"
                    ));
                }
            }
            // 首次绑定时请求显示目标窗口；后续短调用不反复抢走用户输入焦点。
            if changed {
                if let Ok(records) = self.mcp.call_status(list_tool, "{}", &self.cancel) {
                    if let Some(pid) = qflux_host_pid(&records, &target) {
                        let shown = reveal_qflux_gui(pid);
                        let note = if shown { "已请求将目标窗口置于前台" } else { "系统未确认前台切换，请核对该 PID 对应窗口" };
                        let _ = self.ev.send(AgentEv::ToolLog(format!("目标 GUI PID={pid}：{note}")));
                    }
                }
            }
            let _ = self.ev.send(AgentEv::ToolLog(format!("执行目标：QFLUX GUI {target}；实时操作，不使用独立 pyQFlux")));
            return Ok(());
        }
        // 显式选择由调用方指定；不会把操作悄悄切到另一个已打开的工程。
        if tool.ends_with("__select_qflux_host") { return Ok(()); }
        if self.call_status_wait("mcp__qflux-mcp__get_qflux_host_info", "{}", wait).is_ok() {
            return Ok(());
        }
        if hosts.len() != 1 {
            anyhow::bail!("发现 {} 个 QFLUX 宿主，但当前会话尚未选定。请先调用 select_qflux_host 明确选择目标：{}；未执行控制操作。", hosts.len(), hosts.join("、"));
        }
        self.call_status_wait("mcp__qflux-mcp__select_qflux_host", &serde_json::json!({"host_id":hosts[0]}).to_string(), wait)?;
        self.call_status_wait("mcp__qflux-mcp__get_qflux_host_info", "{}", wait)?;
        Ok(())
    }

    /// 单轮对话：反复「模型 → 工具 → 模型」直到模型给出最终文本
    fn turn(&mut self, text: &str, images: &[PathBuf], files: &[PathBuf], preview: Option<bool>) {
        // 分段耗时账本：只记聚合耗时与计数，结束时写入 00_agent/timing.jsonl。
        let mut timer = crate::telemetry::TurnTimer::new();
        self.turn_seq += 1;
        let turn_id = self.turn_seq;
        // 最近一次上报的上下文字符数，供账本记录规模
        let mut last_ctx_chars = 0usize;
        // 发送方在入队前复位取消标记；此处不清除刚发起的停止请求。
        // 本轮会话记录：用户原话 + 工具时间线 + 最终回答，结束时落到案例目录
        let turn_ts = store::now_text();
        let turn_text = text.trim().to_string();
        if crate::progress::requested(text, &self.wf) {
            crate::progress::enter(&mut self.wf);
            let _ = self.ev.send(AgentEv::Stage(self.wf.stage.label().into()));
            self.publish_progress();
        }
        let stage_at_start = self.wf.stage;
        // 熔断键使用的「最近一次有效阶段」：命令失败会把 wf.stage 置为 Stage::Failed，
        // 若熔断键直接用它，会把不同环节的失败合并计数，成功后的清理也会对不上键。
        let mut active_stage = self.wf.stage;
        let mut session_events: Vec<serde_json::Value> = Vec::new();
        let mut experience_records=Vec::new();
        let mut final_text: Option<String> = None;
        let mut terminal_error = false;
        let mut last_tool_ok = None;
        // 本轮是否已登记宿主放行证据；只记一次，避免重复刷步骤。
        let mut host_gate_noted = false;
        let (body, uris) = self.compose_message(text, images, files);
        // 动态状态（环境/进度/最近步骤）拼在本轮用户消息前：
        // 系统消息只保留稳定内容，前缀缓存才能跨轮命中。
        let learned=experience::retrieval(&self.cfg,text);
        if !learned.is_empty(){let _=self.ev.send(AgentEv::Toast("已检索本次相关的已审阅 Skill 经验".into()));}
        let body = format!(
            "{}\n\n{}\n\n# 用户请求\n{}",
            prompt::context(&self.cfg, &self.wf),
            learned,
            body
        );
        self.history.push(Msg::user_with_images(body, uris));
        self.trim_history();
        self.refresh_system();

        let _ = self.ev.send(AgentEv::Busy(true));

        let mut rounds = 0usize;
        // 失败熔断：按「工具 + 阶段 + 错误签名」累计，达到阈值即冻结该工具，
        // 避免同名同参空转之外，模型换个参数仍反复踩同一个错误、持续消耗 token。
        // 阈值由 failure_limit 分级：宿主管理操作 2 次，其余工具 3 次。
        let mut failure_counts: HashMap<String, usize> = HashMap::new();
        // 已冻结的「工具 + 阶段」组合：本阶段内不再执行，强制换方法或交还用户。
        let mut frozen_tools: HashSet<String> = HashSet::new();
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                break;
            }
            // 每轮工具调用都会向 history 追加 assistant + tool 消息，而裁剪此前只在
            // 进入循环前执行一次，长任务因此必然撑爆上下文。trim_messages 会把落点
            // 推到非 tool 角色，不会切断 tool_call 与结果的配对。
            self.trim_history();
            // 同一批工具之间也可能推进阶段；只记录有效阶段，避免 Stage::Failed 污染熔断键。
            if self.wf.stage != Stage::Failed {
                active_stage = self.wf.stage;
            }
            // 每轮独立开一条助手气泡：UI 才能在工具介入时把该轮文本标记为「中间过程」
            let _ = self.ev.send(AgentEv::AssistantStart);
            // 宿主控制工具按阶段白名单下发：未具备求解前置证据时既不告诉模型有这些工具，
            // 也会在调用入口直接拒绝，避免会话一开始（几何建模、网格划分）就拉起 QFLUX。
            let host_ready = self.qflux_host_ready();
            let mut tools = tools::defs();
            if !host_ready {
                tools.retain(|tool| !crate::workflow_config::is_host_control_tool(&tool.name));
            }
            // 知识库总开关关闭时不下发检索工具，避免模型误调用（入口也会拒绝）
            tools::retain_enabled_kb(&mut tools, &self.cfg);
            tools.extend(
                self.mcp
                    .defs()
                    .into_iter()
                    .filter(|tool| host_ready || !crate::workflow_config::is_host_control_tool(&tool.name)),
            );
            let ev_tx = self.ev.clone();
            let mut streamed = String::new();
            timer.round();
            // 首个流式增量的时刻：用于区分「等待首字」与「实际生成」耗时
            let mut first_delta: Option<std::time::Instant> = None;
            let llm_started = std::time::Instant::now();

            let out = llm::chat_with_cancel(
                &self.cfg.llm,
                &self.history,
                &tools,
                &self.cancel,
                &mut |delta| {
                    if first_delta.is_none() {
                        first_delta = Some(std::time::Instant::now());
                    }
                    streamed.push_str(delta);
                    let _ = ev_tx.send(AgentEv::Delta(delta.to_string()));
                },
            );
            timer.llm(
                llm_started.elapsed(),
                first_delta.map(|at| at.duration_since(llm_started)),
            );

            let out = if self.cancel.load(Ordering::SeqCst) {
                Err(llm::Cancelled.into())
            } else {
                out
            };
            let out = match out {
                Ok(o) => o,
                Err(e) => {
                    if e.is::<llm::Cancelled>() {
                        let marker = "\n\n（本轮已中断，已保留进展。）";
                        let _ = self.ev.send(AgentEv::Delta(marker.into()));
                        let text = format!("{streamed}{marker}");
                        self.history.push(Msg::assistant(text.clone()));
                        final_text = Some(text);
                    } else {
                        terminal_error = true;
                        let _ = self.ev.send(AgentEv::Error(format!("{e:#}")));
                    }
                    break;
                }
            };

            // 累计用量并通报界面（服务端不返回 usage 时保持原值）
            self.usage_in += out.usage.input;
            self.usage_out += out.usage.output;
            self.usage_cached += out.usage.cached;
            let ctx_chars = self
                .history
                .iter()
                .map(|m| {
                    m.content.as_deref().map(|c| c.chars().count()).unwrap_or(0)
                        + m.tool_calls
                            .iter()
                            .map(|t| t.arguments.chars().count())
                            .sum::<usize>()
                })
                .sum();
            last_ctx_chars = ctx_chars;
            let _ = self.ev.send(AgentEv::Usage {
                input: self.usage_in,
                output: self.usage_out,
                cached: self.usage_cached,
                ctx_chars,
            });

            if out.tool_calls.is_empty() {
                let content = if out.content.trim().is_empty() {
                    streamed
                } else {
                    out.content
                };
                if content.trim().is_empty() {
                    let _ = self.ev.send(AgentEv::Error(
                        "模型没有返回内容，请重试或检查模型配置".into(),
                    ));
                } else {
                    final_text = Some(content.clone());
                    self.history.push(Msg::assistant(content));
                }
                break;
            }

            // 记录带工具调用的助手消息
            let assistant_text = if out.content.trim().is_empty() {
                None
            } else {
                Some(out.content.clone())
            };
            self.history.push(Msg::assistant_with_calls(
                assistant_text,
                out.tool_calls.clone(),
            ));

            let mut abort_from: Option<(usize, &'static str)> = None;
            let mut stuck = false;
            let mut live_failure: Option<String> = None;
            for (idx, call) in out.tool_calls.iter().enumerate() {
                if self.cancel.load(Ordering::SeqCst) {
                    abort_from = Some((idx, "用户已取消，工具未执行"));
                    let _ = self.ev.send(AgentEv::Toast("已停止执行".into()));
                    break;
                }
                // 同阶段同工具已因同一错误达到阈值：冻结该工具并拦截本次调用。
                // 阶段键用最近一次有效阶段，避免命令失败后 Stage::Failed 让冻结键错位。
                let freeze_key = format!("{}|{}", call.name, active_stage.label());
                if frozen_tools.contains(&freeze_key) {
                    let limit = failure_limit(&call.name);
                    // 被冻结的调用仍算一次工具尝试，计入耗时账本
                    timer.attempt(&call.name);
                    let _ = self.ev.send(AgentEv::ToolStart {
                        name: call.name.clone(),
                        detail: summarize_call(call),
                        purpose: call_purpose(call),
                    });
                    let content = format!(
                        "工具 {} 在「{}」阶段已因同一错误失败 {} 次，已被冻结。请先检查已有产物或换一种方法，必要时把问题交还用户，不要继续重试。",
                        call.name,
                        active_stage.label(),
                        limit
                    );
                    let _ = self.ev.send(AgentEv::ToolEnd {
                        name: call.name.clone(),
                        ok: false,
                        summary: "同阶段重复失败，已冻结".into(),
                    });
                    self.history.push(Msg::tool(call, content));
                    last_tool_ok = Some(false);
                    // 宿主管理操作被冻结后仍收紧本批：模型若改走后台 python 会绕过 GUI 约束。
                    // 普通工具只跳过自身，剩余调用继续，避免一个工具失败就作废整批计划。
                    if is_host_admin_tool(&call.name) {
                        abort_from = Some((idx + 1, "因同阶段重复失败被冻结"));
                        stuck = true;
                        break;
                    }
                    continue;
                }
                let _ = self.ev.send(AgentEv::ToolStart {
                    name: call.name.clone(),
                    detail: summarize_call(call),
                    purpose: call_purpose(call),
                });
                // 计划更新是纯界面动作：只刷新计划卡，不生成工具卡片、不进入执行与日志。
                if call.name == "update_plan" {
                    timer.attempt(&call.name);
                    match parse_plan(&call.arguments) {
                        Ok(steps) => {
                            let _ = self.ev.send(AgentEv::Plan(steps));
                            let _ = self.ev.send(AgentEv::ToolEnd {
                                name: call.name.clone(),
                                ok: true,
                                summary: "计划已更新".into(),
                            });
                            self.history
                                .push(Msg::tool(call, "计划已更新。请继续按最新计划推进。"));
                            last_tool_ok = Some(true);
                        }
                        Err(error) => {
                            let _ = self.ev.send(AgentEv::ToolEnd {
                                name: call.name.clone(),
                                ok: false,
                                summary: error.clone(),
                            });
                            self.history.push(Msg::tool(call, error));
                            last_tool_ok = Some(false);
                        }
                    }
                    continue;
                }
                // purpose 只用于界面展示，执行前剥离，避免传给普通工具或外部 MCP 服务器
                let exec_args = strip_purpose(&call.arguments);

                // 宿主控制硬门禁（代码层白名单）：必须放在 advance_tool 之前，
                // 否则这次调用会先把阶段推进到求解计算，门禁就被自己绕过了。
                if crate::workflow_config::is_host_control_tool(&call.name) && !self.qflux_host_ready() {
                    // 被门禁拒绝的调用同样计入工具尝试次数
                    timer.attempt(&call.name);
                    // 拒绝证据：把当时的阶段、网格标志与工程文件探测结果写进步骤并立即落盘。
                    let has_project = has_qflux_project(&qflux_case_root(&self.cfg, &self.wf));
                    self.wf.steps.push(StepRecord {
                        title: format!("宿主门禁拒绝：{}", call.name),
                        status: StepStatus::Err,
                        note: format!(
                            "阶段={}；网格完成={}；03_project 真实工程={}",
                            self.wf.stage.label(),
                            self.wf.mesh_done,
                            has_project
                        ),
                    });
                    self.wf
                        .record_failure(active_stage, "宿主工具未放行（未进入求解计算）");
                    self.persist_case_state();
                    let content = format!(
                        "未执行：当前尚未进入求解计算，不能调用宿主工具 {}。几何建模、网格划分阶段不拉起 QFLUX 宿主；请先完成网格并通过产物校验。若要续算或打开已有工程，把 .qfx 放入当前案例的 03_project/（或在设置中把案例目录切换为该工程所在的案例目录）后重试，不需要预先拉起 GUI。",
                        call.name
                    );
                    last_tool_ok = Some(false);
                    let _ = self.ev.send(AgentEv::ToolEnd {
                        name: call.name.clone(),
                        ok: false,
                        summary: "未进入求解计算，宿主工具已拒绝".into(),
                    });
                    self.history.push(Msg::tool(call, content));
                    // 门禁拒绝同样计入失败熔断：拒绝发生在执行与统一计数之前，
                    // 若不在这里累加，模型可在同一用户轮的多个 LLM 轮次里反复重试宿主工具。
                    let tool_stage = format!("{}|{}", call.name, active_stage.label());
                    let key = format!("{tool_stage}|{}", error_signature("宿主工具未放行"));
                    let count = failure_counts.entry(key).or_insert(0);
                    *count += 1;
                    if *count >= 2 {
                        frozen_tools.insert(tool_stage);
                    }
                    // 同批后续调用一律不执行：模型若改走后台 python 等替代路径，
                    // 就绕过了 GUI 求解约束，因此直接收紧到本批结束。
                    abort_from = Some((idx + 1, "宿主工具未放行，本批后续操作未执行"));
                    break;
                }

                // 放行证据：每个用户轮次只记录一次，避免每个宿主工具调用都刷一条步骤。
                // 记录内容是可审计的放行依据，而不是模型自述。
                if crate::workflow_config::is_host_control_tool(&call.name) && !host_gate_noted {
                    let has_project = has_qflux_project(&qflux_case_root(&self.cfg, &self.wf));
                    self.wf.steps.push(StepRecord {
                        title: format!("宿主门禁放行：{}", call.name),
                        status: StepStatus::Ok,
                        note: qflux_host_evidence(&self.wf, has_project),
                    });
                    self.persist_case_state();
                    host_gate_noted = true;
                }

                // 原生 MCP 与普通绘图脚本共用后处理阶段，不再依赖命令名恰好匹配内置 CLI。
                // 阶段推断必须使用已剥离 purpose 的参数，否则模型可在 purpose 中写 qfx/03_project
                // 等词，让本次调用先把阶段推进到求解计算，从而绕过上面的宿主门禁。
                if crate::progress::post_tool(&call.name, &exec_args) {
                    crate::progress::enter(&mut self.wf);
                    let _ = self.ev.send(AgentEv::Stage(self.wf.stage.label().into()));
                } else if crate::workflow_config::advance_tool(&mut self.wf, &call.name, &exec_args) {
                    // 现在在用哪个软件（几何/网格/求解）就把阶段条切到对应环节
                    let _ = self.ev.send(AgentEv::Stage(self.wf.stage.label().into()));
                }
                // 记录本工具归属的有效阶段；随后若执行失败，wf.stage 会变成 Stage::Failed，
                // 只有提前保存才能让失败计数与后续成功清理落在同一个阶段键上。
                if self.wf.stage != Stage::Failed {
                    active_stage = self.wf.stage;
                }
                // 产物快照属「产物校验」开销，单独计时便于判断是否因大目录变慢
                let artifact_started = std::time::Instant::now();
                let outputs_before = crate::progress::snapshot(&self.wf.case_dir);
                timer.artifact(artifact_started.elapsed());
                let mut produced_images = Vec::new();

                let ev_tx = self.ev.clone();
                let mut emit = |e: ToolEv| match e {
                    ToolEv::Log(line) => {
                        let _ = ev_tx.send(AgentEv::ToolLog(line));
                    }
                    ToolEv::Stage(s) => {
                        let _ = ev_tx.send(AgentEv::Stage(s));
                    }
                };
                // 单个工具 panic 隔离：转成错误结果继续跑，不能让整个 Agent 线程退出
                let mut live_target_failed = false;
                let tool_started = std::time::Instant::now();
                // 宿主就绪检查耗时：已包含在工具耗时内，单独累计用于拆分「慢在宿主拉起」
                let mut host_ms = 0u64;
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if call.name.starts_with("mcp__") || call.name == "qflux_execute" {
                        let native_live = call.name == "qflux_execute";
                        let mcp_name = if native_live { "mcp__qflux-mcp__run_qfx_python" } else { &call.name };
                        let mcp_args = if native_live {
                            let source = {
                                let ctx = ToolCtx { cfg:&mut self.cfg, wf:&mut self.wf, cancel:&self.cancel, emit:&mut emit };
                                tools::qflux_script_source(&call.arguments, &ctx)
                            };
                            match source {
                                Ok(code) => {
                                    // 求解准入门禁：识别求解启动特征，前置证据不足时直接拒绝，
                                    // 避免异步启动后长时间空跑且产物无法验收。
                                    if let Some(reason) = self.gui_solve_gate(&code) {
                                        return tools::ToolOut { ok: false, content: reason };
                                    }
                                    serde_json::json!({"code":code}).to_string()
                                }
                                Err(error) => return tools::ToolOut { ok:false,content:format!("实时脚本未执行：{error:#}") },
                            }
                        } else { exec_args.clone() };
                        if qflux_requires_host(mcp_name) {
                            let parsed: serde_json::Value = serde_json::from_str(&mcp_args).unwrap_or_default();
                            let requested = if mcp_name.ends_with("__select_qflux_host") { parsed.get("host_id").and_then(|v| v.as_str()) } else { None };
                            if mcp_name.ends_with("__run_qfx_python") && (native_live || self.cfg.qflux.live_gui) {
                                if let Err(error) = tools::validate_qflux_gui_code(parsed.get("code").and_then(|v| v.as_str()).unwrap_or("")) {
                                    return tools::ToolOut { ok:false,content:format!("GUI 代码未执行：{error:#}") };
                                }
                            }
                            let gui_only = native_live || self.cfg.qflux.live_gui;
                            let host_started = std::time::Instant::now();
                            let ensured = self.ensure_qflux_target(mcp_name, requested, gui_only);
                            host_ms += host_started.elapsed().as_millis() as u64;
                            if let Err(error) = ensured {
                                // 用户主动取消等待时不按实时目标失败处理，也不弹出「暂停」提示
                                if self.cancel.load(Ordering::SeqCst) {
                                    return tools::ToolOut { ok: false, content: "已取消 QFLUX 就绪检查，本次控制操作未执行。".into() };
                                }
                                live_target_failed = gui_only;
                                return tools::ToolOut { ok: false, content: format!("QFLUX 就绪检查未通过：{error:#}") };
                            }
                        }
                        // 外部 MCP 工具
                        let root = if self.wf.case_dir.trim().is_empty() {
                            PathBuf::from(&self.cfg.workspace).join("_previews")
                        } else {
                            PathBuf::from(&self.wf.case_dir)
                                .join("04_results")
                                .join("mcp-images")
                        };
                        // 控制宿主的工具给长超时；QFLUX 脚本可能包含长时求解，
                        // 超时跟随「求解超时」设置（0=不限时，仅由用户取消结束）。
                        let mcp_timeout = if mcp_name.ends_with("__run_qfx_python") {
                            self.cfg.qflux.solve_timeout_mins.saturating_mul(60)
                        } else if qflux_requires_host(mcp_name) {
                            QFLUX_TOOL_TIMEOUT_SECS
                        } else {
                            60
                        };
                        match self.mcp.call_controlled_timeout(
                            mcp_name,
                            &mcp_args,
                            Some(&root),
                            Some(&self.cancel),
                            mcp_timeout,
                        ) {
                            Ok((content, images)) => {
                                produced_images = images.clone();
                                for image in images {
                                    session_events.push(serde_json::json!({
                                        "ts": store::now_text(), "role": "assistant",
                                        "text": format!("![工具结果图片](<{}>)", image.display()),
                                    }));
                                    let _ = self.ev.send(AgentEv::Artifact(image));
                                }
                                let content = if qflux_requires_host(mcp_name) && (native_live || self.cfg.qflux.live_gui) {
                                    let mut text = format!("执行方式：实时 GUI；目标宿主：{}\n{}", self.bound_gui_host.as_deref().unwrap_or("未绑定"), content);
                                    // 自动拉起后的首次调用附上来源说明，供模型判断可继续而非询问用户
                                    if let Some(note) = self.rebind_note.take() { text = format!("{note}\n{text}"); }
                                    text
                                } else { content };
                                tools::ToolOut { ok: true, content }
                            }
                            Err(e) => {
                                if self.cancel.load(Ordering::SeqCst) {
                                    let _ = self.ev.send(AgentEv::QueueHold(
                                        "外部 MCP 操作已请求取消；请核对外部工具状态后继续队列。"
                                            .into(),
                                    ));
                                }
                                tools::ToolOut {
                                    ok: false,
                                    content: format!("MCP 调用失败：{e:#}"),
                                }
                            }
                        }
                    } else {
                        let mut execution_cfg = self.cfg.clone();
                        if let Some(visible) = preview {
                            execution_cfg.geometry.visualize = visible;
                            execution_cfg.mesh.visualize = visible;
                        }
                        let tool_cfg = if matches!(call.name.as_str(), "run_geometry" | "run_mesh")
                        {
                            &mut execution_cfg
                        } else {
                            &mut self.cfg
                        };
                        let mut ctx = ToolCtx {
                            cfg: tool_cfg,
                            wf: &mut self.wf,
                            cancel: &self.cancel,
                            emit: &mut emit,
                        };
                        tools::execute(&call.name, &exec_args, &mut ctx)
                    }
                }))
                .unwrap_or_else(|_| tools::ToolOut {
                    ok: false,
                    content: format!(
                        "工具 {} 执行时发生内部错误（panic），已隔离并按失败处理",
                        call.name
                    ),
                });
                // 工具执行耗时（含宿主等待），并拆分出宿主部分
                timer.tool(&call.name, tool_started.elapsed());
                timer.host(std::time::Duration::from_millis(host_ms));
                // 统一做控制字符清洗与 40 KB 上限，避免超长结果污染上下文
                let result = tools::ToolOut {
                    ok: result.ok,
                    content: sanitize_tool_output(&result.content),
                };
                // 失败证据：仅当工具把工作流真正置为 Failed 时，记录失败发生的有效阶段与一行摘要；
                // 普通工具报错（可重试）不冒充阶段失败。任一成功即清除旧记录。
                if result.ok {
                    self.wf.clear_failure();
                } else if self.wf.stage == Stage::Failed {
                    self.wf
                        .record_failure(active_stage, first_line(&result.content, 300));
                }
                // 失败熔断计数：同一工具在同一阶段因同一错误达到阈值即冻结该工具。
                // 成功一次即清零该工具本阶段的计数，避免早期偶发失败长期累积。
                let tool_stage = format!("{}|{}", call.name, active_stage.label());
                if result.ok {
                    failure_counts.retain(|key, _| !key.starts_with(&format!("{tool_stage}|")));
                    frozen_tools.remove(&tool_stage);
                } else {
                    let key = format!("{tool_stage}|{}", error_signature(&result.content));
                    let count = failure_counts.entry(key).or_insert(0);
                    *count += 1;
                    if *count >= failure_limit(&call.name) {
                        frozen_tools.insert(tool_stage);
                        let _ = self.ev.send(AgentEv::Toast(format!(
                            "{} 在「{}」阶段连续失败 {} 次，已暂停该工具",
                            call.name,
                            active_stage.label(),
                            *count
                        )));
                    }
                }

                last_tool_ok = Some(result.ok);
                if experience::simulation_action(&call.name,&call.arguments) {
                    experience_records.push(experience::observation(&self.cfg,experience_records.len()+1,&call.name,result.ok,&result.content));
                }
                let artifact_started = std::time::Instant::now();
                crate::progress::finish(
                    &mut self.wf,
                    &call.name,
                    &exec_args,
                    result.ok,
                    &outputs_before,
                    &produced_images,
                );
                timer.artifact(artifact_started.elapsed());
                let _ = self.ev.send(AgentEv::Stage(self.wf.stage.label().into()));
                self.publish_progress();

                let summary = first_line(&result.content, 160);
                let _ = self.ev.send(AgentEv::ToolEnd {
                    name: call.name.clone(),
                    ok: result.ok,
                    summary: summary.clone(),
                });

                // 每次工具结束即按规则回写案例状态（不调用模型）
                let case = self.wf.case_dir.trim().to_string();
                if !case.is_empty() {
                    let root = PathBuf::from(&case);
                    if root.is_dir() {
                        if let Err(e) = store::write_state(&root, &self.wf, None, None) {
                            let _ = self
                                .ev
                                .send(AgentEv::Error(format!("案例状态写入失败：{e}")));
                        }
                        // 环节推进时同步刷新 summary.md
                        if self.wf.stage != stage_at_start {
                            if let Err(e) = store::write_summary(&root, &self.wf) {
                                let _ = self
                                    .ev
                                    .send(AgentEv::Error(format!("案例摘要写入失败：{e}")));
                            }
                        }
                        session_events.push(serde_json::json!({
                            "ts": store::now_text(),
                            "role": "tool",
                            "name": call.name,
                            "ok": result.ok,
                            "summary": summary,
                        }));
                    }
                }

                if call.name == "configure" && result.ok {
                    if crate::mcp::autodetect(&mut self.cfg).is_some() {
                        self.bound_gui_host = None;
                        let (registry, notes) = McpRegistry::new(&self.cfg.mcp_servers);
                        self.mcp = registry;
                        for note in notes { let _ = self.ev.send(AgentEv::Toast(note)); }
                    }
                    self.refresh_system();
                    let _ = self.ev.send(AgentEv::Config(self.cfg.clone()));
                }
                let _ = self
                    .ev
                    .send(AgentEv::Stage(self.wf.stage.label().to_string()));
                self.publish_progress();

                self.history.push(Msg::tool(call, result.content.clone()));
                if live_target_failed {
                    live_failure = Some(result.content.clone());
                    abort_from = Some((idx + 1, "实时 GUI 尚未就绪，后续操作未执行；不回退后台"));
                    break;
                }
            }

            // 中途中断时补齐未执行工具的占位结果，保证消息序列完整
            if let Some((idx, why)) = abort_from {
                for call in &out.tool_calls[idx..] {
                    self.history.push(Msg::tool(call, why));
                }
            }

            if let Some(reason) = live_failure {
                terminal_error = true;
                let message = format!("QFLUX 实时操作已暂停，没有切换到后台。{reason}。确认目标窗口及监听后再继续。");
                self.history.push(Msg::assistant(message.clone()));
                final_text = Some(message.clone());
                let _ = self.ev.send(AgentEv::Error(message));
                break;
            }
            if stuck {
                let _ = self.ev.send(AgentEv::Toast(
                    "检测到重复调用，已暂停本轮；请调整参数或换一种做法".into(),
                ));
                break;
            }
            if self.cancel.load(Ordering::SeqCst) {
                break;
            }
            rounds += 1;
            // 不按固定轮次自动中断：只要模型还在推进就继续，由模型自己判断何时收敛或询问用户。
            // 仅保留极高的安全上限，防止模型陷入自身死循环而无限空转。
            if rounds >= 300 {
                let _ = self.ev.send(AgentEv::Toast(
                    "工具调用已达 300 轮，为避免空转先暂停；请把问题拆小或告诉我下一步".into(),
                ));
                break;
            }
        }

        if self.cancel.load(Ordering::SeqCst) && final_text.is_none() {
            let marker = "本轮操作已中断；未验收的中间产物不能作为完成结果。";
            self.history.push(Msg::assistant(marker));
            final_text = Some(marker.into());
            let _ = self.ev.send(AgentEv::AssistantStart);
            let _ = self.ev.send(AgentEv::Delta(marker.into()));
        }
        // 本轮结束：更新状态 / 摘要，并把用户原话、工具时间线、最终回答追加到会话文件
        let case = self.wf.case_dir.trim().to_string();
        if !case.is_empty() {
            let root = PathBuf::from(&case);
            if root.is_dir() {
                if let Err(e) =
                    store::write_state(&root, &self.wf, Some(&turn_text), final_text.as_deref())
                {
                    let _ = self
                        .ev
                        .send(AgentEv::Error(format!("案例状态写入失败：{e}")));
                }
                if let Err(e) = store::write_summary(&root, &self.wf) {
                    let _ = self
                        .ev
                        .send(AgentEv::Error(format!("案例摘要写入失败：{e}")));
                }
                let log_text = if turn_text.is_empty() {
                    "（图片消息）".to_string()
                } else {
                    turn_text.clone()
                };
                store::append_session(
                    &root,
                    &serde_json::json!({
                        "ts": turn_ts,
                        "role": "user",
                        "text": log_text,
                    }),
                );
                for event in &session_events {
                    store::append_session(&root, event);
                }
                if let Some(text) = &final_text {
                    store::append_session(
                        &root,
                        &serde_json::json!({
                            "ts": store::now_text(),
                            "role": "assistant",
                            "text": text,
                        }),
                    );
                }
                // 本轮耗时账本（聚合数据）与复用指纹（输入/工具/产物哈希）
                let fp_started = std::time::Instant::now();
                let snapshot = crate::reuse::snapshot(&self.cfg, &root);
                crate::reuse::save(&root, &snapshot);
                timer.artifact(fp_started.elapsed());
                let _ = timer.write(&root, turn_id, last_ctx_chars);
            }
        }
        let _ = self.ev.send(AgentEv::Timing {
            summary: timer.summary(),
        });

        // 一轮含真实仿真操作的任务结束时仅提供提示；此处不调用模型、不写 Skill。
        if !experience_records.is_empty() && !self.cancel.load(Ordering::SeqCst) {
            let root=if !case.is_empty(){PathBuf::from(&case)}else{
                Config::path().parent().unwrap_or(Path::new(".")).join("task-records")
            };
            let recorded=std::fs::create_dir_all(&root).map_err(anyhow::Error::from).and_then(|_|
                experience::record_task(&self.cfg,&root,&turn_text,experience_records,terminal_error || last_tool_ok==Some(false),false)
            );
            match recorded {
                Ok(prompt)=>{let _=self.ev.send(AgentEv::ExperienceReady(prompt));}
                Err(error)=>{let _=self.ev.send(AgentEv::Toast(format!("任务已结束，经验记录未写入：{error:#}")));}
            }
        }
        let _ = self.ev.send(AgentEv::AssistantEnd);
        let _ = self.ev.send(AgentEv::TurnFinished {
            // 仅判断本轮，避免上一轮 Failed 状态让后续普通问答永久暂停队列。
            failed: terminal_error || last_tool_ok == Some(false),
            interrupted: self.cancel.load(Ordering::SeqCst),
        });
        // 在结束事件之前复位，不能在新消息派发后清掉用户刚按下的中断。
        self.cancel.store(false, Ordering::SeqCst);
        let _ = self.ev.send(AgentEv::Busy(false));
    }

    /// 组装用户消息：图片转 Data URI；附件复制到案例交付目录并附上摘要
    fn compose_message(
        &mut self,
        text: &str,
        images: &[PathBuf],
        files: &[PathBuf],
    ) -> (String, Vec<String>) {
        let mut body = text.trim().to_string();
        let mut uris: Vec<String> = Vec::new();

        for p in images {
            match crate::media::data_uri(p) {
                Ok(u) => uris.push(u),
                Err(e) => body.push_str(&format!("\n（图片读取失败：{e:#}）")),
            }
        }
        if !uris.is_empty() {
            body.push_str(&format!(
                "\n\n[本轮附带 {} 张图片（截图/图像），请直接查看图像内容]",
                uris.len()
            ));
        }

        if files.is_empty() {
            return (body, uris);
        }

        body.push_str("\n\n# 用户附件\n");
        let case = self.wf.case_dir.trim().to_string();
        for p in files {
            let name = p
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "附件".into());
            let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);

            // 图片类附件同样作为多模态输入
            if crate::media::is_image(p) {
                match crate::media::data_uri(p) {
                    Ok(u) => {
                        uris.push(u);
                        body.push_str(&format!("- {name}：已作为图像输入\n"));
                    }
                    Err(e) => body.push_str(&format!("- {name}：图片读取失败：{e:#}\n")),
                }
                continue;
            }

            body.push_str(&format!("- {name}（{}）\n", human_size(size)));
            let mut placed: Option<PathBuf> = None;
            if !case.is_empty() {
                let root = PathBuf::from(&case);
                if root.is_dir() {
                    match tools::import_attachment(&root, p) {
                        Ok(dest) => placed = Some(dest),
                        Err(e) => body.push_str(&format!("  复制到案例目录失败：{e:#}\n")),
                    }
                }
            }
            match &placed {
                Some(dest) => {
                    let rel = dest
                        .strip_prefix(&case)
                        .map(|r| r.display().to_string())
                        .unwrap_or_else(|_| dest.display().to_string());
                    body.push_str(&format!(
                        "  已放入交付目录：{rel}（原路径：{}）\n",
                        p.display()
                    ));
                }
                None => body.push_str(&format!(
                    "  原路径：{}（尚未创建案例，创建后请让我导入到对应交付目录）\n",
                    p.display()
                )),
            }
            // 文本类附件（含 STEP/IGES 等文本几何）附上前段内容，便于模型理解
            if crate::media::is_text_like(p) && size <= 4 * 1024 * 1024 {
                if let Ok(t) = std::fs::read_to_string(p) {
                    body.push_str("  内容预览（截断）：\n```\n");
                    body.push_str(&preview(&t, 4000));
                    body.push_str("\n```\n");
                }
            }
        }
        body.push_str(
            "\n（已创建案例的附件按类型归入 01_geometry / 02_mesh / 03_project / 04_results）\n",
        );
        (body, uris)
    }

    /// 控制上下文体积：按估算 token 预算裁剪早期消息，保留摘要与最近若干条
    fn trim_history(&mut self) {
        trim_messages(&mut self.history);
    }

    /// GUI 求解准入门禁：脚本中出现求解启动特征时，要求案例已通过前处理验收。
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

/// 合并相邻同角色消息，保证恢复后的历史满足 user/assistant 交替。
///
/// 会话记录里可能连续出现多条 assistant（工具结果图片各记一条），直接回填
/// 会让部分 OpenAI 兼容服务拒绝请求。恢复路径只回填纯文本，因此这里不保留
/// tool_calls，避免出现没有对应 tool 响应的孤儿调用。
fn normalize_roles(history: &mut Vec<Msg>) {
    if history.len() < 3 {
        return;
    }
    let mut merged: Vec<Msg> = Vec::with_capacity(history.len());
    for message in history.drain(..) {
        match merged.last_mut() {
            Some(last) if last.role == message.role && message.role != "system" => {
                match (&mut last.content, message.content) {
                    (Some(text), Some(extra)) => {
                        if !text.is_empty() && !extra.is_empty() {
                            text.push_str("\n\n");
                        }
                        text.push_str(&extra);
                    }
                    (slot @ None, Some(extra)) => *slot = Some(extra),
                    _ => {}
                }
            }
            _ => merged.push(message),
        }
    }
    *history = merged;
}

/// 按 token 预算裁剪消息列表（抽成自由函数便于单测）
fn trim_messages(history: &mut Vec<Msg>) {
    if history.len() <= 1 {
        return;
    }
    // 历史图片只保留最近一条消息，其余先换成占位文字
    compact_old_images(history);
    let total: usize = history.iter().map(msg_tokens).sum();
    if total <= HISTORY_TOKEN_BUDGET && history.len() <= 60 {
        return;
    }
    // 从尾部向前累计到预算以内，且至少保留最近若干条
    let mut keep = msg_tokens(&history[0]);
    let mut start = history.len();
    while start > 1 {
        let next = start - 1;
        let t = msg_tokens(&history[next]);
        if history.len() - next > HISTORY_KEEP_MIN && keep + t > HISTORY_TOKEN_BUDGET {
            break;
        }
        keep += t;
        start = next;
    }
    // 起点不能落在 tool 结果上，否则它的 assistant tool_call 会被切掉
    while start < history.len() && history[start].role == "tool" {
        start += 1;
    }
    // 原始消息在裁剪窗口内全部是 tool，说明整段无可用文本，直接放弃压缩
    if start >= history.len() {
        return;
    }
    let digest = summarize_dropped(&history[1..start]);
    let mut new_hist = vec![history[0].clone()];
    if !digest.is_empty() {
        new_hist.push(Msg::system(format!(
            "（早前对话已压缩，摘要如下，供你保持连续性）\n{digest}"
        )));
    }
    new_hist.extend_from_slice(&history[start..]);
    *history = new_hist;
    // 窗口内较早的工具结果再压一次，避免大段日志长期占用预算
    compact_old_tool_results(history);
}

/// 历史图片只保留最近一条，其余替换为占位说明
fn compact_old_images(history: &mut [Msg]) {
    let Some(last) = history.iter().rposition(|m| !m.images.is_empty()) else {
        return;
    };
    for (i, m) in history.iter_mut().enumerate() {
        if i == last || m.images.is_empty() {
            continue;
        }
        let n = m.images.len();
        m.images.clear();
        if let Some(c) = &mut m.content {
            c.push_str(&format!("\n（此前 {n} 张图片已省略，需要时请重新发送）"));
        }
    }
}

/// 较早的工具结果只保留头尾，中段压缩并提示完整内容位置
fn compact_old_tool_results(history: &mut [Msg]) {
    let cutoff = history.len().saturating_sub(6);
    for m in history.iter_mut().take(cutoff) {
        if m.role != "tool" {
            continue;
        }
        let Some(text) = m.content.clone() else {
            continue;
        };
        if text.chars().count() <= HISTORY_TOOL_CHARS * 2 {
            continue;
        }
        let head: String = text.chars().take(HISTORY_TOOL_CHARS).collect();
        let tail: String = text
            .chars()
            .rev()
            .take(HISTORY_TOOL_CHARS / 2)
            .collect::<Vec<char>>()
            .into_iter()
            .rev()
            .collect();
        m.content = Some(format!(
            "{head}\n…（中段已压缩，完整内容见日志或结果文件）…\n{tail}"
        ));
    }
}

/// 上下文预算（估算 token）：超过后压缩早期消息
const HISTORY_TOKEN_BUDGET: usize = 40_000;
/// 至少保留的最近消息条数，避免预算过小时把整轮对话裁掉
const HISTORY_KEEP_MIN: usize = 8;
/// 历史窗口内旧工具结果保留的字符数（头 + 尾）
const HISTORY_TOOL_CHARS: usize = 1200;

/// 粗略估算 token：ASCII 约 4 字节/token，中文约 1 字/token
fn estimate_tokens(text: &str) -> usize {
    let ascii = text.bytes().filter(|b| *b < 0x80).count();
    let non_ascii = text.len() - ascii;
    ascii / 4 + non_ascii / 3 + 1
}

/// 单条消息的 token 估算；图片按 800 token/张计
fn msg_tokens(m: &Msg) -> usize {
    let content = m.content.as_deref().map(estimate_tokens).unwrap_or(0);
    let calls: usize = m
        .tool_calls
        .iter()
        .map(|c| estimate_tokens(&c.arguments))
        .sum();
    content + calls + m.images.len() * 800
}

/// 工具结果上限：超过后保留头尾、省略中段（单条约 8 KB）
const TOOL_RESULT_MAX_BYTES: usize = 8 * 1024;
/// 截断时保留的头部字节数，剩余额度分配给尾部
const TOOL_RESULT_HEAD_BYTES: usize = 5 * 1024;
/// 清洗阶段最多保留的字节数，防止超大日志撑爆内存
const TOOL_SCAN_LIMIT: usize = 256 * 1024;

/// 清洗工具输出：去掉 ANSI 转义与控制字符，并限制总字节数
fn sanitize_tool_output(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = String::new();
    let mut i = 0usize;
    let mut total = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        // ANSI CSI 序列：ESC '[' ... 终止字节
        if b == 0x1b {
            i += 1;
            if i < bytes.len() && bytes[i] == b'[' {
                i += 1;
                while i < bytes.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
            }
            continue;
        }
        // 控制字符（保留换行、制表、回车）
        if (b < 0x20 && b != b'\n' && b != b'\t' && b != b'\r') || b == 0x7f {
            i += 1;
            continue;
        }
        let step = utf8_step(b);
        let end = (i + step).min(bytes.len());
        if total + (end - i) > TOOL_SCAN_LIMIT {
            break;
        }
        out.push_str(&String::from_utf8_lossy(&bytes[i..end]));
        total += end - i;
        i = end;
    }
    // 分级截断：保留头部与尾部，中间省略；完整内容仍在日志/结果文件中
    if out.len() > TOOL_RESULT_MAX_BYTES {
        let head = floor_boundary(&out, TOOL_RESULT_HEAD_BYTES);
        let tail_from =
            floor_boundary(&out, out.len() - (TOOL_RESULT_MAX_BYTES - TOOL_RESULT_HEAD_BYTES));
        out = format!(
            "{}\n…（结果已截断：中段已省略，原始 {} 字节；完整输出见执行日志或结果文件）…\n{}",
            &out[..head],
            raw.len(),
            &out[tail_from..]
        );
    }
    out
}

/// 返回不超过 `max` 的 UTF-8 字符边界，避免切在半个汉字上
fn floor_boundary(s: &str, max: usize) -> usize {
    if max >= s.len() {
        return s.len();
    }
    let mut i = max;
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// 依据 UTF-8 首字节判断字符长度
fn utf8_step(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b >> 5 == 0b110 {
        2
    } else if b >> 4 == 0b1110 {
        3
    } else if b >> 3 == 0b11110 {
        4
    } else {
        1
    }
}

/// 压缩前把被裁掉的消息拼成确定性摘要（不额外调用模型）
fn summarize_dropped(msgs: &[Msg]) -> String {
    let mut users: Vec<String> = Vec::new();
    let mut tools: Vec<String> = Vec::new();
    let mut fails = 0usize;
    for m in msgs {
        match m.role.as_str() {
            "user" => {
                if let Some(c) = &m.content {
                    if !c.trim().is_empty() {
                        users.push(first_line(c, 60));
                    }
                }
            }
            "tool" => {
                let name = m.tool_name.clone().unwrap_or_else(|| "工具".into());
                let head = m
                    .content
                    .as_deref()
                    .map(|c| first_line(c, 40))
                    .unwrap_or_default();
                let failed =
                    head.contains("失败") || head.contains("错误") || head.contains("Error");
                if failed {
                    fails += 1;
                }
                let entry = format!("{name}：{head}");
                if !tools.contains(&entry) {
                    tools.push(entry);
                }
            }
            _ => {}
        }
    }
    let mut lines: Vec<String> = Vec::new();
    if !users.is_empty() {
        let take = users.len().saturating_sub(6);
        let tail: Vec<String> = users[take..].to_vec();
        lines.push(format!("- 用户此前的需求：{}", tail.join("；")));
    }
    if !tools.is_empty() {
        let take = tools.len().saturating_sub(10);
        let tail: Vec<String> = tools[take..].to_vec();
        lines.push(format!("- 已执行工具及结果：{}", tail.join("；")));
    }
    if fails > 0 {
        lines.push(format!("- 期间失败 {fails} 次，失败原因需在后续操作中规避"));
    }
    lines.join("\n")
}

/// 仅实际控制宿主的工具需要就绪检查；查阅 API 文档不启动 GUI。
/// 复用 workflow_config 的宿主白名单，避免两套清单在 MCP 服务改名后漂移。
fn qflux_requires_host(name: &str) -> bool {
    crate::workflow_config::is_host_control_tool(name)
}

/// 宿主控制工具的阶段白名单：满足任一条件才允许拉起/绑定 QFLUX。
/// 1) 本会话网格已完成（下一步前处理必须用 GUI）；
/// 2) 工作流已推进到前处理及之后；
/// 3) 案例目录中已存在 QFLUX 工程（续算或打开已有工程）。
///
/// 新建任务在几何建模、网格划分阶段不满足以上任何一条，宿主工具因此既不
/// 下发给模型，也会在调用入口被拒绝。
fn qflux_host_allowed(wf: &Workflow, has_project: bool) -> bool {
    wf.mesh_done
        || matches!(wf.stage, Stage::Preprocess | Stage::Partition | Stage::Solve | Stage::Post | Stage::Done)
        || has_project
}

/// 门禁放行依据：把内存标志、阶段与工程文件证据写成可审计的一句话。
fn qflux_host_evidence(wf: &Workflow, has_project: bool) -> String {
    let mut parts: Vec<String> = Vec::new();
    if wf.mesh_done {
        parts.push("本会话网格已完成".to_string());
    }
    if matches!(wf.stage, Stage::Preprocess | Stage::Partition | Stage::Solve | Stage::Post | Stage::Done) {
        parts.push(format!("阶段已进入{}", wf.stage.label()));
    }
    if has_project {
        parts.push("03_project 存在真实 .qfx/.memory 工程".to_string());
    }
    if parts.is_empty() {
        "依据：宿主放行条件成立".to_string()
    } else {
        format!("依据：{}", parts.join("；"))
    }
}

/// 案例目录（未建立案例时回退到工作目录），用于探测已有工程。
fn qflux_case_root(cfg: &Config, wf: &Workflow) -> PathBuf {
    let case = wf.case_dir.trim();
    if case.is_empty() {
        PathBuf::from(&cfg.workspace)
    } else {
        PathBuf::from(case)
    }
}

/// 工程文件必须像真实产物，不能是 write_file 写入的占位文本。
/// .qfx：本机 QFLUX 工程实际是未压缩 tar 归档，要求 ustar 头且不小于 1 KiB；
/// .memory：求解 case 二进制，要求不小于 4 KiB。
fn is_real_qflux_project_file(path: &Path, name: &str) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if name.ends_with(".qfx") {
        meta.len() >= 1024 && crate::adapters::is_tar_archive(path)
    } else if name.ends_with(".memory") {
        meta.len() >= 4096
    } else {
        false
    }
}

/// 案例目录中是否已有 QFLUX 工程：03_project 下层级不超过 4 的真实 .qfx 或 .memory。
/// 只认真实产物：.qfx 必须带 tar 头（本机 QFLUX 工程格式）且不小于 1 KiB，
/// .memory 求解 case 不小于 4 KiB；空文件或一行文本占位不视为已有工程，
/// 避免模型用 write_file 写一个空/占位 .qfx 伪造证据绕过宿主门禁。
/// 只扫描 03_project 且限制 4 层，避免大案例目录拖慢每轮工具下发。
fn has_qflux_project(root: &Path) -> bool {
    fn scan(dir: &Path, depth: u8) -> bool {
        if depth == 0 {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if scan(&path, depth - 1) {
                    return true;
                }
                continue;
            }
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let name = name.to_lowercase();
            if is_real_qflux_project_file(&path, &name) {
                return true;
            }
        }
        false
    }
    scan(&root.join("03_project"), 4)
}

/// 从真实 JSON 对象取宿主 ID；拒绝说明文本里出现 host_id 就算注册成功。
/// 按已验证的宿主 ID 查 PID，不按窗口标题猜测目标。
/// 侧车在 GUI 忙碌（导入/保存/计算占满消息循环）时会返回「查不到宿主」，
/// 这类响应属于忙，不是宿主已关闭，应和超时一样进入等待。
fn is_busy_status_error(error: &anyhow::Error) -> bool {
    let text = format!("{error:#}").to_ascii_lowercase();
    [
        "未找到指定宿主",
        "当前可用宿主",
        "没有可用宿主",
        "找不到宿主",
        "no available host",
        "host not found",
    ]
    .iter()
    .any(|key| text.contains(key))
}

/// 从宿主 ID（形如 `gui-38484`）解析出 GUI 进程 PID。
/// 侧车用进程号作为宿主 ID 的后缀；解析失败时返回 None，由调用方按未知处理。
fn host_id_pid(target: &str) -> Option<u32> {
    let (prefix, pid) = target.rsplit_once('-')?;
    // 只有 GUI 宿主（gui-进程号）能按 PID 判活；控制台等其它宿主不做推断。
    if !prefix.eq_ignore_ascii_case("gui") {
        return None;
    }
    pid.parse().ok().filter(|pid: &u32| *pid > 0)
}

/// 判断 PID 对应进程是否仍存活，仅用于区分「宿主忙」与「宿主已退出」。
/// 存活只代表进程在，不代表 GUI 响应；进程不存在才判定宿主离线。
#[cfg(windows)]
fn pid_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code) != 0;
        CloseHandle(handle);
        ok && code == STILL_ACTIVE as u32
    }
}

#[cfg(not(windows))]
fn pid_alive(pid: u32) -> bool {
    // Linux/macOS 上直接检查进程是否存在；0 号信号不发送、只做权限与存在性探测。
    std::process::Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

/// 枚举本机正在运行的 QFLUX GUI 进程（进程名, PID）。
///
/// 只读探测：用于在拉起前判断「已有窗口但没开本地控制监听」。
/// 这类窗口会占用单实例锁，再启动一个带 `--lc` 的实例会注册后立刻退出。
#[cfg(windows)]
fn running_qflux_processes() -> Vec<(u32, String)> {
    let output = std::process::Command::new("tasklist")
        .args(["/FO", "CSV", "/NH"])
        .stdin(std::process::Stdio::null())
        .output();
    let Ok(output) = output else {
        return Vec::new();
    };
    // 中文 Windows 的 tasklist 输出是 GBK，UTF-8 失败时按 GBK 再解一次。
    let text = match std::str::from_utf8(&output.stdout) {
        Ok(text) => text.to_string(),
        Err(_) => encoding_rs::GBK.decode(&output.stdout).0.to_string(),
    };
    parse_qflux_processes(&text)
}

/// 非 Windows 平台没有统一的进程枚举入口，按「未发现」处理，行为退回原逻辑。
#[cfg(not(windows))]
fn running_qflux_processes() -> Vec<(u32, String)> {
    Vec::new()
}

/// 从 `tasklist /FO CSV /NH` 输出中挑出 QFLUX GUI 进程。
///
/// 排除 `pyQFlux.exe`：它是独立脚本解释器，不占 GUI 单实例锁。
fn parse_qflux_processes(text: &str) -> Vec<(u32, String)> {
    const NAMES: [&str; 3] = ["tf-qflux.exe", "qflux.exe", "qfxconsole.exe"];
    let mut out = Vec::new();
    for line in text.lines() {
        let columns: Vec<&str> = line.split("\",\"").map(|cell| cell.trim_matches('"')).collect();
        if columns.len() < 2 {
            continue;
        }
        let name = columns[0].trim();
        if !NAMES.contains(&name.to_lowercase().as_str()) {
            continue;
        }
        if let Ok(pid) = columns[1].trim().parse::<u32>() {
            out.push((pid, name.to_string()));
        }
    }
    out
}

fn qflux_host_pid(content: &str, target: &str) -> Option<u32> {    fn find(value: &serde_json::Value, target: &str) -> Option<u32> {
        match value {
            serde_json::Value::Array(items) => items.iter().find_map(|item| find(item,target)),
            serde_json::Value::Object(object) => {
                if object.get("host_id").and_then(|v|v.as_str())==Some(target) {
                    return object.get("pid").and_then(|v|v.as_u64()).and_then(|pid|u32::try_from(pid).ok()).filter(|pid|*pid>0);
                }
                ["result","hosts","data","host"].iter().find_map(|key|object.get(*key).and_then(|value|find(value,target)))
            }
            _ => None,
        }
    }
    serde_json::Deserializer::from_str(content).into_iter::<serde_json::Value>()
        .filter_map(Result::ok).find_map(|value|find(&value,target))
}

#[cfg(windows)]
fn reveal_qflux_gui(pid: u32) -> bool {
    use windows_sys::Win32::{Foundation::{HWND,LPARAM},UI::WindowsAndMessaging::{EnumWindows,GetWindowThreadProcessId,IsWindowVisible,IsIconic,ShowWindow,SetForegroundWindow,SW_RESTORE}};
    struct Target { pid:u32, window:HWND }
    unsafe extern "system" fn visit(window:HWND,parameter:LPARAM)->i32 {
        let target = &mut *(parameter as *mut Target);
        let mut owner=0;
        GetWindowThreadProcessId(window,&mut owner);
        if owner==target.pid && IsWindowVisible(window)!=0 { target.window=window;return 0; }
        1
    }
    let mut target = Target {pid,window:std::ptr::null_mut()};
    unsafe {
        EnumWindows(Some(visit), &mut target as *mut Target as LPARAM);
        if target.window.is_null() { return false; }
        if IsIconic(target.window)!=0 { ShowWindow(target.window,SW_RESTORE); }
        SetForegroundWindow(target.window)!=0
    }
}

#[cfg(not(windows))]
fn reveal_qflux_gui(_pid:u32)->bool { false }

fn qflux_host_ids(content: &str) -> anyhow::Result<Vec<String>> {
    parse_qflux_host_ids(content, false)
}

fn qflux_gui_host_ids(content: &str) -> anyhow::Result<Vec<String>> {
    parse_qflux_host_ids(content, true)
}

fn parse_qflux_host_ids(content: &str, gui_only: bool) -> anyhow::Result<Vec<String>> {
    fn collect(value: &serde_json::Value, ids: &mut Vec<String>, gui_only: bool) {
        match value {
            serde_json::Value::Array(items) => { for item in items { collect(item, ids, gui_only); } }
            serde_json::Value::Object(object) => {
                let gui = object.get("host_type").and_then(|v| v.as_str()).is_some_and(|kind| kind.eq_ignore_ascii_case("gui"));
                if !gui_only || gui {
                    if let Some(id) = object.get("host_id").and_then(|v| v.as_str()).filter(|id| !id.trim().is_empty()) {
                        if !ids.iter().any(|existing| existing == id) { ids.push(id.to_string()); }
                    }
                }
                for key in ["result", "hosts", "data", "host"] {
                    if let Some(nested) = object.get(key) { collect(nested, ids, gui_only); }
                }
            }
            _ => {}
        }
    }
    let mut ids = Vec::new();
    for value in serde_json::Deserializer::from_str(content).into_iter::<serde_json::Value>() {
        collect(&value.map_err(|error| anyhow::anyhow!("宿主列表不是可识别的 JSON：{error}"))?, &mut ids, gui_only);
    }
    Ok(ids)
}

/// 兼容不同发布布局的宿主入口；无论哪种入口，都必须由 MCP 回读宿主注册状态。
///
/// 名称比较不区分大小写，因此 "qflux.exe" 同时覆盖 QFlux.exe / QFLUX.exe。
/// TenFong 安装包实际以 `TF-QFLUX.exe` 发布，且必须带 `--lc` 才会监听本地控制端口，
/// 实测裸启动只是普通 GUI、不会注册为宿主；不带此入口时，侧车报 GUI_NOT_FOUND 后
/// 本地兜底也找不到可执行文件，表现为“宿主拉起失败”。
fn find_host_command(root: &str) -> Option<(PathBuf, Vec<String>)> {
    resolve_host_command(root, "").ok()
}

/// 解析宿主可执行文件与启动参数。
///
/// 优先级：设置页显式指定（绝对路径或安装根下的文件名）→ 自动探测常见入口。
/// 显式配置用于覆盖厂商改名，避免再次出现“侧车找不到 QFlux.exe、兜底也找不到”的死局。
fn resolve_host_command(root: &str, configured: &str) -> anyhow::Result<(PathBuf, Vec<String>)> {
    if root.trim().is_empty() {
        anyhow::bail!("尚未配置 QFLUX 安装目录，无法定位宿主程序；请在设置页选择安装根目录");
    }
    let dir = Path::new(root.trim());
    let entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|error| anyhow::anyhow!("无法读取 QFLUX 安装目录 {}：{error}", dir.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect();

    // 1) 显式配置：绝对路径直接校验，相对项按安装根下的文件名匹配
    let configured = configured.trim();
    if !configured.is_empty() {
        let explicit = Path::new(configured);
        if explicit.is_absolute() {
            if explicit.is_file() {
                return Ok((explicit.to_path_buf(), host_args(explicit)));
            }
            anyhow::bail!(
                "设置页指定的宿主程序不存在：{}；请修正路径或留空自动探测",
                explicit.display()
            );
        }
        if let Some(path) = find_host_entry(&entries, configured) {
            return Ok((path.clone(), host_args(path)));
        }
        anyhow::bail!(
            "设置页指定的宿主程序“{configured}”不在安装目录 {} 中；请修正文件名或留空自动探测",
            dir.display()
        );
    }

    // 2) 自动探测：按优先级尝试常见入口
    for name in ["qflux.exe", "tf-qflux.exe", "qfxconsole.exe"] {
        if let Some(path) = find_host_entry(&entries, name) {
            return Ok((path.clone(), host_args(path)));
        }
    }
    anyhow::bail!(
        "安装目录 {} 中未找到宿主程序（已查找 QFlux.exe、TF-QFLUX.exe、qfxConsole.exe）；请在设置页确认安装根目录，或手动指定宿主程序",
        dir.display()
    )
}

/// 在安装目录条目中按文件名匹配（不区分大小写）
fn find_host_entry<'a>(entries: &'a [PathBuf], name: &str) -> Option<&'a PathBuf> {
    entries.iter().find(|path| {
        path.file_name()
            .is_some_and(|file| file.to_string_lossy().eq_ignore_ascii_case(name))
    })
}

/// GUI 入口参数：控制台入口用 `ui` 子命令，原生入口用 `--lc` 开启本地控制
fn host_args(path: &Path) -> Vec<String> {
    if path
        .file_name()
        .is_some_and(|file| file.to_string_lossy().eq_ignore_ascii_case("qfxconsole.exe"))
    {
        vec!["ui".into()]
    } else {
        vec!["--lc".into()]
    }
}

/// 工具调用的一行摘要（显示在消息卡片上）
/// 轮询宿主注册直到截止时刻；工具报错时提前结束，返回已发现列表。
///
/// 抽成自由函数是为了让「发现即返回 / 超时返回空 / 工具报错不空转」有单测，
/// 同时避免两处调用点各自维护一份轮询策略。
fn poll_hosts_until<F>(deadline: std::time::Instant, cancel: &AtomicBool, mut list: F) -> Vec<String>
where
    F: FnMut() -> anyhow::Result<Vec<String>>,
{
    while std::time::Instant::now() < deadline {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        match list() {
            Ok(hosts) => {
                if !hosts.is_empty() {
                    return hosts;
                }
            }
            // 工具仍未恢复，不再空转；由调用方决定是否拉起宿主。
            Err(_) => break,
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    Vec::new()
}

fn summarize_call(call: &llm::ToolCall) -> String {
    let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
    match call.name.as_str() {
        "configure" => {
            let keys: Vec<String> = args
                .as_object()
                .map(|o| o.keys().cloned().collect())
                .unwrap_or_default();
            format!("更新配置：{}", keys.join(", "))
        }
        "qflux_execute" => "在绑定的 QFLUX GUI 中执行；无后台回退".into(),
        "qflux_run" => format!(
            "阶段：{}",
            args.get("stage").and_then(|v| v.as_str()).unwrap_or("-")
        ),
        "run_geometry" | "run_mesh" => args
            .get("script")
            .or_else(|| args.get("input"))
            .and_then(|v| v.as_str())
            .unwrap_or("自动识别输入")
            .to_string(),
        "run_command" => format!(
            "{}",
            args.get("program").and_then(|v| v.as_str()).unwrap_or("-")
        ),
        "write_file" | "read_file" | "list_files" => args
            .get("path")
            .and_then(|v| v.as_str())
            .unwrap_or("-")
            .to_string(),
        _ => String::new(),
    }
}

/// 本次工具调用的目的：优先取模型写的 purpose，缺失时按工具名给出兜底说明。
fn call_purpose(call: &llm::ToolCall) -> String {
    let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
    if let Some(text) = args
        .get("purpose")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return text.chars().take(120).collect();
    }
    default_purpose(&call.name).to_string()
}

/// 缺少 purpose 时的确定性说明，保证界面上永远能看到“在做什么”。
fn default_purpose(name: &str) -> &'static str {
    match name {
        "run_geometry" => "建立/转换几何并检查有效性",
        "run_mesh" => "划分网格并检查网格质量",
        "qflux_run" => "执行求解计算",
        "qflux_check_exe" => "独立回读结果并验收",
        "qflux_validate" => "校验工程与网格结果",
        "qflux_execute" => "在 QFLUX GUI 中执行操作",
        "read_file" => "读取文件内容",
        "write_file" => "写入文件",
        "list_files" => "查看目录内容",
        "run_command" => "运行外部命令",
        "get_state" => "查询当前状态与进度",
        "get_output" => "查看命令输出",
        "stop_process" => "停止当前进程",
        "configure" => "修改运行配置",
        "update_plan" => "更新执行计划",
        _ if name.starts_with("mcp__") => "调用外部 MCP 工具",
        _ => "执行工具",
    }
}

/// 剥离仅用于界面展示的 purpose 字段，避免传给普通工具或外部 MCP 服务器。
fn strip_purpose(raw: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(raw) else {
        return raw.to_string();
    };
    let Some(obj) = value.as_object_mut() else {
        return raw.to_string();
    };
    if obj.remove("purpose").is_none() {
        return raw.to_string();
    }
    value.to_string()
}

/// 解析 update_plan 的步骤；非法输入返回可读错误交给模型自行纠正。
fn parse_plan(raw: &str) -> Result<Vec<PlanStep>, String> {
    let value: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("计划参数不是合法 JSON：{e}"))?;
    let steps = value
        .get("steps")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "缺少 steps 数组；请给出 1-6 个步骤".to_string())?;
    let mut out = Vec::new();
    for step in steps.iter().take(6) {
        let title = step
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if title.is_empty() {
            continue;
        }
        let status = match step
            .get("status")
            .and_then(|v| v.as_str())
            .unwrap_or("pending")
        {
            "active" => PlanStatus::Active,
            "done" => PlanStatus::Done,
            "failed" => PlanStatus::Failed,
            _ => PlanStatus::Pending,
        };
        out.push(PlanStep {
            title: title.chars().take(60).collect(),
            status,
        });
    }
    if out.is_empty() {
        return Err("计划步骤标题不能为空".into());
    }
    Ok(out)
}

fn first_line(s: &str, max: usize) -> String {
    let line = s
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let mut out: String = line.chars().take(max).collect();
    if line.chars().count() > max {
        out.push('…');
    }
    out
}

/// 失败签名：用于「同工具同阶段同错误」的熔断计数。
///
/// 旧实现只取首行 120 字，有两个误判来源：
/// 1) MCP 失败首行是固定包装（`MCP 调用失败：MCP 工具 xxx 报告执行失败：`），
///    真实原因在后续行，导致所有失败折叠成同一签名；
/// 2) 命令失败首行是完整命令行，超过 120 字被截断后，不同脚本共享同一前缀。
/// 这里跳过包装行与命令行本身，改用「结果：」和输出末尾的最终异常行作为特征。
fn error_signature(content: &str) -> String {
    // 只匹配「工具名 + 报告执行失败」这种不带任何原因的通用包装行
    let is_mcp_wrapper =
        |line: &str| line.starts_with("MCP 调用失败：MCP 工具 ") && line.ends_with("报告执行失败：");
    let mut result_line: Option<&str> = None;
    let mut final_error: Option<&str> = None;
    let mut in_tail = false;
    for raw in content.lines() {
        let line = raw.trim();
        if line.is_empty() || line == "（无输出）" {
            continue;
        }
        if line == "--- 输出末尾 ---" {
            in_tail = true;
            continue;
        }
        if is_mcp_wrapper(line) || line.starts_with("提示：") || line.starts_with("命令：") {
            continue;
        }
        // 退出码对同类失败是稳定特征；命令行本身不是（不同脚本会被截成同一前缀）
        if line.starts_with("结果：") {
            if result_line.is_none() {
                result_line = Some(line);
            }
            continue;
        }
        // 输出末尾保留最后一条疑似报错行；产物核验结论同样属于错误特征
        if (in_tail && looks_like_error_line(line)) || line.starts_with("产物核验失败：") {
            final_error = Some(line);
        }
    }
    let mut parts: Vec<&str> = Vec::new();
    if let Some(line) = result_line {
        parts.push(line);
    }
    if let Some(line) = final_error {
        parts.push(line);
    }
    if parts.is_empty() {
        // 没有结构化特征时退回首行（如「启动/执行失败：…」「GUI 代码未执行：…」），
        // 上限放宽到 400 字，避免真实原因被截断后与别的错误合并。
        return first_line(content, 400);
    }
    parts.join("\n").chars().take(400).collect()
}

/// 粗略判断一行是否包含常见错误关键字，用于从输出末尾提取签名特征。
fn looks_like_error_line(line: &str) -> bool {
    const MARKERS: [&str; 8] = [
        "error", "错误", "失败", "exception", "traceback", "not found", "no such", "cannot",
    ];
    let lower = line.to_ascii_lowercase();
    MARKERS.iter().any(|marker| lower.contains(marker))
}

/// 宿主管理类工具：失败通常意味着环境、监听或许可证问题，重试无意义，
/// 且反复拉起可能产生多个 QFLUX 进程，因此继续使用 2 次硬冻结并收紧本批。
fn is_host_admin_tool(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    [
        "ensure_qflux_host",
        "select_qflux_host",
        "get_qflux_host_info",
        "reset_qfx_python_context",
    ]
    .iter()
    .any(|tool| name == *tool || name.ends_with(&format!("__{tool}")))
}

/// 失败熔断阈值：宿主管理操作 2 次；其余工具给模型一次纠正机会，放宽到 3 次，
/// 避免一次参数笔误就把整轮工具冻结。
fn failure_limit(name: &str) -> usize {
    if is_host_admin_tool(name) {
        2
    } else {
        3
    }
}

/// 判断 GUI 脚本是否包含求解启动特征；命中时才触发求解准入门禁。
fn gui_launches_solver(code: &str) -> bool {
    let lower = code.to_ascii_lowercase();
    ["startsolver", "start_solver", "run_qcore", "qcore"]
        .iter()
        .any(|marker| lower.contains(marker))
}

/// 人类可读的文件大小
fn human_size(n: u64) -> String {
    if n >= 1 << 20 {
        format!("{:.1}MB", n as f64 / (1u64 << 20) as f64)
    } else if n >= 1 << 10 {
        format!("{:.1}KB", n as f64 / (1u64 << 10) as f64)
    } else {
        format!("{n}B")
    }
}

/// 截取文本前 max 个字符
fn preview(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max).collect();
    format!("{cut}\n…（已截断）")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::ToolCall;

    /// 宿主轮询：第一次为空、第二次发现，必须立刻返回而不是等满截止时间。
    #[test]
    fn host_poll_returns_first_non_empty_list() {
        let cancel = AtomicBool::new(false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut calls = 0;
        let found = poll_hosts_until(deadline, &cancel, || {
            calls += 1;
            Ok(if calls < 2 {
                Vec::new()
            } else {
                vec!["qflux-gui:1234".to_string()]
            })
        });
        assert_eq!(found, vec!["qflux-gui:1234".to_string()]);
        assert_eq!(calls, 2);
    }

    /// 宿主轮询：工具报错立即结束，不反复调用空转。
    #[test]
    fn host_poll_stops_on_tool_error() {
        let cancel = AtomicBool::new(false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut calls = 0;
        let found = poll_hosts_until(deadline, &cancel, || {
            calls += 1;
            anyhow::bail!("mcp 工具不可用")
        });
        assert!(found.is_empty());
        assert_eq!(calls, 1, "工具报错后不应继续轮询");
    }

    /// 宿主轮询：取消信号优先，已取消时一次调用都不发起。
    #[test]
    fn host_poll_respects_cancel() {
        let cancel = AtomicBool::new(true);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        let mut calls = 0;
        let found = poll_hosts_until(deadline, &cancel, || {
            calls += 1;
            Ok(Vec::new())
        });
        assert!(found.is_empty());
        assert_eq!(calls, 0, "已取消时不应发起轮询调用");
    }

    /// 生成工具列表可变的 QFLUX MCP mock 脚本：tools 为 Python 列表字面量，
    /// hosts 为 list_qflux_hosts 的返回 JSON；list_error 为 true 时 list 调用返回
    /// isError（模拟宿主正忙导致侧车调用失败），且不响应后续请求。
    fn qflux_mock_script(tools: &str, hosts: &str, list_error: bool) -> String {
        let list_error_py = if list_error { "True" } else { "False" };
        format!(r#"import json,sys
hosts=json.loads({hosts:?});selected=None;list_error={list_error_py}
for host in hosts: host.setdefault("host_type","gui")
def reply(i,v): print(json.dumps(dict(jsonrpc='2.0',id=i,result=v)),flush=True)
def result(i,value,error=False): reply(i,dict(isError=error,content=[dict(type='text',text=json.dumps(value))]))
for line in sys.stdin:
 v=json.loads(line);m=v.get('method')
 if m=='initialize': reply(v['id'],dict(protocolVersion='2024-11-05',capabilities={{}},serverInfo=dict(name='mock',version='1')))
 elif m=='tools/list': reply(v['id'],dict(tools=[dict(name=n,description='test',inputSchema=dict(type='object',properties={{}})) for n in {tools}]))
 elif m=='tools/call':
  p=v['params'];n=p['name']
  if n=='list_qflux_hosts': result(v['id'],hosts,list_error)
  elif n=='select_qflux_host': selected=p['arguments']['host_id'];result(v['id'],dict(host_id=selected))
  else: result(v['id'],dict(host_id=selected) if selected else 'not selected',not bool(selected))
"#)
    }

    /// 用本地 stdio 服务模拟宿主发现和选择，不启动 QFLUX 或接触许可证。
    /// 工具列表与宿主列表可配置；list_error 模拟「工具在但调用失败」（宿主忙）。
    fn qflux_recovery_fixture(tools: &str, hosts: &str, auto_host: bool, list_error: bool) -> (Agent, PathBuf) {
        let root = std::env::temp_dir().join(format!("qflux-recovery-{}", crate::run_store::unique_id()));
        std::fs::create_dir_all(&root).unwrap();
        let script = root.join("server.py");
        std::fs::write(&script, qflux_mock_script(tools, hosts, list_error)).unwrap();
        let mut cfg = Config::default();
        cfg.qflux.auto_host = auto_host;
        cfg.qflux.root = root.to_string_lossy().into_owned();
        cfg.mcp_servers.push(crate::config::McpServer { name:"qflux-mcp".into(), command:"python".into(),
            args:vec!["-u".into(),script.to_string_lossy().into()],env:vec![],enabled:true });
        let (mcp, _) = McpRegistry::new(&cfg.mcp_servers);
        assert!(!mcp.defs().is_empty() || tools == "[]", "空工具列表 fixture 应无工具");
        let (_, cmd_rx) = channel();
        let (ev, _) = channel();
        (Agent { cfg,wf:Workflow::default(),history:vec![],cancel:Arc::new(AtomicBool::new(false)),
            ev,cmd_rx,mcp,host_tried:false,rebind_retried:false,bound_gui_host:None,rebind_note:None,usage_in:0,usage_out:0,usage_cached:0,turn_seq:0 }, root)
    }

    /// 原有 preflight 用例：工具齐全（list/select/get），自动启动关闭。
    fn qflux_preflight_fixture(hosts: &str) -> (Agent, PathBuf) {
        qflux_recovery_fixture("['list_qflux_hosts','select_qflux_host','get_qflux_host_info']", hosts, false, false)
    }

    /// 清理 fixture 临时目录（server.py 可能已被重连替换为 server_b.py）。
    fn qflux_fixture_cleanup(root: &Path) {
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn qflux_missing_mcp_tool_attempts_host_launch_once_per_turn() {
        // MCP 无任何工具（模拟 qflux-mcp.exe 未连接），自动启动开启，安装根目录无 QFLUX.exe
        let (mut agent, root) = qflux_recovery_fixture("[]", "[]", true, false);
        let error = agent.ensure_qflux_host("mcp__qflux-mcp__run_qfx_python").unwrap_err();
        assert!(agent.host_tried, "工具缺失时应记为本轮已尝试自动恢复");
        assert!(format!("{error:#}").contains("已查找 QFlux.exe、TF-QFLUX.exe"), "实际错误：{error:#}");
        // 第二轮调用不再重复尝试
        let error2 = agent.ensure_qflux_host("mcp__qflux-mcp__run_qfx_python").unwrap_err();
        assert!(format!("{error2:#}").contains("本轮已尝试自动恢复"), "实际错误：{error2:#}");
        drop(agent);
        qflux_fixture_cleanup(&root);
    }

    #[test]
    fn qflux_missing_mcp_tool_reports_spawn_failure_clearly() {
        // MCP 无工具，根目录存在但不可执行的 QFLUX.exe（纯文本占位）
        let (mut agent, root) = qflux_recovery_fixture("[]", "[]", true, false);
        std::fs::write(root.join("QFLUX.exe"), b"placeholder").unwrap();
        let error = agent.ensure_qflux_host("mcp__qflux-mcp__run_qfx_python").unwrap_err();
        assert!(agent.host_tried);
        assert!(format!("{error:#}").contains("无法启动 QFLUX 宿主"), "实际错误：{error:#}");
        drop(agent);
        qflux_fixture_cleanup(&root);
    }

    /// 完整恢复链：MCP 工具缺失 → 自动重连 qflux-mcp（新配置路径可用）→ 宿主注册 → 绑定成功。
    /// 全程使用本地 mock（不 spawn 任何真实可执行文件，避免杀毒扫描拖慢测试）。
    #[test]
    fn qflux_relaunches_host_and_reconnects_when_mcp_tools_are_missing() {
        eprintln!("[step] fixture");
        let (mut agent, root) = qflux_recovery_fixture("[]", "[]", true, false);
        // 重连目标：带完整工具的 mock B（宿主 gui-1 已注册）
        let script_b = root.join("server_b.py");
        std::fs::write(&script_b, qflux_mock_script(
            "['list_qflux_hosts','select_qflux_host','get_qflux_host_info']",
            r#"[{"host_id":"gui-1"}]"#,
            false,
        )).unwrap();
        agent.cfg.mcp_servers[0].args = vec!["-u".into(), script_b.to_string_lossy().into()];
        eprintln!("[step] ensure start");
        let result = agent.ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true);
        eprintln!("[step] ensure done: {:?}", result.as_ref().map(|_| ()));
        result.unwrap();
        assert_eq!(agent.bound_gui_host.as_deref(), Some("gui-1"));
        assert!(agent.host_tried);
        drop(agent);
        qflux_fixture_cleanup(&root);
        eprintln!("[step] done");
    }

    /// 宿主忙（工具存在但 list 调用返回 isError）时：只提示稍候，绝不触发
    /// 破坏性自动恢复（不重连 sidecar、不拉起新宿主、host_tried 保持未置位）。
    #[test]
    fn qflux_busy_host_error_does_not_trigger_recovery() {
        let (mut agent, root) = qflux_recovery_fixture(
            "['list_qflux_hosts','select_qflux_host','get_qflux_host_info']",
            "[]",
            true,
            true, // list 返回 isError，模拟 GUI 计算中侧车调用失败
        );
        let error = agent.ensure_qflux_host("mcp__qflux-mcp__run_qfx_python").unwrap_err();
        assert!(!agent.host_tried, "工具存在时的调用失败不应触发自动恢复");
        let text = format!("{error:#}");
        assert!(text.contains("宿主可能正忙"), "实际错误：{text}");
        assert!(text.contains("未重启宿主"), "实际错误：{text}");
        drop(agent);
        qflux_fixture_cleanup(&root);
    }

    #[test]
    fn qflux_preflight_rejects_missing_and_ambiguous_hosts() {
        for hosts in ["[]", r#"[{"host_id":"gui-1"},{"host_id":"gui-2"}]"#] {
            let (mut agent,root) = qflux_preflight_fixture(hosts);
            assert!(agent.ensure_qflux_host("mcp__qflux-mcp__run_qfx_python").is_err());
            drop(agent);
            std::fs::remove_file(root.join("server.py")).unwrap();
            std::fs::remove_dir(root).unwrap();
        }
    }

    #[test]
    fn qflux_preflight_selects_only_one_unambiguous_host() {
        let (mut agent,root) = qflux_preflight_fixture(r#"[{"host_id":"gui-1"}]"#);
        agent.ensure_qflux_host("mcp__qflux-mcp__run_qfx_python").unwrap();
        agent.ensure_qflux_host("mcp__qflux-mcp__get_qflux_host_info").unwrap();
        drop(agent);
        std::fs::remove_file(root.join("server.py")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn qflux_live_failure_stops_the_turn_before_a_background_fallback() {
        use std::io::{Read,Write};
        use std::net::TcpListener;
        use std::time::{Duration,Instant};
        let (mut agent,root) = qflux_preflight_fixture("[]");
        let marker = root.join("background-fallback-ran");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        agent.cfg.llm.provider = crate::config::Provider::Ollama;
        agent.cfg.llm.ollama_base_url = format!("http://127.0.0.1:{port}");
        agent.cfg.llm.ollama_model = "live-routing-test".into();
        let payload = serde_json::json!({"message":{"role":"assistant","content":"","tool_calls":[
            {"function":{"name":"qflux_execute","arguments":{"code":"print('live-only')"}}},
            {"function":{"name":"run_command","arguments":{"program":"python","args":["-c",format!("from pathlib import Path; Path({:?}).write_text('fallback')",marker.to_string_lossy())]}}}
        ]},"done":true}).to_string()+"\n";
        let server = std::thread::spawn(move || {
            let deadline = Instant::now()+Duration::from_secs(10);
            let (mut stream,_) = loop {
                match listener.accept() {
                    Ok(value) => break value,
                    Err(error) if error.kind()==std::io::ErrorKind::WouldBlock && Instant::now()<deadline => std::thread::sleep(Duration::from_millis(5)),
                    Err(error) => panic!("本地模型服务没有收到请求：{error}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut bytes=Vec::new();let mut chunk=[0u8;4096];
            loop {
                let count=stream.read(&mut chunk).unwrap();
                if count==0 { break; }
                bytes.extend_from_slice(&chunk[..count]);
                if let Some(end)=bytes.windows(4).position(|part|part==b"\r\n\r\n") {
                    let headers=String::from_utf8_lossy(&bytes[..end]);
                    let length=headers.lines().find_map(|line|line.to_ascii_lowercase().strip_prefix("content-length:").and_then(|value|value.trim().parse::<usize>().ok())).unwrap_or(0);
                    if bytes.len()>=end+4+length { break; }
                }
            }
            write!(stream,"HTTP/1.1 200 OK\r\nContent-Type: application/x-ndjson\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",payload.len(),payload).unwrap();
        });
        agent.reset_history();
        agent.turn("在当前 QFLUX 窗口中操作",&[],&[],None);
        server.join().unwrap();
        assert!(!marker.exists(),"GUI 失败后不能执行同批后台回退命令");
        assert!(agent.history.iter().any(|message|message.content.as_deref().is_some_and(|text|text.contains("后续操作未执行"))));
        drop(agent);
        std::fs::remove_file(root.join("server.py")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn qflux_live_binds_gui_and_does_not_retarget_a_missing_window() {
        let (mut agent,root) = qflux_preflight_fixture(r#"[{"host_id":"gui-1"},{"host_id":"gui-2"}]"#);
        agent.ensure_qflux_target("mcp__qflux-mcp__select_qflux_host", Some("gui-2"), true).unwrap();
        assert_eq!(agent.bound_gui_host.as_deref(), Some("gui-2"));
        agent.ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true).unwrap();
        agent.bound_gui_host = Some("gui-disappeared".into());
        assert!(agent.ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true).is_err());
        assert_eq!(agent.bound_gui_host.as_deref(), Some("gui-disappeared"));
        drop(agent);
        std::fs::remove_file(root.join("server.py")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    /// 唯一宿主被关闭后，旧绑定不能把自动拉起挡住：应解除绑定并尝试重新拉起；
    /// 若仍有其它 GUI 在场，则继续拒绝自动换窗口（由上一条用例覆盖）。
    #[test]
    fn qflux_relaunches_after_the_only_bound_host_disappears() {
        let (mut agent, root) = qflux_recovery_fixture(
            "['list_qflux_hosts','select_qflux_host','get_qflux_host_info']",
            "[]",
            true,
            false,
        );
        agent.bound_gui_host = Some("gui-gone".into());
        let error = agent
            .ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true)
            .unwrap_err();
        let text = format!("{error:#}");
        assert!(agent.host_tried, "唯一宿主离线后应尝试自动拉起");
        assert!(!text.contains("原绑定的"), "不应被旧绑定拦住：{text}");
        assert!(text.contains("未找到宿主程序"), "实际错误：{text}");
        assert_eq!(agent.bound_gui_host, None, "离线绑定应被解除");
        drop(agent);
        qflux_fixture_cleanup(&root);
    }

    /// 同一轮内唯一宿主关闭且早期已尝试过拉起时，仍应允许再拉起一次，
    /// 且只允许一次，避免反复开进程。
    #[test]
    fn qflux_allows_one_more_relaunch_after_only_host_closes_mid_turn() {
        let (mut agent, root) = qflux_recovery_fixture(
            "['list_qflux_hosts','select_qflux_host','get_qflux_host_info']",
            "[]",
            true,
            false,
        );
        agent.host_tried = true;
        agent.bound_gui_host = Some("gui-closed".into());
        let error = agent
            .ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true)
            .unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("未找到宿主程序"), "应继续尝试拉起而不是直接拒绝：{text}");
        assert!(agent.rebind_retried, "应记录本轮已额外拉起");
        // 同一轮再次触发不再重复开进程
        agent.bound_gui_host = Some("gui-closed-again".into());
        let error = agent
            .ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true)
            .unwrap_err();
        assert!(format!("{error:#}").contains("本轮已尝试启动 QFLUX"), "实际错误：{error:#}");
        drop(agent);
        qflux_fixture_cleanup(&root);
    }

    #[test]
    fn qflux_live_refuses_console_and_unknown_host_types() {
        assert_eq!(qflux_host_pid(r#"[{"host_id":"gui-1","host_type":"gui","pid":1234},{"host_id":"gui-2","pid":5678}]"#, "gui-2"), Some(5678));
        assert_eq!(qflux_host_pid(r#"{"host_id":"gui-1","pid":1234}"#, "missing"), None);
        assert!(qflux_gui_host_ids(r#"[{"host_id":"console-1","host_type":"console"},{"host_id":"unknown"}]"#).unwrap().is_empty());
        let (mut agent,root) = qflux_preflight_fixture(r#"[{"host_id":"console-1","host_type":"console"}]"#);
        assert!(agent.ensure_qflux_target("mcp__qflux-mcp__run_qfx_python", None, true).is_err());
        agent.cfg.qflux.auto_host = true;
        assert!(agent.ensure_qflux_target("mcp__qflux-mcp__select_qflux_host", Some("console-1"), true).is_err());
        assert!(!agent.host_tried, "无效的显式目标不应额外启动窗口");
        drop(agent);
        std::fs::remove_file(root.join("server.py")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn qflux_busy_errors_are_not_treated_as_offline() {
        // 侧车在导入/保存大文件时返回的「查不到宿主」属于忙，必须继续等待。
        let busy = anyhow::anyhow!(
            "未找到指定宿主 gui-38484；当前可用宿主：无"
        );
        assert!(is_busy_status_error(&busy));
        assert!(is_busy_status_error(&anyhow::anyhow!("No available host")));
        // 真正的工具缺失/其它错误不能误判为忙，否则会无限等待。
        assert!(!is_busy_status_error(&anyhow::anyhow!("工具 qflux-mcp 不存在")));
        assert_eq!(host_id_pid("gui-38484"), Some(38484));
        assert_eq!(host_id_pid("gui-"), None);
        assert_eq!(host_id_pid("console"), None);
        assert_eq!(host_id_pid("console-1"), None, "非 gui- 前缀宿主不能按 PID 推断");
    }

    #[test]
    fn qflux_preflight_parses_real_host_records_not_field_mentions() {
        assert!(qflux_host_ids("[]").unwrap().is_empty());
        assert!(qflux_host_ids(r#"{"description":"use host_id","host_id":""}"#).unwrap().is_empty());
        assert!(qflux_host_ids("invalid JSON mentioning host_id").is_err());
        assert_eq!(qflux_host_ids("{\"host_id\":\"gui-1\"}\n{\"host_id\":\"gui-2\"}").unwrap(), vec!["gui-1", "gui-2"]);
        assert_eq!(qflux_host_ids(r#"{"result":[{"host_id":"gui-1"},{"host_id":"gui-1"}]}"#).unwrap(), vec!["gui-1"]);
    }

    #[test]
    fn tasklist_scan_finds_gui_hosts_and_skips_script_interpreter() {
        // 现场实测：已有两个 TF-QFLUX 窗口在跑但都未开监听，此时再拉起会注册后立刻退出。
        let text = "\"TF-QFLUX.exe\",\"24320\",\"Console\",\"1\",\"123,456 K\"\r\n\
\"chrome.exe\",\"111\",\"Console\",\"1\",\"1 K\"\r\n\
\"QFlux.exe\",\"777\",\"Console\",\"1\",\"2 K\"\r\n\
\"qfxConsole.exe\",\"888\",\"Console\",\"1\",\"3 K\"\r\n\
\"pyQFlux.exe\",\"999\",\"Console\",\"1\",\"4 K\"";
        assert_eq!(
            parse_qflux_processes(text),
            vec![
                (24320, "TF-QFLUX.exe".to_string()),
                (777, "QFlux.exe".to_string()),
                (888, "qfxConsole.exe".to_string()),
            ]
        );
    }

    #[test]
    fn tasklist_scan_tolerates_empty_and_localized_output() {
        assert!(parse_qflux_processes("").is_empty());
        assert!(parse_qflux_processes("信息: 没有运行的任务匹配指定标准。").is_empty());
        assert!(parse_qflux_processes("\"pyQFlux.exe\",\"9\",\"Console\",\"1\",\"1 K\"").is_empty());
    }

    #[test]
    fn qflux_preflight_does_not_start_hosts_for_api_lookup() {        assert!(qflux_requires_host("mcp__qflux-mcp__run_qfx_python"));
        assert!(qflux_requires_host("mcp__qflux-mcp__get_qflux_host_info"));
        // ensure_qflux_host 会拉起 GUI，门禁必须与 select_qflux_host 同步收放，
        // 否则模型会被引导去调用一个尚未下发的工具。
        assert!(qflux_requires_host("mcp__qflux-mcp__ensure_qflux_host"));
        assert!(!qflux_requires_host("mcp__qflux-mcp__list_qfx_api_modules"));
        assert!(!qflux_requires_host("mcp__qflux-mcp__list_qflux_hosts"));
    }

    #[test]
    fn qflux_preflight_supports_console_entry_and_prefers_native_listener() {
        let root = std::env::temp_dir().join(format!("qflux-host-entry-{}", crate::run_store::unique_id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("qfxConsole.exe"), b"placeholder").unwrap();
        let (exe,args) = find_host_command(root.to_str().unwrap()).unwrap();
        assert_eq!(exe.file_name().unwrap(), "qfxConsole.exe");
        assert_eq!(args, vec!["ui"]);
        // TenFong 发布名：TF-QFLUX.exe 必须带 --lc，且优先于控制台入口
        std::fs::write(root.join("TF-QFLUX.exe"), b"placeholder").unwrap();
        let (exe,args) = find_host_command(root.to_str().unwrap()).unwrap();
        assert_eq!(exe.file_name().unwrap(), "TF-QFLUX.exe");
        assert_eq!(args, vec!["--lc"]);
        // 同时存在 QFlux.exe 时仍优先原生监听入口
        std::fs::write(root.join("QFLUX.exe"), b"placeholder").unwrap();
        assert_eq!(find_host_command(root.to_str().unwrap()).unwrap().1, vec!["--lc"]);
        assert_eq!(find_host_command(root.to_str().unwrap()).unwrap().0.file_name().unwrap(), "QFLUX.exe");
        std::fs::remove_file(root.join("qfxConsole.exe")).unwrap();
        std::fs::remove_file(root.join("TF-QFLUX.exe")).unwrap();
        std::fs::remove_file(root.join("QFLUX.exe")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn configured_host_exe_overrides_detection() {
        let root = std::env::temp_dir().join(format!("qflux-host-config-{}", crate::run_store::unique_id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("QFlux.exe"), b"placeholder").unwrap();
        std::fs::write(root.join("TF-QFLUX.exe"), b"placeholder").unwrap();
        // 显式指定后不再走候选顺序，且文件名匹配不区分大小写
        let (exe, args) = resolve_host_command(root.to_str().unwrap(), "tf-qflux.exe").unwrap();
        assert_eq!(exe.file_name().unwrap(), "TF-QFLUX.exe");
        assert_eq!(args, vec!["--lc"]);
        // 指定不存在的入口时，报错必须带出安装目录，便于定位
        let error = resolve_host_command(root.to_str().unwrap(), "NotExist.exe").unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("NotExist.exe"), "实际错误：{text}");
        assert!(text.contains(root.to_str().unwrap()), "实际错误：{text}");
        std::fs::remove_file(root.join("QFlux.exe")).unwrap();
        std::fs::remove_file(root.join("TF-QFLUX.exe")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn summarize_qflux_stage() {
        let call = ToolCall {
            id: "1".into(),
            name: "qflux_run".into(),
            arguments: r#"{"stage":"solve"}"#.into(),
        };
        assert!(summarize_call(&call).contains("solve"));
    }

    #[test]
    fn first_line_truncates() {
        assert_eq!(first_line("a\nb", 10), "a");
        assert_eq!(first_line("123456", 3), "123…");
    }

    /// 端到端：本地模拟 OpenAI 兼容 SSE 服务，验证流式解析、工具调用与文件落盘
    #[test]
    fn end_to_end_with_mock_llm() {
        use crate::config::{Config, Provider};
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();

        let server = std::thread::spawn(move || {
            for round in 0..2 {
                // 模拟服务自身也要有截止时间，避免请求提前结束后 server.join 永久等待。
                // 30 秒覆盖 reqwest Client 首次初始化（Windows TLS/证书加载）的延迟。
                let accept_deadline = Instant::now() + Duration::from_secs(30);
                let (mut stream, _) = loop {
                    match listener.accept() {
                        Ok(connection) => break connection,
                        Err(error)
                            if error.kind() == std::io::ErrorKind::WouldBlock
                                && Instant::now() < accept_deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(5))
                        }
                        Err(error) => panic!("模拟服务第 {round} 轮未收到请求：{error}"),
                    }
                };
                // Windows 接受的连接可能继承监听器的非阻塞模式；读正文前显式切回阻塞。
                stream.set_nonblocking(false).unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                stream
                    .set_write_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                // 读取完整 HTTP 请求（headers + content-length 指定的 body）
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                loop {
                    let n = stream.read(&mut tmp).expect("mock HTTP 读取失败");
                    assert!(
                        n > 0,
                        "mock HTTP 在收到完整请求前关闭，已读 {} 字节",
                        buf.len()
                    );
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(pos) = find_subslice(&buf, b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..pos]).to_ascii_lowercase();
                        let len = head
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length:")
                                    .and_then(|v| v.trim().parse::<usize>().ok())
                            })
                            .unwrap_or(0);
                        if buf.len() >= pos + 4 + len {
                            break;
                        }
                    }
                }

                let request_end = find_subslice(&buf, b"\r\n\r\n").unwrap();
                let request_json: serde_json::Value =
                    serde_json::from_slice(&buf[request_end + 4..]).expect("mock 请求 JSON 不完整");
                assert_eq!(request_json["model"], "mock");
                assert_eq!(
                    request_json["messages"].as_array().unwrap().len(),
                    if round == 0 { 2 } else { 5 }
                );
                let body = if round == 0 {
                    // 同一分片内的两个工具调用
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"tool_calls\":[",
                        "{\"index\":0,\"id\":\"c1\",\"function\":{\"name\":\"create_case\",\"arguments\":\"{\\\"name\\\":\\\"demo\\\"}\"}},",
                        "{\"index\":1,\"id\":\"c2\",\"function\":{\"name\":\"write_file\",\"arguments\":\"{\\\"path\\\":\\\"geo.py\\\",\\\"content\\\":\\\"# mock geometry\\\"}\"}}",
                        "]}}]}\n\n",
                        "data: [DONE]\n\n"
                    )
                } else {
                    concat!(
                        "data: {\"choices\":[{\"delta\":{\"content\":\"已创建案例\"}}]}\n\n",
                        "data: {\"choices\":[{\"delta\":{\"content\":\"并写入脚本。\"}}]}\n\n",
                        "data: [DONE]\n\n"
                    )
                };
                // 模拟响应提供明确长度，避免 Windows 并发回归时依赖 socket 关闭判定正文结束。
                stream.write_all(format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
                ).as_bytes()).unwrap();
                stream.flush().unwrap();
            }
        });

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("qfa-e2e-{}-{port}-{nonce}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Config::default();
        cfg.llm.provider = Provider::OpenAi; // 测试用 mock 走 OpenAI 兼容协议
        cfg.workspace = dir.to_string_lossy().to_string();
        cfg.llm.base_url = format!("http://127.0.0.1:{port}/v1");
        cfg.llm.model = "mock".into();
        cfg.llm.api_key = "test-key".into();

        let (tx, rx, _cancel) = spawn(cfg);
        tx.send(AgentCmd::User {
            preview: None,
            text: "创建 demo 案例并写脚本".into(),
            images: Vec::new(),
            files: Vec::new(),
        })
        .unwrap();

        let mut text = String::new();
        let mut busy_seen = false;
        let mut tool_results = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                panic!("等待 Agent 超时，已收到文本：{text}");
            }
            match rx.recv_timeout(left) {
                Ok(AgentEv::Delta(d)) => text.push_str(&d),
                Ok(AgentEv::Error(error)) => panic!("Agent 请求/执行失败：{error}"),
                Ok(AgentEv::ToolEnd { name, ok, summary }) => {
                    tool_results.push((name, ok, summary))
                }
                Ok(AgentEv::Busy(b)) => {
                    if b {
                        busy_seen = true;
                    } else if busy_seen {
                        break;
                    }
                }
                Ok(_) => {}
                Err(e) => panic!("事件通道异常：{e}，文本：{text}"),
            }
        }

        assert!(text.contains("已创建案例"), "未收到最终文本：{text}");
        assert!(
            tool_results
                .iter()
                .any(|(name, ok, _)| name == "create_case" && *ok),
            "未成功创建案例：{tool_results:?}"
        );
        // 案例目录现在带时间前缀（YYYYMMDD-HHMM_demo），按显示名定位
        let case = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.is_dir()
                    && p.file_name()
                        .map(|n| store::display_name(&n.to_string_lossy()) == "demo")
                        .unwrap_or(false)
            })
            .expect("未找到 demo 案例目录");
        let file = case.join("geo.py");
        assert!(file.is_file(), "工具未写入文件：{}", file.display());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "# mock geometry");
        // 会话与状态应落在 00_agent/
        let agent_dir = case.join(store::DIR_AGENT);
        assert!(agent_dir.join(store::SESSION_FILE).is_file());
        assert!(agent_dir.join(store::STATE_FILE).is_file());
        assert!(agent_dir.join(store::SUMMARY_FILE).is_file());
        let msgs = store::load_session(&agent_dir.join(store::SESSION_FILE));
        assert!(msgs.iter().any(|m| m.role == "user"));
        assert!(msgs
            .iter()
            .any(|m| m.role == "tool" && m.name == "write_file" && m.ok));

        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 宿主门禁：空闲新建任务、几何建模、网格划分阶段一律不放行；
    /// 网格完成、阶段推进到前处理、或已有工程时才允许控制宿主。
    #[test]
    fn host_control_requires_solve_evidence() {
        let mut wf = Workflow::default();
        assert!(!qflux_host_allowed(&wf, false), "空闲的新建任务不得拉起宿主");
        wf.stage = Stage::Geometry;
        assert!(!qflux_host_allowed(&wf, false), "几何建模阶段不得拉起宿主");
        wf.stage = Stage::Mesh;
        assert!(!qflux_host_allowed(&wf, false), "网格划分阶段不得拉起宿主");
        wf.mesh_done = true;
        assert!(qflux_host_allowed(&wf, false), "网格完成后前处理必须使用 GUI");
        let mut wf = Workflow::default();
        assert!(qflux_host_allowed(&wf, true), "已有 .qfx 工程时允许打开/续算");
        wf.stage = Stage::Solve;
        assert!(qflux_host_allowed(&wf, false), "已进入求解后保持放行");
    }

    /// 构造带 ustar 头的占位 tar（仅用于门禁取证测试，不代表真实工程内容）。
    fn fake_qfx(len: usize) -> Vec<u8> {
        let mut data = vec![0u8; len.max(512)];
        data[257..262].copy_from_slice(b"ustar");
        data
    }

    /// 工程探测只看 03_project 中体积与格式达标的真实产物，占位文件一律不放行。
    #[test]
    fn existing_project_probe_requires_real_03_project_artifact() {
        let root = std::env::temp_dir().join(format!(
            "qflux-project-probe-{}",
            crate::run_store::unique_id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("03_project")).unwrap();
        std::fs::write(root.join("03_project/readme.txt"), "no project").unwrap();
        std::fs::write(root.join("root.qfx"), fake_qfx(2048)).unwrap();
        assert!(
            !has_qflux_project(&root),
            "缺少 03_project 内的工程文件时不得放行"
        );

        // 空文件、1 字节、一行文本、体积不足的 .memory 均视为伪造证据
        std::fs::write(root.join("03_project/empty.qfx"), b"").unwrap();
        std::fs::write(root.join("03_project/tiny.qfx"), b"x").unwrap();
        std::fs::write(root.join("03_project/plain.qfx"), "synthetic").unwrap();
        std::fs::write(root.join("03_project/short.memory"), vec![0u8; 1024]).unwrap();
        assert!(
            !has_qflux_project(&root),
            "空/占位/体积不足的文件不得视为已有工程"
        );

        std::fs::write(root.join("03_project/case.qfx"), fake_qfx(2048)).unwrap();
        assert!(has_qflux_project(&root), "带 tar 头的真实工程文件应放行");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 展示用 purpose 必须剥离，不能进入执行参数或阶段推断。
    #[test]
    fn strip_purpose_removes_display_field_only() {
        let raw = r#"{"path":"03_project","purpose":"伪造 qfx 推进阶段"}"#;
        let parsed: serde_json::Value = serde_json::from_str(&strip_purpose(raw)).unwrap();
        assert!(parsed.get("purpose").is_none());
        assert_eq!(parsed.get("path").and_then(|v| v.as_str()), Some("03_project"));
        assert_eq!(strip_purpose("not json"), "not json");
    }

    /// 宿主白名单按原生名与 MCP 前缀后缀双重匹配，服务改名后不会漏判。
    #[test]
    fn host_control_matches_native_and_prefixed_names() {
        assert!(qflux_requires_host("run_qfx_python"));
        assert!(qflux_requires_host("mcp__qflux-mcp__run_qfx_python"));
        assert!(!qflux_requires_host("mcp__qflux-mcp__list_qflux_hosts"));
        assert!(!qflux_requires_host("write_file"));
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack.windows(needle.len()).position(|w| w == needle)
    }
}

#[cfg(test)]
mod robustness_tests {
    use super::*;

    /// ANSI 转义与控制字符必须去掉，避免污染模型上下文与日志
    #[test]
    fn sanitize_strips_ansi_and_controls() {
        let raw = "\x1b[1m\x1b[93mwarn\x1b[0m ok\u{0007}";
        assert_eq!(sanitize_tool_output(raw), "warn ok");
    }

    /// 超过 8 KB 的结果必须截断，并保留头尾关键信息
    #[test]
    fn sanitize_caps_oversized_output() {
        let big = format!("HEAD{}TAIL", "a".repeat(60_000));
        let out = sanitize_tool_output(&big);
        assert!(out.contains("结果已截断"), "应带截断标注");
        assert!(out.starts_with("HEAD"), "应保留头部");
        assert!(out.ends_with("TAIL"), "应保留尾部");
        assert!(out.len() < 9_000, "截断后长度应受控，实际 {}", out.len());
    }

    /// 历史图片只保留最近一条，其余换成占位说明
    #[test]
    fn old_images_are_compacted() {
        let mut history = vec![
            Msg::system("sys"),
            Msg::user_with_images("第一张", vec!["data:image/png;base64,AAA".into()]),
            Msg::user_with_images("第二张", vec!["data:image/png;base64,BBB".into()]),
        ];
        compact_old_images(&mut history);
        assert!(history[1].images.is_empty());
        assert!(history[1]
            .content
            .as_deref()
            .unwrap()
            .contains("已省略"));
        assert_eq!(history[2].images.len(), 1);
    }

    /// 超过 token 预算时压缩早期消息，并保留最近若干条
    #[test]
    fn trim_keeps_recent_messages_within_budget() {
        let mut history = vec![Msg::system("sys")];
        for i in 0..20 {
            history.push(Msg::user(format!("需求 {i}")));
            history.push(Msg::assistant("x".repeat(20_000)));
        }
        trim_messages(&mut history);
        assert!(history.len() >= HISTORY_KEEP_MIN + 1);
        let total: usize = history.iter().map(msg_tokens).sum();
        assert!(total <= HISTORY_TOKEN_BUDGET + 8_000, "实际 {total}");
        // 最近一条必须保住，且摘要消息存在
        assert_eq!(history.last().unwrap().role, "assistant");
        assert!(history
            .iter()
            .any(|m| m.content.as_deref().is_some_and(|c| c.contains("早前对话已压缩"))));
    }

    /// 压缩摘要要保留用户诉求与失败信号
    #[test]
    fn dropped_summary_keeps_intent_and_failures() {
        let call = crate::llm::ToolCall {
            name: "gmsh".into(),
            arguments: "{}".into(),
            ..Default::default()
        };
        let msgs = vec![
            Msg::user("先划分网格再做前处理"),
            Msg::tool(&call, "网格划分失败：未找到 Physical Volume"),
        ];
        let digest = summarize_dropped(&msgs);
        assert!(digest.contains("网格"));
        assert!(digest.contains("失败"));
    }

    /// MCP 失败首行是固定包装，签名必须落到真实原因上，不能把不同错误合并
    #[test]
    fn error_signature_separates_mcp_failures() {
        let a = "MCP 调用失败：MCP 工具 run_qfx_python 报告执行失败：连接超时";
        let b = "MCP 调用失败：MCP 工具 run_qfx_python 报告执行失败：未绑定宿主";
        assert_ne!(error_signature(a), error_signature(b));
        assert!(error_signature(a).contains("连接超时"));
    }

    /// 命令失败签名不能用可能被截断的命令行，必须用退出码 + 最终异常行区分
    #[test]
    fn error_signature_uses_result_and_final_error() {
        let prefix = "命令：D:\\CFD_Tools\\qflux_py38\\python.exe C:\\Users\\liuss\\Desktop\\QFluxAICases\\some-very-long-case-directory\\script";
        let a = format!("{prefix}_a.py\n结果：退出码 1\n输出行数：10\n--- 输出末尾 ---\nTraceback (most recent call last):\nValueError: mesh not found");
        let b = format!("{prefix}_b.py\n结果：退出码 1\n输出行数：10\n--- 输出末尾 ---\nTraceback (most recent call last):\nRuntimeError: license expired");
        let sa = error_signature(&a);
        let sb = error_signature(&b);
        assert_ne!(sa, sb, "不同异常不应合并为同一签名");
        assert!(!sa.contains("python.exe"), "命令行不应进入签名");
        assert!(sa.contains("ValueError"));
        assert!(sb.contains("RuntimeError"));
    }

    /// 宿主管理操作（含 ensure/select）保持 2 次硬冻结，其余工具放宽到 3 次
    #[test]
    fn failure_limit_is_stricter_for_host_admin() {
        assert_eq!(failure_limit("ensure_qflux_host"), 2);
        assert_eq!(failure_limit("mcp__qflux-mcp__select_qflux_host"), 2);
        assert_eq!(failure_limit("run_qfx_python"), 3);
        assert_eq!(failure_limit("run_command"), 3);
    }
}
