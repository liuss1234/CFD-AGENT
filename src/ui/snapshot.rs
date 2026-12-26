//! 离屏排版预览：直接使用 egui 的字体、布局和三角网格，供没有桌面捕获服务时检查浅/深主题。
//! 仅测试构建使用，不会进入发布程序；输出是软件渲染预览，不替代原生 GPU 窗口验收。
use super::*;
use egui::epaint::{ImageData, Primitive};
use std::collections::HashMap;

/// 手工运行：设置 QFLUX_UI_SNAPSHOT_DIR，再执行 cargo test visual_snapshots -- --ignored。
#[test]
#[ignore = "手工生成离屏视觉预览"]
fn visual_snapshots() {
    if let Some(directory) = std::env::var_os("QFLUX_TOOLBAR_SNAPSHOT_DIR") {
        toolbar_previews(&PathBuf::from(directory));
        return;
    }
    let directory = std::env::var_os("QFLUX_UI_SNAPSHOT_DIR")
        .map(PathBuf::from)
        .expect("请指定预览输出目录");
    std::fs::create_dir_all(&directory).unwrap();
    let report="**求解未通过收敛验收。**\n\n## 关键结果\n| 指标 | 当前值 | 阈值 | 判定 |\n| --- | ---: | ---: | :--- |\n| 连续性残差 | 1.28e-2 | 1e-4 | 未达标 |\n| 速度残差 | 8.50e-5 | 1e-4 | 达标 |\n| 质量不平衡 | 0.18 % | 1 % | 达标 |\n\n## 下一步\n- 优先检查出口回流与局部网格质量。\n- 保留当前场，调整后继续计算并核查监测曲线。\n\n> **验收条件**：残差、守恒和监测量稳定性需分别核验。";
    for (name, palette) in [("light", Palette::QFLUX), ("dark", Palette::DARK)] {
        let context = egui::Context::default();
        setup_fonts(&context);
        apply_style(&context, palette);
        let mut viewer = crate::markdown::Viewer::default();
        let style = crate::markdown::MdStyle {
            text: palette.text,
            muted: palette.muted,
            accent: palette.accent,
            code_bg: palette.input_bg,
            stroke: palette.stroke,
            size: 14.0,
        };
        let mut textures = HashMap::new();
        let mut output = None;
        for _ in 0..3 {
            let frame = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(640.0, 580.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::NONE
                                .fill(palette.bg)
                                .inner_margin(Margin::same(24)),
                        )
                        .show(ctx, |ui| {
                            ui.label(
                                RichText::new("排版验证 · 示例数据，非计算结果")
                                    .size(12.0)
                                    .color(palette.muted),
                            );
                            ui.add_space(12.0);
                            crate::markdown::render(ui, report, &style, &mut viewer, &[]);
                        });
                },
            );
            update_textures(&mut textures, &frame);
            output = Some(frame);
        }
        let output = output.unwrap();
        save_frame(
            &context,
            output,
            &textures,
            [640, 580],
            palette.bg,
            &directory.join(format!("Agent-layout-{name}.png")),
        );
    }
}

/// 复用现有离屏预览入口，检查真实输入控件在常用宽度、最小宽度和长模型名下的显示。
fn toolbar_previews(directory: &std::path::Path) {
    std::fs::create_dir_all(directory).unwrap();
    for (name, width, local_model) in [
        ("default", 560_usize, false),
        ("narrow", 440, false),
        ("local-long-name", 440, true),
    ] {
        let (mut app, _, _) = super::tests::fixture();
        if local_model {
            app.cfg.llm.provider = Provider::Ollama;
            app.cfg.llm.ollama_model = "local-cfd-model-with-a-long-name:latest".into();
            app.preview_next = Some(true);
        }
        let context = super::tests::context();
        let mut textures = HashMap::new();
        let mut output = None;
        for _ in 0..3 {
            let frame = context.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        Vec2::new(width as f32, 250.0),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::NONE
                                .fill(app.pal.bg)
                                .inner_margin(Margin::same(12)),
                        )
                        .show(ctx, |ui| {
                            ui.label(
                                RichText::new(format!("输入区预览 · {width}px"))
                                    .size(10.0)
                                    .color(app.pal.muted),
                            );
                            ui.add_space(8.0);
                            app.input_ui(ui, ctx);
                        });
                },
            );
            update_textures(&mut textures, &frame);
            output = Some(frame);
        }
        save_frame(
            &context,
            output.unwrap(),
            &textures,
            [width, 250],
            app.pal.bg,
            &directory.join(format!("toolbar-{name}.png")),
        );
    }
}

pub(super) fn update_textures(
    textures: &mut HashMap<egui::TextureId, egui::ColorImage>,
    frame: &egui::FullOutput,
) {
    for (id, delta) in &frame.textures_delta.set {
        let patch = match &delta.image {
            ImageData::Color(image) => (**image).clone(),
            ImageData::Font(font) => egui::ColorImage {
                size: font.size,
                pixels: font.srgba_pixels(None).collect(),
            },
        };
        if let Some([left, top]) = delta.pos {
            let target: &mut egui::ColorImage = textures.get_mut(id).unwrap();
            for y in 0..patch.size[1] {
                for x in 0..patch.size[0] {
                    target.pixels[(top + y) * target.size[0] + left + x] =
                        patch.pixels[y * patch.size[0] + x];
                }
            }
        } else {
            textures.insert(*id, patch);
        }
    }
}

pub(super) fn save_frame(
    context: &egui::Context,
    output: egui::FullOutput,
    textures: &HashMap<egui::TextureId, egui::ColorImage>,
    size: [usize; 2],
    background: egui::Color32,
    path: &std::path::Path,
) {
    let [width, height] = size;
    let scale = output.pixels_per_point;
    let meshes = context.tessellate(output.shapes, scale);
    let mut pixels = vec![[background.r(), background.g(), background.b(), 255]; width * height];
    for clipped in meshes {
        let Primitive::Mesh(mut mesh) = clipped.primitive else {
            continue;
        };
        // egui 顶点和裁剪框以逻辑点计，纹理 UV 和输出像素不在同一坐标系。
        let clip =
            egui::Rect::from_min_max(clipped.clip_rect.min * scale, clipped.clip_rect.max * scale);
        for vertex in &mut mesh.vertices {
            vertex.pos = vertex.pos * scale;
        }
        let texture = textures.get(&mesh.texture_id).unwrap();
        for triangle in mesh.indices.chunks_exact(3) {
            let vertices = [
                mesh.vertices[triangle[0] as usize],
                mesh.vertices[triangle[1] as usize],
                mesh.vertices[triangle[2] as usize],
            ];
            let edge = |a: egui::Pos2, b: egui::Pos2, p: egui::Pos2| {
                (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x)
            };
            let area = edge(vertices[0].pos, vertices[1].pos, vertices[2].pos);
            if area.abs() < 0.0001 {
                continue;
            }
            let minimum = vertices
                .iter()
                .map(|v| v.pos)
                .fold(egui::pos2(f32::INFINITY, f32::INFINITY), |a, p| a.min(p))
                .max(clip.min)
                .max(egui::Pos2::ZERO);
            let maximum = vertices
                .iter()
                .map(|v| v.pos)
                .fold(egui::pos2(f32::NEG_INFINITY, f32::NEG_INFINITY), |a, p| {
                    a.max(p)
                })
                .min(clip.max)
                .min(egui::pos2(width as f32, height as f32));
            for y in minimum.y.floor() as usize..maximum.y.ceil() as usize {
                for x in minimum.x.floor() as usize..maximum.x.ceil() as usize {
                    let point = egui::pos2(x as f32 + 0.5, y as f32 + 0.5);
                    let weights = [
                        edge(vertices[1].pos, vertices[2].pos, point) / area,
                        edge(vertices[2].pos, vertices[0].pos, point) / area,
                        edge(vertices[0].pos, vertices[1].pos, point) / area,
                    ];
                    if weights.iter().any(|w| *w < 0.0) {
                        continue;
                    }
                    let uv = vertices
                        .iter()
                        .zip(weights)
                        .fold(egui::Vec2::ZERO, |sum, (v, w)| sum + v.uv.to_vec2() * w);
                    let texel = sample(texture, uv);
                    let mut source = [0.0; 4];
                    for channel in 0..4 {
                        source[channel] = texel[channel]
                            * vertices
                                .iter()
                                .zip(weights)
                                .map(|(v, w)| v.color.to_array()[channel] as f32 / 255.0 * w)
                                .sum::<f32>();
                    }
                    let target = &mut pixels[y * width + x];
                    for channel in 0..3 {
                        target[channel] = ((source[channel]
                            + target[channel] as f32 / 255.0 * (1.0 - source[3]))
                            * 255.0)
                            .clamp(0.0, 255.0) as u8;
                    }
                }
            }
        }
    }
    let bytes: Vec<u8> = pixels.into_iter().flatten().collect();
    image::save_buffer(
        path,
        &bytes,
        width as u32,
        height as u32,
        image::ColorType::Rgba8,
    )
    .unwrap();
}

fn sample(texture: &egui::ColorImage, uv: egui::Vec2) -> [f32; 4] {
    let x = (uv.x * texture.size[0] as f32 - 0.5).clamp(0.0, (texture.size[0] - 1) as f32);
    let y = (uv.y * texture.size[1] as f32 - 0.5).clamp(0.0, (texture.size[1] - 1) as f32);
    let x0 = x.floor() as usize;
    let y0 = y.floor() as usize;
    let x1 = (x0 + 1).min(texture.size[0] - 1);
    let y1 = (y0 + 1).min(texture.size[1] - 1);
    let at = |x: usize, y: usize| texture.pixels[y * texture.size[0] + x].to_array();
    let corners = [at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1)];
    let fx = x - x0 as f32;
    let fy = y - y0 as f32;
    let weights = [
        (1.0 - fx) * (1.0 - fy),
        fx * (1.0 - fy),
        (1.0 - fx) * fy,
        fx * fy,
    ];
    let mut color = [0.0; 4];
    for c in 0..4 {
        color[c] = corners
            .iter()
            .zip(weights)
            .map(|(pixel, w)| pixel[c] as f32 / 255.0 * w)
            .sum();
    }
    color
}

/// 真实窗口的内容边框、上方导航和滚动区一起参与布局；缩放后采用逻辑点检查。
/// 设置 QFLUX_CARD_DIR 时额外输出实际像素尺寸的深色预览。
#[test]
fn card_gutters_and_long_tool_purpose_survive_resize() {
    let dir = std::env::var_os("QFLUX_CARD_DIR").map(PathBuf::from);
    if let Some(dir) = &dir {
        std::fs::create_dir_all(dir).unwrap();
    }
    let (mut app, _cmd, _ev) = super::tests::fixture();
    let ctx = super::tests::context();
    app.pal = Palette::DARK;
    apply_style(&ctx, app.pal);
    if dir.is_some() {
        app.logo = crate::media::logo_texture(&ctx);
    }
    app.cfg.theme = crate::config::Theme::Dark;
    app.cfg.llm.model = "deepseek-v4-flash-261017".into();
    app.cfg.geometry.exe = r"D:\Program Files\FreeCAD 1.1\bin\FreeCADCmd.exe".into();
    app.cfg.mesh.exe = r"D:\Program Files\FreeCAD 1.1\bin\gmsh.exe".into();
    app.cfg.qflux.root = r"C:\Program Files\TenFong\TenFong\TF-QFLUX".into();
    app.cfg.workspace = r"D:\QFluxAICases".into();
    app.draft = app.cfg.clone();
    app.model_options.push("sample".into());
    app.busy = true;
    app.stage = "求解计算".into();
    app.usage = (6_599_020, 115_700, 0, 0);
    let purpose = "读取配方 R3、R4：速度入口与压力出口的设置方式、材料与求解设置的正确写法，核对边界名称和单位。";
    app.plan.push(crate::agent::PlanStep {
        title: purpose.repeat(2),
        status: PlanStatus::Active,
    });
    app.bubbles.push(Bubble::User {
        text: "核对工程设置。".into(),
        files: vec![],
    });
    app.tool_groups_open.push(1);
    for (status, desc) in [
        (ToolStatus::Ok, "读取脚本说明书，检查案例目录。"),
        (ToolStatus::Running, purpose),
    ] {
        app.bubbles.push(Bubble::Tool(ToolCard {
            name: "run_command".into(),
            purpose: desc.into(),
            detail: "python".into(),
            logs: vec!["日志".into()],
            status,
            summary: String::new(),
            expanded: false,
        }));
    }

    let mut textures = HashMap::new();
    // 440 px / 125% = 352 逻辑点，不能只测配置里的默认窗口宽度。
    for (width, scale) in [
        (560., 1.),
        (440., 1.),
        (352., 1.25),
        (460., 1.25),
        (320., 1.5),
    ] {
        for (name, view) in [("chat", View::Chat), ("settings", View::Settings)] {
            app.view = view;
            let height = if view == View::Settings {
                1450.
            } else if width < 400. {
                480.
            } else {
                780.
            };
            let size = Vec2::new(width, height);
            for pass in 0..3 {
                let mut input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    ..Default::default()
                };
                input
                    .viewports
                    .get_mut(&egui::ViewportId::ROOT)
                    .unwrap()
                    .native_pixels_per_point = Some(scale);
                let output = ctx.run(input, |ctx| {
                    egui::CentralPanel::default()
                        .frame(
                            egui::Frame::NONE
                                .fill(app.pal.bg)
                                .stroke(Stroke::new(1.0_f32, app.pal.stroke)),
                        )
                        .show(ctx, |ui| {
                            app.title_bar(ui, ctx);
                            if view == View::Chat {
                                app.stage_bar(ui);
                            }
                            ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), 1.),
                                egui::Sense::hover(),
                            );
                            if view == View::Settings {
                                egui::Frame::NONE
                                    .inner_margin(Margin::symmetric(12, 6))
                                    .show(ui, |ui| app.settings_ui(ui, ctx));
                            } else {
                                app.chat_panel(ui, ctx);
                            }
                            assert!(
                                ui.min_rect().right() <= width + 0.5,
                                "{name} {width}pt @ {scale}: {:?}",
                                ui.min_rect()
                            );
                        });
                });
                if dir.is_some() {
                    update_textures(&mut textures, &output);
                }
                if pass == 2 {
                    let mut cards = 0;
                    let mut purpose_visible = false;
                    for shape in &output.shapes {
                        check_card_rect(&shape.shape, width, app.pal.card, &mut cards);
                        if let egui::Shape::Text(text) = &shape.shape {
                            if text.galley.job.text.ends_with(purpose)
                                && text.galley.job.text.starts_with("目的：")
                            {
                                let rect = text.galley.rect.translate(text.pos.to_vec2());
                                assert!(
                                    !text.galley.elided && rect.right() <= width - 20.,
                                    "{width}pt: {rect:?}"
                                );
                                purpose_visible = true;
                            }
                        }
                    }
                    assert!(cards >= 2, "{name} {width}pt: 未绘制卡片");
                    assert!(
                        view != View::Chat || purpose_visible,
                        "没有绘制完整工具目的"
                    );
                    if let Some(dir) = &dir {
                        let size = [
                            (width * scale).round() as usize,
                            (height * scale).round() as usize,
                        ];
                        save_frame(
                            &ctx,
                            output,
                            &textures,
                            size,
                            app.pal.bg,
                            &dir.join(format!("{name}-{width}.png")),
                        );
                    }
                }
            }
        }
    }
}

/// 卡片的外框需同时看得见两侧，不能仅通过裁剪超宽绘制来满足断言。
fn check_card_rect(shape: &egui::Shape, width: f32, card: Color32, count: &mut usize) {
    match shape {
        egui::Shape::Vec(items) => {
            for item in items {
                check_card_rect(item, width, card, count);
            }
        }
        egui::Shape::Rect(r)
            if r.fill == card && r.rect.width() > width * 0.75 && r.rect.left() < 17. =>
        {
            let left = r.rect.left();
            let right = width - r.rect.right();
            assert!(
                left >= 11.5 && (left - right).abs() < 1.5,
                "卡片左右边距不等：{left} / {right}，窗口宽 {width}"
            );
            *count += 1;
        }
        _ => {}
    }
}

/// 与主窗口走同一个 screen()；测试输入隔离，不派发消息或执行求解。
/// 可通过 QFA_WORKBENCH_CASE 指定已有案例，图片仍经报告模块校验。
#[test]
fn workbench_layout_preserves_conversation_and_bounds() {
    let dir = std::env::var_os("QFLUX_CARD_DIR").map(PathBuf::from);
    if let Some(dir) = &dir {
        std::fs::create_dir_all(dir).unwrap();
    }
    let (mut app, cmd, _ev) = super::tests::fixture();
    let ctx = super::tests::context();
    let case = std::env::var_os("QFA_WORKBENCH_CASE").map(PathBuf::from);
    let root = case
        .clone()
        .unwrap_or_else(|| std::env::temp_dir().join(crate::run_store::unique_id()));
    app.cfg.workspace = case
        .as_ref()
        .and_then(|p| p.parent())
        .unwrap_or(&root)
        .display()
        .to_string();
    app.case_dir = Some(root.clone());
    app.board.reader.root = Some(root.clone());
    app.board.reader.data = Some(if case.is_some() {
        assert!(root.is_dir());
        let data = run_view::Snapshot::read(&root);
        println!(
            "工作台实案：MSH={}，原生图片={:?}，同末步={}，残差目标={:?}",
            data.surface.is_some(),
            data.pictures.iter().map(|p| p.file).collect::<Vec<_>>(),
            data.monitors["iteration"],
            data.residuals_met()
        );
        data
    } else {
        run_view::Snapshot::default()
    });
    app.input = "核对当前工程，不要重算。".into();
    app.bubbles.push(Bubble::User {
        text: "请核对本次仿真结果。".into(),
        files: vec![],
    });
    app.attachments.push(PathBuf::from("notes.txt"));
    app.cfg.llm.model = "deepseek-测试超长模型名称".repeat(5);
    app.usage = (6_599_020, 115_700, 200, 0);
    app.cfg.theme = Theme::Dark;
    app.pal = Palette::DARK;
    apply_style(&ctx, app.pal);
    app.stage = "后处理".into();
    app.logo = crate::media::logo_texture(&ctx);
    let mut textures = HashMap::new();
    for (name, w, h, scale, view) in [
        ("wide", 1440., 900., 1., View::Chat),
        ("speed", 1366., 768., 1., View::Chat),
        ("checks", 1130., 720., 1., View::Chat),
        ("split", 760., 660., 1., View::Workbench),
        ("compact", 440., 600., 1.25, View::Chat),
        ("overview", 440., 600., 1.5, View::Workbench),
        ("plan", 440., 600., 1., View::Plans),
        ("solver", 1280., 800., 1., View::Plans),
        ("mini", 300., 58., 1., View::Chat),
    ] {
        app.view = view;
        app.collapsed = name == "mini";
        if name == "speed" {
            app.board.chart = 1;
        }
        if name == "checks" {
            app.board.chart = 3;
            app.board.detail = 1;
        }
        if name == "plan" || name == "solver" {
            app.new_plan(crate::solver_catalog::Solver::lookup("OpenFOAM").unwrap());
        }
        for pass in 0..3 {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(w, h))),
                ..Default::default()
            };
            raw.viewports
                .get_mut(&egui::ViewportId::ROOT)
                .unwrap()
                .native_pixels_per_point = Some(scale);
            let output = ctx.run(raw, |ctx| {
                egui::CentralPanel::default()
                    .frame(
                        egui::Frame::NONE
                            .fill(app.pal.bg)
                            .stroke(Stroke::new(1.0_f32, app.pal.stroke)),
                    )
                    .show(ctx, |ui| {
                        assert!(app.screen(ui, ctx).is_none());
                        if pass == 2 {
                            assert!(
                                ui.min_rect().right() <= w + 0.5,
                                "{name}: {:?}",
                                ui.min_rect()
                            );
                        }
                    });
            });
            if let Some(path) = &dir {
                update_textures(&mut textures, &output);
                if pass == 2 {
                    save_frame(
                        &ctx,
                        output,
                        &textures,
                        [(w * scale).round() as usize, (h * scale).round() as usize],
                        app.pal.bg,
                        &path.join(format!("board-{name}.png")),
                    );
                }
            }
        }
        assert_eq!(app.input, "核对当前工程，不要重算。");
        assert_eq!(app.attachments.len(), 1);
        assert!(cmd.try_recv().is_err());
        assert_eq!(app.case_dir.as_ref(), Some(&root));
        assert_eq!(app.bubbles.len(), 1);
    }
}
