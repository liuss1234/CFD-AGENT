//! 外部命令、进程控制、执行目录及程序边界。

use crate::config::{Config, ExecScope};
use crate::process::{CmdSpec};
use anyhow::{bail, Context, Result};
use serde_json::{Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{Ordering};
use crate::tools::{ToolCtx};
use crate::tools::common::{run_and_report, get_str};
use crate::tools::common::paths::{case_root, resolve_path, real_path, installed_dirs};

/// 策略拒绝：命令被实时模式路由、白名单或危险命令规则挡下。
///
/// 它表示「这次调用按设计不允许执行」，而不是「程序跑起来后失败」。
/// 上层据此保留失败结果返回给模型，但不能把工作流阶段置为「已失败」，
/// 否则一次被拒的尝试会污染阶段标签与「最近失败」记录。
#[derive(Debug)]
pub(super) struct PolicyReject(pub String);

impl std::fmt::Display for PolicyReject {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PolicyReject {}

/// 判断错误链中是否包含策略拒绝（可能被 `context` 包装过）。
pub(super) fn is_policy_reject(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| cause.is::<PolicyReject>())
}

/// 实时模式的路由检查：拦截独立 QFLUX 程序、内联 API 代码及本地脚本包装。
/// 此处用于防止执行方式被悄悄切换，不是任意 Python 代码的安全沙箱。
pub(super) fn guard_live_qflux_command(program: &str, args: &[String], cwd: Option<&Path>, cfg: &Config) -> Result<()> {
    if !cfg.qflux.live_gui { return Ok(()); }

    /// 剥离注释与字符串字面量，保留换行以维持按行扫描 import 的结构。
    /// 仅用于判断「是否内联 QFLUX API」，不是完整的脚本解析器：
    /// 注释里的接口说明、日志文案与字符串都不代表真实调用。
    fn strip_code_noise(text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        let mut code = String::with_capacity(text.len());
        let mut index = 0usize;
        while index < chars.len() {
            match chars[index] {
                '#' => {
                    // 行注释（Python / PowerShell）：丢弃到行尾，保留换行
                    while index < chars.len() && chars[index] != '\n' { index += 1; }
                }
                quote @ ('\'' | '"') => {
                    // 字符串字面量：跳过内容，含三引号块；换行原样保留
                    let triple = index + 2 < chars.len()
                        && chars[index + 1] == quote
                        && chars[index + 2] == quote;
                    index += if triple { 3 } else { 1 };
                    while index < chars.len() {
                        let current = chars[index];
                        if current == '\\' {
                            index += if index + 1 < chars.len() { 2 } else { 1 };
                            continue;
                        }
                        if triple {
                            if index + 2 < chars.len()
                                && current == quote
                                && chars[index + 1] == quote
                                && chars[index + 2] == quote
                            {
                                index += 3;
                                break;
                            }
                        } else if current == quote {
                            index += 1;
                            break;
                        }
                        if current == '\n' { code.push('\n'); }
                        index += 1;
                    }
                }
                other => {
                    code.push(other);
                    index += 1;
                }
            }
        }
        code
    }

    /// 在已剥离注释/字符串的代码中查找 QFLUX API 标识。
    /// 只接受完整标识：前后不是标识符字符或路径分隔符，避免
    /// `…\pyqflux_file.bat`、`pyqflux_file.py` 这类路径/文件名被误判成调用。
    fn api_marker(code: &str) -> Option<&'static str> {
        const MARKERS: [&str; 6] = [
            "qfxpyapi",
            "pyqflux",
            "qfxconsole",
            "qfxpyconsole",
            "qxapp.initialize",
            "qflux_handoff",
        ];
        fn token_char(value: char) -> bool {
            value.is_ascii_alphanumeric() || value == '_'
        }
        let lower = code.to_ascii_lowercase();
        for marker in MARKERS {
            let mut from = 0usize;
            while let Some(offset) = lower[from..].find(marker) {
                let start = from + offset;
                let end = start + marker.len();
                let boundary = |value: Option<char>| {
                    value.map_or(true, |c| !token_char(c) && c != '/' && c != '\\')
                };
                if boundary(lower[..start].chars().next_back()) && boundary(lower[end..].chars().next()) {
                    return Some(marker);
                }
                from = end;
            }
        }
        None
    }

    fn inspect(text: &str, directory: &Path, seen: &mut std::collections::HashSet<PathBuf>) -> Result<Option<String>> {
        // 先剥离注释与字符串：注释中的接口名、路径与日志文案都不是真实调用
        let code = strip_code_noise(text);
        if let Some(marker) = api_marker(&code) {
            return Ok(Some(format!("出现 {marker}")));
        }
        // 跟随常见的本地 import 包装，避免 python wrapper.py 隐藏实际 API 调用。
        for line in code.lines() {
            let line = line.trim();
            let module = line.strip_prefix("import ").or_else(|| line.strip_prefix("from "))
                .and_then(|tail| tail.split_whitespace().next())
                .unwrap_or("").trim_matches(',').trim_start_matches('.');
            if module.is_empty() || !module.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.') { continue; }
            let relative = module.replace('.', "/");
            for path in [directory.join(format!("{relative}.py")), directory.join(&relative).join("__init__.py")] {
                if let Some(hit) = inspect_file(&path, seen)? { return Ok(Some(hit)); }
            }
        }
        Ok(None)
    }
    fn inspect_file(path: &Path, seen: &mut std::collections::HashSet<PathBuf>) -> Result<Option<String>> {
        if !path.is_file() { return Ok(None); }
        let path = real_path(path);
        if !seen.insert(path.clone()) { return Ok(None); }
        if seen.len() > 64 || std::fs::metadata(&path)?.len() > 2 * 1024 * 1024 {
            bail!("实时模式无法核查过大的脚本依赖；QFLUX 操作请使用 qflux_execute");
        }
        let source = std::fs::read(&path)?;
        let hit = inspect(&String::from_utf8_lossy(&source), path.parent().unwrap_or(Path::new(".")), seen)?;
        Ok(hit.map(|hit| format!("{}：{hit}", path.display())))
    }
    // TF-QFLUX.exe 是 TenFong 安装包的实际发布名，改名后同样必须拦截
    let mut blocked = matches!(
        program_basename(program).as_str(),
        "qflux" | "pyqflux" | "qfxconsole" | "qfxpyconsole" | "tf-qflux"
    ).then(|| format!("程序 {program}"));
    let base = cwd.unwrap_or(Path::new("."));
    let mut seen = std::collections::HashSet::new();
    for argument in args {
        if let Some(hit) = inspect(argument, base, &mut seen)? { blocked.get_or_insert(hit); }
        let path = Path::new(argument);
        if path.extension().is_some_and(|extension| ["py", "pyw", "fcmacro", "bat", "cmd", "ps1", "sh"].iter().any(|name| extension.to_string_lossy().eq_ignore_ascii_case(name))) {
            let path = if path.is_absolute() { path.to_path_buf() } else { base.join(path) };
            if let Some(hit) = inspect_file(&path, &mut seen)? { blocked.get_or_insert(hit); }
        }
    }
    if let Some(hit) = blocked {
        return Err(anyhow::Error::new(PolicyReject(format!(
            "实时模式禁止通过 run_command 启动独立 QFLUX/API 进程（命中：{hit}）：它不会同步当前窗口。请改用 qflux_execute 或已绑定 GUI 的 MCP 工具；连接失败不能回退后台。确需离线脚本时，由用户在设置页关闭实时模式。命令行求解请使用 qflux_run，独立结果验收仍由专用入口执行。"
        ))));
    }
    Ok(())
}

pub(super) fn tool_run_command(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let program = get_str(args, "program").ok_or_else(|| anyhow::anyhow!("缺少参数 program"))?;
    if is_dangerous(&program, args) {
        // 安全策略拒绝：不是执行失败，不改变工作流阶段。
        return Err(anyhow::Error::new(PolicyReject(format!(
            "命令被安全策略拦截：{program}"
        ))));
    }
    let base = program_basename(&program);
    if base.starts_with("starccm+") || base == "starserver"
        || args["args"].as_array().is_some_and(|parts| parts.iter().filter_map(Value::as_str)
            .any(|s| ["--star-run", "--star-fan-run", "--flow"].iter()
                .any(|flag| s.to_ascii_lowercase().contains(flag))))
    {
        return Err(anyhow::Error::new(PolicyReject(
            "跨求解器流程与 STAR 实算须由用户在工作台确认；不能通过命令工具提交。".into(),
        )));
    }
    // 白名单：默认只放行配置中的几何/网格/QFLUX/MCP 程序与常见解释器
    if !is_allowed_program(&program, ctx.cfg) {
        return Err(anyhow::Error::new(PolicyReject(format!(
            "程序 `{program}` 不在允许清单内。可在设置页或配置文件的 extra_programs 中添加后再试；\
             列目录请改用 list_files，读取文件请改用 read_file。"
        ))));
    }
    // 旧字符串形式已由入口标准化；这里再次严格解析，不能静默丢弃错误类型。
    let parts: Vec<String> = args
        .get("args")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .context("args 必须是字符串数组")?
        .unwrap_or_default();
    // 受限模式下解释器只执行磁盘上的脚本，禁止内联代码求值与模块加载：
    // 否则 python -c 能同时绕过程序白名单与路径沙箱，等于没有沙箱。
    if !ctx.cfg.exec_scope.unrestricted() {
        let base = program_basename(&program);
        if matches!(base.as_str(), "python" | "python3" | "py") {
            // 文档可能是后续参数；只阻止把 Markdown 本身当作 Python 入口。
            if parts.first().is_some_and(|arg| Path::new(arg).extension().is_some_and(|e| e.eq_ignore_ascii_case("md"))) {
                return Err(anyhow::Error::new(PolicyReject(
                    "Markdown 是说明文档，不是 Python 脚本；请用 read_file 读取，长文档用 offset_lines/max_lines 分段。".into(),
                )));
            }
            let inline = parts.iter().any(|arg| {
                matches!(arg.as_str(), "-c" | "--eval" | "-m")
                    // 兼容 -c"..." 与 -c后直接跟代码 的紧贴写法
                    || (arg.starts_with("-c") && arg.len() > 2)
            });
            if inline {
                return Err(anyhow::Error::new(PolicyReject(
                    "受限模式下不允许解释器内联代码（-c / -m / --eval）。\
                     请先用 write_file 把脚本写入案例目录，再以脚本路径执行。"
                        .into(),
                )));
            }
        }
    }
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
    // v0.1.59 S0：run_command 直接起求解器时同样过统一预检闸门，不能靠白名单绕过。
    if looks_like_solver_in(&program, &parts, ctx.cfg, cwd.as_deref()) {
        let root = case_root(ctx);
        crate::precheck::solve_gate(&root, ctx.cfg)
            .map_err(|error| anyhow::anyhow!("{error:#}"))?;
    }
    let spec = CmdSpec {
        program,
        args: parts,
        cwd,
        env: Vec::new(),
        windows_raw_args: None,
    };
    // 通用命令（如直接跑 python 脚本）也要推进进度条：按程序/参数特征推断环节
    crate::workflow_config::advance_command(ctx.wf,&spec.program,&spec.args);
    let cur_stage = ctx.wf.stage;
    let mut rep = run_and_report(
        ctx,
        &spec,
        "执行命令",
        cur_stage,
        ctx.cfg.command_timeout_mins,
    )?;
    if rep.ok && ctx.cfg.qflux.live_gui && !ctx.wf.case_dir.is_empty()
        && spec.args.first().is_some_and(|p| p.ends_with("export_hex_cgns.py"))
    {
        let script = crate::skill::skills_root().join("freecad-gmsh-qflux/scripts/export_hex_cgns.py");
        if let Some(next) = crate::handoff::exported(Path::new(&ctx.wf.case_dir), &spec.args, &script) {
            rep.content.push_str(&format!("\n{next}"));
        }
    }
    rep.into_result()
}

/// 请求停止当前外部任务。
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

/// 只识别实际启动求解的特征。建工程和读回也会导入 qfxPyApi，不能据此要求已有 setup。
/// 这里是阶段路由；实时模式仍由 guard_live_qflux_command 独立限制后台 API。
fn requests_solve(text: &str) -> bool {
    const LAUNCH: &[&str] = &[
        "icmdrun", "startsolver", "start_solver", "run_solver", "solve_case",
        "qsolver", "qcore", "qflux_solver", "tf-qflux.exe",
    ];
    if LAUNCH.iter().any(|m| text.contains(m)) {
        return true;
    }
    // 混合脚本以上面的启动动作为准；未表明用途的 API 脚本仍保守预检。
    let prepare_or_read = [
        "icmdimportmesh", "icmdopencase", "icmdsavecase", "icmdimportcasejson",
        "icmdexportcasejson", "icmdopendata", "icmdexportfile", "icmdsetboundarycondition",
    ].iter().any(|m| text.contains(m));
    // 安装目录的字面量不是求解器。只排除已知的目录片段；独立程序名、
    // API、显式启动命令以及混合脚本仍执行上面的准入检查。
    let host_token = text.match_indices("tf-qflux").any(|(i, token)| {
        let left = &text[..i];
        let right = &text[i + token.len()..];
        // 仅将普通路径赋值视为数据；调用表达式中的同名程序仍按求解入口处理。
        let prefix = left.rsplit('\n').next().unwrap_or("");
        let assignment = prefix.split_once('=').is_some_and(|(var, val)| {
            let literal = val.trim_start().strip_prefix('r').unwrap_or(val.trim_start());
            !var.trim().is_empty()
                && var.trim().bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && literal.starts_with(['\'', '"'])
                && !literal[1..].contains(['\'', '"'])
        });
        let in_install_path = assignment && left.ends_with(['/', '\\'])
            && right.starts_with(['/', '\\', '\'', '"']);
        !in_install_path
    });
    !prepare_or_read && (text.contains("qfxpyapi") || host_token)
}

fn script_mentions_solver(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else { return false };
    if !meta.is_file() || meta.len() > 512 * 1024 {
        return false;
    }
    let Ok(bytes) = std::fs::read(path) else { return false };
    let text = crate::textdecode::decode(&bytes).to_ascii_lowercase();
    requests_solve(&text)
}

/// 该命令是否会启动求解器：程序名、参数 token、脚本正文或 shell 包裹命中即视为求解入口。
/// 不依赖脚本位于 `03_project/qflux_runs`，离线/全局模式同样生效。
#[cfg(test)]
pub(super) fn looks_like_solver(program: &str, args: &[String], cfg: &Config) -> bool {
    looks_like_solver_in(program, args, cfg, None)
}

pub(super) fn looks_like_solver_in(program: &str, args: &[String], cfg: &Config, cwd: Option<&Path>) -> bool {
    let base = program_basename(program);
    let core = program_basename(&cfg.qflux.qcore);
    let matches_solver = |name: &str| {
        matches!(name, "qsolver" | "qcore" | "tf-qflux" | "run_qcore")
            || (!core.is_empty() && name == core)
    };
    if matches_solver(&base) {
        return true;
    }
    // PowerShell 的 -EncodedCommand/-enc/-ec/-e 用 base64(UTF-16LE) 传命令，需先解码再匹配。
    if matches!(base.as_str(), "powershell" | "pwsh") {
        if let Some(decoded) = powershell_encoded(args) {
            let lowered = decoded.to_ascii_lowercase();
            if requests_solve(&lowered)
                || (lowered.contains("mpiexec")
                    && (lowered.contains("qcore") || lowered.contains("qsolver") || lowered.contains("qflux")))
            {
                return true;
            }
        }
    }
    for argument in args {
        let argument = argument.trim().trim_matches('"');
        let lowered = argument.to_ascii_lowercase();
        // 先按完整参数解析路径，含空格的脚本不能被下方 token 拆断。
        if !argument.contains(['\n', '\r']) && argument.len() <= 4096 {
            let script = cwd.unwrap_or(Path::new(".")).join(argument);
            if script.is_file() {
                if script_mentions_solver(&script) || matches_solver(&program_basename(argument)) {
                    return true;
                }
                if !lowered.replace('\\', "/").contains("03_project/qflux_runs") {
                    continue;
                }
            }
        }
        // shell/python -c 等内联命令：直接看命令行文本。
        if requests_solve(&lowered) {
            return true;
        }
        if lowered.contains("mpiexec")
            && (lowered.contains("qcore") || lowered.contains("qsolver") || lowered.contains("qflux"))
        {
            return true;
        }
        for token in argument.split(|c: char| {
            c.is_whitespace() || matches!(c, '"' | '\'' | ';' | '|' | '&' | '(' | ')' | '<' | '>')
        }) {
            if token.is_empty() {
                continue;
            }
            if matches_solver(&program_basename(token)) {
                return true;
            }
            let token = token.trim_matches('"');
            let path = Path::new(token);
            // 相对路径脚本按实际 cwd 解析，避免只检查进程当前目录漏掉包裹脚本。
            let resolved = if path.is_absolute() {
                path.to_path_buf()
            } else if let Some(cwd) = cwd {
                cwd.join(path)
            } else {
                path.to_path_buf()
            };
            if script_mentions_solver(&resolved) {
                return true;
            }
        }
        // 兼容旧路径约定：qflux_runs 下的 Python 脚本一律视为求解入口。
        let normalized = argument.replace('\\', "/").to_ascii_lowercase();
        if normalized.contains("03_project/qflux_runs") && normalized.ends_with(".py") {
            return true;
        }
    }
    false
}

/// 从 PowerShell 编码参数取回 UTF-16LE 命令文本；解不出来时返回 None。
fn powershell_encoded(args: &[String]) -> Option<String> {
    let mut iter = args.iter();
    while let Some(argument) = iter.next() {
        let flag = argument.trim().to_ascii_lowercase();
        // PowerShell 接受唯一前缀：-e / -en / -enc / -enco 均等价于 -EncodedCommand。
        if matches!(
            flag.as_str(),
            "-encodedcommand" | "-enc" | "-enco" | "-en" | "-ec" | "-e"
        ) {
            let payload = iter.next()?.trim().trim_matches('"');
            let bytes = base64_decode(payload)?;
            let units = bytes
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect::<Vec<_>>();
            return Some(String::from_utf16_lossy(&units));
        }
    }
    None
}

/// 最小 base64 解码，避免为一条检测引入新依赖；非法字符返回 None。
fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut output = Vec::new();
    let mut buffer = 0u32;
    let mut bits = 0u32;
    for byte in text.bytes() {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        } as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            output.push((buffer >> bits) as u8);
            buffer &= (1 << bits) - 1;
        }
    }
    Some(output)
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
        // PowerShell 关机 / 重启 / 格式化 / 清盘等破坏性命令
        "stop-computer",
        "restart-computer",
        "format-volume",
        "clear-disk",
        "initialize-disk",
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

    // 全局（完全访问所有目录）模式：放行命令解释器，允许在任意目录执行系统脚本。
    // 受限模式下仍一律拒绝；破坏性命令由 is_dangerous 在调用前拦截。
    const SHELLS: &[&str] = &["cmd", "powershell", "pwsh", "bash", "sh", "zsh"];
    if cfg.exec_scope.unrestricted() && SHELLS.contains(&base.as_str()) {
        return true;
    }

    // 受限模式一律拒绝：命令解释器与系统级工具（容易绕过其他防护）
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
