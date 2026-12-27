//! Explicit local fan workflow. No files, code or executable names supplied by a model.
use super::{command, executable, local, version};
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{ffi::OsString, io::Write, path::Path, process::Stdio};

// Do not import Python modules from the project, current directory or a solver run.
const BOOT: &str = r#"
import json, sys, types
bundle = json.load(sys.stdin)
for name in ('mesh', 'contract', 'review', 'stages', 'workflow'):
    module = types.ModuleType(name)
    sys.modules[name] = module
    exec(compile(bundle[name], name+'.py', 'exec'), module.__dict__)
module.TEMPLATES = bundle['java']
sys.exit(module.main())
"#;
fn bundle() -> Value {
    json!({
        "mesh": include_str!("../../assets/star_fan/mesh.py"),
        "contract": include_str!("../../assets/star_fan/contract.py"),
        "review": include_str!("../../assets/star_fan/review.py"),
        "stages": include_str!("../../assets/star_fan/stages.py"),
        "workflow": include_str!("../../assets/star_fan/workflow.py"),
        "java": {
            "BuildFan.java": include_str!("../../assets/star_fan/BuildFan.java").replace("\r\n", "\n"),
            "FanField.java": include_str!("../../assets/star_fan/FanField.java").replace("\r\n", "\n")
        }
    })
}

pub(super) fn cli(args: &[OsString]) -> Result<Value> {
    let mode = match args {
        [op, _, _] if op == "--star-fan-plan" => "plan",
        [op, _, _, _] if op == "--star-fan-inspect" => "inspect",
        [op, _, _, _] if op == "--star-fan-finalize" => "finalize",
        [op, _, _, _] if op == "--star-fan-review" => "review",
        [op, _, _, _] if op == "--star-fan-status" => "status",
        [op, _, _, _, _] if op == "--star-fan-run" => "run",
        _ => bail!("用法：--star-fan-plan Python 基准目录；--star-fan-inspect/--star-fan-status/--star-fan-review/--star-fan-finalize Python 基准目录 计算目录；--star-fan-run Python 基准目录 全新计算目录 STAR入口"),
    };
    ensure!(
        args[1..].iter().all(|x| local(Path::new(x))),
        "仅允许本机绝对路径"
    );
    let py = Path::new(&args[1]);
    ensure!(
        py.is_file()
            && py
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("python.exe")),
        "请选择可信 Python 3.11+ 的 python.exe"
    );
    let mut cmd = command(py);
    cmd.current_dir(py.parent().context("缺少 Python 目录")?)
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME")
        .args(["-P", "-B", "-X", "utf8", "-c", BOOT, mode])
        .arg(&args[2]);
    if let Some(run) = args.get(3) {
        cmd.arg(run);
    }
    if mode == "run" {
        ensure!(
            !Path::new(&args[3]).try_exists()?,
            "目录已存在，请查进度或复核，不重复计算"
        );
        let exe = executable(Path::new(&args[4]))?;
        ensure!(
            version(&exe)?.contains("20.06.007"),
            "本流程仅验证 STAR 20.06.007"
        );
        cmd.arg(exe);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let sent = child
        .stdin
        .take()
        .context("无法传入内置流程")?
        .write_all(&serde_json::to_vec(&bundle())?);
    let out = child.wait_with_output()?;
    sent?;
    let value: Value = serde_json::from_slice(&out.stdout)
        .context("未收到有效回执，请核查 Python 3.11+、h5py、numpy 和本机进程，勿重投")?;
    if !out.status.success() {
        bail!("{}", value["error"].as_str().unwrap_or("未核验，勿重投"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fan_commands_do_not_guess_missing_arguments_or_start_with_relative_paths() {
        for words in [
            vec!["--star-fan-run", "python.exe", "root", "new"],
            vec!["--star-fan-review", "py", "root", "run", "star"],
            vec!["--star-fan-run", "python.exe", "root", "run", "star"],
            vec!["--star-fan-resume", "py", "root", "run"],
        ] {
            let args = words.into_iter().map(OsString::from).collect::<Vec<_>>();
            assert!(cli(&args).is_err());
        }
    }
    #[test]
    fn completed_chain_is_not_numerical_acceptance_or_permission_to_run() {
        let mut v = json!({"workflow_state":"completed", "status":"diagnostic_only", "field_verified":true,
            "star":{"n":360,"issues":["RESIDUAL:Tke"]}});
        let msg = summary(&v);
        assert!(msg.contains("流程完成") && msg.contains("仅供诊断") && msg.contains("Tke"));
        assert!(!ready(&v));
        v["field_verified"] = json!(false);
        assert!(!summary(&v).contains("流程完成"));
    }
    #[test]
    fn only_an_explicit_read_only_plan_can_offer_confirmation() {
        let mut v = json!({"workflow_state":"ready", "action":"request_confirmation", "status":"eligible", "read_only":true,"auto_resubmit":false});
        assert!(ready(&v));
        for k in [
            "workflow_state",
            "action",
            "status",
            "read_only",
            "auto_resubmit",
        ] {
            let old = v[k].take();
            assert!(!ready(&v));
            v[k] = old;
        }
    }
    #[test]
    fn model_receives_decisions_but_not_processes_paths_or_operator_commands() {
        let summary = model_view(
            &json!({"workflow_state":"blocked", "action":"check_receipts",
            "next":"勿重投", "auto_resubmit":false, "pids":[222], "path":"C:/private", "command":"submit", "log":"secret"}),
        );
        assert_eq!(
            summary,
            json!({"workflow_state":"blocked", "action":"check_receipts", "next":"勿重投", "auto_resubmit":false})
        );
    }
    #[test]
    fn embedded_readback_macro_is_passive_by_default() {
        let assets = bundle();
        let field = assets["java"]["FanField.java"].as_str().unwrap();
        assert_eq!(field.matches("LIMIT = 0;").count(), 1);
        assert!(!field.contains("initializeSolution"));
        assert!(field.contains("if (LIMIT>0)"));
    }
}

/// Only the operator's configured reference and result are visible. No paths or code from tools.
pub(crate) fn preset() -> Option<[OsString; 3]> {
    let values = [
        std::env::var_os("QAGENT_FAN_PYTHON")?,
        std::env::var_os("QAGENT_FAN_REFERENCE")?,
        std::env::var_os("QAGENT_FAN_RESULT")?,
    ];
    values.iter().all(|v| local(Path::new(v))).then_some(values)
}

pub(crate) fn inspect_preset() -> Result<Value> {
    let [py, root, run] = preset().context("未配置 Local04 AxialFan 基准和结果目录")?;
    cli(&["--star-fan-inspect".into(), py, root, run])
}

pub(crate) fn ready(v: &Value) -> bool {
    v["workflow_state"] == "ready"
        && v["action"] == "request_confirmation"
        && v["status"] == "eligible"
        && v["read_only"] == true
        && v["auto_resubmit"] == false
}

/// An operator action only. The separate supervisor owns the full chain even if the desktop exits.
pub(crate) fn submit_preset(install: &str) -> Result<Value> {
    let [py, root, run] = preset().context("未配置 AxialFan")?;
    ensure!(
        !Path::new(&run).try_exists()?,
        "输出已存在，改用检查，不重投"
    );
    let out = command(&std::env::current_exe()?)
        .arg("--star-fan-run")
        .args([py, root, run])
        .arg(install)
        .output()?;
    let v: Value = serde_json::from_slice(&out.stdout).context("未收到回执，核查进程，勿重投")?;
    ensure!(
        out.status.success(),
        "{}",
        v["error"].as_str().unwrap_or("检查原任务，勿重投")
    );
    Ok(v)
}

pub(crate) fn assistant_review(case: &str) -> Result<String> {
    let [_, root, run] = preset().context("没有启用本机 AxialFan 对照案例")?;
    let current = Path::new(case);
    ensure!(
        local(current)
            && current.is_dir()
            && [root, run]
                .iter()
                .any(|x| super::real_path(Path::new(x)) == super::real_path(current)),
        "请先选择已配置的 AxialFan 案例"
    );
    let v = inspect_preset().map_err(|_| {
        anyhow::anyhow!("AxialFan 证据未通过，请在本机核对输入、阶段回执和重开结果，不重投")
    })?;
    Ok(model_view(&v).to_string())
}

fn model_view(v: &Value) -> Value {
    // Positive allowlist: no file paths, native output or process identifiers to the model.
    let mut reply = json!({});
    for field in [
        "read_only",
        "auto_resubmit",
        "workflow_state",
        "status",
        "iteration",
        "stage",
        "stages",
        "action",
        "next",
        "field_verified",
        "star",
        "qflux",
        "metrics",
        "findings",
        "decisions",
        "torque_evidence",
        "reference_iteration",
        "cells",
        "cores",
        "cap",
        "fixed_m3_s",
        "dp_pa",
        "mz_nm",
        "balance_pct",
        "peak",
    ] {
        if let Some(value) = v.get(field) {
            reply[field] = value.clone();
        }
    }
    reply
}

pub(crate) fn summary(v: &Value) -> String {
    if ready(v) {
        return format!(
            "QFlux 第 {} 步基准已核验，{} 个单元。等待确认，尚未求解。",
            v["reference_iteration"], v["cells"]
        );
    }
    if v["workflow_state"] != "completed" || v["field_verified"] != true {
        let stage = match v["stage"].as_str() {
            Some("reference") => "基准检查",
            Some("build") => "建模与设置",
            Some("solve") => "求解",
            Some("reopen") => "独立重开",
            Some("compare") => "对比复核",
            _ => "未知阶段",
        };
        let step = v["iteration"]
            .as_u64()
            .map_or_else(String::new, |n| format!(" · 上次观测第 {n} 步"));
        return format!(
            "{stage}尚未核验{step}。{}",
            v["next"].as_str().unwrap_or("核查回执，勿重投。")
        );
    }
    let title = if v["status"] == "stable_operating_point" {
        "监控稳定，不代表物理精度".to_owned()
    } else {
        format!(
            "仅供诊断：{}",
            v["star"]["issues"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(Value::as_str)
                .unwrap_or("需复核扭矩方向")
        )
    };
    let metric = |name: &str, format_unit: &str| {
        let row = &v["metrics"][name];
        match (
            row["star"].as_f64(),
            row["qflux"].as_f64(),
            row["pct"].as_f64(),
        ) {
            (Some(s), Some(q), Some(p)) => format!("{s:.6} / {q:.6} {format_unit}（{p:+.2}%）"),
            _ => "缺少数据".to_owned(),
        }
    };
    format!("流程完成 · 第 {} 步 · 末场重开已核对。{title}。\nSTAR / QFlux：总压升 {}，扭矩 {}。固定 60 CFM，不是自由送风量。",v["star"]["n"],metric("total_pa","Pa"),metric("moment_nm","N·m"))
}
