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

/// 单次命令描述
#[derive(Clone, Debug)]
pub struct CmdSpec {
    pub program: String,
    pub args: Vec<String>,
    pub cwd: Option<PathBuf>,
    pub env: Vec<(String, String)>,
}

impl CmdSpec {
    pub fn new(program: impl Into<String>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: None,
            env: Vec::new(),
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
}

/// 依据退出码判定成功
pub fn is_success_code(code: Option<i32>) -> bool {
    matches!(code, Some(0))
}

/// 流式执行命令；`on_line(is_stderr, line)` 逐行回调
pub fn run(
    spec: &CmdSpec,
    cancel: &Arc<AtomicBool>,
    mut on_line: impl FnMut(bool, &str),
) -> Result<Outcome> {
    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .stdin(Stdio::null())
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
        std::thread::spawn(move || read_lines(out, tx, false));
    }
    if let Some(err) = stderr {
        let tx = tx.clone();
        std::thread::spawn(move || read_lines(err, tx, true));
    }
    drop(tx);

    let mut code: Option<i32> = None;
    let mut tail: Vec<String> = Vec::new();
    let mut total = 0usize;
    let mut cancelled = false;
    let mut last_data = Instant::now();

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
                if code.is_some() && last_data.elapsed() > Duration::from_secs(3) {
                    break;
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }

        if cancel.load(Ordering::Relaxed) && code.is_none() {
            cancelled = true;
            let _ = child.kill();
        }
        if code.is_none() {
            if let Ok(Some(status)) = child.try_wait() {
                code = status.code();
            }
        }
    }

    // 回收子进程
    if let Ok(status) = child.wait() {
        if code.is_none() {
            code = status.code();
        }
    }

    Ok(Outcome {
        success: is_success_code(code) && !cancelled,
        code,
        tail,
        total_lines: total,
        cancelled,
    })
}

/// 逐行读取并把行转成字符串（UTF-8 失败时按 GBK 解码）
fn read_lines<R: Read>(reader: R, tx: mpsc::Sender<(bool, String)>, is_stderr: bool) {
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
                let line = decode(&raw);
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
            let out = run(&c, &flag, |_, _| {}).unwrap();
            assert!(out.success);
            assert!(out.tail.iter().any(|l| l.contains("hello")));
        }
        #[cfg(windows)]
        {
            let mut c = CmdSpec::new("cmd");
            c.args = vec!["/C".into(), "echo hello".into()];
            let flag = Arc::new(AtomicBool::new(false));
            let out = run(&c, &flag, |_, _| {}).unwrap();
            assert!(out.success);
        }
    }
}
