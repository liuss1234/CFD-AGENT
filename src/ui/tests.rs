//! 交互回归：真实 egui 布局、发送入队、停止反馈与工作流状态。
//! 测试使用内存通道，不访问模型服务、不运行 CFD 程序、不改本机配置。

use super::*;
use std::sync::mpsc::{channel, Receiver, Sender};

pub(super) fn fixture() -> (App, Receiver<AgentCmd>, Sender<AgentEv>) {
    let (cmd_tx, cmd_rx) = channel();
    let (ev_tx, ev_rx) = channel();
    let cfg = Config::default();
    let app = App {
        board: Default::default(),
        plans: Default::default(),
        draft: cfg.clone(),
        cfg,
        view: View::Chat,
        input: String::new(),
        bubbles: Vec::new(),
        cmd_tx,
        ev_rx,
        cancel: Arc::new(AtomicBool::new(false)),
        busy: false,
        pending: Vec::new(),
        queue_paused: false,
        preview_next: None,
        preview_state: None,
        stage: "待开始".into(),
        collapsed: false,
        about_open: false,
        notice: None,
        notice_queue: Vec::new(),
        test_rx: None,
        startup_notes: Vec::new(),
        config_recovery_confirm: false,
        #[cfg(windows)]
        admin_shell: Default::default(),
        pal: Palette::QFLUX,
        tool_groups_open: Vec::new(),
        process_closed: Vec::new(),
        plan: Vec::new(),
        experience_dialog: None,
        experience_generating: None,
        attachments: Vec::new(),
        pick: None,
        skills: Vec::new(),
        kb_docs: Vec::new(),
        skill_install_input: String::new(),
        skill_job: None,
        polish_job: None,
        diagnostic_rx: None,
        diagnostic_lines: Vec::new(),
        skill_delete_confirm: None,
        prev_view: View::Chat,
        logo: None,
        user_icon: None,
        ext_tab: ExtTab::Skills,
        key_visible: false,
        prev_ctrl_v: false,
        expanded_size: Vec2::new(WIN_W, WIN_H),
        focus_input: false,
        scroll_to_latest: false,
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
        task_panel: Default::default(),
        evidence: None,
        jobs_task: None,
        jobs_pending_stop: None,
        jobs_pending_resolve: None,
        jobs_resolve_reason: String::new(),
        jobs_inspect: None,
        jobs_rx: None,
        kb_docs_rx: None,
        connection_result: None,
        runtime_test_rx: None,
        runtime_test_result: None,
        models_rx: None,
        model_options: Vec::new(),
        stage_notes: Vec::new(),
        live_log: String::new(),
        turn_tools: 0,
        turn_failures: 0,
        last_event_at: None,
        history: Vec::new(),
        history_archived: false,
        history_delete_confirm: None,
        history_job: None,
        history_error: None,
        history_open: None,
        history_msgs: Vec::new(),
        usage: (0, 0, 0, 0),
    };
    (app, cmd_rx, ev_tx)
}

#[test]
fn experience_prompt_does_not_request_a_model_until_user_clicks_organize() {
    let (mut app, commands, _events) = fixture();
    let source = PathBuf::from("isolated-task-evidence.json");
    app.on_event(AgentEv::ExperienceReady(crate::experience::TaskPrompt {
        id: "task-test".into(),
        goal: "核对网格边界".into(),
        evidence: source.clone(),
        target: String::new(),
        dismissed: false,
        saved: false,
    }));
    assert!(
        commands.try_recv().is_err(),
        "任务结束不能自动请求整理或修改 Skill"
    );
    assert!(app
        .bubbles
        .iter()
        .any(|bubble| matches!(bubble, Bubble::Experience(_))));
    app.experience_action(super::experience_ui::ExperienceAction::Generate(
        source.clone(),
        "workflow".into(),
    ));
    assert!(
        matches!(commands.recv().unwrap(),AgentCmd::DraftExperience {source:path,skill} if path==source && skill=="workflow")
    );
    assert!(app.busy && app.experience_dialog.as_ref().unwrap().generating);
}

#[test]
fn latest_archive_is_prioritized_and_old_solver_versions_are_hidden() {
    let (mut app, _, _) = fixture();
    let root = std::env::temp_dir().join(format!(
        "qflux-results-latest-{}-{}",
        std::process::id(),
        crate::run_store::unique_id()
    ));
    let results = root.join("04_results");
    std::fs::create_dir_all(results.join("runs/old")).unwrap();
    std::fs::create_dir_all(results.join("runs/current")).unwrap();
    std::fs::write(results.join("runs/old/old.dat"), "old").unwrap();
    std::fs::write(results.join("old-root.dat"), "legacy").unwrap();
    std::fs::write(results.join("runs/current/current.dat"), "current").unwrap();
    std::fs::write(
        results.join("plot.png"),
        "placeholder for file listing only",
    )
    .unwrap();
    crate::run_store::write_json(
        &results.join("latest.json"),
        &serde_json::json!({"directory":"runs/current"}),
    )
    .unwrap();
    app.case_dir = Some(root);
    app.refresh_results();
    assert!(app.result_files[0].ends_with("current.dat"));
    assert!(app
        .result_files
        .iter()
        .any(|path| path.ends_with("plot.png")));
    assert!(!app
        .result_files
        .iter()
        .any(|path| path.ends_with("old.dat") || path.ends_with("old-root.dat")));
}

pub(super) fn context() -> egui::Context {
    let ctx = egui::Context::default();
    setup_fonts(&ctx);
    apply_style(&ctx, Palette::QFLUX);
    ctx
}

/// 与主窗口相同的页面顺序，返回本帧实际绘制的形状（文字与控件矩形都在内）。
fn frame_shapes(
    app: &mut App,
    ctx: &egui::Context,
    size: Vec2,
    events: Vec<egui::Event>,
) -> Vec<egui::Shape> {
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut example = None;
    let output = ctx.run(input, |ctx| {
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                if matches!(app.view, View::Settings) {
                    app.settings_ui(ui, ctx);
                    return;
                }
                if matches!(app.view, View::Results) {
                    app.results_ui(ui);
                    return;
                }
                // 与生产窗口共用路由，包含中等宽度的侧边导航与桌面助手。
                example = app.screen(ui, ctx);
            });
        app.stop_confirm_dialog(ctx);
        app.resolve_confirm_dialog(ctx);
        app.output_viewer.show_preview(
            ctx,
            &crate::markdown::MdStyle {
                text: app.pal.text,
                muted: app.pal.muted,
                accent: app.pal.accent,
                code_bg: app.pal.input_bg,
                stroke: app.pal.stroke,
                size: 13.0,
            },
        );
    });
    if let Some(text) = example {
        app.insert_example(text);
    }
    output.shapes.into_iter().map(|shape| shape.shape).collect()
}

/// 收集真正绘制的文字矩形，检查按钮是否越界。
fn render(
    app: &mut App,
    ctx: &egui::Context,
    size: Vec2,
    events: Vec<egui::Event>,
) -> Vec<(String, egui::Rect)> {
    let shapes = frame_shapes(app, ctx, size, events);
    fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
        match shape {
            egui::Shape::Text(text) => out.push((
                text.galley.job.text.clone(),
                egui::Rect::from_min_size(text.pos, text.galley.size()),
            )),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, out);
                }
            }
            _ => {}
        }
    }
    let mut text = Vec::new();
    for shape in &shapes {
        collect(shape, &mut text);
    }
    text
}

/// 模拟一次完整点击：先按下再抬起，两帧之间保持指针位置。
fn click(app: &mut App, ctx: &egui::Context, size: Vec2, point: egui::Pos2) {
    for pressed in [true, false] {
        frame_shapes(
            app,
            ctx,
            size,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
}

#[test]
fn api_key_settings_show_an_empty_hint_mask_values_and_clear_only_the_draft() {
    let (mut app, _, _) = fixture();
    app.view = View::Settings;
    let ctx = context();
    let size = Vec2::new(440.0, 700.0);
    render(&mut app, &ctx, size, vec![]);
    let labels = render(&mut app, &ctx, size, vec![]);
    assert!(labels
        .iter()
        .any(|(text, _)| text.contains("请输入自己的 API Key")));
    assert!(!labels.iter().any(|(text, _)| text == "sk-..."));
    app.cfg.llm.api_key = "synthetic-saved-private-value".into();
    app.draft = app.cfg.clone();
    let labels = render(&mut app, &ctx, size, vec![]);
    assert!(!labels
        .iter()
        .any(|(text, _)| text.contains("synthetic-saved-private-value")));
    let point = labels
        .iter()
        .find(|(text, _)| text == "清空")
        .unwrap()
        .1
        .center();
    assert!(point.x < size.x && point.y < size.y);
    for pressed in [true, false] {
        render(
            &mut app,
            &ctx,
            size,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
    assert!(app.draft.llm.api_key.is_empty() && !app.key_visible);
    assert_eq!(
        app.cfg.llm.api_key, "synthetic-saved-private-value",
        "点击清空后须显式保存，不能偷偷改变已保存配置"
    );
}

#[test]
fn running_send_queues_next_message_without_starting_a_second_turn() {
    let (mut app, rx, _events) = fixture();
    app.input = "检查网格".into();
    app.send_input();
    assert!(app.busy);
    assert!(app.input.is_empty());
    app.input = "下一条需求".into();
    app.send_input();
    assert!(app.input.is_empty());
    assert_eq!(app.pending.len(), 1);
    assert_eq!(app.pending[0].text, "下一条需求");
    assert!(matches!(rx.try_recv(), Ok(AgentCmd::User { text, .. }) if text == "检查网格"));
    assert!(rx.try_recv().is_err());
    assert_eq!(app.bubbles.len(), 1);
}

#[test]
fn tool_progress_counts_and_first_failure_are_reported_immediately() {
    let (mut app, _rx, events) = fixture();
    events.send(AgentEv::Busy(true)).unwrap();
    app.pump();
    for name in ["read_file", "run_mesh"] {
        events
            .send(AgentEv::ToolStart {
                name: name.into(),
                detail: String::new(),
                purpose: String::new(),
            })
            .unwrap();
        app.pump();
    }
    assert_eq!(app.turn_tools, 2, "运行中进度要能统计已发起的工具调用");
    assert!(app.last_event_at.is_some(), "收到事件后应刷新静默计时");
    events
        .send(AgentEv::ToolEnd {
            name: "run_mesh".into(),
            ok: false,
            summary: "网格生成失败".into(),
        })
        .unwrap();
    app.pump();
    assert_eq!(app.turn_failures, 1);
    assert!(
        app.bubbles
            .iter()
            .rev()
            .any(|bubble| matches!(bubble, Bubble::Tool(card) if card.expanded && card.status == ToolStatus::Err)),
        "本轮第一次失败应立即展开错误详情"
    );
    assert!(app.notice.as_ref().is_some_and(|(_, _, error)| *error));
}

#[test]
fn queue_dispatches_fifo_only_after_previous_turn_has_finished() {
    let (mut app, rx, events) = fixture();
    app.send_text("当前操作".into(), vec![]);
    app.send_text("后续一".into(), vec![PathBuf::from("a.step")]);
    app.send_text("后续二".into(), vec![]);
    assert!(matches!(rx.recv().unwrap(),AgentCmd::User{text,..} if text=="当前操作"));
    assert!(rx.try_recv().is_err());
    events.send(AgentEv::Busy(false)).unwrap();
    app.pump();
    assert!(
        matches!(rx.recv().unwrap(),AgentCmd::User{text,files,..} if text=="后续一" && files.len()==1)
    );
    assert_eq!(app.pending.len(), 1);
    events.send(AgentEv::Busy(false)).unwrap();
    app.pump();
    assert!(matches!(rx.recv().unwrap(),AgentCmd::User{text,..} if text=="后续二"));
    assert!(rx.try_recv().is_err());
}

#[test]
fn insert_prioritizes_edited_message_preserving_other_queued_work() {
    let (mut app, rx, events) = fixture();
    app.send_text("旧操作".into(), vec![]);
    rx.recv().unwrap();
    app.send_text("普通排队".into(), vec![]);
    app.preview_next = Some(true);
    app.send_text("立即修改".into(), vec![]);
    app.pending[1].text = "入口加密到 1 mm".into();
    app.insert_pending(1);
    assert!(app.stopping && app.cancel.load(Ordering::SeqCst));
    assert!(rx.try_recv().is_err(), "旧操作未确认结束，不能启动新操作");
    events
        .send(AgentEv::TurnFinished {
            failed: true,
            interrupted: true,
        })
        .unwrap();
    events.send(AgentEv::Busy(false)).unwrap();
    app.pump();
    assert!(
        matches!(rx.recv().unwrap(),AgentCmd::User{text,preview,..} if text=="入口加密到 1 mm" && preview==Some(true))
    );
    assert_eq!(app.pending[0].text, "普通排队");
}

/// 用户主动停止仍暂停队列；普通轮次失败不再暂停，队列继续派发下一条
#[test]
fn stop_pauses_queue_but_turn_failure_keeps_dispatching() {
    let (mut app, rx, events) = fixture();
    app.send_text("开始".into(), vec![]);
    rx.recv().unwrap();
    app.send_text("待执行".into(), vec![]);
    app.stop();
    events.send(AgentEv::Busy(false)).unwrap();
    app.pump();
    assert!(app.queue_paused && !app.busy && app.pending.len() == 1);
    assert!(rx.try_recv().is_err());

    // 手动继续后，上一轮以失败结束不应再次暂停队列
    app.queue_paused = false;
    app.dispatch_pending();
    rx.recv().unwrap();
    app.send_text("后续".into(), vec![]);
    events
        .send(AgentEv::TurnFinished {
            failed: true,
            interrupted: false,
        })
        .unwrap();
    events.send(AgentEv::Busy(false)).unwrap();
    app.pump();
    assert!(!app.queue_paused, "普通失败不再自动暂停队列");
    assert_eq!(app.pending.len(), 0);
    assert!(matches!(rx.recv().unwrap(),AgentCmd::User{text,..} if text=="后续"));
}

#[test]
fn queue_does_not_cross_case_boundaries_or_send_empty_edited_message() {
    let (mut app, rx, _) = fixture();
    app.case_dir = Some(PathBuf::from("case-a"));
    app.busy = true;
    app.send_text("在 A 中划网格".into(), vec![]);
    app.case_dir = Some(PathBuf::from("case-b"));
    app.busy = false;
    app.dispatch_pending();
    assert!(app.queue_paused && rx.try_recv().is_err());
    app.case_dir = Some(PathBuf::from("case-a"));
    app.queue_paused = false;
    app.pending[0].text.clear();
    app.dispatch_pending();
    assert!(app.queue_paused && rx.try_recv().is_err());
}

#[test]
fn busy_composer_and_queue_controls_fit_the_smallest_supported_window() {
    let (mut app, _rx, _) = fixture();
    let ctx = context();
    app.busy = true;
    app.input = "修改入口尺寸".into();
    // 长模型名曾把三列下拉框撑宽，进而把输入卡片和底部按钮挤出窗口。
    app.cfg.llm.model = "deepseek-v4-flash-261017".into();
    for index in 0..5 {
        app.send_text(format!("排队消息 {index}"), vec![]);
    }
    for size in [Vec2::new(440.0, 600.0), Vec2::new(440.0, 744.0)] {
        render(&mut app, &ctx, size, vec![]);
        let labels = render(&mut app, &ctx, size, vec![]);
        for name in ["加入队列", "↪", "停止", "暂停队列"] {
            let rect = labels
                .iter()
                .find(|(label, _)| label == name)
                .unwrap_or_else(|| panic!("未绘制 {name}"))
                .1;
            assert!(
                rect.min.x >= 0.0
                    && rect.max.x <= size.x
                    && rect.min.y >= 0.0
                    && rect.max.y <= size.y,
                "{name}: {rect:?}"
            );
        }
        // 任何文字（含截断后的下拉框与提示）都不应超出窗口右边界。
        for (label, rect) in &labels {
            assert!(
                rect.right() <= size.x + 1.0,
                "文字 {label:?} 越界: {rect:?}, size={size:?}"
            );
        }
    }
}

#[test]
fn disconnected_send_keeps_text_and_attachments() {
    let (mut app, rx, _events) = fixture();
    drop(rx);
    app.input = "保留我的输入".into();
    app.attachments.push(PathBuf::from("mesh.msh"));
    app.send_input();
    assert_eq!(app.input, "保留我的输入");
    assert_eq!(app.attachments.len(), 1);
    assert!(!app.busy);
    assert!(app.bubbles.is_empty());
    assert!(app.notice.as_ref().unwrap().2);
}

#[test]
fn stop_waits_for_worker_acknowledgment() {
    let (mut app, _rx, _events) = fixture();
    app.send_text("开始".into(), Vec::new());
    app.stop();
    assert!(app.busy && app.stopping);
    assert!(app.cancel.load(Ordering::SeqCst));
    app.on_event(AgentEv::Busy(false));
    assert!(!app.busy && !app.stopping);
}

#[test]
fn direct_solve_displays_prerequisites_without_changing_validation_flags() {
    let (mut app, _rx, _events) = fixture();
    app.on_event(AgentEv::Stage("求解计算".into()));
    app.on_event(AgentEv::Progress([false, false, true, false]));
    assert_eq!(app.completed_stages, [false, false, true, false]);
    assert_eq!(app.display_completed_stages(), [true, true, true, false]);
}

#[test]
fn project_history_has_one_plans_entry_across_layouts() {
    let (mut app, _rx, _events) = fixture();
    let ctx = context();
    app.view = View::History;
    for width in [560.0, 760.0, 1280.0, 440.0] {
        app.board.browser.tools = false;
        let size = Vec2::new(width, 780.0);
        render(&mut app, &ctx, size, Vec::new());
        let labels = render(&mut app, &ctx, size, Vec::new());
        for required in ["项目", "更多", "工作台"] {
            assert!(
                labels.iter().any(|(s, _)| s == required),
                "{required}, width={width}"
            );
        }
        assert!(!labels
            .iter()
            .any(|(s, _)| matches!(s.as_str(), "方案草稿" | "任务中心" | "经验库" | "作业管理")));
        app.board.browser.tools = true;
        let expected = "方案草稿";
        let size = Vec2::new(width, 780.0);
        render(&mut app, &ctx, size, Vec::new());
        let labels = render(&mut app, &ctx, size, Vec::new());
        let entries: Vec<_> = labels
            .iter()
            .map(|(label, _)| label.as_str())
            .filter(|s| matches!(*s, "方案" | "方案草稿"))
            .collect();
        assert_eq!(entries, [expected], "width={width}");
    }
}

#[test]
fn controls_stay_visible_at_supported_window_sizes() {
    let (mut app, _rx, _events) = fixture();
    let ctx = context();
    // 多附件、长输入、长日志与运行/停止状态同时出现时，也不应挤掉主操作。
    app.input = "很长的参数说明，边界条件与网格要求。\n".repeat(60);
    for i in 0..8 {
        app.attachments
            .push(PathBuf::from(format!("很长的几何附件名称-{i}.step")));
    }
    for (size, busy, stopping, action) in [
        (Vec2::new(440.0, 600.0), false, false, "发送"),
        (Vec2::new(560.0, 780.0), true, false, "停止"),
        (Vec2::new(880.0, 900.0), true, true, "正在停止…"),
    ] {
        app.busy = busy;
        app.stopping = stopping;
        app.live_log = "日志".repeat(300);
        render(&mut app, &ctx, size, Vec::new());
        let labels = render(&mut app, &ctx, size, Vec::new());
        for required in [
            action,
            if size.x < 760.0 {
                "对话"
            } else {
                "返回工作台"
            },
            "项目",
            "工作台",
            "设置",
            "收起",
            "＋ 附件",
        ] {
            let rect = labels
                .iter()
                .find(|(label, _)| label == required)
                .unwrap_or_else(|| panic!("未绘制 {required}, size={size:?}"))
                .1;
            assert!(
                rect.left() >= -1.0
                    && rect.right() <= size.x + 1.0
                    && rect.top() >= 0.0
                    && rect.bottom() <= size.y,
                "按钮 {required} 越界: {rect:?}, size={size:?}"
            );
        }
    }
}

/// 折叠态在空闲/运行/停止三种状态下都要显示阶段、状态与展开/关闭按钮，且不越界。
#[test]
fn collapsed_bar_keeps_stage_status_and_controls_in_all_states() {
    let (mut app, _, _) = fixture();
    let ctx = context();
    let size = Vec2::new(COLLAPSED_W, COLLAPSED_H);
    for (busy, stopping, stage, status) in [
        (false, false, "待开始", "就绪"),
        (true, false, "网格划分", "运行中"),
        (true, true, "求解计算", "停止中"),
    ] {
        app.busy = busy;
        app.stopping = stopping;
        app.stage = stage.into();
        app.collapsed = true;
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let output = ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| app.collapsed_ui(ui, ctx));
        });
        fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
            match shape {
                egui::Shape::Text(text) => out.push((
                    text.galley.job.text.clone(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                )),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, out);
                    }
                }
                _ => {}
            }
        }
        let mut labels = Vec::new();
        for shape in output.shapes {
            collect(&shape.shape, &mut labels);
        }
        for required in [status, stage, "展开", "×"] {
            let rect = labels
                .iter()
                .find(|(label, _)| label == required)
                .unwrap_or_else(|| panic!("折叠态未绘制 {required}（状态 {status}）"))
                .1;
            assert!(
                rect.left() >= -1.0
                    && rect.right() <= size.x + 1.0
                    && rect.top() >= 0.0
                    && rect.bottom() <= size.y,
                "折叠态 {required} 越界: {rect:?}, size={size:?}"
            );
        }
    }
}

#[test]
fn empty_streaming_messages_do_not_push_the_answer_down() {
    let (mut app, _rx, _events) = fixture();
    let ctx = context();
    app.bubbles.push(Bubble::User {
        text: "继续".into(),
        files: vec![],
    });
    app.bubbles.push(Bubble::Assistant {
        text: "可见结果".into(),
        process: false,
    });
    let size = Vec2::new(WIN_W, WIN_H);
    render(&mut app, &ctx, size, vec![]);
    let baseline = render(&mut app, &ctx, size, vec![])
        .into_iter()
        .find(|(label, _)| label == "可见结果")
        .unwrap()
        .1;
    // 模拟多轮工具调用之间尚未产生正文的流式占位消息。
    for _ in 0..20 {
        app.bubbles.insert(
            1,
            Bubble::Assistant {
                text: " \n\t".into(),
                process: false,
            },
        );
    }
    render(&mut app, &ctx, size, vec![]);
    let after = render(&mut app, &ctx, size, vec![])
        .into_iter()
        .find(|(label, _)| label == "可见结果")
        .unwrap()
        .1;
    assert!(
        (after.top() - baseline.top()).abs() < 1.0,
        "空占位消息不应占用对话区高度"
    );
}

#[test]
fn failed_tool_is_visible_when_process_is_collapsed() {
    let (mut app, _rx, _events) = fixture();
    let ctx = context();
    app.bubbles.push(Bubble::Tool(ToolCard {
        name: "run_mesh".into(),
        purpose: String::new(),
        detail: String::new(),
        logs: vec!["failed mesh".into()],
        status: ToolStatus::Err,
        summary: "网格文件缺失".into(),
        expanded: false,
    }));
    let labels = render(&mut app, &ctx, Vec2::new(WIN_W, WIN_H), Vec::new());
    assert!(labels.iter().any(|(text, _)| text == "失败"));
    assert!(labels.iter().any(|(text, _)| text == "网格文件缺失"));
}

#[test]
fn process_can_be_collapsed_without_hiding_final_answer() {
    let (mut app, _rx, _events) = fixture();
    let ctx = context();
    let size = Vec2::new(WIN_W, WIN_H);
    app.bubbles.push(Bubble::User {
        text: "跑一遍".into(),
        files: vec![],
    });
    app.bubbles.push(Bubble::Assistant {
        text: "先建立几何".into(),
        process: true,
    });
    app.bubbles.push(Bubble::Tool(ToolCard {
        name: "run_mesh".into(),
        purpose: String::new(),
        detail: String::new(),
        logs: Vec::new(),
        status: ToolStatus::Ok,
        summary: "网格已完成".into(),
        expanded: false,
    }));
    app.bubbles.push(Bubble::Assistant {
        text: "最终结论".into(),
        process: false,
    });

    // 默认展开：过程内容与开关同时可见
    let labels = render(&mut app, &ctx, size, Vec::new());
    assert!(labels.iter().any(|(t, _)| t.contains("收起过程 · 2 项")));
    assert!(labels.iter().any(|(t, _)| t.contains("先建立几何")));
    assert!(labels.iter().any(|(t, _)| t.contains("网格已完成")));

    // 手动收起：过程隐藏，最终回答保留
    app.process_closed.push(1);
    let labels = render(&mut app, &ctx, size, Vec::new());
    assert!(labels.iter().any(|(t, _)| t.contains("展开过程 · 2 项")));
    assert!(!labels.iter().any(|(t, _)| t.contains("先建立几何")));
    assert!(!labels.iter().any(|(t, _)| t.contains("网格已完成")));
    assert!(labels.iter().any(|(t, _)| t.contains("最终结论")));

    // 再次展开：过程恢复
    app.process_closed.clear();
    let labels = render(&mut app, &ctx, size, Vec::new());
    assert!(labels.iter().any(|(t, _)| t.contains("先建立几何")));
}

#[test]
fn plan_is_visible_and_update_plan_does_not_create_tool_card() {
    let (mut app, _rx, events) = fixture();
    let ctx = context();
    let size = Vec2::new(WIN_W, WIN_H);
    app.bubbles.push(Bubble::User {
        text: "跑一遍".into(),
        files: vec![],
    });
    app.bubbles.push(Bubble::Assistant {
        text: "开始执行".into(),
        process: false,
    });
    events.send(AgentEv::Busy(true)).unwrap();
    events
        .send(AgentEv::Plan(vec![
            PlanStep {
                title: "建立几何".into(),
                status: PlanStatus::Done,
            },
            PlanStep {
                title: "划分网格".into(),
                status: PlanStatus::Active,
            },
            PlanStep {
                title: "求解计算".into(),
                status: PlanStatus::Pending,
            },
        ]))
        .unwrap();
    // 计划工具本身不应计入工具调用，也不应生成工具卡片
    events
        .send(AgentEv::ToolStart {
            name: "update_plan".into(),
            detail: String::new(),
            purpose: "更新进度".into(),
        })
        .unwrap();
    app.pump();
    assert_eq!(app.plan.len(), 3);
    assert_eq!(app.turn_tools, 0, "update_plan 不是真实执行工具");
    assert!(
        !app.bubbles
            .iter()
            .any(|bubble| matches!(bubble, Bubble::Tool(_))),
        "update_plan 不应生成工具卡片"
    );
    let labels = render(&mut app, &ctx, size, Vec::new());
    assert!(labels.iter().any(|(t, _)| t.contains("执行计划 · 1/3")));
    assert!(labels.iter().any(|(t, _)| t.contains("划分网格（进行中）")));
    assert!(labels.iter().any(|(t, _)| t.contains("求解计算")));
}

#[test]
fn tool_card_shows_purpose_under_title() {
    let (mut app, _rx, _events) = fixture();
    let ctx = context();
    app.bubbles.push(Bubble::User {
        text: "跑一遍".into(),
        files: vec![],
    });
    app.bubbles.push(Bubble::Tool(ToolCard {
        name: "run_mesh".into(),
        purpose: "检查四面体网格能否成功生成".into(),
        detail: String::new(),
        logs: Vec::new(),
        status: ToolStatus::Ok,
        summary: "网格已完成".into(),
        expanded: false,
    }));
    let labels = render(&mut app, &ctx, Vec2::new(WIN_W, WIN_H), Vec::new());
    assert!(labels
        .iter()
        .any(|(t, _)| t.contains("目的：检查四面体网格能否成功生成")));
}

#[test]
fn clicking_example_fills_draft_without_enqueuing_task() {
    let (mut app, rx, _events) = fixture();
    let ctx = context();
    let size = Vec2::new(WIN_W, WIN_H);
    app.input = "保留已有参数".into();
    render(&mut app, &ctx, size, Vec::new());
    let labels = render(&mut app, &ctx, size, Vec::new());
    let point = labels
        .iter()
        .find(|(text, _)| text == "建立翼型几何，导出 STEP")
        .unwrap()
        .1
        .center();
    for pressed in [true, false] {
        render(
            &mut app,
            &ctx,
            size,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    assert!(app.input.starts_with("保留已有参数"));
    assert!(app.input.contains("新建案例 naca0012"));
    assert!(rx.try_recv().is_err());
    assert!(!app.busy);
}

#[test]
fn ctrl_enter_submits_once_from_editor() {
    let (mut app, rx, _events) = fixture();
    let ctx = context();
    let size = Vec2::new(WIN_W, WIN_H);
    app.focus_input = true;
    app.input = "网格检查".into();
    render(&mut app, &ctx, size, Vec::new());
    render(&mut app, &ctx, size, Vec::new());
    render(
        &mut app,
        &ctx,
        size,
        vec![egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        }],
    );
    assert!(matches!(rx.try_recv(), Ok(AgentCmd::User { text, .. }) if text == "网格检查"));
    assert!(rx.try_recv().is_err());
    assert!(app.input.is_empty());
    assert!(app.busy);
}

#[test]
fn stage_bar_completes_all_prerequisites_as_confirmed() {
    let (mut app, _commands, _events) = fixture();
    for (stage, expected) in [
        ("几何建模", [false, false, false, false]),
        ("网格划分", [true, false, false, false]),
        ("求解计算", [true, true, false, false]),
        ("后处理", [true, true, true, false]),
        ("已完成", [true, true, true, true]),
    ] {
        app.on_event(AgentEv::Stage(stage.into()));
        assert_eq!(app.display_completed_stages(), expected);
        assert_eq!(app.completed_stages, [false; 4]);
    }
}

#[test]
fn failed_step_keeps_current_stage_and_later_steps_stay_off() {
    let (mut app, _commands, _events) = fixture();
    app.on_event(AgentEv::Progress([true, false, false, false]));
    app.on_event(AgentEv::Stage("网格划分".into()));
    assert_eq!(app.display_completed_stages(), [true, false, false, false]);
    // 历史标记中混入后序完成也不能提前点亮：后续环节必须等前面全完成
    app.on_event(AgentEv::Progress([true, false, true, true]));
    assert_eq!(app.display_completed_stages(), [true, false, false, false]);
    // 工具失败只记录红点，不清空当前正在使用的环节
    app.on_event(AgentEv::Stage("已失败".into()));
    assert_eq!(app.stage, "网格划分");
    assert_eq!(app.display_completed_stages(), [true, false, false, false]);
}

#[test]
fn answer_renders_table_headers_emphasis_and_copy_actions() {
    let (mut app, _commands, _events) = fixture();
    let ctx = context();
    app.bubbles.push(Bubble::Assistant { text: "## 关键结果\n> **求解未收敛**\n\n| 指标 | 判定 |\n| --- | --- |\n| 最大残差 | 未达标 |\n\n```python\nprint('check')\n```".into(), process: false });
    render(&mut app, &ctx, Vec2::new(WIN_W, WIN_H), Vec::new());
    let labels = render(&mut app, &ctx, Vec2::new(WIN_W, WIN_H), Vec::new());
    for required in [
        "关键结果",
        "求解未收敛",
        "指标",
        "判定",
        "复制表格",
        "复制代码",
        "复制回答",
    ] {
        assert!(
            labels.iter().any(|(label, _)| label == required),
            "缺少渲染元素 {required}"
        );
    }
    assert!(!labels.iter().any(|(label, _)| label.contains("| --- |")));
}

#[test]
fn results_page_finds_nested_archived_files_only() {
    let (mut app, _commands, _events) = fixture();
    let root = std::env::temp_dir().join(format!("agent-results-{}", std::process::id()));
    std::fs::create_dir_all(root.join("04_results/plots")).unwrap();
    std::fs::write(root.join("04_results/report.md"), "# 结果").unwrap();
    std::fs::write(root.join("04_results/plots/image.png"), "placeholder").unwrap();
    std::fs::write(root.join("geometry.py"), "do not list").unwrap();
    app.case_dir = Some(root.clone());
    app.refresh_results();
    assert_eq!(app.result_files.len(), 2);
    assert!(app
        .result_files
        .iter()
        .all(|p| p.starts_with(root.join("04_results"))));
    for file in &app.result_files {
        std::fs::remove_file(file).unwrap();
    }
    std::fs::remove_file(root.join("geometry.py")).unwrap();
    std::fs::remove_dir(root.join("04_results/plots")).unwrap();
    std::fs::remove_dir(root.join("04_results")).unwrap();
    std::fs::remove_dir(root).unwrap();
}

#[test]
fn local_markdown_file_can_be_opened_in_rich_preview() {
    let (mut app, _commands, _events) = fixture();
    let ctx = context();
    let size = Vec2::new(WIN_W, WIN_H);
    let path = std::env::temp_dir().join(format!("agent-rich-preview-{}.md", std::process::id()));
    std::fs::write(
        &path,
        "## 检查报告\n| 指标 | 结果 |\n| --- | --- |\n| 连续性 | 未达标 |\n",
    )
    .unwrap();
    app.bubbles.push(Bubble::Assistant {
        text: format!("[检查报告](<{}>)", path.display()),
        process: false,
    });
    render(&mut app, &ctx, size, Vec::new());
    let labels = render(&mut app, &ctx, size, Vec::new());
    let point = labels
        .iter()
        .find(|(label, _)| label == "预览")
        .unwrap()
        .1
        .center();
    for pressed in [true, false] {
        render(
            &mut app,
            &ctx,
            size,
            vec![
                egui::Event::PointerMoved(point),
                egui::Event::PointerButton {
                    pos: point,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
    }
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        let labels = render(&mut app, &ctx, size, Vec::new());
        if labels.iter().any(|(label, _)| label == "指标") {
            assert!(labels.iter().any(|(label, _)| label == "结果预览"));
            break;
        }
        assert!(
            Instant::now() < deadline,
            "Markdown 文件未在结果预览中显示表格"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    std::fs::remove_file(path).unwrap();
}

#[test]
fn switching_case_drops_previous_results_list() {
    let (mut app, _commands, _events) = fixture();
    app.case_dir = Some(PathBuf::from("previous-case"));
    app.result_files
        .push(PathBuf::from("previous-case/04_results/old.csv"));
    app.on_event(AgentEv::CaseDir("current-case".into()));
    assert!(app.result_files.is_empty());
    assert_eq!(app.case_dir, Some(PathBuf::from("current-case")));
}

#[test]
fn table_cells_are_vertically_centered_and_numeric_columns_align_right() {
    let (mut app, _commands, _events) = fixture();
    let ctx = context();
    app.bubbles.push(Bubble::Assistant { process:false, text:"| 项目 | 数值 |\n| --- | ---: |\n| 简短说明 | 1.2 |\n| 第一行说明<br>第二行说明<br>第三行说明 | 125.30 |".into() });
    render(&mut app, &ctx, Vec2::new(560.0, 900.0), Vec::new());
    let labels = render(&mut app, &ctx, Vec2::new(560.0, 900.0), Vec::new());
    let rect = |name: &str| {
        labels
            .iter()
            .find(|(label, _)| label == name)
            .unwrap_or_else(|| panic!("缺少 {name}"))
            .1
    };
    assert!((rect("简短说明").center().y - rect("1.2").center().y).abs() < 1.0);
    assert!(
        (rect("第一行说明\n第二行说明\n第三行说明").center().y - rect("125.30").center().y).abs()
            < 1.0
    );
    assert!((rect("1.2").right() - rect("125.30").right()).abs() < 1.0);
    assert!((rect("数值").right() - rect("125.30").right()).abs() < 1.0);
}

/// 设置页「知识库」总开关必须能被真实点击切换，且只改草稿、不偷偷写入已保存配置。
#[test]
fn kb_master_switch_toggles_draft_state_on_click() {
    let (mut app, _, _) = fixture();
    app.view = View::Settings;
    let ctx = context();
    // 设置页内容较长，用足够高的窗口保证页签与开关都落在可点击区域。
    let size = Vec2::new(520.0, 2400.0);

    // 1) 点击「知识库」页签
    let labels = render(&mut app, &ctx, size, Vec::new());
    let tab = labels
        .iter()
        .find(|(text, _)| text == "知识库")
        .expect("未绘制知识库页签")
        .1
        .center();
    click(&mut app, &ctx, size, tab);
    assert!(app.ext_tab == ExtTab::Kb, "点击后应切到知识库页签");

    // 2) 定位「启用本地知识库」同一行的自绘开关（固定 34×18）
    let shapes = frame_shapes(&mut app, &ctx, size, Vec::new());
    fn collect(
        shape: &egui::Shape,
        texts: &mut Vec<(String, egui::Rect)>,
        rects: &mut Vec<egui::Rect>,
    ) {
        match shape {
            egui::Shape::Text(text) => texts.push((
                text.galley.job.text.clone(),
                egui::Rect::from_min_size(text.pos, text.galley.size()),
            )),
            egui::Shape::Rect(rect) => rects.push(rect.rect),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect(shape, texts, rects);
                }
            }
            _ => {}
        }
    }
    let (mut texts, mut rects) = (Vec::new(), Vec::new());
    for shape in &shapes {
        collect(shape, &mut texts, &mut rects);
    }
    let row = texts
        .iter()
        .find(|(text, _)| text == "启用本地知识库")
        .expect("未绘制总开关标题")
        .1;
    let switch = rects
        .iter()
        .find(|rect| {
            (rect.width() - 34.0).abs() < 1.0
                && (rect.height() - 18.0).abs() < 1.0
                && (rect.center().y - row.center().y).abs() < 14.0
        })
        .expect("未找到总开关控件");

    // 3) 点击开启，再点击关闭
    assert!(!app.draft.kb_enabled, "默认应为关闭");
    click(&mut app, &ctx, size, switch.center());
    assert!(app.draft.kb_enabled, "第一次点击应开启知识库");
    click(&mut app, &ctx, size, switch.center());
    assert!(!app.draft.kb_enabled, "第二次点击应关闭知识库");
    assert!(
        !app.cfg.kb_enabled,
        "未保存时不能改变已保存配置，避免点击即生效"
    );
}
/// 等待后台任务列表读取完成（refresh_jobs 已改为后台线程）。
fn sync_jobs(app: &mut App) {
    for _ in 0..500 {
        app.poll_jobs_list();
        if app.jobs_rx.is_none() {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("任务列表后台读取超时");
}

/// 合成一个带任务记录的工作区：worker_live 决定记录是否被视为「求解中」。
fn job_workspace(id: &str, state: &str, worker_live: bool) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "qflux-jobs-ui-{}-{}",
        std::process::id(),
        crate::run_store::unique_id()
    ));
    let dir = root
        .join("03_project")
        .join("qflux_runs")
        .join(format!("job-{id}"));
    std::fs::create_dir_all(&dir).unwrap();
    crate::run_store::write_json(
        &dir.join("state.json"),
        &serde_json::json!({
            "job_id": id,
            "directory": dir,
            "state": state,
            "pid": 4294967294u32,
            "worker_pid": if worker_live { std::process::id() } else { 4294967293u32 },
            "submitted": "2026-12-15 09:00:00",
            "token": "ui-secret-token",
        }),
    )
    .unwrap();
    std::fs::write(
        dir.join("region-00-Residual.dat"),
        "#iter continuity\n10 1e-3\n",
    )
    .unwrap();
    root
}

#[test]
fn results_jobs_panel_shows_empty_state_mode_hint_and_no_submit_entry() {
    let (mut app, _, _) = fixture();
    app.view = View::Results;
    let ctx = context();
    let size = Vec2::new(440.0, 700.0);
    let labels = render(&mut app, &ctx, size, vec![]);
    assert!(labels
        .iter()
        .any(|(text, _)| text.contains("请先创建或恢复案例")));
    assert!(!labels.iter().any(|(text, _)| text == "提交任务"));

    let root = job_workspace("none", "finished", false);
    std::fs::remove_dir_all(root.join("03_project")).unwrap();
    app.case_dir = Some(root.clone());
    app.cfg.qflux.live_gui = true;
    app.refresh_jobs(true);
    sync_jobs(&mut app);
    let labels = render(&mut app, &ctx, size, vec![]);
    assert!(labels
        .iter()
        .any(|(text, _)| text.contains("暂无离线求解任务")));
    assert!(
        labels
            .iter()
            .any(|(text, _)| text.contains("实时操作 QFLUX 窗口")),
        "实时模式必须给出与设置项同名的引导"
    );
    assert!(!labels.iter().any(|(text, _)| text == "提交任务"));
    for (text, rect) in &labels {
        assert!(rect.right() <= size.x + 1.0, "文字 {text:?} 越界: {rect:?}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn results_jobs_panel_lists_status_pid_and_residual() {
    let (mut app, _, _) = fixture();
    let root = job_workspace("run1", "running", true);
    app.case_dir = Some(root.clone());
    app.view = View::Results;
    app.refresh_jobs(true);
    sync_jobs(&mut app);
    assert_eq!(app.jobs.len(), 1);
    let ctx = context();
    let size = Vec2::new(440.0, 700.0);
    let labels = render(&mut app, &ctx, size, vec![]);
    let all = labels
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all.contains("run1"), "{all}");
    assert!(all.contains("求解中"), "{all}");
    assert!(all.contains("PID："), "{all}");
    assert!(all.contains("最新残差"), "{all}");
    assert!(all.contains("1.000e-3"), "{all}");
    for (text, rect) in &labels {
        assert!(rect.right() <= size.x + 1.0, "文字 {text:?} 越界: {rect:?}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn jobs_auto_refresh_stops_after_leaving_results_page() {
    let (mut app, _, _) = fixture();
    let root = job_workspace("live1", "running", true);
    app.case_dir = Some(root.clone());
    app.view = View::Results;
    app.refresh_jobs(true);
    sync_jobs(&mut app);
    let ctx = context();
    let size = Vec2::new(440.0, 700.0);
    let before = app.jobs_refresh_count;
    // 结果页可见时：2 秒节流内最多再刷新一次。
    render(&mut app, &ctx, size, vec![]);
    render(&mut app, &ctx, size, vec![]);
    let on_results = app.jobs_refresh_count - before;
    assert!(on_results <= 1, "自动刷新必须受 2 秒节流约束：{on_results}");
    // 离开结果页后不再触发自动刷新。
    app.view = View::Chat;
    let left = app.jobs_refresh_count;
    render(&mut app, &ctx, size, vec![]);
    render(&mut app, &ctx, size, vec![]);
    assert_eq!(app.jobs_refresh_count, left, "离开结果页后不得继续自动刷新");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn abnormal_jobs_show_warning_inspect_detail_and_reason_validation() {
    let (mut app, _, _) = fixture();
    let root = job_workspace("ghost", "unknown", false);
    app.case_dir = Some(root.clone());
    app.view = View::Results;
    app.refresh_jobs(true);
    sync_jobs(&mut app);
    assert_eq!(app.jobs[0].state, "unknown");
    let ctx = context();
    let size = Vec2::new(440.0, 700.0);
    let labels = render(&mut app, &ctx, size, vec![]);
    let all = labels
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all.contains("状态不明（需核查）"), "{all}");
    assert!(all.contains("核查"), "{all}");
    assert!(all.contains("标记为失败（保留产物）"), "{all}");
    assert!(all.contains("状态异常"), "{all}");

    // 核查详情只读且可展示关键字段。
    app.jobs_inspect = Some((
        "ghost".into(),
        crate::solver_job::inspect(&root, "ghost").map_err(|error| format!("{error:#}")),
    ));
    let labels = render(&mut app, &ctx, size, vec![]);
    let detail = labels
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(detail.contains("监督进程"), "{detail}");
    assert!(detail.contains("stdout.log"), "{detail}");
    assert!(
        !detail.contains("ui-secret-token"),
        "核查详情不得输出 token"
    );

    // 原因必填且限制 1-200 字。
    assert!(!super::jobs::resolve_reason_valid(""));
    assert!(!super::jobs::resolve_reason_valid("   "));
    assert!(super::jobs::resolve_reason_valid("求解进程异常退出"));
    assert!(!super::jobs::resolve_reason_valid(&"长".repeat(201)));
    assert!(super::jobs::resolve_reason_valid(&"长".repeat(200)));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn ui_stop_action_uses_background_task_and_writes_cancelled() {
    let (mut app, _, _) = fixture();
    let root = job_workspace("stop1", "running", false);
    app.case_dir = Some(root.clone());
    app.refresh_jobs(true);
    sync_jobs(&mut app);
    app.spawn_job_action("stop", "stop1".into(), String::new());
    let rx = app.jobs_task.take().expect("应启动后台中止任务");
    let message = rx
        .recv_timeout(Duration::from_secs(10))
        .expect("中止任务必须有回执")
        .expect("合成任务应可中止");
    assert!(message.contains("已中止"), "{message}");
    let detail = crate::solver_job::inspect(&root, "stop1").unwrap();
    assert_eq!(detail["state"], "cancelled");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn long_job_ids_are_truncated_and_fit_the_minimum_width() {
    let (mut app, _, _) = fixture();
    let long_id = "j".repeat(64);
    let root = job_workspace(&long_id, "unknown", false);
    app.case_dir = Some(root.clone());
    app.view = View::Results;
    app.refresh_jobs(true);
    sync_jobs(&mut app);
    let ctx = context();
    let size = Vec2::new(440.0, 700.0);
    let labels = render(&mut app, &ctx, size, vec![]);
    assert!(
        labels.iter().any(|(text, _)| text.contains("…")),
        "超长 job_id 应截断显示"
    );
    for (text, rect) in &labels {
        assert!(rect.right() <= size.x + 1.0, "文字 {text:?} 越界: {rect:?}");
    }
    std::fs::remove_dir_all(root).unwrap();
}

/// 中止弹窗在后台执行期间必须显示「正在中止…」，而不是立即消失。
#[test]
fn stop_dialog_shows_progress_while_abort_is_running() {
    let (mut app, _, _) = fixture();
    let root = job_workspace("busy1", "running", false);
    app.case_dir = Some(root.clone());
    app.view = View::Results;
    app.refresh_jobs(true);
    sync_jobs(&mut app);
    app.jobs_pending_stop = Some("busy1".into());
    let ctx = context();
    let size = Vec2::new(440.0, 700.0);
    // 弹窗首帧只做布局测量，第二帧才绘制内容。
    render(&mut app, &ctx, size, vec![]);
    let labels = render(&mut app, &ctx, size, vec![]);
    let all = labels
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all.contains("确认中止任务"), "{all}");
    assert!(all.contains("不删除结果"), "{all}");
    assert!(!all.contains("正在中止…"), "确认前不应显示执行中：{all}");
    // 模拟后台中止正在进行：弹窗保留并提示进度。
    let (tx, rx) = std::sync::mpsc::channel();
    app.jobs_task = Some(rx);
    let labels = render(&mut app, &ctx, size, vec![]);
    let all = labels
        .iter()
        .map(|(text, _)| text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(all.contains("正在中止…"), "{all}");
    assert_eq!(
        app.jobs_pending_stop.as_deref(),
        Some("busy1"),
        "执行期间保留弹窗"
    );
    drop(tx);
    std::fs::remove_dir_all(root).unwrap();
}

#[path = "task_panel_tests.rs"]
mod task_panel_tests;
