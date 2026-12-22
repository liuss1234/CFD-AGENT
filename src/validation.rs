//! 产物校验只调度外部 FreeCAD/Gmsh；本模块不实现几何、网格或 CFD 算法。
use crate::{
    adapters,
    config::Config,
    process::{CmdSpec, Limits},
    tools::ToolEv,
};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    io::Read,
    path::{Path, PathBuf},
    sync::{atomic::AtomicBool, Arc},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_REPORT_BYTES: u64 = 8 * 1024 * 1024;
const CHECK_TIMEOUT_MINS: u64 = 2;

/// 流式散列避免把大型场文件一次读入内存；同时用于产物与归档来源记录。
pub fn sha256(path: &Path) -> Result<String> {
    let mut file = std::fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0u8; 65536];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub bytes: u64,
    pub modified: SystemTime,
    pub digest: String,
}
pub type Snapshot = BTreeMap<PathBuf, Stamp>;

pub fn stamp(path: &Path) -> Result<Stamp> {
    let meta = path.metadata()?;
    if !meta.is_file() || meta.len() == 0 {
        bail!("产物缺失或为空：{}", path.display());
    }
    Ok(Stamp {
        bytes: meta.len(),
        modified: meta.modified()?,
        digest: sha256(path)?,
    })
}

pub fn snapshot(dirs: &[PathBuf], extensions: &[&str]) -> Snapshot {
    let mut result = Snapshot::new();
    for dir in dirs {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|ext| {
                    extensions
                        .iter()
                        .any(|s| ext.to_string_lossy().eq_ignore_ascii_case(s))
                }) {
                    if let Ok(value) = stamp(&path) {
                        result.insert(path, value);
                    }
                }
            }
        }
    }
    result
}

/// 根目录归集到子目录不算生成新文件，按文件名与内容/时间同时比较。
pub fn changed(path: &Path, before: &Snapshot) -> Result<bool> {
    let current = stamp(path)?;
    Ok(!before
        .iter()
        .any(|(old, value)| old.file_name() == path.file_name() && *value == current))
}

/// 只读观察结果，不参与独立校验的成功/失败判断。
pub(crate) enum Observation<'a> {
    Process(&'a crate::process::Outcome),
    Report(&'a Value),
}

// 保留原校验入口供既有验收驱动及其他调用者使用；生产工具改用可观察入口。
#[allow(dead_code)]
pub fn run(
    cfg: &Config,
    case: &Path,
    input: &Path,
    kind: &str,
    dimension: u8,
    cancel: &Arc<AtomicBool>,
    emit: impl FnMut(ToolEv),
) -> Result<Value> {
    run_observed(cfg, case, input, kind, dimension, cancel, emit, |_| {})
}

pub(crate) fn run_observed(
    cfg: &Config,
    case: &Path,
    input: &Path,
    kind: &str,
    dimension: u8,
    cancel: &Arc<AtomicBool>,
    mut emit: impl FnMut(ToolEv),
    mut observe: impl FnMut(Observation<'_>),
) -> Result<Value> {
    let (check_exe, check_args) = match kind {
        "geometry" => (&cfg.geometry.check_exe, &cfg.geometry.check_args_template),
        "field" => (&cfg.qflux.check_exe, &cfg.qflux.check_args_template),
        _ => (&cfg.mesh.check_exe, &cfg.mesh.check_args_template),
    };
    if kind == "field" && check_exe.trim().is_empty() {
        bail!("求解进程已结束，但尚未配置结果校验运行时（与 qfxPyApi 匹配的 Python）；末场未独立回读，不标完成、不归档。请在设置页点「自动探测运行时」，或手动选择 QFLUX 自带 pyQFlux.exe。");
    }
    let id = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let directory = case
        .join("00_agent/validation")
        .join(format!("{}-{id}", std::process::id()));
    std::fs::create_dir_all(&directory)?;
    let script = directory.join("check.py");
    let report = directory.join("check.result.json");
    std::fs::write(
        &script,
        match kind {
            "geometry" => include_str!("validators/geometry.py"),
            "field" => include_str!("validators/field.py"),
            _ => include_str!("validators/mesh.py"),
        },
    )?;
    let input = input
        .canonicalize()
        .with_context(|| format!("产物不存在：{}", input.display()))?;
    #[cfg(windows)]
    let input = {
        let text = input.to_string_lossy();
        if let Some(rest) = text.strip_prefix("\\\\?\\UNC\\") {
            PathBuf::from(format!("\\\\{rest}"))
        } else if let Some(rest) = text.strip_prefix("\\\\?\\") {
            PathBuf::from(rest)
        } else {
            input
        }
    };
    let digest = sha256(&input)?;
    let qfx = if kind == "field" {
        Some(crate::run_store::input_for_run(case)?)
    } else {
        None
    };
    let request = json!({"kind":kind,"input":input,"report":report,"case_dir":case,"dimension":dimension,"qflux_home":cfg.qflux.root,"qfx":qfx,"agent_version":crate::VERSION});
    std::fs::write(script.with_extension("json"), serde_json::to_vec(&request)?)?;
    let mut spec: CmdSpec;
    if check_exe.trim().is_empty() && kind == "geometry" {
        spec = adapters::geometry_cmd(cfg, case, &script)?;
        let basename = Path::new(&spec.program)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        if !basename.contains("freecad") {
            bail!("几何已导出，但未配置可独立读取该格式的校验器；请设置 geometry_check_exe/geometry_check_args，不能把存在非空文件当作几何有效。");
        }
    } else {
        let exe = if check_exe.trim().is_empty() {
            "python"
        } else {
            check_exe.trim()
        };
        let template = if check_args.trim().is_empty() {
            // 未填模板时按解释器名称推断：pyQFlux 必须带 file 子命令，否则脚本不会被当作文件执行。
            adapters::default_check_args_template(exe)
        } else {
            check_args.as_str()
        };
        let vars = vec![
            ("exe", exe.into()),
            ("script", script.to_string_lossy().into()),
            ("input", input.to_string_lossy().into()),
            ("report", report.to_string_lossy().into()),
            ("case_dir", case.to_string_lossy().into()),
        ];
        spec = adapters::spec_from_template(exe, template, &vars, Some(case.to_path_buf()));
    }
    spec.env.push(("PYTHONIOENCODING".into(), "utf-8".into()));
    // 与求解器共用许可证/运行时环境；但指向求解器启动器的脚本会被跳过，
    // 否则 `call run_emag_solver.bat` 会因缺参直接退出，Python 校验根本不执行。
    if kind == "field" {
        // 嵌入式 pyQFlux file 不保证设置 __file__，请求路径由本次独立目录决定。
        spec.env.push(("QFLUX_FIELD_REQUEST".into(), script.with_extension("json").to_string_lossy().into_owned()));
        if let Some(env) = adapters::usable_env_script(cfg.qflux.env_script.trim()) {
            spec = adapters::wrap_env_script(spec, env);
        }
    }
    emit(ToolEv::Log(format!("外部产物校验：{}", spec.display())));
    let outcome = crate::process::run(
        &spec,
        cancel,
        Limits::with_timeout(CHECK_TIMEOUT_MINS),
        |_, line| emit(ToolEv::Log(line.into())),
    )?;
    observe(Observation::Process(&outcome));
    if !outcome.success {
        bail!(
            "外部 {kind} 校验器失败（退出码 {:?}，超时={}，取消={}）：{}",
            outcome.code,
            outcome.timed_out,
            outcome.cancelled,
            outcome.tail.join("\n")
        );
    }
    if report
        .metadata()
        .map(|m| m.len())
        .unwrap_or(MAX_REPORT_BYTES + 1)
        > MAX_REPORT_BYTES
    {
        bail!(
            "外部校验器未返回有效 JSON 报告：{}；请检查依赖与校验器配置。",
            report.display()
        );
    }
    let result: Value = serde_json::from_slice(&std::fs::read(&report)?)?;
    observe(Observation::Report(&result));
    if result["kind"] != kind || result["input_sha256"] != digest || sha256(&input)? != digest {
        bail!("校验报告与当前产物的类型/内容不一致，拒绝使用旧报告");
    }
    if result["valid"] != true {
        bail!(
            "外部 {kind} 产物校验未通过：{}；报告：{}",
            result["error"],
            report.display()
        );
    }
    if kind == "geometry" && result["faces"].as_u64().unwrap_or(0) == 0 {
        bail!("几何校验报告没有有效面");
    }
    if kind == "field"
        && result["zones"].as_array().map_or(true, |zones| {
            zones.is_empty()
                || zones.iter().any(|zone| {
                    zone["cells"].as_u64().unwrap_or(0) == 0
                        || zone["fields"]
                            .as_object()
                            .map_or(true, |fields| fields.is_empty())
                })
        })
    {
        bail!("末场校验报告缺少非空网格区或场变量");
    }
    if let Some(qfx) = qfx {
        if result["qfx_sha256"] != sha256(&qfx)? {
            bail!("末场回读报告与当前 QFX 不一致");
        }
    }
    if kind == "mesh"
        && (result["dimension"].as_u64() != Some(dimension as u64)
            || result["cells"].as_u64().unwrap_or(0) == 0)
    {
        bail!("网格不包含期望的 {dimension} 维单元");
    }
    emit(ToolEv::Log(format!("校验报告：{}", report.display())));
    Ok(result)
}
