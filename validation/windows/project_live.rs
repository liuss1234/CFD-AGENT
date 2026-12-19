//! 显式 opt-in 真机验收：仅测试预先指定的空 GUI 和新案例，不启动模型、求解器或新窗口。
use super::*;
use serde_json::{json, Value};

#[test]
#[ignore = "需要独立空窗口 QFA_PIPE_HOST、新案例 QFA_PIPE_ROOT 和厂商 QFLUX_HOME"]
fn live_pipe_project() -> anyhow::Result<()> {
    let root = PathBuf::from(std::env::var("QFA_PIPE_ROOT")?);
    let host = std::env::var("QFA_PIPE_HOST")?;
    let home = PathBuf::from(std::env::var("QFLUX_HOME")?);
    assert!(root.is_absolute() && host.starts_with("gui-") && host[4..].parse::<u32>()? > 0);
    assert!(
        root.join("03_project").read_dir()?.next().is_none(),
        "需全新工程目录"
    );
    let mut cfg = Config::default();
    cfg.workspace = root.to_string_lossy().into();
    cfg.qflux.root = home.to_string_lossy().into();
    cfg.qflux.auto_host = false;
    cfg.qflux.live_gui = true;
    cfg.qflux.check_exe = home.join("pyQFlux.exe").to_string_lossy().into();
    cfg.qflux.check_args_template = r#""{exe}" file "{script}""#.into();
    let (mcp, _) = McpRegistry::new(&[crate::config::McpServer {
        name: "qflux-mcp".into(),
        command: home
            .join("qflux-mcp/qflux-mcp.exe")
            .to_string_lossy()
            .into(),
        args: vec![],
        env: vec![],
        enabled: true,
    }]);
    let mut wf = Workflow::default();
    wf.case_dir = cfg.workspace.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut |_| {},
    };
    let validate = |file: &str, ctx: &mut ToolCtx| {
        let raw = json!({"input":file,"expected":"02_mesh/pipe.expected.json"});
        let check = tools::execute("qflux_validate", &raw.to_string(), ctx);
        assert!(check.ok, "{}", check.content);
        println!("{}", check.content);
    };
    validate("02_mesh/pipe.cgns", &mut ctx);
    let list = mcp.call_status("mcp__qflux-mcp__list_qflux_hosts", "{}", &cancel)?;
    assert!(qflux_gui_host_ids(&list)?.contains(&host));
    mcp.call_status(
        "mcp__qflux-mcp__select_qflux_host",
        &json!({"host_id":host}).to_string(),
        &cancel,
    )?;
    let sequence = [
        json!({"action":"init_project","input":"02_mesh/pipe.cgns","cores":2,"max_iterations":300,"residual_limit":1e-6}),
        json!({"action":"set_material","density_kg_m3":997.0,"viscosity_pa_s":0.00089}),
        json!({"action":"convert_boundary","speed_m_s":0.010,"gauge_pa":0.0}),
        json!({"action":"save_project"}),
    ];
    for mut args in sequence {
        let id = format!("live_{}", args["action"].as_str().unwrap());
        args["operation_id"] = json!(id);
        let code = tools::qflux_script_source(&args.to_string(), &ctx)?;
        assert!(!gui_launches_solver(&code));
        let raw = json!({"code":code,"operation_id":id}).to_string();
        let directory = root.join("00_agent/gui_operations");
        let (content, _) = gui_job::execute(
            &directory,
            &raw,
            &host,
            120,
            &cancel,
            |_| {},
            |request| {
                mcp.call_controlled_timeout(
                    "mcp__qflux-mcp__run_qfx_python",
                    request,
                    None,
                    Some(&cancel),
                    120,
                )
            },
        )?;
        println!("{content}");
        // 重复请求只能读取回执，不许再次导入、修改或保存。
        let code2 = tools::qflux_script_source(&args.to_string(), &ctx)?;
        let raw2 = json!({"code":code2,"operation_id":id}).to_string();
        let (duplicate, _) = gui_job::execute(
            &directory,
            &raw2,
            &host,
            5,
            &cancel,
            |_| {},
            |_| panic!("重复执行"),
        )?;
        assert!(duplicate.contains("未重新执行"));
    }
    validate("03_project/pipe.qfx", &mut ctx);
    let setup: Value =
        serde_json::from_slice(&std::fs::read(root.join("03_project/pipe.setup.json"))?)?;
    assert_eq!(setup["mesh"]["cells"], 5280);
    assert_eq!(setup["boundary_monitors"].as_object().unwrap().len(), 4);
    // 验证的是保存后由独立进程重新打开的工况，而不是内存里的设置。
    let mut reports = std::fs::read_dir(root.join("00_agent/checks"))?
        .flatten()
        .map(|p| p.path().join("check.json"))
        .filter(|p| p.is_file())
        .collect::<Vec<_>>();
    reports.sort();
    let report = reports.last().expect("找不到回读结果");
    let checked: Value = serde_json::from_slice(&std::fs::read(report)?)?;
    assert_eq!(
        Path::new(checked["input"].as_str().unwrap()).canonicalize()?,
        root.join("03_project/pipe.qfx").canonicalize()?
    );
    let d: Value = serde_json::from_slice(&std::fs::read(report.with_file_name("settings.json"))?)?;
    let region = &d["region"][0];
    let mat = d["material"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == region["material"])
        .unwrap();
    assert_eq!(mat["density"]["const"], json!([997.0]));
    assert_eq!(mat["viscosity"]["const"], json!([0.00089]));
    assert_eq!(region["solver"]["turbModel"]["type"], 1);
    let bc = |name: &str| {
        region["bc"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["name"] == name)
            .unwrap()
    };
    assert_eq!(bc("inlet")["type"], 2);
    assert_eq!(
        bc("inlet")["publicData"]["momentum"]["velocity"]["const"],
        json!([0.01])
    );
    assert_eq!(
        bc("outlet")["publicData"]["momentum"]["staticP"]["const"],
        json!([0.0])
    );
    assert_eq!(bc("Wall")["publicData"]["momentum"]["slip"], 0);
    let gate = crate::precheck::run_for(&root, ctx.cfg, "solve")?;
    println!("{}", crate::precheck::render(&gate, true));
    assert!(gate.gate.passed);
    Ok(())
}
