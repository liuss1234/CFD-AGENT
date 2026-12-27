//! One independent QSolver supervisor per local case. Querying is always read-only.
mod direct;
mod fan;
mod monitors;
pub(crate) use monitors::final_tables;
pub(crate) mod standalone;
pub(crate) mod tasks;
use monitors::{monitors, Tables};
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
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::Ordering,
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
struct Request {
    /// S2-03：旧 payload 没有 root；默认空值，按任务目录反推案例根目录。
    #[serde(default)]
    root: PathBuf,
    dir: PathBuf,
    install: PathBuf,
    cores: u32,
    timeout: u64,
    token: String,
}

impl Request {
    /// 兼容旧 payload：root 缺失时从 `root/03_project/qflux_runs/job-*` 反推。
    fn case_root(&self) -> PathBuf {
        if self.root.as_os_str().is_empty() {
            self.dir
                .ancestors()
                .nth(3)
                .map(Path::to_path_buf)
                .unwrap_or_else(|| self.dir.clone())
        } else {
            self.root.clone()
        }
    }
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
fn derive(s: Value, dir: &Path) -> Value {
    derive_with(s, dir, |pid, expected| {
        if !crate::agent::pid_alive(pid) {
            return Seen::Gone;
        }
        presence(true, crate::process::pid_image_name(pid), expected)
    })
}

/// 派生状态的实现，进程可用性由 `lookup` 决定，便于测试「读不到映像名」的分支。
fn derive_with(
    mut s: Value,
    dir: &Path,
    lookup: impl Fn(u32, &[String]) -> Seen,
) -> Value {
    if !terminal(&s) {
        // 只有映像名明确不符（PID 复用）或进程已退出才降级；读不到映像名时保持原状态，
        // 否则健康任务会被误降级，用户标记失败后仍会被存活的 worker 回写成 running。
        let worker = worker_names();
        let solver = ["qsolver".to_string()];
        let query = |key: &str, expected: &[String]| match record_pid(&s, key) {
            Some(pid) => lookup(pid, expected),
            None => Seen::Gone,
        };
        let worker_seen = query("worker_pid", &worker);
        let solver_seen = query("pid", &solver);
        if worker_seen == Seen::Gone {
            s["state"] = if solver_seen == Seen::Gone {
                json!("unknown")
            } else {
                json!("untracked")
            };
            s["warning"] = json!("监控进程不可用，需核查原任务与产物，禁止自动重投");
        } else if worker_seen == Seen::Unverified {
            s["warning"] =
                json!("无法确认监控进程身份（读不到映像名），状态保持当前值；请用进程管理器核查后再操作");
        }
    }
    // 忽略尚未换行的尾段。结束后必须核对最后一个完整行，不能跳过已落盘的坏行。
    let mode = if s["state"] == "finished" {
        Tables::Final
    } else {
        Tables::Progress
    };
    s["progress"] = monitors(dir, mode).unwrap_or_else(|_| json!([]));
    s
}

pub(crate) fn snapshot(root: &Path, id: &str) -> Result<Value> {
    let dir = directory(root, id)?;
    let s = read(&dir.join("state.json")).context("请核对任务记录，勿自动重投")?;
    ensure!(
        s["job_id"] == id && s["directory"].as_str().is_some_and(|d| Path::new(d) == dir),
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

// 旧后台专用列表仅用于兼容性回归；生产结果页使用 task_view 的同一次扫描。
#[cfg(test)]
#[derive(Clone, Debug, Default)]
pub(crate) struct JobList {
    pub rows: Vec<JobRow>,
    /// 无法读取的任务记录数量（损坏/超大/目录被删）
    pub unreadable: usize,
}

/// 面板展示上限：按提交时间倒序，最多 20 条。
#[cfg(test)]
const LIST_LIMIT: usize = 20;
/// 单次列表最多检查的任务目录数，避免超大运行目录拖慢刷新。
const LIST_SCAN_LIMIT: usize = 200;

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
#[cfg(test)]
pub(crate) fn list(root: &Path) -> JobList {
    let runs = root.join(DIR_PROJECT).join("qflux_runs");
    let mut rows = Vec::new();
    let mut unreadable = 0usize;
    let Ok(entries) = fs::read_dir(&runs) else {
        return JobList::default();
    };
    for entry in entries.flatten().take(LIST_SCAN_LIMIT) {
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

/// 获取任务提交/中止锁：短暂等待而不是立即失败，避免并发提交与中止互相打断。
fn lock_jobs(parent: &Path) -> Result<File> {
    let guard = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(parent.join("job.lock"))?;
    let mut waited = 0u64;
    loop {
        match guard.try_lock() {
            Ok(()) => return Ok(guard),
            Err(error) if waited < 1500 => {
                std::thread::sleep(Duration::from_millis(25));
                waited += 25;
                let _ = error;
            }
            Err(error) => {
                return Err(anyhow::anyhow!(
                    "有任务正在提交或中止，请稍后重试：{error}"
                ))
            }
        }
    }
}

/// 中止排队中/运行中的任务：只结束任务记录里的进程，不删除任何产物。
pub(crate) fn stop(root: &Path, id: &str) -> Result<Value> {
    let dir = directory(root, id)?;
    let path_state = dir.join("state.json");
    ensure!(
        path_state.try_exists().unwrap_or(false) && !path_state.is_symlink(),
        "任务记录不存在"
    );
    // 与 start 共用提交锁：并发 stop 在锁内串行，先到者结束进程并写终态，
    // 后到者重新读取记录后看到终态，只返回说明、不再重复结束进程。
    let parent = dir.parent().context("任务目录异常")?;
    let _guard = lock_jobs(parent)?;
    let mut s = read(&path_state).context("任务记录损坏，请先核查")?;
    ensure!(
        s["job_id"] == id && s["directory"] == json!(dir),
        "任务记录不匹配"
    );
    let current = s["state"].as_str().unwrap_or("unknown").to_string();
    if terminal(&s) {
        s.as_object_mut().unwrap().remove("token");
        s["stop_ignored"] = json!(true);
        s["notice"] = json!(format!("任务已是终态（{current}），未做修改"));
        return Ok(s);
    }
    if !stoppable(&s) {
        s.as_object_mut().unwrap().remove("token");
        s["stop_ignored"] = json!(true);
        s["notice"] = json!(format!(
            "任务状态为 {current}，只有排队中或求解中可中止；请先核查再处置"
        ));
        return Ok(s);
    }

    let worker = record_pid(&s, "worker_pid");
    let solver = record_pid(&s, "pid");
    let had_worker = worker.is_some_and(crate::agent::pid_alive);
    let had_solver = solver.is_some_and(crate::agent::pid_alive);
    // 先结束监督进程树（Windows 上 /T 会连同 QSolver 一起结束），并确认确实退出。
    if let Some(pid) = worker.filter(|pid| crate::agent::pid_alive(*pid)) {
        terminate(pid, &worker_names(), "监督进程")?;
    }
    finish_stop(&path_state, &id, &dir, had_worker, had_solver)
}


/// 结束一个已核对身份的进程；身份不符或查不到时拒绝，避免 PID 复用导致误杀。
fn terminate(pid: u32, expected: &[String], label: &str) -> Result<()> {
    match identify(pid, expected) {
        ProcMatch::Matched => {
            crate::process::kill_pid_tree(pid);
            ensure!(
                crate::process::wait_pid_gone(pid, Duration::from_secs(3)),
                "{label} {pid} 未退出，任务未标记中止"
            );
            Ok(())
        }
        ProcMatch::Reused => bail!(
            "{label} {pid} 的映像名与任务记录不一致（PID 可能已被其他进程复用），已拒绝结束该进程，任务未标记中止；记录会显示为「需核查」，确认原进程已结束后用「标记为失败（保留产物）」（qflux_job action=resolve_failed）收口"
        ),
        ProcMatch::Unknown => bail!("无法确认{label} {pid} 的身份，未中止；请核查进程后再试"),
    }
}

/// 结束进程后的收敛：按「最新记录」补杀求解进程、识别终态并写 cancelled。
///
/// 单独拆出以便测试排队→求解过渡窗口：初始快照可能是 queued、磁盘上已是 running。
pub(crate) fn finish_stop(
    path_state: &Path,
    id: &str,
    dir: &Path,
    had_worker: bool,
    had_solver: bool,
) -> Result<Value> {
    // 结束进程后再读一次记录：queued→running 过渡窗口里监督进程可能刚写入 running 与
    // 求解 pid，必须先按最新记录补杀求解进程再落终态，否则会留下孤儿进程。
    let mut latest = read(path_state).context("任务记录损坏，请先核查")?;
    ensure!(
        latest["job_id"] == json!(id) && latest["directory"] == json!(dir),
        "任务记录已被外部修改，请刷新后重新核查"
    );
    if let Some(pid) = record_pid(&latest, "pid").filter(|pid| crate::agent::pid_alive(*pid)) {
        terminate(pid, &["qsolver".to_string()], "求解进程")?;
        latest = read(path_state).context("任务记录损坏，请先核查")?;
        ensure!(
            latest["job_id"] == json!(id) && latest["directory"] == json!(dir),
            "任务记录已被外部修改，请刷新后重新核查"
        );
    }
    // 监督进程退出时自己会写终态：此时保留它的结论，不再覆盖。
    if terminal(&latest) {
        let mut out = latest;
        out.as_object_mut().unwrap().remove("token");
        let ended = out["state"].as_str().unwrap_or("unknown").to_string();
        out["stop_ignored"] = json!(true);
        out["notice"] = json!(format!("进程结束时任务已进入终态（{ended}），未改写记录"));
        return Ok(out);
    }
    ensure!(
        stoppable(&latest),
        "任务状态为 {}，只有排队中或求解中可中止；请先核查再处置",
        latest["state"].as_str().unwrap_or("unknown")
    );
    let mut state = latest.clone();
    state["state"] = json!("cancelled");
    state["cancelled_at"] = json!(crate::store::now_text());
    state["cancel_reason"] = json!("用户中止");
    if !had_worker && !had_solver {
        state["warning"] = json!("进程已不存在，按用户中止处理");
    }
    state.as_object_mut().unwrap().remove("token");
    guarded_write(&path_state, &latest, &state)
        .context("任务记录在写入前被外部修改，请刷新后重新核查")?;
    Ok(state)
}

/// 进程可用性：只有明确不符才算失效，读不到映像名不算失效。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Seen {
    /// 存活且映像名匹配。
    Present,
    /// 存活但读不到映像名，无法确认身份。
    Unverified,
    /// 已退出或映像名不符（PID 被复用）。
    Gone,
}

/// 由「是否存活 + 映像名」判定进程可用性。
fn presence(alive: bool, image: Option<String>, expected: &[String]) -> Seen {
    if !alive {
        return Seen::Gone;
    }
    match image {
        None => Seen::Unverified,
        Some(name) => {
            let base = name.trim_end_matches(".exe");
            if expected
                .iter()
                .any(|item| item.trim_end_matches(".exe").eq_ignore_ascii_case(base))
            {
                Seen::Present
            } else {
                Seen::Gone
            }
        }
    }
}

/// PID 复用防护的判定结果。
enum ProcMatch {
    /// 映像名与任务记录一致，可以结束。
    Matched,
    /// 同名 PID 已被别的程序占用：拒绝结束并交由人工处置，不写终态。
    Reused,
    /// 查不到映像名：拒绝结束，避免误杀无关进程。
    Unknown,
}

fn identify(pid: u32, expected: &[String]) -> ProcMatch {
    match crate::process::pid_image_name(pid) {
        None => ProcMatch::Unknown,
        Some(name) => {
            let base = name.trim_end_matches(".exe");
            if expected
                .iter()
                .any(|item| item.trim_end_matches(".exe").eq_ignore_ascii_case(base))
            {
                ProcMatch::Matched
            } else {
                ProcMatch::Reused
            }
        }
    }
}

/// 监督进程的映像名：当前可执行文件名（worker 由自身二进制派生）。
fn worker_names() -> Vec<String> {
    let mut names = vec!["qflux-agent".to_string()];
    if let Some(name) = std::env::current_exe()
        .ok()
        .and_then(|path| path.file_name().map(|value| value.to_string_lossy().to_string()))
    {
        names.push(name);
    }
    names
}

/// 最近一次任务的派生状态（只读）；无任务或记录损坏时返回 None。
pub(crate) fn latest_status(root: &Path) -> Option<Value> {
    let id = latest(root).ok().flatten()?;
    snapshot(root, &id).ok()
}

/// 只读核查详情：状态字段、PID 存活、日志与末场存在性、最近残差。
pub(crate) fn inspect(root: &Path, id: &str) -> Result<Value> {
    let dir = directory(root, id)?;
    let raw = read(&dir.join("state.json")).context("任务记录损坏，无法核查")?;
    ensure!(
        raw["job_id"] == id && raw["directory"] == json!(dir),
        "任务记录不匹配"
    );
    let derived = derive(raw.clone(), &dir);
    let mut files = serde_json::Map::new();
    for name in ["stdout.log", "stderr.log", "worker.log", "timeline.txt"] {
        let path = dir.join(name);
        files.insert(
            name.to_string(),
            json!({
                "exists": path.is_file(),
                "size": path.metadata().map(|meta| meta.len()).unwrap_or(0),
            }),
        );
    }
    let field = latest_field(&dir).ok();
    files.insert(
        "field".to_string(),
        json!({
            "exists": field.is_some(),
            // 仅展示末场文件名，不带本地目录或可疑凭据信息。
            "path": field.as_ref().and_then(|(_,p)|p.file_name()?.to_str()).filter(|s|crate::task_view::public_label(s)),
            "size": field.as_ref().and_then(|(_, path)| path.metadata().ok()).map(|meta| meta.len()).unwrap_or(0),
            "iteration": field.as_ref().map(|(step, _)| *step),
        }),
    );
    // 核查仅输出白名单字段，不把完整 state、日志、嵌套配置或凭据送入 UI。
    let public = crate::task_view::public_label;
    let safe_state = |v: &Value| v.as_str().and_then(crate::task_view::public_state);
    let time = |key: &str| raw[key].as_str().filter(|s| parse_local(s).is_some());
    let mut progress = derived["progress"].clone();
    for item in progress.as_array_mut().into_iter().flatten() {
        if let Some(metrics) = item["values"].as_object_mut() {
            metrics.retain(|k, _| public(k));
        }
        if !item["file"].as_str().is_some_and(public) {
            item["file"] = Value::Null;
        }
    }
    let detail = json!({
        "readonly":true, "state":safe_state(&derived["state"]), "recorded_state":safe_state(&raw["state"]),
        "worker_pid":record_pid(&raw,"worker_pid"),"pid":record_pid(&raw,"pid"),
        "worker_alive":record_pid(&raw, "worker_pid").is_some_and(crate::agent::pid_alive),
        "pid_alive":record_pid(&raw, "pid").is_some_and(crate::agent::pid_alive),
        "submitted":time("submitted"),"started":time("started"),"ended":time("ended"),
        "identity_warning":derived["warning"].is_string(), "files":files, "progress":progress
    });
    Ok(detail)
}

/// 「标记为失败（保留产物）」：仅异常态可用，不删除、不移动任何文件。
pub(crate) fn resolve_failed(root: &Path, id: &str, reason: &str) -> Result<Value> {
    let reason = reason.trim();
    let length = reason.chars().count();
    ensure!(!reason.is_empty(), "必须填写标记失败的原因");
    ensure!(length <= 200, "原因最多 200 字，当前 {length} 字");
    let dir = directory(root, id)?;
    let path_state = dir.join("state.json");
    ensure!(
        path_state.try_exists().unwrap_or(false) && !path_state.is_symlink(),
        "任务记录不存在"
    );
    let raw = read(&path_state).context("任务记录损坏，请先核查")?;
    ensure!(
        raw["job_id"] == id && raw["directory"] == json!(dir),
        "任务记录不匹配"
    );
    let derived = derive(raw.clone(), &dir);
    ensure!(
        abnormal(&derived),
        "只有状态不明或未跟踪的任务可以标记失败，当前为 {}",
        derived["state"].as_str().unwrap_or("unknown")
    );
    let mut state = raw.clone();
    state["state"] = json!("failed");
    state["resolved_by"] = json!("user");
    state["resolved_reason"] = json!(reason);
    state["resolved_at"] = json!(crate::store::now_text());
    let mut events = state["events"].as_array().cloned().unwrap_or_default();
    events.push(json!({
        "at": crate::store::now_text(),
        "action": "resolve_failed",
        "by": "user",
        "reason": reason,
        "from": derived["state"],
    }));
    // 只保留最近 20 条事件，避免状态文件无限增长。
    if events.len() > 20 {
        events.drain(0..events.len() - 20);
    }
    state["events"] = json!(events);
    state.as_object_mut().unwrap().remove("token");
    // 写前再次比对磁盘内容：外部修改后拒绝覆盖，要求重新核查。
    guarded_write(&path_state, &raw, &state)?;
    Ok(state)
}

/// 校验磁盘记录仍是刚才读到的那份，再原子替换写入。
fn guarded_write(path: &Path, expected: &Value, state: &Value) -> Result<()> {
    let fresh = read(path).context("任务记录损坏，请先核查")?;
    ensure!(
        fresh == *expected,
        "任务记录已被外部修改，请重新核查后再标记失败"
    );
    write_json(path, state)
}

pub(crate) fn summary(root: &Path) -> Option<String> {
    let id = match latest(root) {
        Ok(Some(id)) => id,
        Ok(None) => return tasks::prior_work(root).map(str::to_owned),
        Err(e) => return Some(format!("本地任务索引异常：{e}")),
    };
    Some(match snapshot(root, &id) {
        Ok(s) => {
            let progress = s["progress"].as_array().map(Vec::as_slice).unwrap_or_default();
            let step = match tasks::common_step(progress) {
                Ok(n) => format!("第 {n} 步"),
                Err(crate::task_view::ResidualIssue::DifferentSteps) => "各区末步不一致".into(),
                Err(_) => "缺完整残差，步号未知".into(),
            };
            let advice = directory(root, &id).ok()
                .and_then(|d| fan::diagnose(&d, &s, false))
                .map(|v| format!("\n风机诊断：{} {}", v["summary"].as_str().unwrap_or_default(), v["action"].as_str().unwrap_or_default()))
                .unwrap_or_default();
            format!(
                "QSolver {id} · {} · PID {} · {step}。用 qflux_job 查询详情，勿重复提交。{advice}",
                s["state"].as_str().unwrap_or("?"),
                s["pid"]
            )
        }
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
            None => return Ok(match tasks::prior_work(root) {
                Some(hint) => json!({"state":"review_required", "note":hint}),
                None => json!({"state":"none"}),
            }.to_string()),
        },
    };
    let dir = directory(root, &id)?;
    if action == "stop" {
        let mut s = stop(root, &id)?;
        let ignored = s["stop_ignored"] == json!(true);
        s.as_object_mut().unwrap().remove("token");
        s["stopped"] = json!(!ignored && s["state"] == "cancelled");
        if !ignored {
            (ctx.emit)(ToolEv::Log(format!(
                "已中止 {id}；任务目录、日志与末场保留，不会自动重投"
            )));
        }
        return Ok(s.to_string());
    }
    if action == "resolve_failed" {
        let reason = args["reason"].as_str().unwrap_or_default();
        let mut s = resolve_failed(root, &id, reason)?;
        s.as_object_mut().unwrap().remove("token");
        (ctx.emit)(ToolEv::Log(format!(
            "已将异常任务 {id} 标记为失败（保留产物）"
        )));
        return Ok(s.to_string());
    }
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
        // v0.1.59 A1/A2：离线长任务同样先过统一预检闸门，避免绕过求解前检查。
        crate::precheck::solve_gate(&root, ctx.cfg).map_err(|error| anyhow::anyhow!("{error:#}"))?;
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
            s["monitors"] = monitors(&dir, Tables::All)?;
            s["query_s"] = json!(start.elapsed().as_secs_f64());
        }
        if action != "wait"
            || terminal(&s)
            || matches!(s["state"].as_str(), Some("unknown" | "untracked"))
            || start.elapsed().as_secs() >= limit
        {
            if let Some(review) = fan::diagnose(&dir, &s, action == "verify") {
                s["fan_diagnosis"] = review;
            }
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

/// 工程必须是提交时复制到本作业的独立非空 QFX；签名正确也不能交换工程和末场。
/// 老记录可能没有 source，此时仍检查目录、实际文件、扩展名和独立性。
fn valid_project_slot(dir: &Path, state: &Value) -> bool {
    let Some(case) = state["qfx"].as_str().map(Path::new) else {
        return false;
    };
    case.parent() == Some(dir)
        && case.extension().is_some_and(|x| x.eq_ignore_ascii_case("qfx"))
        && state["source"].as_str().is_none_or(|src| Path::new(src).file_name() == case.file_name())
        && case.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() > 0)
        && real_path(case) == real_path(dir).join(case.file_name().unwrap_or_default())
        // 两种格式的内容也必须独立，防止用指向同一 DAT 的硬链接冒充 QFX。
        && state["field_sha"] != state["qfx_sha"]
}

fn verify(dir: &Path, state: &Value) -> Result<()> {
    if state["state"] == "cancelled" {
        bail!("任务已中止（cancelled），不能作为完成结果校验");
    }
    ensure!(
        state["state"] == "finished" && state["exit"] == 0,
        "任务没有成功退出记录"
    );
    ensure!(
        valid_project_slot(dir, state),
        "需要同作业内独立、非空的 QFX 工程，不能使用末场或日志"
    );
    let (iteration, field) = latest_field(dir)?;
    ensure!(
        state["field"] == json!(field)
            && state["iteration"] == iteration
            && state["field_sha"] == sha256(&field)?,
        "末场身份或哈希不符"
    );
    let case = Path::new(state["qfx"].as_str().context("缺少工程记录")?);
    ensure!(state["qfx_sha"] == sha256(case)?, "求解工程哈希不符");
    let progress = state["progress"].as_array().context("残差记录无效")?;
    ensure!(
        !progress.is_empty() && progress.iter().all(|row| row["iteration"] == iteration),
        "末场与残差迭代步不一致"
    );
    Ok(())
}

/// Flow owns a new case. Keep admission and the private supervisor on the same side of this API.
pub(crate) fn start_flow(
    root: &Path,
    id: &str,
    input: &Path,
    expected: &str,
    cfg: &crate::config::Config,
) -> Result<()> {
    let q = &cfg.qflux;
    ensure!(
        !q.live_gui && (1..=8).contains(&q.cores) && input == root.join("03_project/model.qfx"),
        "离线任务参数不符"
    );
    let report = crate::precheck::solve_gate(root, cfg)?;
    ensure!(
        report.gate.waived.is_empty()
            && report.inputs["setup"] == "03_project/model.setup.json"
            && report.inputs["qfx"]["path"] == "03_project/model.qfx"
            && sha256(input)? == expected,
        "预检记录未绑定到当前工程或存在豁免"
    );
    // A later precheck may replace latest.json. Bind this job to its own admitted report.
    let mut file = File::create_new(root.join(crate::flow::GATE))?;
    file.write_all(&serde_json::to_vec_pretty(&report)?)?;
    file.sync_all()?;
    ensure!(
        start(
            root,
            id,
            input,
            PathBuf::from(&q.root),
            q.cores,
            q.solve_timeout_mins * 60
        )?,
        "已提交，不可重复运行"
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
    let policy = fan::prepare(path, &hash)?;
    fs::create_dir(&dir)?;
    let mark = Instant::now();
    let dest = dir.join(path.file_name().context("缺少文件名")?);
    fs::copy(path, &dest)?;
    let copy = mark.elapsed().as_secs_f64();
    let mark = Instant::now();
    ensure!(hash == sha256(&dest)?, "输入复制校验失败");
    let hash_copy = mark.elapsed().as_secs_f64();
    let fan_hash = policy.as_deref().map(|bytes| fan::freeze(&dir, bytes)).transpose()?;
    let req = Request {
        root: root.to_path_buf(),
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
    if let Some(digest) = fan_hash { state["fan_policy_sha256"] = json!(digest); }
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
        mark_worker_error(&mut s, &format!("{e:#}"));
    }
    s["ended"] = json!(crate::store::now_text());
    write_json(&state_file, &s)?;
    // 后台任务失败同样进入诊断与重跑额度，避免 qflux_job 成为绕过人工确认的入口；
    // 用户主动取消不是失败，不写诊断、不占重跑额度。
    if result.is_err() && should_record(&s) {
        record_failure(&req.case_root(), &req.dir, &s);
    }
    result
}

/// 收口 worker 失败状态；已取消/已超时必须保留原状态，不能被覆盖成 failed。
fn mark_worker_error(state: &mut Value, error: &str) {
    if !matches!(state["state"].as_str(), Some("cancelled" | "timed_out")) {
        state["state"] = if state["pid"].is_number() && state["exit"].is_null() {
            json!("unknown")
        } else {
            json!("failed")
        };
    }
    state["error"] = json!(error);
}

/// 只有真实失败与超时进入诊断与额度；取消不算失败。
fn should_record(state: &Value) -> bool {
    matches!(state["state"].as_str(), Some("failed" | "timed_out"))
}

/// 把后台失败写入统一诊断（含来源日志尾部），由预检闸门按同一失败签名计额度。
fn record_failure(root: &Path, dir: &Path, state: &Value) {
    const TAIL_BYTES: u64 = 16 * 1024;
    let mut log = state["error"].as_str().unwrap_or_default().to_string();
    // 求解输出分散在四类文件：worker 错误、solver 的 stdout/stderr、监控时间线。
    // 按字节定位尾部，避免整份读入；from_utf8_lossy 保证 GBK 等非 UTF-8 日志不会整份被跳过。
    for name in ["stdout.log", "stderr.log", "timeline.txt", "worker.log"] {
        // S2-12/S2-13：按字节读尾部，UTF-16/GBK 统一解码；轮转或截断时重开文件。
        let Some(text) = crate::textdecode::read_tail_text(&dir.join(name), TAIL_BYTES) else {
            continue;
        };
        log.push_str("\n--- ");
        log.push_str(name);
        log.push_str(" ---\n");
        log.push_str(&text);
    }
    if crate::diagnosis::looks_runtime(&log) {
        let _ = crate::diagnosis::from_failure(root, "solve", &log);
    }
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
    fan::seal(dir, s);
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
        let m = monitors(&root, Tables::Progress).unwrap();
        assert_eq!(m[0]["iteration"], 2999);
        assert_eq!(m[0]["values"]["continuity"], 0.25);
        let all = monitors(&root, Tables::All).unwrap();
        assert_eq!(all.as_array().unwrap().len(), 2);
        assert_eq!(all[0]["values"]["Total.z"], 0.0025);
        fs::remove_dir_all(root).unwrap();
    }
    /// S2-08：监控列名大小写不敏感，输出规范键且不产生重复键。
    #[test]
    fn monitor_normalizes_minsicn_case_variants() {
        let root = temp();
        for name in ["minSICN", "minsicn", "MinSICN", "MINSICN"] {
            let file = root.join(format!("region-00-{name}.dat"));
            fs::write(&file, format!("#iter {name}\n1 0.5\n")).unwrap();
        }
        let rows = monitors(&root, Tables::All).unwrap();
        for row in rows.as_array().unwrap() {
            let values = row["values"].as_object().unwrap();
            assert_eq!(values.len(), 1, "规范键必须唯一：{values:?}");
            assert_eq!(values["minSICN"], 0.5);
        }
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

    #[test]
    fn stop_only_touches_stoppable_records_and_is_idempotent() {
        let root = temp();
        for state in ["finished", "failed", "timed_out", "cancelled"] {
            let dir = job(&root, state, state, "2026-12-15 08:00:00");
            let before = fs::read(dir.join("state.json")).unwrap();
            let result = stop(&root, state).unwrap();
            assert_eq!(result["stop_ignored"], true, "{state} 应幂等返回当前状态");
            assert_eq!(fs::read(dir.join("state.json")).unwrap(), before, "{state} 状态文件不得改变");
        }
        // 非终态但进程已不存在：收敛为 cancelled 并给出说明。
        let dir = job(&root, "ghost", "running", "2026-12-15 09:00:00");
        let stopped = stop(&root, "ghost").unwrap();
        assert_eq!(stopped["state"], "cancelled");
        assert_eq!(stopped["cancel_reason"], "用户中止");
        assert!(stopped["cancelled_at"].as_str().is_some());
        assert!(stopped["warning"].as_str().unwrap().contains("进程已不存在"));
        assert!(!stopped.to_string().contains("secret-token-value"));
        let after = read(&dir.join("state.json")).unwrap();
        assert_eq!(after["state"], "cancelled");
        assert!(after["token"].is_null(), "写回时移除 token");
        // 再次 stop 幂等，不重复处理。
        let again = stop(&root, "ghost").unwrap();
        assert_eq!(again["stop_ignored"], true);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn job_tool_stop_and_resolve_keep_stage_and_hide_token() {
        let root = temp();
        job(&root, "mid", "running", "2026-12-15 09:00:00");
        job(&root, "odd", "unknown", "2026-12-15 08:00:00");
        let mut cfg = crate::config::Config::default();
        let mut wf = crate::workflow::Workflow::default();
        wf.reset(root.to_string_lossy().to_string());
        wf.stage = crate::workflow::Stage::Solve;
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut |_| {},
        };
        // stop / resolve_failed 是任务级操作，不得推进或回退工作流阶段。
        let stopped = tool(&json!({"action":"stop","job_id":"mid"}), &mut ctx).unwrap();
        assert!(stopped.contains("\"state\":\"cancelled\""), "{stopped}");
        assert!(!stopped.contains("secret-token-value"), "{stopped}");
        assert_eq!(ctx.wf.stage, crate::workflow::Stage::Solve);
        assert!(tool(&json!({"action":"resolve_failed","job_id":"odd"}), &mut ctx).is_err());
        let resolved = tool(
            &json!({"action":"resolve_failed","job_id":"odd","reason":"进程异常退出"}),
            &mut ctx,
        )
        .unwrap();
        assert!(resolved.contains("\"resolved_by\":\"user\""), "{resolved}");
        assert!(!resolved.contains("secret-token-value"), "{resolved}");
        assert_eq!(ctx.wf.stage, crate::workflow::Stage::Solve);
        // stop 后 get_state 摘要不再显示 finished/运行中。
        let status = tool(&json!({"action":"status","job_id":"mid"}), &mut ctx).unwrap();
        assert!(status.contains("cancelled"), "{status}");
        let verified = tool(&json!({"action":"verify","job_id":"mid"}), &mut ctx).unwrap_err();
        assert!(verified.to_string().contains("已中止"), "{verified}");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stop_rejects_cross_case_and_invalid_ids_without_killing_processes() {
        let root = temp();
        let other = temp();
        job(&root, "alpha", "running", "2026-12-15 09:00:00");
        assert!(stop(&other, "alpha").is_err(), "跨案例任务必须拒绝");
        for id in ["..", "a/b", ""] {
            assert!(stop(&root, id).is_err(), "非法 job_id 必须拒绝：{id}");
        }
        // 记录中的 PID 已不存在，派生状态为 unknown；任何拒绝分支都不得改写记录。
        assert_eq!(snapshot(&root, "alpha").unwrap()["state"], "unknown");
        // 合成记录指向无害进程时，拒绝分支不得误杀该进程。
        let mut harmless = std::process::Command::new(crate::test_python())
            .args(["-c", "import time; time.sleep(30)"])
            .spawn()
            .unwrap();
        let dir = directory(&root, "harmless").unwrap();
        fs::create_dir_all(&dir).unwrap();
        write_json(
            &dir.join("state.json"),
            &json!({
                "job_id": "harmless",
                "directory": dir,
                "state": "finished",
                "pid": harmless.id(),
                "worker_pid": 4294967293u32,
            }),
        )
        .unwrap();
        let ignored = stop(&root, "harmless").unwrap();
        assert_eq!(ignored["stop_ignored"], true);
        assert!(crate::agent::pid_alive(harmless.id()), "终态任务的中止必须不改动进程");
        let _ = harmless.kill();
        let _ = harmless.wait();
        fs::remove_dir_all(root).unwrap();
        fs::remove_dir_all(other).unwrap();
    }

    /// AC-16 反例：记录为 running 但 PID 已被无害进程复用时，拒绝中止且不误杀。
    #[test]
    fn stop_refuses_reused_pid_without_killing_or_writing_terminal() {
        let root = temp();
        let dir = job(&root, "reuse", "running", "2026-12-15 09:00:00");
        let mut harmless = std::process::Command::new(crate::test_python())
            .args(["-c", "import time; time.sleep(30)"])
            .spawn()
            .unwrap();
        let mut state = read(&dir.join("state.json")).unwrap();
        state["pid"] = json!(harmless.id());
        write_json(&dir.join("state.json"), &state).unwrap();
        let error = stop(&root, "reuse").unwrap_err().to_string();
        assert!(error.contains("复用"), "{error}");
        let on_disk = read(&dir.join("state.json")).unwrap();
        assert_eq!(on_disk["state"], "running", "拒绝中止时不得改写记录");
        assert!(
            crate::agent::pid_alive(harmless.id()),
            "PID 被复用时不得结束该进程"
        );
        let _ = harmless.kill();
        let _ = harmless.wait();
        fs::remove_dir_all(root).unwrap();
    }

    /// N-1：queued→running 过渡窗口里磁盘记录已变成 running，仍要收敛为 cancelled。
    #[test]
    fn stop_converges_when_record_transitions_to_running_during_abort() {
        let root = temp();
        let dir = job(&root, "race", "queued", "2026-12-15 09:05:00");
        // 初始快照是 queued；结束进程后监督进程已写入 running 与进度字段。
        let mut latest = read(&dir.join("state.json")).unwrap();
        latest["state"] = json!("running");
        latest["started"] = json!("2026-12-15 09:05:02");
        latest["progress"] = json!([{"iteration": 1u64, "values": {"continuity": 3.0e-4}}]);
        write_json(&dir.join("state.json"), &latest).unwrap();
        let stopped = finish_stop(&dir.join("state.json"), "race", &dir, true, false).unwrap();
        assert_eq!(stopped["state"], "cancelled", "{stopped}");
        assert_eq!(stopped["progress"][0]["iteration"], 1, "过渡期写入的进度要保留");
        let on_disk = read(&dir.join("state.json")).unwrap();
        assert_eq!(on_disk["state"], "cancelled");
        fs::remove_dir_all(root).unwrap();
    }

    /// 监督进程在结束过程中自己写了终态：保留其结论，不再覆盖成 cancelled。
    #[test]
    fn finish_stop_keeps_terminal_state_written_by_supervisor() {
        let root = temp();
        let dir = job(&root, "won", "queued", "2026-12-15 09:06:00");
        let mut latest = read(&dir.join("state.json")).unwrap();
        latest["state"] = json!("failed");
        latest["error"] = json!("求解进程异常退出");
        write_json(&dir.join("state.json"), &latest).unwrap();
        let out = finish_stop(&dir.join("state.json"), "won", &dir, true, false).unwrap();
        assert_eq!(out["state"], "failed");
        assert_eq!(out["stop_ignored"], true);
        let on_disk = read(&dir.join("state.json")).unwrap();
        assert_eq!(on_disk["state"], "failed");
        fs::remove_dir_all(root).unwrap();
    }

    /// Windows 的 Python 安装管理器可能只提供带 .__target__ 的启动别名；
    /// 复制别名会立即退出。只对夹具子进程使用实际解释器和它的 DLL 搜索路径。
    #[cfg(windows)]
    fn spawn_named(dir: &Path, name: &str) -> Option<std::process::Child> {
        let probe = std::process::Command::new(crate::test_python())
            .args(["-I", "-S", "-c", "import sys; sys.stdout.buffer.write(sys.executable.encode('utf-8'))"])
            .output().unwrap();
        assert!(probe.status.success(), "无法解析测试 Python 解释器");
        let source = PathBuf::from(String::from_utf8(probe.stdout).unwrap());
        let home = source.parent().unwrap();
        let exe = dir.join(format!("{name}.exe"));
        fs::copy(&source, &exe).unwrap();
        let child = std::process::Command::new(exe)
            .env("PATH", home)
            .env("PYTHONHOME", home)
            .args(["-S", "-c", "import time; time.sleep(30)"])
            .spawn().unwrap();
        Some(child)
    }

    #[cfg(not(windows))]
    fn spawn_named(dir: &Path, name: &str) -> Option<std::process::Child> {
        // /proc/<pid>/exe 必须是复制出的名称，不能是解释器的真实路径。
        let exe = dir.join(name);
        fs::copy("/bin/sleep", &exe).ok()?;
        std::process::Command::new(exe).arg("30").spawn().ok()
    }

    #[test]
    fn presence_only_degrades_on_identity_mismatch() {
        let expected = vec!["qsolver".to_string()];
        assert_eq!(presence(true, None, &expected), Seen::Unverified);
        assert_eq!(presence(true, Some("python3".into()), &expected), Seen::Gone);
        assert_eq!(
            presence(true, Some("QSolver.exe".into()), &expected),
            Seen::Present
        );
        assert_eq!(presence(false, Some("qsolver".into()), &expected), Seen::Gone);
    }

    /// Y-1：读不到映像名时不得把健康任务降级；只有 PID 复用（映像名不符）才降级。
    #[test]
    fn derive_keeps_running_when_identity_is_unreadable() {
        let root = temp();
        let dir = job(&root, "keep-run", "running", "2026-12-15 11:00:00");
        let state = read(&dir.join("state.json")).unwrap();
        let unverified = derive_with(state.clone(), &dir, |_, _| Seen::Unverified);
        assert_eq!(unverified["state"], "running", "{unverified}");
        assert!(
            unverified["warning"]
                .as_str()
                .unwrap_or_default()
                .contains("无法确认"),
            "{unverified}"
        );
        let reused = derive_with(state, &dir, |_, _| Seen::Gone);
        assert_eq!(reused["state"], "unknown", "{reused}");
        fs::remove_dir_all(root).unwrap();
    }

    /// X-1：PID 被复用后 stop 必须拒绝，但记录不能让用户只能手改 state.json：
    /// derive 降级为 unknown，resolve_failed 可收口，随后 start 不再被拦。
    #[test]
    fn reused_pid_degrades_to_unknown_and_can_be_resolved() {
        let root = temp();
        let dir = job(&root, "stuck", "running", "2026-12-15 10:00:00");
        let mut harmless = std::process::Command::new(crate::test_python())
            .args(["-c", "import time; time.sleep(30)"])
            .spawn()
            .unwrap();
        let mut state = read(&dir.join("state.json")).unwrap();
        state["pid"] = json!(harmless.id());
        write_json(&dir.join("state.json"), &state).unwrap();
        // 1) 中止被拒绝，记录仍是 running（原始记录未被改写）
        let error = stop(&root, "stuck").unwrap_err().to_string();
        assert!(error.contains("复用"), "{error}");
        assert!(error.contains("resolve_failed"), "提示要给出收口动作：{error}");
        assert_eq!(read(&dir.join("state.json")).unwrap()["state"], "running");
        // 2) 派生状态降级为 unknown，面板因此出现「核查 / 标记为失败」
        let derived = snapshot(&root, "stuck").unwrap();
        assert_eq!(derived["state"], "unknown", "{derived}");
        // 3) resolve_failed 能收口，且不需要手改 state.json
        let resolved = resolve_failed(&root, "stuck", "原进程已被复用，人工确认结束").unwrap();
        assert_eq!(resolved["state"], "failed");
        assert_eq!(resolved["resolved_by"], "user");
        let on_disk = read(&dir.join("state.json")).unwrap();
        assert_eq!(on_disk["state"], "failed");
        // 4) 收口后不再是「未结束任务」，可重新提交（此处只校验终态判定）
        assert!(terminal(&on_disk));
        assert!(
            crate::agent::pid_alive(harmless.id()),
            "收口过程中也不得结束无关进程"
        );
        let _ = harmless.kill();
        let _ = harmless.wait();
        fs::remove_dir_all(root).unwrap();
    }

    /// 写回基于结束进程后的最新记录：保留 exit/duration/field/progress 等字段。
    #[test]
    fn stop_keeps_fields_written_by_the_supervisor() {
        let root = temp();
        let dir = job(&root, "keep", "running", "2026-12-15 09:00:00");
        let mut state = read(&dir.join("state.json")).unwrap();
        state["exit"] = json!(0);
        state["duration"] = json!(12.5);
        state["field"] = json!("case-00002.dat");
        state["field_sha"] = json!("abc123");
        state["progress"] = json!([{"iteration": 2u64, "values": {"continuity": 1.0e-5}}]);
        state["started"] = json!("2026-12-15 09:00:01");
        write_json(&dir.join("state.json"), &state).unwrap();
        let stopped = stop(&root, "keep").unwrap();
        assert_eq!(stopped["state"], "cancelled");
        assert_eq!(stopped["exit"], 0);
        assert_eq!(stopped["duration"], 12.5);
        assert_eq!(stopped["field"], "case-00002.dat");
        assert_eq!(stopped["field_sha"], "abc123");
        assert_eq!(stopped["progress"][0]["iteration"], 2);
        assert_eq!(stopped["started"], "2026-12-15 09:00:01");
        assert!(stopped["token"].is_null());
        let on_disk = read(&dir.join("state.json")).unwrap();
        assert_eq!(on_disk["state"], "cancelled");
        assert_eq!(on_disk["field"], "case-00002.dat");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resolve_failed_only_accepts_abnormal_states_and_records_event() {
        let root = temp();
        for state in ["running", "queued", "finished", "failed", "cancelled", "timed_out"] {
            let dir = job(&root, state, state, "2026-12-15 08:00:00");
            // running/queued 需要存活的监督进程才会保持非异常态。
            live_worker(&dir);
            let before = fs::read(dir.join("state.json")).unwrap();
            assert!(resolve_failed(&root, state, "用户确认异常").is_err(), "{state} 必须拒绝");
            assert_eq!(fs::read(dir.join("state.json")).unwrap(), before, "{state} 文件不得改变");
        }
        for id in ["unknown", "untracked"] {
            let dir = job(&root, id, id, "2026-12-15 09:00:00");
            let mut named = None;
            if id == "untracked" {
                // untracked = 监督进程已退出但求解进程仍存活（映像名须是 QSolver）。
                if let Some(child) = spawn_named(&root, "qsolver") {
                    let path = dir.join("state.json");
                    let mut state = read(&path).unwrap();
                    state["pid"] = json!(child.id());
                    write_json(&path, &state).unwrap();
                    named = Some(child);
                }
            }
            let expected_from = if id == "untracked" && named.is_none() {
                // 拿不到同名进程时只能退化为 unknown，不把环境限制当成断言失败。
                "unknown"
            } else {
                id
            };
            let state = resolve_failed(&root, id, "  求解进程异常退出  ").unwrap();
            assert_eq!(state["state"], "failed");
            assert_eq!(state["resolved_by"], "user");
            assert_eq!(state["resolved_reason"], "求解进程异常退出");
            assert!(state["resolved_at"].as_str().is_some());
            assert_eq!(state["events"].as_array().unwrap().len(), 1);
            assert_eq!(state["events"][0]["from"], expected_from);
            let saved = read(&dir.join("state.json")).unwrap();
            assert_eq!(saved["resolved_reason"], "求解进程异常退出");
            if let Some(mut child) = named {
                let _ = child.kill();
                child.wait().unwrap();
                drop(child);
                // Windows 有时在 wait 返回后才释放测试映像。只重试自己创建的单个夹具文件。
                #[cfg(windows)]
                for attempt in 0..=20 {
                    match fs::remove_file(root.join("qsolver.exe")) {
                        Ok(()) => break,
                        Err(e) if attempt < 20 && matches!(e.raw_os_error(), Some(5 | 32)) => {
                            std::thread::sleep(Duration::from_millis(50));
                        }
                        Err(e) => panic!("清理测试进程映像失败：{e}"),
                    }
                }
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn resolve_failed_validates_reason_and_keeps_last_twenty_events() {
        let root = temp();
        let dir = job(&root, "odd", "unknown", "2026-12-15 09:00:00");
        assert!(resolve_failed(&root, "odd", "").is_err());
        assert!(resolve_failed(&root, "odd", "   ").is_err());
        let too_long = "原".repeat(201);
        assert!(resolve_failed(&root, "odd", &too_long).is_err());
        // 预置 25 条历史事件，写入后只保留最近 20 条。
        let mut state = read(&dir.join("state.json")).unwrap();
        state["events"] = json!((0..25)
            .map(|index| json!({"at":"2026-12-15 08:00:00","action":"old","index":index}))
            .collect::<Vec<_>>());
        write_json(&dir.join("state.json"), &state).unwrap();
        resolve_failed(&root, "odd", "人工确认失败").unwrap();
        let saved = read(&dir.join("state.json")).unwrap();
        let events = saved["events"].as_array().unwrap();
        assert_eq!(events.len(), 20);
        assert_eq!(events.last().unwrap()["action"], "resolve_failed");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn guarded_write_refuses_to_overwrite_external_edits() {
        let root = temp();
        let dir = job(&root, "race", "unknown", "2026-12-15 09:00:00");
        let path = dir.join("state.json");
        let expected = read(&path).unwrap();
        let mut changed = expected.clone();
        changed["state"] = json!("running");
        // 模拟外部脚本在核查与写入之间修改记录。
        write_json(&path, &changed).unwrap();
        let before = fs::read(&path).unwrap();
        let mut next = expected.clone();
        next["state"] = json!("failed");
        assert!(guarded_write(&path, &expected, &next).is_err());
        assert_eq!(fs::read(&path).unwrap(), before, "外部修改必须保留");
        assert_eq!(read(&path).unwrap()["state"], "running");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn inspect_reports_files_aliveness_and_latest_residual() {
        let root = temp();
        let dir = job(&root, "detail", "unknown", "2026-12-15 09:00:00");
        fs::write(dir.join("stdout.log"), "iter 1\n").unwrap();
        fs::write(dir.join("worker.log"), "").unwrap();
        fs::write(dir.join("Case-00042.dat"), "field").unwrap();
        fs::write(
            dir.join("region-00-Residual.dat"),
            "#iter continuity\n42 1e-5\n",
        )
        .unwrap();
        let detail = inspect(&root, "detail").unwrap();
        assert_eq!(detail["readonly"], true);
        assert_eq!(detail["state"], "unknown");
        assert_eq!(detail["pid_alive"], false);
        assert_eq!(detail["worker_alive"], false);
        assert_eq!(detail["files"]["stdout.log"]["exists"], true);
        assert!(detail["files"]["stdout.log"]["size"].as_u64().unwrap() > 0);
        assert_eq!(detail["files"]["stderr.log"]["exists"], false);
        assert_eq!(detail["files"]["field"]["exists"], true);
        assert_eq!(detail["files"]["field"]["iteration"], 42);
        assert!(detail["progress"].is_array());
        assert!(!detail.to_string().contains("secret-token-value"));
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod r5_tests {
    use super::*;

    /// 后台任务失败必须写诊断并计入 solve 额度，不能靠 qflux_job 绕过人工确认。
    #[test]
    fn background_failure_records_diagnosis_and_quota() {
        let root = std::env::temp_dir().join(format!("qfa-job-diag-{}", crate::run_store::unique_id()));
        let dir = root.join(DIR_PROJECT).join("qflux_runs/job-r5");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("worker.log"), b"License checkout failed: license server not responding\n").unwrap();
        let state = json!({"state": "failed", "job_id": "r5", "error": "求解进程失败"});
        record_failure(&root, &dir, &state);
        let quota = crate::diagnosis::rerun_state(&root);
        assert!(!quota.diagnosis_id.is_empty(), "后台失败应落盘诊断");
        assert!(crate::diagnosis::rerun_gate(&root, "solve").is_err(), "失败后重跑必须人工确认");
        crate::diagnosis::clear(&root);
        let _ = std::fs::remove_dir_all(root);
    }

    /// 取消不是失败：保留 cancelled 状态，也不写诊断/额度。
    #[test]
    fn cancelled_job_does_not_record_quota() {
        let root = std::env::temp_dir().join(format!("qfa-job-cancel-{}", crate::run_store::unique_id()));
        let dir = root.join(DIR_PROJECT).join("qflux_runs/job-cancel");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("stdout.log"), b"License checkout failed\n").unwrap();
        let mut state = json!({"state": "cancelled", "pid": 42, "exit": 2, "job_id": "cancel"});
        mark_worker_error(&mut state, "已取消");
        assert_eq!(state["state"], "cancelled", "取消状态不能被覆盖成 failed");
        assert!(!should_record(&state));
        let quota = crate::diagnosis::rerun_state(&root);
        assert!(quota.diagnosis_id.is_empty(), "取消不得写诊断");
        assert!(crate::diagnosis::rerun_gate(&root, "solve").is_ok(), "取消不得占重跑额度");
        let _ = std::fs::remove_dir_all(root);
    }

    /// GBK 等非 UTF-8 日志按字节读尾部并容错解码，不能整份跳过。
    #[test]
    fn background_failure_tolerates_non_utf8_logs() {
        let root = std::env::temp_dir().join(format!("qfa-job-gbk-{}", crate::run_store::unique_id()));
        let dir = root.join(DIR_PROJECT).join("qflux_runs/job-gbk");
        std::fs::create_dir_all(&dir).unwrap();
        let mut bytes = vec![0xD0u8; 40 * 1024];
        bytes.extend_from_slice("License checkout failed: license server not responding\n".as_bytes());
        std::fs::write(dir.join("stderr.log"), &bytes).unwrap();
        let state = json!({"state": "failed", "job_id": "gbk", "error": ""});
        record_failure(&root, &dir, &state);
        assert!(!crate::diagnosis::rerun_state(&root).diagnosis_id.is_empty(), "GBK 日志不得被整份跳过");
        crate::diagnosis::clear(&root);
        let _ = std::fs::remove_dir_all(root);
    }

    /// S2-12：UTF-16LE 日志不能变成 NUL 间隔，诊断仍要命中许可类别。
    #[test]
    fn background_failure_decodes_utf16le_logs() {
        let root = std::env::temp_dir().join(format!("qfa-job-u16-{}", crate::run_store::unique_id()));
        let dir = root.join(DIR_PROJECT).join("qflux_runs/job-u16");
        std::fs::create_dir_all(&dir).unwrap();
        let text = "License checkout failed: license server not responding\n";
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend_from_slice(&unit.to_le_bytes());
        }
        std::fs::write(dir.join("stderr.log"), &bytes).unwrap();
        let state = json!({"state": "failed", "job_id": "u16", "error": ""});
        record_failure(&root, &dir, &state);
        let latest = crate::diagnosis::dir(&root).join("latest.json");
        let value: Value = serde_json::from_slice(&std::fs::read(&latest).unwrap()).unwrap();
        assert_eq!(value["candidates"][0]["category"], "license");
        crate::diagnosis::clear(&root);
        let _ = std::fs::remove_dir_all(root);
    }

    /// S2-03：旧 payload 缺 root 可反序列化，新 payload 正常，非法类型仍拒绝。
    #[test]
    fn request_root_has_serde_default_and_derives_case_root() {
        let base = json!({"dir":"/tmp/case/03_project/qflux_runs/job-a","install":"/opt/qflux","cores":4,"timeout":60,"token":"t"});
        let old: Request = serde_json::from_value(base.clone()).unwrap();
        assert!(old.root.as_os_str().is_empty());
        assert_eq!(old.case_root(), PathBuf::from("/tmp/case"));
        let mut with_root = base.clone();
        with_root["root"] = json!("/data/case");
        let new: Request = serde_json::from_value(with_root).unwrap();
        assert_eq!(new.case_root(), PathBuf::from("/data/case"));
        let mut bad = base;
        bad["root"] = json!(42);
        assert!(serde_json::from_value::<Request>(bad).is_err());
    }

    /// 失败日志要覆盖 stdout/stderr/timeline，避免只拼 error 落到未知类别。
    #[test]
    fn background_failure_reads_solver_logs() {
        let root = std::env::temp_dir().join(format!("qfa-job-logs-{}", crate::run_store::unique_id()));
        let dir = root.join(DIR_PROJECT).join("qflux_runs/job-logs");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("stderr.log"), b"mpiexec: unable to init connection\n").unwrap();
        std::fs::write(dir.join("timeline.txt"), b"iter 12 residual nan\n").unwrap();
        let state = json!({"state": "failed", "job_id": "logs", "error": "求解进程失败"});
        assert!(should_record(&state));
        record_failure(&root, &dir, &state);
        let quota = crate::diagnosis::rerun_state(&root);
        assert!(!quota.diagnosis_id.is_empty());
        crate::diagnosis::clear(&root);
        let _ = std::fs::remove_dir_all(root);
    }
}
