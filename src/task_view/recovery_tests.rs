//! T03 离线证据回归。每次 snapshot 重新读盘，无常驻状态、宿主或发送端。
use super::*;

const SECRET: &str = "sk-credential-hidden-fixture";

fn scan(root: &Path) -> Task {
    let before = records(root);
    let row = one(root);
    let text = serde_json::to_string(&row).unwrap();
    assert!(!text.contains(SECRET) && !text.contains("secret-"));
    assert_eq!(before, records(root), "只读核查不得更改证据内容或时间");
    row
}

fn review(t: &Task, file: &str) {
    assert_eq!(t.execution, Execution::ReviewRequired);
    assert_eq!(t.next, Next::InspectEvidence);
    let info = t.manual_review.as_ref().expect("应提供人工核查指引");
    assert!(info.file.ends_with(file), "{info:?}");
    assert!(!info.reason.is_empty() && info.next.contains("人工核查") && info.next.contains("勿"));
}

#[test]
fn restart_waits_for_the_original_receipt_and_never_takes_latest() {
    let c = case();
    let root = &c.0;
    gui(root);
    let dir = root.join(CONTROL);
    let initial = scan(root);
    assert_eq!(initial.execution, Execution::NotSent);
    save(&dir.join("dispatch.json"), marker());
    save(
        &root.join("00_agent/gui_operations/op-9.json"),
        json!({"host":"gui-99999","id":"9","state":"done","token":SECRET}),
    );
    save(&dir.join("status.json"), status("running"));
    let pending = scan(root);
    review(&pending, "op-1.json");
    assert!(pending.verified_native_task.is_none());
    bind(root);
    let restored = scan(root);
    assert_eq!(restored.key, initial.key);
    assert_eq!(restored.execution, Execution::Running);
    assert_eq!(restored.verified_native_task, Some(1));
    assert_eq!(restored.submission.as_deref(), Some("bound"));
    assert!(restored.manual_review.is_none());
    assert!(!dir.join("result.json").exists());
    println!("T03 restart: original-only, late receipt recovered; no result issued");
}

#[test]
fn contradictory_claims_at_each_layer_do_not_restore_a_different_task() {
    let c = case();
    let root = &c.0;
    gui(root);
    bind(root);
    let op = root.join(OP);
    let good: Value = serde_json::from_slice(&fs::read(&op).unwrap()).unwrap();
    let path = root.join(CONTROL).join("status.json");
    let mut live = status("running");
    live["native"]["step"] = json!(38);
    save(&path, live.clone());
    for (key, value) in [
        ("host", json!("gui-321")),
        ("run_id", json!("wrong")),
        ("operation_id", json!("2")),
        ("task_id", json!(42)),
    ] {
        let mut entry = good.clone();
        let mut event: Value = serde_json::from_str(entry["output"].as_str().unwrap()).unwrap();
        event["native"][key] = value.clone();
        entry["output"] = json!(event.to_string());
        save(&op, entry);
        let wrong = scan(root);
        review(&wrong, "op-1.json");
        assert!(wrong.verified_native_task.is_none() && wrong.raw_state.is_none());
        save(&op, good.clone());
        for top in [true, false] {
            let mut bad = live.clone();
            if top {
                bad[key] = value.clone()
            } else {
                bad["native"][key] = value.clone()
            }
            save(&path, bad);
            let t = scan(root);
            review(&t, "status.json");
            assert!(t.raw_state.is_none() && t.iteration.is_none());
            assert_eq!(t.submission.as_deref(), Some("review_required"));
        }
        save(&path, live.clone());
        assert_eq!(scan(root).iteration, Some(38));
    }
    fs::remove_file(root.join("03_project/pipe.qfx")).unwrap();
    review(&scan(root), "solve.json");
}

#[test]
fn disconnected_original_retains_identity_not_completion_and_corruption_fails_closed() {
    let c = case();
    let root = &c.0;
    gui(root);
    bind(root);
    let dir = root.join(CONTROL);
    let cache = dir.join("status.json");
    save(
        &cache,
        json!({"run_id":"1","phase":"unknown","error":SECRET}),
    );
    let offline = scan(root);
    review(&offline, "status.json");
    assert!(offline.manual_review.unwrap().reason.contains("断连"));
    assert_eq!(offline.verified_native_task, Some(1));
    assert!(offline.iteration.is_none() && offline.raw_state.is_none());
    let mut disconnected = status("succeeded");
    disconnected["connected"] = json!(false);
    disconnected["native"]["step"] = json!(89);
    save(&cache, disconnected);
    let stale = scan(root);
    review(&stale, "status.json");
    assert!(stale.iteration.is_none() && stale.raw_state.is_none());
    let mut running = status("running");
    running["native"]["step"] = json!(39);
    save(&cache, running);
    assert_eq!(scan(root).iteration, Some(39));
    for (path, file) in [
        (cache, "status.json"),
        (root.join(OP), "op-1.json"),
        (dir.join("dispatch.json"), "dispatch.json"),
        (dir.join("solve.json"), "solve.json"),
    ] {
        let bytes = fs::read(&path).unwrap();
        fs::write(&path, b"{").unwrap();
        let row = scan(root);
        review(&row, file);
        assert!(row.iteration.is_none() && row.raw_state.is_none());
        fs::write(&path, bytes).unwrap();
        assert_eq!(scan(root).execution, Execution::Running);
    }
}

#[test]
fn background_lost_worker_and_corrupt_or_foreign_state_cannot_authorize_actions() {
    let c = case();
    let root = &c.0;
    let dir = bg(root, "1", "running");
    let state = dir.join("state.json");
    let missing = scan(root);
    review(&missing, "state.json");
    assert_eq!(missing.raw_state.as_deref(), Some("running"));
    assert!(missing.manual_review.unwrap().reason.contains("失联"));
    save(
        &state,
        json!({"job_id":"2","directory":dir,"state":"finished","token":SECRET}),
    );
    review(&scan(root), "state.json");
    fs::write(&state, b"{").unwrap();
    review(&scan(root), "state.json");
    fs::remove_file(&state).unwrap();
    review(&scan(root), "state.json");
    bg(root, "1", "finished");
    assert_eq!(scan(root).execution, Execution::Ended);
}

#[test]
fn review_only_returns_protocol_fields_not_secrets_even_on_parse_errors() {
    let c = case();
    let root = &c.0;
    gui(root);
    bind(root);
    let dir = root.join(CONTROL);
    let mut intent = marker();
    intent["decision"] = json!("accepted");
    intent["attempt"] = json!(1);
    intent["task"] = json!(1);
    intent["receipt"] = json!({"task":1,"cancel_requested":true,"api_key":SECRET});
    save(&dir.join("cancel.json"), intent);
    save(&dir.join("status.json"), status("running"));
    assert_eq!(scan(root).execution, Execution::CancelPending);
    let safe = || {
        let before = records(root);
        let data = crate::pipeline::qflux::inspect_submission(root).unwrap();
        assert_eq!(records(root), before);
        assert!(!data.to_string().contains(SECRET));
        assert_eq!(data["executable"], false);
        assert_eq!(data["auto_resubmit"], false);
        data
    };
    assert_eq!(safe()["cancel"]["decision"], "accepted");
    let t = dir.join("solve.json");
    let mut ticket: Value = serde_json::from_slice(&fs::read(&t).unwrap()).unwrap();
    ticket[SECRET] = json!("untrusted-field");
    save(&t, ticket);
    assert_eq!(safe()["submission"], "review_required");
    review(&scan(root), "solve.json");
}
