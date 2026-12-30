//! 原生窗口的离线证据投影。不能调用 Local::status：它会查询宿主并写入缓存。
use super::*;
use crate::task_view::{Acceptance, Execution, Origin, Task};

/// 单一 GUI 票据最多投影一条记录。缺损证据不从另一个 operation 或最新任务补齐。
pub(crate) fn project(root: &Path) -> Option<Task> {
    let job = match load(root) {
        Ok(None) => return None,
        Ok(Some(job)) if review::valid_ticket(&job) => Some(job),
        Ok(Some(_)) | Err(_) => None,
    };
    let j = job.as_ref();
    let mut row = Task::new(
        root,
        Origin::Gui {
            run_id: j.map(|v| v.run_id.clone()),
            operation_id: j.map(|v| v.job_id.clone()),
            host: j.map(|v| v.host.clone()),
        },
    );
    row.record(TICKET);
    let present = |name: &str| {
        path(root, name)
            .and_then(|p| Ok(p.try_exists()?))
            .unwrap_or(false)
    };
    for file in [recovery::SEND, STATUS, RESULT, NATIVE] {
        if present(file) {
            row.record(file);
        }
    }
    for name in recovery::cancel_names() {
        if present(&name) {
            row.record(name);
        }
    }
    if present(RESULT) || present(NATIVE) {
        // 只有已签收会话独立复查通过，才能把冲突降为通过。
        row.acceptance = Acceptance::Conflict;
    }
    if present(NATIVE) {
        row.native_images_verified = Some(false);
    }
    let Some(j) = j else {
        row.submission = Some("review_required".into());
        row.review(TICKET, "提交票据缺失、损坏或身份无效，无法恢复原任务");
        return Some(row);
    };
    let op = format!("00_agent/gui_operations/op-{}.json", j.job_id);
    if present(&op) {
        row.record(op);
    }
    let local = Local {
        root,
        host: &j.host,
    };
    if observe(&local, j, &mut row).is_err() {
        row.execution = Execution::ReviewRequired;
        row.iteration = None;
        row.submission = Some("review_required".into());
        row.review(STATUS, "状态记录与原提交或厂商状态冲突");
    }
    Some(row)
}

fn observe(local: &Local<'_>, j: &Job, row: &mut Task) -> Result<()> {
    let root = local.root;
    let restored = review::read(local, j);
    let binding = restored.binding;
    row.submission = binding["submission"].as_str().map(str::to_owned);
    row.verified_native_task = binding["task"]
        .as_u64()
        .or_else(|| binding["evidence"]["verified_task"].as_u64());
    if let Some((file, reason)) = restored.issue {
        row.review(file, reason);
    }
    if let Some(hint) = restored.failure_hint {
        row.record(&hint.log);
        row.failure_hint = Some(hint);
    }
    let bound = row.submission.as_deref() == Some("bound");
    if !bound {
        if row.submission.as_deref() == Some("not_sent") {
            row.execution = Execution::NotSent;
        }
        // 取消链有问题时，仅保留已核实为原任务的厂商观察值，不认可末步或终态。
        if let Some(status) = restored.status {
            row.raw_state = status["native"]["state"]
                .as_str()
                .and_then(crate::task_view::public_state);
        }
        return Ok(());
    }
    let pending = matches!(
        binding["cancel"]["decision"].as_str(),
        Some("accepted" | "unconfirmed")
    );
    let Some(s) = restored.status else {
        row.execution = if pending {
            Execution::CancelPending
        } else {
            Execution::Submitted
        };
        row.raw_state = restored.submitted_state;
        if row.acceptance == Acceptance::Conflict {
            row.execution = Execution::ReviewRequired;
            row.review(STATUS, "存在下游签收记录，但原任务的状态文件缺失");
        } else {
            row.note = Some("仅有原操作回执，尚无独立状态记录");
        }
        return Ok(());
    };
    let native = &s["native"];
    if native.is_null() {
        if pending {
            row.execution = Execution::CancelPending;
        }
        return Ok(());
    }
    row.raw_state = native["state"]
        .as_str()
        .and_then(crate::task_view::public_state);
    row.iteration = native["step"].as_u64();
    let phase = phase(native);
    let cancel_pending =
        pending && matches!(phase, Phase::Submitted | Phase::Running | Phase::Unknown);
    if let Some(saved) = s.get("phase") {
        ensure!(
            saved == &json!(phase)
                || (cancel_pending
                    && matches!(saved.as_str(), Some("unknown" | "cancel_requested")))
                || (saved == "cancel_requested" && j.dispatch_protocol.is_none()),
            "缓存阶段与厂商状态冲突"
        );
    }
    row.execution = match phase {
        Phase::Ended => Execution::Ended,
        Phase::Failed => Execution::Failed,
        Phase::Cancelled => Execution::Cancelled,
        _ if cancel_pending || s["phase"] == "cancel_requested" => Execution::CancelPending,
        Phase::Submitted => Execution::Submitted,
        Phase::Running => Execution::Running,
        _ => Execution::ReviewRequired,
    };
    if row.execution == Execution::Ended && path(root, RESULT)?.try_exists()? {
        // audit 只读重算并逐项对照已有 result；绝不调用可签发新回执的 verify。
        if let Ok(Some(ev)) = audit(root) {
            row.acceptance = Acceptance::GuiResultVerified;
            let m = &ev["monitors"];
            row.iteration = m["iteration"].as_u64();
            row.max_residual = m["residuals"]
                .as_object()
                .and_then(|values| values.values().filter_map(Value::as_f64).reduce(f64::max));
            if let (Some(pressure_drop_pa), Some(mass_imbalance_pct), Some(residual_limit)) = (
                m["pressure_drop"].as_f64(),
                m["imbalance_pct"].as_f64(),
                ev["residual_limit"].as_f64(),
            ) {
                row.verified_metrics = Some(crate::task_view::VerifiedMetrics {
                    pressure_drop_pa,
                    mass_imbalance_pct,
                    residual_limit,
                    conditions: reference_conditions(root, &ev),
                });
            }
            if row.native_images_verified.is_some() {
                row.native_images_verified = Some(matches!(native_receipt(root, &ev), Ok(Some(_))));
            }
        }
    }
    row.note = match (row.execution, row.acceptance) {
        (_, Acceptance::Conflict) => Some("签收记录与本轮状态或产物不符"),
        (_, _) if row.native_images_verified == Some(false) => Some("原生出图证据未通过独立核对"),
        (Execution::ReviewRequired, _) => Some("厂商状态不明或退出信息缺失"),
        (Execution::CancelPending, _) => Some("取消待确认，不能认定任务已停止"),
        (Execution::Ended, Acceptance::Unverified) => Some("已结束，尚未取得结果签收记录"),
        _ if row.iteration.is_none() => Some("原生状态未提供迭代步"),
        _ => None,
    };
    if row.execution == Execution::ReviewRequired {
        row.iteration = None;
        row.review(STATUS, "厂商状态不明、断连或退出信息缺失，不能认定已完成");
    } else if row.acceptance == Acceptance::Conflict {
        row.review(
            if path(root, RESULT)?.try_exists()? {
                RESULT
            } else {
                NATIVE
            },
            "签收证据与原状态、工程或末场不一致",
        );
    } else if row.native_images_verified == Some(false) {
        row.review(NATIVE, "原生出图回执未通过核查");
    }
    Ok(())
}

/// 仅用审计回执绑定的配套工况，按本次读到的同一批字节计算摘要；不读 latest。
fn reference_conditions(
    root: &Path,
    evidence: &Value,
) -> Option<crate::task_view::ReferenceConditions> {
    use sha2::{Digest, Sha256};
    let run = &evidence["run"];
    let setup = path(root, run["qfx"].as_str()?)
        .ok()?
        .with_extension("setup.json");
    let raw = record_bytes(&setup).ok()?;
    if run["setup_sha256"] != format!("{:x}", Sha256::digest(&raw)) {
        return None;
    }
    let cfg: Value = serde_json::from_slice(&raw).ok()?;
    let [lo, hi]: [[f64; 3]; 2] = serde_json::from_value(cfg["bbox_m"].clone()).ok()?;
    let size_m = std::array::from_fn(|i| hi[i] - lo[i]);
    if !size_m.iter().all(|x| x.is_finite() && *x > 0.) {
        return None;
    }
    let physics = &cfg["physics"];
    Some(crate::task_view::ReferenceConditions {
        size_m,
        cells: cfg["mesh"]["cells"].as_u64().filter(|v| *v > 0)?,
        density_kg_m3: physics["density_kg_m3"].as_f64().filter(|v| *v > 0.)?,
        viscosity_pa_s: physics["viscosity_Pa_s"].as_f64().filter(|v| *v > 0.)?,
        inlet_m_s: physics["inlet_velocity"].as_f64()?,
        outlet_gauge_pa: physics["outlet_gauge_pressure_Pa"].as_f64()?,
    })
}
