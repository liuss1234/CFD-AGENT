//! 外部命令、进程控制、执行目录及程序边界。

use crate::config::{Config, ExecScope};
use crate::process::{CmdSpec};
use crate::workflow::{Stage};
use anyhow::{bail, Context, Result};
use serde_json::{Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{Ordering};
use crate::tools::{ToolCtx};
use crate::tools::common::{run_and_report, get_str};
use crate::tools::common::paths::{case_root, resolve_path, real_path, installed_dirs};

/// 实时模式的路由检查：拦截独立 QFLUX 程序、内联 API 代码及本地脚本包装。
/// 此处用于防止执行方式被悄悄切换，不是任意 Python 代码的安全沙箱。
pub(super) fn guard_live_qflux_command(program: &str, args: &[String], cwd: Option<&Path>, cfg: &Config) -> Result<()> {
    if !cfg.qflux.live_gui { return Ok(()); }
    fn mentions_api(text: &str) -> bool {
        let text = text.to_ascii_lowercase();
        ["qfxpyapi", "pyqflux", "qfxconsole", "qfxpyconsole", "qxapp.initialize", "qflux_handoff"]
            .iter().any(|marker| text.contains(marker))
    }
    fn inspect(text: &str, directory: &Path, seen: &mut std::collections::HashSet<PathBuf>) -> Result<bool> {
        if mentions_api(text) { return Ok(true); }
        // 跟随常见的本地 import 包装，避免 python wrapper.py 隐藏实际 API 调用。
        for line in text.lines() {
            let line = line.trim();
            let module = line.strip_prefix("import ").or_else(|| line.strip_prefix("from "))
                .and_then(|tail| tail.split_whitespace().next())
                .unwrap_or("").trim_matches(',').trim_start_matches('.');
            if module.is_empty() || !module.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') { continue; }
            let relative = module.replace('.', "/");
            for path in [directory.join(format!("{relative}.py")), directory.join(&relative).join("__init__.py")] {
                if inspect_file(&path, seen)? { return Ok(true); }
            }
        }
        Ok(false)
    }
    fn inspect_file(path: &Path, seen: &mut std::collections::HashSet<PathBuf>) -> Result<bool> {
        if !path.is_file() { return Ok(false); }
        let path = real_path(path);
        if !seen.insert(path.clone()) { return Ok(false); }
        if seen.len() > 64 || std::fs::metadata(&path)?.len() > 2 * 1024 * 1024 {
            bail!("实时模式无法核查过大的脚本依赖；QFLUX 操作请使用 qflux_execute");
        }
        let source = std::fs::read(&path)?;
        inspect(&String::from_utf8_lossy(&source), path.parent().unwrap_or(Path::new(".")), seen)
    }
    let mut blocked = matches!(program_basename(program).as_str(), "qflux" | "pyqflux" | "qfxconsole" | "qfxpyconsole");
    let base = cwd.unwrap_or(Path::new("."));
    let mut seen = std::collections::HashSet::new();
    for argument in args {
        if inspect(argument, base, &mut seen)? { blocked = true; }
        let path = Path::new(argument);
        if path.extension().is_some_and(|extension| ["py", "pyw", "fcmacro", "bat", "cmd", "ps1", "sh"].iter().any(|name| extension.to_string_lossy().eq_ignore_ascii_case(name))) {
            let path = if path.is_absolute() { path.to_path_buf() } else { base.join(path) };
            if inspect_file(&path, &mut seen)? { blocked = true; }
        }
    }
    if blocked {
        bail!("实时模式禁止通过 run_command 启动独立 QFLUX/API 进程：它不会同步当前窗口。请改用 qflux_execute 或已绑定 GUI 的 MCP 工具；连接失败不能回退后台。确需离线脚本时，由用户在设置页关闭实时模式。命令行求解请使用 qflux_run，独立结果验收仍由专用入口执行。");
    }
    Ok(())
}

pub(super) fn tool_run_command(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let program = get_str(args, "program").ok_or_else(|| anyhow::anyhow!("缺少参数 program"))?;
    if is_dangerous(&program, args) {
        bail!("命令被安全策略拦截：{program}");
    }
    // 白名单：默认只放行配置中的几何/网格/QFLUX/MCP 程序与常见解释器
    if !is_allowed_program(&program, ctx.cfg) {
        bail!(
            "程序 `{program}` 不在允许清单内。可在设置页或配置文件的 extra_programs 中添加后再试；\
             列目录请改用 list_files，读取文件请改用 read_file。"
        );
    }
    // 旧字符串形式已由入口标准化；这里再次严格解析，不能静默丢弃错误类型。
    let parts: Vec<String> = args
        .get("args")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .context("args 必须是字符串数组")?
        .unwrap_or_default();
    let cwd = match get_str(args, "cwd") {
        Some(p) => Some(resolve_path(ctx, &p)?),
        None => {
            let r = exec_root(ctx);
            if r.is_dir() {
                Some(r)
            } else {
                None
            }
        }
    };
    guard_live_qflux_command(&program, &parts, cwd.as_deref(), ctx.cfg)?;
    let spec = CmdSpec {
        program,
        args: parts,
        cwd,
        env: Vec::new(),
        windows_raw_args: None,
    };
    // 通用命令（如直接跑 python 脚本）也要推进进度条：按程序/参数特征推断环节
    if let Some(st) = infer_stage(&spec.program, &spec.args) {
        if stage_rank(ctx.wf.stage) < stage_rank(st) {
            ctx.wf.stage = st;
        }
    }
    let cur_stage = ctx.wf.stage;
    let rep = run_and_report(
        ctx,
        &spec,
        "执行命令",
        cur_stage,
        ctx.cfg.command_timeout_mins,
    )?;
    rep.into_result()
}

/// 按命令特征推断所处环节（用于 run_command，避免进度条长期停在「待开始」）
fn infer_stage(program: &str, args: &[String]) -> Option<Stage> {
    let joined = format!("{} {}", program, args.join(" ")).to_lowercase();
    let stage = if joined.contains("gmsh") {
        Stage::Mesh
    } else if joined.contains("freecad") || joined.contains(".fcmacro") {
        Stage::Geometry
    } else if joined.contains("qsolver") || joined.contains("qcore") {
        Stage::Solve
    } else if joined.contains("uitocore") {
        Stage::Preprocess
    } else if joined.contains("partition") {
        Stage::Partition
    } else if joined.contains("recombine") {
        Stage::Solve
    } else if joined.contains("mesh.py") || joined.contains("mesh.geo") {
        Stage::Mesh
    } else if joined.contains("solve.py") || joined.contains("qsolver") {
        Stage::Solve
    } else if joined.contains("geometry.py") || joined.contains("geo.py") {
        Stage::Geometry
    } else {
        return None;
    };
    Some(stage)
}

/// 环节序号（用于「只前进不后退」的推进判断）
///
/// 前处理、分区、求解同属第 3 环节「求解计算」，共用序号 3；
/// 后处理为第 4 环节。这样 qfx 转换→分区→求解不会造成阶段跳变。
fn stage_rank(s: Stage) -> u8 {
    match s {
        Stage::Idle => 0,
        Stage::Geometry => 1,
        Stage::Mesh => 2,
        Stage::Preprocess | Stage::Partition | Stage::Solve => 3,
        Stage::Post => 4,
        Stage::Done => 5,
        Stage::Failed => 0,
    }
}

pub(super) fn tool_stop(ctx: &mut ToolCtx) -> Result<String> {
    ctx.cancel.store(true, Ordering::SeqCst);
    Ok("已发送停止信号，当前外部进程将被结束。".into())
}

pub(super) fn log_file_path(ctx: &ToolCtx) -> Option<PathBuf> {
    let root = case_root(ctx);
    if root.as_os_str().is_empty() {
        return None;
    }
    let dir = root.join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    let name = format!("agent-{}.log", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    Some(dir.join(name))
}

/// run_command 未指定 cwd 时的默认执行目录
///
/// 界面工具栏可切换「全局 / 工作目录」：全局固定用案例根目录，
/// 工作目录则跟随当前案例（未创建案例时与全局一致）。
fn exec_root(ctx: &ToolCtx) -> PathBuf {
    match ctx.cfg.exec_scope {
        ExecScope::Global if !ctx.cfg.workspace.trim().is_empty() => {
            PathBuf::from(ctx.cfg.workspace.trim())
        }
        _ => case_root(ctx),
    }
}

/// 危险命令黑名单（防误触破坏系统）
fn is_dangerous(program: &str, args: &Value) -> bool {
    let p = program.to_ascii_lowercase();
    let bad_programs = ["format", "diskpart", "shutdown", "reboot", "mkfs"];
    if bad_programs.contains(&p.as_str()) {
        return true;
    }
    let text = args.to_string().to_ascii_lowercase();
    let bad_patterns = [
        "format c:",
        "del /s",
        "rd /s",
        "rm -rf /",
        "rm -rf c:",
        "shutdown /",
        "mkfs.",
    ];
    bad_patterns.iter().any(|b| text.contains(b))
}

/// 取程序名的最后一段并去掉 .exe，用于白名单比较
fn program_basename(p: &str) -> String {
    let name = p.rsplit(['/', '\\']).next().unwrap_or(p);
    let name = name.trim().trim_matches('"').to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

/// run_command 程序白名单。
/// 规则：显式拒绝 shell/系统工具；放行配置声明的几何、网格、QFLUX、MCP 程序与常用解释器；
/// 绝对路径还要求落在受信任的安装目录内，避免同名可执行文件被冒用。
fn is_allowed_program(program: &str, cfg: &Config) -> bool {
    let raw = program.trim().trim_matches('"');
    if raw.is_empty() {
        return false;
    }
    let base = program_basename(raw);

    // 一律拒绝：命令解释器与系统级工具（容易绕过其他防护）
    const DENY: &[&str] = &[
        "cmd",
        "powershell",
        "pwsh",
        "wscript",
        "cscript",
        "bash",
        "sh",
        "zsh",
        "reg",
        "regedit",
        "schtasks",
        "sc",
        "net",
        "netsh",
        "attrib",
        "icacls",
        "format",
        "diskpart",
        "shutdown",
        "taskkill",
        "del",
        "erase",
        "rd",
        "rmdir",
        "curl",
        "wget",
        "bitsadmin",
        "certutil",
    ];
    if DENY.contains(&base.as_str()) {
        return false;
    }

    // 内置允许的通用解释器（脚本自检、网格与并行启动）
    const BASE_ALLOW: &[&str] = &["python", "python3", "py", "gmsh", "freecadcmd", "mpiexec"];
    let builtin_ok = BASE_ALLOW.contains(&base.as_str());

    // 配置声明的程序
    let mut declared: Vec<String> = vec![
        cfg.geometry.exe.clone(),
        cfg.mesh.exe.clone(),
        cfg.qflux.ui_to_core.clone(),
        cfg.qflux.partition.clone(),
        cfg.qflux.qcore.clone(),
        cfg.qflux.recombine.clone(),
        cfg.qflux.mpi.clone(),
    ];
    declared.extend(cfg.extra_programs.iter().cloned());
    for s in &cfg.mcp_servers {
        if s.enabled && !s.command.trim().is_empty() {
            declared.push(s.command.clone());
        }
    }
    let declared_ok = declared.iter().any(|d| {
        let d = d.trim().trim_matches('"');
        !d.is_empty() && (d.eq_ignore_ascii_case(raw) || program_basename(d) == base)
    });

    // 绝对路径：解释器可位于任意虚拟环境/便携安装；其他程序必须位于受信任的安装目录内
    if Path::new(raw).is_absolute() {
        if matches!(base.as_str(), "python" | "python3" | "py") {
            return true;
        }
        let real = real_path(Path::new(raw));
        let trusted = installed_dirs(cfg);
        let in_trusted = trusted.iter().any(|t| real.starts_with(t));
        let exact = declared.iter().any(|d| {
            let d = d.trim().trim_matches('"');
            !d.is_empty() && Path::new(d).is_absolute() && real == real_path(Path::new(d))
        });
        return in_trusted || exact;
    }

    builtin_ok || declared_ok
}

#[cfg(test)]
mod tests;
