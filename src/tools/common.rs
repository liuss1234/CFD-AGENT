//! 多个领域共用的参数、产物核验与执行报告。

use crate::adapters::{self};
use crate::process::CmdSpec;
use crate::workflow::{Stage, StepStatus};
use anyhow::{bail, Result};
use serde_json::Value;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use crate::tools::{defs, ToolEv, ToolCtx};
use crate::tools::context::RunReport;
use crate::tools::commands::{guard_live_qflux_command, log_file_path};

pub(crate) mod paths;

use super::outcome::{ToolOutcome, ToolStatus};

/// 对已注册的简单工具 Schema 做执行前校验；校验通过前绝不改配置或启动程序。
pub(super) fn validate_tool_args(name: &str, args: &Value) -> Result<()> {
    fn check(value: &Value, schema: &Value, path: &str) -> Result<()> {
        let valid = match schema["type"].as_str().unwrap_or("") {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.as_f64().is_some_and(f64::is_finite),
            "boolean" => value.is_boolean(),
            _ => true,
        };
        if !valid {
            bail!("参数 {path} 类型不正确，要求 {}", schema["type"]);
        }
        if let Some(options) = schema["enum"].as_array() {
            if !options.contains(value) {
                bail!("参数 {path} 不在允许取值中");
            }
        }
        if let Some(number) = value.as_f64() {
            if schema["minimum"].as_f64().is_some_and(|min| number < min)
                || schema["maximum"].as_f64().is_some_and(|max| number > max)
                || schema["exclusiveMinimum"]
                    .as_f64()
                    .is_some_and(|min| number <= min)
            {
                bail!("参数 {path} 超出允许范围");
            }
        }
        if let Some(object) = value.as_object() {
            if let Some(required) = schema["required"].as_array() {
                for key in required.iter().filter_map(Value::as_str) {
                    if !object.contains_key(key) {
                        bail!("缺少参数 {path}.{key}");
                    }
                }
            }
            let properties = schema["properties"].as_object();
            for (key, value) in object {
                match properties.and_then(|p| p.get(key)) {
                    Some(property) => check(value, property, &format!("{path}.{key}"))?,
                    None => bail!("未知参数 {path}.{key}；请使用该工具已声明的字段"),
                }
            }
        }
        if let Some(array) = value.as_array() {
            for (index, value) in array.iter().enumerate() {
                check(value, &schema["items"], &format!("{path}[{index}]"))?;
            }
        }
        Ok(())
    }
    let definition = defs()
        .into_iter()
        .find(|definition| definition.name == name)
        .ok_or_else(|| anyhow::anyhow!("未知工具：{name}"))?;
    check(args, &definition.parameters, name)
}

/// 将外部读取器的日志汇入原步骤，失败时保持所有界面/工具状态一致。
pub(super) fn check_artifact(
    ctx: &mut ToolCtx,
    root: &Path,
    path: &Path,
    kind: &str,
    dimension: u8,
    outcome: &mut ToolOutcome,
) -> Result<Value> {
    let case = paths::case_root(ctx);
    let cfg = &*ctx.cfg;
    let wf = &mut *ctx.wf;
    let emit = &mut *ctx.emit;
    let mut observed_report = None;
    let result = crate::validation::run_observed(cfg, root, path, kind, dimension, ctx.cancel, |event| {
        if let ToolEv::Log(line) = &event {
            wf.push_log(line);
        }
        emit(event);
    }, |event| match event {
        crate::validation::Observation::Process(process) => outcome.process("validation", process),
        crate::validation::Observation::Report(report) => observed_report = Some(report.clone()),
    });
    if let Some(mut report) = observed_report {
        // 将本次 CLI 的首行版本与本次独立读取的网格摘要放在同一验收报告。
        if kind=="mesh" {
            if let Some(cli)=outcome.metrics.get("gmsh_cli") {report["gmsh_cli"]=cli.clone();}
        }
        outcome.report(path, kind, &report, result.is_ok());
        if result.is_ok() {
            if let Some(digest) = report["input_sha256"].as_str() {
                outcome.verify_artifact(&case, path, kind, digest);
            }
        }
    }
    result
}

pub(super) fn artifact_failure(ctx: &mut ToolCtx, rep: &RunReport, reason: &str) -> Result<String> {
    ctx.wf.stage = Stage::Failed;
    if let Some(step) = ctx.wf.steps.last_mut() {
        step.status = StepStatus::Err;
        step.note.push_str(&format!("；{reason}"));
    }
    (ctx.emit)(ToolEv::Stage(Stage::Failed.label().into()));
    bail!("{}\n产物核验失败：{}", rep.content, reason)
}

pub(super) fn run_and_report(
    ctx: &mut ToolCtx,
    spec: &CmdSpec,
    title: &str,
    stage: Stage,
    timeout_mins: u64,
) -> Result<RunReport> {
    run_and_report_with_outcome(ctx, spec, title, stage, timeout_mins, None)
}

/// 保留进程开头的根因。Gmsh 会在选项错误后继续打印数百行进度甚至写出网格。
/// 不把所有 stderr 当错误；只摘取明确的诊断，限制条数和字符数，完整日志仍落盘。
#[derive(Default)]
struct Diagnostics {
    errors: Vec<String>,
    warning: Option<String>,
}

impl Diagnostics {
    fn observe(&mut self, line: &str) {
        let s = line.trim_start();
        let head: String = s.chars().take(32).collect::<String>().to_ascii_lowercase();
        if ["error", "fatal", "traceback", "exception", "错误", "异常"]
            .iter()
            .any(|k| head.starts_with(k))
        {
            if self.errors.len() < 2 {
                let item = cap(s.chars().take(241).collect(), 240);
                if !self.errors.contains(&item) {
                    self.errors.push(item);
                }
            }
        } else if self.warning.is_none()
            && (head.starts_with("warning") || head.starts_with("警告"))
        {
            self.warning = Some(cap(s.chars().take(241).collect(), 240));
        }
    }

    fn summary(&self, tail: &str) -> String {
        let mut out = String::new();
        for item in self.errors.iter().chain(self.warning.iter()) {
            if !tail.contains(item.as_str()) {
                out.push_str("\n进程诊断：");
                out.push_str(item);
            }
        }
        out
    }
}

pub(super) fn run_and_report_with_outcome(
    ctx: &mut ToolCtx,
    spec: &CmdSpec,
    title: &str,
    stage: Stage,
    timeout_mins: u64,
    mut outcome: Option<&mut ToolOutcome>,
) -> Result<RunReport> {
    // 所有专用外部命令入口也检查路由，避免换一个工具名直接启动独立 QFLUX。
    guard_live_qflux_command(&spec.program, &spec.args, spec.cwd.as_deref(), ctx.cfg)?;
    if ctx.cancel.load(Ordering::SeqCst) {
        if let Some(record) = outcome.as_deref_mut() {
            record.status = ToolStatus::Cancelled;
        }
        bail!("操作已取消，未启动外部进程");
    }
    let idx = ctx.wf.begin_step(stage, title.to_string());
    let _ = (ctx.emit)(ToolEv::Stage(stage.label().to_string()));

    ctx.wf.push_log(&format!("$ {}", spec.display()));
    let log_path = match log_file_path(ctx) {
        Some(p) => p,
        None => PathBuf::new(),
    };
    let mut log_file = if log_path.as_os_str().is_empty() {
        None
    } else {
        // 日志超过 20 MB 轮转一次，避免单案例无限增长
        const LOG_ROTATE_BYTES: u64 = 20 * 1024 * 1024;
        if let Ok(meta) = std::fs::metadata(&log_path) {
            if meta.len() > LOG_ROTATE_BYTES {
                let bak = log_path.with_extension("1.log");
                let _ = std::fs::remove_file(&bak);
                let _ = std::fs::rename(&log_path, &bak);
            }
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .ok()
    };
    if let Some(f) = &mut log_file {
        let _ = writeln!(f, "\n===== {} | {} =====", title, spec.display());
    }

    let cancel = Arc::clone(ctx.cancel);
    let wf = &mut *ctx.wf;
    let emit = &mut *ctx.emit;
    let recorded_outcome = outcome;
    let mut diagnostics = Diagnostics::default();
    let mut cli_version = None;
    let outcome = crate::process::run(
        spec,
        &cancel,
        crate::process::Limits::with_timeout(timeout_mins),
        |is_err, line| {
            if cli_version.is_none() && title=="网格划分" {
                cli_version=gmsh_banner(line).map(str::to_owned);
            }
            diagnostics.observe(line);
            wf.push_log(line);
            emit(ToolEv::Log(line.to_string()));
            if let Some(f) = &mut log_file {
                let prefix = if is_err { "!" } else { "" };
                let _ = writeln!(f, "{prefix}{line}");
            }
        },
    );
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            let message = format!("启动/执行失败：{error:#}");
            wf.end_step(idx, false, message.clone());
            wf.stage = Stage::Failed;
            emit(ToolEv::Stage(Stage::Failed.label().into()));
            return Err(error.context(message));
        }
    };

    if let Some(record) = recorded_outcome {
        record.process("command", &outcome);
        if let Some(version)=cli_version {
            record.metrics.insert("gmsh_cli".into(),serde_json::json!({"version":version,
                "executable":spec.program,"source":"Gmsh Running banner"}));
        }
    }
    let ok = outcome.success;
    let code_text = if outcome.timed_out {
        format!("超时（{timeout_mins} 分钟）已结束进程树")
    } else if outcome.cancelled {
        "已取消".to_string()
    } else {
        match outcome.code {
            Some(c) => format!("退出码 {c}"),
            None => "无退出码".to_string(),
        }
    };
    if outcome.timed_out {
        if let Some(step) = ctx.wf.steps.get_mut(idx) {
            step.status = StepStatus::Err;
            step.note
                .push_str(&format!("；超时（{timeout_mins} 分钟）"));
        }
    }

    // 汇总输出末尾，供模型判读
    let tail_start = outcome.tail.len().saturating_sub(40);
    let tail = outcome.tail[tail_start..].join("\n");
    let mut content = format!(
        "命令：{}\n结果：{}\n输出行数：{}{}\n--- 输出末尾 ---\n{}",
        spec.display(),
        code_text,
        outcome.total_lines,
        diagnostics.summary(&tail),
        if tail.trim().is_empty() {
            "（无输出）".to_string()
        } else {
            tail
        }
    );
    if !ok && !outcome.cancelled && diagnostics.errors.is_empty() {
        content.push_str("\n提示：请检查路径、许可证/环境脚本，或改用配置项修正后重试。");
    }
    content = cap(content, 5000);

    let note = format!(
        "{}，{}",
        code_text,
        format!("共 {} 行", outcome.total_lines)
    );
    ctx.wf.end_step(idx, ok, note);
    if !ok {
        ctx.wf.stage = Stage::Failed;
        (ctx.emit)(ToolEv::Stage(Stage::Failed.label().into()));
    }
    Ok(RunReport { ok, content })
}

/// 按子目录优先级查找指定后缀的文件（先查子目录，再查案例根目录）
pub(crate) fn find_first_in_dirs(root: &Path, dirs: &[&str], exts: &[&str]) -> Option<PathBuf> {
    for d in dirs {
        if let Some(p) = adapters::find_first(&root.join(d), exts) {
            return Some(p);
        }
    }
    adapters::find_first(root, exts)
}

pub(crate) fn get_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub(super) fn cap(mut s: String, max: usize) -> String {
    if s.chars().count() <= max {
        return s;
    }
    s = s.chars().take(max).collect();
    s.push_str("\n…（已截断）");
    s
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;

    #[test]
    fn gmsh_early_option_error_is_not_lost_or_repeated() {
        let mut d = Diagnostics::default();
        let error = "Error   : Unknown number option 'Mesh.GenerateBoundaryLayer'";
        d.observe(error);
        d.observe(error);
        for _ in 0..600 {
            d.observe("Info   : Meshing volume 5");
        }
        assert_eq!(d.summary("Done writing mesh").matches(error).count(), 1);
        assert!(d.summary(error).is_empty());
        d.observe("Warning : bad element");
        assert!(d.summary(error).contains("bad element"));
        for i in 0..50 {
            d.observe(&format!("错误 {i}：{}", "字".repeat(500)));
        }
        assert!(d.summary("").chars().count() < 780);
    }
}

/// 只解析建网进程本次的启动横幅，不从尾部进度或安装目录猜版本。
fn gmsh_banner(line:&str)->Option<&str> {
    let (_,suffix)=line.split_once("Running '")?;
    let v=suffix.rsplit_once("' [Gmsh ")?.1.split_once(',')?.0;
    (v.len()<=64 && v.as_bytes().first()?.is_ascii_digit() &&
        v.bytes().all(|b|b.is_ascii_alphanumeric() || b".-+_".contains(&b))).then_some(v)
}

#[test]
fn gmsh_cli_not_python_api_version(){
    assert_eq!(gmsh_banner("Info    : Running 'gmsh.exe -3 f.geo' [Gmsh 5.0.0-git-9294c5a, 1 node]"),Some("5.0.0-git-9294c5a"));
    assert_eq!(gmsh_banner("gmsh.__version__ = 4.15.2"),None);
}
