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
    // 只接受真正的环境脚本；指向求解器启动器（如 run_emag_solver.bat）时跳过，
    // 否则会在目标命令前多起一个求解进程或直接因缺参退出。
    let env = usable_env_script(q.env_script.trim()).unwrap_or("");
    Ok(wrap_env_script(spec, env))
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
/// 供 agent 门禁复用，确认 .qfx 是真实工程而非纯文本占位文件。
pub(crate) fn is_tar_archive(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut header = [0u8; 512];
    if file.read_exact(&mut header).is_err() {
        return false;
    }
    &header[257..262] == b"ustar" || &header[257..265] == b"ustar\x0000"
}

/// 新版 TF-QFLUX 项目是 HDF5，CGNS 也使用 HDF5，不能只检查文件头。
/// 只探测首个元数据区内的项目清单；网格/求解验收仍由独立回读完成。
pub(crate) fn is_qflux_hdf_project(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else { return false };
    let mut magic = [0u8; 8];
    if file.read_exact(&mut magic).is_err() || &magic != b"\x89HDF\r\n\x1a\n" {
        return false;
    }
    let mut buf = Vec::new();
    if file.take(64 * 1024).read_to_end(&mut buf).is_err() { return false; }
    // 用完整 JSON 对象识别厂商、产品及实际网格/工况，避免把普通 HDF5 当作工程。
    for (i, _) in buf.iter().enumerate().filter(|(_, b)| **b == b'{').take(32) {
        let mut values = serde_json::Deserializer::from_slice(&buf[i..]).into_iter::<serde_json::Value>();
        let Some(Ok(value)) = values.next() else { continue };
        let has_list = |key: &str| value[key].as_array().is_some_and(|list| {
            list.iter().any(|v| v.as_str().is_some_and(|s| s.ends_with(".json")))
        });
        if value["company"] == "TENFONG"
            && value["product"].as_str().is_some_and(|s| s.eq_ignore_ascii_case("QFlux"))
            && has_list("mesh") && has_list("case")
        {
            return true;
        }
    }
    false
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
        // 512 字节对齐后的实际占用，用 checked 运算拒绝溢出的声明长度。
        let blocks = size.checked_add(511).context("tar 记录长度溢出")? / 512;
        let padded = blocks.checked_mul(512).context("tar 记录长度溢出")?;

        // 扩展头：PAX 记录 path=，GNU 记录长文件名
        if matches!(typeflag, b'x' | b'g' | b'L' | b'K') {
            // 扩展头只承载一两条元数据，超过 1 MiB 一律视为畸形。
            const MAX_EXT_HEADER: u64 = 1024 * 1024;
            if size > MAX_EXT_HEADER {
                bail!("tar 扩展头异常过大：{size} 字节");
            }
            let mut data = vec![0u8; size as usize];
            reader.read_exact(&mut data).context("读取 tar 扩展头失败")?;
            skip_bytes(reader, padded - size)?;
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
                skip_bytes(reader, padded)?;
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
                        skip_bytes(reader, padded - size)?;
                    }
                    None => skip_bytes(reader, padded)?,
                }
            }
            // 符号链接、硬链接、设备文件等一律跳过，避免越界写入
            _ => skip_bytes(reader, padded)?,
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

/// 为只探测 `QFlux.exe` 的旧启动器创建兼容入口。
///
/// 部分安装包只提供 `TF-QFLUX.exe`，而 MCP 侧车与旧启动器按 `QFlux.exe` 探测，
/// 导致「软件已安装但宿主列表为空」。优先建硬链接（不占额外空间），
/// 失败时回退复制；目标已存在直接返回说明，源文件缺失给出明确错误。
pub fn ensure_qflux_entry(root: &str) -> Result<String> {
    let dir = Path::new(root.trim());
    if !dir.is_dir() {
        bail!("安装目录不存在：{}", dir.display());
    }
    let target = dir.join("QFlux.exe");
    if target.exists() {
        return Ok(format!("QFlux.exe 已存在，无需创建：{}", target.display()));
    }
    let source = dir.join("TF-QFLUX.exe");
    if !source.is_file() {
        bail!(
            "未找到 TF-QFLUX.exe，无法创建 QFlux.exe 别名：{}",
            dir.display()
        );
    }
    match std::fs::hard_link(&source, &target) {
        Ok(()) => Ok(format!(
            "已创建硬链接 QFlux.exe → TF-QFLUX.exe：{}",
            target.display()
        )),
        Err(link_error) => std::fs::copy(&source, &target)
            .map(|_| {
                format!(
                    "硬链接不可用（{link_error}），已复制为 QFlux.exe：{}",
                    target.display()
                )
            })
            .map_err(|copy_error| {
                anyhow::anyhow!(
                    "创建 QFlux.exe 失败：硬链接错误 {link_error}；复制错误 {copy_error}"
                )
            }),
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
    let mut scripts: Vec<PathBuf> = Vec::new();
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
                } else if ext == "bat" || ext == "sh" {
                    scripts.push(p);
                }
            }
        }
    }
    out.env_script = pick_env_script(&scripts).map(|p| p.to_string_lossy().to_string());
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

/// 环境脚本命名优先级：setvars > env/environment > setup/license > 其它中性脚本。
/// 返回 None 表示疑似求解器启动脚本，不作为「命令前置环境」自动填入。
fn env_script_rank(path: &Path) -> Option<u8> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if name.contains("setvars") {
        return Some(0);
    }
    if name.contains("env") {
        return Some(1);
    }
    if name.contains("setup") || name.contains("license") {
        return Some(2);
    }
    const LAUNCHERS: [&str; 6] = ["run", "solver", "emag", "mpi", "launch", "start"];
    // 按词元匹配启动器：`run_emag_solver.bat` 命中，而 `runtime.sh` 这类环境脚本不误判。
    let stem = name.rsplit_once('.').map(|(stem, _)| stem).unwrap_or(&name);
    let tokens = stem
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|token| !token.is_empty())
        .collect::<Vec<_>>();
    if tokens.iter().any(|token| LAUNCHERS.contains(token)) {
        return None;
    }
    Some(3)
}

/// 从安装目录内的脚本中挑选环境脚本：优先 setvars/env/setup，跳过求解器启动脚本；
/// 同等优先级按路径排序，保证结果稳定。
fn pick_env_script(scripts: &[PathBuf]) -> Option<PathBuf> {
    scripts
        .iter()
        .filter_map(|path| env_script_rank(path).map(|rank| (rank, path)))
        .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)))
        .map(|(_, path)| path.clone())
}

/// 用户配置的环境脚本是否可安全前置执行。
///
/// 历史配置误把 `Core\run_emag_solver.bat` 填进 env_script，校验器 `call` 它会因缺参
/// 直接 `exit /b 2`，Python 校验根本不会执行。因此只有通过命名白名单的脚本才前置。
pub fn usable_env_script(script: &str) -> Option<&str> {
    let text = script.trim();
    if text.is_empty() {
        return None;
    }
    env_script_rank(Path::new(text)).map(|_| text)
}

// ==================== 结果校验运行时探测 ====================
//
// 目标：不要求用户手填 check_exe。按以下优先级自动探测，且 minor 版本必须与
// QFLUX 安装目录 `python3X.dll` 完全一致（qfxPyApi 的 pyd 绑定该版本）：
//   P0 `<QFLUX根>\pyQFlux.exe`                      厂商启动器，天然匹配
//   P1 `<QFLUX根>\python.exe` 或 `<QFLUX根>\Python*\python.exe`
//   P2 `<助手目录>\runtime\pythonXY\python.exe`     随包内置的 embeddable
//   P3 PATH 中的 python（版本必须匹配）
//   P4 未找到：保持为空并提示，不做猜测

/// 解释器类型：pyQFlux 需要 `file` 子命令，普通 python 直接执行脚本。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeKind {
    /// QFLUX 自带启动器：`pyQFlux.exe file <script>`
    PyQFlux,
    /// 标准 CPython：`python.exe <script>`
    Python,
}

impl RuntimeKind {
    /// 与解释器类型配套的参数模板；check_exe 与模板必须成对写入。
    pub fn args_template(self) -> &'static str {
        match self {
            Self::PyQFlux => "\"{exe}\" file \"{script}\"",
            Self::Python => "\"{exe}\" \"{script}\"",
        }
    }
}

/// 探测到的校验运行时
#[derive(Clone, Debug)]
pub struct RuntimeCandidate {
    pub exe: PathBuf,
    pub kind: RuntimeKind,
    /// 解释器 minor 版本（如 "3.8"）；无法从 DLL 判断时为 None
    pub version: Option<String>,
    /// 来源说明，写入设置页提示便于排查
    pub source: String,
}

/// 探测结果：candidate 为空时 notes 依次记录尝试位置与拒绝原因
#[derive(Clone, Debug, Default)]
pub struct RuntimeProbe {
    /// 由安装目录 `python3X.dll` 推导出的目标版本
    pub required: Option<String>,
    pub candidate: Option<RuntimeCandidate>,
    pub notes: Vec<String>,
}

/// 读取目录内 `python3X.dll` 的版本（python38.dll → "3.8"）。
///
/// 必须忽略稳定 ABI 桩 `python3.dll`，否则会把版本误判成 "3."。
pub fn python_minor_in_dir(dir: &Path) -> Option<String> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(u32, String)> = None;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        let Some(rest) = name.strip_prefix("python3") else {
            continue;
        };
        let Some(digits) = rest.strip_suffix(".dll") else {
            continue;
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(minor) = digits.parse::<u32>() else {
            continue;
        };
        // 多版本共存时取最高版本，作为当前安装的目标 ABI
        if best.as_ref().map_or(true, |(seen, _)| minor > *seen) {
            best = Some((minor, format!("3.{minor}")));
        }
    }
    best.map(|(_, version)| version)
}

/// 解释器自身的版本：先看同目录，再看上一级（venv 场景 DLL 位于基础安装目录）。
fn exe_python_minor(exe: &Path) -> Option<String> {
    let dir = exe.parent()?;
    python_minor_in_dir(dir).or_else(|| dir.parent().and_then(python_minor_in_dir))
}

/// 内置运行时目录名（runtime\python38）兜底解析版本
fn dir_name_minor(dir: &Path) -> Option<String> {
    let name = dir.file_name()?.to_string_lossy().to_ascii_lowercase();
    let digits = name.strip_prefix("python3")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(format!("3.{digits}"))
}

/// 校验解释器版本是否与 QFLUX 安装一致
fn version_matches(required: &Option<String>, actual: &Option<String>) -> Result<(), String> {
    match (required, actual) {
        (Some(need), Some(have)) if need != have => {
            Err(format!("版本不匹配（需要 Python {need}，实际 {have}）"))
        }
        (Some(need), None) => Err(format!(
            "无法确认解释器版本（需要 Python {need}，未找到同名 python3X.dll）"
        )),
        _ => Ok(()),
    }
}

/// 依据解释器名称推断参数模板：只有 pyQFlux 需要 `file` 子命令。
pub fn default_check_args_template(exe: &str) -> &'static str {
    // 配置里可能是 Windows 路径，跨平台解析时要同时认两种分隔符。
    let trimmed = exe.trim();
    let name = trimmed.rsplit(['/', '\\']).next().unwrap_or(trimmed);
    let stem = name
        .rsplit_once('.')
        .map(|(stem, _)| stem)
        .unwrap_or(name)
        .to_ascii_lowercase();
    if stem == "pyqflux" {
        RuntimeKind::PyQFlux.args_template()
    } else {
        RuntimeKind::Python.args_template()
    }
}

/// 在 QFLUX 根目录下按 P0–P4 探测可用于独立回读的结果校验运行时。
pub fn probe_qflux_runtime(root: &str) -> RuntimeProbe {
    let mut probe = RuntimeProbe::default();
    let root_path = Path::new(root.trim());
    if !root_path.is_dir() {
        probe
            .notes
            .push(format!("QFLUX 根目录无效：{}", root_path.display()));
        return probe;
    }
    probe.required = python_minor_in_dir(root_path);
    match &probe.required {
        Some(v) => probe.notes.push(format!("安装自带 Python {v}")),
        None => probe
            .notes
            .push("安装目录未发现 python3X.dll，无法约束版本".into()),
    }

    // P0：厂商自带启动器，与同目录 DLL / 许可证天然匹配
    let pyqflux = root_path.join("pyQFlux.exe");
    if pyqflux.is_file() {
        probe.candidate = Some(RuntimeCandidate {
            exe: pyqflux,
            kind: RuntimeKind::PyQFlux,
            version: probe.required.clone(),
            source: "QFLUX 自带 pyQFlux".into(),
        });
        return probe;
    }
    probe.notes.push("未找到 pyQFlux.exe".into());

    // P1：安装目录内的标准 python（根目录或一级 Python* 子目录）
    let mut candidates: Vec<PathBuf> = vec![root_path.join("python.exe")];
    if let Ok(entries) = std::fs::read_dir(root_path) {
        for entry in entries.flatten() {
            let dir = entry.path();
            if dir.is_dir()
                && entry
                    .file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .starts_with("python")
            {
                candidates.push(dir.join("python.exe"));
            }
        }
    }
    for exe in candidates {
        if !exe.is_file() {
            continue;
        }
        let version = exe_python_minor(&exe);
        match version_matches(&probe.required, &version) {
            Ok(()) => {
                probe.candidate = Some(RuntimeCandidate {
                    exe,
                    kind: RuntimeKind::Python,
                    version,
                    source: "QFLUX 安装目录内 Python".into(),
                });
                return probe;
            }
            Err(why) => probe.notes.push(format!("{}：{why}", exe.display())),
        }
    }
    probe.notes.push("安装目录内未找到可用 python.exe".into());

    // P2：随包内置的 embeddable 运行时（<助手目录>\runtime\pythonXY\python.exe）
    if let Ok(current) = std::env::current_exe() {
        if let Some(base) = current.parent() {
            let runtime = base.join("runtime");
            let mut embedded: Vec<PathBuf> = vec![runtime.join("python.exe")];
            if let Ok(entries) = std::fs::read_dir(&runtime) {
                for entry in entries.flatten() {
                    let dir = entry.path();
                    if dir.is_dir()
                        && entry
                            .file_name()
                            .to_string_lossy()
                            .to_ascii_lowercase()
                            .starts_with("python")
                    {
                        embedded.push(dir.join("python.exe"));
                    }
                }
            }
            for exe in embedded {
                if !exe.is_file() {
                    continue;
                }
                let version = exe_python_minor(&exe).or_else(|| exe.parent().and_then(dir_name_minor));
                match version_matches(&probe.required, &version) {
                    Ok(()) => {
                        probe.candidate = Some(RuntimeCandidate {
                            exe,
                            kind: RuntimeKind::Python,
                            version,
                            source: "随包内置运行时".into(),
                        });
                        return probe;
                    }
                    Err(why) => probe.notes.push(format!("{}：{why}", exe.display())),
                }
            }
        }
    }
    probe.notes.push("未找到随包内置运行时".into());

    // P3：PATH 中的 python，必须与安装版本一致
    for name in ["python.exe", "python3.exe", "python"] {
        let Some(exe) = detect_on_path(&[name]) else {
            continue;
        };
        let version = exe_python_minor(&exe);
        match version_matches(&probe.required, &version) {
            Ok(()) => {
                probe.candidate = Some(RuntimeCandidate {
                    exe,
                    kind: RuntimeKind::Python,
                    version,
                    source: "PATH 中的 Python".into(),
                });
                return probe;
            }
            Err(why) => probe.notes.push(format!("PATH {name}：{why}")),
        }
    }

    probe.notes.push(
        "未找到可用运行时；可把 QFLUX 自带 Python 放入安装目录，或把 CPython 3.x embeddable 解压到助手目录 runtime\\python3X\\"
            .into(),
    );
    probe
}

/// 把探测结果成对写入配置（exe + 参数模板），保证两者不会脱节。
pub fn apply_runtime(cfg: &mut crate::config::QFluxConfig, candidate: &RuntimeCandidate) {
    cfg.check_exe = candidate.exe.to_string_lossy().to_string();
    cfg.check_args_template = candidate.kind.args_template().to_string();
}

/// 用当前配置的校验运行时执行一次 `import qfxPyApi`，返回解释器版本与导入结果。
///
/// 设置页用它验证「exe + 参数模板」确实可用，避免只填路径却在求解后才暴露问题。
pub fn test_runtime_import(root: &str, exe: &str, template: &str) -> Result<String> {
    use std::sync::{atomic::AtomicBool, Arc};
    if exe.trim().is_empty() {
        bail!("请先填写或自动探测结果校验运行时");
    }
    if !Path::new(root.trim()).is_dir() {
        bail!("QFLUX 根目录无效：{}", root);
    }
    let script = std::env::temp_dir().join(format!(
        "qflux-agent-runtime-{}-{}.py",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    ));
    std::fs::write(
        &script,
        r#"# 由助手生成：验证校验运行时能加载厂商 qfxPyApi
import os, sys
root = sys.argv[1]
sys.path.insert(0, root)
if hasattr(os, "add_dll_directory"):
    os.add_dll_directory(root)
import qfxPyApi  # noqa: F401
from qfxPyApi.qxmod.runtime import getActiveModel  # noqa: F401
print("qfxPyApi OK", sys.version.split()[0])
"#,
    )?;
    let vars = vec![
        ("exe", exe.trim().to_string()),
        ("script", script.to_string_lossy().to_string()),
        ("root", root.trim().to_string()),
    ];
    let mut spec = spec_from_template(exe.trim(), template, &vars, Some(PathBuf::from(root.trim())));
    // 脚本把根目录作为第一个业务参数读取
    spec.args.push(root.trim().to_string());
    spec.env = default_env();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut lines = String::new();
    let outcome = crate::process::run(
        &spec,
        &cancel,
        crate::process::Limits::with_timeout(1),
        |_stderr, line| {
            if lines.len() < 4096 {
                lines.push_str(line);
                lines.push('\n');
            }
        },
    );
    let _ = std::fs::remove_file(&script);
    let outcome = outcome?;
    if !outcome.success {
        bail!(
            "导入失败（退出码 {}）：{}",
            outcome
                .code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "未知".into()),
            lines.trim()
        );
    }
    Ok(lines.trim().to_string())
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
    // 结果校验运行时：按 pyQFlux → 安装目录 Python → 内置 → PATH 顺序探测，
    // 且版本必须与安装目录 python3X.dll 一致；exe 与参数模板必须成对写入。
    if cfg.qflux.check_exe.trim().is_empty() {
        let probe = probe_qflux_runtime(&cfg.qflux.root);
        if let Some(candidate) = probe.candidate {
            apply_runtime(&mut cfg.qflux, &candidate);
            changed = true;
        }
    } else if cfg.qflux.check_args_template.trim().is_empty() {
        // 旧配置只填了 exe：补齐与解释器匹配的模板（pyQFlux 缺 file 会直接报错）。
        cfg.qflux.check_args_template = default_check_args_template(&cfg.qflux.check_exe).to_string();
        changed = true;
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

    /// 自动探测环境脚本时优先 setvars/env/setup，且不把求解器启动脚本当成环境脚本。
    #[test]
    fn detect_env_script_prefers_setvars_and_skips_launcher() {
        let dir = std::env::temp_dir().join(format!("qfa-env-script-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let core = dir.join("Core");
        std::fs::create_dir_all(&core).unwrap();
        // 求解器启动器即使在扫描顺序更靠前，也不能被选中。
        std::fs::write(dir.join("run_emag_solver.bat"), b"").unwrap();
        std::fs::write(core.join("env.bat"), b"").unwrap();
        std::fs::write(core.join("setvars.bat"), b"").unwrap();
        let detected = detect_qflux(dir.to_str().unwrap());
        let picked = detected.env_script.expect("应探测到 setvars.bat");
        assert!(
            picked.ends_with("setvars.bat"),
            "应优先 setvars，而不是 {picked}"
        );

        // 只有求解器启动脚本时留空，避免被当作环境前缀执行。
        std::fs::remove_file(core.join("setvars.bat")).unwrap();
        std::fs::remove_file(core.join("env.bat")).unwrap();
        let detected = detect_qflux(dir.to_str().unwrap());
        assert!(detected.env_script.is_none(), "不应自动填入求解器启动脚本");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// python3.dll 是稳定 ABI 桩，不能被误判为某个具体 minor 版本。
    #[test]
    fn python_minor_ignores_stable_abi_stub() {
        let dir = std::env::temp_dir().join(format!("qfa-pyver-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("python3.dll"), b"").unwrap();
        assert_eq!(python_minor_in_dir(&dir), None);
        std::fs::write(dir.join("python38.dll"), b"").unwrap();
        assert_eq!(python_minor_in_dir(&dir).as_deref(), Some("3.8"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 优先选择 pyQFlux，并同时写入 file 子命令参数模板。
    #[test]
    fn runtime_probe_prefers_pyqflux_and_pairs_template() {
        let dir = std::env::temp_dir().join(format!("qfa-runtime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("python38.dll"), b"").unwrap();
        std::fs::write(dir.join("pyQFlux.exe"), b"").unwrap();
        let probe = probe_qflux_runtime(dir.to_str().unwrap());
        let candidate = probe.candidate.expect("应探测到 pyQFlux");
        assert_eq!(candidate.kind, RuntimeKind::PyQFlux);
        assert_eq!(candidate.version.as_deref(), Some("3.8"));
        let mut cfg = crate::config::QFluxConfig::default();
        apply_runtime(&mut cfg, &candidate);
        assert_eq!(cfg.check_exe, candidate.exe.to_string_lossy());
        assert_eq!(cfg.check_args_template, "\"{exe}\" file \"{script}\"");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 安装目录内 Python 的 minor 与 python3X.dll 不一致时必须拒绝。
    #[test]
    fn runtime_probe_rejects_mismatched_python() {
        let dir = std::env::temp_dir().join(format!("qfa-runtime-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("python38.dll"), b"").unwrap();
        let sub = dir.join("Python311");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("python.exe"), b"").unwrap();
        std::fs::write(sub.join("python311.dll"), b"").unwrap();
        let probe = probe_qflux_runtime(dir.to_str().unwrap());
        let mismatched = sub.join("python.exe");
        assert!(
            probe
                .candidate
                .as_ref()
                .map_or(true, |c| c.exe != mismatched),
            "3.11 解释器不能用于 3.8 安装"
        );
        assert!(
            probe.notes.iter().any(|note| note.contains("版本不匹配")),
            "应记录版本不匹配原因：{:?}",
            probe.notes
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 求解器启动器不能作为环境前缀；参数模板按解释器名称联动。
    #[test]
    fn launcher_env_script_rejected_and_template_paired() {
        assert!(usable_env_script("C:\\QFLUX\\Core\\run_emag_solver.bat").is_none());
        assert!(usable_env_script("C:\\QFLUX\\setvars.bat").is_some());
        assert_eq!(
            default_check_args_template("C:\\QFLUX\\pyQFlux.exe"),
            "\"{exe}\" file \"{script}\""
        );
        assert_eq!(
            default_check_args_template("C:\\Python38\\python.exe"),
            "\"{exe}\" \"{script}\""
        );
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
