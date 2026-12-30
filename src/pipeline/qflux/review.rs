//! T03 的离线回读。提交事实由 recovery::inspect 唯一判定，状态不能反向证明提交。
//! 本模块只消费磁盘原件；不调用 status、verify、cancel，也不把回执原文转发到界面或 CLI。
use super::*;
use crate::task_view::public_label;

const MANUAL: &str = "人工核查：保留原件，核对原窗口、工程、任务号及操作回执，勿删票或重投";
const INVALID_TICKET: &str = "提交票据缺失、损坏或身份无效，不能恢复原任务";

pub(super) struct Restored {
    pub binding: Value,
    pub status: Option<Value>,
    pub failure_hint: Option<FailureHint>,
    pub submitted_state: Option<String>,
    pub issue: Option<(String, &'static str)>,
}

/// 从具体回执中只选用协议字段。取消记录和 downstream 错误串可能携带本地密钥。
fn project(mut v: Value) -> Value {
    if let Some(rows) = v["evidence"]["downstream"].as_array_mut() {
        for row in rows {
            *row = json!({"path":row["path"],"relation":row["relation"]});
        }
    }
    if let Some(c) = v.get_mut("cancel") {
        *c = json!({"attempt":c["attempt"],"decision":c["decision"],"task":c["task"]});
    }
    v
}

pub(super) fn damaged_ticket(root: &Path) -> Value {
    project(recovery::damaged(
        root,
        None,
        TICKET,
        anyhow::anyhow!(INVALID_TICKET),
    ))
}

/// 即使主回执与票据绑定，附加身份声明发生冲突也不能忽略。
fn claims(doc: &Value, j: &Job, id: u64) -> Option<&'static str> {
    if doc.get("host").is_some_and(|s| s != &j.host) {
        Some("宿主与原提交不符，不能接管其他窗口")
    } else if doc.get("run_id").is_some_and(|s| s != &j.run_id)
        || doc.get("operation_id").is_some_and(|s| s != &j.job_id)
    {
        Some("运行或操作编号与原提交不符")
    } else if ["task", "task_id"]
        .iter()
        .any(|k| doc.get(*k).is_some_and(|s| s != id))
    {
        Some("任务号与原回执冲突，不能使用最近任务")
    } else {
        None
    }
}

impl Restored {
    /// 冲突时原任务号仅是人工核查线索，不能再作为已恢复的操作对象。
    fn reject(&mut self, file: &str, why: &'static str) {
        let v = &mut self.binding;
        if let Some(id) = v.as_object_mut().and_then(|obj| obj.remove("task")) {
            v["evidence"]["verified_task"] = id;
        }
        v["submission"] = json!("review_required");
        self.explain(file, why);
    }

    /// 原始提交回执本身矛盾，连“已核实的原任务号”也不可保留。
    fn invalidate_original(&mut self, file: &str, why: &'static str) {
        self.reject(file, why);
        if let Some(ev) = self.binding["evidence"].as_object_mut() {
            ev.remove("verified_task");
        }
    }

    fn explain(&mut self, file: &str, why: &'static str) {
        let v = &mut self.binding;
        let message = format!("{file}：{why}");
        if v.get("error").is_some() {
            v["error"] = json!(message);
        }
        v["reason"] = json!(message);
        v["next"] = json!(MANUAL);
        v["evidence"]["review_file"] = json!(file);
        self.issue = Some((file.to_owned(), why));
    }
}

pub(super) fn valid_ticket(j: &Job) -> bool {
    public_label(&j.job_id)
        && public_label(&j.run_id)
        && j.host
            .strip_prefix("gui-")
            .and_then(|p| p.parse::<u32>().ok())
            .is_some_and(|p| p > 0)
        && j.qfx.replace('\\', "/").starts_with("03_project/")
        && Path::new(&j.qfx)
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("qfx"))
        && j.qfx
            .split(['/', '\\'])
            .all(|part| part != "." && part != ".." && public_label(part))
}

/// 恢复只读线索。宿主连接状态未知时只保留原提交证明，不把旧运行状态当实时查询。
pub(super) fn read(local: &Local<'_>, j: &Job) -> Restored {
    let root = local.root;
    if !valid_ticket(j) {
        return Restored {
            binding: damaged_ticket(root),
            status: None,
            failure_hint: None,
            submitted_state: None,
            issue: Some((TICKET.into(), INVALID_TICKET)),
        };
    }
    let original = recovery::inspect(local, j).unwrap_or_else(|_| {
        recovery::damaged(root, Some(j), TICKET, anyhow::anyhow!("回执路径不可核对"))
    });
    let mut result = Restored {
        binding: project(original),
        failure_hint: None,
        status: None,
        submitted_state: None,
        issue: None,
    };
    let op = format!("00_agent/gui_operations/op-{}.json", j.job_id);
    let proof = &result.binding;
    let verified = proof["task"]
        .as_u64()
        .or_else(|| proof["evidence"]["verified_task"].as_u64());
    let damaged = proof["evidence"]["damaged"].as_str().map(str::to_owned);
    if let Some(file) = damaged {
        result.reject(&file, "记录损坏、字段残缺或不可读取");
    } else if proof["submission"] == "not_sent" {
        result.explain(TICKET, "仅有原提交票据，尚未派发；禁止自动重投");
    } else if proof["submission"] == "possibly_sent" {
        result.explain(&op, "已进入发送阶段，等待原操作回执，不自动重投");
    } else if proof["submission"] != "bound" {
        let ev = &proof["evidence"];
        let reason = proof["reason"].as_str().unwrap_or_default();
        if verified.is_some() {
            // 文件名只从协议限定的槽位中选取，不把回执里的文字当路径。
            let file = recovery::cancel_names()
                .find(|n| reason.contains(n))
                .unwrap_or_else(|| STATUS.to_owned());
            result.reject(
                &file,
                "取消记录断档、错配或状态记录不可核对，不能认定已停止",
            );
        } else if ev["dispatch_matches"] == false
            || (ev["dispatch_present"] == false
                && ev["operation_present"] == true
                && j.dispatch_protocol.is_some())
        {
            result.reject(recovery::SEND, "发送标记缺失或与本次提交不匹配");
        } else if ev["operation_present"] == false {
            result.reject(&op, "原操作回执缺失，不能从后续记录反推原任务");
        } else {
            result.reject(&op, "原操作尚未确认、回执损坏或宿主、工程、任务号不匹配");
        }
    }
    let Some(id) = verified else { return result };
    // 原操作必须仍存在，且仅能恢复它记录的任务，不读取其他 op-* 或最近指针。
    let original = path(root, &op).and_then(|p| super::read(&p));
    let submit = original
        .as_ref()
        .ok()
        .and_then(|doc| local.submission_from(j, doc).ok());
    let (Ok(original), Some(submit)) = (original, submit) else {
        result.invalidate_original(&op, "原提交回执缺失或已改变");
        return result;
    };
    for event in [&original, &submit, &submit["native"]] {
        if let Some(why) = claims(event, j, id) {
            result.invalidate_original(&op, why);
            return result;
        }
    }
    if submit["native"]["task"] != id || submit["previous_task"] == id {
        result.invalidate_original(&op, "原任务号在读取期间发生变化");
        return result;
    }
    result.submitted_state = submit["native"]["state"]
        .as_str()
        .and_then(crate::task_view::public_state);
    if !path(root, &j.qfx).is_ok_and(|p| p.is_file()) {
        result.reject(TICKET, "原工程缺失或路径异常，不能确认案例归属");
        return result;
    }
    let status = path(root, STATUS).and_then(|p| {
        if p.try_exists()? {
            super::read(&p).map(Some)
        } else {
            Ok(None)
        }
    });
    let s = match status {
        Ok(None) => return result,
        Ok(Some(v)) if v.is_object() => v,
        _ => {
            result.reject(STATUS, "状态文件损坏或不可读，保留原记录");
            return result;
        }
    };
    let native = &s["native"];
    if let Some(why) = claims(&s, j, id).or_else(|| claims(native, j, id)) {
        result.reject(STATUS, why);
    } else if s["run_id"] != j.run_id {
        result.reject(STATUS, "状态记录缺失原运行编号");
    } else if [&s, native]
        .iter()
        .any(|doc| doc["connected"] == false || doc["disconnected"] == true)
        || (native.is_null() && s["phase"] == "unknown")
    {
        // 断连时即使缓存携带上一次“成功”也不是新的终态。只保留原任务身份。
        if result.issue.is_none() {
            result.explain(STATUS, "原宿主断连或未返回状态，不能认定已完成或已停止");
            if result.binding["submission"] == "bound" && native.is_null() && s["phase"] == "unknown" {
                result.failure_hint = failure::conversion(root, j);
            }
        }
        result.status = Some(json!({"phase":"unknown"}));
    } else if local.same_task(j, native).ok() != Some(id) {
        result.reject(STATUS, "状态中的工程或任务号与原提交不符");
    } else {
        result.status = Some(s);
    }
    result
}
