//! 仅保留派发事实；厂商状态不能擦除取消意图。不在核查时启动宿主或构造新任务号。
use super::*;

pub(super) const SEND: &str = "00_agent/pipeline/dispatch.json";
pub(super) const CANCEL: &str = "00_agent/pipeline/cancel.json";
const MAX_CANCEL_ATTEMPTS: usize = 16;

/// 排他创建并落盘，只有成功取得这一个发送权的调用者能进入传输函数。
pub(super) fn reserve(dest: &Path, value: &Value) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dest)
        .with_context(|| format!("已有意图或不能独占写入 {}，请核查，勿重发", dest.display()))?;
    file.write_all(&serde_json::to_vec_pretty(value)?)?;
    file.sync_all()?;
    Ok(())
}

fn identity(j: &Job) -> Value {
    json!({"run_id":j.run_id,"host":j.host,"operation_id":j.job_id,"qfx":j.qfx})
}

pub(super) fn mark_send(root: &Path, j: &Job) -> Result<()> {
    reserve(&path(root, SEND)?, &identity(j))
}

const MANUAL_REVIEW: &str = "人工核查：保留原件，核对原窗口工程、求解日志、原操作回执和各编号取消记录；用 --inspect-submission 案例根目录 复查，勿删票或重投";

/// 只检查固定位置、受案例路径和大小约束的后续记录。只比对运行号以提示线索；
/// 同一运行号也不是派发回执，绝不能据此创建或认领原生任务。
fn downstream(root: &Path, job: Option<&Job>) -> Vec<Value> {
    let mut records = Vec::new();
    for name in [STATUS, RESULT, NATIVE]
        .into_iter()
        .map(str::to_owned)
        .chain(cancel_names())
    {
        let lookup = path(root, &name).and_then(|p| {
            if p.try_exists()? {
                read(&p).map(Some)
            } else {
                Ok(None)
            }
        });
        match lookup {
            Ok(None) => continue,
            Ok(Some(doc)) => {
                let run = if name == RESULT {
                    &doc["run"]["run_id"]
                } else {
                    &doc["run_id"]
                };
                let relation = match (job, run.as_str()) {
                    (Some(j), Some(id)) if id == j.run_id => "same_run",
                    (Some(_), Some(_)) => "different_run",
                    _ => "unverified",
                };
                records.push(json!({"path":name,"relation":relation}));
            }
            Err(e) => {
                records.push(json!({"path":name,"relation":"unreadable","error":format!("{e:#}")}))
            }
        }
    }
    records
}

/// 票据损坏时不解析残片、不扫描其他操作猜身份；保留错误码和人工复核入口。
pub(super) fn damaged(root: &Path, job: Option<&Job>, name: &str, error: anyhow::Error) -> Value {
    let present = |name: &str| path(root, name).ok()?.try_exists().ok();
    let mut v = job.map(identity).unwrap_or_else(|| json!({}));
    let reason = format!("{name} 损坏或无法核验：{error:#}。请保留原始文件，不据此判断是否发送");
    v["error"] = json!(reason);
    v["reason"] = json!(reason);
    v["state"] = json!("unknown");
    v["submission"] = json!("review_required");
    v["auto_resubmit"] = json!(false);
    v["executable"] = json!(false);
    v["next"] = json!(MANUAL_REVIEW);
    v["evidence"] = json!({
        "ticket":TICKET, "dispatch":SEND, "damaged":name, "status":STATUS,
        "dispatch_present":present(SEND), "operations_directory":"00_agent/gui_operations",
        "downstream":downstream(root,job)
    });
    if let Some(j) = job {
        let op = format!("00_agent/gui_operations/op-{}.json", j.job_id);
        v["evidence"]["operation_present"] = json!(present(&op));
        v["evidence"]["operation"] = json!(op);
    }
    v
}

/// 只有有效的原生提交回执才能绑定。宿主“最近任务”即使同名也不能认领。
pub(super) fn inspect(local: &Local<'_>, j: &Job) -> Result<Value> {
    ensure!(local.host == j.host, "核查宿主不符");
    let root = local.root;
    let op = format!("00_agent/gui_operations/op-{}.json", j.job_id);
    let operation = path(root, &op)?;
    let marker = path(root, SEND)?;
    let sent = marker.try_exists()?;
    let exists = operation.try_exists()?;
    let mut v = identity(j);
    v["evidence"] = json!({"ticket":TICKET,"dispatch":SEND,"dispatch_present":sent,
        "operation":op,"operation_present":exists,"status":STATUS});
    v["executable"] = json!(false);
    v["auto_resubmit"] = json!(false);
    v["state"] = json!("unknown");
    let marker_matches = if sent {
        match read(&marker) {
            Ok(data) => data == identity(j),
            Err(e) => return Ok(damaged(root, Some(j), SEND, e)),
        }
    } else {
        false
    };
    if sent {
        // 供只读核查定位冲突文件，避免界面通过解析中文错误文案推断身份。
        v["evidence"]["dispatch_matches"] = json!(marker_matches);
    }
    // 不把残留终态当成尚未发送；不同运行、损坏或来源不明的记录同样要求人工核对。
    let conflict = if !exists || !marker_matches {
        let records = downstream(root, Some(j));
        let any = !records.is_empty();
        v["evidence"]["downstream"] = json!(records);
        any
    } else {
        false
    };
    let mut verified_task = None;
    let (kind, why) = if sent && !marker_matches {
        ("review_required", "发送标记与原票据不符".to_owned())
    } else if !exists && conflict {
        (
            "review_required",
            "原操作回执缺失，但存在后续记录（见 evidence.downstream），不能断定是否发送或认领任务"
                .into(),
        )
    } else if !sent && !exists && j.dispatch_protocol == Some(1) {
        (
            "not_sent",
            "只登记了本轮票据，尚未越过发送边界。保留票据核查，不自动重投".into(),
        )
    } else if !exists && sent {
        (
            "possibly_sent",
            "已进入发送边界，但原生回执缺失；不能据此推测是否已执行".into(),
        )
    } else if !exists {
        (
            "review_required",
            "历史票据没有发送标记和原生回执，无法判定是否已发送".into(),
        )
    } else if !sent && j.dispatch_protocol == Some(1) {
        (
            "review_required",
            "新票据缺少配套发送标记，不能认领回执".into(),
        )
    } else {
        match local
            .submission(j)
            .and_then(|e| local.same_task(j, &e["native"]))
        {
            Ok(id) => {
                verified_task = Some(id);
                (
                    "bound",
                    "原始操作、工程、宿主及任务号匹配。绑定不代表完成".into(),
                )
            }
            Err(e) => (
                "review_required",
                format!("原操作回执缺失、执行中或不匹配：{e:#}"),
            ),
        }
    };
    // 只以原操作确认任务；取消文件不能替代提交回执。断档时仍保留已核实的原任务号。
    let records = match cancel_records(root) {
        Ok(records) => records,
        Err((name, e)) => {
            let mut problem = damaged(root, Some(j), &name, e);
            if let Some(id) = verified_task {
                problem["evidence"]["verified_task"] = json!(id);
            }
            return Ok(problem);
        }
    };
    if verified_task.is_none() && !records.is_empty() {
        // 失去原派发依据时，即使后续文件可解析，也不可从取消记录反推任务。
        v["evidence"]["downstream"] = json!(downstream(root, Some(j)));
        v["submission"] = json!("review_required");
        v["reason"] = json!("存在取消记录但未核实原操作，不能认领或重发；请核对列出的文件");
        v["next"] = json!(MANUAL_REVIEW);
        return Ok(v);
    }
    if let Some(id) = verified_task {
        if let Some((n, last)) = records.last() {
            if matches_cancel(last, *n, j, id) && valid_decision(last, id) {
                // 仅展示匹配的最后一条证据；完整链通过前仍然禁止取消。
                v["cancel"] = last.clone();
            }
        }
        if let Err(e) = check_cancel_chain(root, j, id, &records) {
            v["evidence"]["verified_task"] = json!(id);
            v["evidence"]["downstream"] = json!(downstream(root, Some(j)));
            v["submission"] = json!("review_required");
            v["reason"] = json!(format!("取消历史待核查：{e:#}；不重复下发取消"));
            v["next"] = json!(MANUAL_REVIEW);
            return Ok(v);
        }
        // 顶层 task 只表示已绑定且取消历史可核对的任务。待核查身份仅作证据。
        v["task"] = json!(id);
    }
    v["submission"] = json!(kind);
    v["reason"] = json!(why);
    v["next"] = if kind == "bound" {
        json!("仅向原宿主查询 solver_status，勿重投")
    } else {
        json!(MANUAL_REVIEW)
    };
    Ok(v)
}

/// 协议只有这 16 个槽位，首项不带编号。不能用第一个空位推断后面没有记录。
fn cancel_name(n: usize) -> String {
    if n == 1 {
        CANCEL.to_owned()
    } else {
        format!("00_agent/pipeline/cancel-{n}.json")
    }
}

pub(super) fn cancel_names() -> impl Iterator<Item = String> {
    (1..=MAX_CANCEL_ATTEMPTS).map(cancel_name)
}

/// 任何编号残留都禁止回退旧提交入口或用状态缓存补造第一项。
pub(super) fn has_cancel(root: &Path) -> Result<bool> {
    for name in cancel_names() {
        if path(root, &name)?.try_exists()? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 文件存在性和链的有效性是两回事。先收集全部槽位，再判断编号连续性和重试权。
fn cancel_records(root: &Path) -> Result<Vec<(usize, Value)>, (String, anyhow::Error)> {
    let mut records = Vec::new();
    for (n, name) in (1..).zip(cancel_names()) {
        let item = path(root, &name)
            .and_then(|p| {
                if !p.try_exists()? {
                    return Ok(None);
                }
                let v = read(&p)?;
                ensure!(
                    ["run_id", "host", "operation_id", "qfx"]
                        .iter()
                        .all(|k| v[*k].as_str().is_some_and(|s| !s.trim().is_empty()))
                        && v["attempt"].is_u64()
                        && v["task"].is_u64(),
                    "取消文件字段残缺或格式错误"
                );
                match v["decision"].as_str() {
                    Some("unconfirmed") => (),
                    Some("accepted" | "rejected") => ensure!(
                        v["receipt"]["task"].is_u64()
                            && v["receipt"]["cancel_requested"].is_boolean(),
                        "明确取消决定缺少原生任务回执"
                    ),
                    _ => bail!("取消决定缺失或无效"),
                }
                Ok(Some(v))
            })
            .map_err(|e| (name, e))?;
        if let Some(v) = item {
            records.push((n, v));
        }
    }
    Ok(records)
}

fn matches_cancel(v: &Value, n: usize, j: &Job, task: u64) -> bool {
    v["run_id"] == j.run_id
        && v["host"] == j.host
        && v["operation_id"] == j.job_id
        && v["qfx"] == j.qfx
        && v["task"] == task
        && v["attempt"] == n
}

fn valid_decision(v: &Value, task: u64) -> bool {
    match v["decision"].as_str() {
        Some("unconfirmed") => v.get("receipt").is_none(),
        Some("accepted" | "rejected") => {
            v["receipt"]["task"] == task
                && v["receipt"]["cancel_requested"] == (v["decision"] == "accepted")
        }
        _ => false,
    }
}

/// 只有原生任务明确拒绝的回执才允许后续编号，不能单凭 decision 字符串重新派发。
fn check_cancel_chain(root: &Path, j: &Job, task: u64, records: &[(usize, Value)]) -> Result<()> {
    for (index, (n, v)) in records.iter().enumerate() {
        let name = cancel_name(*n);
        ensure!(
            *n == index + 1,
            "取消记录断档：缺少 {}，仍存在 {name}",
            cancel_name(index + 1)
        );
        ensure!(
            matches_cancel(v, *n, j, task),
            "{name} 的运行、宿主、工程、操作、任务或编号不匹配"
        );
        ensure!(valid_decision(v, task), "{name} 的取消决定与原生回执不一致");
        ensure!(
            index + 1 == records.len() || v["decision"] == "rejected",
            "{name} 未被明确拒绝，却出现后续取消记录"
        );
    }
    // 末尾文件丢失时没有“中间缺号”，还需检查上一轮轮询保留的未决或受理证据。
    // 旧协议没有独立意图，仍通过 preserve_legacy 核验及迁移，不凭缓存授予重发权。
    let state_file = path(root, STATUS)?;
    if state_file.try_exists()? {
        let status =
            read(&state_file).with_context(|| format!("无法核对 {STATUS} 中的取消记录"))?;
        if status["run_id"] == j.run_id {
            let last = records.last().map(|(_, v)| v);
            if let Some(intent) = status.get("cancel_intent") {
                ensure!(
                    last == Some(intent),
                    "{STATUS} 保留的取消意图与记录末项不符"
                );
            }
            if status["phase"] == "cancel_requested"
                && (j.dispatch_protocol.is_some() || last.is_some())
            {
                ensure!(
                    last.is_some_and(|v| v["decision"] == "accepted"),
                    "{STATUS} 已记录取消受理，但对应取消文件缺失或不符"
                );
            }
        }
    }
    Ok(())
}

/// 实际更新状态和取得发送权前再次读盘，不能沿用之前一次核查得到的空位。
fn cancel_record(root: &Path, j: &Job, task: u64) -> Result<Option<Value>> {
    let mut records = cancel_records(root).map_err(|(name, e)| e.context(name))?;
    check_cancel_chain(root, j, task, &records)?;
    Ok(records.pop().map(|(_, v)| v))
}

/// 旧版只在状态缓存中记录受理。覆盖缓存前先保存同一原生任务的有效确认。
pub(super) fn preserve_legacy(local: &Local<'_>, j: &Job, dest: &Path) -> Result<()> {
    if j.dispatch_protocol.is_some() || !dest.try_exists()? || has_cancel(local.root)? {
        return Ok(());
    }
    let v = read(dest)?;
    if v["phase"] == "cancel_requested" {
        let task = local.same_task(j, &v["native"])?;
        ensure!(
            v["run_id"] == j.run_id
                && v["cancel"]["task"] == task
                && v["cancel"]["cancel_requested"] == true,
            "原取消回执无法核对"
        );
        let mut intent = identity(j);
        intent["task"] = json!(task);
        intent["attempt"] = json!(1);
        intent["decision"] = json!("accepted");
        intent["receipt"] = v["cancel"].clone();
        reserve(&path(local.root, CANCEL)?, &intent)?;
    }
    Ok(())
}

pub(super) fn begin_cancel(root: &Path, j: &Job, task: u64) -> Result<(Value, PathBuf)> {
    let previous = cancel_record(root, j, task)?;
    let mut intent = identity(j);
    let n = if let Some(v) = previous {
        ensure!(
            v["decision"] == "rejected",
            "本任务已受理取消或传输结果待核查；不重复发送"
        );
        v["attempt"].as_u64().context("取消意图编号错误")? + 1
    } else {
        1
    };
    ensure!(
        n <= MAX_CANCEL_ATTEMPTS as u64,
        "取消拒绝次数超限，请人工核查"
    );
    let p = path(root, &cancel_name(n as usize))?;
    intent["task"] = json!(task);
    intent["attempt"] = json!(n);
    intent["decision"] = json!("unconfirmed");
    reserve(&p, &intent)?;
    Ok((intent, p))
}

pub(super) fn apply_cancel(root: &Path, j: &Job, task: u64, s: &mut Value) -> Result<()> {
    if let Some(c) = cancel_record(root, j, task)? {
        if matches!(phase(&s["native"]), Phase::Running | Phase::Submitted) {
            match c["decision"].as_str() {
                Some("accepted") => s["phase"] = json!(Phase::CancelRequested),
                Some("rejected") => (),
                _ => s["phase"] = json!(Phase::Unknown),
            }
        }
        s["cancel_intent"] = c;
    }
    Ok(())
}
