//! 配置、案例、附件与文件读写。

use crate::config::Config;
use crate::tools::common::paths::{case_root, resolve_path, resolve_write_path};
use crate::tools::common::{cap, get_str};
use crate::tools::{
    ToolCtx, ToolEv, CASE_SUBDIRS, DIR_GEOMETRY, DIR_MESH, DIR_PROJECT, DIR_RESULTS,
};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// 案例目录内建四个交付子目录
fn ensure_case_dirs(root: &Path) -> Result<()> {
    for sub in CASE_SUBDIRS {
        std::fs::create_dir_all(root.join(sub))
            .with_context(|| format!("创建交付目录失败：{}", root.join(sub).display()))?;
    }
    Ok(())
}

/// 单次写入上限：上下文上限远高于单文件合理值，必须在入口拦住。
const MAX_WRITE_BYTES: usize = 4 * 1024 * 1024;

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
        if !missing.is_empty() {
            bail!("技能尚未安装：{}；请先安装后再启用", missing.join("、"));
        }
        Some(names)
    } else {
        None
    };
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

    if let Some(names) = enabled_skills {
        cfg.enabled_skills = names;
    }
    Ok(format!("配置已更新：\n{}", cfg.summary()))
}

pub(super) fn tool_get_state(ctx: &mut ToolCtx) -> Result<String> {
    let case_root = case_root(ctx);
    let mut out = String::new();
    if !ctx.wf.case_dir.is_empty() {
        if let Some(note) = crate::solver_job::summary(&case_root) {
            out.push_str(&format!("# 本地求解任务\n{note}\n"));
        }
    }
    out.push_str("# 当前配置\n");
    out.push_str(&ctx.cfg.summary());
    out.push_str(if ctx.cfg.qflux.live_gui {
        "\nQFLUX 操作模式：实时 GUI（qflux_execute/MCP；连接失败不回退独立进程）\n"
    } else {
        "\nQFLUX 操作模式：允许离线脚本（外部进程不保证更新当前 GUI）\n"
    });
    let installed: Vec<_> = crate::skill::list()
        .into_iter()
        .map(|item| item.name)
        .collect();
    out.push_str(&format!("\n配置文件：{}\n技能目录：{}\n已安装技能：{}\n技能启用字段：enabled_skills（不是 skills）\n",
        Config::path().display(), crate::skill::skills_root().display(),
        if installed.is_empty() { "无".into() } else { installed.join("、") }));
    out.push_str("\n\n# 工作流状态\n");
    out.push_str(&ctx.wf.status_text());
    if let Some(next) = crate::handoff::current(ctx.cfg, ctx.wf) {
        out.push_str(&format!("\n{next}\n"));
    }
    if let Some(note) = &ctx.wf.reuse_note {
        out.push_str("\n\n# 案例复用判定\n");
        out.push_str(note);
    }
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

/// 续做时按磁盘产物推断已完成环节，返回 (几何, 网格, 后处理)。
/// 只做宽松补标，严格验收仍由 solve / verify 负责；求解完成不自动补标，
/// 避免把「已有工程文件」误判成「已经算完」。
fn detect_case_artifacts(root: &Path) -> (bool, bool, bool) {
    fn has_file(dir: &Path, exts: &[&str], min_bytes: u64) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        entries.flatten().any(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return false;
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            exts.iter().any(|ext| name.ends_with(ext))
                && std::fs::metadata(&path)
                    .map(|m| m.len() >= min_bytes)
                    .unwrap_or(false)
        })
    }
    let geometry = has_file(
        &root.join(DIR_GEOMETRY),
        &[".fcstd", ".step", ".stp", ".brep"],
        1024,
    );
    let mesh = has_file(&root.join(DIR_MESH), &[".cgns", ".msh"], 1024);
    let post = has_file(
        &root.join(DIR_RESULTS),
        &[".png", ".jpg", ".dat", ".csv"],
        1,
    );
    (geometry, mesh, post)
}

/// 03_project 下是否已有不小于 1 KiB 的 .qfx 工程（递归最多 4 层）。
fn has_qfx_project_file(root: &Path) -> bool {
    fn scan(dir: &Path, depth: u8) -> bool {
        if depth == 0 {
            return false;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return false;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if scan(&path, depth - 1) {
                    return true;
                }
            } else if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.to_ascii_lowercase().ends_with(".qfx"))
                && std::fs::metadata(&path)
                    .map(|m| m.len() >= 1024)
                    .unwrap_or(false)
            {
                return true;
            }
        }
        false
    }
    scan(&root.join(DIR_PROJECT), 4)
}

fn done_label(done: bool) -> &'static str {
    if done {
        "完成"
    } else {
        "未完成"
    }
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
    // 复用已有案例时回读上次进度：reset 只绑定目录并清空四环节标记，
    // 若不再读取 case_state，宿主门禁会误判「网格完成=false、无真实工程」并拒绝续算。
    let resumed = if created {
        None
    } else {
        crate::store::load_state_into(ctx.wf, &dir);
        let (geometry, mesh, post) = detect_case_artifacts(&dir);
        // 导入文件可供工具独立校验，但文件存在不代表上一轮已验收。
        for (i, exists) in [geometry, mesh, false, post].into_iter().enumerate() {
            if exists && matches!(ctx.wf.acceptance[i], crate::reuse::Acceptance::Pending) {
                ctx.wf.acceptance[i] = crate::reuse::Acceptance::Unverified;
            }
        }
        crate::reuse::restore(ctx.cfg, &dir, ctx.wf);
        // 磁盘上已有网格或工程时，历史失败标记不代表当前状态，清掉以免门禁永久拒绝。
        if mesh || has_qfx_project_file(&dir) {
            ctx.wf.failed_stage = None;
            ctx.wf.last_error = None;
        }
        Some((
            ctx.wf.geometry_done,
            ctx.wf.mesh_done,
            ctx.wf.solve_done,
            ctx.wf.post_done,
        ))
    };
    let _ = (ctx.emit)(ToolEv::Stage(ctx.wf.stage.label().to_string()));
    let head = if created {
        "案例已创建".to_string()
    } else {
        match resumed {
            Some((geometry, mesh, solve, post)) => format!(
                "复用已有案例目录（续做），已恢复进度：几何={} 网格={} 求解={} 后处理={}",
                done_label(geometry),
                done_label(mesh),
                done_label(solve),
                done_label(post)
            ),
            None => "复用已有案例目录（续做）".to_string(),
        }
    };
    let head = match &ctx.wf.reuse_note {
        Some(note) => format!("{head}。{note}"),
        None => head,
    };
    Ok(format!(
        "{head}：{}\n交付目录已就绪：\n{}\n仿真助手记录目录：{}/（session.jsonl / case_state.json / summary.md）\n工作流已切换到该案例。",
        dir.display(),
        CASE_SUBDIRS
            .iter()
            .map(|s| format!("- {s}/"))
            .collect::<Vec<_>>()
            .join("\n"),
        crate::store::DIR_AGENT
    ))
}

/// 保护已求解案例的输入指纹。只拒绝新放错目录的验图脚本，不豁免任何真实输入变更。
fn guard_post_check(ctx: &ToolCtx, path: &std::path::Path, content: &str) -> Result<()> {
    if !ctx.wf.solve_done || path.exists()
        || !path.extension().is_some_and(|x| x.eq_ignore_ascii_case("py")) {
        return Ok(());
    }
    let base = crate::tools::common::paths::case_root(ctx);
    if ["01_geometry","02_mesh","03_project"].iter().any(|d| path.starts_with(base.join(d))) {
        let lower = content.to_ascii_lowercase();
        if lower.contains(".png") && (lower.contains("ihdr") || lower.contains("image.open(")
            || lower.contains("idat") || lower.contains("getpixel(")) {
            bail!("未写入：验图脚本会改变上游输入指纹。export_slice 已自动验图；如确需额外检查，请放在 04_results/。");
        }
    }
    Ok(())
}

pub(super) fn tool_write_file(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let path = get_str(args, "path").ok_or_else(|| anyhow::anyhow!("缺少参数 path"))?;
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("缺少参数 content"))?;
    if content.len() > MAX_WRITE_BYTES {
        bail!(
            "单次写入超过 {} MiB，请拆分为多个文件",
            MAX_WRITE_BYTES / 1024 / 1024
        );
    }
    let full = resolve_write_path(ctx, &path)?;
    guard_post_check(ctx, &full, content)?;
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&full, content)?;
    crate::reuse::written(ctx.wf, &full);
    Ok(format!(
        "已写入 {}（{} 字节）",
        full.display(),
        content.as_bytes().len()
    ))
}

/// 批量写入：一次落盘多个文件，避免「模板逐文件写入」产生多轮 LLM 往返。
/// 数量与单文件大小仍受 write_file 同样的目录权限约束。
pub(super) fn tool_write_files(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let files = args
        .get("files")
        .and_then(|v| v.as_array())
        .ok_or_else(|| anyhow::anyhow!("缺少参数 files（对象数组）"))?;
    if files.is_empty() || files.len() > 20 {
        bail!("files 数量需在 1~20 之间");
    }
    let mut done = Vec::with_capacity(files.len());
    let mut total = 0usize;
    for item in files {
        let path = item
            .get("path")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow::anyhow!("files[] 缺少 path"))?;
        let content = item
            .get("content")
            .and_then(|v| v.as_str())
            .ok_or_else(|| anyhow::anyhow!("{path} 缺少 content"))?;
        if content.len() > MAX_WRITE_BYTES {
            bail!(
                "{} 超过 {} MiB，请拆分为多个文件",
                path,
                MAX_WRITE_BYTES / 1024 / 1024
            );
        }
        let full = resolve_write_path(ctx, path)?;
        guard_post_check(ctx, &full, content)?;
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&full, content).with_context(|| format!("写入失败：{}", full.display()))?;
        crate::reuse::written(ctx.wf, &full);
        total += content.len();
        done.push(format!("{}（{} 字节）", full.display(), content.len()));
    }
    Ok(format!(
        "已批量写入 {} 个文件，共 {} 字节：\n{}",
        done.len(),
        total,
        done.join("\n")
    ))
}

/// 以原始字节位置续读。只为小文件提供总行数，大日志无需扫描至 EOF。
pub(super) fn tool_read_file(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    use std::io::{BufRead, Read, Seek, SeekFrom};
    let path = get_str(args, "path").ok_or_else(|| anyhow::anyhow!("缺少参数 path"))?;
    let full = resolve_path(ctx, &path)?;
    let mut reader = std::io::BufReader::new(std::fs::File::open(&full)?);
    let len = reader.get_ref().metadata()?.len();
    if len == 0 {
        return Ok(format!("文件：{}（文件为空）", full.display()));
    }
    let max_lines = args["max_lines"].as_u64().unwrap_or(400).clamp(1, 5000) as usize;
    let tail = args["tail"].as_bool().unwrap_or(false);
    let offset = args["offset_lines"].as_u64().unwrap_or(0);
    let cursor = args["offset_bytes"].as_u64();
    let mut header = format!("文件：{}（{len} 字节）", full.display());
    if len <= 65536 {
        let mut small = Vec::new();
        reader.by_ref().take(len).read_to_end(&mut small)?;
        let count =
            small.iter().filter(|&&c| c == b'\n').count() + usize::from(!small.ends_with(b"\n"));
        header.push_str(&format!(" 共 {count} 行"));
        reader.rewind()?;
    }
    let budget = args["max_bytes"].as_u64().unwrap_or(7168).clamp(4, 7168) as usize;
    let mut start = if tail {
        len.saturating_sub(budget as u64)
    } else if let Some(pos) = cursor {
        pos
    } else {
        for _ in 0..offset {
            if reader.skip_until(b'\n')? == 0 {
                break;
            }
        }
        reader.stream_position()?
    };
    if start >= len {
        return Ok(format!("{header}\n已超出文件末尾"));
    }
    reader.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    reader.take(budget as u64).read_to_end(&mut bytes)?;
    if tail {
        // 在最多 budget 字节的后缀内倒数换行。末尾换行属于最后一行。
        let end = bytes
            .len()
            .saturating_sub(usize::from(bytes.ends_with(b"\n")));
        let mut skip = bytes[..end]
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, c)| **c == b'\n')
            .nth(max_lines - 1)
            .map_or(0, |(i, _)| i + 1);
        while skip < bytes.len() && (bytes[skip] & 0xc0) == 0x80 {
            skip += 1;
        }
        start += skip as u64;
        bytes.drain(..skip);
    } else if let Some((i, _)) = bytes
        .iter()
        .enumerate()
        .filter(|(_, c)| **c == b'\n')
        .nth(max_lines - 1)
    {
        bytes.truncate(i + 1);
    }
    // 有损转换可能扩大非法字节，按实际输出长度计费，始终推进原始字节游标。
    let mut body = String::new();
    let mut used = 0;
    while used < bytes.len() {
        let (valid, bad) = match std::str::from_utf8(&bytes[used..]) {
            Ok(s) => (s.len(), None),
            Err(e) => (e.valid_up_to(), e.error_len()),
        };
        let mut take = valid.min(budget - body.len());
        let text = std::str::from_utf8(&bytes[used..used + valid])?;
        while !text.is_char_boundary(take) {
            take -= 1;
        }
        body.push_str(&text[..take]);
        used += take;
        if take < valid || used == bytes.len() || body.len() + 3 > budget {
            break;
        }
        if bad.is_none() && start + (bytes.len() as u64) < len {
            break;
        }
        body.push('�');
        used += bad.unwrap_or(bytes.len() - used);
    }
    let next = start + used as u64;
    let hint = if next < len {
        format!("已截断，续读用 offset_bytes={next}（关闭 tail）")
    } else if tail && start > 0 {
        format!("末尾窗口，起始字节 {start}，前文已截断")
    } else {
        "已到文件末尾".into()
    };
    Ok(format!("{header}\n{body}\n（{hint}）"))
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
