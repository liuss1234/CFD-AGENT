//! 按当前案例的后台、直算目录逐一枚举，不拿最近任务指针代替真实身份。
use super::*;
use crate::task_view::{Acceptance, Execution, Origin, ResidualIssue, Snapshot, Task};

pub(crate) fn append(root: &Path, view: &mut Snapshot, jobs: &mut Vec<JobRow>) {
    let runs = root.join(DIR_PROJECT).join("qflux_runs");
    // 无法访问、损坏的链接或非目录不能等同于“该案例没有任务”。
    match runs.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
        Ok(meta) if meta.is_dir() && !meta.is_symlink() => {}
        _ => {
            view.unreadable += 1;
            return;
        }
    }
    if real_path(&runs) != runs {
        view.unreadable += 1;
        return;
    }
    let Ok(entries) = fs::read_dir(&runs) else {
        view.unreadable += 1;
        return;
    };
    let mut ids = vec![];
    let mut direct_runs = vec![];
    for (i, entry) in entries.enumerate() {
        if i == LIST_SCAN_LIMIT {
            view.truncated = true;
            break;
        }
        let Ok(entry) = entry else {
            view.unreadable += 1;
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if direct::run_id(name) {
            if entry.file_type().is_ok_and(|k| k.is_dir())
                && real_path(&entry.path()) == entry.path()
            {
                direct_runs.push(name.to_owned());
            } else {
                view.unreadable += 1;
            }
            continue;
        }
        let Some(id) = name.strip_prefix("job-") else {
            continue;
        };
        if !entry.file_type().is_ok_and(|k| k.is_dir())
            || directory(root, id).is_err()
            || !crate::task_view::public_label(id)
        {
            view.unreadable += 1;
            continue;
        }
        ids.push(id.to_owned());
    }
    ids.sort();
    for id in ids {
        let mut task = Task::new(root, Origin::Background { job_id: id.clone() });
        let rel = Path::new(DIR_PROJECT)
            .join("qflux_runs")
            .join(format!("job-{id}"));
        task.record(rel.join("state.json"));
        match project(root, &id, &rel, &mut task) {
            Ok(detail) => jobs.push(detail),
            Err(_) => {
                view.unreadable += 1;
                task.execution = Execution::ReviewRequired;
                let reason = if !root.join(&rel).join("state.json").is_file() {
                    "作业状态文件缺失，无法核实原任务"
                } else {
                    "作业状态损坏、编号冲突或目录与原任务不匹配"
                };
                task.review(rel.join("state.json"), reason);
            }
        }
        view.tasks.push(task);
    }
    direct_runs.sort();
    for run in direct_runs.into_iter().rev() {
        let (task, unreadable) = direct::observe(root, run);
        view.unreadable += usize::from(unreadable);
        view.tasks.push(task);
    }
}

/// 交接只需知道是否已有痕迹。不解引用 active_run 或散列大型求解结果。
pub(crate) fn prior_work(root: &Path) -> Option<&'static str> {
    const DIRECT: &str =
        "已有本机直算记录，请在结果文件核对原批次、残差和末场。前处理就绪不等于已求解，勿重投";
    const BACKGROUND: &str = "已有后台任务，核对任务记录，不提交 GUI 求解";
    const UNKNOWN: &str = "本机任务记录无法完整核对，请先检查原案例，勿重投";
    let project = real_path(root).join(DIR_PROJECT);
    let runs = project.join("qflux_runs");
    if real_path(&project) != project || real_path(&runs) != runs {
        return Some(UNKNOWN);
    }
    let present =
        |p: &Path| !matches!(p.symlink_metadata(),Err(e) if e.kind()==std::io::ErrorKind::NotFound);
    if present(&runs.join("latest_job.json")) {
        return Some(BACKGROUND);
    }
    if present(&project.join("active_run.json")) {
        return Some(DIRECT);
    }
    let entries = match fs::read_dir(&runs) {
        Ok(it) => it,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(_) => return Some(UNKNOWN),
    };
    for (i, entry) in entries.enumerate() {
        if i == LIST_SCAN_LIMIT {
            return Some(UNKNOWN);
        }
        let Ok(entry) = entry else {
            return Some(UNKNOWN);
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with("job-") {
            return Some(BACKGROUND);
        }
        if direct::run_id(name) {
            return Some(DIRECT);
        }
    }
    None
}

pub(super) fn common_step(progress: &[Value]) -> Result<u64, ResidualIssue> {
    let mut steps = progress
        .iter()
        .filter_map(|item| item["iteration"].as_u64());
    let first = steps.next().ok_or(ResidualIssue::Missing)?;
    if steps.any(|n| n != first) {
        Err(ResidualIssue::DifferentSteps)
    } else if progress.iter().all(|item| item["iteration"] == first) {
        Ok(first)
    } else {
        Err(ResidualIssue::Missing)
    }
}

pub(super) fn add_progress(row: &mut Task, rel: &Path, progress: &Value) -> bool {
    let rows = progress.as_array().map(Vec::as_slice).unwrap_or_default();
    match common_step(rows) {
        Ok(step) => {
            row.iteration = Some(step);
            row.max_residual = monitors::peak(rows);
        }
        Err(issue) => row.residual_issue = Some(issue),
    }
    let mut incomplete = false;
    for item in rows {
        if let Some(name) = item["file"].as_str() {
            let missing = item["incomplete"] == true;
            incomplete |= missing;
            row.record_checked(
                rel.join(name),
                missing.then_some("区域残差文件不可读或无完整有效行"),
            );
        }
    }
    incomplete
}

fn execution(s: &Value) -> Execution {
    match s["state"].as_str() {
        Some("queued" | "running") if s["warning"].is_string() => Execution::ReviewRequired,
        Some("queued") => Execution::Queued,
        Some("running") => Execution::Running,
        Some("finished") => Execution::Ended,
        Some("failed") => Execution::Failed,
        Some("cancelled") => Execution::Cancelled,
        Some("timed_out") => Execution::TimedOut,
        _ => Execution::ReviewRequired,
    }
}

fn project(root: &Path, id: &str, rel: &Path, row: &mut Task) -> Result<JobRow> {
    let dir = directory(root, id)?;
    ensure!(dir == real_path(&dir), "目录被重定向");
    let file = dir.join("state.json");
    let state = read(&file)?;
    let recorded = Path::new(state["directory"].as_str().context("缺少作业目录")?);
    ensure!(state["job_id"] == id && recorded == dir, "任务身份不符");
    let raw = state["state"].as_str().context("缺少状态")?;
    row.raw_state = crate::task_view::public_state(raw);
    let recorded_time = |key: &str| {
        state[key]
            .as_str()
            .filter(|s| parse_local(s).is_some())
            .map(str::to_owned)
    };
    row.submitted_at = recorded_time("submitted");
    row.started_at = recorded_time("started");
    row.ended_at = recorded_time("ended");
    // 复用后台进程身份核查。映像不可确认时保留原状态，但不能据此开放操作。
    let s = derive(state.clone(), recorded);
    row.execution = execution(&s);
    let incomplete = add_progress(row, rel, &s["progress"]);
    if row.execution == Execution::Ended {
        let has_receipt = ["exit", "field", "field_sha", "iteration", "qfx", "qfx_sha"]
            .iter()
            .all(|k| !state[*k].is_null());
        if has_receipt {
            // verify 校验本作业末场、工程指纹及残差步；不会加载 GUI 或签发物理量验收。
            if verify(recorded, &s).is_ok() {
                row.acceptance = Acceptance::BackgroundArtifactsVerified;
                if let Some(step) = row.iteration {
                    row.last_ten = monitors::windows(recorded, step);
                }
                for key in ["qfx", "field"] {
                    if let Some(name) = s[key].as_str().and_then(|p| Path::new(p).file_name()) {
                        row.record(rel.join(name));
                    }
                }
            } else {
                row.acceptance = Acceptance::Conflict;
            }
        }
    }
    row.fan_diagnosis = if row.execution == Execution::Ended && row.acceptance != Acceptance::BackgroundArtifactsVerified && s.get("fan_policy_sha256").is_some() {
        Some(fan::conflict())
    } else {
        fan::diagnose(recorded, &s, row.acceptance == Acceptance::BackgroundArtifactsVerified)
    };
    row.note = match (row.execution, row.acceptance) {
        (Execution::ReviewRequired, _) => Some("状态未知、监控进程失联或身份未核实"),
        _ if incomplete => Some("部分区域缺有效残差，无法确认统一末步；请查看标记的证据文件"),
        (_, Acceptance::Conflict) if !valid_project_slot(recorded, &s) => {
            Some("工程记录不是本作业独立的非空 QFX，请核对工程路径，不能使用末场 DAT 或日志")
        }
        _ if row.residual_issue == Some(ResidualIssue::DifferentSteps) => {
            Some("各区域残差末步不一致，请核查原始记录")
        }
        (_, Acceptance::Conflict) if row.residual_issue == Some(ResidualIssue::Missing) => {
            Some("未找到有效残差，无法核对末步")
        }
        (_, Acceptance::Conflict) => Some("后台工程、末场或迭代步核验不一致"),
        (Execution::Ended, Acceptance::Unverified) => Some("已结束，缺少完整的工程及末场证据"),
        _ if row.iteration.is_none() => Some("没有同一步的完整残差记录"),
        _ => None,
    };
    // 旧后台操作仍只认原后台记录，且只携带同一次扫描中的可展示字段。
    let status_file = rel.join("state.json");
    if row.execution == Execution::ReviewRequired {
        // 已登记为 unknown 且无活进程的旧记录仍可按原流程人工收口。
        // 由运行中派生的 unknown 不等同于可处置的历史异常，PID 不证明任务身份。
        if raw != "unknown"
            || s["state"] != "unknown"
            || ["worker_pid", "pid"]
                .iter()
                .any(|k| record_pid(&state, k).is_some_and(crate::agent::pid_alive))
        {
            let why = match raw {
                "queued" | "running" | "untracked" => "监控失联或进程身份未核实，不能推定已停止",
                _ => "作业状态未知或进程仍存活，不能据此处置",
            };
            row.review(&status_file, why);
        }
    }
    if row.acceptance == Acceptance::Conflict || incomplete {
        let file = row
            .evidence
            .iter()
            .find(|ev| ev.problem.is_some())
            .map(|ev| ev.file.clone())
            .unwrap_or(status_file);
        row.review(file, row.note.unwrap_or("作业产物与原始记录不一致"));
    }
    let mut detail = super::row(id, &s, recorded);
    detail
        .residual
        .retain(|(name, _)| crate::task_view::public_label(name));
    detail.submitted = row.submitted_at.clone().unwrap_or_default();
    detail.warning = None;
    detail.error = None;
    if row.iteration.is_none() {
        detail.iteration = None;
        detail.residual.clear();
    }
    Ok(detail)
}

#[test]
fn task_view_worker_identity_is_not_a_pid_match() {
    // 只注入进程存在性，不启动后台进程，也不访问真实任务。
    let dir = std::env::temp_dir().join(unique_id());
    for (raw, expected) in [
        ("queued", Execution::Queued),
        ("running", Execution::Running),
    ] {
        let state = json!({"state":raw,"worker_pid":1,"pid":2});
        let seen = |worker: Seen, solver: Seen| {
            derive_with(
                state.clone(),
                &dir,
                |pid, _| if pid == 1 { worker } else { solver },
            )
        };
        assert_eq!(execution(&seen(Seen::Present, Seen::Present)), expected);
        for pair in [
            (Seen::Unverified, Seen::Present),
            (Seen::Gone, Seen::Present),
            (Seen::Gone, Seen::Gone),
        ] {
            assert_eq!(execution(&seen(pair.0, pair.1)), Execution::ReviewRequired);
        }
    }
}
