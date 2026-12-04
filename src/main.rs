//! QFLUX 智能体 — 桌面悬浮窗入口
//!
//! 编译型实现：Rust + egui/eframe，主程序为单文件；CFD 任务依赖外部 FreeCAD、Gmsh、QFlux 和相应运行时。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adapters;
mod agent;
mod builtin_skill;
mod case_history;
mod config;
#[cfg(windows)]
mod credentials;
mod experience;
mod llm;
mod markdown;
mod mcp;
mod media;
mod preview;
mod process;
mod progress;
mod prompt;
mod run_store;
mod skill;
mod store;
mod tools;
mod ui;
mod validation;
mod workflow;
mod workflow_config;

fn main() -> eframe::Result<()> {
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
                "warning": warning,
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
    // 部署内嵌技能：首次全量释放，升级时只更新变化的程序文件并备份旧版本
    if let Err(error) = skill::bootstrap_bundled(&mut cfg) {
        eprintln!("内嵌技能部署失败：{error:#}");
    }
    if cfg_changed {
        let _ = cfg.save();
    }
    let always_on_top = cfg.always_on_top;

    let viewport = egui::ViewportBuilder::default()
        .with_title("Agent")
        .with_inner_size([ui::WIN_W, ui::WIN_H])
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

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        viewport,
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        "Agent",
        options,
        Box::new(move |cc| Ok(Box::new(ui::App::new(cc, cfg, warning)))),
    )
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
