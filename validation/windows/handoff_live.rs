//! 真机验收仅运行本地 CAD、网格、固定导出器和只读验收。GUI 动作只检查参数，不下发。
use super::*;
use serde_json::{json, Value};
use std::fs;

fn next(text: &str) -> Value {
    let mut lines = text.lines().filter_map(|s| s.strip_prefix("下一步："));
    let v =
        serde_json::from_str(lines.next().unwrap_or_else(|| panic!("缺少建议：{text}"))).unwrap();
    assert!(lines.next().is_none(), "同一回执不应建议多个步骤");
    v
}

#[test]
#[ignore = "需 Windows、指定的独立圆管夹具、FreeCAD/Gmsh、Python VTK 和 pyQFlux"]
fn live_handoff() -> anyhow::Result<()> {
    let dir = |name| std::env::var(name).map(PathBuf::from);
    let base = dir("QFA_HANDOFF_ROOT")?;
    let root = base.join("fresh");
    let src = dir("QFA_HANDOFF_SOURCE")?;
    let home = dir("QFLUX_HOME")?;
    assert!(root.is_absolute() && src.is_absolute() && !root.exists());
    // 新建而非复用已有目录，夹具中的脚本和数据只复制、不改写。
    fs::create_dir(&base)?;
    fs::create_dir(&root)?;
    for folder in [
        "00_agent",
        "01_geometry",
        "02_mesh",
        "03_project",
        "04_results",
        "05_report",
    ] {
        fs::create_dir(root.join(folder))?;
    }
    fs::copy(
        src.join("01_geometry/build_pipe.py"),
        root.join("01_geometry/build_pipe.py"),
    )?;
    fs::copy(
        src.join("02_mesh/pipe_ogrid.geo"),
        root.join("02_mesh/pipe.geo"),
    )?;
    let mut cfg = Config::default();
    cfg.workspace = root.to_string_lossy().into();
    cfg.geometry.exe = dir("QFA_FREECAD_BIN")?
        .join("FreeCADCmd.exe")
        .to_string_lossy()
        .into();
    cfg.geometry.visualize = false;
    cfg.mesh.exe = std::env::var("QFA_GMSH")?;
    cfg.mesh.visualize = false;
    cfg.enabled_skills = vec!["freecad-gmsh-qflux".into()];
    cfg.qflux.root = home.to_string_lossy().into();
    cfg.qflux.auto_host = false;
    cfg.qflux.live_gui = true;
    cfg.qflux.check_exe = home.join("pyQFlux.exe").to_string_lossy().into();
    cfg.qflux.check_args_template = r#""{exe}" file "{script}""#.into();
    let mut wf = Workflow::default();
    wf.reset(cfg.workspace.clone());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut ctx = ToolCtx {
        cfg: &mut cfg,
        wf: &mut wf,
        cancel: &cancel,
        emit: &mut |_| {},
    };
    let run = |name: &str, args: &Value, ctx: &mut ToolCtx| {
        let out = tools::execute(name, &args.to_string(), ctx);
        assert!(out.ok, "{name}：{}", out.content);
        out.content
    };
    let measure = |name, text: &str| {
        let compact = context::model_receipt(name, true, text);
        assert!(compact.contains("独立回读："));
        assert_eq!(next(text), next(&compact));
        let counts = (estimate_tokens(text), estimate_tokens(&compact));
        println!("{name} 原文={} 折叠后={}", counts.0, counts.1);
        counts
    };
    let mut geom = run(
        "run_geometry",
        &json!({"script":"01_geometry/build_pipe.py"}),
        &mut ctx,
    );
    assert!(ctx.wf.geometry_done, "{geom}");
    geom.push('\n');
    geom.push_str(&crate::handoff::geometry(ctx.wf).unwrap());
    let a = measure("run_geometry", &geom);
    let p = next(&geom);
    assert_eq!(p["tool"], "run_mesh");
    let mesh = run("run_mesh", &p["args"], &mut ctx);
    let b = measure("run_mesh", &mesh);
    assert!(a.1 + b.1 < a.0 + b.0);
    let mut export = next(&mesh);
    assert_eq!(export["tool"], "run_command");
    // get_state 恢复建议必须与本轮的导出参数完全一致，不再打开 MSH 或询问手册。
    let recovered = run("get_state", &json!({}), &mut ctx);
    assert_eq!(next(&recovered), export);
    assert_eq!(export["args"]["program"], "python");
    let argv = export["args"]["args"].as_array_mut().unwrap();
    assert!(argv[0].as_str().unwrap().ends_with("export_hex_cgns.py"));
    // 夹具的 GEO 明确为 m；MSH 不声明单位，只有本次工况提供这个值。
    if !argv.contains(&json!("--units")) {
        argv.extend([json!("--units"), json!("m")]);
    }
    let check = next(&run("run_command", &export["args"], &mut ctx));
    assert_eq!(check["tool"], "qflux_validate");
    let init = next(&run("qflux_validate", &check["args"], &mut ctx));
    assert_eq!(init["args"]["action"], "init_project");
    tools::qflux_script_source(&init["args"].to_string(), &ctx)?;
    println!("新建：GEO → MSH → CGNS → qflux_validate → init_project 参数通过");
    // 旧 QFX 必须和原始 CGNS 字节级绑定；不拿此次新生成的网格冒充原文件。
    let saved = base.join("saved");
    for folder in [
        "00_agent",
        "01_geometry",
        "02_mesh",
        "03_project",
        "04_results",
        "05_report",
    ] {
        fs::create_dir_all(saved.join(folder))?;
    }
    for name in [
        "02_mesh/pipe.cgns",
        "02_mesh/pipe.expected.json",
        "03_project/pipe.qfx",
        "03_project/pipe.setup.json",
    ] {
        fs::copy(src.join(name), saved.join(name))?;
    }
    fs::copy(
        src.join("01_geometry/build_pipe.py"),
        saved.join("01_geometry/build_pipe.py"),
    )?;
    ctx.wf.reset(saved.to_string_lossy());
    ctx.cfg.workspace = ctx.wf.case_dir.clone();
    let step = run(
        "run_geometry",
        &json!({"script":"01_geometry/build_pipe.py"}),
        &mut ctx,
    );
    assert!(ctx.wf.geometry_done, "{step}");
    let grid = next(&crate::handoff::geometry(ctx.wf).unwrap());
    let qfx = next(&run("qflux_validate", &grid["args"], &mut ctx));
    assert_eq!(qfx["args"]["input"], "03_project/pipe.qfx");
    let open = next(&run("qflux_validate", &qfx["args"], &mut ctx));
    assert_eq!(open["args"]["action"], "open_project");
    tools::qflux_script_source(&open["args"].to_string(), &ctx)?;
    let precheck = run("qflux_precheck", &json!({}), &mut ctx);
    println!("恢复：CGNS → QFX → open_project 参数通过；{precheck}");
    let gate = next(&precheck);
    assert_eq!(gate["args"]["action"], "start_solver");
    tools::qflux_script_source(&gate["args"].to_string(), &ctx)?;
    Ok(())
}
