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
    let (kind, why) = if sent && read(&marker)? != identity(j) {
        ("review_required", "发送标记与原票据不符".to_owned())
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
                v["task"] = json!(id);
                if let Some(c) = cancel_record(root, j, id)?.0 {
                    v["cancel"] = c;
                }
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
    v["submission"] = json!(kind);
    v["reason"] = json!(why);
    v["next"] = if kind == "bound" {
        json!("仅向原宿主查询 solver_status，勿重投")
    } else {
        json!("人工核查：核对原窗口工程、求解日志和原操作回执；用 --inspect-submission 案例根目录 复查，勿删票或重投")
    };
    Ok(v)
}

/// 每次明确拒绝才允许用户再次请求。受理、传输超时、进程中断均保留排他占位。
pub(super) fn cancel_record(root: &Path, j: &Job, task: u64) -> Result<(Option<Value>, PathBuf)> {
    let mut previous = None;
    for n in 1..=MAX_CANCEL_ATTEMPTS + 1 {
        let name = if n == 1 {
            CANCEL.into()
        } else {
            format!("00_agent/pipeline/cancel-{n}.json")
        };
        let p = path(root, &name)?;
        if !p.try_exists()? {
            return Ok((previous, p));
        }
        let v = read(&p)?;
        ensure!(
            v["run_id"] == j.run_id
                && v["host"] == j.host
                && v["task"] == task
                && v["operation_id"] == j.job_id
                && v["attempt"] == n,
            "取消意图与原任务不匹配"
        );
        if v["decision"] != "rejected" {
            return Ok((Some(v), p));
        }
        previous = Some(v);
    }
    bail!("取消拒绝次数超限，请人工核查")
}

/// 旧版只在状态缓存中记录受理。覆盖缓存前先保存同一原生任务的有效确认。
pub(super) fn preserve_legacy(local: &Local<'_>, j: &Job, dest: &Path) -> Result<()> {
    if path(local.root, CANCEL)?.try_exists()? || !dest.try_exists()? {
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
    let (previous, p) = cancel_record(root, j, task)?;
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
    intent["task"] = json!(task);
    intent["attempt"] = json!(n);
    intent["decision"] = json!("unconfirmed");
    reserve(&p, &intent)?;
    Ok((intent, p))
}

pub(super) fn apply_cancel(root: &Path, j: &Job, task: u64, s: &mut Value) -> Result<()> {
    if let Some(c) = cancel_record(root, j, task)?.0 {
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
