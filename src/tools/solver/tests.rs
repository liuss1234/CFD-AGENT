//! 随领域实现迁移的原有回归测试，保留原始断言。

use super::*;
use crate::adapters::{self, QStage};
use crate::config::{Config};
use crate::workflow::{Stage, StepStatus, Workflow};
use std::sync::atomic::{AtomicBool};
use std::sync::{Arc};
use crate::tools::{execute, ToolEv, DIR_PROJECT, DIR_RESULTS, ToolCtx};
use crate::tools::solver::validation::{SolveCheck, apply_solve_check, read_residuals, verify_solve};
use crate::tools::context::ctx_setup;

#[test]
fn unconverged_qflux_result_is_not_archived() {
    let root = std::env::temp_dir().join(format!("qfa-archive-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join(DIR_PROJECT);
    let data = project.join(adapters::CORE_SUBDIR).join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("demo-00005.dat"), b"flow field").unwrap();

    for stage in [QStage::Solve, QStage::Recombine] {
        let copied = archive_qflux_results(stage, false, &root, &project).unwrap();
        assert!(copied.is_empty());
        assert!(!root.join(DIR_RESULTS).exists());
    }

    std::fs::write(
        data.join("fluid-Residual.dat"),
        "#iter continuity\n5 1e-7\n",
    )
    .unwrap();
    let copied = archive_qflux_results(QStage::Solve, true, &root, &project).unwrap();
    assert!(copied.iter().any(|path| path.ends_with("demo-00005.dat")));
    assert!(copied
        .iter()
        .all(|path| root.join(DIR_RESULTS).join(path).is_file()));
    let _ = std::fs::remove_dir_all(&root);
}

/// 单核无需外部 partition/recombine；没有官方读取器时不能放行合成场。
#[test]
fn serial_qflux_skips_partition_and_recombine_commands() {
    let root = std::env::temp_dir().join(format!("qfa-serial-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let project = root.join(DIR_PROJECT);
    let case = project.join(adapters::CORE_SUBDIR).join("case");
    let data = project.join(adapters::CORE_SUBDIR).join("data");
    std::fs::create_dir_all(&case).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(case.join("SaveData.memory"), b"case").unwrap();

    let mut cfg = Config::default();
    cfg.workspace = root.to_string_lossy().to_string();
    cfg.qflux.live_gui = false; // 命令行求解测试需关闭实时 GUI 门禁
    cfg.qflux.mpi.clear();
    cfg.qflux.cores = 4; // MPI 留空仍明确采用串行模式。
    let mut wf = Workflow::default();
    wf.reset(root.to_string_lossy().to_string());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_event: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };

    let partition = execute("qflux_run", r#"{"stage":"partition"}"#, &mut ctx);
    assert!(partition.ok, "{}", partition.content);
    assert!(partition.content.contains("跳过"));
    // 分区不再有独立里程碑，只影响当前阶段显示
    assert_eq!(ctx.wf.stage, Stage::Partition);

    std::fs::write(
        data.join("fluid-Residual.dat"),
        "#iter continuity U.x walltime lefttime\n1 1e-5 2e-5 0.1 0\n",
    )
    .unwrap();
    std::fs::write(data.join("SaveData-00001.dat"), b"field").unwrap();
    let recombine = execute("qflux_run", r#"{"stage":"recombine"}"#, &mut ctx);
    assert!(!recombine.ok, "未配置独立读取器，不得将合成场判为已验收");
    assert!(recombine.content.contains("无需 recombine.exe"));
    assert!(!ctx.wf.solve_done);
    assert!(!ctx.wf.post_done, "合并与残差核验不能代替出图/统计后处理");
    assert_eq!(ctx.wf.stage, Stage::Failed);
    assert!(!root.join(DIR_RESULTS).join("latest.json").exists());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn qflux_live_offline_validation_requires_a_verified_interpreter() {
    let (mut cfg,mut wf,cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let mut ctx = ToolCtx { cfg:&mut cfg,wf:&mut wf,cancel:&cancel,emit:&mut emit };
    let out = execute("qflux_validate", r#"{"input":"mesh.cgns","expected":"expected.json"}"#, &mut ctx);
    assert!(!out.ok && out.content.contains("自动探测运行时"));
    let out = execute("qflux_validate", r#"{"input":"case.qfx","expected":"expected.json","save_project":true}"#, &mut ctx);
    assert!(!out.ok, "固定验收工具不能接受保存工程或任意代码参数");
}

#[test]
fn qflux_live_script_validates_sources_and_avoids_reinitializing_gui() {
    let (mut cfg,mut wf,cancel) = ctx_setup();
    let mut emit = |_e: ToolEv| {};
    let ctx = ToolCtx { cfg:&mut cfg,wf:&mut wf,cancel:&cancel,emit:&mut emit };
    assert_eq!(qflux_script_source(r#"{"code":"print('GUI')"}"#, &ctx).unwrap(), "print('GUI')");
    assert!(qflux_script_source(r#"{"code":"print(1)","script":"a.py"}"#, &ctx).is_err());
    assert!(qflux_script_source(r#"{"code":"from qfxPyApi import qxapp; qxapp.initialize()"}"#, &ctx).is_err());
    assert!(qflux_script_source(r#"{"script":"../../outside.py"}"#, &ctx).is_err());
    for api in ["ICmdGetPostSceneJsonOffscreen", "ICmdExportPostImageOffScreen", "offscreen_renderer.exe"] {
        assert!(validate_qflux_gui_code(&format!("cmd.{api}()")).is_err());
    }
    assert!(validate_qflux_gui_code("cmd.ICmdExportPostImage(p); cmd.ICmdExportChartWindowImage(c)").is_ok());
}

/// 残差文件解析：跳过 iter/walltime/lefttime，只保留物理量残差
#[test]
fn parses_residual_table() {
    let dir = std::env::temp_dir().join(format!("qfa-res-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let text = " #iter   continuity          U.x          U.y          U.z    walltime    lefttime\n\
                     1   1.0000e+00   1.0000e+00   1.0000e+00   1.0000e+00  3.4671e-01  1.0398e+03\n\
                     2   4.3467e-07   5.4335e-06   9.9858e-06   5.5918e-06  1.2209e+02  3.2842e+02\n";
    std::fs::write(dir.join("fluid-Residual.dat"), text).unwrap();
    let records = read_residuals(&dir);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].iter, Some(2));
    assert_eq!(records[0].file, "fluid-Residual.dat");
    assert_eq!(records[0].values.len(), 4);
    assert_eq!(records[0].values[0].0, "continuity");
    assert!((records[0].values[0].1 - 4.3467e-07).abs() < 1e-12);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 退出码为 0 但残差不达标时不得记为求解完成
#[test]
fn solve_check_requires_converged_residual() {
    let dir = std::env::temp_dir().join(format!("qfa-solve-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let summary = verify_solve(&dir, 1e-4);
    assert!(!summary.ok, "{}", summary.detail);

    let text = "#iter continuity U.x\n1 1.0 1.0\n2 3.0e-3 2.0e-3\n";
    std::fs::write(dir.join("fluid-Residual.dat"), text).unwrap();
    let summary = verify_solve(&dir, 1e-4);
    assert!(!summary.ok, "未收敛不应通过：{}", summary.detail);

    let text = "#iter continuity U.x\n1 1.0 1.0\n2 3.0e-6 2.0e-6\n";
    std::fs::write(dir.join("fluid-Residual.dat"), text).unwrap();
    std::fs::write(
        dir.join("case-00002.dat"),
        b"synthetic field for file/iteration gate",
    )
    .unwrap();
    let summary = verify_solve(&dir, 1e-4);
    assert!(summary.ok, "{}", summary.detail);
    let _ = std::fs::remove_dir_all(&dir);
}

/// 退出码成功但收敛核验失败时，工作流与步骤都必须置为失败。
#[test]
fn failed_solve_check_marks_workflow_failed() {
    let mut wf = Workflow::default();
    let idx = wf.begin_step(Stage::Solve, "QFLUX 求解");
    wf.end_step(idx, true, "退出码 0");
    let check = SolveCheck {
        ok: false,
        detail: "最大残差 1.0e+00 超过阈值".into(),
    };
    let verified = apply_solve_check(&mut wf, &check);
    assert!(!verified);
    assert!(!wf.solve_done);
    assert_eq!(wf.stage, Stage::Failed);
    assert_eq!(wf.steps[idx].status, StepStatus::Err);
    assert!(wf.steps[idx].note.contains("超过阈值"));
}

/// 真实 CLI 把残差写到 core/data，核验需要能找到该位置
#[test]
fn solve_check_reads_core_data_dir() {
    let dir = std::env::temp_dir().join(format!("qfa-solve-data-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("core").join("data");
    std::fs::create_dir_all(&data).unwrap();
    let text = "#iter continuity U.x U.y U.z epsilon k walltime lefttime\n\
                     1 0.0 1.0 1.0 1.0 7.5e-1 1.0 5.3e-2 5.3e1\n\
                     2 0.0 2.0e-6 3.0e-6 1.0e-6 4.0e-6 5.0e-6 6.5e-2 3.2e1\n";
    std::fs::write(data.join("fluid-Residual.dat"), text).unwrap();
    std::fs::write(
        data.join("case-00002.dat"),
        b"synthetic field for file/iteration gate",
    )
    .unwrap();
    let summary = verify_solve(&dir, 1e-4);
    assert!(summary.ok, "{}", summary.detail);
    assert!(
        summary.detail.contains("fluid-Residual.dat@2"),
        "{}",
        summary.detail
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// 多区域结果逐个验收；不能只挑 fluid 残差而漏掉其他区域。
#[test]
fn solve_check_checks_every_region_residual() {
    let dir = std::env::temp_dir().join(format!("qfa-solve-regions-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let data = dir.join("core").join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(
        data.join("fluid-Residual.dat"),
        "#iter continuity U.x walltime lefttime\n1 1.0 1.0 5e5 1e5\n2 2e-5 3e-5 6e5 0\n",
    )
    .unwrap();
    std::fs::write(
        data.join("solid-Residual.dat"),
        "#iter energy walltime lefttime\n1 1.0 7e5 1e5\n2 4e-4 8e5 0\n",
    )
    .unwrap();
    let summary = verify_solve(&dir, 1e-4);
    assert!(!summary.ok, "solid 残差超过阈值：{}", summary.detail);
    assert!(summary.detail.contains("solid-Residual.dat"));
    assert!(summary.detail.contains("4.00e-4"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// NaN/Inf 不能被解析器忽略或当作小残差。
#[test]
fn solve_check_rejects_non_finite_residuals() {
    let dir = std::env::temp_dir().join(format!("qfa-solve-nan-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("fluid-Residual.dat"),
        "#iter continuity U.x walltime lefttime\n1 NaN Inf 1e9 0\n",
    )
    .unwrap();
    let summary = verify_solve(&dir, 1e-4);
    assert!(!summary.ok, "{}", summary.detail);
    assert!(summary.detail.contains("NaN/Inf"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// P1-B1：expected 清单必须先满足最小契约，空壳 JSON 不能进入验收脚本。
#[test]
fn expected_manifest_requires_minimal_contract() {
    let dir = std::env::temp_dir().join(format!("qfa-expected-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("expected.json");
    let cases: &[(&str, &str)] = &[
        (r#"{}"#, "units"),
        (r#"{"units":"m"}"#, "regions"),
        (r#"{"units":"m","regions":{}}"#, "regions"),
        (
            r#"{"units":"m","regions":{"fluid":{"cells":0,"nodes":10,"boundaries":{"inlet":1}}}}"#,
            "cells",
        ),
        (
            r#"{"units":"m","regions":{"fluid":{"cells":10,"nodes":0,"boundaries":{"inlet":1}}}}"#,
            "nodes",
        ),
        (
            r#"{"units":"m","regions":{"fluid":{"cells":10,"nodes":10}}}"#,
            "boundaries",
        ),
        (
            r#"{"units":"m","regions":{"fluid":{"cells":10,"nodes":10,"boundaries":{"inlet":0}}}}"#,
            "boundaries",
        ),
    ];
    for (text, needle) in cases {
        std::fs::write(&path, text).unwrap();
        let error = validate_expected_manifest(&path).unwrap_err().to_string();
        assert!(
            error.contains(needle),
            "期望错误包含 {needle}，实际：{error}"
        );
    }
    std::fs::write(
        &path,
        r#"{"units":"mm","regions":{"fluid":{"cells":100,"nodes":200,"boundaries":{"inlet":1,"wall":3}}}}"#,
    )
    .unwrap();
    validate_expected_manifest(&path).unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// 构造标准运行目录：03_project/core/{case,data}，供 qflux_verify 使用
fn setup_verify_case(tag: &str) -> (std::path::PathBuf, Config, Workflow, Arc<AtomicBool>) {
    let root = std::env::temp_dir().join(format!(
        "qfa-verify-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let project = root.join(DIR_PROJECT);
    let case = project.join(adapters::CORE_SUBDIR).join("case");
    let data = project.join(adapters::CORE_SUBDIR).join("data");
    std::fs::create_dir_all(&case).unwrap();
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(case.join("SaveData.memory"), b"case").unwrap();
    let mut cfg = Config::default();
    cfg.workspace = root.to_string_lossy().to_string();
    let mut wf = Workflow::default();
    wf.reset(root.to_string_lossy().to_string());
    (root, cfg, wf, Arc::new(AtomicBool::new(false)))
}

/// 用隔离的外部校验器测试 Rust 入口与哈希绑定；原生 DAT 由真实案例单独覆盖。
fn test_field_reader(root: &Path, cfg: &mut Config) {
    std::fs::write(root.join(DIR_PROJECT).join("model.qfx"), b"fixture qfx").unwrap();
    let reader = root.join("read_fixture.py");
    std::fs::write(&reader, r#"import os, json, hashlib
from pathlib import Path
req = json.loads(Path(os.environ["QFLUX_FIELD_REQUEST"]).read_text(encoding="utf8"))
def digest(k): return hashlib.sha256(Path(req[k]).read_bytes()).hexdigest()
ok = Path(req["input"]).read_bytes() == b"field"
result = dict(valid=ok, kind="field", input_sha256=digest("input"), qfx_sha256=digest("qfx"),
              zones=[dict(name="test", cells=1, fields={"p":{"count":1,"min":0,"max":0}})],
              error=None if ok else "corrupt field")
Path(req["report"]).write_text(json.dumps(result), encoding="utf8")
"#).unwrap();
    cfg.qflux.check_exe = crate::test_python();
    cfg.qflux.check_args_template = format!("\"{{exe}}\" \"{}\"", reader.display());
}

#[test]
fn verify_invalidates_previous_success_for_corrupt_or_missing_field() {
    let (root, mut cfg, mut wf, cancel) = setup_verify_case("damaged");
    test_field_reader(&root, &mut cfg);
    let data = root.join(DIR_PROJECT).join(adapters::CORE_SUBDIR).join("data");
    std::fs::write(data.join("fluid-Residual.dat"),
        "#iter continuity U.x\n1 1.0 1.0\n2 3.0e-6 2.0e-6\n").unwrap();
    let dat = data.join("case-00002.dat");
    std::fs::write(&dat, b"field").unwrap();
    let mut emit = |_: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    assert!(execute("qflux_verify", "{}", &mut ctx).ok);
    ctx.wf.post_done = true;
    std::fs::write(&dat, b"wrong").unwrap();
    let failed = execute("qflux_verify", "{}", &mut ctx);
    assert!(!failed.ok && failed.content.contains("末场独立回读未通过"), "{}", failed.content);
    assert!(!ctx.wf.solve_done && !ctx.wf.post_done);
    std::fs::remove_file(dat).unwrap();
    assert!(!execute("qflux_verify", "{}", &mut ctx).ok);
    assert!(!ctx.wf.solve_done);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn verify_rejects_converged_residuals_without_field_runtime() {
    let (root, mut cfg, mut wf, cancel) = setup_verify_case("no-reader");
    let data = root.join(DIR_PROJECT).join(adapters::CORE_SUBDIR).join("data");
    cfg.qflux.check_exe.clear();
    std::fs::write(data.join("fluid-Residual.dat"),
        "#iter continuity U.x\n1 1.0 1.0\n2 3.0e-6 2.0e-6\n").unwrap();
    std::fs::write(data.join("case-00002.dat"), b"field").unwrap();
    wf.solve_done = true;
    let mut emit = |_: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let result = execute("qflux_verify", "{}", &mut ctx);
    assert!(!result.ok && result.content.contains("校验运行时"), "{}", result.content);
    assert!(!ctx.wf.solve_done);
    let _ = std::fs::remove_dir_all(root);
}

/// 核验通过时必须回填 solve_done，使 GUI 内求解也能更新工作流状态
#[test]
fn qflux_verify_backfills_solve_done_when_converged() {
    let (root, mut cfg, mut wf, cancel) = setup_verify_case("pass");
    test_field_reader(&root, &mut cfg);
    let data = root
        .join(DIR_PROJECT)
        .join(adapters::CORE_SUBDIR)
        .join("data");
    std::fs::write(
        data.join("fluid-Residual.dat"),
        "#iter continuity U.x\n1 1.0 1.0\n2 3.0e-6 2.0e-6\n",
    )
    .unwrap();
    std::fs::write(data.join("case-00002.dat"), b"field").unwrap();
    let mut emit = |_event: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };

    assert!(!ctx.wf.solve_done);
    let out = execute("qflux_verify", "{}", &mut ctx);
    assert!(out.ok, "{}", out.content);
    assert!(
        out.content.contains("已回填求解完成状态"),
        "{}",
        out.content
    );
    assert!(ctx.wf.solve_done, "核验通过后应回填求解完成");
    let _ = std::fs::remove_dir_all(&root);
}

/// 核验不通过时返回失败报告，且不得改动求解完成状态
#[test]
fn qflux_verify_failure_keeps_solve_state_unset() {
    let (root, mut cfg, mut wf, cancel) = setup_verify_case("fail");
    let data = root
        .join(DIR_PROJECT)
        .join(adapters::CORE_SUBDIR)
        .join("data");
    std::fs::write(
        data.join("fluid-Residual.dat"),
        "#iter continuity U.x\n1 1.0 1.0\n2 3.0e-3 2.0e-3\n",
    )
    .unwrap();
    let mut emit = |_event: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };

    let out = execute("qflux_verify", "{}", &mut ctx);
    assert!(!out.ok, "未收敛不得通过：{}", out.content);
    assert!(out.content.contains("qflux_verify"), "{}", out.content);
    assert!(!ctx.wf.solve_done);
    let _ = std::fs::remove_dir_all(&root);
}

/// 实时操作开启时禁止 qflux_run 后台计算；关闭后放行
#[test]
fn qflux_run_is_blocked_only_in_live_gui_mode() {
    let root = std::env::temp_dir().join(format!("qfa-live-gate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut cfg = Config::default();
    cfg.workspace = root.to_string_lossy().to_string();
    cfg.qflux.live_gui = true;
    let mut wf = Workflow::default();
    wf.reset(root.to_string_lossy().to_string());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_event: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let blocked = execute("qflux_run", r#"{"stage":"partition"}"#, &mut ctx);
    assert!(!blocked.ok);
    assert!(blocked.content.contains("实时操作 QFLUX 窗口"), "{}", blocked.content);

    // 关闭实时操作后放行，由后续阶段自身给出业务错误（而非模式门禁）
    ctx.cfg.qflux.live_gui = false;
    let allowed = execute("qflux_run", r#"{"stage":"partition"}"#, &mut ctx);
    assert!(!allowed.content.contains("实时操作 QFLUX 窗口"), "{}", allowed.content);
    let _ = std::fs::remove_dir_all(&root);
}

/// 中止后的任务不得被 qflux_verify 当作求解完成，也不能回填 solve_done
#[test]
fn qflux_verify_refuses_after_cancelled_job() {
    let (root, mut cfg, mut wf, cancel) = setup_verify_case("cancelled");
    let data = root
        .join(DIR_PROJECT)
        .join(adapters::CORE_SUBDIR)
        .join("data");
    std::fs::write(
        data.join("fluid-Residual.dat"),
        "#iter continuity U.x\n1 1.0 1.0\n2 3.0e-6 2.0e-6\n",
    )
    .unwrap();
    std::fs::write(data.join("case-00002.dat"), b"field").unwrap();
    // 合成一条已中止的离线任务记录，并指向 latest_job.json。
    let runs = root.join(DIR_PROJECT).join("qflux_runs");
    let job = runs.join("job-stop1");
    std::fs::create_dir_all(&job).unwrap();
    std::fs::write(
        job.join("state.json"),
        serde_json::json!({
            "job_id": "stop1",
            "directory": job,
            "state": "cancelled",
            "cancel_reason": "用户中止",
            "pid": 4294967294u32,
            "worker_pid": 4294967293u32,
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(runs.join("latest_job.json"), r#"{"job_id":"stop1"}"#).unwrap();
    let mut emit = |_event: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute("qflux_verify", "{}", &mut ctx);
    assert!(!out.ok, "中止任务不得通过核验：{}", out.content);
    assert!(out.content.contains("已中止"), "{}", out.content);
    assert!(!ctx.wf.solve_done, "中止任务不得回填 solve_done");
    let _ = std::fs::remove_dir_all(&root);
}

/// N-2：中止后改用 GUI 重算（末场比中止时间新）时，核验应放行并回填 solve_done
#[test]
fn qflux_verify_allows_guiless_resolve_after_cancelled_job() {
    let (root, mut cfg, mut wf, cancel) = setup_verify_case("cancelled-resolved");
    test_field_reader(&root, &mut cfg);
    let data = root
        .join(DIR_PROJECT)
        .join(adapters::CORE_SUBDIR)
        .join("data");
    std::fs::write(
        data.join("fluid-Residual.dat"),
        "#iter continuity U.x\n1 1.0 1.0\n2 3.0e-6 2.0e-6\n",
    )
    .unwrap();
    std::fs::write(data.join("case-00002.dat"), b"field").unwrap();
    let runs = root.join(DIR_PROJECT).join("qflux_runs");
    let job = runs.join("job-stop2");
    std::fs::create_dir_all(&job).unwrap();
    // 中止发生在 2020 年：末场（刚写入）晚于中止时间，说明之后有新的求解产物。
    std::fs::write(
        job.join("state.json"),
        serde_json::json!({
            "job_id": "stop2",
            "directory": job,
            "state": "cancelled",
            "cancelled_at": "2020-01-01 00:00:00",
            "cancel_reason": "用户中止",
            "pid": 4294967294u32,
            "worker_pid": 4294967293u32,
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(runs.join("latest_job.json"), r#"{"job_id":"stop2"}"#).unwrap();
    let mut emit = |_event: ToolEv| {};
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut emit,
    };
    let out = execute("qflux_verify", "{}", &mut ctx);
    assert!(out.ok, "中止后有新产物应放行核验：{}", out.content);
    assert!(out.content.contains("已回填"), "{}", out.content);
    assert!(ctx.wf.solve_done, "放行后应回填 solve_done");
    let _ = std::fs::remove_dir_all(&root);
}

/// S0：走 tools::execute 的真实 dispatch，确认失败按阶段落盘且重跑额度生效。
#[test]
fn qflux_run_dispatch_records_stage_and_blocks_retry() {
    let root = std::env::temp_dir().join(format!("qfa-dispatch-diag-{}", crate::run_store::unique_id()));
    let project = root.join(DIR_PROJECT);
    let case = project.join(adapters::CORE_SUBDIR).join("case");
    std::fs::create_dir_all(&case).unwrap();
    std::fs::write(case.join("SaveData.memory"), b"case").unwrap();
    std::fs::write(project.join("input.qfx"), b"qfx").unwrap();
    // 可控失败注入：可执行桩立即打印已知失败并退出 3，不依赖操作系统的权限文案。
    let failing = if cfg!(windows) {
        let path = root.join("failing_partition.cmd");
        std::fs::write(&path, b"@echo License checkout failed: license server not responding 1>&2\r\n@exit /b 3\r\n").unwrap();
        path
    } else {
        let path = root.join("failing_partition.sh");
        std::fs::write(&path, b"#!/bin/sh\necho 'License checkout failed: license server not responding' >&2\nexit 3\n").unwrap();
        // `cfg!(windows)` 是运行时判断，这里的 Unix 专有 API 必须按平台排除，否则 Windows 下无法编译。
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    };
    let mut cfg = Config::default();
    cfg.workspace = root.to_string_lossy().to_string();
    cfg.qflux.live_gui = false;
    cfg.qflux.cores = 2;
    cfg.qflux.mpi = crate::test_python();
    cfg.qflux.partition = failing.to_string_lossy().to_string();
    cfg.qflux.check_args_template.clear();
    let mut wf = Workflow::default();
    wf.reset(root.to_string_lossy().to_string());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_event: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let first = execute("qflux_run", r#"{"stage":"partition"}"#, &mut ctx);
    assert!(!first.ok, "{}", first.content);
    assert!(first.content.contains("诊断"), "失败应附诊断：{}", first.content);
    let state = crate::diagnosis::rerun_state(&root);
    assert_eq!(state.stage, "partition");
    let blocked = execute("qflux_run", r#"{"stage":"partition"}"#, &mut ctx);
    assert!(!blocked.ok);
    assert!(blocked.content.contains("重跑"), "{}", blocked.content);
    crate::diagnosis::clear(&root);
    let _ = std::fs::remove_dir_all(root);
}

/// GUI 真机目录约定：末场在根目录，监测和 CASE 在同名 *_data 下。
#[test]
fn gui_verify_reads_matching_monitor_and_rejects_wrong_run() {
    let (root, mut cfg, mut wf, cancel) = setup_verify_case("gui-layout");
    let dir = root.join(DIR_PROJECT);
    // 将测试夹具里的 CLI 目录移开，避免把离线输出当作实时 GUI 结果。
    std::fs::rename(dir.join(adapters::CORE_SUBDIR), dir.join("unused-cli")).unwrap();
    test_field_reader(&root, &mut cfg);
    let sub = dir.join("model_data");
    std::fs::create_dir_all(sub.join("tmp")).unwrap();
    std::fs::create_dir_all(sub.join("monitor")).unwrap();
    std::fs::write(sub.join("tmp/model.memory"), b"gui case").unwrap();
    let dat = dir.join("model-00002.dat");
    let res = sub.join("monitor/fluid-Residual.dat");
    let log = sub.join("solver.log");
    std::fs::write(&dat, b"field").unwrap();
    std::fs::write(&res, "#iter continuity U.x\n1 1 1\n2 1e-7 2e-7\n").unwrap();
    let mut emit = |_: ToolEv| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    for invalid in ["Save data to: model-00002.dat\nsolver finished, code = 1",
        "Save data to: model-00002.dat\nsolver finished, code = 0\nstarting",
        "Save data to: old-00002.dat\nsolver finished, code = 0"] {
        std::fs::write(&log, invalid).unwrap();
        assert!(!execute("qflux_verify", "{}", &mut ctx).ok);
        assert!(!ctx.wf.solve_done);
    }
    std::fs::write(&log, format!("Save data to: {}\nsolver finished, code = 0\n", dat.display())).unwrap();
    let ok = execute("qflux_verify", "{}", &mut ctx);
    assert!(ok.ok && ctx.wf.solve_done, "{}", ok.content);
    std::fs::write(&res, "#iter continuity U.x\n1 1 1\n3 1e-7 2e-7\n").unwrap();
    assert!(!execute("qflux_verify", "{}", &mut ctx).ok);
    assert!(!ctx.wf.solve_done);
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn verified_cgns_must_match_its_setup_and_case() {
    let (root, _, _, _) = setup_verify_case("gui-cgns");
    let folder = root.join("02_mesh");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("mesh.cgns");
    std::fs::write(&path, b"test mesh").unwrap();
    let hash = crate::validation::sha256(&path).unwrap();
    assert!(!validated_setup_mesh(&root, &path, &hash));
    crate::run_store::write_json(&root.join("03_project/model.setup.json"),
        &json!({"mesh":{"source_cgns":"02_mesh/mesh.cgns","sha256":hash}})).unwrap();
    assert!(validated_setup_mesh(&root, &path, &hash));
    assert!(!validated_setup_mesh(&root, &path, "different"));
    let other = folder.join("other.cgns");
    std::fs::copy(&path, &other).unwrap();
    assert!(!validated_setup_mesh(&root, &other, &hash));
    let _ = std::fs::remove_dir_all(root);
}

/// 真实故障：MSH 通过后写检查脚本使网格失效，新工程又没有 setup，导致无法初始化。
#[test]
fn checked_fresh_cgns_restores_invalidated_mesh_without_relaxing_setup_gate() {
    let (mut cfg, mut wf, cancel) = crate::tools::context::ctx_setup();
    cfg.qflux.live_gui = true;
    let root = PathBuf::from(&wf.case_dir);
    let folder = root.join("02_mesh");
    std::fs::create_dir_all(&folder).unwrap();
    let input = folder.join("pipe.cgns");
    std::fs::write(&input, b"grid").unwrap();
    let digest = crate::validation::sha256(&input).unwrap();
    std::fs::create_dir_all(root.join("03_project")).unwrap();
    let expected = folder.join("pipe.expected.json");
    crate::run_store::write_json(&expected, &json!({"units":"m","sha256":digest})).unwrap();
    let report = json!({
        "expected":expected,
        "validation":{"passed":true,"units":"m","cells":5280,"zone_count":1,"boundary_count":3},
        "zones":[{"name":"fluid_main","cells":5280,"nodes":5945,"bbox":[0,0.12,-0.005,0.005,-0.005,0.005],
        "surfaces":[{"name":"inlet","faces":132},{"name":"outlet","faces":132},{"name":"Wall","faces":960}]}],
        "explicit_interface_group_count":0,"motion_count":0
    });
    let mut emit = |_| {};
    let mut ctx = ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let mut outcome = super::super::outcome::ToolOutcome::new(None);
    let mut accept = |ctx: &mut ToolCtx, report: &Value| {
        accept_checked_cgns(ctx, &input, &digest, report, &mut outcome).unwrap()
    };
    assert!(accept(&mut ctx, &report).is_empty() && !ctx.wf.mesh_done);
    ctx.wf.geometry_done = true;
    ctx.wf.mesh_done = true;
    crate::reuse::written(ctx.wf, &folder.join("audit.py"));
    assert!(!ctx.wf.mesh_done);
    let mut wrong = report.clone();
    wrong["validation"]["units"] = json!("mm");
    assert!(accept(&mut ctx, &wrong).is_empty() && !ctx.wf.mesh_done);
    ctx.cfg.qflux.live_gui = false;
    assert!(accept(&mut ctx, &report).is_empty() && !ctx.wf.mesh_done);
    ctx.cfg.qflux.live_gui = true;
    assert!(accept(&mut ctx, &report).contains("init_project") && ctx.wf.mesh_done);
    ctx.wf.mesh_done = false;
    crate::run_store::write_json(&root.join("03_project/a.setup.json"),
        &json!({"mesh":{"source_cgns":"02_mesh/pipe.cgns","sha256":"old"}})).unwrap();
    assert!(accept(&mut ctx, &report).is_empty() && !ctx.wf.mesh_done);
    std::fs::remove_dir_all(root).unwrap();
}
