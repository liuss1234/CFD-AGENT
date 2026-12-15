//! One independent QSolver supervisor per local case. Querying is always read-only.
use crate::{
    run_store::{unique_id, write_json},
    tools::{
        common::paths::{real_path, resolve_path},
        ToolCtx, ToolEv, DIR_PROJECT,
    },
    validation::sha256,
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
struct Request {
    dir: PathBuf,
    install: PathBuf,
    cores: u32,
    timeout: u64,
    token: String,
}
fn directory(root: &Path, id: &str) -> Result<PathBuf> {
    ensure!(
        !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')),
        "无效的 job_id"
    );
    let dir = root
        .join(DIR_PROJECT)
        .join("qflux_runs")
        .join(format!("job-{id}"));
    ensure!(
        real_path(&dir).starts_with(real_path(root)) && !dir.is_symlink(),
        "任务目录越界"
    );
    Ok(dir)
}
fn read(path: &Path) -> Result<Value> {
    ensure!(
        path.metadata()?.len() < 256 * 1024 && !path.is_symlink(),
        "任务记录异常"
    );
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn pointer(root: &Path) -> PathBuf {
    root.join(DIR_PROJECT).join("qflux_runs/latest_job.json")
}
fn latest(root: &Path) -> Result<Option<String>> {
    let p = pointer(root);
    if !p.try_exists()? {
        return Ok(None);
    }
    Ok(Some(
        read(&p)?["job_id"]
            .as_str()
            .context("任务指针缺失")?
            .to_owned(),
    ))
}

fn terminal(state: &Value) -> bool {
    matches!(
        state["state"].as_str(),
        Some("finished" | "failed" | "timed_out" | "cancelled")
    )
}

/// 可中止的状态：只有排队中与求解中可以结束进程。
fn stoppable(state: &Value) -> bool {
    matches!(state["state"].as_str(), Some("queued" | "running"))
}

/// 异常状态：监控进程不可用，需要用户核查后再收口。
fn abnormal(state: &Value) -> bool {
    matches!(state["state"].as_str(), Some("unknown" | "untracked"))
}

/// 状态中文映射：界面统一使用，工具返回仍保留英文协议值。
pub(crate) fn state_label(state: &str) -> &'static str {
    match state {
        "queued" => "排队中",
        "running" => "求解中",
        "finished" => "已完成",
        "failed" => "失败",
        "timed_out" => "超时",
        "cancelled" => "已中止",
        "unknown" => "状态不明",
        "untracked" => "未跟踪",
        _ => "状态不明",
    }
}

/// 记录中的 PID（只接受任务记录自身的数值）。
fn record_pid(state: &Value, key: &str) -> Option<u32> {
    state[key]
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .filter(|pid| *pid > 0)
}

/// 依据任务记录派生当前状态；只读，不启动进程、不写文件。
fn derive(mut s: Value, dir: &Path) -> Value {
    if !terminal(&s) {
        let alive = |key: &str| record_pid(&s, key).is_some_and(crate::agent::pid_alive);
        if !alive("worker_pid") {
            s["state"] = if alive("pid") {
                json!("untracked")
            } else {
                json!("unknown")
            };
            s["warning"] = json!("监控进程不可用，需核查原任务与产物，禁止自动重投");
        }
    }
    s["progress"] = monitors(dir, true).unwrap_or_else(|_| json!([]));
    s
}

fn snapshot(root: &Path, id: &str) -> Result<Value> {
    let dir = directory(root, id)?;
    let s = read(&dir.join("state.json")).context("请核对任务记录，勿自动重投")?;
    ensure!(
        s["job_id"] == id && s["directory"] == json!(dir),
        "任务记录不匹配"
    );
    Ok(derive(s, &dir))
}

/// 结果页任务行：只保留界面需要展示的只读字段。
#[derive(Clone, Debug)]
pub(crate) struct JobRow {
    pub job_id: String,
    pub state: String,
    pub pid: Option<u32>,
    pub submitted: String,
    pub elapsed_s: Option<f64>,
    pub iteration: Option<u64>,
    pub residual: Vec<(String, f64)>,
    pub residual_converged: Option<bool>,
    pub directory: PathBuf,
    pub warning: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct JobList {
    pub rows: Vec<JobRow>,
    /// 无法读取的任务记录数量（损坏/超大/目录被删）
    pub unreadable: usize,
}

/// 面板展示上限：按提交时间倒序，最多 20 条。
const LIST_LIMIT: usize = 20;

/// 解析 `YYYY-MM-DD HH:MM:SS` 本地时间，用于运行中任务的耗时估算。
fn parse_local(text: &str) -> Option<chrono::DateTime<chrono::Local>> {
    use chrono::TimeZone;
    let naive = chrono::NaiveDateTime::parse_from_str(text.trim(), "%Y-%m-%d %H:%M:%S").ok()?;
    chrono::Local.from_local_datetime(&naive).single()
}

fn elapsed_s(state: &Value) -> Option<f64> {
    if terminal(state) {
        return state["duration"].as_f64();
    }
    let started = parse_local(state["started"].as_str()?)?;
    let now = chrono::Local::now();
    if now <= started {
        return Some(0.0);
    }
    Some((now - started).num_milliseconds() as f64 / 1000.0)
}

fn row(id: &str, state: &Value, dir: &Path) -> JobRow {
    let latest = state["progress"]
        .as_array()
        .and_then(|rows| rows.first())
        .cloned()
        .unwrap_or(Value::Null);
    let residual = latest["values"]
        .as_object()
        .map(|values| {
            values
                .iter()
                .filter_map(|(name, value)| value.as_f64().map(|v| (name.clone(), v)))
                .collect()
        })
        .unwrap_or_default();
    JobRow {
        job_id: id.to_string(),
        state: state["state"].as_str().unwrap_or("unknown").to_string(),
        pid: record_pid(state, "pid").or_else(|| record_pid(state, "worker_pid")),
        submitted: state["submitted"].as_str().unwrap_or_default().to_string(),
        elapsed_s: elapsed_s(state),
        iteration: latest["iteration"].as_u64(),
        residual,
        residual_converged: state["residual_converged"].as_bool(),
        directory: dir.to_path_buf(),
        warning: state["warning"].as_str().map(str::to_string),
        error: state["error"].as_str().map(str::to_string),
    }
}

/// 只读任务列表：扫描当前案例的任务目录，跳过损坏记录，按提交时间倒序。
pub(crate) fn list(root: &Path) -> JobList {
    let runs = root.join(DIR_PROJECT).join("qflux_runs");
    let mut rows = Vec::new();
    let mut unreadable = 0usize;
    let Ok(entries) = fs::read_dir(&runs) else {
        return JobList::default();
    };
    for entry in entries.flatten() {
        let Some(id) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.strip_prefix("job-"))
            .map(str::to_string)
        else {
            continue;
        };
        // 目录被删、符号链接、越界或记录损坏都计为无法读取，不影响其他任务。
        let loaded = directory(root, &id).and_then(|dir| {
            ensure!(
                entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false),
                "任务目录不可用"
            );
            let state = read(&dir.join("state.json"))?;
            ensure!(
                state["job_id"] == id.as_str() && state["directory"] == json!(dir),
                "任务记录不匹配"
            );
            Ok(row(&id, &derive(state, &dir), &dir))
        });
        match loaded {
            Ok(row) => rows.push(row),
            Err(_) => unreadable += 1,
        }
    }
    rows.sort_by(|a, b| b.submitted.cmp(&a.submitted).then_with(|| b.job_id.cmp(&a.job_id)));
    rows.truncate(LIST_LIMIT);
    JobList { rows, unreadable }
}

pub(crate) fn summary(root: &Path) -> Option<String> {
    let id = match latest(root) {
        Ok(Some(id)) => id,
        Ok(None) => return None,
        Err(e) => return Some(format!("本地任务索引异常：{e}")),
    };
    Some(match snapshot(root, &id) {
        Ok(s) => format!(
            "QSolver {id} · {} · PID {} · 第 {} 步。用 qflux_job 查询详情。",
            s["state"].as_str().unwrap_or("?"),
            s["pid"],
            s["progress"]
                .as_array()
                .and_then(|a| a.first())
                .and_then(|m| m["iteration"].as_u64())
                .unwrap_or(0)
        ),
        Err(e) => format!("QSolver {id} 状态未知，勿重投：{e}"),
    })
}

pub(crate) fn tool(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let case = ctx.wf.case_dir.trim().to_owned();
    let root = Path::new(&case);
    ensure!(
        root.is_dir() && !ctx.wf.case_dir.trim().is_empty(),
        "请先创建或恢复案例"
    );
    let action = args["action"].as_str().unwrap_or_default();
    let requested = args["job_id"].as_str();
    let id = match requested {
        Some(id) => id.to_owned(),
        None if action == "start" => bail!("启动必须提供 job_id"),
        None => match latest(root)? {
            Some(id) => id,
            None => return Ok(json!({"state":"none"}).to_string()),
        },
    };
    let dir = directory(root, &id)?;
    if action == "start" {
        ensure!(!ctx.cfg.qflux.live_gui, "实时 GUI 模式禁止启动离线求解任务");
        let path = resolve_path(ctx, args["qfx"].as_str().context("缺少 qfx")?)?;
        ensure!(
            path.starts_with(real_path(root))
                && path
                    .extension()
                    .is_some_and(|x| x.eq_ignore_ascii_case("qfx"))
                && path.is_file()
                && path.metadata()?.len() > 0,
            "需要当前案例内的非空 QFX 文件"
        );
        let config = &ctx.cfg.qflux;
        ensure!((1..=4096).contains(&config.cores), "核数超出范围");
        let install = real_path(Path::new(&config.root));
        ensure!(
            !config.root.trim().is_empty() && install.join("QSolver.exe").is_file(),
            "配置目录下没有 QSolver.exe"
        );
        if ctx.cancel.load(Ordering::SeqCst) {
            bail!("已取消，未提交")
        }
        let created = start(
            root,
            &id,
            &path,
            install,
            config.cores,
            config.solve_timeout_mins.saturating_mul(60),
        )?;
        let mut s = snapshot(root, &id)?;
        s.as_object_mut().unwrap().remove("token");
        s["submitted_now"] = json!(created);
        if created {
            crate::reuse::written(ctx.wf, &path);
            ctx.wf.stage = crate::workflow::Stage::Solve;
            (ctx.emit)(ToolEv::Stage(ctx.wf.stage.label().to_string()));
            (ctx.emit)(ToolEv::Log(format!(
                "已提交 {id}，任务目录 {}。退出对话不停止求解。",
                dir.display()
            )));
        }
        return Ok(s.to_string());
    }
    ensure!(
        matches!(action, "status" | "wait" | "monitors" | "verify"),
        "未知任务动作"
    );
    let start = Instant::now();
    let limit = args["seconds"].as_u64().unwrap_or(30).clamp(1, 3600);
    let mut last = Value::Null;
    loop {
        let mut s = snapshot(root, &id)?;
        if action == "verify" {
            verify(&dir, &s)?;
            s["hashes_verified"] = json!(true);
        }
        if action == "monitors" {
            s["monitors"] = monitors(&dir, false)?;
            s["query_s"] = json!(start.elapsed().as_secs_f64());
        }
        if action != "wait"
            || terminal(&s)
            || matches!(s["state"].as_str(), Some("unknown" | "untracked"))
            || start.elapsed().as_secs() >= limit
        {
            s.as_object_mut().unwrap().remove("token");
            return Ok(s.to_string());
        }
        if ctx.cancel.load(Ordering::SeqCst) {
            bail!("已取消等待，任务 {id} 仍由独立进程管理")
        }
        if last != s["progress"] {
            last = s["progress"].clone();
            (ctx.emit)(ToolEv::Log(format!(
                "QSolver {id} · PID {} · {last}",
                s["pid"]
            )));
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn verify(dir: &Path, state: &Value) -> Result<()> {
    ensure!(
        state["state"] == "finished" && state["exit"] == 0,
        "任务没有成功退出记录"
    );
    let (iteration, field) = latest_field(dir)?;
    ensure!(
        state["field"] == json!(field)
            && state["iteration"] == iteration
            && state["field_sha"] == sha256(&field)?,
        "末场身份或哈希不符"
    );
    let case = Path::new(state["qfx"].as_str().context("缺少工程记录")?);
    ensure!(
        case.parent() == Some(dir) && !case.is_symlink() && state["qfx_sha"] == sha256(case)?,
        "求解工程哈希不符"
    );
    let progress = state["progress"].as_array().context("残差记录无效")?;
    ensure!(
        !progress.is_empty() && progress.iter().all(|row| row["iteration"] == iteration),
        "末场与残差迭代步不一致"
    );
    Ok(())
}

fn start(
    root: &Path,
    id: &str,
    path: &Path,
    install: PathBuf,
    cores: u32,
    timeout: u64,
) -> Result<bool> {
    let dir = directory(root, id)?;
    let parent = dir.parent().unwrap();
    fs::create_dir_all(parent)?;
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join("job.lock"))?;
    guard.try_lock().context("有任务正在提交，请稍后查询")?;
    if dir.try_exists()? {
        let prior = snapshot(root, id)?;
        ensure!(
            prior["source"] == json!(path)
                && prior["cores"] == cores
                && prior["source_sha"] == sha256(path)?,
            "同编号任务的输入或核数不同，未重投"
        );
        return Ok(false);
    }
    if let Some(previous) = latest(root)? {
        let active = snapshot(root, &previous)?;
        ensure!(
            terminal(&active),
            "已有未结束或状态不明的任务 {previous}，未重投"
        );
    }
    let mark = Instant::now();
    let hash = sha256(path)?;
    let hash_source = mark.elapsed().as_secs_f64();
    fs::create_dir(&dir)?;
    let mark = Instant::now();
    let dest = dir.join(path.file_name().context("缺少文件名")?);
    fs::copy(path, &dest)?;
    let copy = mark.elapsed().as_secs_f64();
    let mark = Instant::now();
    ensure!(hash == sha256(&dest)?, "输入复制校验失败");
    let hash_copy = mark.elapsed().as_secs_f64();
    let req = Request {
        dir: dir.clone(),
        install,
        cores,
        timeout,
        token: unique_id(),
    };
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.arg("--qflux-worker")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(File::create(dir.join("worker.log"))?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut proc = cmd.spawn()?;
    let path_state = dir.join("state.json");
    let mut state = json!({"job_id":id,"state":"queued","worker_pid":proc.id(),"token":req.token,
 "directory":dir,"source":path,"source_sha":hash,"qfx":dest,"cores":cores,"submitted":crate::store::now_text(),
 "times":{"hash_source":hash_source,"copy":copy,"hash_copy":hash_copy}});
    write_json(&path_state, &state)?;
    write_json(&pointer(root), &json!({"job_id":id}))?;
    let mut stdin = proc.stdin.take().context("无法与监控进程通信")?;
    if let Err(error) = stdin.write_all(&serde_json::to_vec(&req)?) {
        state["state"] = json!("failed");
        state["error"] = json!(error.to_string());
        write_json(&path_state, &state)?;
        bail!("提交未确认，请核对任务 {id}")
    }
    drop(stdin);
    std::thread::spawn(move || {
        let _ = proc.wait();
    });
    Ok(true)
}

pub(crate) fn worker() -> Result<()> {
    let req: Request = serde_json::from_reader(std::io::stdin().lock().take(64 * 1024))?;
    let state_file = req.dir.join("state.json");
    let mut s = read(&state_file)?;
    ensure!(
        s["state"] == "queued"
            && s["worker_pid"] == std::process::id()
            && s["token"] == req.token
            && s["directory"] == json!(req.dir),
        "无效任务请求"
    );
    let result = supervise(&req, &mut s);
    if let Err(e) = &result {
        if s["state"] != "timed_out" {
            s["state"] = if s["pid"].is_number() && s["exit"].is_null() {
                json!("unknown")
            } else {
                json!("failed")
            };
        }
        s["error"] = json!(format!("{e:#}"));
    }
    s["ended"] = json!(crate::store::now_text());
    write_json(&state_file, &s)?;
    result
}

fn supervise(req: &Request, s: &mut Value) -> Result<()> {
    let dir = &req.dir;
    let qfx = PathBuf::from(s["qfx"].as_str().context("工程路径缺失")?);
    ensure!(
        qfx.parent() == Some(dir.as_path()) && qfx.is_file(),
        "工程目录不符"
    );
    let mut command = Command::new(req.install.join("QSolver.exe"));
    let mut paths = vec![req.install.clone()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    command
        .current_dir(&req.install)
        .env("PATH", std::env::join_paths(paths)?)
        .arg("-q")
        .arg(&qfx)
        .arg("-o")
        .arg(dir)
        .arg("-n")
        .arg(req.cores.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(File::create(dir.join("stderr.log"))?);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }
    let mut timeline = File::create(dir.join("timeline.txt"))?;
    let mut stdout = File::create(dir.join("stdout.log"))?;
    let start = Instant::now();
    let mut child = command.spawn().context("QSolver 启动失败")?;
    s["state"] = json!("running");
    s["pid"] = json!(child.id());
    s["started"] = json!(crate::store::now_text());
    let running = write_json(&dir.join("state.json"), s);
    let pipe = child.stdout.take().context("无法读取求解日志")?;
    let logs = std::thread::spawn(move || -> Result<bool> {
        let mut converged = false;
        for line in BufReader::new(pipe).split(b'\n') {
            let bytes = line?;
            let text = String::from_utf8_lossy(&bytes);
            converged |= text.trim() == "Convergent: Residual";
            stdout.write_all(&bytes)?;
            stdout.write_all(b"\n")?;
            writeln!(
                timeline,
                "{:.4} {}",
                start.elapsed().as_secs_f64(),
                text.trim_end()
            )?;
        }
        Ok(converged)
    });
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if req.timeout > 0 && start.elapsed().as_secs() >= req.timeout {
            s["state"] = json!("timed_out");
            crate::process::kill_tree(&mut child);
            break child.wait()?;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    s["duration"] = json!(start.elapsed().as_secs_f64());
    s["exit"] = json!(status.code());
    s["residual_converged"] = json!(logs.join().map_err(|_| anyhow::anyhow!("日志记录中断"))??);
    running?;
    ensure!(
        status.success() && s["state"] != "timed_out",
        "QSolver 退出异常：{status}"
    );
    let (step, field) = latest_field(dir)?;
    let mark = Instant::now();
    s["field_sha"] = json!(sha256(&field)?);
    s["times"]["hash_field"] = json!(mark.elapsed().as_secs_f64());
    let mark = Instant::now();
    s["qfx_sha"] = json!(sha256(&qfx)?);
    s["times"]["hash_final_qfx"] = json!(mark.elapsed().as_secs_f64());
    s["field"] = json!(field);
    s["iteration"] = json!(step);
    s["state"] = json!("finished");
    Ok(())
}

fn latest_field(dir: &Path) -> Result<(u64, PathBuf)> {
    let mut fields = vec![];
    for entry in fs::read_dir(dir)? {
        let p = entry?.path();
        if p.file_name()
            .is_some_and(|s| s.to_string_lossy().starts_with("region-"))
            || p.extension().is_none_or(|e| e != "dat")
            || !p.is_file()
            || p.is_symlink()
        {
            continue;
        }
        let Some((_, step)) = p
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| s.rsplit_once('-'))
        else {
            continue;
        };
        if let Ok(n) = step.parse::<u64>() {
            if n > 0 && p.metadata()?.len() > 0 {
                fields.push((n, p))
            }
        }
    }
    fields
        .into_iter()
        .max()
        .context("未发现非零步末场，不能确认结果")
}

// Read headers and the last complete row only. Never load 3D DAT files to read monitors.
fn monitor(p: &Path) -> Result<Option<Value>> {
    let mut f = File::open(p)?;
    let size = f.metadata()?.len();
    let mut head = vec![0; size.min(8192) as usize];
    f.read_exact(&mut head)?;
    let text = String::from_utf8_lossy(&head);
    let Some(header) = text.lines().find(|l| l.trim_start().starts_with("#iter")) else {
        return Ok(None);
    };
    let keys = header.split_whitespace().skip(1).collect::<Vec<_>>();
    if keys.is_empty() {
        return Ok(None);
    }
    let offset = size.saturating_sub(32768);
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::new();
    f.take(32768).read_to_end(&mut buf)?;
    let content = String::from_utf8_lossy(&buf);
    let Some((complete, _)) = content.rsplit_once('\n') else {
        return Ok(None);
    };
    let complete = if offset > 0 {
        complete.split_once('\n').map_or("", |(_, rest)| rest)
    } else {
        complete
    };
    for line in complete.lines().rev().take(10) {
        let mut words = line.split_whitespace();
        let Some(iter) = words.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        let Ok(values) = words.map(str::parse::<f64>).collect::<Result<Vec<_>, _>>() else {
            continue;
        };
        if values.len() != keys.len() || !values.iter().all(|x| x.is_finite()) {
            continue;
        }
        let fields: std::collections::BTreeMap<_, _> = keys.iter().copied().zip(values).collect();
        return Ok(Some(
            json!({"file":p.file_name().and_then(|v|v.to_str()),"iteration":iter,"values":fields}),
        ));
    }
    Ok(None)
}
fn monitors(dir: &Path, only_residual: bool) -> Result<Value> {
    let mut rows = vec![];
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().to_string();
        if !name.starts_with("region-")
            || !name.ends_with(".dat")
            || (only_residual && !name.ends_with("-Residual.dat"))
            || !entry.file_type()?.is_file()
        {
            continue;
        }
        if let Some(row) = monitor(&entry.path())? {
            rows.push(row);
        }
    }
    rows.sort_by_key(|r| r["file"].to_string());
    Ok(json!(rows))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp() -> PathBuf {
        let root = std::env::temp_dir().join(format!("qsolver-test-{}", unique_id()));
        fs::create_dir(&root).unwrap();
        root
    }
    #[test]
    fn monitor_ignores_partial_rows_nonfinite_and_3d_results() {
        let root = temp();
        let file = root.join("region-00-Residual.dat");
        let mut text = String::from(" #iter continuity U.x walltime lefttime\n");
        for i in 1..3000 {
            text.push_str(&format!("{i} 0.25 0.1 5 10\n"));
        }
        text.push_str("3000 NaN 0.2 7 9\n3001 0.21");
        fs::write(file, text).unwrap();
        fs::write(root.join("Case-00023.dat"), "#iter p\n42 1\n").unwrap();
        fs::write(
            root.join("region-00-Mz.dat"),
            "#moment unit: Nm\n#iter Total.z\n2999 2.5e-3\n",
        )
        .unwrap();
        let m = monitors(&root, true).unwrap();
        assert_eq!(m[0]["iteration"], 2999);
        assert_eq!(m[0]["values"]["continuity"], 0.25);
        let all = monitors(&root, false).unwrap();
        assert_eq!(all.as_array().unwrap().len(), 2);
        assert_eq!(all[0]["values"]["Total.z"], 0.0025);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn no_old_field_or_corrupt_receipt() {
        let root = temp();
        let qfx = root.join("Fan.qfx");
        fs::write(&qfx, b"qfx").unwrap();
        for name in ["Fan-00000.dat", "region-00-54.dat"] {
            fs::write(root.join(name), "ignored").unwrap();
        }
        assert!(latest_field(&root).is_err());
        let field = root.join("Fan-00054.dat");
        fs::write(&field, b"field").unwrap();
        let mut s = json!({"state":"finished","exit":0,"iteration":54,"field":field,"field_sha":sha256(&field).unwrap(),"qfx":qfx,"qfx_sha":sha256(&qfx).unwrap(),"progress":[{"iteration":53}]});
        assert!(verify(&root, &s).is_err());
        s["progress"][0]["iteration"] = json!(54);
        verify(&root, &s).unwrap();
        fs::write(field, b"tampered").unwrap();
        assert!(verify(&root, &s).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn restart_and_conflict_do_not_start_again() {
        let root = temp();
        for id in ["..", "x/y", "x\\y", "c:", ""] {
            assert!(directory(&root, id).is_err());
        }
        let dir = directory(&root, "one").unwrap();
        fs::create_dir_all(&dir).unwrap();
        let source = root.join("case.qfx");
        fs::write(&source, "A").unwrap();
        let mut state = json!({"job_id":"one","directory":dir,"state":"running","source":source,"cores":2,"source_sha":sha256(&source).unwrap(),"worker_pid":std::process::id()});
        write_json(&dir.join("state.json"), &state).unwrap();
        write_json(&pointer(&root), &json!({"job_id":"one"})).unwrap();
        assert!(summary(&root).unwrap().contains("running"));
        assert!(!start(&root, "one", &source, root.clone(), 2, 0).unwrap());
        assert!(start(&root, "two", &source, root.clone(), 2, 0).is_err());
        state["worker_pid"] = json!(2147483647);
        write_json(&dir.join("state.json"), &state).unwrap();
        assert_eq!(snapshot(&root, "one").unwrap()["state"], "unknown");
        assert!(start(&root, "two", &source, root.clone(), 2, 0).is_err());
        fs::write(&source, "B").unwrap();
        assert!(start(&root, "one", &source, root.clone(), 2, 0).is_err());
        assert!(!directory(&root, "two").unwrap().exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn live_mode_and_cancelled_wait_cannot_submit() {
        let root = temp();
        let dir = directory(&root, "sample").unwrap();
        fs::create_dir_all(&dir).unwrap();
        write_json(&dir.join("state.json"),&json!({"directory":dir,"state":"running","worker_pid":std::process::id(),"job_id":"sample"})).unwrap();
        let mut cfg = crate::config::Config::default();
        cfg.qflux.live_gui = true;
        let mut wf = crate::workflow::Workflow::default();
        wf.reset(root.to_string_lossy().to_string());
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut |_| {},
        };
        assert!(tool(&json!({"action":"start","job_id":"x"}), &mut ctx)
            .unwrap_err()
            .to_string()
            .contains("GUI"));
        assert!(tool(&json!({"action":"wait","job_id":"sample"}), &mut ctx)
            .unwrap_err()
            .to_string()
            .contains("取消等待"));
        assert_eq!(snapshot(&root, "sample").unwrap()["state"], "running");
        fs::remove_dir_all(root).unwrap();
    }

    /// 合成一条任务记录；pid/worker_pid 指向不存在的进程，避免测试误杀本机程序。
    fn job(root: &Path, id: &str, state: &str, submitted: &str) -> PathBuf {
        let dir = directory(root, id).unwrap();
        fs::create_dir_all(&dir).unwrap();
        write_json(
            &dir.join("state.json"),
            &json!({
                "job_id": id,
                "directory": dir,
                "state": state,
                "submitted": submitted,
                "pid": 4294967294u32,
                "worker_pid": 4294967293u32,
                "token": "secret-token-value",
            }),
        )
        .unwrap();
        dir
    }

    /// 让记录中的监督进程指向当前（存活）进程；只用于读路径与拒绝分支测试。
    fn live_worker(dir: &Path) {
        let path = dir.join("state.json");
        let mut state = read(&path).unwrap();
        state["worker_pid"] = json!(std::process::id());
        write_json(&path, &state).unwrap();
    }

    #[test]
    fn state_labels_and_terminal_set_include_cancelled() {
        for (state, label) in [
            ("queued", "排队中"),
            ("running", "求解中"),
            ("finished", "已完成"),
            ("failed", "失败"),
            ("timed_out", "超时"),
            ("cancelled", "已中止"),
            ("unknown", "状态不明"),
            ("untracked", "未跟踪"),
        ] {
            assert_eq!(state_label(state), label);
        }
        assert!(terminal(&json!({"state":"cancelled"})));
        assert!(!terminal(&json!({"state":"running"})));
        assert!(stoppable(&json!({"state":"queued"})));
        assert!(!stoppable(&json!({"state":"cancelled"})));
        assert!(abnormal(&json!({"state":"untracked"})));
        assert!(!abnormal(&json!({"state":"failed"})));
    }

    #[test]
    fn list_sorts_by_submitted_desc_and_skips_broken_records() {
        let root = temp();
        job(&root, "alpha", "finished", "2026-12-15 08:00:00");
        live_worker(&job(&root, "beta", "running", "2026-12-15 09:00:00"));
        let broken = directory(&root, "broken").unwrap();
        fs::create_dir_all(&broken).unwrap();
        fs::write(broken.join("state.json"), "{not json").unwrap();
        let missing = directory(&root, "missing").unwrap();
        fs::create_dir_all(&missing).unwrap();
        let list = list(&root);
        assert_eq!(list.unreadable, 2, "损坏与缺记录都要计入无法读取");
        assert_eq!(
            list.rows.iter().map(|row| row.job_id.as_str()).collect::<Vec<_>>(),
            vec!["beta", "alpha"],
            "按提交时间倒序"
        );
        assert_eq!(list.rows[0].state, "running");
        assert_eq!(list.rows[0].elapsed_s, None, "没有 started 时不估算耗时");
        // 面板数据不经序列化携带 token，任何字段都不应泄漏凭据。
        let rendered = format!("{:?}", list.rows);
        assert!(!rendered.contains("secret-token-value"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn list_is_read_only_and_keeps_state_bytes_and_mtime() {
        let root = temp();
        let dir = job(&root, "quiet", "finished", "2026-12-15 08:00:00");
        let path = dir.join("state.json");
        let before = fs::read(&path).unwrap();
        let mtime = path.metadata().unwrap().modified().unwrap();
        for _ in 0..3 {
            let list = list(&root);
            assert_eq!(list.rows.len(), 1);
            assert_eq!(snapshot(&root, "quiet").unwrap()["state"], "finished");
        }
        assert_eq!(fs::read(&path).unwrap(), before, "刷新不得改写 state.json");
        assert_eq!(
            path.metadata().unwrap().modified().unwrap(),
            mtime,
            "刷新不得触碰 state.json 修改时间"
        );
        fs::remove_dir_all(root).unwrap();
    }

}
