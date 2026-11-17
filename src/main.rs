//! QFLUX 智能体 — 桌面悬浮窗入口
//!
//! 编译型实现：Rust + egui/eframe，单文件可执行程序，无运行时依赖（Windows 需 VC 运行库）。

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod adapters;
mod agent;
mod config;
mod llm;
mod markdown;
mod mcp;
mod media;
mod process;
mod prompt;
mod skill;
mod store;
mod tools;
mod ui;
mod workflow;

fn main() -> eframe::Result<()> {
    let (mut cfg, warning) = config::Config::load_or_default();
    // 首次启动时自动登记 QFLUX 安装目录内的 MCP 服务端
    if mcp::autodetect(&mut cfg).is_some() {
        let _ = cfg.save();
    }
    let always_on_top = cfg.always_on_top;

    let viewport = egui::ViewportBuilder::default()
        .with_title("QFLUX 智能体")
        .with_inner_size([440.0, 690.0])
        .with_min_inner_size([300.0, 420.0])
        .with_decorations(false)
        .with_transparent(false)
        .with_resizable(false)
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
        "QFLUX 智能体",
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
