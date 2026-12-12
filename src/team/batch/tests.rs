use super::*;
use crate::{
    config::Config,
    llm::{ChatOut, ToolCall},
    workflow::Workflow,
};
use std::{
    fs,
    path::Path,
    sync::{atomic::AtomicUsize, Arc},
    time::{Duration, Instant},
};

fn fixture(test: impl FnOnce(&mut Turn, &mut ToolCtx, &Path)) {
    let root = std::env::temp_dir().join(format!("qagent-batch-{}", crate::run_store::unique_id()));
    fs::create_dir(&root).unwrap();
    let mut cfg = Config::default();
    cfg.workspace = root.to_string_lossy().into_owned();
    cfg.team = Settings {
        enabled: true,
        parallel: 2,
        ..Settings::default()
    };
    let mut turn = Turn::new(&cfg.team);
    let mut wf = Workflow::default();
    wf.reset(cfg.workspace.clone());
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &Arc::new(AtomicBool::new(false)),
        emit: &mut |_| {},
    };
    test(&mut turn, &mut ctx, &root);
    fs::remove_dir_all(root).unwrap();
}

fn tasks() -> String {
    json!({"tasks":[
        {"role":"mesh","action":"save","task":"mesh","depends_on":["geometry"]},
        {"role":"post","action":"save","task":"post"},
        {"role":"geometry","action":"save","task":"geometry"}
    ]})
    .to_string()
}

fn reply(tool: &ToolDef, text: &str) -> Result<ChatOut> {
    Ok(ChatOut {
        usage: Usage {
            input: 11,
            output: 5,
            cached: 7,
        },
        tool_calls: vec![ToolCall {
            name: tool.name.clone(),
            arguments: json!({"content":text}).to_string(),
            ..Default::default()
        }],
        ..Default::default()
    })
}

#[test]
fn parallel_requests_join_before_dependent_work_and_settle_once() {
    fixture(|turn, ctx, root| {
        let started = AtomicUsize::new(0);
        let mut usage = Usage::default();
        let result = turn
            .schedule(ctx, &tasks(), &mut usage, |messages, tools, limit, _| {
                assert_eq!(tools.len(), 1);
                assert_eq!(limit, 1536);
                let msg = messages[1].content.as_deref().unwrap();
                if tools[0].name == "deliver_mesh" {
                    assert!(
                        msg.contains("01_geometry/")
                            && !msg.contains("04_results/")
                            && !msg.contains("private code")
                    );
                    assert_eq!(fs::read_dir(root.join("01_geometry"))?.count(), 1);
                } else {
                    started.fetch_add(1, Ordering::SeqCst);
                    let deadline = Instant::now() + Duration::from_secs(3);
                    while started.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    ensure!(started.load(Ordering::SeqCst) == 2, "请求没有并发运行");
                }
                reply(&tools[0], "# private code")
            })
            .unwrap();
        assert!(result.ok, "{}", result.content);
        assert!(!result.content.contains("private code"));
        let data: Value = serde_json::from_str(&result.content).unwrap();
        assert_eq!(data["results"][0]["role"], "mesh");
        assert_eq!((turn.calls, turn.tokens), (3, 69));
        assert_eq!((usage.input, usage.output, usage.cached), (33, 15, 21));
        assert!(!turn.available());
        assert!(turn
            .schedule(ctx, &tasks(), &mut usage, |_, _, _, _| unreachable!())
            .is_err());
    })
}

#[test]
fn failed_parent_blocks_only_descendants() {
    fixture(|turn, ctx, root| {
        let result = turn
            .schedule(ctx, &tasks(), &mut Usage::default(), |_, tools, _, _| {
                ensure!(tools[0].name != "deliver_geometry", "建模失败");
                reply(&tools[0], "# post")
            })
            .unwrap();
        let data: Value = serde_json::from_str(&result.content).unwrap();
        assert!(!result.ok);
        assert_eq!(turn.calls, 2);
        assert_eq!(data["results"][0]["status"], "blocked");
        assert_eq!(data["results"][1]["status"], "saved");
        assert_eq!(data["results"][2]["status"], "failed");
        assert!(root.join("04_results").exists() && !root.join("02_mesh").exists());
    })
}

#[test]
fn cancellation_prevents_commit_and_releases_case() {
    fixture(|turn, ctx, root| {
        let result = turn
            .schedule(
                ctx,
                &tasks(),
                &mut Usage::default(),
                |_, tools, _, cancel| {
                    cancel.store(true, Ordering::SeqCst);
                    reply(&tools[0], "# no")
                },
            )
            .unwrap();
        assert!(!result.ok);
        assert!(!root.join("01_geometry").exists() && !root.join("04_results").exists());
        assert!(case_lock(&ctx.wf.case_dir).is_ok());
    })
}

#[test]
fn rejects_cycles_duplicates_unknown_dependencies_and_unverified_mesh() {
    let valid: Value = serde_json::from_str(&tasks()).unwrap();
    for (i, key, value) in [
        (2, "depends_on", json!(["mesh"])),
        (1, "role", json!("mesh")),
        (0, "depends_on", json!(["unknown"])),
        (1, "depends_on", json!(["post"])),
    ] {
        let mut batch = valid.clone();
        batch["tasks"][i][key] = value;
        assert!(parse(&batch.to_string()).and_then(|v| waves(v, 2)).is_err());
    }
    let mut batch = valid;
    batch["tasks"][1] = json!({"role":"solver","action":"run","input":"@mesh","depends_on":["mesh"],"task":"check"});
    assert!(parse(&batch.to_string()).is_err());
}

#[test]
fn lock_and_budget_reject_before_model_or_file_work() {
    fixture(|turn, ctx, root| {
        let lock = case_lock(&ctx.wf.case_dir).unwrap();
        assert!(
            !crate::tools::execute(
                "write_file",
                r#"{"path":"blocked.txt","content":"no"}"#,
                ctx
            )
            .ok
        );
        assert!(!root.join("blocked.txt").exists());
        let attempt = |t: &mut Turn, c: &mut ToolCtx| {
            t.schedule(
                c,
                &tasks(),
                &mut Usage::default(),
                |_, _, _, _| unreachable!(),
            )
        };
        assert!(attempt(turn, ctx).is_err());
        drop(lock);
        turn.settings.calls = 3;
        assert!(attempt(turn, ctx).is_err());
        turn.settings.calls = 5;
        turn.settings.tokens = 1;
        assert!(!attempt(turn, ctx).unwrap().ok);
        assert_eq!((turn.calls, turn.tokens), (0, 0));
    })
}

#[test]
#[ignore = "需要 QAGENT_GMSH 和 QAGENT_GMSH_PYTHON"]
fn real_batch_mesh_is_verified_before_post_script() {
    fixture(|turn, ctx, root| {
        turn.settings.run_scripts = true;
        ctx.cfg.mesh.exe = std::env::var("QAGENT_GMSH").unwrap();
        ctx.cfg.mesh.check_exe = std::env::var("QAGENT_GMSH_PYTHON").unwrap();
        let args = json!({"tasks":[
            {"role":"post","action":"save","task":"post","depends_on":["mesh"]},
            {"role":"mesh","action":"run","task":"unit cube"},
            {"role":"optimization","action":"save","task":"parameters"}
        ]});
        let result = turn
            .schedule(
                ctx,
                &args.to_string(),
                &mut Usage::default(),
                |messages, tools, _, _| {
                    let tool = &tools[0];
                    match tool.name.as_str() {
                        "deliver_mesh" => reply(
                            tool,
                            r#"SetFactory("OpenCASCADE");
Box(1) = {0,0,0,1,1,1};
Physical Volume("fluid") = {1};
Mesh.MeshSizeMin = 0.25;
Mesh.MeshSizeMax = 0.25;"#,
                        ),
                        "deliver_optimization" => reply(tool, r#"{"size":[0.25]}"#),
                        "deliver_post" => {
                            let data = messages[1].content.as_deref().unwrap();
                            ensure!(
                                data.contains(".msh")
                                    && data.contains("verified")
                                    && data.contains("cells"),
                                "缺少网格回执"
                            );
                            reply(tool, "# post fixture")
                        }
                        _ => unreachable!(),
                    }
                },
            )
            .unwrap();
        println!("{}", result.content);
        assert!(result.ok);
        let data: Value = serde_json::from_str(&result.content).unwrap();
        assert!(root
            .join(data["results"][1]["artifacts"][0].as_str().unwrap())
            .is_file());
        assert!(ctx.wf.mesh_done && !ctx.wf.solve_done);
        let book = crate::review::review(ctx.wf, ctx.cfg, None).unwrap();
        let mesh = &book.entries[0];
        assert!(mesh.metrics["preview_points"].as_array().unwrap().len() > 10);
        let decision = crate::review::Decision {
            id: mesh.id.clone(),
            approve: true,
            note: "可用于后处理".into(),
        };
        crate::review::review(ctx.wf, ctx.cfg, Some(decision)).unwrap();
        let mut again = Turn::new(&turn.settings);
        let tasks = json!({"tasks":[
            {"role":"mesh","action":"reuse","task":"保留原网格"},
            {"role":"post","action":"save","task":"只修改脚本","depends_on":["mesh"]}
        ]});
        let update = again
            .schedule(
                ctx,
                &tasks.to_string(),
                &mut Usage::default(),
                |messages, tools, _, _| {
                    assert_eq!(tools[0].name, "deliver_post");
                    let text = messages[1].content.as_deref().unwrap();
                    assert!(text.contains("reused") && !text.contains("preview_points"));
                    reply(&tools[0], "# post revision")
                },
            )
            .unwrap();
        assert!(update.ok, "{}", update.content);
        assert_eq!(again.calls, 1);
        assert_eq!(fs::read_dir(root.join("00_agent/runs")).unwrap().count(), 1);
    })
}
