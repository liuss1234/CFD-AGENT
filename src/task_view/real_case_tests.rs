//! 从本机直算历史和原生 QSolver 输出提炼的最小夹具，不分发用户工程。
use super::*;

const ID: &str = "20261203-002611-1796228771688499200";
const FLUID: &str = " #iter continuity U.x U.y U.z walltime lefttime\n7 3.6667e-06 2.8911e-06 8.4535e-06 9.4770e-06 1.57 35\n";

fn direct(root: &Path, id: &str, ready: bool) -> PathBuf {
    let dir = root.join(JOBS).join(id);
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("input.qfx");
    let source = root.join("03_project/original.qfx");
    fs::write(&input, b"input").unwrap();
    fs::write(&source, b"input").unwrap();
    let mut state = json!({"directory":dir,"ready":ready,"input":input,"source":source,
        "source_sha256":crate::validation::sha256(&input).unwrap(),"log":"secret-operation"});
    if ready {
        let memory = dir.join("core/case/cylinder.memory");
        fs::create_dir_all(memory.parent().unwrap()).unwrap();
        fs::write(&memory, b"memory").unwrap();
        state["memory"] = json!(memory);
        state["memory_sha256"] = json!(crate::validation::sha256(&memory).unwrap());
    }
    save(&dir.join("run.json"), state);
    dir
}

#[test]
fn named_region_participates_in_verification_even_beside_numbered_regions() {
    let c = case();
    let (dir, _) = completed_job(&c.0);
    save(
        &c.0.join(JOBS).join("latest_job.json"),
        json!({"job_id":"complete"}),
    );
    let fluid = dir.join("fluid-Residual.dat");
    fs::write(&fluid, FLUID.replace("\n7 ", "\n6 ")).unwrap();
    let t = one(&c.0);
    assert_eq!(t.acceptance, Acceptance::Conflict);
    assert!(t.iteration.is_none());
    assert_eq!(t.next, Next::InspectEvidence);
    assert!(crate::solver_job::summary(&c.0)
        .unwrap()
        .contains("末步不一致"));
    fs::remove_file(dir.join("region-one-Residual.dat")).unwrap();
    fs::write(&fluid, FLUID).unwrap();
    let v = serde_json::to_value(one(&c.0)).unwrap();
    assert_eq!(v["iteration"], 7);
    assert_eq!(v["acceptance"], "background_artifacts_verified");
    assert_eq!(v["max_residual"], 9.477e-6);
    assert!(v.get("verified_metrics").is_none());
    fs::write(&fluid, format!("{FLUID}8 0.1 0.2")).unwrap();
    assert_eq!(one(&c.0).iteration, Some(7)); // 尚未提交半行
    for suffix in ["8 NaN 1 1 1 1 1\n", "8 -0.05 1 1 1 1 1\n", "8 0.1 0.2\n"] {
        fs::write(&fluid, format!("{FLUID}{suffix}")).unwrap();
        assert_eq!(one(&c.0).acceptance, Acceptance::Conflict);
    }
}

#[test]
fn direct_history_is_not_an_exit_receipt_or_permission_to_repeat() {
    let c = case();
    let d = direct(&c.0, ID, true);
    let data = d.join("core/data");
    fs::create_dir_all(&data).unwrap();
    fs::write(
        data.join("fluid-Residual.dat"),
        FLUID.replace("\n7 ", "\n1922 "),
    )
    .unwrap();
    fs::write(data.join("cylinder-0.dat"), b"initial").unwrap();
    direct(&c.0, &crate::run_store::unique_id(), false);
    save(
        &c.0.join("03_project/active_run.json"),
        json!({"directory":"outside","ready":true}),
    );
    let before = records(&c.0);
    let (view, actions) = snapshot_with_jobs(&c.0).unwrap();
    assert_eq!(view.tasks.len(), 2);
    assert_eq!(view.unreadable, 0);
    assert!(actions.is_empty());
    for task in &view.tasks {
        assert_eq!(task.execution, Execution::ReviewRequired);
        assert_eq!(task.acceptance, Acceptance::Unverified);
        assert_eq!(task.next, Next::InspectEvidence);
        let v = serde_json::to_value(task).unwrap();
        assert_eq!(v["key"]["source"], "direct");
        assert!(task.manual_review.is_some());
        assert!(!v.to_string().contains("secret-operation"));
        if v["key"]["run_id"] == ID {
            assert_eq!(task.iteration, Some(1922));
            assert_eq!(v["max_residual"], 9.477e-6);
        } else {
            assert_eq!(task.iteration, None);
        }
    }
    let mut wf = crate::workflow::Workflow::default();
    wf.reset(c.0.to_string_lossy());
    let hint = crate::handoff::resume(&wf).unwrap();
    assert!(hint.contains("直算") && !hint.contains("start_solver"));
    assert!(crate::solver_job::summary(&c.0).unwrap().contains("直算"));
    assert_eq!(before, records(&c.0));
}

#[test]
fn direct_moved_or_broken_record_never_follows_other_cases() {
    let c = case();
    let other = case();
    let x = direct(&other.0, ID, true);
    let d = direct(&c.0, ID, true);
    fs::copy(x.join("run.json"), d.join("run.json")).unwrap();
    for corrupt in [false, true] {
        if corrupt {
            fs::write(d.join("run.json"), b"{malformed").unwrap();
        }
        let view = snapshot(&c.0).unwrap();
        assert_eq!(view.tasks.len(), 1);
        assert_eq!(view.unreadable, 1);
        assert_eq!(view.tasks[0].iteration, None);
        assert!(view.tasks[0].manual_review.is_some());
        assert!(!serde_json::to_string(&view)
            .unwrap()
            .contains(other.0.file_name().unwrap().to_str().unwrap()));
    }
}

#[test]
fn pressure_window_is_observation_only_and_needs_ten_consecutive_steps() {
    let c = case();
    let dir = bg(&c.0, "flow", "finished");
    let qfx = dir.join("flow.qfx");
    let dat = dir.join("flow-00010.dat");
    fs::write(&qfx, b"case").unwrap();
    fs::write(&dat, b"data").unwrap();
    save(
        &dir.join("state.json"),
        json!({"directory":dir, "job_id":"flow", "state":"finished", "exit":0,
        "iteration":10, "qfx":qfx, "qfx_sha":crate::validation::sha256(&qfx).unwrap(),
        "field":dat,"field_sha":crate::validation::sha256(&dat).unwrap()}),
    );
    fs::write(
        dir.join("fluid-A-Residual.dat"),
        FLUID.replace("\n7 ", "\n10 "),
    )
    .unwrap();
    let m = dir.join("fluid-A-Outlet_Pressure.dat");
    let mut text = String::from("#iter total_p\r\n");
    for i in 1..=10 {
        text.push_str(&format!("{i} {}\r\n", i + 4));
    }
    fs::write(&m, &text).unwrap();
    for name in [
        "fluid-A-00001.dat",
        "other-Pressure.dat",
        "fluid-A-token.dat",
    ] {
        fs::write(dir.join(name), &text).unwrap();
    }
    let row = one(&c.0);
    assert_eq!(row.last_ten.len(), 1);
    let w = &row.last_ten[0];
    assert_eq!(w.last, 14.);
    assert!((w.span_pct - 900. / 9.5).abs() < 1e-8);
    assert!(row.reference().is_none());
    for invalid in [
        text.replace("5 9\r\n", ""),
        text.replace("5 9", "5 NaN"),
        format!("{text}11 5\n"),
        text.replace("7 11", "6 11"),
    ] {
        fs::write(&m, invalid).unwrap();
        let row = one(&c.0);
        assert!(row.last_ten.is_empty());
        assert_eq!(row.acceptance, Acceptance::BackgroundArtifactsVerified);
    }
}

#[test]
fn orphaned_direct_history_prevents_a_fresh_gui_handoff_even_without_pointer() {
    let c = case();
    let mut wf = crate::workflow::Workflow::default();
    wf.reset(c.0.to_string_lossy());
    assert!(crate::handoff::resume(&wf).is_none());
    direct(&c.0, ID, false);
    let hint = crate::handoff::resume(&wf).unwrap();
    assert!(hint.contains("直算") && hint.contains("勿重投") && !hint.contains("\"tool\""));
}

#[test]
fn raw_solver_folders_are_observations_not_fabricated_receipts() {
    for sub in ["", "dat"] {
        let c = case();
        let dir = c.0.join(sub);
        fs::create_dir_all(&dir).unwrap();
        fs::write(c.0.join("duct-demo.qfx"), b"project").unwrap();
        fs::write(dir.join("fluid-Residual.dat"), FLUID).unwrap();
        fs::write(dir.join("duct-demo-00000.dat"), b"initial").unwrap();
        assert!(one(&c.0).manual_review.is_some());
        fs::write(dir.join("duct-demo-00007.dat"), b"field").unwrap();
        let before = records(&c.0);
        let t = one(&c.0);
        assert_eq!(t.execution, Execution::ReviewRequired);
        assert_eq!(t.acceptance, Acceptance::Unverified);
        assert_eq!(t.next, Next::InspectEvidence);
        assert!(t.reference().is_none() && t.manual_review.is_none());
        assert_eq!(t.iteration, Some(7));
        assert_eq!(records(&c.0), before);
        fs::write(dir.join("duct-demo-00008.dat"), b"future").unwrap();
        assert!(one(&c.0).manual_review.is_some());
        fs::write(c.0.join("other.qfx"), b"other").unwrap();
        let view = snapshot(&c.0).unwrap();
        assert!(view.tasks.is_empty() && view.unreadable > 0);
        fs::create_dir(c.0.join("00_agent")).unwrap();
        let view = snapshot(&c.0).unwrap();
        assert!(view.tasks.is_empty() && view.unreadable == 0);
    }
}
