//! 对审计发现的失败场景做行为回归；合成文件只用于调度/门禁测试。
use super::*;
use crate::config::Config;
use crate::process::CmdSpec;
use crate::workflow::Workflow;
use std::path::PathBuf;
use std::sync::{atomic::{AtomicBool}, Arc};
use super::solver::archive_qflux_results;
use super::solver::validation::verify_solve;
use super::common::run_and_report;
use std::time::{SystemTime, UNIX_EPOCH};

fn root(label: &str) -> PathBuf {
    let id = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let path =
        std::env::temp_dir().join(format!("qflux-repair-{label}-{}-{id}", std::process::id()));
    std::fs::create_dir_all(&path).unwrap();
    path
}

#[test]
fn nonzero_exit_is_a_failed_tool_and_stage() {
    let path = root("exit");
    let mut cfg = Config::default();
    cfg.workspace = path.to_string_lossy().into();
    let mut wf = Workflow::default();
    wf.reset(cfg.workspace.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_| {};
    // 受限模式禁止解释器内联代码（-c），改用磁盘脚本，退出码语义保持不变。
    let script = path.join("exit17.py");
    std::fs::write(&script, "import sys\nsys.exit(17)\n").unwrap();
    let command = serde_json::json!({
        "program": crate::test_python(),
        "args": [script.to_string_lossy()]
    })
    .to_string();
    let out = execute(
        "run_command",
        &command,
        &mut ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        },
    );
    assert!(!out.ok, "{}", out.content);
    assert!(out.content.contains("17"));
    assert_eq!(wf.steps.last().unwrap().status, StepStatus::Err);
    assert_eq!(wf.stage, Stage::Failed);
}

#[test]
fn failed_spawn_finishes_the_step() {
    let path = root("spawn");
    let mut cfg = Config::default();
    cfg.workspace = path.to_string_lossy().into();
    let mut wf = Workflow::default();
    wf.reset(cfg.workspace.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_| {};
    let spec = CmdSpec::new(path.join("absent-executable").to_string_lossy());
    assert!(run_and_report(
        &mut ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit
        },
        &spec,
        "启动探针",
        Stage::Geometry,
        1
    )
    .is_err());
    assert_eq!(wf.steps.last().unwrap().status, StepStatus::Err);
    assert_eq!(wf.stage, Stage::Failed);
}

#[test]
fn converged_residual_without_final_field_is_rejected() {
    let path = root("field");
    std::fs::write(
        path.join("fluid-Residual.dat"),
        "#iter continuity U.x\n10 1e-7 2e-7\n",
    )
    .unwrap();
    assert!(!verify_solve(&path, 1e-4).ok);
}

#[test]
fn negative_residual_is_rejected() {
    let path = root("negative");
    std::fs::write(
        path.join("fluid-Residual.dat"),
        "#iter continuity U.x\n10 -1 -2\n",
    )
    .unwrap();
    std::fs::write(path.join("case-00010.dat"), b"synthetic field").unwrap();
    assert!(!verify_solve(&path, 1e-4).ok);
}

#[test]
fn invalid_parameters_are_rejected_before_any_config_change() {
    let path = root("args");
    let mut cfg = Config::default();
    cfg.workspace = path.to_string_lossy().into();
    let original = cfg.qflux.cores;
    let mut wf = Workflow::default();
    wf.reset(cfg.workspace.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    for args in [
        r#"{"cores":-2}"#,
        r#"{"cores":2.5}"#,
        r#"{"workspace":"changed","cores":0}"#,
    ] {
        assert!(!execute("configure", args, &mut ctx).ok);
        assert_eq!(ctx.cfg.qflux.cores, original);
        assert_ne!(ctx.cfg.workspace, "changed");
    }
    assert!(
        !execute(
            "run_command",
            r#"{"program":"python","args":[123]}"#,
            &mut ctx
        )
        .ok
    );
    assert!(
        !execute(
            "run_mesh",
            r#"{"input":"unused.geo","size_m":-0.001}"#,
            &mut ctx
        )
        .ok
    );
}

#[test]
fn closed_output_pipes_do_not_disable_deadlines() {
    let mut spec = CmdSpec::new(crate::test_python());
    spec.args = vec![
        "-c".into(),
        "import os,time;os.close(1);os.close(2);time.sleep(2)".into(),
    ];
    let mut limits = crate::process::Limits::new();
    limits.timeout = Some(std::time::Duration::from_millis(200));
    let outcome =
        crate::process::run(&spec, &Arc::new(AtomicBool::new(false)), limits, |_, _| {}).unwrap();
    assert!(outcome.timed_out && !outcome.success);
}

#[test]
fn archives_keep_history_and_latest_points_to_new_data() {
    let case = root("archive");
    let project = case.join(DIR_PROJECT);
    let data = project.join("core/data");
    std::fs::create_dir_all(&data).unwrap();
    let source = data.join("case-00001.dat");
    std::fs::write(&source, "first synthetic run").unwrap();
    let first = archive_qflux_results(QStage::Solve, true, &case, &project).unwrap();
    std::fs::write(&source, "second synthetic run").unwrap();
    let second = archive_qflux_results(QStage::Solve, true, &case, &project).unwrap();
    assert_ne!(first, second);
    assert_eq!(
        std::fs::read_to_string(case.join(DIR_RESULTS).join(&first[0])).unwrap(),
        "first synthetic run"
    );
    assert_eq!(
        std::fs::read_to_string(case.join(DIR_RESULTS).join(&second[0])).unwrap(),
        "second synthetic run"
    );
    let current: Value =
        serde_json::from_slice(&std::fs::read(case.join(DIR_RESULTS).join("latest.json")).unwrap())
            .unwrap();
    assert_eq!(
        crate::validation::sha256(
            &case
                .join(DIR_RESULTS)
                .join(current["directory"].as_str().unwrap())
                .join("case-00001.dat")
        )
        .unwrap(),
        current["files"][0]["sha256"]
    );
}

#[test]
fn input_copy_and_source_changes_cannot_reuse_previous_core() {
    let project = root("source");
    let source = project.join("source.qfx");
    std::fs::write(&source, "synthetic source one").unwrap();
    let run = crate::run_store::prepare(&project, &source).unwrap();
    assert!(
        crate::run_store::active(&project).is_err(),
        "前处理失败/未完成时不可沿用旧 CASE"
    );
    let memory = run.join("case.memory");
    std::fs::write(&memory, "synthetic memory").unwrap();
    crate::run_store::ready(&project, &run, &memory).unwrap();
    assert_eq!(crate::run_store::active(&project).unwrap(), run);
    std::fs::write(&source, "changed source").unwrap();
    assert!(crate::run_store::active(&project).is_err());
    assert_eq!(
        std::fs::read_to_string(run.join("input.qfx")).unwrap(),
        "synthetic source one"
    );
}

#[test]
fn field_and_residual_iterations_must_match() {
    let path = root("iteration");
    std::fs::write(
        path.join("fluid-Residual.dat"),
        "#iter continuity\n10 1e-7\n",
    )
    .unwrap();
    std::fs::write(path.join("case-00009.dat"), "synthetic previous field").unwrap();
    assert!(!verify_solve(&path, 1e-4).ok);
}

#[test]
fn empty_mpi_configuration_really_selects_serial_mode() {
    let path = root("mpi");
    let mut cfg = Config::default();
    cfg.workspace = path.to_string_lossy().into();
    let mut wf = Workflow::default();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_| {};
    let out = execute(
        "configure",
        r#"{"qflux_mpi":""}"#,
        &mut ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        },
    );
    assert!(out.ok && adapters::qflux_is_serial(&cfg));
}

#[test]
fn field_checker_uses_configured_runtime_environment() {
    // 仅测试环境与校验报告契约；合成数据不代表实际场文件验收。
    let path = root("checker-env");
    let data = path.join("field.dat");
    std::fs::write(&data, "synthetic contract input").unwrap();
    std::fs::write(path.join("input.qfx"), "synthetic QFX").unwrap();
    let checker = path.join("checker.py");
    std::fs::write(&checker, r#"import sys,os,json,hashlib,pathlib
assert os.environ.get('QFLUX_VALIDATION_PROBE') == 'loaded'
r=json.loads(pathlib.Path(sys.argv[1]).with_suffix('.json').read_text(encoding='utf-8'))
digest=lambda p: hashlib.sha256(pathlib.Path(p).read_bytes()).hexdigest()
out=dict(kind='field',valid=True,input_sha256=digest(r['input']),qfx_sha256=digest(r['qfx']),zones=[dict(cells=1,fields={'p':{}})])
pathlib.Path(r['report']).write_text(json.dumps(out),encoding='utf-8')
"#).unwrap();
    let mut cfg = Config::default();
    cfg.qflux.check_exe = crate::test_python();
    cfg.qflux.check_args_template = format!("\"{{exe}}\" \"{}\" \"{{script}}\"", checker.display());
    #[cfg(windows)]
    let (env_name, env_text) = (
        "runtime setup.bat",
        "@set QFLUX_VALIDATION_PROBE=loaded\r\n",
    );
    #[cfg(not(windows))]
    let (env_name, env_text) = ("runtime.sh", "export QFLUX_VALIDATION_PROBE=loaded\n");
    let env_script = path.join(env_name);
    std::fs::write(&env_script, env_text).unwrap();
    cfg.qflux.env_script = env_script.to_string_lossy().into();
    let result = crate::validation::run(
        &cfg,
        &path,
        &data,
        "field",
        3,
        &Arc::new(AtomicBool::new(false)),
        |_| {},
    );
    assert!(result.is_ok(), "{result:?}");
}
