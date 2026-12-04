//! 外部工具适配层
//!
//! 将配置中的「几何工具 / 网格软件 / QFLUX 阶段」翻译为可执行命令。
//! 参数模板支持占位符，便于自由扩展任意工具（可插拔适配器）：
//! - 几何：{exe} {script} {case_dir}
//! - 网格：{exe} {input} {output} {case_dir}

use crate::config::{Config, DEFAULT_GEOMETRY_ARGS, DEFAULT_MESH_ARGS};
use crate::process::CmdSpec;
use anyhow::{bail, Context, Result};
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

/// QFLUX 流程阶段
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QStage {
    Preprocess,
    Partition,
    Solve,
    Recombine,
}

impl QStage {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "preprocess" | "前处理" | "uitocore" => Some(Self::Preprocess),
            "partition" | "分区" => Some(Self::Partition),
            "solve" | "求解" => Some(Self::Solve),
            "recombine" | "后处理" | "合并" => Some(Self::Recombine),
            _ => None,
        }
    }
}

/// 解析命令行参数（支持双引号、单引号，空格分隔）
pub fn split_args(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                } else if c == '\\' && q == '"' {
                    // 仅把 \" 与 \\ 视为转义，Windows 路径中的反斜杠保持原样
                    match chars.peek().copied() {
                        Some(n) if n == '"' || n == '\\' => {
                            chars.next();
                            cur.push(n);
                        }
                        _ => cur.push('\\'),
                    }
                } else {
                    cur.push(c);
                }
            }
            None => match c {
                '"' | '\'' => {
                    quote = Some(c);
                    has_token = true;
                }
                c if c.is_whitespace() => {
                    if has_token {
                        out.push(std::mem::take(&mut cur));
                        has_token = false;
                    }
                }
                _ => {
                    cur.push(c);
                    has_token = true;
                }
            },
        }
    }
    if has_token {
        out.push(cur);
    }
    out
}

/// 占位符替换（返回完整命令行字符串）
fn render_string(template: &str, vars: &[(&str, String)]) -> String {
    let mut s = template.to_string();
    for (k, v) in vars {
        s = s.replace(&format!("{{{k}}}"), v);
    }
    s
}

/// 依据模板构造命令；若模板首项就是 exe，则作为程序名，否则程序固定为 exe
pub(crate) fn spec_from_template(
    exe: &str,
    template: &str,
    vars: &[(&str, String)],
    cwd: Option<PathBuf>,
) -> CmdSpec {
    let rendered = render_string(template, vars);
    let mut parts = split_args(&rendered);
    let program = if let Some(first) = parts.first() {
        if same_program(first, exe) {
            parts.remove(0)
        } else {
            exe.to_string()
        }
    } else {
        exe.to_string()
    };
    CmdSpec {
        program,
        args: parts,
        cwd,
        env: Vec::new(),
        windows_raw_args: None,
    }
}

fn same_program(first: &str, exe: &str) -> bool {
    let a = Path::new(first)
        .file_name()
        .map(|s| s.to_string_lossy().to_string());
    let b = Path::new(exe)
        .file_name()
        .map(|s| s.to_string_lossy().to_string());
    match (a, b) {
        (Some(a), Some(b)) => a.eq_ignore_ascii_case(&b),
        _ => false,
    }
}

/// 几何建模命令
pub fn geometry_cmd(cfg: &Config, case_dir: &Path, script: &Path) -> Result<CmdSpec> {
    if cfg.geometry.exe.trim().is_empty() {
        bail!("尚未配置几何工具可执行文件。可在聊天里说「几何工具用 FreeCAD，路径是 …」，或在设置中填写。");
    }
    // 配置的是安装目录时，自动在目录内定位真正的可执行文件
    let exe = resolve_tool_exe(cfg.geometry.exe.trim(), GEOMETRY_EXE_NAMES)?;
    let tpl = if cfg.geometry.args_template.trim().is_empty() {
        DEFAULT_GEOMETRY_ARGS
    } else {
        cfg.geometry.args_template.as_str()
    };
    let vars = vec![
        ("exe", exe.clone()),
        ("script", script.to_string_lossy().to_string()),
        ("case_dir", case_dir.to_string_lossy().to_string()),
    ];
    let mut spec = spec_from_template(&exe, tpl, &vars, Some(case_dir.to_path_buf()));
    spec.env = default_env();
    Ok(spec)
}

/// 把「目录」解析成目录内的可执行文件；已是文件则原样返回
fn resolve_tool_exe(configured: &str, names: &[&str]) -> Result<String> {
    let raw = configured.trim();
    if Path::new(raw).is_dir() {
        if let Some(found) = detect_exe(raw, names) {
            return Ok(found.to_string_lossy().to_string());
        }
        bail!(
            "配置的是目录，但其中未找到可执行文件（候选：{}）：{}\n请在设置页改选可执行文件，例如 {}\\{}",
            names.join(" / "),
            raw,
            raw,
            names.first().copied().unwrap_or("")
        );
    }
    Ok(raw.to_string())
}

/// 网格划分命令
pub fn mesh_cmd(cfg: &Config, case_dir: &Path, input: &Path, output: &Path) -> Result<CmdSpec> {
    if cfg.mesh.exe.trim().is_empty() {
        bail!(
            "尚未配置网格软件可执行文件。可在聊天里说「网格用 Gmsh，路径是 …」，或在设置中填写。"
        );
    }
    // 配的是安装目录时，自动定位目录内的 gmsh 可执行文件
    let exe = resolve_tool_exe(cfg.mesh.exe.trim(), MESH_EXE_NAMES)?;
    let tpl = if cfg.mesh.args_template.trim().is_empty() {
        DEFAULT_MESH_ARGS
    } else {
        cfg.mesh.args_template.as_str()
    };
    // Windows Gmsh 的部分发行版不能读取 Unicode 绝对路径；在工作目录内使用等价相对路径。
    let gmsh = Path::new(&exe)
        .file_stem()
        .is_some_and(|stem| stem.to_string_lossy().to_lowercase().contains("gmsh"));
    let argument_path = |path: &Path| {
        if cfg!(windows) && gmsh {
            path.strip_prefix(case_dir)
                .unwrap_or(path)
                .to_string_lossy()
                .into_owned()
        } else {
            path.to_string_lossy().into_owned()
        }
    };
    let vars = vec![
        ("exe", exe.clone()),
        ("input", argument_path(input)),
        ("output", argument_path(output)),
        ("case_dir", case_dir.to_string_lossy().to_string()),
    ];
    let mut spec = spec_from_template(&exe, tpl, &vars, Some(case_dir.to_path_buf()));
    spec.env = default_env();
    Ok(spec)
}

/// QFLUX 核心输入/输出子目录名（位于案例运行目录下）
///
/// 结构：`core/case`（核心 CASE）与 `core/data`（数据目录），
/// 与 uiToCore / partition / qcore / recombine 的三个位置参数一一对应。
pub const CORE_SUBDIR: &str = "core";

/// QFLUX 本机分区器要求至少两个进程；MPI 留空或核数设为 1 时走直串行求解。
pub fn qflux_is_serial(cfg: &Config) -> bool {
    cfg.qflux.mpi.trim().is_empty() || cfg.qflux.cores <= 1
}

/// QFLUX 各阶段命令
pub fn qflux_cmd(
    cfg: &Config,
    stage: QStage,
    case_dir: &Path,
    _case_name: &str,
    qfx: Option<&Path>,
) -> Result<CmdSpec> {
    let q = &cfg.qflux;
    if q.root.trim().is_empty() {
        // 根目录为空时允许依赖 PATH，但给出明确提示路径在命令解析失败时更有帮助
    }
    let cores = q.cores.max(1).to_string();
    let time = format!("{}", q.data_time);
    let core = case_dir.join(CORE_SUBDIR);
    let core_case = core.join("case");
    let core_data = core.join("data");
    let mut spec = match stage {
        QStage::Preprocess => {
            let qfx =
                qfx.ok_or_else(|| anyhow::anyhow!("前处理需要 .qfx 工程文件，但案例目录中未找到"))?;
            let exe = resolve_qflux_exe(&q.root, &q.ui_to_core)?;
            // uiToCore 需要三个位置参数：UI 工程 / 核心 CASE 路径 / 数据目录
            std::fs::create_dir_all(&core_case)?;
            std::fs::create_dir_all(&core_data)?;
            let mut s = CmdSpec::new(exe);
            s.args = vec![
                qfx.to_string_lossy().to_string(),
                core_case.to_string_lossy().to_string(),
                core_data.to_string_lossy().to_string(),
            ];
            s
        }
        QStage::Partition => {
            if qflux_is_serial(cfg) {
                bail!("串行 QFLUX 不调用 partition；qflux_run 会自动跳过分区阶段");
            }
            let exe = resolve_qflux_exe(&q.root, &q.partition)?;
            // 不同 QFX 工程内部名称不同，优先 SaveData.memory，否则定位唯一 memory 文件。
            let core_memory = resolve_core_memory(&core_case)?;
            let mut s = CmdSpec::new(exe);
            s.args = vec![
                "-n".into(),
                cores,
                "-t".into(),
                time,
                "-d".into(),
                core_data.to_string_lossy().to_string(),
                core_memory.to_string_lossy().to_string(),
            ];
            s
        }
        QStage::Solve => {
            let qcore = resolve_qflux_exe(&q.root, &q.qcore)?;
            let core_memory = resolve_core_memory(&core_case)?;
            let mut extra = split_args(&q.extra_solve_args);
            // -p/--partall 仅用于 MPI 分区求解；串行 qcore 直接读取 CASE。
            let mut opts: Vec<String> = if qflux_is_serial(cfg) {
                Vec::new()
            } else {
                vec!["-p".into(), "--partall".into(), "2".into()]
            };
            opts.push("-d".into());
            opts.push(core_data.to_string_lossy().to_string());
            opts.append(&mut extra);
            opts.push(core_memory.to_string_lossy().to_string());
            let mut args = opts.clone();
            let program = if qflux_is_serial(cfg) {
                qcore.clone()
            } else {
                let mut launch = vec!["-n".into(), cores, qcore];
                launch.append(&mut args);
                args = launch;
                q.mpi.trim().to_string()
            };
            let mut s = CmdSpec::new(program);
            s.args = args;
            s
        }
        QStage::Recombine => {
            if qflux_is_serial(cfg) {
                bail!("串行 QFLUX 的 qcore 直接写出结果，不调用 recombine");
            }
            let exe = resolve_qflux_exe(&q.root, &q.recombine)?;
            let core_memory = resolve_core_memory(&core_case)?;
            let mut s = CmdSpec::new(exe);
            // recombine 必须同时给出核数、数据时刻与数据目录
            s.args = vec![
                "-n".into(),
                cores,
                "-t".into(),
                time,
                "-d".into(),
                core_data.to_string_lossy().to_string(),
                core_memory.to_string_lossy().to_string(),
            ];
            s
        }
    };
    spec.cwd = Some(case_dir.to_path_buf());
    spec.env = default_env();
    Ok(wrap_env_script(spec, q.env_script.trim()))
}

/// 定位 uiToCore 实际生成的核心 CASE 文件。
///
/// 本机已验证的 QFLUX 版本会以 QFX 内部案例名生成 `<name>.memory`；
/// 部分版本或工程会生成 `SaveData.memory`，因此优先使用该固定名，
/// 否则仅接受唯一的 `.memory` 文件，避免错误地把目录传给求解器。
pub fn resolve_core_memory(core_case: &Path) -> Result<PathBuf> {
    let save_data = core_case.join("SaveData.memory");
    if save_data.is_file() {
        return Ok(save_data);
    }

    let mut memories = std::fs::read_dir(core_case)
        .with_context(|| format!("无法读取 QFLUX 核心 CASE 目录：{}", core_case.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.to_string_lossy().eq_ignore_ascii_case("memory"))
        })
        .collect::<Vec<_>>();
    memories.sort();
    match memories.as_slice() {
        [only] => Ok(only.clone()),
        [] => anyhow::bail!(
            "QFLUX 核心 CASE 目录中没有 .memory 文件：{}；请先成功运行 preprocess",
            core_case.display()
        ),
        _ => anyhow::bail!(
            "QFLUX 核心 CASE 目录中有多个 .memory 文件，无法确定计算 CASE：{}；请保留目标文件或 SaveData.memory",
            core_case.display()
        ),
    }
}

/// 在 QFLUX 安装目录中定位可执行文件（root、root/bin、root/Core，自动补 .exe）
pub fn resolve_qflux_exe(root: &str, name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("QFLUX 可执行文件名未配置");
    }
    if name.contains('/') || name.contains('\\') {
        return Ok(name.to_string());
    }
    let root = root.trim();
    if root.is_empty() {
        // 未配置根目录：交给系统 PATH 解析
        return Ok(name.to_string());
    }
    let root_path = Path::new(root);
    let mut cands: Vec<PathBuf> = Vec::new();
    for dir in [
        root_path.to_path_buf(),
        root_path.join("bin"),
        root_path.join("Core"),
    ] {
        cands.push(dir.join(name));
        if !name.to_ascii_lowercase().ends_with(".exe") {
            cands.push(dir.join(format!("{name}.exe")));
        }
    }
    for c in &cands {
        if c.is_file() {
            return Ok(c.to_string_lossy().to_string());
        }
    }
    bail!(
        "在 QFLUX 根目录 {} 下未找到 {}。已尝试：{}。请检查安装路径或可执行文件名。",
        root,
        name,
        cands
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join("；")
    )
}

/// 通过环境脚本（.bat/.sh）加载许可证与运行时环境后执行命令
pub(crate) fn wrap_env_script(spec: CmdSpec, env_script: &str) -> CmdSpec {
    if env_script.is_empty() {
        return spec;
    }
    #[cfg(windows)]
    let quote = |s: &str| format!("\"{}\"", s.replace('"', "\"\""));
    #[cfg(not(windows))]
    let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
    let args = spec
        .args
        .iter()
        .map(|a| quote(a))
        .collect::<Vec<_>>()
        .join(" ");
    let cmdline = format!("{} {}", quote(&spec.program), args);

    #[cfg(windows)]
    {
        let mut s = CmdSpec::new("cmd.exe");
        let command = format!("call {} && {cmdline}", quote(env_script));
        // cmd /S /C 去除最外层引号；raw_arg 保留内部路径引号，关闭延迟变量展开。
        s.windows_raw_args = Some(format!("/D /V:OFF /S /C \"{command}\""));
        s.args = vec!["/D".into(), "/S".into(), "/C".into(), command];
        s.cwd = spec.cwd;
        s.env = spec.env;
        s
    }
    #[cfg(not(windows))]
    {
        let mut s = CmdSpec::new("bash");
        s.args = vec![
            "-lc".into(),
            format!("source {} && {cmdline}", quote(env_script)),
        ];
        s.cwd = spec.cwd;
        s.env = spec.env;
        s
    }
}

/// 统一 UTF-8 输出，减少中文乱码
fn default_env() -> Vec<(String, String)> {
    vec![
        ("PYTHONIOENCODING".into(), "utf-8".into()),
        ("PYTHONUTF8".into(), "1".into()),
    ]
}

/// 在目录中查找第一个指定后缀的文件（不递归）
pub fn find_first(dir: &Path, exts: &[&str]) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let ext = p
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if exts.iter().any(|e| e.eq_ignore_ascii_case(&ext)) {
            // 优先短文件名，保证结果稳定
            match &best {
                Some(b) if b.file_name() <= p.file_name() => {}
                _ => best = Some(p),
            }
        }
    }
    best
}

// ---------------------------------------------------------------------------
// .qfx 工程解包（本机 QFLUX 的 .qfx 实际是未压缩 tar 归档）
// ---------------------------------------------------------------------------

/// 判断文件是否为 tar 归档：ustar 魔数位于第 257 字节起。
fn is_tar_archive(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; 512];
    if file.read_exact(&mut header).is_err() {
        return false;
    }
    &header[257..262] == b"ustar" || &header[257..265] == b"ustar\x0000"
}

/// 把 .qfx 输入统一转换为 uiToCore 可接受的工程目录。
///
/// - 输入是目录：原样返回；
/// - 输入是 tar 归档（实测 .qfx 格式）：解包到 `dest` 并返回该目录；
/// - 其他格式：原样返回，保持旧行为（由 uiToCore 自行判断）。
pub fn unpack_qfx_if_archive(input: &Path, dest: &Path) -> Result<PathBuf> {
    if input.is_dir() {
        return Ok(input.to_path_buf());
    }
    if !is_tar_archive(input) {
        return Ok(input.to_path_buf());
    }
    if dest.exists() {
        std::fs::remove_dir_all(dest)
            .with_context(|| format!("清理旧解包目录失败：{}", dest.display()))?;
    }
    std::fs::create_dir_all(dest)
        .with_context(|| format!("创建解包目录失败：{}", dest.display()))?;
    let file = File::open(input)
        .with_context(|| format!("打开 .qfx 工程失败：{}", input.display()))?;
    let mut reader = BufReader::new(file);
    extract_tar(&mut reader, dest)
        .with_context(|| format!("解包 .qfx 工程失败：{}", input.display()))?;
    Ok(dest.to_path_buf())
}

/// 最小 ustar 解包器：支持普通文件、目录、GNU 长文件名与 PAX 扩展头。
/// 只读取需要的字段，不依赖外部解压工具，保证 Windows 下开箱可用。
fn extract_tar<R: Read>(reader: &mut R, dest: &Path) -> Result<()> {
    let mut pending_name: Option<String> = None;
    let mut header = [0u8; 512];
    loop {
        // 读到文件尾或全零块表示归档结束
        match reader.read_exact(&mut header) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(error) => return Err(error).context("读取 tar 头失败"),
        }
        if header.iter().all(|byte| *byte == 0) {
            break;
        }
        let size = parse_tar_number(&header[124..136])?;
        let typeflag = header[156];
        let blocks = size / 512 + if size % 512 == 0 { 0 } else { 1 };

        // 扩展头：PAX 记录 path=，GNU 记录长文件名
        if matches!(typeflag, b'x' | b'g' | b'L' | b'K') {
            let mut data = vec![0u8; size as usize];
            reader.read_exact(&mut data).context("读取 tar 扩展头失败")?;
            skip_bytes(reader, blocks * 512 - size)?;
            if typeflag == b'L' {
                let name = String::from_utf8_lossy(&data);
                pending_name = Some(name.trim_end_matches('\0').to_string());
            } else if typeflag == b'x' {
                if let Some(path) = pax_path(&data) {
                    pending_name = Some(path);
                }
            }
            continue;
        }

        let name = tar_entry_name(&header, pending_name.take());
        match typeflag {
            b'5' => {
                if let Some(target) = safe_join(dest, &name)? {
                    std::fs::create_dir_all(&target)
                        .with_context(|| format!("创建目录失败：{}", target.display()))?;
                }
                skip_bytes(reader, blocks * 512)?;
            }
            b'0' | 0 => {
                match safe_join(dest, &name)? {
                    Some(target) => {
                        if let Some(parent) = target.parent() {
                            std::fs::create_dir_all(parent)?;
                        }
                        let mut out = File::create(&target)
                            .with_context(|| format!("写入文件失败：{}", target.display()))?;
                        copy_exact(reader, &mut out, size)?;
                        out.flush().ok();
                        // 跳过 512 字节对齐填充
                        skip_bytes(reader, blocks * 512 - size)?;
                    }
                    None => skip_bytes(reader, blocks * 512)?,
                }
            }
            // 符号链接、硬链接、设备文件等一律跳过，避免越界写入
            _ => skip_bytes(reader, blocks * 512)?,
        }
    }
    Ok(())
}

/// 解析 tar 数字字段（八进制为主，兼容 base-256 编码）
fn parse_tar_number(bytes: &[u8]) -> Result<u64> {
    if bytes.first().is_some_and(|byte| byte & 0x80 != 0) {
        let mut value: u64 = 0;
        for byte in &bytes[1..] {
            value = (value << 8) | u64::from(*byte);
        }
        return Ok(value);
    }
    let text = bytes
        .iter()
        .take_while(|byte| **byte != 0)
        .map(|byte| *byte as char)
        .collect::<String>();
    let text = text.trim();
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8).with_context(|| format!("非法 tar 数字字段：{text}"))
}

/// 读取以 NUL 结尾的定长字符串
fn cstr(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).trim().to_string()
}

/// 组合 ustar 的 name/prefix，或使用扩展头给出的长文件名
fn tar_entry_name(header: &[u8; 512], pending: Option<String>) -> String {
    if let Some(name) = pending {
        return name;
    }
    let name = cstr(&header[0..100]);
    let prefix = cstr(&header[345..500]);
    if prefix.is_empty() {
        name
    } else {
        format!("{prefix}/{name}")
    }
}

/// 从 PAX 扩展头中提取 path 记录
fn pax_path(data: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(data);
    for record in text.lines() {
        if let Some((_, kv)) = record.split_once(' ') {
            if let Some(path) = kv.strip_prefix("path=") {
                return Some(path.to_string());
            }
        }
    }
    None
}

/// 归一化归档内路径并拒绝越界写入
fn safe_join(base: &Path, name: &str) -> Result<Option<PathBuf>> {
    let normalized = name.replace('\\', "/");
    let normalized = normalized.trim_start_matches("./");
    if normalized.is_empty() {
        return Ok(None);
    }
    let mut target = base.to_path_buf();
    for part in normalized.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." || part.contains(':') {
            bail!("QFX 归档包含非法路径，已拒绝解包：{name}");
        }
        target.push(part);
    }
    Ok(Some(target))
}

/// 精确拷贝 `len` 字节
fn copy_exact<R: Read, W: Write>(reader: &mut R, writer: &mut W, len: u64) -> Result<()> {
    let mut remaining = len;
    let mut buffer = [0u8; 64 * 1024];
    while remaining > 0 {
        let chunk = remaining.min(buffer.len() as u64) as usize;
        reader
            .read_exact(&mut buffer[..chunk])
            .context("tar 数据提前结束")?;
        writer.write_all(&buffer[..chunk])?;
        remaining -= chunk as u64;
    }
    Ok(())
}

/// 跳过 `len` 字节
fn skip_bytes<R: Read>(reader: &mut R, len: u64) -> Result<()> {
    let mut sink = std::io::sink();
    copy_exact(reader, &mut sink, len)
}

// ---------------------------------------------------------------------------
// 路径自动关联（选中目录即可自动找到可执行文件）
// ---------------------------------------------------------------------------
/// 几何建模候选可执行文件名（按优先级）
pub const GEOMETRY_EXE_NAMES: &[&str] = &[
    "freecadcmd.exe",
    "FreeCADCmd.exe",
    "freecadcmd",
    "freecad.exe",
    "FreeCAD.exe",
    "freecad",
];

/// 网格软件候选可执行文件名（按优先级）
pub const MESH_EXE_NAMES: &[&str] = &["gmsh.exe", "gmsh"];

/// 在用户选中的路径里定位可执行文件
///
/// - 选中文件：直接返回该文件
/// - 选中目录：依次在本目录、本目录/bin、一级子目录及其 bin 中按候选名查找（大小写不敏感）
pub fn detect_exe(path: &str, names: &[&str]) -> Option<PathBuf> {
    let p = Path::new(path.trim());
    if p.is_file() {
        return Some(p.to_path_buf());
    }
    if !p.is_dir() {
        return None;
    }
    let mut dirs = vec![p.to_path_buf(), p.join("bin")];
    if let Ok(entries) = std::fs::read_dir(p) {
        for e in entries.flatten() {
            let sub = e.path();
            if sub.is_dir() {
                dirs.push(sub.clone());
                dirs.push(sub.join("bin"));
            }
        }
    }
    for dir in &dirs {
        if !dir.is_dir() {
            continue;
        }
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
        // Windows 下大小写不敏感兜底：直接比对目录项
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                if !e.path().is_file() {
                    continue;
                }
                let fname = e.file_name().to_string_lossy().to_string();
                if names.iter().any(|n| fname.eq_ignore_ascii_case(n)) {
                    return Some(e.path());
                }
            }
        }
    }
    None
}

/// QFLUX 命令自动探测结果（均为去掉 .exe 的文件名，供 resolve_qflux_exe 再补扩展名）
#[derive(Clone, Debug, Default)]
pub struct QFluxDetect {
    pub ui_to_core: Option<String>,
    pub partition: Option<String>,
    pub qcore: Option<String>,
    pub recombine: Option<String>,
    /// 许可证 / 运行时环境脚本（.bat / .sh）
    pub env_script: Option<String>,
}

impl QFluxDetect {
    /// 是否至少探测到一个阶段命令
    pub fn any(&self) -> bool {
        self.ui_to_core.is_some()
            || self.partition.is_some()
            || self.qcore.is_some()
            || self.recombine.is_some()
    }
}

/// 在 QFLUX 安装目录中探测各阶段可执行文件与环境脚本
pub fn detect_qflux(root: &str) -> QFluxDetect {
    let mut out = QFluxDetect::default();
    let root_path = Path::new(root.trim());
    if !root_path.is_dir() {
        return out;
    }
    let dirs = [
        root_path.to_path_buf(),
        root_path.join("bin"),
        root_path.join("Core"),
    ];
    let mut stems: Vec<String> = Vec::new();
    for dir in &dirs {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for e in entries.flatten() {
                let p = e.path();
                if !p.is_file() {
                    continue;
                }
                let ext = p
                    .extension()
                    .map(|x| x.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                if ext == "exe" || ext.is_empty() {
                    if let Some(stem) = p.file_stem() {
                        stems.push(stem.to_string_lossy().to_string());
                    }
                } else if (ext == "bat" || ext == "sh") && out.env_script.is_none() {
                    out.env_script = Some(p.to_string_lossy().to_string());
                }
            }
        }
    }
    let find = |want: &str| -> Option<String> {
        stems
            .iter()
            .find(|s| s.trim().eq_ignore_ascii_case(want))
            .cloned()
    };
    out.ui_to_core = find("uiToCore");
    out.partition = find("partition");
    out.qcore = find("qcore");
    out.recombine = find("recombine");
    out
}

// ==================== 自动关联（免手填路径） ====================

/// 常见软件安装根目录（Windows 优先，其他平台回退到 /opt 等）
fn install_bases() -> Vec<PathBuf> {
    let mut bases: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        for key in ["ProgramFiles", "ProgramFiles(x86)", "ProgramW6432"] {
            if let Ok(v) = std::env::var(key) {
                if !v.trim().is_empty() {
                    bases.push(PathBuf::from(v));
                }
            }
        }
        if let Ok(v) = std::env::var("LOCALAPPDATA") {
            bases.push(PathBuf::from(v).join("Programs"));
        }
        if let Ok(v) = std::env::var("ProgramData") {
            bases.push(PathBuf::from(v));
        }
        // 自建安装目录（如 D:\CFD_Tools）不在 Program Files 下：把各磁盘根也纳入候选
        for letter in b'C'..=b'Z' {
            let root = PathBuf::from(format!("{}:\\", letter as char));
            if root.is_dir() {
                bases.push(root);
            }
        }
    }
    #[cfg(not(windows))]
    {
        bases.push(PathBuf::from("/opt"));
        bases.push(PathBuf::from("/usr/local"));
    }
    bases
}

/// 在给定根目录的一级子目录里按关键字匹配安装目录，再定位可执行文件
fn detect_in_bases(bases: &[PathBuf], keywords: &[&str], names: &[&str]) -> Option<PathBuf> {
    for base in bases {
        let Ok(entries) = std::fs::read_dir(base) else {
            continue;
        };
        for e in entries.flatten() {
            let dir = e.path();
            if !dir.is_dir() {
                continue;
            }
            let dname = e.file_name().to_string_lossy().to_ascii_lowercase();
            if keywords.iter().any(|k| dname.contains(k)) {
                if let Some(hit) = detect_exe(&dir.to_string_lossy(), names) {
                    return Some(hit);
                }
            }
        }
    }
    // 二级：磁盘根下的一级目录名不含关键字时再下钻一层（如 D:\CFD_Tools\gmsh-4.14.1）
    for base in bases.iter().filter(|b| b.parent().is_none()) {
        let Ok(entries) = std::fs::read_dir(base) else {
            continue;
        };
        for e in entries.flatten() {
            let dir = e.path();
            if !dir.is_dir() {
                continue;
            }
            let dname = e.file_name().to_string_lossy().to_ascii_lowercase();
            // 跳过系统目录，避免无谓的遍历开销
            if matches!(
                dname.as_str(),
                "windows"
                    | "users"
                    | "programdata"
                    | "$recycle.bin"
                    | "system volume information"
                    | "recovery"
            ) {
                continue;
            }
            let Ok(subs) = std::fs::read_dir(&dir) else {
                continue;
            };
            for sub in subs.flatten() {
                let sdir = sub.path();
                if !sdir.is_dir() {
                    continue;
                }
                let sname = sub.file_name().to_string_lossy().to_ascii_lowercase();
                if keywords.iter().any(|k| sname.contains(k)) {
                    if let Some(hit) = detect_exe(&sdir.to_string_lossy(), names) {
                        return Some(hit);
                    }
                }
            }
        }
    }
    None
}

/// 从系统 PATH 中查找可执行文件
pub fn detect_on_path(names: &[&str]) -> Option<PathBuf> {
    let Some(path) = std::env::var_os("PATH") else {
        return None;
    };
    for dir in std::env::split_paths(&path) {
        for name in names {
            let cand = dir.join(name);
            if cand.is_file() {
                return Some(cand);
            }
        }
    }
    None
}

/// 自动关联外部工具：先扫常见安装目录，再回退 PATH
pub fn autodetect_exe(names: &[&str], keywords: &[&str]) -> Option<PathBuf> {
    detect_in_bases(&install_bases(), keywords, names).or_else(|| detect_on_path(names))
}

/// 自动关联 QFLUX 安装根目录（要求目录内至少能探测到一个阶段命令）
pub fn autodetect_qflux_root() -> Option<PathBuf> {
    for base in install_bases() {
        let Ok(entries) = std::fs::read_dir(&base) else {
            continue;
        };
        for e in entries.flatten() {
            let dir = e.path();
            if !dir.is_dir() {
                continue;
            }
            let dname = e.file_name().to_string_lossy().to_ascii_lowercase();
            if !dname.contains("qflux") {
                continue;
            }
            if detect_qflux(&dir.to_string_lossy()).any() {
                return Some(dir);
            }
            // 安装包常见的二级目录（如 Program Files\QFLUX\QFLUX-2024）
            if let Ok(subs) = std::fs::read_dir(&dir) {
                for sub in subs.flatten() {
                    let sdir = sub.path();
                    if sdir.is_dir() && detect_qflux(&sdir.to_string_lossy()).any() {
                        return Some(sdir);
                    }
                }
            }
        }
    }
    None
}

/// 启动或进入设置时自动补齐外部工具路径；返回是否有字段被更新
///
/// 仅在现有路径无法定位可执行文件时才覆盖，用户手动指定的有效路径不会被改动。
pub fn autodetect_config(cfg: &mut Config) -> bool {
    let mut changed = false;

    if detect_exe(&cfg.geometry.exe, GEOMETRY_EXE_NAMES).is_none() {
        if let Some(p) = autodetect_exe(GEOMETRY_EXE_NAMES, &["freecad"]) {
            cfg.geometry.exe = p.to_string_lossy().to_string();
            changed = true;
        }
    }
    if detect_exe(&cfg.mesh.exe, MESH_EXE_NAMES).is_none() {
        if let Some(p) = autodetect_exe(MESH_EXE_NAMES, &["gmsh"]) {
            cfg.mesh.exe = p.to_string_lossy().to_string();
            changed = true;
        }
    }
    if !detect_qflux(&cfg.qflux.root).any() {
        if let Some(root) = autodetect_qflux_root() {
            cfg.qflux.root = root.to_string_lossy().to_string();
            let det = detect_qflux(&cfg.qflux.root);
            let slots = [
                (&mut cfg.qflux.ui_to_core, det.ui_to_core),
                (&mut cfg.qflux.partition, det.partition),
                (&mut cfg.qflux.qcore, det.qcore),
                (&mut cfg.qflux.recombine, det.recombine),
            ];
            for (slot, val) in slots {
                if let Some(v) = val {
                    if *slot != v {
                        *slot = v;
                    }
                }
            }
            if cfg.qflux.env_script.trim().is_empty() {
                if let Some(s) = det.env_script {
                    cfg.qflux.env_script = s;
                }
            }
            changed = true;
        }
    }
    // 产物校验直接用系统 Python，避免再让用户选 exe
    if cfg.qflux.check_exe.trim().is_empty() {
        if let Some(p) = detect_on_path(&["python.exe", "python", "python3"]).or_else(|| {
            autodetect_exe(&["python.exe", "python"], &["python"])
        }) {
            cfg.qflux.check_exe = p.to_string_lossy().to_string();
            changed = true;
        }
    }

    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_args_basic() {
        assert_eq!(split_args("a b  c"), vec!["a", "b", "c"]);
        assert_eq!(
            split_args("\"C:\\my tools\\gmsh.exe\" -3"),
            vec!["C:\\my tools\\gmsh.exe", "-3"]
        );
        assert_eq!(split_args("'x y' z"), vec!["x y", "z"]);
        assert!(split_args("   ").is_empty());
    }

    #[test]
    fn template_keeps_quoted_path() {
        let exe = r"C:\Program Files\FreeCAD\bin\freecadcmd.exe";
        let tpl = "\"{exe}\" \"{script}\"";
        let vars = vec![
            ("exe", exe.to_string()),
            ("script", "C:\\cases\\a b\\geo.py".to_string()),
        ];
        let spec = spec_from_template(exe, tpl, &vars, None);
        assert_eq!(spec.program, exe);
        assert_eq!(spec.args, vec!["C:\\cases\\a b\\geo.py"]);
    }

    #[test]
    fn resolve_exe_finds_bin() {
        let dir = std::env::temp_dir().join(format!("qfa-test-{}", std::process::id()));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let exe = bin.join(if cfg!(windows) { "qcore.exe" } else { "qcore" });
        std::fs::write(&exe, b"").unwrap();
        let got = resolve_qflux_exe(dir.to_str().unwrap(), "qcore").unwrap();
        assert!(got.ends_with(if cfg!(windows) { "qcore.exe" } else { "qcore" }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_directory_to_exe() {
        let dir = std::env::temp_dir().join(format!("qfa-geo-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("FreeCADCmd.exe");
        std::fs::write(&exe, b"").unwrap();
        let got = resolve_tool_exe(dir.to_str().unwrap(), GEOMETRY_EXE_NAMES).unwrap();
        // Windows 大小写不敏感，返回名可能是候选里的任意大小写
        let name = std::path::Path::new(&got)
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_lowercase();
        assert_eq!(name, "freecadcmd.exe");
        assert!(std::path::Path::new(&got).is_file());
        // 已经是文件时保持原样
        let got = resolve_tool_exe(&exe.to_string_lossy(), GEOMETRY_EXE_NAMES).unwrap();
        assert_eq!(got, exe.to_string_lossy());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn stage_parse() {
        assert_eq!(QStage::parse("solve"), Some(QStage::Solve));
        assert_eq!(QStage::parse("后处理"), Some(QStage::Recombine));
        assert_eq!(QStage::parse("unknown"), None);
    }

    /// 本机 QFLUX 把核心程序放在安装目录的 Core/ 下
    #[test]
    fn resolve_exe_finds_core_subdir() {
        let dir = std::env::temp_dir().join(format!("qfa-core-exe-{}", std::process::id()));
        let core = dir.join("Core");
        std::fs::create_dir_all(&core).unwrap();
        let exe = core.join(if cfg!(windows) { "qcore.exe" } else { "qcore" });
        std::fs::write(&exe, b"").unwrap();
        let got = resolve_qflux_exe(dir.to_str().unwrap(), "qcore").unwrap();
        assert!(got.starts_with(core.to_string_lossy().as_ref()), "{got}");
        let detected = detect_qflux(dir.to_str().unwrap());
        assert_eq!(detected.qcore.as_deref(), Some("qcore"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 优先使用固定名；否则接受 QFX 内部名称对应的唯一 .memory 文件。
    #[test]
    fn resolves_save_data_or_unique_case_memory() {
        let dir = std::env::temp_dir().join(format!("qfa-memory-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let internal_name = dir.join("cylinder_demo.memory");
        std::fs::write(&internal_name, b"case").unwrap();
        assert_eq!(resolve_core_memory(&dir).unwrap(), internal_name);

        std::fs::write(dir.join("other.MEMORY"), b"case").unwrap();
        assert!(resolve_core_memory(&dir).is_err(), "多个候选应拒绝猜测");

        let save_data = dir.join("SaveData.memory");
        std::fs::write(&save_data, b"case").unwrap();
        assert_eq!(resolve_core_memory(&dir).unwrap(), save_data);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 各阶段必须带齐 QFLUX 命令行要求的位置参数与选项
    #[test]
    fn qflux_cmd_passes_core_paths_and_required_options() {
        let base = std::env::temp_dir().join(format!("qfa-core-cmd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("install");
        let core = root.join("Core");
        std::fs::create_dir_all(&core).unwrap();
        for name in ["uiToCore", "partition", "qcore", "recombine"] {
            std::fs::write(core.join(format!("{name}.exe")), b"").unwrap();
        }
        let case = base.join("case");
        std::fs::create_dir_all(&case).unwrap();
        let qfx = case.join("demo.qfx");
        std::fs::write(&qfx, b"x").unwrap();
        let core_case = case.join(CORE_SUBDIR).join("case");
        std::fs::create_dir_all(&core_case).unwrap();
        let core_memory = core_case.join("cylinder_demo.memory");
        std::fs::write(&core_memory, b"case").unwrap();

        let mut cfg = Config::default();
        cfg.qflux.root = root.to_string_lossy().to_string();
        cfg.qflux.cores = 4;
        cfg.qflux.data_time = 0.0;

        let spec = qflux_cmd(&cfg, QStage::Preprocess, &case, "demo", Some(&qfx)).unwrap();
        assert_eq!(spec.args.len(), 3, "uiToCore 需要 3 个位置参数");
        assert!(spec.args[1].replace('\\', "/").ends_with("core/case"));
        assert!(spec.args[2].replace('\\', "/").ends_with("core/data"));

        let spec = qflux_cmd(&cfg, QStage::Partition, &case, "demo", None).unwrap();
        assert_eq!(spec.args[0], "-n");
        assert_eq!(spec.args[1], "4");
        assert_eq!(spec.args[2], "-t");
        assert_eq!(spec.args[4], "-d");
        assert!(
            spec.args[6]
                .replace('\\', "/")
                .ends_with("core/case/cylinder_demo.memory"),
            "CASE 参数必须是 memory 文件：{}",
            spec.args[6]
        );

        let mut timed_cfg = cfg.clone();
        timed_cfg.qflux.data_time = 2.75;
        let timed_partition =
            qflux_cmd(&timed_cfg, QStage::Partition, &case, "demo", None).unwrap();
        let timed_recombine =
            qflux_cmd(&timed_cfg, QStage::Recombine, &case, "demo", None).unwrap();
        assert_eq!(timed_partition.args[3], "2.75");
        assert_eq!(timed_recombine.args[3], "2.75");

        let spec = qflux_cmd(&cfg, QStage::Solve, &case, "demo", None).unwrap();
        assert_eq!(spec.program, "mpiexec");
        assert_eq!(spec.args[0], "-n");
        assert_eq!(spec.args[1], "4");
        let core_name = spec.args.last().unwrap().replace('\\', "/");
        assert!(core_name.ends_with("core/case/cylinder_demo.memory"));
        let case_arg = spec.args.len() - 1;
        let partall = spec.args.iter().position(|arg| arg == "--partall").unwrap();
        let data = spec.args.iter().position(|arg| arg == "-d").unwrap();
        assert!(
            partall < case_arg && data < case_arg,
            "qcore 选项必须在 CASE 之前"
        );

        let spec = qflux_cmd(&cfg, QStage::Recombine, &case, "demo", None).unwrap();
        assert_eq!(spec.args.len(), 7, "recombine 需要 -n/-t/-d 与 CASE");
        assert!(spec.args[6]
            .replace('\\', "/")
            .ends_with("core/case/cylinder_demo.memory"));

        // 单核或 MPI 留空时，qcore 直接读取 CASE，不应带并行开关。
        let mut serial_cfg = cfg.clone();
        serial_cfg.qflux.cores = 1;
        let save_data = core_case.join("SaveData.memory");
        std::fs::write(&save_data, b"save case").unwrap();
        let spec = qflux_cmd(&serial_cfg, QStage::Solve, &case, "demo", None).unwrap();
        assert!(spec.program.ends_with("qcore.exe"));
        assert_eq!(spec.args.len(), 3);
        assert_eq!(spec.args[0], "-d");
        assert!(!spec
            .args
            .iter()
            .any(|arg| arg == "-p" || arg == "--partall"));
        assert!(spec.args[2]
            .replace('\\', "/")
            .ends_with("core/case/SaveData.memory"));
        assert!(qflux_cmd(&serial_cfg, QStage::Partition, &case, "demo", None).is_err());
        assert!(qflux_cmd(&serial_cfg, QStage::Recombine, &case, "demo", None).is_err());

        let _ = std::fs::remove_dir_all(&base);
    }
}
