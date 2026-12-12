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
        panel_snapshot(
            &mut app,
            width,
            250,
            &directory.join(format!("toolbar-{name}.png")),
            false,
        );
    }
}

#[test]
#[ignore = "需要指定真实案例审核数据和截图目录"]
fn review_visual_snapshots() {
    let case = PathBuf::from(std::env::var_os("QAGENT_REVIEW_CASE").unwrap());
    let directory = PathBuf::from(std::env::var_os("QFLUX_UI_SNAPSHOT_DIR").unwrap());
    std::fs::create_dir_all(&directory).unwrap();
    let data = std::fs::read(case.join("00_agent/engineering_review.json")).unwrap();
    for width in [440, 560] {
        let (mut app, _, _) = super::tests::fixture();
        app.case_dir = Some(case.clone());
        app.audit.case = Some(case.clone());
        app.audit.result = Some(Ok(serde_json::from_slice(&data).unwrap()));
        app.view = View::Results;
        panel_snapshot(
            &mut app,
            width,
            600,
            &directory.join(format!("review-{width}.png")),
            true,
        );
    }
}

fn panel_snapshot(
    app: &mut App,
    width: usize,
    height: usize,
    path: &std::path::Path,
    review: bool,
) {
    let context = super::tests::context();
    let mut textures = HashMap::new();
    let mut output = None;
    for _ in 0..3 {
        let frame = context.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    Vec2::new(width as f32, height as f32),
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
                        if review {
                            app.results_ui(ui);
                            return;
                        }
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
        output = Some(frame);
    }
    save_frame(
        &context,
        output.unwrap(),
        &textures,
        [width, height],
        app.pal.bg,
        path,
    );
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
    let meshes = context.tessellate(output.shapes, output.pixels_per_point);
    let mut pixels = vec![[background.r(), background.g(), background.b(), 255]; width * height];
    for clipped in meshes {
        let Primitive::Mesh(mesh) = clipped.primitive else {
            continue;
        };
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
                .max(clipped.clip_rect.min)
                .max(egui::Pos2::ZERO);
            let maximum = vertices
                .iter()
                .map(|v| v.pos)
                .fold(egui::pos2(f32::NEG_INFINITY, f32::NEG_INFINITY), |a, p| {
                    a.max(p)
                })
                .min(clipped.clip_rect.max)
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
