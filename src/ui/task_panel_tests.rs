//! T02：通过实际 egui 列表、详情和通道验证展示语义。仅使用临时夹具，不发起任何作业。
use super::*;
use serde_json::json;
use std::fs;
use std::path::Path;

struct Case(PathBuf);
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn save(path: &Path, data: serde_json::Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(&data).unwrap()).unwrap();
}

/// 案例、运行、原操作和后台 ID 刻意重号；没有宿主或任何执行通道。
fn add_gui(case: &Path, state: &str, cancel: bool) {
    let dir = case.join("00_agent/pipeline");
    fs::create_dir_all(case.join("03_project")).unwrap();
    fs::write(case.join("03_project/test.qfx"), b"project").unwrap();
    let mut marker =
        json!({"run_id":"one","operation_id":"1","host":"gui-739","qfx":"03_project/test.qfx"});
    save(
        &dir.join("solve.json"),
        json!({
            "run_id":"one","job_id":"1","qfx":"03_project/test.qfx","host":"gui-739","adapter_version":1,
            "dispatch_protocol":1,"uses":"TF-QFLUX/solve.gui","worker":"local","step_id":"solve","attempt":1,
            "qfx_before":"q","setup_sha256":"s","mesh_sha256":"m","expected_sha256":"e",
            "sources":{"geometry":"a.step","geometry_sha256":"g","msh":"a.msh","msh_sha256":"m"}
        }),
    );
    save(&dir.join("dispatch.json"), marker.clone());
    let mut native = json!({"task":1,"project":"03_project/test.qfx","state":"running","step":17});
    let output = json!({"submitted":true,"previous_task":0,"native":native});
    save(
        &case.join("00_agent/gui_operations/op-1.json"),
        json!({"id":"1","host":"gui-739",
        "state":"done","action":"start_solver","output":output.to_string(),"token":"secret-do-not-show"}),
    );
    native["state"] = json!(state);
    native["exit_code"] = json!(0);
    save(
        &dir.join("status.json"),
        json!({"run_id":"one","native":native}),
    );
    if cancel {
        marker["task"] = json!(1);
        marker["attempt"] = json!(1);
        marker["decision"] = json!("accepted");
        marker["receipt"] = json!({"task":1,"cancel_requested":true});
        save(&dir.join("cancel.json"), marker);
    }
}

fn complete(root: &Path, project: &str, second: Option<&str>) {
    let dir = root.join("03_project/qflux_runs/job-1");
    let dat = dir.join("pipe-00010.dat");
    fs::write(&dat, b"field").unwrap();
    let qfx = dir.join(project);
    if qfx != dat {
        fs::write(&qfx, b"project").unwrap();
    }
    if let Some(text) = second {
        fs::write(dir.join("region-two-Residual.dat"), text).unwrap();
    }
    save(
        &dir.join("state.json"),
        json!({"directory":dir,"job_id":"1","state":"finished","iteration":10,
        "qfx":qfx,"field":dat,"exit":0,"token":"secret-do-not-show",
        "field_sha":crate::validation::sha256(&dat).unwrap(),"qfx_sha":crate::validation::sha256(&qfx).unwrap()}),
    );
}

fn show(app: &mut App, root: &Path) {
    app.view = View::Results;
    if app.case_dir.as_deref() != Some(root) {
        app.case_dir = Some(root.to_owned());
        app.case_changed();
    }
    app.refresh_jobs(true);
    sync_jobs(app);
}

fn page(app: &mut App, ctx: &egui::Context, size: Vec2) -> String {
    render(app, ctx, size, vec![])
        .into_iter()
        .map(|(s, _)| s)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn same_number_rows_select_distinct_details_and_refresh_keeps_the_key() {
    let (mut app, _, _) = fixture();
    let c = Case(job_workspace("1", "finished", false));
    add_gui(&c.0, "running", true);
    complete(&c.0, "pipe.QFX", None);
    show(&mut app, &c.0);
    let ctx = context();
    let size = Vec2::new(440., 600.);
    let first = page(&mut app, &ctx, size);
    for label in [
        "原生窗口 · 1",
        "本机后台 · 1",
        "取消待确认",
        "第 17 步",
        "原任务号：1",
        "后台产物已核验",
        "status.json",
    ] {
        assert!(first.contains(label), "{label}: {first}");
    }
    assert!(
        !first.contains("已取消")
            && !first.contains("打开任务目录")
            && !first.contains("中止")
            && !first.contains("secret-")
    );
    let rows = render(&mut app, &ctx, size, vec![]);
    let point = rows
        .iter()
        .find(|(text, _)| text.starts_with("本机后台 · 1"))
        .unwrap()
        .1
        .center();
    click(&mut app, &ctx, size, point);
    for _ in 0..2 {
        let text = page(&mut app, &ctx, size);
        assert!(
            text.contains("打开任务目录") && text.contains("下一步：查看结果"),
            "{text}"
        );
        assert!(
            text.contains("第 10 步") && !text.contains("原任务号：1") && !text.contains("secret-")
        );
        show(&mut app, &c.0);
    }
    println!("T02 same ID: 2 rows, GUI pending (17), selected local (10), full key survives refresh; no GUI controls.");
}

#[test]
fn terminal_review_and_cancel_are_not_acceptance() {
    let (mut app, _, _) = fixture();
    let c = Case(job_workspace("1", "finished", false));
    add_gui(&c.0, "succeeded", false);
    show(&mut app, &c.0);
    let ctx = context();
    let size = Vec2::new(440., 600.);
    let text = page(&mut app, &ctx, size);
    assert!(
        text.contains("执行：已结束") && text.contains("未验收") && text.contains("核查证据"),
        "{text}"
    );
    assert!(!text.contains("结果已验收") && !text.contains("查看结果"));
    fs::write(c.0.join("00_agent/pipeline/status.json"), b"{").unwrap();
    show(&mut app, &c.0);
    let review = page(&mut app, &ctx, size);
    assert!(
        review.contains("状态待核查") && review.contains("步号未知") && review.contains("核查证据"),
        "{review}"
    );
    assert!(
        !review.contains("第 17 步") && !review.contains("刷新状态") && !review.contains("中止")
    );
}

#[test]
fn six_product_counterexamples_stay_blocked_in_list_and_details() {
    for (project, second) in [
        ("pipe.qfx", Some("#iter continuity U\n")),
        ("pipe.qfx", Some("#iter continuity U\n10 NaN 0.03\n")),
        ("pipe.qfx", Some("broken\n10 0.01 0.03\n")),
        ("pipe.qfx", Some("#iter continuity U\n10 0.03")),
        ("pipe-00010.dat", None),
        ("worker.log", None),
    ] {
        let c = Case(job_workspace("1", "finished", false));
        complete(&c.0, project, second);
        let (mut app, _, _) = fixture();
        show(&mut app, &c.0);
        let ctx = context();
        let text = page(&mut app, &ctx, Vec2::new(880., 720.));
        assert!(
            text.matches("验收冲突").count() >= 2
                && text.contains("下一步：核查证据")
                && text.contains("已结束"),
            "{text}"
        );
        assert!(
            !text.contains("后台产物已核验")
                && !text.contains("查看结果")
                && !text.contains("secret-"),
            "{text}"
        );
        if second.is_some() {
            assert!(
                !text.contains("第 10 步")
                    && text.contains("步号未知")
                    && text.contains("region-two-Residual.dat")
                    && text.contains("缺有效残差"),
                "{text}"
            );
        } else {
            assert!(text.contains("独立的非空 QFX"), "{text}");
        }
        println!("T02 blocked: project={project} second={second:?} → ended / conflict / inspect_evidence");
    }
}

#[test]
fn slow_refresh_is_nonblocking_and_late_case_cannot_replace_current_or_reopened_case() {
    let (mut app, _, _) = fixture();
    let a = Case(job_workspace("old-A", "failed", false));
    let b = Case(job_workspace("new-B", "failed", false));
    app.case_dir = Some(a.0.clone());
    app.view = View::Results;
    app.input = "保留用户输入".into();
    let (started, ready) = channel();
    let (release, gate) = channel();
    let (done, finished) = channel();
    app.request_job_read(true, move |root| {
        let old = crate::task_view::snapshot_with_jobs(&root).unwrap();
        started.send(()).unwrap();
        gate.recv_timeout(Duration::from_secs(10)).unwrap();
        done.send(()).unwrap();
        Ok(old)
    });
    ready.recv_timeout(Duration::from_secs(5)).unwrap();
    let ctx = context();
    let size = Vec2::new(440., 600.);
    // 若 UI 同步等待，这一帧无法在 gate 开放前返回。忙时点击刷新不得再开一个扫描。
    let count = app.jobs_refresh_count;
    let frame = page(&mut app, &ctx, size);
    app.refresh_jobs(true);
    assert!(
        frame.contains("读取中") && app.jobs_rx.is_some() && app.jobs_refresh_count == count,
        "{frame}"
    );
    show(&mut app, &b.0);
    let current = page(&mut app, &ctx, size);
    assert!(
        current.contains("new-B") && !current.contains("old-A"),
        "{current}"
    );
    // A 缓存生成后，先到 B，再重开已修改的 A：单看目录字符串也挡不住这类迟到回复。
    fs::remove_file(a.0.join("03_project/qflux_runs/job-old-A/state.json")).unwrap();
    show(&mut app, &a.0);
    release.send(()).unwrap();
    finished.recv_timeout(Duration::from_secs(3)).unwrap();
    app.poll_jobs_list();
    let reopened = page(&mut app, &ctx, size);
    assert!(
        reopened.contains("状态待核查")
            && !reopened.contains("执行失败")
            && !reopened.contains("new-B"),
        "{reopened}"
    );
    assert_eq!(app.input, "保留用户输入");
    println!("T02 slow A → B → reopen A: UI returned before release, 1 in flight, stale reply discarded, draft intact");
}

/// 生产路由下检查实际 egui 文字和控件边界；只生成软件界面预览，不生成仿真图。
#[test]
fn results_in_floating_and_workspace_at_125_percent() {
    use crate::ui::snapshot::{save_frame, update_textures};
    let out = std::env::var_os("QFA_T02_LAYOUT").map(PathBuf::from);
    if let Some(path) = &out {
        fs::create_dir_all(path).unwrap();
    }
    let c = Case(job_workspace("1", "finished", false));
    complete(&c.0, "pipe.QFX", Some("#iter continuity U\n"));
    add_gui(&c.0, "running", true);
    let (mut app, _, _) = fixture();
    show(&mut app, &c.0);
    app.prev_view = View::Results;
    app.cfg.workspace = c.0.join("no-history").display().to_string();
    app.input = "保留未发送的工况".into();
    app.cfg.qflux.live_gui = true;
    let scale = 1.25_f32;
    for (name, w, h, palette) in [
        ("floating", 440.0, 600.0, Palette::DARK),
        ("workspace", 880.0, 720.0, Palette::QFLUX),
        ("desktop", 1280.0, 800.0, Palette::QFLUX),
    ] {
        // 不同尺寸分别选中不同来源，核实真实点击后的详情，而不是仅渲染两张静态卡片。
        sync_jobs(&mut app);
        app.jobs_refreshed = Some(Instant::now());
        if name != "floating" {
            let selector = context();
            let size = Vec2::new(w, h);
            page(&mut app, &selector, size);
            let labels = render(&mut app, &selector, size, vec![]);
            let hit = labels
                .iter()
                .find(|(s, _)| s.starts_with("本机后台 · 1"))
                .unwrap()
                .1
                .center();
            click(&mut app, &selector, size, hit);
        }
        let ctx = context();
        app.pal = palette;
        apply_style(&ctx, palette);
        app.logo = crate::media::logo_texture(&ctx);
        let mut textures = std::collections::HashMap::new();
        for pass in 0..3 {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(w, h))),
                ..Default::default()
            };
            raw.viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let output = ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::NONE.fill(palette.bg))
                    .show(ctx, |ui| {
                        assert!(app.screen(ui, ctx).is_none());
                        if pass == 2 {
                            assert!(
                                ui.min_rect().right() <= w + 1.0,
                                "{name} {:?}",
                                ui.min_rect()
                            );
                        }
                    });
            });
            if pass == 2 {
                let mut labels = Vec::new();
                for s in &output.shapes {
                    if let egui::Shape::Text(text) = &s.shape {
                        let title = &text.galley.job.text;
                        let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
                        if title.starts_with("原生窗口 · 1")
                            || title.starts_with("本机后台 · 1")
                            || title.contains("下一步：")
                            || title == "跟踪中 1"
                            || title == "待核查 1"
                            || title == "查任务号 / 运行号"
                            || title == "求解任务"
                            || title == "结果文件"
                            || title.starts_with("尚无已归档结果")
                        {
                            assert!(
                                rect.right() <= w + 1.
                                    && rect.bottom() <= h + 1.
                                    && rect.left() >= -1.,
                                "{name} {title} {rect:?}"
                            );
                            assert!(
                                s.clip_rect.expand(1.5).contains_rect(rect),
                                "{name} clipped: {title} {rect:?} vs {:?}",
                                s.clip_rect
                            );
                            labels.push(title.clone());
                        }
                    }
                }
                let all = labels.join(" | ");
                for needed in [
                    "原生窗口 · 1",
                    "本机后台 · 1",
                    "跟踪中 1",
                    "待核查 1",
                    "查任务号 / 运行号",
                    "取消待确认",
                    "验收冲突",
                    if name != "floating" {
                        "下一步：核查证据"
                    } else {
                        "下一步：刷新状态"
                    },
                    "尚无已归档结果",
                    "求解任务",
                    "结果文件",
                ] {
                    assert!(all.contains(needed), "{name} {needed}: {all}");
                }
                assert_eq!(output.pixels_per_point, scale);
                println!("T02 {name} {w}x{h} @ {scale}: {all}");
            }
            if let Some(path) = &out {
                update_textures(&mut textures, &output);
                if pass == 2 {
                    save_frame(
                        &ctx,
                        output,
                        &textures,
                        [(w * scale).round() as usize, (h * scale).round() as usize],
                        palette.bg,
                        &path.join(format!("results-{name}.png")),
                    );
                }
            }
        }
        assert_eq!(app.input, "保留未发送的工况");
    }
}

#[test]
fn failed_refresh_clears_selection_and_does_not_look_like_an_empty_case() {
    let c = Case(job_workspace("stale", "finished", false));
    let (mut app, _, _) = fixture();
    show(&mut app, &c.0);
    let ctx = context();
    let size = Vec2::new(440., 600.);
    assert!(page(&mut app, &ctx, size).contains("打开任务目录"));
    app.request_job_read(true, |_| Err("读取失败，请核查目录"));
    sync_jobs(&mut app);
    let failed = page(&mut app, &ctx, size);
    assert!(failed.contains("读取失败，请核查目录"));
    for hidden in ["stale", "打开任务目录", "暂无离线求解任务", "查看结果"] {
        assert!(!failed.contains(hidden), "{failed}");
    }
    show(&mut app, &c.0);
    assert!(page(&mut app, &ctx, size).contains("本机后台 · stale"));
}

#[test]
#[ignore = "QFA_SOLVED_ROOT：只读核查已验收案例在结果页的签收状态，无宿主"]
fn results_signed_gui_display() {
    let root = PathBuf::from(std::env::var_os("QFA_SOLVED_ROOT").unwrap());
    let (mut app, _, _) = fixture();
    show(&mut app, &root);
    app.evidence = Some(Default::default());
    let ctx = context();
    let text = page(&mut app, &ctx, Vec2::new(880., 720.));
    for s in [
        "原生窗口",
        "复制复用核对单",
        "静压差",
        "质量不平衡",
        "原状态：succeeded",
        "执行：已结束",
        "结果已验收",
        "原生图：已核验",
        "下一步：查看结果",
        "本地修改时间",
    ] {
        assert!(text.contains(s), "{s}: {text}");
    }
    assert!(!text.contains("打开任务目录") && !text.contains("中止"));
    let ev = crate::pipeline::qflux::audit(&root).unwrap().unwrap();
    let step=ev["monitors"]["iteration"].as_u64().unwrap();
    assert!(text.contains(&format!("第 {step} 步")));
    println!("Signed GUI: {step} / ended / verified / native image receipt verified; no background button.");
}

#[path = "task_guard_tests.rs"]
mod task_guard_tests;

#[path = "task_recovery_tests.rs"]
mod task_recovery_tests;

#[path = "task_filter_tests.rs"]
mod task_filter_tests;
