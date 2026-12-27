//! 显式选择空白宿主的真机回归。没有模型、回放响应或桩；一次只建一个全新案例。
use super::*;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    env, fs,
    process::Command,
    time::{Duration, Instant},
};

const MCP: &str = "mcp__qflux-mcp__run_qfx_python";
const LIMIT: f64 = 1e-6;
const MAX_STEPS: u64 = 300;
const CORES: u32 = 2;
const EXPECTED: &str = "02_mesh/pipe.expected.json";
const CGNS: &str = "02_mesh/pipe.cgns";
const TEMPLATE: &str = include_str!("../../assets/skills/freecad-gmsh-qflux/assets/pipe_ogrid.geo");

fn run(a: &mut Agent, name: &str, args: Value) -> Result<String> {
    let start = Instant::now();
    let raw = args.to_string();
    let before = crate::reuse::flags(&a.wf);
    let snapshot = crate::progress::snapshot(&a.wf.case_dir);
    if crate::progress::post_tool(name, &raw) {
        crate::progress::enter(&mut a.wf);
    } else {
        crate::workflow_config::advance_tool(&mut a.wf, name, &raw);
    }
    let mut emit = |e: ToolEv| {
        if let ToolEv::Log(line) = e {
            println!("{line}")
        }
    };
    println!(">>> {name} {raw}");
    let msg = if name == "qflux_execute" {
        let req = a.prepare_gui(&raw, &mut emit)?;
        let target = a.bound_gui_host.clone().context("未指定测试窗口")?;
        a.ensure_qflux_target(MCP, Some(&target), true)?;
        ensure!(
            a.bound_gui_host.as_ref() == Some(&target),
            "测试宿主变化，终止"
        );
        let root = Path::new(&a.wf.case_dir);
        let (msg, _) = gui_job::execute(
            &root.join("00_agent/gui_operations"),
            &req,
            &target,
            180,
            &a.cancel,
            |line| println!("{line}"),
            |payload| {
                a.mcp.call_controlled_timeout(
                    MCP,
                    payload,
                    Some(&root.join("04_results/mcp-images")),
                    Some(&a.cancel),
                    180,
                )
            },
        )?;
        msg
    } else {
        let mut ctx = ToolCtx {
            cfg: &mut a.cfg,
            wf: &mut a.wf,
            cancel: &a.cancel,
            emit: &mut emit,
        };
        let result = tools::execute(name, &raw, &mut ctx);
        ensure!(result.ok, "{}: {}", name, result.content);
        result.content
    };
    let post = crate::progress::finish(&mut a.wf, name, &raw, true, &snapshot, &[]);
    crate::reuse::checkpoint(&a.cfg, &mut a.wf, name, true, before, post)?;
    store::write_state(Path::new(&a.wf.case_dir), &a.wf, None, None)?;
    println!("<<< {:.2}s {msg}", start.elapsed().as_secs_f64());
    Ok(msg)
}

fn live(a: &mut Agent, args: Value) -> Result<Value> {
    let msg = run(a, "qflux_execute", args)?;
    Ok(serde_json::from_str(
        msg.trim_end().lines().next_back().context("缺少回执")?,
    )?)
}

#[test]
#[ignore = "真实 TF-QFLUX 计算：需要显式指定独立空白 GUI 的 PID、软件路径和新工作目录"]
fn structured_pipe() -> Result<()> {
    let started = Instant::now();
    let work = PathBuf::from(env::var("QFA_LIVE_DIR")?);
    ensure!(work.is_absolute(), "工作目录须为新的绝对路径");
    fs::create_dir(&work).context("拒绝复用工作区")?;
    let freecad = PathBuf::from(env::var("QFA_FREECAD_BIN")?);
    let q = PathBuf::from(env::var("QFA_QFLUX_ROOT")?);
    let target = env::var("QFA_QFLUX_GUI_PID")?.parse::<u32>()?;
    ensure!(target > 0 && pid_alive(target), "未找到目标 PID");
    let host = format!("gui-{target}");
    let mut cfg = Config::default();
    cfg.ephemeral = true;
    cfg.workspace = work.to_string_lossy().into_owned();
    cfg.command_timeout_mins = 3;
    cfg.geometry.exe = freecad
        .join("FreeCADCmd.exe")
        .to_string_lossy()
        .into_owned();
    cfg.mesh.exe = env::var("QFA_GMSH_EXE")?;
    cfg.qflux.root = q.to_string_lossy().into_owned();
    cfg.qflux.check_exe = q.join("pyQFlux.exe").to_string_lossy().into_owned();
    cfg.qflux.auto_host = false;
    cfg.qflux.live_gui = true;
    cfg.qflux.cores = CORES;
    cfg.qflux.residual_tolerance = LIMIT;
    cfg.qflux.solve_timeout_mins = 6;
    cfg.mcp_servers = vec![crate::config::McpServer {
        name: "qflux-mcp".into(),
        command: q
            .join("qflux-mcp/qflux-mcp.exe")
            .to_string_lossy()
            .into_owned(),
        ..Default::default()
    }];
    let (mcp, notes) = McpRegistry::new(&cfg.mcp_servers);
    println!("MCP: {notes:?}");
    let (ev, _rx) = channel();
    let mut a = Agent {
        cfg,
        mcp,
        wf: Workflow::default(),
        history: Vec::new(),
        cancel: Arc::new(AtomicBool::new(false)),
        ev,
        cmd_rx: channel().1,
        host_tried: false,
        rebind_retried: false,
        bound_gui_host: Some(host.clone()),
        rebind_note: None,
        usage_in: 0,
        usage_out: 0,
        usage_cached: 0,
        turn_seq: 0,
    };
    let hosts = a.qflux_host_list(true)?;
    println!("GUI: {hosts:?}");
    ensure!(hosts.contains(&host), "目标 GUI 未注册，不改绑");
    run(&mut a, "create_case", json!({"name":"pipe"}))?;
    let root = PathBuf::from(&a.wf.case_dir);
    ensure!(root.parent() == Some(work.as_path()), "案例路径错误");
    fs::write(
        root.join("01_geometry/pipe.py"),
        include_str!("../../validation/pipeline/pipe_geometry.py"),
    )?;
    run(
        &mut a,
        "run_geometry",
        json!({"script":"01_geometry/pipe.py"}),
    )?;
    let sizes: Value =
        serde_json::from_slice(&fs::read(root.join("01_geometry/dimensions.json"))?)?;
    let length = sizes["length_m"].as_f64().context("无长度")?;
    let radius = sizes["radius_m"].as_f64().context("无半径")?;
    ensure!(
        (length - 0.12).abs() < 1e-8 && (radius - 0.005).abs() < 1e-8,
        "管道尺寸不匹配"
    );
    // No change to the default case. Refine all three directions, not only the rim.
    let (nc, nr, nx): (u64, u64, u64) = match env::var("QFA_PIPE_LEVEL").as_deref() {
        Err(env::VarError::NotPresent) | Ok("coarse") => (6, 4, 40),
        Ok("medium") => (9, 6, 60),
        Ok("fine") => (12, 8, 80),
        Ok("extra") => (15, 10, 100),
        _ => anyhow::bail!("QFA_PIPE_LEVEL 只支持 coarse、medium、fine 或 extra"),
    };
    let geo = TEMPLATE
        .replace("nc = 6;", &format!("nc = {nc};"))
        .replace("nr = 4;", &format!("nr = {nr};"))
        .replace("nx = 40;", &format!("nx = {nx};"))
        .replace("L = 0.120;", &format!("L = {length:.9};"))
        .replace("R = 0.005;", &format!("R = {radius:.9};"));
    fs::write(root.join("02_mesh/pipe.geo"), geo)?;
    run(
        &mut a,
        "run_mesh",
        json!({"input":"02_mesh/pipe.geo","output":"02_mesh/pipe.msh","dimension":3}),
    )?;
    let export = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("assets/skills/freecad-gmsh-qflux/scripts/export_hex_cgns.py");
    let status = Command::new(crate::test_python())
        .current_dir(&root)
        .arg(export)
        .args(["02_mesh/pipe.msh", "--units", "m", "--freecad-bin"])
        .arg(&freecad)
        .status()?;
    ensure!(status.success(), "CGNS 转换失败");
    let mesh: Value = serde_json::from_slice(&fs::read(root.join(EXPECTED))?)?;
    let zone = &mesh["regions"]["fluid_main"];
    let ends = nc*nc + 4*nc*nr;
    ensure!(
        zone["cells"] == ends*nx
            && zone["nodes"] == (ends + 2*nc + 1)*(nx+1)
            && zone["boundaries"] == json!({"inlet":ends,"outlet":ends,"Wall":4*nc*nx}),
        "网格不符合圆管基线"
    );
    run(
        &mut a,
        "qflux_validate",
        json!({"input":CGNS,"expected":EXPECTED}),
    )?;
    let measured = crate::mesh_study::review(&root).context("缺少独立几何偏差测量")?;
    println!("SECTION {}", serde_json::to_string(&measured)?);
    ensure!(measured.exceeds_screen() == (nc < 10), "圆截面面积偏差判断错误");
    let init = live(&mut a, json!({"action":"inspect"}))?;
    ensure!(
        init["pid"] == target
            && init["zone_count"] == 0
            && init["result"] == ""
            && init["project"] == "",
        "指定 GUI 不是空白窗口"
    );
    live(
        &mut a,
        json!({"action":"init_project","operation_id":"init","input":CGNS,"cores":CORES,
        "max_iterations":MAX_STEPS,"residual_limit":LIMIT}),
    )?;
    live(
        &mut a,
        json!({"action":"set_material","operation_id":"water","density_kg_m3":997.0,"viscosity_pa_s":0.00089}),
    )?;
    live(
        &mut a,
        json!({"action":"convert_boundary","operation_id":"bc","speed_m_s":0.01,"gauge_pa":0.0}),
    )?;
    live(
        &mut a,
        json!({"action":"save_project","operation_id":"save"}),
    )?;
    run(
        &mut a,
        "qflux_validate",
        json!({"input":"03_project/pipe.qfx","expected":EXPECTED}),
    )?;
    run(&mut a, "qflux_precheck", json!({}))?;
    live(
        &mut a,
        json!({"action":"start_solver","operation_id":"solve"}),
    )?;
    ensure!(
        root.join("00_agent/pipeline/solve.json").is_file(),
        "未经过标准执行器"
    );
    let deadline = Instant::now() + Duration::from_secs(360);
    loop {
        ensure!(Instant::now() < deadline, "求解超时，仅停止等待");
        std::thread::sleep(Duration::from_secs(3));
        let s = live(&mut a, json!({"action":"solver_status"}))?;
        match s["state"].as_str() {
            Some("succeeded") if s["current_result"] != "" => break,
            Some("running" | "submitted" | "succeeded") => continue,
            _ => anyhow::bail!("原生任务异常：{s}"),
        }
    }
    run(&mut a, "qflux_verify", json!({}))?;
    let ev = crate::pipeline::qflux::audit(&root)?.context("未签发结果")?;
    let m = &ev["monitors"];
    ensure!(
        m["imbalance_pct"].as_f64().is_some_and(|x| x <= 0.01)
            && m["iteration"]
                .as_u64()
                .is_some_and(|n| (1..=MAX_STEPS).contains(&n))
            && m["pressure_drop"]
                .as_f64()
                .is_some_and(|x| (x / 0.414224 - 1.).abs() <= 0.05),
        "质量不平衡、迭代步数或同工况静压差偏差超过回归门槛"
    );
    live(
        &mut a,
        json!({"action":"export_slice","operation_id":"native","axis":"z","position_m":0.,"field":"both"}),
    )?;
    let imgs = crate::report::native::Images::read(&root);
    ensure!(
        imgs.chart.is_some() && imgs.fields.len() == 2,
        "缺少原生窗口图"
    );
    run(&mut a, "qflux_report", json!({}))?;
    let html = fs::read_dir(root.join("04_results/reports"))?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e == "html"))
        .context("无报告")?;
    let text = fs::read_to_string(&html)?;
    ensure!(
        html.with_extension("card.json").is_file()
            && text.matches("data:image/png;base64,").count() == 3
            && a.wf.solve_done
            && a.wf.post_done,
        "报告、复现卡或状态不完整"
    );
    // 首算即核对新版本写入的终态指纹；不得走无终态指纹的旧工程兼容分支。
    let terminal: Value =
        serde_json::from_slice(&fs::read(root.join("00_agent/pipeline/status.json"))?)?;
    ensure!(
        terminal["phase"] == "ended"
            && terminal["dat_sha256"] == ev["dat_sha256"]
            && terminal["qfx_sha256"] == ev["qfx_sha256"],
        "缺失终态文件指纹"
    );
    let card: Value = serde_json::from_slice(&fs::read(html.with_extension("card.json"))?)?;
    ensure!(
        card["agent_version"] == crate::VERSION && card["missing"] == json!([]),
        "版本错误或复现卡有缺项：{}",
        card["missing"]
    );
    println!(
        "PASS {:.2}s {} {ev}",
        started.elapsed().as_secs_f64(),
        html.display()
    );
    Ok(())
}
