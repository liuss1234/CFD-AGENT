//! Agent 主循环（运行在独立线程）
//!
//! UI 线程通过 mpsc 发送用户消息，Agent 线程完成「LLM → 工具调用 → LLM」多轮循环，
//! 并把流式文本、工具进度、阶段变化回传 UI。

use crate::config::Config;
use crate::llm::{self, Msg};
use crate::mcp::McpRegistry;
use crate::prompt;
use crate::store;
use crate::tools::{self, ToolCtx, ToolEv};
use crate::workflow::Workflow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

/// 发送给 Agent 的命令
pub enum AgentCmd {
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
    },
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
        let mut agent = Agent {
            cfg,
            wf: Workflow::default(),
            history: Vec::new(),
            cancel,
            ev: ev_tx,
            cmd_rx,
            mcp,
            host_tried: false,
            usage_in: 0,
            usage_out: 0,
            usage_cached: 0,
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
                            "user" => self.history.push(Msg::user(m.text)),
                            "assistant" if !m.text.trim().is_empty() => {
                                self.history.push(Msg::assistant(m.text))
                            }
                            _ => {}
                        }
                    }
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

    /// 确保 QFLUX 原生宿主（qflux.exe --lc）已注册
    ///
    /// 只在「调用 qflux-mcp 控制类工具」前触发，且每轮最多尝试一次：
    /// 先查 list_qflux_hosts，已有宿主直接复用；为空才拉起新进程，避免重复开宿主。
    fn ensure_qflux_host(&mut self) {
        if self.host_tried || !self.cfg.qflux.auto_host {
            return;
        }
        self.host_tried = true;
        let list_tool = "mcp__qflux-mcp__list_qflux_hosts";
        if let Ok(content) = self.mcp.call(list_tool, "{}") {
            if content.contains("host_id") {
                return; // 已有宿主，直接复用
            }
        }
        let Some(exe) = find_host_exe(&self.cfg.qflux.root) else {
            let _ = self.ev.send(AgentEv::ToolLog(
                "未在 QFLUX 安装目录找到 QFLUX.exe，跳过自动启动宿主".into(),
            ));
            return;
        };
        let _ = self.ev.send(AgentEv::ToolLog(format!(
            "QFLUX 宿主未运行，自动启动：{} --lc",
            exe.display()
        )));
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("--lc");
        if !self.cfg.qflux.root.trim().is_empty() {
            cmd.current_dir(self.cfg.qflux.root.trim());
        }
        // 独立进程启动，不阻塞 Agent 线程；失败的退出码由轮询结果体现
        let spawned = cmd.spawn();
        if let Err(e) = spawned {
            let _ = self
                .ev
                .send(AgentEv::ToolLog(format!("启动 QFLUX 宿主失败：{e}")));
            return;
        }
        // 最多等 15 秒，宿主注册后可被 MCP 列出
        for _ in 0..15 {
            if self.cancel.load(Ordering::SeqCst) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1000));
            if let Ok(content) = self.mcp.call(list_tool, "{}") {
                if content.contains("host_id") {
                    let _ = self.ev.send(AgentEv::ToolLog("QFLUX 宿主已就绪".into()));
                    return;
                }
            }
        }
        let _ = self.ev.send(AgentEv::ToolLog(
            "宿主启动后 15 秒内未注册，可能该版本不支持 --lc 或仍在加载；后续工具可能返回空宿主列表"
                .into(),
        ));
    }

    /// 单轮对话：反复「模型 → 工具 → 模型」直到模型给出最终文本
    fn turn(&mut self, text: &str, images: &[PathBuf], files: &[PathBuf], preview: Option<bool>) {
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
        let mut session_events: Vec<serde_json::Value> = Vec::new();
        let mut final_text: Option<String> = None;
        let mut terminal_error = false;
        let mut last_tool_ok = None;
        let (body, uris) = self.compose_message(text, images, files);
        // 动态状态（环境/进度/最近步骤）拼在本轮用户消息前：
        // 系统消息只保留稳定内容，前缀缓存才能跨轮命中。
        let body = format!(
            "{}\n\n# 用户请求\n{}",
            prompt::context(&self.cfg, &self.wf),
            body
        );
        self.history.push(Msg::user_with_images(body, uris));
        self.trim_history();
        self.refresh_system();

        let _ = self.ev.send(AgentEv::Busy(true));

        let mut rounds = 0usize;
        // 连续重复调用检测：同名同参出现 3 次即判定空转
        let mut last_sig = String::new();
        let mut dup = 0usize;
        loop {
            if self.cancel.load(Ordering::SeqCst) {
                break;
            }
            // 每轮独立开一条助手气泡：UI 才能在工具介入时把该轮文本标记为「中间过程」
            let _ = self.ev.send(AgentEv::AssistantStart);
            let mut tools = tools::defs();
            tools.extend(self.mcp.defs());
            let ev_tx = self.ev.clone();
            let mut streamed = String::new();

            let out = llm::chat_with_cancel(
                &self.cfg.llm,
                &self.history,
                &tools,
                &self.cancel,
                &mut |delta| {
                    streamed.push_str(delta);
                    let _ = ev_tx.send(AgentEv::Delta(delta.to_string()));
                },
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
            for (idx, call) in out.tool_calls.iter().enumerate() {
                if self.cancel.load(Ordering::SeqCst) {
                    abort_from = Some((idx, "用户已取消，工具未执行"));
                    let _ = self.ev.send(AgentEv::Toast("已停止执行".into()));
                    break;
                }
                // 同名同参连续第 3 次：判定空转，拦截并跳过剩余调用
                let sig = format!("{}|{}", call.name, call.arguments.trim());
                if sig == last_sig {
                    dup += 1;
                } else {
                    last_sig = sig;
                    dup = 1;
                }
                if dup >= 3 {
                    let _ = self.ev.send(AgentEv::ToolStart {
                        name: call.name.clone(),
                        detail: summarize_call(call),
                    });
                    let content =
                        "检测到连续 3 次相同参数的调用，已停止本轮。请换参数或换方法，避免空转。"
                            .to_string();
                    let _ = self.ev.send(AgentEv::ToolEnd {
                        name: call.name.clone(),
                        ok: false,
                        summary: "重复调用已拦截".into(),
                    });
                    self.history.push(Msg::tool(call, content));
                    abort_from = Some((idx + 1, "因重复调用被跳过"));
                    stuck = true;
                    break;
                }
                let _ = self.ev.send(AgentEv::ToolStart {
                    name: call.name.clone(),
                    detail: summarize_call(call),
                });

                // 原生 MCP 与普通绘图脚本共用后处理阶段，不再依赖命令名恰好匹配内置 CLI。
                if crate::progress::post_tool(&call.name, &call.arguments) {
                    crate::progress::enter(&mut self.wf);
                    let _ = self.ev.send(AgentEv::Stage(self.wf.stage.label().into()));
                }
                let outputs_before = crate::progress::snapshot(&self.wf.case_dir);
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
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    if call.name.starts_with("mcp__") {
                        // 控制 QFLUX 前先确保宿主存在（宿主缺失时 qflux-mcp 只会返回空列表）
                        if call.name.starts_with("mcp__qflux-mcp__")
                            && !call.name.ends_with("list_qflux_hosts")
                        {
                            self.ensure_qflux_host();
                        }
                        // 外部 MCP 工具
                        let root = if self.wf.case_dir.trim().is_empty() {
                            PathBuf::from(&self.cfg.workspace).join("_previews")
                        } else {
                            PathBuf::from(&self.wf.case_dir)
                                .join("04_results")
                                .join("mcp-images")
                        };
                        match self.mcp.call_with_assets_controlled(
                            &call.name,
                            &call.arguments,
                            Some(&root),
                            Some(&self.cancel),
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
                        tools::execute(&call.name, &call.arguments, &mut ctx)
                    }
                }))
                .unwrap_or_else(|_| tools::ToolOut {
                    ok: false,
                    content: format!(
                        "工具 {} 执行时发生内部错误（panic），已隔离并按失败处理",
                        call.name
                    ),
                });
                // 统一做控制字符清洗与 40 KB 上限，避免超长结果污染上下文
                let result = tools::ToolOut {
                    ok: result.ok,
                    content: sanitize_tool_output(&result.content),
                };

                last_tool_ok = Some(result.ok);
                crate::progress::finish(
                    &mut self.wf,
                    &call.name,
                    &call.arguments,
                    result.ok,
                    &outputs_before,
                    &produced_images,
                );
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

                if call.name == "configure" {
                    let _ = self.ev.send(AgentEv::Config(self.cfg.clone()));
                }
                let _ = self
                    .ev
                    .send(AgentEv::Stage(self.wf.stage.label().to_string()));
                self.publish_progress();

                self.history.push(Msg::tool(call, result.content.clone()));
            }

            // 中途中断时补齐未执行工具的占位结果，保证消息序列完整
            if let Some((idx, why)) = abort_from {
                for call in &out.tool_calls[idx..] {
                    self.history.push(Msg::tool(call, why));
                }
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

/// 在 QFLUX 安装根目录中定位宿主可执行文件（大小写不敏感，兼容 QFLUX.exe / qflux.exe）
fn find_host_exe(root: &str) -> Option<PathBuf> {
    let root = root.trim();
    if root.is_empty() {
        return None;
    }
    let dir = Path::new(root);
    for name in ["QFLUX.exe", "qflux.exe"] {
        let p = dir.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    let rd = std::fs::read_dir(dir).ok()?;
    rd.flatten().map(|e| e.path()).find(|p| {
        p.file_name()
            .map(|n| n.to_string_lossy().eq_ignore_ascii_case("qflux.exe"))
            .unwrap_or(false)
    })
}

/// 工具调用的一行摘要（显示在消息卡片上）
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
                let accept_deadline = Instant::now() + Duration::from_secs(10);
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
}
