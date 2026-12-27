//! T01 全部数据在临时案例中合成。禁止连接 MCP、请求取消或提交仿真。
use super::*;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    fs,
};

const CONTROL: &str = "00_agent/pipeline";
const JOBS: &str = "03_project/qflux_runs";
const OP: &str = "00_agent/gui_operations/op-1.json";

struct Case(PathBuf);
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn save(path: &Path, data: Value) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, serde_json::to_vec(&data).unwrap()).unwrap();
}
fn case() -> Case {
    let p = std::env::temp_dir().join(format!("tasks-{}", crate::run_store::unique_id()));
    fs::create_dir(&p).unwrap();
    Case(real_path(&p))
}
fn gui(root: &Path) {
    fs::create_dir_all(root.join("03_project")).unwrap();
    fs::write(root.join("03_project/pipe.qfx"), b"qfx").unwrap();
    let j = json!({"adapter_version":1,"dispatch_protocol":1,"uses":"TF-QFLUX/solve.gui",
        "worker":"local","run_id":"1","job_id":"1","step_id":"solve","attempt":1,"host":"gui-99999",
        "qfx":"03_project/pipe.qfx","qfx_before":"q","setup_sha256":"s","mesh_sha256":"m",
        "expected_sha256":"e","sources":{"geometry":"pipe.step","geometry_sha256":"g","msh":"pipe.msh","msh_sha256":"m"}});
    save(&root.join(CONTROL).join("solve.json"), j);
}
fn marker() -> Value {
    json!({"run_id":"1","operation_id":"1","host":"gui-99999","qfx":"03_project/pipe.qfx"})
}
fn bind(root: &Path) {
    save(&root.join(CONTROL).join("dispatch.json"), marker());
    let v = json!({"submitted":true,"previous_task":0,
        "native":{"state":"running","task":1,"project":"03_project/pipe.qfx"}});
    save(
        &root.join(OP),
        json!({"action":"start_solver","state":"done","id":"1","host":"gui-99999",
        "output":v.to_string(),"token":"secret-operation"}),
    );
}
fn status(state: &str) -> Value {
    json!({"run_id":"1","native":{"state":state,"task":1,"project":"03_project/pipe.qfx","exit_code":0}})
}
fn bg(root: &Path, id: &str, state: &str) -> PathBuf {
    let dir = root.join(JOBS).join(format!("job-{id}"));
    save(
        &dir.join("state.json"),
        json!({"directory":dir,"job_id":id,"state":state,
        "submitted":"2026-12-22 12:01:02","token":"secret-worker","pid":4294967293u32,
        "error":"secret-error","exit":0}),
    );
    dir
}
fn one(root: &Path) -> Task {
    let mut v = snapshot(root).unwrap();
    assert!(v.read_only && !v.executable && !v.auto_resubmit);
    assert_eq!(v.tasks.len(), 1);
    v.tasks.pop().unwrap()
}
fn records(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut tree = BTreeMap::new();
    for e in fs::read_dir(root).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            tree.extend(records(&p));
        } else {
            tree.insert(
                p.clone(),
                (
                    fs::read(&p).unwrap(),
                    p.metadata().unwrap().modified().unwrap(),
                ),
            );
        }
    }
    tree
}

#[test]
fn same_id_same_pid_and_poisoned_latest_never_merge() {
    let a = case();
    let b = case();
    let mut keys = HashSet::new();
    for root in [&a.0, &b.0] {
        gui(root);
        bind(root);
        save(&root.join(CONTROL).join("status.json"), status("running"));
        bg(root, "1", "finished");
        bg(root, "2", "failed");
        save(
            &root.join(JOBS).join("latest_job.json"),
            json!({"job_id":"not-a-real-job"}),
        );
        let before = records(root);
        let view = snapshot(root).unwrap();
        assert_eq!(view.tasks.len(), 3);
        assert_eq!(
            view.tasks[1].submitted_at.as_deref(),
            Some("2026-12-22 12:01:02")
        );
        assert!(view.tasks[0].submitted_at.is_none());
        assert_eq!(view.unreadable, 0);
        assert_eq!(view.tasks[0].verified_native_task, Some(1));
        for t in view.tasks {
            assert_eq!(t.key.case, *root);
            assert!(keys.insert(t.key.clone()));
            assert!(!serde_json::to_string(&t).unwrap().contains("secret-"));
            assert!(t
                .evidence
                .iter()
                .all(|e| e.file.is_relative() && e.modified_unix_ms.is_some()));
        }
        assert_eq!(records(root), before);
    }
    assert_eq!(keys.len(), 6);
}

#[test]
fn gui_keeps_identity_through_late_receipt_and_never_issues_result() {
    let c = case();
    let root = &c.0;
    assert!(snapshot(root).unwrap().tasks.is_empty());
    assert!(records(root).is_empty());
    gui(root);
    let initial = one(root);
    assert_eq!(initial.execution, Execution::NotSent);
    assert!(initial.raw_state.is_none() && initial.iteration.is_none());
    let dir = root.join(CONTROL);
    save(&dir.join("dispatch.json"), marker());
    assert_eq!(one(root).execution, Execution::ReviewRequired);
    bind(root);
    let bound = one(root);
    assert_eq!(initial.key, bound.key);
    assert_eq!(bound.execution, Execution::Submitted);
    for (raw, expected) in [
        ("submitted", Execution::Submitted),
        ("running", Execution::Running),
        ("succeeded", Execution::Ended),
        ("failed", Execution::Failed),
        ("cancelled", Execution::Cancelled),
        ("future_state", Execution::ReviewRequired),
    ] {
        save(&dir.join("status.json"), status(raw));
        let task = one(root);
        assert_eq!(task.raw_state.as_deref(), Some(raw));
        assert_eq!(task.execution, expected);
        assert_eq!(task.acceptance, Acceptance::Unverified);
        assert!(task.iteration.is_none());
        assert!(!dir.join("result.json").exists());
    }
    let mut bad = status("succeeded");
    bad["native"]["exit_code"] = json!(3);
    save(&dir.join("status.json"), bad);
    assert_eq!(one(root).execution, Execution::ReviewRequired);
    save(&dir.join("status.json"), status("succeeded"));
    save(&dir.join("result.json"), json!({"run":{"run_id":"other"}}));
    let row = one(root);
    assert_eq!(row.execution, Execution::Ended);
    assert_eq!(row.acceptance, Acceptance::Conflict);
    assert_eq!(row.next, Next::InspectEvidence);
}

#[test]
fn gui_rejects_wrong_task_project_host_run_and_disconnected_status() {
    let c = case();
    let root = &c.0;
    gui(root);
    bind(root);
    let p = root.join(CONTROL).join("status.json");
    for (key, value) in [
        ("task", json!(2)),
        ("host", json!("gui-0")),
        ("project", json!("03_project/other.qfx")),
    ] {
        let mut v = status("succeeded");
        v["native"][key] = value;
        save(&p, v);
        assert_eq!(one(root).execution, Execution::ReviewRequired);
    }
    let mut other = status("running");
    other["run_id"] = json!("someone-else");
    for value in [other, json!({"run_id":"1","phase":"unknown"})] {
        save(&p, value);
        let t = one(root);
        assert_eq!(t.execution, Execution::ReviewRequired);
        assert!(t.raw_state.is_none());
    }
    fs::write(&p, b"{").unwrap();
    assert_eq!(one(root).execution, Execution::ReviewRequired);
    fs::write(root.join(CONTROL).join("solve.json"), b"{").unwrap();
    let bad = one(root);
    assert!(matches!(bad.key.origin, Origin::Gui { run_id: None, .. }));
    assert!(bad.verified_native_task.is_none());
}

#[test]
fn pending_cancel_is_not_a_terminal_and_gaps_require_review() {
    let c = case();
    let root = &c.0;
    gui(root);
    bind(root);
    let dir = root.join(CONTROL);
    let mut v = marker();
    v["task"] = json!(1);
    v["attempt"] = json!(1);
    v["decision"] = json!("unconfirmed");
    save(&dir.join("cancel.json"), v.clone());
    save(&dir.join("status.json"), status("running"));
    assert_eq!(one(root).execution, Execution::CancelPending);
    v["decision"] = json!("accepted");
    v["receipt"] = json!({"task":1,"cancel_requested":true});
    save(&dir.join("cancel.json"), v.clone());
    let pending = one(root);
    assert_eq!(pending.execution, Execution::CancelPending);
    assert_eq!(pending.raw_state.as_deref(), Some("running"));
    assert_eq!(pending.next, Next::Refresh);
    save(&dir.join("status.json"), status("cancelled"));
    assert_eq!(one(root).execution, Execution::Cancelled);
    fs::rename(dir.join("cancel.json"), root.join("held")).unwrap();
    v["attempt"] = json!(2);
    save(&dir.join("cancel-2.json"), v);
    let before = records(root);
    let t = one(root);
    assert_eq!(t.execution, Execution::ReviewRequired);
    assert_eq!(t.next, Next::InspectEvidence);
    assert!(t.evidence.iter().any(|e| e.file.ends_with("cancel-2.json")));
    assert_eq!(records(root), before);
}

#[test]
fn cancel_gap_preserves_only_the_verified_tasks_raw_observation() {
    let c = case();
    let root = &c.0;
    gui(root);
    bind(root);
    let dir = root.join(CONTROL);
    fs::write(dir.join("cancel-2.json"), b"{").unwrap();
    let p = dir.join("status.json");
    let mut observed = status("running");
    observed["native"]["step"] = json!(57);
    save(&p, observed.clone());
    let before = records(root);
    let t = one(root);
    assert_eq!(t.raw_state.as_deref(), Some("running"));
    assert_eq!(t.execution, Execution::ReviewRequired);
    assert_eq!(t.next, Next::InspectEvidence);
    assert!(t.iteration.is_none());
    assert_eq!(records(root), before);
    // 取消证据损坏不妨碍展示核实过的原始状态，但绝不可展示另一任务的状态。
    observed["native"]["task"] = json!(2);
    save(&p, observed);
    let other = one(root);
    assert_eq!(other.execution, Execution::ReviewRequired);
    assert!(other.raw_state.is_none());
}

#[test]
fn background_terminal_unknown_and_unreadable_do_not_hide_neighbors() {
    let c = case();
    let root = &c.0;
    for (raw, expected) in [
        ("finished", Execution::Ended),
        ("cancelled", Execution::Cancelled),
        ("failed", Execution::Failed),
        ("timed_out", Execution::TimedOut),
        ("running", Execution::ReviewRequired),
        ("unknown", Execution::ReviewRequired),
        ("untracked", Execution::ReviewRequired),
        ("future", Execution::ReviewRequired),
    ] {
        bg(root, "1", raw);
        let t = one(root);
        assert_eq!(t.execution, expected);
        assert_eq!(t.raw_state.as_deref(), Some(raw));
        assert!(t.iteration.is_none());
        assert_eq!(t.acceptance, Acceptance::Unverified);
        assert_eq!(t.next, Next::InspectEvidence);
    }
    let broken = bg(root, "2", "running");
    fs::write(broken.join("state.json"), b"{").unwrap();
    let other = bg(root, "3", "finished");
    save(
        &other.join("state.json"),
        json!({"job_id":"3","directory":broken,"state":"finished"}),
    );
    let before = records(root);
    let list = snapshot(root).unwrap();
    assert_eq!(list.tasks.len(), 3);
    assert_eq!(list.unreadable, 2);
    assert!(list.tasks[1..]
        .iter()
        .all(|t| t.execution == Execution::ReviewRequired && t.raw_state.is_none()));
    assert_eq!(records(root), before);
}

#[test]
fn background_artifact_verification_is_not_gui_acceptance() {
    let c = case();
    let root = &c.0;
    let dir = bg(root, "1", "finished");
    let qfx = dir.join("pipe.qfx");
    let field = dir.join("pipe-00007.dat");
    fs::write(&qfx, b"solver project").unwrap();
    fs::write(&field, b"verified field").unwrap();
    fs::write(
        dir.join("region-one-Residual.dat"),
        b"#iter continuity U\n7 0.01 0.02\n",
    )
    .unwrap();
    let state = json!({"job_id":"1","directory":dir,"state":"finished","exit":0,
        "field":field,"qfx":qfx,"iteration":7,
        "qfx_sha":crate::validation::sha256(&qfx).unwrap(),
        "field_sha":crate::validation::sha256(&field).unwrap()});
    save(&dir.join("state.json"), state);
    let before = records(root);
    let t = one(root);
    assert_eq!(t.iteration, Some(7));
    assert_eq!(t.acceptance, Acceptance::BackgroundArtifactsVerified);
    assert_eq!(t.next, Next::ViewResult);
    assert_eq!(records(root), before);
    fs::write(
        dir.join("region-two-Residual.dat"),
        b"#iter continuity U\n6 0.01 0.02\n",
    )
    .unwrap();
    let mixed = one(root);
    assert_eq!(mixed.acceptance, Acceptance::Conflict);
    assert!(mixed.iteration.is_none());
    fs::write(
        dir.join("region-two-Residual.dat"),
        b"#iter continuity U\n7 0.01 0.02\n",
    )
    .unwrap();
    fs::write(field, b"replaced field").unwrap();
    let changed = one(root);
    assert_eq!(changed.execution, Execution::Ended);
    assert_eq!(changed.acceptance, Acceptance::Conflict);
    assert_eq!(changed.next, Next::InspectEvidence);
}

/// 产品复验 T01-A/B：完整的单区、同末步双区，以及缺证据和文件角色错配。
fn completed_job(root: &Path) -> (PathBuf, Value) {
    let dir = bg(root, "complete", "finished");
    let qfx = dir.join("pipe.QFX");
    let field = dir.join("pipe-00007.dat");
    fs::write(&qfx, b"fixture-project").unwrap();
    fs::write(&field, b"fixture-field").unwrap();
    fs::write(
        dir.join("region-one-Residual.dat"),
        "#iter continuity U\n7 0.01 0.02\n",
    )
    .unwrap();
    let state = json!({"job_id":"complete","directory":dir,"state":"finished","exit":0,
        "field":field,"qfx":qfx,"iteration":7,
        "qfx_sha":crate::validation::sha256(&qfx).unwrap(),
        "field_sha":crate::validation::sha256(&field).unwrap()});
    save(&dir.join("state.json"), state.clone());
    (dir, state)
}

#[test]
fn every_detected_region_must_have_a_valid_complete_row() {
    let c = case();
    let (dir, _) = completed_job(&c.0);
    assert_eq!(
        one(&c.0).acceptance,
        Acceptance::BackgroundArtifactsVerified
    );
    let second = dir.join("region-two-Residual.dat");
    for text in [
        "#iter continuity U\n",
        "#iter continuity U\n7 NaN 0.03\n",
        "bad header\n7 0.01 0.02\n",
        "#iter continuity U\n7 0.03",
    ] {
        fs::write(&second, text).unwrap();
        let before = records(&c.0);
        let row = one(&c.0);
        assert_eq!(row.raw_state.as_deref(), Some("finished"));
        assert_eq!(row.execution, Execution::Ended);
        assert_eq!(row.iteration, None);
        assert_eq!(row.acceptance, Acceptance::Conflict);
        assert_eq!(row.next, Next::InspectEvidence);
        assert!(row
            .evidence
            .iter()
            .any(|e| e.file.ends_with("region-two-Residual.dat") && e.problem.is_some()));
        assert_eq!(before, records(&c.0));
    }
    // 正在写入的半行不得替代上一个完整有效步，也不能使两份有效证据失效。
    fs::write(second, "#iter continuity U\n7 0.01 0.02\n8 0.0").unwrap();
    let both = one(&c.0);
    assert_eq!(both.iteration, Some(7));
    assert_eq!(both.acceptance, Acceptance::BackgroundArtifactsVerified);
    assert_eq!(both.next, Next::ViewResult);
}

#[test]
fn matching_hash_cannot_turn_a_dat_log_or_empty_file_into_a_project() {
    let c = case();
    let (dir, mut state) = completed_job(&c.0);
    let field = dir.join("pipe-00007.dat");
    let log = dir.join("worker.log");
    let empty = dir.join("empty.qfx");
    let alias = dir.join("alias.qfx");
    fs::write(&log, b"fixture-log").unwrap();
    fs::write(&empty, b"").unwrap();
    fs::hard_link(&field, &alias).unwrap();
    fs::remove_file(dir.join("pipe.QFX")).unwrap();
    for slot in [field, log, empty, alias] {
        state["qfx"] = json!(slot);
        state["qfx_sha"] = json!(crate::validation::sha256(&slot).unwrap());
        save(&dir.join("state.json"), state.clone());
        let before = records(&c.0);
        let row = one(&c.0);
        assert_eq!(row.execution, Execution::Ended);
        assert_eq!(row.acceptance, Acceptance::Conflict);
        assert_eq!(row.next, Next::InspectEvidence);
        assert!(row.note.is_some_and(|n| n.contains("QFX")));
        assert_eq!(before, records(&c.0));
    }
}

#[test]
#[ignore = "QFA_SOLVED_ROOT：只读重建已签收的圆管任务视图，不连接 GUI"]
fn read_signed_pipe_task_view() {
    let root = PathBuf::from(std::env::var_os("QFA_SOLVED_ROOT").expect("未指定只读圆管案例"));
    let view = snapshot(&root).unwrap();
    assert!(view.read_only && !view.executable && !view.auto_resubmit);
    let gui: Vec<_> = view
        .tasks
        .iter()
        .filter(|t| matches!(t.key.origin, Origin::Gui { .. }))
        .collect();
    assert_eq!(gui.len(), 1);
    let task = gui[0];
    assert_eq!(task.execution, Execution::Ended);
    assert_eq!(task.acceptance, Acceptance::GuiResultVerified);
    assert_eq!(task.native_images_verified, Some(true));
    assert_eq!(task.raw_state.as_deref(), Some("succeeded"));
    let ev = crate::pipeline::qflux::audit(&root).unwrap().unwrap();
    assert!(task.iteration.is_some_and(|n| (1..=300).contains(&n)));
    assert_eq!(task.iteration, ev["monitors"]["iteration"].as_u64());
    assert!(task.max_residual.is_some_and(|v| v <= 1e-6));
    let reference = task.reference().unwrap();
    assert!(reference.contains("5280 个单元") && reference.contains("0.01 m/s"));
    assert!(reference.contains("997 kg/m³") && reference.contains("0.00089 Pa·s"));
    assert!(reference.contains("质量不平衡") && !reference.contains("gui-") && !reference.contains(":\\"));
    assert_eq!(task.next, Next::ViewResult);
    println!("TASK_VIEW {}", serde_json::to_string(&view).unwrap());
}

#[path = "recovery_tests.rs"]
mod recovery_tests;

#[path = "real_case_tests.rs"]
mod real_case_tests;
