//! 仅操作真实 egui 控件和临时任务记录，不发起求解或处置动作。
use super::*;

const SIZE: Vec2 = Vec2::new(930., 720.);

fn choose(app: &mut App, ctx: &egui::Context, label: &str) {
    let _ = page(app, ctx, SIZE);
    let labels = render(app, ctx, SIZE, vec![]);
    let point = labels
        .iter()
        .find(|(s, _)| s == label)
        .unwrap_or_else(|| panic!("缺少控件 {label}：{labels:?}"))
        .1
        .center();
    click(app, ctx, SIZE, point);
    assert!(app.jobs_task.is_none());
}

#[test]
fn filtering_same_id_keeps_only_visible_details_and_drops_stale_controls() {
    let c = Case(job_workspace("1", "finished", false));
    complete(&c.0, "pipe.QFX", None);
    add_gui(&c.0, "running", true);
    let (mut app, rx, _) = fixture();
    show(&mut app, &c.0);
    let ctx = context();
    choose(&mut app, &ctx, "可查看 1");
    let local = page(&mut app, &ctx, SIZE);
    assert!(
        local.contains("本机后台 · 1") && local.contains("打开任务目录"),
        "{local}"
    );
    assert!(!local.contains("原生窗口 · 1") && !local.contains("原任务号：1"));
    let path = c.0.join("03_project/qflux_runs/job-1/state.json");
    fs::write(&path, b"{").unwrap();
    show(&mut app, &c.0);
    let empty = page(&mut app, &ctx, SIZE);
    assert!(
        empty.contains("没有符合筛选条件") && empty.contains("待核查 1"),
        "{empty}"
    );
    assert!(!empty.contains("打开任务目录") && !empty.contains("原任务号：1"));
    choose(&mut app, &ctx, "待核查 1");
    let blocked = page(&mut app, &ctx, SIZE);
    assert!(
        blocked.contains("复制核查摘要") && blocked.contains("state.json"),
        "{blocked}"
    );
    assert!(!blocked.contains("原生窗口 · 1") && !blocked.contains("标记为失败"));
    choose(&mut app, &ctx, "跟踪中 1");
    let native = page(&mut app, &ctx, SIZE);
    assert!(native.contains("取消待确认") && native.contains("原任务号：1"));
    assert!(!native.contains("本机后台 · 1") && !native.contains("打开任务目录"));
    assert!(rx.try_recv().is_err());
    assert_eq!(fs::read(path).unwrap(), b"{");
}

#[test]
fn full_id_search_finds_truncated_suffix_and_resets_when_case_changes() {
    let c = Case(job_workspace(
        "project-with-long-id-alpha",
        "finished",
        false,
    ));
    add_gui(&c.0, "succeeded", false);
    let other = Case(job_workspace("other", "finished", false));
    let (mut app, rx, _) = fixture();
    app.input = "保留工况草稿".into();
    let ctx = context();
    show(&mut app, &c.0);
    choose(&mut app, &ctx, "查任务号 / 运行号");
    render(
        &mut app,
        &ctx,
        SIZE,
        vec![egui::Event::Text("AlPhA".into())],
    );
    let found = page(&mut app, &ctx, SIZE);
    assert!(
        found.contains("project-with-long-id-alpha") && !found.contains("原生窗口 · 1"),
        "{found}"
    );
    choose(&mut app, &ctx, "清除筛选");
    assert!(page(&mut app, &ctx, SIZE).contains("原生窗口 · 1"));
    choose(&mut app, &ctx, "查任务号 / 运行号");
    render(&mut app, &ctx, SIZE, vec![egui::Event::Text("ONE".into())]);
    let by_run = page(&mut app, &ctx, SIZE);
    assert!(
        by_run.contains("原生窗口 · 1") && !by_run.contains("本机后台 ·"),
        "{by_run}"
    );
    show(&mut app, &other.0);
    let next = page(&mut app, &ctx, SIZE);
    assert!(next.contains("本机后台 · other") && !next.contains("清除筛选"));
    assert_eq!(app.input, "保留工况草稿");
    assert!(rx.try_recv().is_err());
}

#[test]
fn rejected_only_directory_is_not_described_as_no_jobs() {
    let c = Case(job_workspace("invalid id", "finished", false));
    let (mut app, _, _) = fixture();
    show(&mut app, &c.0);
    let text = page(&mut app, &context(), Vec2::new(440., 600.));
    assert!(
        text.contains("勿重复提交") && text.contains("无法完整读取"),
        "{text}"
    );
    assert!(!text.contains("暂无离线求解任务") && !text.contains("打开任务目录"));
}

#[test]
fn slow_read_labels_previous_snapshot_and_error_removes_it() {
    let c = Case(job_workspace("cached", "finished", false));
    let (mut app, _, _) = fixture();
    show(&mut app, &c.0);
    let ctx = context();
    assert!(page(&mut app, &ctx, SIZE).contains("读取于"));
    let (release, wait) = channel();
    app.request_job_read(true, move |_| {
        wait.recv_timeout(Duration::from_secs(15)).unwrap();
        Err("读取失败")
    });
    let busy = page(&mut app, &ctx, SIZE);
    assert!(busy.contains("上次快照") && busy.contains("cached"));
    release.send(()).unwrap();
    sync_jobs(&mut app);
    let error = page(&mut app, &ctx, SIZE);
    assert!(error.contains("读取失败") && !error.contains("cached") && !error.contains("读取于"));
}

fn open_external(app: &mut App, path: &Path) {
    assert!(app.begin_review_pick());
    app.apply_pick(picker::Target::ReviewCase, Some(vec![path.to_owned()]));
    sync_jobs(app);
    assert!(app.reviewing_case());
}

#[test]
fn external_case_with_same_job_id_never_inherits_actions_or_changes_active_session() {
    let active = Case(job_workspace("1", "running", true));
    let external = Case(job_workspace("1", "running", true));
    let state = "03_project/qflux_runs/job-1/state.json";
    let before = [
        fs::read(active.0.join(state)).unwrap(),
        fs::read(external.0.join(state)).unwrap(),
    ];
    let (mut app, rx, _) = fixture();
    let ctx = context();
    app.input = "尚未提交的工况".into();
    let workspace = app.cfg.workspace.clone();
    show(&mut app, &active.0);
    assert!(page(&mut app, &ctx, SIZE).lines().any(|s| s == "中止"));
    open_external(&mut app, &external.0);
    app.jobs_refreshed = Some(Instant::now() - Duration::from_secs(10));
    let reads = app.jobs_refresh_count;
    let preview = page(&mut app, &ctx, SIZE);
    assert!(
        preview.contains("只读核查")
            && preview.contains("本机后台 · 1")
            && preview.contains("求解中"),
        "{preview}"
    );
    assert_eq!(reads, app.jobs_refresh_count, "外部案例不能自动重扫");
    for label in [
        "中止",
        "标记为失败",
        "打开任务目录",
        "生成证据报告",
        "运行预检",
        "导出复现卡",
        "结果文件",
    ] {
        assert!(!preview.contains(label), "{label}: {preview}");
    }
    assert!(app.jobs_pending_stop.is_none() && app.jobs_pending_resolve.is_none());
    assert_eq!(app.case_dir.as_deref(), Some(active.0.as_path()));
    choose(&mut app, &ctx, "退出只读");
    sync_jobs(&mut app);
    assert!(!app.reviewing_case());
    assert!(page(&mut app, &ctx, SIZE).lines().any(|s| s == "中止"));
    assert_eq!(app.cfg.workspace, workspace);
    assert_eq!(app.input, "尚未提交的工况");
    assert!(app.jobs_task.is_none() && rx.try_recv().is_err());
    assert_eq!(
        before,
        [
            fs::read(active.0.join(state)).unwrap(),
            fs::read(external.0.join(state)).unwrap()
        ]
    );
}

#[test]
fn external_review_works_without_history_and_never_resumes_or_retries() {
    let other = Case(job_workspace("archived", "running", false));
    let path = other
        .0
        .join("03_project/qflux_runs/job-archived/state.json");
    fs::write(&path, b"{").unwrap();
    let (mut app, rx, _) = fixture();
    let ctx = context();
    app.view = View::Results;
    assert!(page(&mut app, &ctx, SIZE).contains("只读打开案例"));
    open_external(&mut app, &other.0);
    let narrow = page(&mut app, &ctx, Vec2::new(440., 600.));
    assert!(
        narrow.contains("人工核查")
            && narrow.contains("state.json")
            && !narrow.contains("提交任务"),
        "{narrow}"
    );
    choose(&mut app, &ctx, "重新核查");
    sync_jobs(&mut app);
    assert!(app.reviewing_case() && app.case_dir.is_none());
    assert_eq!(fs::read(path).unwrap(), b"{");
    assert!(rx.try_recv().is_err() && !other.0.join("00_agent").exists());
    app.view = View::Chat;
    app.poll_jobs_list();
    assert!(!app.reviewing_case() && app.jobs.is_empty());
    app.view = View::Results;
    let back = page(&mut app, &ctx, SIZE);
    assert!(!back.contains("archived") && back.contains("请先创建或恢复案例"));
}

#[test]
fn late_folder_picker_and_late_external_read_cannot_replace_a_new_case() {
    let a = Case(job_workspace("first", "failed", false));
    let b = Case(job_workspace("second", "failed", false));
    let (mut app, rx, _) = fixture();
    show(&mut app, &a.0);
    assert!(app.begin_review_pick());
    app.apply_pick(picker::Target::ReviewCase, None);
    assert!(!app.reviewing_case());
    assert!(app.begin_review_pick());
    show(&mut app, &b.0);
    app.apply_pick(picker::Target::ReviewCase, Some(vec![a.0.clone()]));
    assert!(!app.reviewing_case());
    open_external(&mut app, &a.0);
    let (tx, gate) = channel();
    let (done, finished) = channel();
    app.request_job_read(true, move |root| {
        let data = crate::task_view::snapshot_with_jobs(&root).unwrap();
        gate.recv_timeout(Duration::from_secs(15)).unwrap();
        done.send(()).unwrap();
        Ok(data)
    });
    let ctx = context();
    choose(&mut app, &ctx, "退出只读");
    sync_jobs(&mut app);
    tx.send(()).unwrap();
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
    let current = page(&mut app, &ctx, SIZE);
    assert!(
        !app.reviewing_case()
            && current.contains("本机后台 · second")
            && !current.contains("本机后台 · first"),
        "{current}"
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn wrong_folder_and_invalid_job_root_are_not_treated_as_an_empty_case() {
    let folder = Case(std::env::temp_dir().join(crate::run_store::unique_id()));
    fs::create_dir_all(&folder.0).unwrap();
    let (mut app, _, _) = fixture();
    let ctx = context();
    app.view = View::Results;
    open_external(&mut app, &folder.0);
    let text = page(&mut app, &ctx, SIZE);
    assert!(text.contains("请选择原案例根目录") && !text.contains("暂无离线求解任务"));
    assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 0);
    fs::create_dir(folder.0.join("03_project")).unwrap();
    fs::write(folder.0.join("03_project/qflux_runs"), b"broken").unwrap();
    app.refresh_jobs(true);
    sync_jobs(&mut app);
    let text = page(&mut app, &ctx, SIZE);
    assert!(text.contains("勿重复提交") && !text.contains("暂无离线求解任务"));
    assert_eq!(
        fs::read(folder.0.join("03_project/qflux_runs")).unwrap(),
        b"broken"
    );
}

#[test]
fn direct_run_is_searchable_but_never_gets_background_actions() {
    let c = Case(job_workspace("1", "finished", false));
    let id = "20261203-002611-1796228771688499200";
    let dir = c.0.join("03_project/qflux_runs").join(id);
    let input = dir.join("input.qfx");
    save(
        &dir.join("run.json"),
        serde_json::json!({"directory":dir,"input":input,"ready":false}),
    );
    fs::write(input, b"case").unwrap();
    let (mut app, rx, _) = fixture();
    show(&mut app, &c.0);
    let ctx = context();
    choose(&mut app, &ctx, "查任务号 / 运行号");
    render(&mut app, &ctx, SIZE, vec![egui::Event::Text(id.into())]);
    let text = page(&mut app, &ctx, SIZE);
    assert!(
        text.contains("本机直算") && text.contains("前处理未确认") && text.contains("复制核查摘要"),
        "{text}"
    );
    assert!(
        !text.contains("打开任务目录")
            && !text.contains("标记为失败")
            && !text.contains("复制复用核对单")
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn standalone_output_in_the_picker_is_read_only_and_never_approved() {
    let c = Case(std::env::temp_dir().join(crate::run_store::unique_id()));
    let data = c.0.join("dat");
    fs::create_dir_all(&data).unwrap();
    fs::write(c.0.join("duct_demo.qfx"), b"model").unwrap();
    fs::write(data.join("duct_demo-00010.dat"), b"not a receipt").unwrap();
    fs::write(
        data.join("fluid-Residual.dat"),
        "#iter continuity walltime\n10 1e-5 33\n",
    )
    .unwrap();
    let series = (1..=10).map(|n| format!("{n} 3.69\n")).collect::<String>();
    fs::write(
        data.join("fluid-pressure_inlet.dat"),
        format!("#iter p\n{series}"),
    )
    .unwrap();
    let (mut app, rx, _) = fixture();
    app.view = View::Results;
    open_external(&mut app, &c.0);
    let text = page(&mut app, &context(), SIZE);
    for label in ["原始输出", "第 10 步", "末 10 步波动", "未验收", "最大残差"] {
        assert!(text.contains(label), "{label}: {text}");
    }
    for label in ["中止", "标记为失败", "结果已验收", "复制复用核对单"] {
        assert!(!text.contains(label));
    }
    assert!(!c.0.join("00_agent").exists() && rx.try_recv().is_err());
}
