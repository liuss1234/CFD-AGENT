use super::*;
use adapters::{POST, PRE, QJOB};

pub(super) struct Case(PathBuf);
impl std::ops::Deref for Case {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}
impl Drop for Case {
    fn drop(&mut self) {
        let tmp = real_path(&std::env::temp_dir());
        if self.0.parent() == Some(tmp.as_path())
            && real_path(&self.0) == self.0
            && self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("flow-test-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
pub(super) fn empty() -> Case {
    let path = std::env::temp_dir().join(format!("flow-test-{}", crate::run_store::unique_id()));
    fs::create_dir(&path).unwrap();
    Case(real_path(&path))
}
#[test]
fn discovery_never_ranks_by_time_or_reads_archived_inputs() {
    let root = empty();
    let project = root.join("03_project");
    let archive = project.join("archive");
    fs::create_dir_all(&archive).unwrap();
    fs::write(archive.join("old.sim"), b"old").unwrap();
    assert_eq!(inspect(&root)["action"], "supply_project");
    fs::write(project.join("换热 流道.QFX"), b"q").unwrap();
    let v = inspect(&root);
    assert_eq!(v["solver"], "qflux");
    assert_eq!(v["read_only"], true);
    assert_eq!(v["limit_unit"], "cores");
    let sim = root.join("trusted.SIM");
    fs::write(&sim, b"s").unwrap();
    let v = inspect(&root);
    assert_eq!(v["action"], "choose_input");
    assert_eq!(v["candidates"], 2);
    assert!(v.get("input").is_none());
    let v = inspect(&sim);
    assert_eq!(v["solver"], "star");
    assert_eq!(v["limit_unit"], "additional_steps");
    assert!(!root.join(STORE).exists());
}
#[test]
fn evidence_and_history_are_not_launch_permissions() {
    let root = empty();
    fs::create_dir_all(root.join(QJOB)).unwrap();
    fs::write(root.join("model.qfx"), b"q").unwrap();
    assert_eq!(inspect(&root)["action"], "inspect_history");
    fs::create_dir_all(root.join(STORE)).unwrap();
    assert_eq!(inspect(&root)["action"], "check_integrity");
    assert!(recover(&root).is_err());
}
#[test]
fn assistant_rejects_parameters_and_strips_untrusted_paths() {
    let root = empty();
    let c = root.to_str().unwrap();
    fs::write(root.join("secret-project.qfx"), b"q").unwrap();
    for bad in [
        json!({"path":c}),
        json!({"action":"run"}),
        json!({"install":"x"}),
        Value::Null,
    ] {
        assert!(assistant(c, &bad).is_err());
    }
    let v = assistant(c, &json!({})).unwrap();
    assert!(!v.contains("secret-project") && !v.contains("input_sha256"));
    assert!(v.contains("request_confirmation"));
    assert!(!root.join(STORE).exists());
}
#[test]
fn run_guard_binds_hash_limits_new_output_and_locality_before_creating() {
    let root = empty();
    let p = root.join("p.sim");
    fs::write(&p, b"abc").unwrap();
    let hash = digest(&p).unwrap();
    let out = root.join("new");
    for (budget, expected) in [(0, hash.as_str()), (1001, &hash), (1, "changed")] {
        assert!(run(&p, &out, &root, budget, expected).is_err());
        assert!(!out.exists());
    }
    assert!(run(&p, &root, &root, 1, &hash).is_err());
    assert!(local(Path::new("../escape")).is_err());
    assert!(local(Path::new(r"\\server\case")).is_err());
}
#[test]
fn atomic_receipts_roundtrip_nontrivial_star_residual_without_epsilon() {
    let root = empty();
    let p = root.join("proof.json");
    let n = 2.0786443573909914e-6_f64;
    let v = json!({"residual":n});
    publish(&p, &v).unwrap();
    assert!(identical(&p, &v).unwrap());
    assert!(!identical(&p, &json!({"residual":n.next_down()})).unwrap());
    assert!(publish(&p, &json!({})).is_err());
    assert!(identical(&p, &v).unwrap());
    fs::write(&p, b"{}").unwrap();
    assert!(!identical(&p, &v).unwrap());
}
#[test]
fn native_field_name_may_differ_but_must_be_unique_and_complete() {
    let root = empty();
    for f in [
        "case-00000.dat",
        "case-00086_1.dat",
        "a-Residual.dat",
        "fluid-00087.dat",
    ] {
        fs::write(root.join(f), b"x").unwrap();
    }
    assert!(adapters::unique_field(&root, 86).is_err());
    let p = root.join("different-inner-name-00086.dat");
    fs::write(&p, b"x").unwrap();
    assert_eq!(adapters::unique_field(&root, 86).unwrap(), p);
    fs::write(root.join("model-86.dat"), b"y").unwrap();
    assert!(adapters::unique_field(&root, 86).is_err());
}
fn qcase() -> (Case, Request) {
    let root = empty();
    for dir in [
        QJOB,
        "00_agent/flow/prepare",
        "00_agent/flow/reopen",
        "00_agent/precheck",
        "04_results",
    ] {
        fs::create_dir_all(root.join(dir)).unwrap();
    }
    let src = root.join(Solver::Qflux.source());
    fs::write(&src, b"input").unwrap();
    let req = Request {
        schema: 1,
        root: root.0.clone(),
        solver: Solver::Qflux,
        input_sha256: digest(&src).unwrap(),
        limit: 2,
    };
    publish(&root.join(REQUEST), &req).unwrap();
    let job = root.join(QJOB);
    let qfx = job.join("model.qfx");
    let field = job.join("renamed-00086.dat");
    fs::write(&qfx, b"project").unwrap();
    fs::write(&field, b"data").unwrap();
    fs::write(
        job.join("water-Residual.dat"),
        b"#iter continuity U.x\n86 0.01 0.002\n",
    )
    .unwrap();
    publish(&job.join("state.json"),&json!({"directory":job,"job_id":ID,"state":"finished","iteration":86,"exit":0,"source":src,"source_sha":req.input_sha256,"cores":2,"qfx":qfx,"qfx_sha":digest(&qfx).unwrap(),"field":field,"field_sha":digest(&field).unwrap()})).unwrap();
    let setup = json!({"mesh":{"cells":300},"solver":{"cores":2}});
    publish(&root.join(PRE), &json!({"setup":setup})).unwrap();
    publish(&root.join(POST),&json!({"setup":setup,"ranges":{"p":[-3.0,2.0],"U.x":[0,1],"U.y":[0,0],"U.z":[0,0],"U.mag":[0,1]}})).unwrap();
    for (p, source) in [
        ("prepare/model.qfx", src),
        ("reopen/model.qfx", qfx),
        ("reopen/result.dat", field),
    ] {
        fs::copy(source, root.join(STORE).join(p)).unwrap();
    }
    publish(&root.join("00_agent/precheck/latest.json"),&json!({"inputs":{"setup":SETUP,"qfx":{"path":req.solver.source()}},"gate":{"passed":true,"waived":[]},"findings":[]})).unwrap();
    (root, req)
}
fn sealed() -> Case {
    let (root, req) = qcase();
    publish(&root.join(SEAL), &req.evidence().unwrap()).unwrap();
    root
}
#[test]
fn restore_only_missing_derivatives_reverify_and_repeat_read_only() {
    let root = sealed();
    let v = inspect(&root);
    assert_eq!(v["action"], "restore_derived");
    assert_eq!(v["missing"], json!([REPORT, SETUP]));
    assert!(!root.join(REPORT).exists());
    let v = recover(&root).unwrap();
    assert_eq!(v["workflow_state"], "completed");
    assert_eq!(v["read_only"], false);
    assert_eq!(v["convergence_verified"], false);
    assert_eq!(v["iteration"], 86);
    assert_eq!(recover(&root).unwrap()["read_only"], true);
    assert_eq!(inspect(&root)["workflow_state"], "completed");
}
#[test]
fn competing_setup_prevents_any_partial_repair() {
    let root = sealed();
    publish(&root.join(SETUP), &json!({"override":true})).unwrap();
    assert!(recover(&root).is_err());
    assert!(!root.join(REPORT).exists());
    assert_eq!(read(&root.join(SETUP)).unwrap()["override"], true);
}
#[test]
fn interrupted_job_has_no_right_to_repair_or_relaunch() {
    let (root, _) = qcase();
    assert_eq!(inspect(&root)["workflow_state"], "unconfirmed");
    assert!(recover(&root).is_err());
    assert!(!root.join(REPORT).exists());
    assert!(resume(&root, &root).is_err());
    assert!(!root.join(RESUME).exists());
}
#[test]
fn no_repair_after_field_source_monitor_or_reopen_tamper() {
    for name in [
        "03_project/model.qfx",
        "03_project/qflux_runs/job-flow05/renamed-00086.dat",
        "03_project/qflux_runs/job-flow05/water-Residual.dat",
        PRE,
        POST,
        SEAL,
        "00_agent/precheck/latest.json",
    ] {
        let root = sealed();
        fs::write(root.join(name), b"corrupt").unwrap();
        assert!(recover(&root).is_err(), "{name}");
        assert_eq!(inspect(&root)["workflow_state"], "blocked");
        assert!(!root.join(REPORT).exists());
    }
}
#[test]
fn existing_report_cannot_launder_a_conflicting_receipt() {
    let root = sealed();
    recover(&root).unwrap();
    publish(&root.join(FAILURE), &json!({"stage":"solve"})).unwrap();
    assert_eq!(inspect(&root)["workflow_state"], "blocked");
    assert!(recover(&root).is_err());
}
#[test]
fn failed_or_previously_started_reopen_is_not_retried() {
    let (root, _) = qcase();
    publish(&root.join(FAILURE), &json!({"stage":"reopen_dat"})).unwrap();
    assert_eq!(inspect(&root)["action"], "inspect_field");
    assert!(resume(&root, &root).is_err());
    assert!(!root.join(RESUME).exists());
}

#[test]
fn finish_reason_is_distinct_from_success_and_predicts_no_retry() {
    use review::assessment;
    assert_eq!(
        assessment(Solver::Star, 80, Some(80), false).0,
        "requested_steps"
    );
    assert_eq!(
        assessment(Solver::Qflux, 2000, Some(2000), false).0,
        "iteration_limit"
    );
    assert_eq!(
        assessment(Solver::Qflux, 86, Some(300), true).0,
        "solver_reported_residual"
    );
    assert_eq!(
        assessment(Solver::Qflux, 86, Some(300), false).0,
        "stop_unclassified"
    );
}
#[test]
fn latest_precheck_can_advance_without_losing_original_binding() {
    let (root, req) = qcase();
    let latest = root.join("00_agent/precheck/latest.json");
    fs::copy(&latest, root.join(GATE)).unwrap();
    publish(&root.join(SEAL), &req.evidence().unwrap()).unwrap();
    fs::write(latest, b"unrelated new check").unwrap();
    assert_eq!(recover(&root).unwrap()["workflow_state"], "completed");
    fs::write(root.join(GATE), b"corrupted").unwrap();
    assert_eq!(inspect(&root)["workflow_state"], "blocked");
}
#[test]
fn standalone_solver_outputs_require_history_review() {
    let root = empty();
    fs::write(root.join("duct.qfx"), b"input").unwrap();
    fs::write(root.join("duct-00086.DAT"), b"data").unwrap();
    assert_eq!(inspect(&root)["action"], "inspect_history");
}

fn isolated() -> Case {
    let (root, mut req) = qcase();
    req.schema = 2;
    let frozen = root.join(adapters::FROZEN);
    fs::write(&frozen, b"original gui project").unwrap();
    req.input_sha256 = digest(&frozen).unwrap();
    fs::write(root.join(REQUEST), serde_json::to_vec_pretty(&req).unwrap()).unwrap();
    let src = root.join(req.solver.source());
    fs::create_dir(root.join(STORE).join("check")).unwrap();
    fs::copy(&src, root.join(STORE).join("check/model.qfx")).unwrap();
    fs::copy(root.join(PRE), root.join(adapters::CHECK)).unwrap();
    publish(&root.join(adapters::ROUTING),&json!({"schema":1,"source":req.input_sha256,"execution":digest(&src).unwrap(),"monitors":5})).unwrap();
    fs::write(
        root.join(QJOB).join("stdout.log"),
        b"qsolver: case precheck threw an exception\r\n",
    )
    .unwrap();
    publish(&root.join(SEAL), &req.evidence().unwrap()).unwrap();
    root
}
#[test]
fn isolation_keeps_both_identities_and_vendor_warning() {
    let root = isolated();
    let v = recover(&root).unwrap();
    assert_eq!(v["workflow_state"], "completed");
    assert_eq!(v["isolated_monitors"], 5);
    assert_ne!(v["execution_sha256"], v["input_sha256"]);
    assert_eq!(v["native_precheck_warning"], true);
    assert!(v["next"].as_str().unwrap().contains("QSolver"));
    assert_eq!(v["convergence_verified"], false);
}
#[test]
fn isolated_run_cannot_reuse_swapped_projection_or_routing() {
    for name in [
        adapters::ROUTING,
        adapters::CHECK,
        adapters::FROZEN,
        "03_project/model.qfx",
        "00_agent/flow/check/model.qfx",
        "03_project/qflux_runs/job-flow05/stdout.log",
    ] {
        let root = isolated();
        fs::write(root.join(name), b"other").unwrap();
        assert!(recover(&root).is_err(), "{name}");
        assert!(!root.join(REPORT).exists());
    }
}
#[test]
fn failed_isolation_is_a_prelaunch_stop() {
    let root = empty();
    fs::create_dir_all(root.join(STORE).join("prepare")).unwrap();
    let p = root.join(adapters::FROZEN);
    fs::write(&p, b"gui").unwrap();
    let req = Request {
        schema: 2,
        solver: Solver::Qflux,
        root: root.0.clone(),
        input_sha256: digest(&p).unwrap(),
        limit: 2,
    };
    publish(&root.join(REQUEST), &req).unwrap();
    publish(&root.join(FAILURE), &json!({"stage":"isolate_outputs"})).unwrap();
    let v = inspect(&root);
    assert_eq!(v["action"], "review_output_paths");
    assert_eq!(v["auto_resubmit"], false);
    assert!(recover(&root).is_err());
    assert!(!root.join(QJOB).exists());
}
