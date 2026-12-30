//! 只允许历史恢复、选择、展开与重读。所有界面事件都使用临时案例和内存命令通道。
use super::*;

const SIZE: Vec2 = Vec2::new(880., 720.);
const OP: &str = "00_agent/gui_operations/op-1.json";
const STATE: &str = "03_project/qflux_runs/job-1/state.json";

fn choose(app: &mut App, ctx: &egui::Context, name: &str) {
    assert!(matches!(
        name,
        "人工核查" | "重新核查" | "中止" | "本机后台 · 1" | "原生窗口 · 1"
    ));
    page(app, ctx, SIZE);
    let labels = render(app, ctx, SIZE, vec![]);
    let at = labels
        .iter()
        .find(|(s, _)| s == name || (name.ends_with(" · 1") && s.starts_with(name)))
        .unwrap_or_else(|| panic!("找不到核查目标 {name}"))
        .1
        .center();
    click(app, ctx, SIZE, at);
    assert!(app.jobs_task.is_none());
}

fn read_only(app: &mut App, ctx: &egui::Context, file: &str) {
    let text = page(app, ctx, SIZE);
    assert!(
        text.contains(file) && text.contains("人工核查") && text.contains("重新核查"),
        "{text}"
    );
    assert!(
        !text.contains("确认中止")
            && !text.contains("标记为失败")
            && !text.contains("打开任务目录")
    );
    assert!(!text.lines().any(|t| t == "中止") && !text.contains("secret-"));
    assert!(app.jobs_pending_resolve.is_none() && app.jobs_pending_stop.is_none());
}

/// 真正走历史恢复入口；两次重新构造 App，不继承上次的进程号或选中状态。
#[test]
fn startup_restores_only_the_case_and_manual_reread_finds_late_original() {
    let workspace = Case(std::env::temp_dir().join(crate::run_store::unique_id()));
    let case = workspace.0.join("pipe");
    add_gui(&case, "running", false);
    crate::store::append_session(&case, &json!({"role":"user","text":"只读核查"}));
    let path = case.join(OP);
    let receipt = fs::read(&path).unwrap();
    fs::remove_file(&path).unwrap();
    for run in 0..2 {
        let (mut app, rx, _) = fixture();
        app.cfg.workspace = workspace.0.display().to_string();
        app.restore_last_case();
        assert_eq!(app.case_dir.as_ref(), Some(&case));
        assert!(matches!(rx.try_recv(), Ok(AgentCmd::Resume { .. })));
        app.navigate(View::Results);
        let ctx = context();
        page(&mut app, &ctx, SIZE);
        sync_jobs(&mut app);
        if run == 0 {
            read_only(&mut app, &ctx, "op-1.json");
            choose(&mut app, &ctx, "人工核查");
            assert!(page(&mut app, &ctx, SIZE).contains("勿删票或重投"));
            fs::write(&path, &receipt).unwrap();
            choose(&mut app, &ctx, "重新核查");
            sync_jobs(&mut app);
        }
        let text = page(&mut app, &ctx, SIZE);
        assert!(
            text.contains("原任务号：1") && text.contains("执行：求解中"),
            "{text}"
        );
        assert!(!text.contains("人工核查") && !text.contains("secret-"));
        assert!(app.jobs_task.is_none() && rx.try_recv().is_err());
        assert_eq!(fs::read(&path).unwrap(), receipt);
        assert!(!case.join("00_agent/pipeline/result.json").exists());
    }
    println!("T03 startup twice: Resume only; late original receipt read manually; solver calls=0");
}

#[test]
fn broken_identity_with_old_running_offer_drops_mutations_then_offers_only_manual_review() {
    let c = Case(job_workspace("1", "running", true));
    let (mut app, _, _) = fixture();
    show(&mut app, &c.0);
    let ctx = context();
    choose(&mut app, &ctx, "中止");
    assert!(app.jobs_pending_stop.is_some());
    let p = c.0.join(STATE);
    let mut v: serde_json::Value = serde_json::from_slice(&fs::read(&p).unwrap()).unwrap();
    v["worker_pid"] = json!(4294967293u32);
    save(&p, v.clone());
    show(&mut app, &c.0);
    read_only(&mut app, &ctx, "state.json");
    assert!(page(&mut app, &ctx, SIZE).contains("监控失联"));
    v["job_id"] = json!("other");
    save(&p, v);
    show(&mut app, &c.0);
    read_only(&mut app, &ctx, "state.json");
    fs::write(&p, b"{").unwrap();
    show(&mut app, &c.0);
    read_only(&mut app, &ctx, "state.json");
    assert_eq!(fs::read(&p).unwrap(), b"{");
}

#[test]
fn manual_review_is_bound_to_one_source_and_resets_across_snapshots() {
    let c = Case(job_workspace("1", "running", false));
    add_gui(&c.0, "running", false);
    save(
        &c.0.join("00_agent/pipeline/status.json"),
        json!({"run_id":"one","phase":"unknown","token":"secret-omit"}),
    );
    let (mut app, _, _) = fixture();
    let ctx = context();
    show(&mut app, &c.0);
    read_only(&mut app, &ctx, "status.json");
    choose(&mut app, &ctx, "人工核查");
    assert!(page(&mut app, &ctx, SIZE).contains("勿删票"));
    choose(&mut app, &ctx, "本机后台 · 1");
    read_only(&mut app, &ctx, "state.json");
    assert!(!page(&mut app, &ctx, SIZE).contains("勿删票"));
    choose(&mut app, &ctx, "人工核查");
    assert!(page(&mut app, &ctx, SIZE).contains("保留日志及产物"));
    show(&mut app, &c.0);
    assert!(!page(&mut app, &ctx, SIZE).contains("保留日志及产物"));
    choose(&mut app, &ctx, "原生窗口 · 1");
    read_only(&mut app, &ctx, "status.json");
}

#[test]
fn read_only_job_details_never_return_arbitrary_config_or_log_fields() {
    let c = Case(job_workspace("1", "unknown", false));
    let path = c.0.join(STATE);
    let mut state: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    state["nested"] = json!({"api_key":"secret-123"});
    state["error"] = json!("secret-driver-text");
    state["ended"] = json!("secret-not-a-date");
    state["pid"] = json!("secret-not-a-number");
    save(&path, state);
    let v = crate::solver_job::inspect(&c.0, "1").unwrap();
    assert!(!v.to_string().contains("secret-") && v.get("nested").is_none());
    assert!(v["ended"].is_null() && v["pid"].is_null() && v["readonly"] == true);
}

#[test]
fn interrupted_conversion_is_visible_only_on_the_matching_task() {
    let c = Case(job_workspace("1", "running", false));
    add_gui(&c.0, "running", false);
    let dir = c.0.join("00_agent/pipeline");
    let setup = c.0.join("03_project/test.setup.json");
    save(&setup, json!({}));
    let ticket = dir.join("solve.json");
    let mut job: serde_json::Value = serde_json::from_slice(&fs::read(&ticket).unwrap()).unwrap();
    job["setup_sha256"] = json!(crate::validation::sha256(&setup).unwrap());
    save(&ticket, job);
    save(
        &dir.join("status.json"),
        json!({"run_id":"one","phase":"unknown"}),
    );
    let output = c.0.join("03_project/test_data");
    fs::create_dir_all(&output).unwrap();
    let log = output.join("solver.log");
    let qfx = crate::tools::common::paths::real_path(&c.0.join("03_project/test.qfx"));
    fs::write(&log,format!(
        "qsolver: start run h5!\nuiToCore cmd: \"secret-path/uiToCore\" \"{}\" -c memory\nqsolver: ui2Core error!\nqsolver: finish run h5!\nsolver finished, code = 3\n",
        qfx.display()
    )).unwrap();
    let (mut app, _, _) = fixture();
    let ctx = context();
    show(&mut app, &c.0);
    read_only(&mut app, &ctx, "status.json");
    let text = page(&mut app, &ctx, SIZE);
    assert!(
        text.contains("输入转换失败") && text.contains("退出码 3"),
        "{text}"
    );
    choose(&mut app, &ctx, "本机后台 · 1");
    assert!(!page(&mut app, &ctx, SIZE).contains("输入转换失败"));
    fs::write(log, "new run").unwrap();
    show(&mut app, &c.0);
    choose(&mut app, &ctx, "原生窗口 · 1");
    assert!(!page(&mut app, &ctx, SIZE).contains("输入转换失败"));
}
