//! 单轮消息与工具调用循环。
use super::*;

impl Agent {
    /// 求解入口统一预检闸门：GUI 脚本与 MCP `run_qfx_python` 都先过同一份预检，
    /// 再叠加原有的工程/core-case 准入检查。非求解脚本不触发预检。
    fn precheck_solve_gate(&self, code: &str) -> Option<String> {
        if !gui_launches_solver(code) {
            return None;
        }
        let case = self.wf.case_dir.trim();
        if case.is_empty() {
            return Some("求解前预检未通过：尚未创建案例目录，无法核对预检证据。".into());
        }
        crate::precheck::solve_gate(Path::new(case), &self.cfg)
            .err()
            .map(|error| format!("求解前预检未通过，已阻止启动 GUI 求解：{error:#}"))
    }

    /// 单轮对话：反复「模型 → 工具 → 模型」直到模型给出最终文本
    pub(super) fn turn(
        &mut self,
        text: &str,
        images: &[PathBuf],
        files: &[PathBuf],
        preview: Option<bool>,
    ) {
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
        let mut experience_records = Vec::new();
        let mut final_text: Option<String> = None;
        let mut terminal_error = false;
        let mut last_tool_ok = None;
        // 本轮是否已登记宿主放行证据；只记一次，避免重复刷步骤。
        let mut host_gate_noted = false;
        let (body, uris) = self.compose_message(text, images, files);
        // 动态状态（环境/进度/最近步骤）拼在本轮用户消息前：
        // 系统消息只保留稳定内容，前缀缓存才能跨轮命中。
        let learned = experience::retrieval(&self.cfg, text);
        if !learned.is_empty() {
            let _ = self
                .ev
                .send(AgentEv::Toast("已检索本次相关的已审阅 Skill 经验".into()));
        }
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
            // 独立于 UI 的测试预算闸门；收起窗口或点击未生效也不会多发下一轮。
            if let Some(reason) = crate::TEST_TURN_LIMIT.get().and_then(|n| timer.budget_stop(*n)) {
                terminal_error = true;
                self.history.push(Msg::assistant(reason.clone()));
                final_text = Some(reason.clone());
                let _ = self.ev.send(AgentEv::Error(reason));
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
            tools.extend(self.mcp.defs().into_iter().filter(|tool| {
                host_ready || !crate::workflow_config::is_host_control_tool(&tool.name)
            }));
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
            timer.usage(&out.usage);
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
                    timer.outcome(&call.name, &call.arguments, false);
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
                            timer.outcome(&call.name, &call.arguments, false);
                            last_tool_ok = Some(false);
                        }
                    }
                    continue;
                }
                // purpose 只用于界面展示，执行前剥离，避免传给普通工具或外部 MCP 服务器
                let exec_args = strip_purpose(&call.arguments);

                // 宿主控制硬门禁（代码层白名单）：必须放在 advance_tool 之前，
                // 否则这次调用会先把阶段推进到求解计算，门禁就被自己绕过了。
                if crate::workflow_config::is_host_control_tool(&call.name)
                    && !self.qflux_host_ready()
                {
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
                    timer.outcome(&call.name, &call.arguments, false);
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

                // 网格检查脚本误投到 CAD 时，在阶段推进、启动记录与验收失效之前拒绝。
                let wrong_route = tools::mesh_script_as_geometry(&call.name, &exec_args, &self.wf);
                let persist_error = if wrong_route {
                    None
                } else {
                    crate::reuse::start(&self.wf, &call.name, &exec_args).err()
                };
                let before_flags = crate::reuse::flags(&self.wf);
                let verify_tool = match call.name.as_str() {
                    _ if wrong_route => "rejected",
                    "qflux_run" => match serde_json::from_str::<serde_json::Value>(&exec_args)
                        .ok()
                        .and_then(|v| v["stage"].as_str().and_then(crate::adapters::QStage::parse))
                    {
                        Some(
                            crate::adapters::QStage::Solve | crate::adapters::QStage::Recombine,
                        ) => "qflux_run",
                        _ => "prepare",
                    },
                    other => other,
                };
                // 原生 MCP 与普通绘图脚本共用后处理阶段，不再依赖命令名恰好匹配内置 CLI。
                // 阶段推断必须使用已剥离 purpose 的参数，否则模型可在 purpose 中写 qfx/03_project
                // 等词，让本次调用先把阶段推进到求解计算，从而绕过上面的宿主门禁。
                if crate::progress::post_tool(&call.name, &exec_args) {
                    crate::progress::enter(&mut self.wf);
                    let _ = self.ev.send(AgentEv::Stage(self.wf.stage.label().into()));
                } else if !wrong_route && crate::workflow_config::advance_tool(&mut self.wf, &call.name, &exec_args)
                {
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
                    if let Some(error) = persist_error {
                        return tools::ToolOut {
                            ok: false,
                            content: format!("无法持久化运行状态，工具未执行：{error}"),
                        };
                    }
                    if call.name.starts_with("mcp__") || call.name == "qflux_execute" {
                        let native_live = call.name == "qflux_execute";
                        let mcp_name = if native_live {
                            "mcp__qflux-mcp__run_qfx_python"
                        } else {
                            &call.name
                        };
                        let mcp_args = if native_live {
                            let source = {
                                let ctx = ToolCtx {
                                    cfg: &mut self.cfg,
                                    wf: &mut self.wf,
                                    cancel: &self.cancel,
                                    emit: &mut emit,
                                };
                                tools::qflux_script_source(&call.arguments, &ctx)
                            };
                            match source {
                                Ok(code) => {
                                    // 求解准入门禁：识别求解启动特征，前置证据不足时直接拒绝，
                                    // 避免异步启动后长时间空跑且产物无法验收。
                                    if let Some(reason) = self.precheck_solve_gate(&code) {
                                        return tools::ToolOut {
                                            ok: false,
                                            content: reason,
                                        };
                                    }
                                    let code = if self.cfg.qflux.live_gui && native_gui_start(&code) {
                                        match checked_gui_start(Path::new(&self.wf.case_dir), &code) {
                                            Ok(checked) => checked,
                                            Err(e) => return tools::ToolOut {
                                                ok: false,
                                                content: format!("GUI 求解准入未通过：{e:#}"),
                                            },
                                        }
                                    } else {
                                        if let Some(reason) = self.gui_solve_gate(&code) {
                                            return tools::ToolOut {
                                                ok: false,
                                                content: reason,
                                            };
                                        }
                                        code
                                    };
                                    let args: serde_json::Value = serde_json::from_str(&call.arguments).unwrap_or_default();
                                    serde_json::json!({"code":code, "operation_id":args["operation_id"], "action":args["action"]}).to_string()
                                }
                                Err(error) => {
                                    return tools::ToolOut {
                                        ok: false,
                                        content: format!("实时脚本未执行：{error:#}"),
                                    }
                                }
                            }
                        } else {
                            exec_args.clone()
                        };
                        if qflux_requires_host(mcp_name) {
                            let parsed: serde_json::Value =
                                serde_json::from_str(&mcp_args).unwrap_or_default();
                            let requested = if mcp_name.ends_with("__select_qflux_host") {
                                parsed.get("host_id").and_then(|v| v.as_str())
                            } else {
                                None
                            };
                            if mcp_name.ends_with("__run_qfx_python")
                                && (native_live || self.cfg.qflux.live_gui)
                            {
                                if let Err(error) = tools::validate_qflux_gui_code(
                                    parsed.get("code").and_then(|v| v.as_str()).unwrap_or(""),
                                ) {
                                    return tools::ToolOut {
                                        ok: false,
                                        content: format!("GUI 代码未执行：{error:#}"),
                                    };
                                }
                            }
                            // 外部 MCP 启动 UI 求解统一走带操作记录、工程核对的 qflux_execute。
                            // 只对含求解启动特征的脚本强制，设置/后处理不受影响。
                            // 原生路径已在上方拦截，这里只处理外部 MCP，避免重复消耗重跑额度。
                            if !native_live && mcp_name.ends_with("__run_qfx_python") {
                                let code = parsed.get("code").and_then(|v| v.as_str()).unwrap_or("");
                                if self.cfg.qflux.live_gui && gui_launches_solver(code) {
                                    return tools::ToolOut {
                                        ok: false,
                                        content: "实时 GUI 求解请改用 qflux_execute，指定 operation_id 并核对当前工程。未提交求解。".into(),
                                    };
                                }
                                if let Some(reason) = self.precheck_solve_gate(code) {
                                    return tools::ToolOut {
                                        ok: false,
                                        content: reason,
                                    };
                                }
                            }
                            let gui_only = native_live || self.cfg.qflux.live_gui;
                            let host_started = std::time::Instant::now();
                            let previous_gui = self.bound_gui_host.clone();
                            let ensured = self.ensure_qflux_target(mcp_name, requested, gui_only);
                            host_ms += host_started.elapsed().as_millis() as u64;
                            if let Err(error) = ensured {
                                // 用户主动取消等待时不按实时目标失败处理，也不弹出「暂停」提示
                                if self.cancel.load(Ordering::SeqCst) {
                                    return tools::ToolOut {
                                        ok: false,
                                        content: "已取消 QFLUX 就绪检查，本次控制操作未执行。"
                                            .into(),
                                    };
                                }
                                live_target_failed = gui_only;
                                return tools::ToolOut {
                                    ok: false,
                                    content: format!("QFLUX 就绪检查未通过：{error:#}"),
                                };
                            }
                            // 自动重连得到的是新空白窗口，不能在新窗口执行发往旧工程的脚本。
                            if gui_only && mcp_name.ends_with("__run_qfx_python")
                                && gui_target_changed(previous_gui.as_deref(), self.bound_gui_host.as_deref())
                            {
                                live_target_failed = true;
                                return tools::ToolOut {
                                    ok: false,
                                    content: "原 GUI 宿主已离线，当前绑定已变化。尚未向新窗口发送脚本，请先重新打开并核对目标工程；若已提交求解，请检查日志和末场，勿重复提交。".into(),
                                };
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
                        let send = |args: &str| self.mcp.call_controlled_timeout(
                            mcp_name, args, Some(&root), Some(&self.cancel), mcp_timeout,
                        );
                        let response = if native_live {
                            let directory = if self.wf.case_dir.trim().is_empty() {
                                PathBuf::from(&self.cfg.workspace).join("_previews")
                            } else {
                                PathBuf::from(&self.wf.case_dir).join("00_agent")
                            }.join("gui_operations");
                            gui_job::execute(
                                &directory, &mcp_args, self.bound_gui_host.as_deref().unwrap_or(""),
                                mcp_timeout, &self.cancel, |line| emit(ToolEv::Log(line)), send,
                            )
                        } else if let Some(receipt) = host::verified_control_receipt(
                            mcp_name, self.cfg.qflux.live_gui, self.bound_gui_host.as_deref(),
                        ) {
                            // ensure_qflux_target 已选择且回读了 GUI，不再让侧车二次启动或选择。
                            Ok((receipt, Vec::new()))
                        } else {
                            send(&mcp_args)
                        };
                        match response {
                            Ok((content, images)) => {
                                produced_images = images.clone();
                                for image in images {
                                    session_events.push(serde_json::json!({
                                        "ts": store::now_text(), "role": "assistant",
                                        "text": format!("![工具结果图片](<{}>)", image.display()),
                                    }));
                                    let _ = self.ev.send(AgentEv::Artifact(image));
                                }
                                let content = if qflux_requires_host(mcp_name)
                                    && (native_live || self.cfg.qflux.live_gui)
                                {
                                    let mut text = format!(
                                        "执行方式：实时 GUI；目标宿主：{}\n{}",
                                        self.bound_gui_host.as_deref().unwrap_or("未绑定"),
                                        content
                                    );
                                    // 自动拉起后的首次调用附上来源说明，供模型判断可继续而非询问用户
                                    if let Some(note) = self.rebind_note.take() {
                                        text = format!("{note}\n{text}");
                                    }
                                    text
                                } else {
                                    content
                                };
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
                timer.outcome(&call.name, &exec_args, result.ok);
                timer.host(std::time::Duration::from_millis(host_ms));
                // 统一做控制字符清洗与 8 KB 上限，避免超长结果污染上下文
                let mut result = tools::ToolOut {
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
                if experience::simulation_action(&call.name, &call.arguments) {
                    experience_records.push(experience::observation(
                        &self.cfg,
                        experience_records.len() + 1,
                        &call.name,
                        result.ok,
                        &result.content,
                    ));
                }
                let artifact_started = std::time::Instant::now();
                let post_changed = crate::progress::finish(
                    &mut self.wf,
                    &call.name,
                    &exec_args,
                    result.ok,
                    &outputs_before,
                    &produced_images,
                );
                if let Err(error) = crate::reuse::checkpoint(
                    &self.cfg,
                    &mut self.wf,
                    verify_tool,
                    result.ok,
                    before_flags,
                    post_changed,
                ) {
                    let _ = self.ev.send(AgentEv::Error(format!(
                        "无法记录验收指纹，需重新验证：{error:#}"
                    )));
                }
                // 在 checkpoint 之后使用实际验收状态；不排队、不执行、不重发任何动作。
                if self.cfg.qflux.live_gui && result.ok && !self.wf.case_dir.is_empty() {
                    let next = match call.name.as_str() {
                        "qflux_execute" => crate::handoff::gui_result(&self.wf, &exec_args, &result.content),
                        "qflux_verify" => crate::handoff::verified(&self.wf),
                        "run_geometry" => crate::handoff::geometry(&self.wf),
                        "write_file" if serde_json::from_str::<serde_json::Value>(&exec_args).ok()
                            .and_then(|a| a["path"].as_str().map(|s| s.to_lowercase().ends_with(".geo")))
                            .unwrap_or(false) => crate::handoff::geometry(&self.wf),
                        _ if before_flags[1] && !self.wf.mesh_done => crate::handoff::resume(&self.wf),
                        _ => None,
                    };
                    if let Some(hint) = next {
                        result.content.push_str(&format!("\n{hint}"));
                    } else if before_flags[1] || call.name == "run_geometry" {
                        if let Some(hint) = prompt::mesh_recheck_hint(&self.cfg, &self.wf) {
                            result.content.push_str(hint);
                        }
                    }
                }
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
                        for note in notes {
                            let _ = self.ev.send(AgentEv::Toast(note));
                        }
                    }
                    self.refresh_system();
                    let _ = self.ev.send(AgentEv::Config(self.cfg.clone()));
                }
                let _ = self
                    .ev
                    .send(AgentEv::Stage(self.wf.stage.label().to_string()));
                self.publish_progress();

                let receipt = context::model_receipt(&call.name, result.ok, &result.content);
                self.history.push(Msg::tool(call, receipt.as_ref()));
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
                let message = format!(
                    "QFLUX 实时操作已暂停，没有切换到后台。{reason}。确认目标窗口及监听后再继续。"
                );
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
                let _ = timer.write(&root, turn_id, last_ctx_chars);
            }
        }
        let _ = self.ev.send(AgentEv::Timing {
            summary: timer.summary(),
        });

        // 一轮含真实仿真操作的任务结束时仅提供提示；此处不调用模型、不写 Skill。
        if !experience_records.is_empty() && !self.cancel.load(Ordering::SeqCst) {
            let root = if !case.is_empty() {
                PathBuf::from(&case)
            } else {
                Config::path()
                    .parent()
                    .unwrap_or(Path::new("."))
                    .join("task-records")
            };
            let recorded = std::fs::create_dir_all(&root)
                .map_err(anyhow::Error::from)
                .and_then(|_| {
                    experience::record_task(
                        &self.cfg,
                        &root,
                        &turn_text,
                        experience_records,
                        terminal_error || last_tool_ok == Some(false),
                        false,
                    )
                });
            match recorded {
                Ok(prompt) => {
                    let _ = self.ev.send(AgentEv::ExperienceReady(prompt));
                }
                Err(error) => {
                    let _ = self.ev.send(AgentEv::Toast(format!(
                        "任务已结束，经验记录未写入：{error:#}"
                    )));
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
}
