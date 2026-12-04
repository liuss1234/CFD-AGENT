//! 配置、案例、附件与文件读写。

use crate::config::{Config};
use crate::workflow::{Stage};
use anyhow::{bail, Context, Result};
use serde_json::{Value};
use std::path::{Path, PathBuf};
use crate::tools::{ToolEv, DIR_GEOMETRY, DIR_MESH, DIR_PROJECT, DIR_RESULTS, CASE_SUBDIRS, ToolCtx};
use crate::tools::common::{get_str, cap};
use crate::tools::common::paths::{case_root, resolve_path};

/// 案例目录内建四个交付子目录
fn ensure_case_dirs(root: &Path) -> Result<()> {
    for sub in CASE_SUBDIRS {
        std::fs::create_dir_all(root.join(sub))
            .with_context(|| format!("创建交付目录失败：{}", root.join(sub).display()))?;
    }
    Ok(())
}

/// 按后缀决定附件应放入的交付子目录
pub fn dir_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "step" | "stp" | "iges" | "igs" | "brep" | "stl" | "x_t" | "x_b" | "sldprt" | "catpart"
        | "3dm" | "fcmacro" | "py" | "bas" | "swp" | "scr" | "dxf" | "dwg" | "obj" => DIR_GEOMETRY,
        "geo" | "msh" | "cgns" | "nas" | "unv" | "neu" => DIR_MESH,
        "dat" | "res" | "plt" | "vtk" | "csv" | "tec" | "out" | "ens" | "chk" => DIR_RESULTS,
        _ => DIR_PROJECT,
    }
}

/// 把用户附件复制到案例目录对应子目录，返回目标路径
pub fn import_attachment(root: &Path, src: &Path) -> Result<PathBuf> {
    if !src.is_file() {
        bail!("附件不存在：{}", src.display());
    }
    let ext = src
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let dir = root.join(dir_for_ext(&ext));
    std::fs::create_dir_all(&dir)?;
    let file_name = src
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "attachment".into());
    let mut dest = dir.join(&file_name);
    // 同名文件已存在时自动加序号，避免覆盖历史产物
    if dest.exists() {
        let stem = Path::new(&file_name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "attachment".into());
        let suffix = Path::new(&file_name)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        for i in 2..1000 {
            let cand = dir.join(format!("{stem}-{i}{suffix}"));
            if !cand.exists() {
                dest = cand;
                break;
            }
        }
    }
    std::fs::copy(src, &dest).with_context(|| format!("复制附件失败：{}", src.display()))?;
    Ok(dest)
}

pub(super) fn tool_configure(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    // 先验证技能清单，避免配置其他字段后才发现技能名称无效。
    let enabled_skills = if let Some(value) = args.get("enabled_skills") {
        let names: Vec<String> = serde_json::from_value(value.clone())
            .context("enabled_skills 必须是技能名称字符串数组")?;
        let missing = crate::skill::missing_in(&crate::skill::skills_root(), &names);
        if !missing.is_empty() { bail!("技能尚未安装：{}；请先安装后再启用", missing.join("、")); }
        Some(names)
    } else { None };
    let cfg = &mut *ctx.cfg;
    let data_time = args.get("qflux_data_time").and_then(Value::as_f64);
    let residual_tolerance = args.get("qflux_residual_tolerance").and_then(Value::as_f64);
    if data_time.is_some_and(|v| !v.is_finite()) {
        bail!("qflux_data_time 必须是有限数值");
    }
    if residual_tolerance.is_some_and(|v| !v.is_finite() || v <= 0.0) {
        bail!("qflux_residual_tolerance 必须是大于 0 的有限数值");
    }
    if let Some(v) = get_str(args, "geometry_tool") {
        cfg.geometry.name = v;
    }
    if let Some(v) = get_str(args, "geometry_exe") {
        cfg.geometry.exe = v;
    }
    if let Some(v) = get_str(args, "geometry_args") {
        cfg.geometry.args_template = v;
    }
    if let Some(v) = args.get("geometry_check_exe").and_then(Value::as_str) {
        cfg.geometry.check_exe = v.trim().into();
    }
    if let Some(v) = args.get("geometry_check_args").and_then(Value::as_str) {
        cfg.geometry.check_args_template = v.into();
    }
    if let Some(v) = get_str(args, "mesh_tool") {
        cfg.mesh.name = v;
    }
    if let Some(v) = get_str(args, "mesh_exe") {
        cfg.mesh.exe = v;
    }
    if let Some(v) = get_str(args, "mesh_args") {
        cfg.mesh.args_template = v;
    }
    if let Some(v) = args.get("mesh_check_exe").and_then(Value::as_str) {
        cfg.mesh.check_exe = v.trim().into();
    }
    if let Some(v) = args.get("mesh_check_args").and_then(Value::as_str) {
        cfg.mesh.check_args_template = v.into();
    }
    if let Some(v) = get_str(args, "qflux_path") {
        cfg.qflux.root = v;
    }
    if let Some(v) = get_str(args, "qflux_ui_to_core") {
        cfg.qflux.ui_to_core = v;
    }
    if let Some(v) = get_str(args, "qflux_partition") {
        cfg.qflux.partition = v;
    }
    if let Some(v) = get_str(args, "qflux_qcore") {
        cfg.qflux.qcore = v;
    }
    if let Some(v) = get_str(args, "qflux_recombine") {
        cfg.qflux.recombine = v;
    }
    if let Some(v) = args.get("qflux_mpi").and_then(Value::as_str) {
        cfg.qflux.mpi = v.trim().into();
    }
    if let Some(v) = get_str(args, "qflux_env_script") {
        cfg.qflux.env_script = v;
    }
    if let Some(v) = args.get("qflux_check_exe").and_then(Value::as_str) {
        cfg.qflux.check_exe = v.trim().into();
    }
    if let Some(v) = args.get("qflux_check_args").and_then(Value::as_str) {
        cfg.qflux.check_args_template = v.into();
    }
    if let Some(v) = data_time {
        cfg.qflux.data_time = v;
    }
    if let Some(v) = residual_tolerance {
        cfg.qflux.residual_tolerance = v;
    }
    if let Some(n) = args.get("cores").and_then(|v| v.as_u64()) {
        cfg.qflux.cores = (n as u32).clamp(1, 4096);
    }
    if let Some(v) = get_str(args, "workspace") {
        cfg.workspace = v;
    }
    if let Some(v) = get_str(args, "case_dir") {
        ctx.wf.case_dir = v;
    }
    if let Some(v) = get_str(args, "llm_provider") {
        cfg.llm.provider = match v.to_ascii_lowercase().as_str() {
            "ollama" => crate::config::Provider::Ollama,
            _ => crate::config::Provider::OpenAi,
        };
    }
    if let Some(v) = get_str(args, "llm_base_url") {
        match cfg.llm.provider {
            crate::config::Provider::Ollama => cfg.llm.ollama_base_url = v,
            crate::config::Provider::OpenAi => {
                if cfg.llm.base_url != v {
                    cfg.llm.api_key.clear();
                }
                cfg.llm.base_url = v;
            }
        }
    }
    if let Some(v) = get_str(args, "llm_api_key") {
        cfg.llm.api_key = v;
    }
    if let Some(v) = get_str(args, "llm_model") {
        match cfg.llm.provider {
            crate::config::Provider::Ollama => cfg.llm.ollama_model = v,
            crate::config::Provider::OpenAi => cfg.llm.model = v,
        }
    }

    if let Some(names) = enabled_skills { cfg.enabled_skills = names; }
    Ok(format!("配置已更新：\n{}", cfg.summary()))
}

pub(super) fn tool_get_state(ctx: &mut ToolCtx) -> Result<String> {
    let case_root = case_root(ctx);
    let mut out = String::new();
    out.push_str("# 当前配置\n");
    out.push_str(&ctx.cfg.summary());
    out.push_str(if ctx.cfg.qflux.live_gui { "\nQFLUX 操作模式：实时 GUI（qflux_execute/MCP；连接失败不回退独立进程）\n" }
        else { "\nQFLUX 操作模式：允许离线脚本（外部进程不保证更新当前 GUI）\n" });
    let installed: Vec<_> = crate::skill::list().into_iter().map(|item| item.name).collect();
    out.push_str(&format!("\n配置文件：{}\n技能目录：{}\n已安装技能：{}\n技能启用字段：enabled_skills（不是 skills）\n",
        Config::path().display(), crate::skill::skills_root().display(),
        if installed.is_empty() { "无".into() } else { installed.join("、") }));
    out.push_str("\n\n# 工作流状态\n");
    out.push_str(&ctx.wf.status_text());
    out.push_str("\n\n# 最近步骤\n");
    out.push_str(&ctx.wf.steps_text());
    out.push_str("\n\n# 案例目录文件\n");
    if case_root.is_dir() {
        out.push_str(&format!("{}\n", case_root.display()));
        out.push_str(&list_dir_text(&case_root, 60));
    } else {
        out.push_str(&format!("目录不存在：{}\n", case_root.display()));
    }
    let tail = ctx.wf.tail(30);
    if !tail.trim().is_empty() {
        out.push_str("\n# 最近输出\n");
        out.push_str(&tail);
        out.push('\n');
    }
    Ok(cap(out, 6000))
}

pub(super) fn tool_create_case(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let name = get_str(args, "name").ok_or_else(|| anyhow::anyhow!("缺少参数 name"))?;
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        bail!("案例名不能包含路径分隔符：{name}");
    }
    let base = PathBuf::from(ctx.cfg.workspace.trim());
    if ctx.cfg.workspace.trim().is_empty() {
        bail!("未配置工作目录");
    }
    // 新案例目录自动加时间前缀（YYYYMMDD-HHMM_），同名已有案例则复用原目录
    let (dir, created) = crate::store::prepare_case(&base, &name);
    std::fs::create_dir_all(&dir)?;
    ensure_case_dirs(&dir)?;
    crate::store::ensure_agent_dir(&dir)?;
    ctx.wf.reset(dir.to_string_lossy().to_string());
    let _ = (ctx.emit)(ToolEv::Stage(Stage::Idle.label().to_string()));
    let head = if created {
        "案例已创建"
    } else {
        "复用已有案例目录（续做）"
    };
    Ok(format!(
        "{head}：{}\n交付目录已就绪：\n{}\n智能体记录目录：{}/（session.jsonl / case_state.json / summary.md）\n工作流已切换到该案例。",
        dir.display(),
        CASE_SUBDIRS
            .iter()
            .map(|s| format!("- {s}/"))
            .collect::<Vec<_>>()
            .join("\n"),
        crate::store::DIR_AGENT
    ))
}

pub(super) fn tool_write_file(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let path = get_str(args, "path").ok_or_else(|| anyhow::anyhow!("缺少参数 path"))?;
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("缺少参数 content"))?;
    let full = resolve_path(ctx, &path)?;
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&full, content)?;
    Ok(format!(
        "已写入 {}（{} 字节）",
        full.display(),
        content.as_bytes().len()
    ))
}

/// 分窗口读取文本文件：按行偏移或尾部截取，避免长日志一次性撑满上下文。
///
/// 返回（窗口行, 文件总行数, 文件字节数）。读取采用流式逐行扫描，不整体载入内存。
fn read_text_window(
    full: &Path,
    offset: usize,
    max_lines: usize,
    tail: bool,
) -> Result<(Vec<String>, usize, u64)> {
    use std::io::BufRead;
    let file = std::fs::File::open(full)?;
    let total_bytes = file.metadata()?.len();
    let mut reader = std::io::BufReader::new(file);
    let mut window: std::collections::VecDeque<String> = std::collections::VecDeque::new();
    let mut total = 0usize;
    let mut buf = Vec::new();
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf)? == 0 {
            break;
        }
        total += 1;
        let line = String::from_utf8_lossy(&buf)
            .trim_end_matches(['\r', '\n'])
            .to_string();
        if tail {
            // 尾部模式：滚动保留最后 max_lines 行
            if window.len() == max_lines {
                window.pop_front();
            }
            window.push_back(line);
        } else if total > offset && window.len() < max_lines {
            window.push_back(line);
        }
        // 头部窗口已取满且非尾部模式时，仍需继续计数总行数
    }
    Ok((window.into(), total, total_bytes))
}

pub(super) fn tool_read_file(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let path = get_str(args, "path").ok_or_else(|| anyhow::anyhow!("缺少参数 path"))?;
    let max_bytes = args
        .get("max_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(50_000)
        .clamp(1_000, 500_000) as usize;
    let max_lines = args
        .get("max_lines")
        .and_then(|v| v.as_u64())
        .unwrap_or(400)
        .clamp(1, 5_000) as usize;
    let offset = args
        .get("offset_lines")
        .and_then(|v| v.as_u64())
        .unwrap_or(0) as usize;
    let tail = args.get("tail").and_then(Value::as_bool).unwrap_or(false);
    let full = resolve_path(ctx, &path)?;
    let (lines, total, total_bytes) = read_text_window(&full, offset, max_lines, tail)?;
    let header = format!(
        "文件：{}（共 {total} 行，{total_bytes} 字节）",
        full.display()
    );
    if lines.is_empty() {
        let hint = if tail {
            "文件为空".to_string()
        } else {
            format!("offset_lines={offset} 已超出文件末尾（共 {total} 行）")
        };
        return Ok(format!("{header}\n{hint}"));
    }
    let start = if tail {
        total.saturating_sub(lines.len()) + 1
    } else {
        offset + 1
    };
    let end = start + lines.len() - 1;
    // 再套一层字节上限，防止单行超长内容撑爆输出
    let mut body = String::new();
    let mut capped = false;
    for line in &lines {
        if body.len() + line.len() + 1 > max_bytes {
            let remain = max_bytes.saturating_sub(body.len());
            body.push_str(&line.chars().take(remain).collect::<String>());
            capped = true;
            break;
        }
        body.push_str(line);
        body.push('\n');
    }
    let truncated = end < total || tail && start > 1 || capped;
    let hint = if truncated {
        format!(
            "…（显示第 {start}-{end} 行{}；续读用 offset_lines={}，查看末尾用 tail=true）",
            if capped { "，内容已截断" } else { "" },
            end
        )
    } else {
        "（已到文件末尾）".to_string()
    };
    Ok(format!("{header}\n{body}{hint}"))
}

pub(super) fn tool_list_files(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let root = case_root(ctx);
    let dir = match get_str(args, "path") {
        Some(p) => resolve_path(ctx, &p)?,
        None => root,
    };
    if !dir.is_dir() {
        bail!("目录不存在：{}", dir.display());
    }
    Ok(format!("{}\n{}", dir.display(), list_dir_text(&dir, 100)))
}

pub(super) fn tool_get_output(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let n = args
        .get("lines")
        .and_then(|v| v.as_u64())
        .unwrap_or(60)
        .clamp(1, 300) as usize;
    let tail = ctx.wf.tail(n);
    if tail.trim().is_empty() {
        Ok("（暂无输出）".into())
    } else {
        Ok(cap(tail, 8000))
    }
}

fn list_dir_text(dir: &Path, limit: usize) -> String {
    let mut entries: Vec<(String, bool, u64)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let is_dir = p.is_dir();
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            entries.push((e.file_name().to_string_lossy().to_string(), is_dir, size));
        }
    }
    entries.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut lines = Vec::new();
    for (name, is_dir, size) in entries.into_iter().take(limit) {
        if is_dir {
            lines.push(format!("[DIR]  {name}/"));
        } else {
            lines.push(format!("{:<10} {name}", human_size(size)));
        }
    }
    if lines.is_empty() {
        "（空目录）".to_string()
    } else {
        lines.join("\n")
    }
}

fn human_size(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.1}G", n as f64 / (1u64 << 30) as f64)
    } else if n >= 1 << 20 {
        format!("{:.1}M", n as f64 / (1u64 << 20) as f64)
    } else if n >= 1 << 10 {
        format!("{:.1}K", n as f64 / (1u64 << 10) as f64)
    } else {
        format!("{n}B")
    }
}

#[cfg(test)]
mod tests;
