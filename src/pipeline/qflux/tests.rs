//! 反例使用独立临时回执，不启动 GUI 或求解器。最后一项只读已交付真机案例。
use super::*;

struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn fixture() -> (Fixture, Job) {
    let root = std::env::temp_dir().join(format!("adapter-{}", run_store::unique_id()));
    for d in ["00_agent/gui_operations", "00_agent/pipeline", "03_project"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    let host = format!("gui-{}", std::process::id());
    let j:Job=serde_json::from_value(json!({
        "dispatch_protocol":1,"adapter_version":1,"uses":SOLVE,"worker":"local","run_id":"case01","step_id":"solve","attempt":1,
        "job_id":"solve1","host":host,"qfx":"03_project/pipe.qfx","qfx_before":"before",
        "setup_sha256":"settings","mesh_sha256":"grid","expected_sha256":"manifest",
        "sources":{"geometry":"pipe.step","geometry_sha256":"g","msh":"pipe.msh","msh_sha256":"m"}
    })).unwrap();
    fs::write(root.join(&j.qfx), b"project").unwrap();
    (Fixture(root), j)
}
fn receipt(dir: &Path, j: &Job) {
    let event = json!({"submitted":true,"previous_task":0,"native":{"task":1,"project":j.qfx,"state":"running"}});
    run_store::write_json(&dir.join("00_agent/gui_operations/op-solve1.json"),&json!({
        "host":j.host,"id":j.job_id,"action":"start_solver","state":"done","output":event.to_string()
    })).unwrap();
}
fn reply(v: Value) -> Result<Reply> {
    Ok((v.to_string(), Vec::new()))
}

#[test]
fn deployed_adapter_binds_builtin_ports_and_gui_only() {
    let (root, j) = fixture();
    let adapter = Local {
        root: &root.0,
        host: &j.host,
    };
    adapter.describe().unwrap();
    adapter.probe().unwrap();
    assert!(Local {
        root: &root.0,
        host: "console-1"
    }
    .probe()
    .is_err());
    assert!(adapter.validate("bad/path").is_err());
    assert!(adapter.validate("no-accepted-project").is_err());
    assert!(dispatch(
        &root.0,
        &j.host,
        &json!({"action":"cancel_solver","task_id":1}),
        || panic!("unbound cancellation")
    )
    .is_err());
}

#[test]
fn lost_transport_then_restart_never_resubmits() {
    let (root, j) = fixture();
    let adapter = Local {
        root: &root.0,
        host: &j.host,
    };
    let counter = std::cell::Cell::new(0);
    let first = adapter.submit(&j, || {
        counter.set(counter.get() + 1);
        receipt(&root.0, &j);
        bail!("bridge timeout")
    });
    assert!(first.is_err());
    let recovered = load(&root.0).unwrap().unwrap();
    assert_eq!(recovered.run_id, j.run_id);
    let next = Local {
        root: &root.0,
        host: &recovered.host,
    };
    assert!(next.submit(&recovered, || panic!("duplicate")).is_err());
    for key in ["solve1", "new-operation"] {
        assert!(dispatch(
            &root.0,
            &j.host,
            &json!({"action":"start_solver","operation_id":key}),
            || panic!("resubmit")
        )
        .is_err());
    }
    assert!(dispatch(
        &root.0,
        "gui-999",
        &json!({"action":"solver_status"}),
        || panic!("wrong host")
    )
    .is_err());
    next.status(&recovered, || {
        reply(json!({"state":"running","task":1,"project":j.qfx}))
    })
    .unwrap();
    assert_eq!(counter.get(), 1);
    assert!(next.collect(&recovered).is_err());
    assert!(!root.0.join(RESULT).exists());
}

#[test]
fn wrong_task_wrong_case_disconnect_and_cancel_receipt_are_distinct() {
    let (root, j) = fixture();
    let a = Local {
        root: &root.0,
        host: &j.host,
    };
    a.submit(&j, || {
        receipt(&root.0, &j);
        reply(json!({"submitted":true}))
    })
    .unwrap();
    let state = || read(&root.0.join(STATUS)).unwrap();
    for bad in [
        json!({"task":2,"project":j.qfx}),
        json!({"task":1,"project":"03_project/other.qfx"}),
    ] {
        assert!(a.status(&j, || reply(bad)).is_err());
        assert_eq!(state()["phase"], "unknown");
    }
    let query = || reply(json!({"state":"running","task":1,"project":j.qfx}));
    a.status(&j, query).unwrap();
    a.status(&j, || {
        reply(json!({"state":"submitted","task":1,"project":j.qfx}))
    })
    .unwrap();
    assert_eq!(state()["phase"], "submitted");
    assert!(a.cancel(&j, 2, || panic!("wrong task")).is_err());
    assert!(a
        .cancel(&j, 1, || reply(json!({"task":1,"cancel_requested":false})))
        .is_err());
    assert_eq!(state()["phase"], "unknown");
    assert_eq!(
        inspect_submission(&root.0).unwrap()["cancel"]["decision"],
        "rejected"
    );
    a.status(&j, query).unwrap();
    a.cancel(&j, 1, || reply(json!({"task":1,"cancel_requested":true})))
        .unwrap();
    assert_eq!(state()["phase"], "cancel_requested");
    assert!(a.cancel(&j, 1, || panic!("cancel twice")).is_err());
    for (vendor, expected) in [
        // 仍排队时应同时保留厂商 submitted 和本地取消意图。
        ("submitted", "cancel_requested"),
        ("cancelled", "cancelled"),
        ("failed", "failed"),
        ("idle", "unknown"),
        ("succeeded", "ended"),
    ] {
        a.status(&j, || {
            reply(json!({"state":vendor,"task":1,"project":j.qfx,"exit_code":0}))
        })
        .unwrap();
        assert_eq!(state()["native"]["state"], vendor);
        assert_eq!(state()["phase"], expected);
    }
    assert!(a.status(&j, || bail!("disconnected")).is_err());
    assert_eq!(state()["phase"], "unknown");
    assert_ne!(
        phase(&json!({"state":"succeeded","exit_code":-1})),
        Phase::Ended
    );
    assert!(verify(&root.0).is_err());
}

#[test]
fn rejects_receipt_alias_and_changed_inputs() {
    let (root, j) = fixture();
    let mut raw = serde_json::to_value(&j).unwrap();
    raw["job_id"] = json!("../other");
    run_store::write_json(&root.0.join(TICKET), &raw).unwrap();
    assert!(load(&root.0).is_err());
    let p = root.0.join("pipe.step");
    let q = root.0.join("pipe.msh");
    fs::write(&p, b"first").unwrap();
    fs::write(&q, b"one").unwrap();
    let sources: inputs::Sources = serde_json::from_value(
        json!({"geometry":"pipe.step","geometry_sha256":sha256(&p).unwrap(),
        "msh":"pipe.msh","msh_sha256":sha256(&q).unwrap()}),
    )
    .unwrap();
    sources.check_files(&root.0).unwrap();
    fs::write(&q, b"two").unwrap();
    assert!(sources.check_files(&root.0).is_err());
}

#[test]
#[ignore = "QFA_SOLVED_ROOT：仅复核已结束的本机标准适配器案例，不连接窗口或重算"]
fn audit_delivered_pipe() -> Result<()> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let root = PathBuf::from(std::env::var("QFA_SOLVED_ROOT")?);
    let ev = audit(&root)?.context("无适配器结果")?;
    let (_, setup) = crate::precheck::latest_setup(&root).context("缺少工况清单")?;
    ensure!(metric_handoff(&root, &setup), "米制交接未能独立复核");
    let mut changed = setup.clone();
    changed["mesh"]["sha256"] = json!("0".repeat(64));
    ensure!(
        !metric_handoff(&root, &changed),
        "来源变化后误判为已通过交接"
    );
    let mut stale = ev.clone();
    stale["dat_sha256"] = json!("0".repeat(64));
    ensure!(native_receipt(&root, &stale).is_err(), "旧末场误用原生图片");
    let mut foreign = ev.clone();
    foreign["run"]["host"] = json!("gui-0");
    ensure!(native_receipt(&root, &foreign).is_err(), "跨宿主读图");
    ensure!(
        ev["run"]["attempt"] == 1 && ev["run"]["uses"] == SOLVE,
        "执行器或尝试次数不符"
    );
    let native = native_receipt(&root, &ev)?.context("无原生图片")?;
    let plots = crate::report::native::Images::read(&root);
    ensure!(
        plots.fields.len() == 2 && plots.chart.is_some(),
        "原生批次不完整"
    );
    let reports =
        fs::read_dir(root.join("04_results/reports"))?.collect::<std::io::Result<Vec<_>>>()?;
    let html = reports
        .iter()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "html"))
        .max()
        .context("无报告")?;
    let text = fs::read_to_string(&html)?;
    let card = read(&html.with_extension("card.json"))?;
    ensure!(
        card["run_id"] == ev["run"]["run_id"]
            && card["checks"]["native"] == native
            && card["checks"]["execution"] == read(&root.join(RESULT))?,
        "复现卡与运行不符"
    );
    for plot in plots.fields.iter().chain(plots.chart.iter()) {
        ensure!(
            text.matches(&STANDARD.encode(&plot.bytes)).count() == 1,
            "原图嵌入或摘要错误"
        );
    }
    let m = &ev["monitors"];
    ensure!(
        m["iteration"]
            .as_u64()
            .is_some_and(|n| (1..=300).contains(&n))
            && m["imbalance_pct"].as_f64().is_some_and(|n| n <= 0.01)
            && m["pressure_drop"]
                .as_f64()
                .is_some_and(|p| (p / 0.414224 - 1.).abs() <= 0.05),
        "圆管回归超限"
    );
    println!(
        "{}: same session, 3 native images byte-identical, metrics={m}",
        html.display()
    );
    Ok(())
}

#[test]
fn same_name_replaced_before_independent_field_read_is_rejected() {
    let (root, j) = fixture();
    let a = Local {
        root: &root.0,
        host: &j.host,
    };
    a.submit(&j, || {
        receipt(&root.0, &j);
        reply(json!({"submitted":true}))
    })
    .unwrap();
    let dat = root.0.join("03_project/pipe-00089.dat");
    let qfx = root.0.join(&j.qfx);
    fs::write(&dat, b"end").unwrap();
    let event =
        json!({"state":"succeeded","task":1,"exit_code":0,"current_result":dat,"project":j.qfx});
    a.status(&j, || reply(event)).unwrap();
    let saved = read(&root.0.join(STATUS)).unwrap();
    let check = || check_terminal_hashes(&saved, &sha256(&qfx).unwrap(), &sha256(&dat).unwrap());
    check().unwrap();
    fs::write(&dat, b"old").unwrap();
    assert!(check().is_err());
    fs::write(&dat, b"end").unwrap();
    fs::write(&qfx, b"another").unwrap();
    assert!(check().is_err());
    fs::remove_file(root.0.join(TICKET)).unwrap();
    assert!(load(&root.0).is_err(), "票据丢失不得跳过标准验收");
}

#[test]
fn pm70_cancel_then_running_then_cancel() {
    let (root, j) = fixture();
    let a = Local {
        root: &root.0,
        host: &j.host,
    };
    a.submit(&j, || {
        receipt(&root.0, &j);
        reply(json!({"submitted":true}))
    })
    .unwrap();
    let count = std::cell::Cell::new(0);
    let cancel = || {
        count.set(count.get() + 1);
        reply(json!({"task":1,"cancel_requested":true}))
    };
    let poll = || reply(json!({"state":"running","task":1,"project":j.qfx}));
    let state = || {
        read(&root.0.join(STATUS)).unwrap()["phase"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let call = |id: &str| {
        dispatch(
            &root.0,
            &j.host,
            &json!({"action":"cancel_solver","task_id":1,"operation_id":id}),
            cancel,
        )
    };
    a.status(&j, poll).unwrap();
    call("cancel_a").unwrap();
    let before = state();
    assert!(call("cancel_repeat").is_err());
    a.status(&j, poll).unwrap();
    let polled = state();
    let resend = call("cancel_b").is_ok();
    println!("PM70-CANCEL: before_poll={before} after_poll={polled} accepted_second_cancel={resend} cancel_send_count={}", count.get());
    assert_eq!(
        count.get(),
        1,
        "duplicate cancellation for the same still active task"
    );
}
#[test]
fn pm70_submit_interrupted_before_native_receipt() {
    let (root, j) = fixture();
    let a = Local {
        root: &root.0,
        host: &j.host,
    };
    assert!(a
        .submit(&j, || bail!("transport closed before receipt"))
        .is_err());
    let checked = a
        .status(&j, || {
            reply(json!({"state":"idle","task":1,"project":j.qfx}))
        })
        .unwrap();
    let v = output(&checked.0).unwrap();
    let can_status = v["state"] == "unknown"
        && v["submission"] == "possibly_sent"
        && v["auto_resubmit"] == false;
    assert!(can_status && v["observation"]["task"] == 1 && v.get("task").is_none());
    let retried = dispatch(
        &root.0,
        &j.host,
        &json!({"action":"start_solver","operation_id":"newop"}),
        || panic!("should never auto-retry"),
    );
    println!(
        "PM70-UNKNOWN: ticket={} receipt={} status_ok={can_status} resubmit_allowed={}",
        root.0.join(TICKET).exists(),
        root.0
            .join("00_agent/gui_operations/op-solve1.json")
            .exists(),
        retried.is_ok()
    );
    assert!(retried.is_err());
}

#[test]
fn interrupt_after_ticket_or_send_then_late_binding_only_by_original_receipt() {
    let (root, j) = fixture();
    let root = &root.0;
    let local = Local {
        root,
        host: &j.host,
    };
    let ticket = root.join(TICKET);
    run_store::write_json(&ticket, &serde_json::to_value(&j).unwrap()).unwrap();
    let inspect = || inspect_submission(root).unwrap();
    assert_eq!(inspect()["submission"], "not_sent");
    assert!(!root.join(STATUS).exists());
    let retry = || {
        dispatch(
            root,
            &j.host,
            &json!({"action":"start_solver","operation_id":"other"}),
            || panic!("resubmit"),
        )
    };
    assert!(retry().is_err());
    recovery::mark_send(root, &j).unwrap();
    assert_eq!(inspect()["submission"], "possibly_sent");
    let file = root.join("00_agent/gui_operations/op-solve1.json");
    run_store::write_json(&file, &json!({"state":"submitted"})).unwrap();
    assert_eq!(inspect()["submission"], "review_required");
    let query = || reply(json!({"state":"running","task":1,"project":j.qfx}));
    let status = local.status(&j, query).unwrap();
    assert_eq!(output(&status.0).unwrap()["state"], "unknown");
    assert!(local.collect(&j).is_err());
    assert!(dispatch(
        root,
        "gui-99",
        &json!({"action":"solver_status"}),
        || panic!("wrong host")
    )
    .is_err());
    receipt(root, &j);
    assert!(local.status(&j, || bail!("offline")).is_err());
    let restored = load(root).unwrap().unwrap();
    let local = Local {
        root,
        host: &restored.host,
    };
    assert_eq!(inspect()["submission"], "bound");
    assert_eq!(inspect()["task"], 1);
    local.status(&restored, query).unwrap();
    assert_eq!(read(&root.join(STATUS)).unwrap()["phase"], "running");
    assert!(retry().is_err());
    println!("F02: not_sent -> possibly_sent -> review_required -> bound; submit retries=0");
}

#[test]
fn accepted_or_uncertain_cancel_survives_restart_and_disconnect() {
    for accepted in [true, false] {
        let (root, j) = fixture();
        let root = &root.0;
        let local = Local {
            root,
            host: &j.host,
        };
        local
            .submit(&j, || {
                receipt(root, &j);
                reply(json!({}))
            })
            .unwrap();
        let poll = || reply(json!({"state":"running","task":1,"project":j.qfx}));
        local.status(&j, poll).unwrap();
        let count = std::cell::Cell::new(0);
        let cancel = || {
            count.set(count.get() + 1);
            if !accepted {
                bail!("lost transport")
            }
            reply(json!({"task":1,"cancel_requested":true}))
        };
        assert_eq!(local.cancel(&j, 1, cancel).is_ok(), accepted);
        let recovered = load(root).unwrap().unwrap();
        let next = Local {
            root,
            host: &recovered.host,
        };
        assert!(next.status(&recovered, || bail!("offline")).is_err());
        for i in 0..3 {
            next.status(&recovered, poll).unwrap();
            assert!(dispatch(
                root,
                &j.host,
                &json!({"action":"cancel_solver","operation_id":format!("c{i}"),"task_id":1}),
                cancel
            )
            .is_err());
        }
        assert_eq!(count.get(), 1);
        assert_eq!(
            inspect_submission(root).unwrap()["cancel"]["decision"],
            if accepted { "accepted" } else { "unconfirmed" }
        );
        next.status(&j, || {
            reply(json!({"state":"cancelled","task":1,"project":j.qfx}))
        })
        .unwrap();
        assert_eq!(read(&root.join(STATUS)).unwrap()["phase"], "cancelled");
        println!(
            "F01: accepted={accepted} restart+disconnect+3 polls; sends={}",
            count.get()
        );
    }
}

#[test]
fn older_ticket_is_not_assumed_unsent_and_accepted_cancel_survives_upgrade() {
    let (root, mut j) = fixture();
    j.dispatch_protocol = None;
    let root = &root.0;
    run_store::write_json(&root.join(TICKET), &serde_json::to_value(&j).unwrap()).unwrap();
    assert_eq!(
        inspect_submission(root).unwrap()["submission"],
        "review_required"
    );
    receipt(root, &j);
    run_store::write_json(&root.join(STATUS),&json!({"run_id":j.run_id,"phase":"cancel_requested",
        "native":{"task":1,"project":j.qfx,"state":"running"},"cancel":{"task":1,"cancel_requested":true}})).unwrap();
    let a = Local {
        root,
        host: &j.host,
    };
    a.status(&j, || {
        reply(json!({"task":1,"project":j.qfx,"state":"running"}))
    })
    .unwrap();
    assert!(a.cancel(&j, 1, || panic!("旧版未决取消不得重发")).is_err());
    assert_eq!(
        inspect_submission(root).unwrap()["cancel"]["decision"],
        "accepted"
    );
}
