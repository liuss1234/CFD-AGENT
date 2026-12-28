//! 仿真助手 — 桌面悬浮窗入口
//!
//! 编译型实现：Rust + egui/eframe，主程序为单文件；CFD 任务依赖外部 FreeCAD、Gmsh、QFlux 和相应运行时。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

/// 用户界面、交付件和 CLI 共用四段展示号；内部 Cargo 元数据保持 SemVer。
pub(crate) const VERSION:&str=env!("QFA_DISPLAY_VERSION");
mod adapters;
mod agent;
mod atomic_file;
mod bench;
mod boundary_names;
mod builtin_skill;
mod case_history;
mod compare;
mod config;
mod diagnosis;
mod desktop;
mod diagnostics;

#[cfg(test)]
fn test_python() -> String {
    static PYTHON: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    PYTHON
        .get_or_init(|| {
            let path = std::env::var_os("QAGENT_TEST_PYTHON")
                .map(std::path::PathBuf::from)
                .or_else(|| diagnostics::python(""))
                .expect("测试需要 Python 3，请设置 QAGENT_TEST_PYTHON 指向解释器");
            assert!(path.is_file(), "测试解释器不存在：{}", path.display());
            path.to_string_lossy().into_owned()
        })
        .clone()
}
#[cfg(windows)]
mod credentials;
mod experience;
mod handoff;
mod harness;
mod kb;
mod llm;
mod markdown;
mod mcp;
mod media;
mod pdf;
mod pipeline;
mod precheck;
mod preview;
mod process;
mod progress;
mod prompt;
mod reuse;
mod repro;
mod report;
mod run_store;
mod solver_catalog;
mod flow;
mod solver_job;
mod skill;
mod store;
mod sweep;
mod mesh_study;
mod star;
mod task_view;
mod telemetry;
mod templates;
mod textdecode;
mod tools;
mod ui;
mod validation;
mod workflow;
mod workflow_config;

/// 仅测试入口设置，按一次用户消息累计服务端用量，普通桌面会话不启用。
static TEST_TURN_LIMIT: std::sync::OnceLock<u64> = std::sync::OnceLock::new();

fn main() -> eframe::Result<()> {
    if std::env::args_os().nth(1).is_some_and(|s| s == "--flow") {
        std::process::exit(flow::cli(&std::env::args_os().skip(2).collect::<Vec<_>>()));
    }
    if std::env::args_os().nth(1).is_some_and(|s| s == "--star-check" || s == "--star-run" || s.to_string_lossy().starts_with("--star-fan-")) {
        std::process::exit(star::cli(&std::env::args_os().skip(1).collect::<Vec<_>>()));
    }
    // 只读任务列表早于配置、模型和 GUI 初始化，不允许用此入口发起或取消任务。
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--mesh-study") {
        std::process::exit(mesh_study::cli(&std::env::args_os().skip(2).collect::<Vec<_>>()));
    }
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--list-tasks") {
        std::process::exit(task_view::cli(&std::env::args_os().skip(2).collect::<Vec<_>>()));
    }
    if std::env::args_os().nth(1).is_some_and(|a|a=="--inspect-submission"){
        let args=std::env::args_os().skip(2).collect::<Vec<_>>();
        let result=match args.as_slice(){
            [root]=>pipeline::qflux::inspect_submission(std::path::Path::new(root)),
            _=>Err(anyhow::anyhow!("用法：--inspect-submission 原始案例根目录")),
        };
        match result{
            Ok(v) => {
                println!("{v}");
                // 半写票据也输出结构化核查指引，仍以退出码 2 区分文件损坏和正常核查。
                if v.get("error").is_some() {
                    std::process::exit(2);
                }
                return Ok(());
            }
            Err(e)=>{println!("{}",serde_json::json!({"state":"unknown","error":format!("{e:#}"),"executable":false,"auto_resubmit":false}));std::process::exit(2);}
        }
    }
    // 结构校验必须在加载用户配置、连接 MCP 或发起模型请求之前退出。
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--check-pipeline") {
        std::process::exit(pipeline::cli(&std::env::args_os().skip(2).collect::<Vec<_>>()));
    }
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--qflux-worker") {
        if let Err(error) = solver_job::worker() {
            eprintln!("QSolver worker: {error:#}");
            std::process::exit(1);
        }
        return Ok(());
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--version")
    {
        println!("qflux-agent {}", crate::VERSION);
        return Ok(());
    }
    // v0.1.59 A5：一条命令跑完 mock/契约层基准，不进入 GUI。
    if std::env::args_os().nth(1).is_some_and(|arg| arg == "--bench") {
        let args = std::env::args().skip(2).collect::<Vec<_>>();
        match bench::cli(&args) {
            Ok(code) => std::process::exit(code),
            Err(error) => {
                eprintln!("Bench v0 失败：{error:#}");
                std::process::exit(1);
            }
        }
    }
    // 假宿主：作为独立进程被 App 的 MCP 客户端拉起，不进入 GUI 启动路径。
    if std::env::args_os().any(|arg| arg == "--fake-mcp") {
        std::process::exit(harness::mock::serve_fake_mcp());
    }
    if let Some(path) = std::env::args_os()
        .nth(1)
        .filter(|arg| arg == "--preview-job")
        .and_then(|_| std::env::args_os().nth(2))
    {
        let result = preview::run(std::path::Path::new(&path));
        if let Err(error) = &result {
            eprintln!("预览执行失败：{error:#}");
        }
        std::process::exit(if result.is_ok() { 0 } else { 1 });
    }
    let desktop = std::env::args_os().skip(1).all(|a| a == "--float" || a == "--workbench");
    if desktop {
        desktop::prepare();
    }
    let (mut cfg, warning) = config::Config::load_or_default();
    // 分发验收入口：走与 GUI 相同的启动读取路径，仅输出配置状态，不启动模型/CFD/MCP。
    // 不输出 Key 原文；旧配置的明文清理行为与正常启动保持一致。
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--check-config")
    {
        println!(
            "{}",
            serde_json::json!({
                "config_path": config::Config::path(),
                "api_key_present": !cfg.llm.api_key.trim().is_empty(),
                "provider": cfg.llm.provider,
                "warning": warning.clone(),
            })
        );
        return Ok(());
    }
    // 首次启动时自动登记 QFLUX 安装目录内的 MCP 服务端
    let mut cfg_changed = mcp::autodetect(&mut cfg).is_some();
    // 自动关联本机已安装的 FreeCAD / Gmsh / QFLUX 与 Python，免去手填路径
    if adapters::autodetect_config(&mut cfg) {
        cfg_changed = true;
    }
    // 内嵌测试桩：显式 --test-harness 才开启，未开启时不影响正常启动。
    // ui profile 用 Mock LLM + 假宿主；e2e profile 用真实配置、真实宿主与真实求解。
    let harness_mode = std::env::args_os().any(|arg| arg == "--test-harness");
    let harness_hidden = harness_mode && std::env::args_os().any(|arg| arg == "--hidden");
    if harness_mode {
        if std::env::args_os().any(|a| a == "--test-token-limit") {
            let Some(n) = arg_value("--test-token-limit").and_then(|s| s.parse::<u64>().ok()).filter(|n| *n > 0) else {
                eprintln!("--test-token-limit 需要正整数；未启动测试");
                std::process::exit(2);
            };
            let _ = TEST_TURN_LIMIT.set(n);
        }
        let profile = arg_value("--profile").unwrap_or_else(|| "ui".to_string());
        if profile != "ui" && profile != "e2e" {
            eprintln!("--profile 只支持 ui 或 e2e，收到 {profile}");
            std::process::exit(2);
        }
        harness::mock::set_scenario(&arg_value("--scenario").unwrap_or_else(|| "text".to_string()));
        harness::enable(std::env::args_os().any(|arg| arg == "--allow-destructive"));
        if profile == "ui" {
            let base = match harness::mock::start_llm() {
                Ok(base) => base,
                Err(error) => {
                    eprintln!("{error}");
                    std::process::exit(1);
                }
            };
            cfg.llm.base_url = base.clone();
            cfg.llm.api_key = "harness".into();
            cfg.llm.model = "harness".into();
            cfg.mcp_servers = vec![config::McpServer {
                name: "qflux-mcp".into(),
                command: std::env::current_exe()
                    .map(|p| p.to_string_lossy().to_string())
                    .unwrap_or_default(),
                args: vec!["--fake-mcp".into()],
                env: Vec::new(),
                enabled: true,
            }];
            harness::set_mock(harness::MockCfg {
                base_url: base,
                model: "harness".into(),
            });
            // ui profile 使用临时工作区，避免把测试案例与历史写进用户目录。
            cfg.workspace = std::env::temp_dir()
                .join("qflux-harness")
                .join(std::process::id().to_string())
                .to_string_lossy()
                .to_string();
        }
        // 测试桩不得写回用户配置：Mock 覆盖只存在于本次进程。
        cfg_changed = false;
        cfg.ephemeral = true;
        harness::mcp::spawn();
    }
    // 部署内嵌技能：首次全量释放，升级时只更新变化的程序文件并备份旧版本
    if let Err(error) = skill::bootstrap_bundled(&mut cfg) {
        eprintln!("内嵌技能部署失败：{error:#}");
    }
    // 知识库目录：即使总开关未开启也先建空目录，方便用户直接放入 .md/.txt 资料
    if let Err(error) = std::fs::create_dir_all(kb::knowledge_root()) {
        eprintln!("创建知识库目录失败：{error:#}");
    }
    if cfg_changed {
        let _ = cfg.save();
    }
    // 启动只读检测：配置明显偏离常见正确用法时只提示，不自动改配置。
    // 配置读取失败属于错误（红），配置漂移属于建议（黄）。
    let mut startup_notes: Vec<(String, bool)> =
        warning.into_iter().map(|text| (text, true)).collect();
    startup_notes.extend(
        config::drift_warnings(&cfg)
            .into_iter()
            .map(|text| (text, false)),
    );
    let always_on_top = cfg.always_on_top;

    let open_workbench = std::env::args_os().any(|a| a == "--workbench")
        || (desktop && !std::env::args_os().any(|a| a == "--float"));
    let viewport = egui::ViewportBuilder::default()
        .with_title("仿真助手")
        // 双击进入原生工作台，--float 保留悬浮窗启动。
        .with_maximized(open_workbench && !harness_hidden)
        .with_inner_size(if open_workbench && harness_hidden {
            [1370., 780.]
        } else {
            [ui::WIN_W, ui::WIN_H]
        })
        .with_min_inner_size([ui::MIN_WIN_W, ui::MIN_WIN_H])
        .with_decorations(false)
        .with_transparent(false)
        .with_resizable(true)
        .with_window_level(if always_on_top {
            egui::WindowLevel::AlwaysOnTop
        } else {
            egui::WindowLevel::Normal
        })
        .with_icon(media::app_icon().unwrap_or_else(build_icon));
    // Windows 会暂停隐藏窗口的绘制。自动化窗口放在屏幕外，保留实际布局和帧回执。
    let viewport = if harness_hidden {
        viewport
            .with_active(false)
            .with_taskbar(false)
            .with_position(egui::pos2(-16000., -16000.))
    } else {
        viewport
    };

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport,
        centered: !harness_hidden,
        ..Default::default()
    };

    eframe::run_native(
        "仿真助手",
        options,
        Box::new(move |cc| Ok(Box::new(ui::App::new(cc, cfg, startup_notes)))),
    )
}

/// 读取 `--name value` 形式的参数值。
fn arg_value(name: &str) -> Option<String> {
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg.to_string_lossy() == name {
            return args.next().map(|value| value.to_string_lossy().to_string());
        }
    }
    None
}

/// 程序图标：深色圆底 + 青色圆点
fn build_icon() -> egui::IconData {
    let size = 64u32;
    let mut rgba = vec![0u8; (size * size * 4) as usize];
    let center = 31.5f32;
    for y in 0..size {
        for x in 0..size {
            let i = ((y * size + x) * 4) as usize;
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let d = (dx * dx + dy * dy).sqrt();
            let px = if d < 30.0 {
                if d < 9.0 {
                    [64, 200, 178, 255]
                } else if d < 12.0 {
                    [21, 23, 29, 255]
                } else {
                    [30, 34, 42, 255]
                }
            } else {
                [0, 0, 0, 0]
            };
            rgba[i..i + 4].copy_from_slice(&px);
        }
    }
    egui::IconData {
        rgba,
        width: size,
        height: size,
    }
}
