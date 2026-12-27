use super::*;
use evidence::{compare, parse};
const SOLVE:&str="field\t15\t20\t2\t450\t0.56\t0.105\nreport\tMassFlowReport\tterminal\tkg/s\t-1.25\nresidual\tcontinuity\t0.002\ncomplete\n";
fn reopened() -> String {
    SOLVE.replacen("15\t20", "20\t20", 1)
}
#[test]
fn no_stale_step_or_modified_native_quantity() {
    let a = parse(SOLVE).unwrap();
    let r = reopened();
    let b = parse(&r).unwrap();
    compare(&a, &b, 5).unwrap();
    assert!(compare(&a, &b, 6).is_err());
    for (old, new) in [
        ("20\t20", "19\t19"),
        ("20\t20", "20\t21"),
        ("0.56", "0.55"),
        ("0.105", "0.135"),
        ("450", "449"),
        ("kg/s", "kg/h"),
        ("-1.25", "1.25"),
        ("0.002", "0.003"),
    ] {
        assert!(
            compare(&a, &parse(&r.replace(old, new)).unwrap(), 5).is_err(),
            "{old}"
        );
    }
}
#[test]
fn reject_truncation_duplicates_negative_and_nan() {
    for (old, new) in [
        ("complete", ""),
        ("complete", "residual\tcontinuity\t0.1\ncomplete"),
        ("0.56", "NaN"),
        ("-1.25", "-inf"),
        ("0.002", "-1"),
        ("450", "0"),
        ("0.105", "-3"),
        ("complete", "complete\nsecret"),
    ] {
        assert!(parse(&SOLVE.replace(old, new)).is_err(), "{old}");
    }
}
#[test]
fn reject_arbitrary_macros_argument_injection_and_remote_paths() {
    assert!(valid_id("ok-01_03"));
    for bad in ["", "...", "../case", "-x y", "foo/1", "token", "a;run"] {
        assert!(!valid_id(bad));
    }
    assert!(!local(Path::new(r"\\network\SIM")));
    assert!(!local(Path::new("relative.sim")));
    assert_eq!(MACRO.matches("STEPS = 0;").count(), 1);
    assert_eq!(problem("License checkout failed", false), Problem::License);
    assert_eq!(problem("NEED_STEADY_CONTINUUM", false), Problem::Setup);
    assert_eq!(problem("STEP_MISMATCH", false), Problem::Steps);
    assert_eq!(problem("License checkout failed", true), Problem::Reopen);
}
struct Case(PathBuf);
impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn fixture() -> (Case, PathBuf) {
    let root =
        std::env::temp_dir().join(format!("star-evidence-{}", crate::run_store::unique_id()));
    fs::create_dir(&root).unwrap();
    let root = Case(real_path(&root));
    let dir = dirs(&root.0).unwrap().join("job-review");
    fs::create_dir(&dir).unwrap();
    let req = Request {
        schema: 1,
        directory: dir.clone(),
        id: "review".into(),
        steps: 5,
        version: "test".into(),
        input_sha256: {
            write(&dir, "source.sim", b"source").unwrap();
            digest(&dir, "source.sim").unwrap()
        },
        submitted: now(),
    };
    write(&dir, "request.json", &serde_json::to_vec(&req).unwrap()).unwrap();
    (root, dir)
}
#[test]
fn incomplete_failed_and_unknown_never_mark_verified() {
    let (root, dir) = fixture();
    let row = observe(&root.0, "review").unwrap();
    assert_eq!(row.execution, Execution::ReviewRequired);
    write(&dir, "failure.json", br#""setup""#).unwrap();
    let snap = task_view::snapshot(&root.0).unwrap();
    assert_eq!(snap.tasks.len(), 1);
    let t = &snap.tasks[0];
    assert_eq!(t.execution, Execution::Failed);
    assert_eq!(t.acceptance, Acceptance::Unverified);
    assert_eq!(
        t.manual_review.as_ref().unwrap().reason,
        Problem::Setup.reason()
    );
    write(&dir, "verified.json", b"{}").unwrap();
    assert!(observe(&root.0, "review").is_err());
}
#[test]
fn snapshot_rechecks_every_evidence_file_and_never_exports_raw_report_text() {
    let (root, dir) = fixture();
    fs::create_dir(dir.join("reopen")).unwrap();
    for f in ["terminal.sim", "reopen/terminal.sim"] {
        write(&dir, f, b"new field").unwrap();
    }
    write(&dir, "solve.tsv", SOLVE.as_bytes()).unwrap();
    write(&dir, "reopen/readback.tsv", reopened().as_bytes()).unwrap();
    let proof = Proof {
        request: digest(&dir, "request.json").unwrap(),
        terminal: digest(&dir, "terminal.sim").unwrap(),
        solve: digest(&dir, "solve.tsv").unwrap(),
        readback: digest(&dir, "reopen/readback.tsv").unwrap(),
        ended: now(),
    };
    write(&dir, "verified.json", &serde_json::to_vec(&proof).unwrap()).unwrap();
    let snap = task_view::snapshot(&root.0).unwrap();
    assert_eq!(snap.tasks.len(), 1);
    let t = &snap.tasks[0];
    assert_eq!(t.acceptance, Acceptance::StarFieldVerified);
    assert_eq!(t.next, task_view::Next::ViewResult);
    assert!(t.reference().is_none());
    let msg = status(root.0.to_str().unwrap(), "review").unwrap();
    assert!(!msg.contains("terminal") && !msg.contains("source.sim"));
    for f in [
        "source.sim",
        "terminal.sim",
        "solve.tsv",
        "reopen/readback.tsv",
        "reopen/terminal.sim",
        "request.json",
        "verified.json",
    ] {
        let path = dir.join(f);
        let old = fs::read(&path).unwrap();
        fs::write(&path, b"corrupt").unwrap();
        let view = task_view::snapshot(&root.0).unwrap();
        assert_eq!(view.tasks[0].acceptance, Acceptance::Conflict, "{f}");
        assert!(view.tasks[0].iteration.is_none());
        assert_eq!(view.tasks[0].next, task_view::Next::InspectEvidence);
        fs::write(path, old).unwrap();
    }
}
