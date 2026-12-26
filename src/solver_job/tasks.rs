//! 后台任务按当前案例下的 job-* 目录枚举，不以 latest_job.json 代替真实身份。
use super::*;
use crate::task_view::{Acceptance, Execution, Origin, ResidualIssue, Snapshot, Task};

pub(crate) fn append(root: &Path, view: &mut Snapshot, jobs: &mut Vec<JobRow>) {
    let runs = root.join(DIR_PROJECT).join("qflux_runs");
    if !runs.exists() {
        return;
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
        let Some(id) = name.to_str().and_then(|n| n.strip_prefix("job-")) else {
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
    // 多区域进度不一致时不猜取第一条，文件名只来自作业目录的监测表读取器。
    let mut incomplete = false;
    if let Some(progress) = s["progress"].as_array() {
        // 只有两条实际读出的步号不同才是矛盾。无文件、缺行或未写完不能代入 0。
        let mut steps = progress
            .iter()
            .filter_map(|item| item["iteration"].as_u64());
        match steps.next() {
            Some(first) if steps.any(|n| n != first) => {
                row.residual_issue = Some(ResidualIssue::DifferentSteps);
            }
            Some(first) if progress.iter().all(|item| item["iteration"] == first) => {
                row.iteration = Some(first);
            }
            _ => row.residual_issue = Some(ResidualIssue::Missing),
        }
        for item in progress {
            if let Some(name) = item["file"].as_str() {
                let missing = item["incomplete"] == true;
                incomplete |= missing;
                row.record_checked(
                    rel.join(name),
                    missing.then_some("区域残差文件不可读或无完整有效行"),
                );
            }
        }
    }
    if row.execution == Execution::Ended {
        let has_receipt = ["exit", "field", "field_sha", "iteration", "qfx", "qfx_sha"]
            .iter()
            .all(|k| !state[*k].is_null());
        if has_receipt {
            // verify 校验本作业末场、工程指纹及残差步；不会加载 GUI 或签发物理量验收。
            if verify(recorded, &s).is_ok() {
                row.acceptance = Acceptance::BackgroundArtifactsVerified;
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
