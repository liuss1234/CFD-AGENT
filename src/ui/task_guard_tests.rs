//! T02-R1 常规回归。只用独立夹具与内存通道；可打开弹窗，不点击执行确认。
use super::*;
use crate::ui::jobs::Action;
use std::sync::mpsc::channel;

const LIMIT: Duration = Duration::from_secs(15);
const JOB: &str = "03_project/qflux_runs/job-1";
const RESOLVE: &str = "标记为失败（保留产物）";
const SIZE: Vec2 = Vec2::new(880., 720.);

fn setup(state: &str) -> (Case, App, egui::Context) {
    let case = Case(job_workspace("1", state, state == "running"));
    let (mut app, _, _) = fixture();
    show(&mut app, &case.0);
    (case, app, context())
}

fn choose(app: &mut App, ctx: &egui::Context, label: &str) {
    assert!(matches!(
        label,
        "中止" | RESOLVE | "核查" | "本机后台 · 1" | "原生窗口 · 1"
    ));
    page(app, ctx, SIZE);
    let labels = render(app, ctx, SIZE, vec![]);
    let pos = labels
        .iter()
        .find(|(s, _)| s == label || (label.ends_with(" · 1") && s.starts_with(label)))
        .unwrap_or_else(|| panic!("缺少控件：{label}"))
        .1
        .center();
    click(app, ctx, SIZE, pos);
    assert!(app.jobs_task.is_none());
}

/// 等到真实只读核查已生成完整消息，再经内存通道送回生产轮询入口，避免靠延时猜先后。
fn inspect_now(app: &mut App, ctx: &egui::Context) {
    choose(app, ctx, "核查");
    let message = app
        .task_panel
        .inspect_rx
        .take()
        .unwrap()
        .recv_timeout(LIMIT)
        .unwrap();
    assert_eq!(message.2.as_ref().unwrap()["state"], "unknown");
    let (tx, rx) = channel();
    app.task_panel.inspect_rx = Some(rx);
    tx.send(message).unwrap();
    app.poll_jobs_list();
    assert!(matches!(&app.jobs_inspect, Some((id, Ok(_))) if id == "1"));
}

#[test]
fn absent_field_unknown_step_and_real_zero_are_distinct() {
    let (c, mut app, ctx) = setup("unknown");
    inspect_now(&mut app, &ctx);
    let text = page(&mut app, &ctx, SIZE);
    assert!(text.contains("末场：未发现") && !text.contains("未发现（步 0）"));
    // 只读展示也要保留显式零值；这不改变对初始化场的验收门槛。
    for (step, label) in [(json!(null), "步号未知"), (json!(0), "步 0")] {
        let field = &mut app.jobs_inspect.as_mut().unwrap().1.as_mut().unwrap()["files"]["field"];
        *field = json!({"exists":true,"path":"input.dat","iteration":step});
        assert!(page(&mut app, &ctx, SIZE).contains(&format!("末场：input.dat（{label}）")));
    }
    fs::write(
        c.0.join(JOB).join("region-00-Residual.dat"),
        "#iter continuity\n0 0.0\n",
    )
    .unwrap();
    show(&mut app, &c.0);
    let text = page(&mut app, &ctx, SIZE);
    assert!(text.contains("第 0 步") && !text.contains("查看结果"));
}

#[test]
fn missing_residual_is_not_different_steps_and_a_partial_tail_is_safe() {
    let (c, mut app, ctx) = setup("finished");
    complete(&c.0, "pipe.QFX", None);
    let dir = c.0.join(JOB);
    let first = dir.join("region-00-Residual.dat");
    fs::remove_file(&first).unwrap();
    show(&mut app, &c.0);
    let text = page(&mut app, &ctx, SIZE);
    assert!(text.contains("未找到有效残差") && text.contains("步号未知"));
    assert!(!text.contains("末步不一致") && !text.contains("查看结果"));
    fs::write(first, "#iter continuity\n10 0.001\n").unwrap();
    complete(&c.0, "pipe.QFX", Some("#iter continuity U\n9 0.02 0.03\n"));
    show(&mut app, &c.0);
    let text = page(&mut app, &ctx, SIZE);
    assert!(text.contains("末步不一致") && text.contains("核查证据") && !text.contains("查看结果"));
    complete(
        &c.0,
        "pipe.QFX",
        Some("#iter continuity U\n10 0.02 0.03\n11 0."),
    );
    show(&mut app, &c.0);
    let text = page(&mut app, &ctx, SIZE);
    assert!(text.contains("第 10 步") && text.contains("后台产物已核验"));
    assert!(text.contains("查看结果") && !text.contains("结果已验收"));
}

#[test]
fn arrived_details_are_cleared_on_same_key_completion() {
    let (c, mut app, ctx) = setup("unknown");
    inspect_now(&mut app, &ctx);
    assert!(page(&mut app, &ctx, SIZE).contains("状态：unknown"));
    complete(&c.0, "pipe.QFX", None);
    show(&mut app, &c.0);
    assert_verified(&mut app, &ctx);
}

fn assert_verified(app: &mut App, ctx: &egui::Context) {
    let text = page(app, ctx, SIZE);
    assert!(text.contains("执行：已结束") && text.contains("后台产物已核验"));
    assert!(text.contains("下一步：查看结果") && app.jobs_inspect.is_none());
    assert!(!text.contains("状态：unknown") && !text.contains("末场：未发现"));
    assert!(
        !text.contains(RESOLVE) && !text.contains("确认标记失败") && !text.contains("确认中止")
    );
    assert!(app.jobs_pending_resolve.is_none() && app.jobs_pending_stop.is_none());
    assert!(app.jobs_task.is_none());
}

/// B2：不换案例、来源或后台编号。拦住旧消息，等新终态完整落到页面后才解除阻塞。
#[test]
fn same_key_late_inspection_after_verified_snapshot_is_discarded() {
    let (c, mut app, ctx) = setup("unknown");
    choose(&mut app, &ctx, "核查");
    let old = app
        .task_panel
        .inspect_rx
        .take()
        .unwrap()
        .recv_timeout(LIMIT)
        .unwrap();
    assert_eq!(old.2.as_ref().unwrap()["state"], "unknown");
    let old_key = old.1.clone();
    let revision = old.0;
    let (release, blocked) = channel();
    app.task_panel.inspect_rx = Some(blocked);
    complete(&c.0, "pipe.QFX", None);
    show(&mut app, &c.0);
    assert_eq!(
        crate::task_view::snapshot(&c.0).unwrap().tasks[0].key,
        old_key
    );
    assert!(app.jobs_refresh_count > revision);
    assert_verified(&mut app, &ctx);
    assert!(release.send(old).is_err(), "新快照必须撤销旧核查接收端");
    app.poll_jobs_list();
    assert_verified(&mut app, &ctx);
    println!("R1-B2 same_key=true; old=unknown; new=ended+verified; receiver_dropped=true; stale_after_release=false");
}

/// 同一个异常任务既可重新核查，又不能让旧消息冲掉更新的核查结论。
#[test]
fn old_revision_cannot_replace_newer_inspection_of_same_job() {
    let (c, mut app, ctx) = setup("unknown");
    choose(&mut app, &ctx, "核查");
    let old = app
        .task_panel
        .inspect_rx
        .take()
        .unwrap()
        .recv_timeout(LIMIT)
        .unwrap();
    assert_eq!(
        old.2.as_ref().unwrap()["files"]["stdout.log"]["exists"],
        false
    );
    fs::write(c.0.join(JOB).join("stdout.log"), b"new").unwrap();
    show(&mut app, &c.0);
    inspect_now(&mut app, &ctx);
    let valid = app.jobs_inspect.clone();
    assert_eq!(
        valid.as_ref().unwrap().1.as_ref().unwrap()["files"]["stdout.log"]["size"],
        3
    );
    // 独立验证第二道防线：即使传输层把旧消息送入当前队列，代次校验仍应拒绝它。
    let (tx, rx) = channel();
    app.task_panel.inspect_rx = Some(rx);
    tx.send(old).unwrap();
    app.poll_jobs_list();
    assert!(app.task_panel.inspect_rx.is_none());
    assert_eq!(app.jobs_inspect, valid);
    println!("R1-B2 same_key=true; old_message_consumed=true; newer_inspection_preserved=true");
}

#[test]
fn failed_missing_and_terminal_snapshots_revoke_open_stop() {
    for condition in ["error", "missing", "terminal"] {
        let (c, mut app, ctx) = setup("running");
        choose(&mut app, &ctx, "中止");
        assert!(app.can_confirm(Action::Stop, "1"));
        match condition {
            "error" => app.request_job_read(true, |_| Err("读取失败")),
            "missing" => {
                fs::rename(c.0.join(JOB), c.0.join("unlisted")).unwrap();
                app.refresh_jobs(true);
            }
            _ => {
                complete(&c.0, "pipe.QFX", None);
                app.refresh_jobs(true);
            }
        }
        sync_jobs(&mut app);
        assert!(app.jobs_pending_stop.is_none() && !app.can_confirm(Action::Stop, "1"));
        assert!(!page(&mut app, &ctx, SIZE).contains("确认中止"));
        assert!(app.jobs_task.is_none());
        if condition == "terminal" {
            assert_verified(&mut app, &ctx);
        }
    }
}

#[test]
fn switching_to_gui_same_number_or_other_case_drops_unsent_reason_not_draft() {
    for to_gui in [true, false] {
        let (c, mut app, ctx) = setup("unknown");
        if to_gui {
            add_gui(&c.0, "running", true);
            show(&mut app, &c.0);
        }
        inspect_now(&mut app, &ctx);
        choose(&mut app, &ctx, RESOLVE);
        app.jobs_resolve_reason = "核查后再确认".into();
        app.input = "待发送工况".into();
        assert!(app.can_confirm(Action::Resolve, "1"));
        let other = Case(job_workspace("1", "unknown", false));
        if to_gui {
            choose(&mut app, &ctx, "原生窗口 · 1");
            assert!(page(&mut app, &ctx, SIZE).contains("执行：取消待确认"));
        } else {
            show(&mut app, &other.0);
        }
        assert!(app.jobs_inspect.is_none() && app.jobs_pending_resolve.is_none());
        assert!(!app.can_confirm(Action::Resolve, "1") && app.jobs_resolve_reason.is_empty());
        assert_eq!(app.input, "待发送工况");
        assert!(!page(&mut app, &ctx, SIZE).contains("确认标记失败"));
    }
}

#[test]
fn both_confirmations_pause_during_refresh_and_resume_only_if_valid() {
    for (kind, state, label) in [
        (Action::Stop, "running", "中止"),
        (Action::Resolve, "unknown", RESOLVE),
    ] {
        let (c, mut app, ctx) = setup(state);
        choose(&mut app, &ctx, label);
        if kind == Action::Resolve {
            app.jobs_resolve_reason = "保留未确认的原因".into();
        }
        assert!(app.can_confirm(kind, "1") && !app.can_confirm(kind, "other"));
        let (tx, rx) = channel();
        app.request_job_read(true, move |root| {
            rx.recv_timeout(LIMIT).unwrap();
            crate::task_view::snapshot_with_jobs(&root).map_err(|_| "测试读取失败")
        });
        assert!(!app.can_confirm(kind, "1"));
        assert!(page(&mut app, &ctx, SIZE).contains("正在刷新，暂不能确认"));
        tx.send(()).unwrap();
        sync_jobs(&mut app);
        assert!(app.can_confirm(kind, "1"));
        if kind == Action::Resolve {
            assert_eq!(app.jobs_resolve_reason, "保留未确认的原因");
        }
        complete(&c.0, "pipe.QFX", None);
        show(&mut app, &c.0);
        assert!(!app.can_confirm(kind, "1") && app.jobs_resolve_reason.is_empty());
        assert_verified(&mut app, &ctx);
    }
}

/// 内存回执替代所有实际动作。切换案例不能丢掉已发动作，也不能把旧错误归给新案例。
#[test]
fn in_flight_dialog_survives_failed_refresh_and_receipt_cannot_leak_to_new_case() {
    let (_c, mut app, ctx) = setup("running");
    choose(&mut app, &ctx, "中止");
    let directory = app.jobs[0].directory.clone();
    let (tx, rx) = channel();
    app.jobs_task = Some(rx);
    app.request_job_read(true, |_| Err("读取失败"));
    sync_jobs(&mut app);
    let text = page(&mut app, &ctx, SIZE);
    assert!(text.contains("正在中止") && text.contains(&directory.display().to_string()));
    let other = Case(job_workspace("1", "unknown", false));
    show(&mut app, &other.0);
    assert!(app.jobs_task.is_some() && !app.can_confirm(Action::Stop, "1"));
    tx.send(Err("旧任务模拟回执".to_string())).unwrap();
    app.poll_jobs_task();
    assert!(app.jobs_task.is_none() && app.jobs_pending_stop.is_none());
    assert!(app.jobs_error.is_none() && app.jobs_rx.is_none());
    assert!(page(&mut app, &ctx, SIZE).contains("状态待核查"));
}
