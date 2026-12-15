//! 子进程执行器
//!
//! 特性：stdout/stderr 合并流式回调、编码容错（UTF-8 / GBK）、可取消（结束进程树根进程）、
//! Windows 下不弹出黑框。

use anyhow::{Context, Result};
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 单次执行的限制
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// 墙钟超时；None 表示不限时（长时求解）
    pub timeout: Option<Duration>,
    /// 单行输出最大字节数，超出截断并标注
    pub max_line_bytes: usize,
}

impl Limits {
    /// 默认：不限时，单行 8 KB
    pub fn new() -> Self {
        Self {
            timeout: None,
            max_line_bytes: 8 * 1024,
        }
    }

    pub fn with_timeout(mins: u64) -> Self {
        let mut l = Self::new();
        if mins > 0 {
            l.timeout = Some(Duration::from_secs(mins * 60));
        }
        l
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::new()
    }
}

/// 单次命令描述
#[derive(Clone, Debug)]
pub struct CmdSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    /// 仅由 Windows 环境脚本适配器生成，避免 cmd.exe 被 CRT 参数规则二次转义。
    pub windows_raw_args: Option<String>,
}

/// 结束整个进程树（Windows 用 taskkill /T，其他平台结束根进程）
#[cfg(windows)]
pub(crate) fn kill_tree(child: &mut std::process::Child) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let _ = Command::new("taskkill")
        .args(["/PID", &child.id().to_string(), "/T", "/F"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = child.kill();
}

#[cfg(not(windows))]
pub(crate) fn kill_tree(child: &mut std::process::Child) {
    // 每个任务独立进程组，只结束本次任务及其原生预览子进程。
    unsafe {
        libc::kill(-(child.id() as i32), libc::SIGKILL);
    }
    let _ = child.kill();
}

/// 按 PID 结束进程及其子进程树。
///
/// 只由任务记录中的 PID 调用（不接受外部传入的任意 PID）；Windows 用
/// `taskkill /T` 覆盖 QSolver 子进程，其他平台先尝试进程组再补杀自身。
pub(crate) fn kill_pid_tree(pid: u32) {
    if pid == 0 {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    #[cfg(not(windows))]
    {
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
            libc::kill(pid as i32, libc::SIGKILL);
        }
    }
}

/// 等待 PID 消失，返回是否确认已结束。用于中止后核对残留进程。
/// 取进程映像名（小写，不含路径），用于中止前的 PID 复用防护。
///
/// 只读查询；查询不到返回 None，调用方据此拒绝结束进程而不是冒险误杀。
#[cfg(windows)]
pub(crate) fn pid_image_name(pid: u32) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let output = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).to_string();
    let line = text.lines().next()?.trim();
    let name = line.split("\",\"").next()?.trim_matches('"').trim();
    if name.is_empty() || name.contains("INFO") || name.contains("信息") {
        return None;
    }
    Some(name.to_ascii_lowercase())
}

#[cfg(target_os = "linux")]
pub(crate) fn pid_image_name(pid: u32) -> Option<String> {
    // 优先读 exe 链接：comm 只有 15 字符，长文件名会被截断而误判为「无法确认身份」。
    if let Ok(target) = std::fs::read_link(format!("/proc/{pid}/exe")) {
        if let Some(name) = target.file_name() {
            let name = name.to_string_lossy().trim().to_ascii_lowercase();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    let text = std::fs::read_to_string(format!("/proc/{pid}/comm")).ok()?;
    let name = text.trim();
    (!name.is_empty()).then(|| name.to_ascii_lowercase())
}

#[cfg(all(unix, not(target_os = "linux")))]
pub(crate) fn pid_image_name(pid: u32) -> Option<String> {
    let output = Command::new("ps")
        .args(["-o", "comm=", "-p", &pid.to_string()])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout);
    let name = text.trim();
    (!name.is_empty()).then(|| {
        std::path::Path::new(name)
            .file_name()
            .map(|value| value.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_else(|| name.to_ascii_lowercase())
    })
}

pub(crate) fn wait_pid_gone(pid: u32, limit: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        if !crate::agent::pid_alive(pid) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    !crate::agent::pid_alive(pid)
}

impl CmdSpec {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
            windows_raw_args: None,
        }
    }

    /// 用于日志/界面展示的命令行
    pub fn display(&self) -> String {
        let mut s = self.program.clone();
        for a in &self.args {
            s.push(' ');
            if a.contains(' ') {
                s.push('"');
                s.push_str(a);
                s.push('"');
            } else {
                s.push_str(a);
            }
        }
        s
    }
}

/// 执行结果
pub struct Outcome {
    pub code: Option<i32>,
    pub success: bool,
    /// 末尾输出（最多保留 400 行）
    pub tail: Vec<String>,
    pub total_lines: usize,
    /// 是否因用户取消而结束
    pub cancelled: bool,
    /// 是否因墙钟超时而结束
    pub timed_out: bool,
}

/// 依据退出码判定成功
pub fn is_success_code(code: Option<i32>) -> bool {
    matches!(code, Some(0))
}

/// 流式执行命令；`on_line(is_stderr, line)` 逐行回调
///
/// `limits.timeout` 到期或用户取消时，都会结束整棵进程树。
pub fn run(
    spec: &CmdSpec,
    cancel: &Arc<AtomicBool>,
    limits: Limits,
    mut on_line: impl FnMut(bool, &str),
) -> Result<Outcome> {
    let mut cmd = Command::new(&spec.program);
    #[cfg(windows)]
    if let Some(raw) = &spec.windows_raw_args {
        use std::os::windows::process::CommandExt;
        cmd.raw_arg(raw);
    } else {
        cmd.args(&spec.args);
    }
    #[cfg(not(windows))]
    cmd.args(&spec.args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(cwd) = &spec.cwd {
        cmd.current_dir(cwd);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    // Windows：不弹出控制台窗口
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn().with_context(|| {
        format!(
            "无法启动程序 `{}`。请检查可执行文件路径是否正确，或先在设置中配置。",
            spec.program
        )
    })?;

    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let (tx, rx) = mpsc::channel::<(bool, String)>();

    if let Some(out) = stdout {
        let tx = tx.clone();
        let cap = limits.max_line_bytes;
        std::thread::spawn(move || read_lines(out, tx, false, cap));
    }
    if let Some(err) = stderr {
        let tx = tx.clone();
        let cap = limits.max_line_bytes;
        std::thread::spawn(move || read_lines(err, tx, true, cap));
    }
    drop(tx);

    let mut code: Option<i32> = None;
    let mut tail: Vec<String> = Vec::new();
    let mut total = 0usize;
    let mut cancelled = false;
    let mut timed_out = false;
    // 输出管道的生命周期与进程独立：管道提前关闭后仍需轮询超时/取消。
    let mut pipes_closed = false;
    let mut exited = false;
    let mut last_data = Instant::now();
    let deadline = limits.timeout.map(|t| Instant::now() + t);

    loop {
        match rx.recv_timeout(Duration::from_millis(80)) {
            Ok((is_err, line)) => {
                last_data = Instant::now();
                total += 1;
                if tail.len() >= 400 {
                    tail.remove(0);
                }
                tail.push(line.clone());
                on_line(is_err, &line);
            }
            Err(RecvTimeoutError::Timeout) => {
                // 子进程已退出但管道长时间无数据，兜底退出，避免被孙进程占住管道
                if exited && last_data.elapsed() > Duration::from_secs(3) {
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => {
                pipes_closed = true;
                // 已断开的通道会立即返回，避免轮询期间空转占满 CPU。
                std::thread::sleep(Duration::from_millis(40));
            }
        }

        // 墙钟超时：结束整棵进程树并标记失败
        if !exited && !timed_out && deadline.map(|d| Instant::now() >= d).unwrap_or(false) {
            timed_out = true;
            on_line(true, "已超过配置的执行时限，正在结束进程树");
            kill_tree(&mut child);
        }
        if cancel.load(Ordering::Relaxed) && !exited && !cancelled {
            cancelled = true;
            kill_tree(&mut child);
        }
        if !exited {
            if let Ok(Some(status)) = child.try_wait() {
                code = status.code();
                exited = true;
            }
        }
        if pipes_closed && exited {
            break;
        }
    }

    // 回收子进程
    if let Ok(status) = child.wait() {
        if code.is_none() {
            code = status.code();
        }
    }

    Ok(Outcome {
        success: is_success_code(code) && !cancelled && !timed_out,
        code,
        tail,
        total_lines: total,
        cancelled,
        timed_out,
    })
}

/// 逐行读取并把行转成字符串（UTF-8 失败时按 GBK 解码，超长行截断）
fn read_lines<R: Read>(
    reader: R,
    tx: mpsc::Sender<(bool, String)>,
    is_stderr: bool,
    max_bytes: usize,
) {
    let mut buf = BufReader::new(reader);
    let mut raw = Vec::new();
    loop {
        raw.clear();
        match buf.read_until(b'\n', &mut raw) {
            Ok(0) => break,
            Ok(_) => {
                while matches!(raw.last(), Some(b'\n') | Some(b'\r')) {
                    raw.pop();
                }
                let truncated = max_bytes > 0 && raw.len() > max_bytes;
                if truncated {
                    raw.truncate(max_bytes);
                }
                let mut line = decode(&raw);
                if truncated {
                    line.push_str(" …（此行已截断）");
                }
                if tx.send((is_stderr, line)).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
}

/// 解码一行输出：优先 UTF-8，失败按 GBK（Windows 中文工具常见）
fn decode(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => {
            let (cow, _, _) = encoding_rs::GBK.decode(bytes);
            cow.into_owned()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_quotes_spaces() {
        let mut c = CmdSpec::new("gmsh");
        c.args = vec!["-3".into(), "my file.geo".into()];
        assert_eq!(c.display(), "gmsh -3 \"my file.geo\"");
    }

    #[test]
    fn run_echo_or_true() {
        // 跨平台：用 rustc 自带的可执行文件不好找，改用命令是否存在来跳过
        #[cfg(unix)]
        {
            let spec = CmdSpec::new("sh");
            let mut c = spec;
            c.args = vec!["-c".into(), "echo hello".into()];
            let flag = Arc::new(AtomicBool::new(false));
            let out = run(&c, &flag, Limits::new(), |_, _| {}).unwrap();
            assert!(out.success);
            assert!(out.tail.iter().any(|l| l.contains("hello")));
        }
        #[cfg(windows)]
        {
            let mut c = CmdSpec::new("cmd");
            c.args = vec!["/C".into(), "echo hello".into()];
            let flag = Arc::new(AtomicBool::new(false));
            let out = run(&c, &flag, Limits::new(), |_, _| {}).unwrap();
            assert!(out.success);
        }
    }

    /// 超长单行会被截断并标注，避免 3 MB 级单行撑爆上下文
    #[test]
    fn long_line_is_truncated() {
        let data = vec![b'a'; 20_000];
        let (tx, rx) = mpsc::channel();
        read_lines(std::io::Cursor::new(data), tx, false, 8192);
        let (_, line) = rx.recv().unwrap();
        assert_eq!(line.chars().filter(|c| *c == 'a').count(), 8192);
        assert!(line.contains("此行已截断"));
    }

    /// 超时后必须结束整棵进程树（用 ping 制造 10 秒挂起）
    #[cfg(windows)]
    #[test]
    fn timeout_kills_process_tree() {
        let mut c = CmdSpec::new("cmd");
        c.args = vec!["/C".into(), "ping -n 10 127.0.0.1 > NUL".into()];
        let flag = Arc::new(AtomicBool::new(false));
        let mut limits = Limits::new();
        limits.timeout = Some(Duration::from_millis(700));
        let start = Instant::now();
        let out = run(&c, &flag, limits, |_, _| {}).unwrap();
        assert!(out.timed_out, "应标记超时");
        assert!(!out.success, "超时不能算成功");
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "超时后应立即结束，实际耗时 {:?}",
            start.elapsed()
        );
    }
}
