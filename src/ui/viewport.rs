//! Depth-tested view of the archived fluid domain. Coordinates are normalized
//! only for drawing; dimensions and engineering results come from the receipt.
use super::*;
use crate::flow::preview::{Preview, Triangle};
use egui::{pos2, vec2, Rect, Sense};

pub(super) struct Camera {
    yaw: f32,
    pitch: f32,
    zoom: f32,
    frame: usize,
    lines: bool,
    texture: Option<egui::TextureHandle>,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.62,
            pitch: 0.44,
            zoom: 1.,
            frame: 1,
            lines: true,
            texture: None,
        }
    }
}
const COLORS: [[u8; 3]; 5] = [
    [103, 162, 222],
    [25, 194, 180],
    [249, 148, 63],
    [173, 139, 226],
    [164, 210, 248],
];
impl Camera {
    pub(super) fn surface() -> Self {
        Self {
            frame: 0,
            ..Default::default()
        }
    }
    pub(super) fn thumbnail(&mut self, ui: &mut Ui, pal: Palette, data: &Preview, h: f32) {
        self.paint_view(ui, pal, data, h, true);
    }
    pub fn draw(&mut self, ui: &mut Ui, pal: Palette, data: &Preview, h: f32) {
        if data.frames[0].is_empty() {
            ui.colored_label(pal.muted, &data.mesh_note);
            return;
        }
        let narrow = ui.available_width() < 490.;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.;
            ui.spacing_mut().button_padding.x = if narrow { 5. } else { 9. };
            for (i, name) in ["表面", "剖切", "中截面"].iter().enumerate() {
                if data.frames[i].is_empty() {
                    continue;
                }
                let r = ui.selectable_label(self.frame == i, *name);
                crate::harness::on(
                    &format!("h:studio.mesh.{i}"),
                    crate::harness::Role::Radio,
                    &r,
                    name,
                );
                if r.clicked() {
                    self.frame = i;
                    self.zoom = 1.;
                    self.texture = None;
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("复位").clicked() {
                    self.reset()
                }
                if ui.button("＋").clicked() {
                    self.scale(1.22)
                }
                if ui.button("−").clicked() {
                    self.scale(1. / 1.22)
                }
                if ui.selectable_label(self.lines, "网格线").clicked() {
                    self.lines = !self.lines;
                    self.texture = None;
                }
            });
        });
        self.paint_view(ui, pal, data, h, false);
    }
    fn paint_view(&mut self, ui: &mut Ui, pal: Palette, data: &Preview, h: f32, thumbnail: bool) {
        let narrow = ui.available_width() < 490.;
        let (rect, r) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), h), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        crate::harness::on(
            if thumbnail {
                "h:projects.mesh"
            } else {
                "h:studio.viewport"
            },
            crate::harness::Role::Label,
            &r,
            "CGNS 三维网格",
        );
        painter.rect_filled(
            rect,
            9.,
            if pal.dark {
                Color32::from_rgb(16, 32, 51)
            } else {
                Color32::from_rgb(244, 248, 253)
            },
        );
        let stroke = Stroke::new(0.7_f32, pal.stroke.gamma_multiply(0.58));
        for i in 1..(rect.width() / 32.) as i32 + 1 {
            painter.vline(rect.left() + i as f32 * 32., rect.y_range(), stroke);
        }
        for i in 1..(h / 32.) as i32 + 1 {
            painter.hline(rect.x_range(), rect.top() + i as f32 * 32., stroke);
        }
        if self.frame != 2 {
            if r.dragged() {
                let delta = r.drag_delta();
                self.yaw += delta.x * 0.009;
                self.pitch = (self.pitch + delta.y * 0.009).clamp(-1.52, 1.52);
                self.texture = None;
            }
            if r.hovered() {
                ui.ctx().set_cursor_icon(if r.dragged() {
                    egui::CursorIcon::Grabbing
                } else {
                    egui::CursorIcon::Grab
                });
            }
        }
        if r.double_clicked() {
            self.reset();
        }
        let scale = if r.dragged() {
            0.75
        } else {
            ui.ctx().pixels_per_point().min(1.65)
        };
        let size = [
            (rect.width() * scale).clamp(2., 1950.) as usize,
            (h * scale).clamp(2., 1150.) as usize,
        ];
        if self.texture.as_ref().is_none_or(|t| t.size() != size) {
            let image = self.raster(&data.frames[self.frame], size);
            self.texture = Some(ui.ctx().load_texture(
                "checked-fluid",
                image,
                egui::TextureOptions::LINEAR,
            ));
        }
        if let Some(t) = &self.texture {
            painter.image(
                t.id(),
                rect,
                Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                Color32::WHITE,
            );
        }
        if self.frame != 2 && !narrow {
            let center = pos2(rect.left() + 37., rect.bottom() - 59.);
            let (l, c) = self.yaw.sin_cos();
            let (s, k) = self.pitch.sin_cos();
            let basis = [vec2(c, -s * l), vec2(0., -k), vec2(l, s * c)];
            let (axes, signs) = match data.axis {
                b'y' => ([1, 0, 2], [1., 1., -1.]),
                b'z' => ([2, 1, 0], [-1., 1., 1.]),
                _ => ([0, 1, 2], [1., 1., 1.]),
            };
            for (i, col) in [
                Color32::from_rgb(219, 82, 82),
                Color32::from_rgb(17, 156, 126),
                Color32::from_rgb(62, 126, 224),
            ]
            .into_iter()
            .enumerate()
            {
                let v = basis[axes[i]] * signs[i];
                painter.line_segment([center, center + v * 20.], Stroke::new(1.5_f32, col));
                painter.text(
                    center + v * 28.,
                    Align2::CENTER_CENTER,
                    ["X", "Y", "Z"][i],
                    FontId::proportional(10.),
                    col,
                );
            }
        }
        let mut x = rect.left() + 12.;
        let y = rect.bottom() - 15.;
        if self.frame != 2 {
            for (i, name) in [(1, "入口"), (2, "出口"), (0, "壁面"), (4, "剖切面")] {
                if i == 4 && self.frame == 0 {
                    continue;
                }
                let [a, b, c] = COLORS[i];
                painter.circle_filled(pos2(x, y), 4., Color32::from_rgb(a, b, c));
                painter.text(
                    pos2(x + 9., y),
                    Align2::LEFT_CENTER,
                    name,
                    FontId::proportional(10.5),
                    pal.muted,
                );
                x += 54.;
            }
        }
        if !narrow || self.frame == 2 {
            painter.text(
                pos2(rect.right() - 11., y),
                Align2::RIGHT_CENTER,
                if self.frame == 2 {
                    "中截面 · 四面体相交剖面"
                } else {
                    "拖动旋转 · 双击复位"
                },
                FontId::proportional(11.),
                pal.muted,
            );
        }
    }
    fn reset(&mut self) {
        let (frame, lines) = (self.frame, self.lines);
        *self = Self::default();
        self.frame = frame;
        self.lines = lines;
    }
    fn scale(&mut self, x: f32) {
        self.zoom = (self.zoom * x).clamp(0.4, 4.);
        self.texture = None;
    }
    fn raster(&self, faces: &[Triangle], size: [usize; 2]) -> egui::ColorImage {
        let [w, h] = size;
        let mut img = egui::ColorImage::new(size, Color32::TRANSPARENT);
        let mut depth = vec![f32::NEG_INFINITY; w * h];
        let (l, c) = if self.frame == 2 {
            (0., 1.)
        } else {
            self.yaw.sin_cos()
        };
        let (s, k) = if self.frame == 2 {
            (0., 1.)
        } else {
            self.pitch.sin_cos()
        };
        let project = |p: &[i16]| {
            let (x, y, z) = (p[0] as f32, p[1] as f32, p[2] as f32);
            let d = -l * x + c * z;
            [c * x + l * z, s * d - k * y, k * d + s * y]
        };
        let mut min = [f32::MAX; 2];
        let mut max = [f32::MIN; 2];
        for tri in faces {
            for p in tri[1..].chunks_exact(3) {
                let a = project(p);
                for j in 0..2 {
                    min[j] = min[j].min(a[j]);
                    max[j] = max[j].max(a[j]);
                }
            }
        }
        let scale = self.zoom
            * (w as f32 * 0.87 / (max[0] - min[0]).max(1.))
                .min(h as f32 * 0.79 / (max[1] - min[1]).max(1.));
        let view = |p: &[i16]| {
            let [x, y, z] = project(p);
            [
                (x - 0.5 * (min[0] + max[0])) * scale + w as f32 * 0.5,
                (y - 0.5 * (min[1] + max[1])) * scale + h as f32 * 0.475,
                z * scale,
            ]
        };
        for tri in faces {
            let [x, y, z] = view(&tri[1..]);
            let [x1, y1, z1] = view(&tri[4..]);
            let [x2, y2, z2] = view(&tri[7..]);
            let (a, b, d) = (x1 - x, y1 - y, z1 - z);
            let (e, f, g) = (x2 - x, y2 - y, z2 - z);
            let area = a * f - b * e;
            if area.abs() < 1e-5 {
                continue;
            }
            let (nx, ny) = (b * g - d * f, d * e - a * g);
            let light = ((-0.28 * nx - 0.65 * ny + 0.71 * area) * area.signum()
                / (nx * nx + ny * ny + area * area).sqrt())
            .clamp(0., 1.);
            let base = COLORS[tri[0] as usize];
            let color = |t: f32| {
                let [r, g, b] = base.map(|v| (v as f32 * t).min(255.) as u8);
                Color32::from_rgb(r, g, b)
            };
            let tone = if self.frame == 2 {
                1.06
            } else {
                0.52 + 0.68 * light
            };
            let fill = color(tone);
            let line = color(0.68 * tone);
            let distances =
                [e.hypot(f), a.hypot(b), (a - e).hypot(b - f)].map(|q| 0.51 * q / area.abs());
            for iy in y.min(y1).min(y2).ceil() as usize..(y.max(y1).max(y2) as usize + 1).min(h) {
                for ix in x.min(x1).min(x2).ceil() as usize..(x.max(x1).max(x2) as usize + 1).min(w)
                {
                    let (dx, dy) = (ix as f32 - x, iy as f32 - y);
                    let u = (dx * f - dy * e) / area;
                    let v = (dy * a - dx * b) / area;
                    if u < 0. || v < 0. || u + v > 1. {
                        continue;
                    }
                    let offset = iy * w + ix;
                    let dz = z + u * d + v * g;
                    if dz > depth[offset] {
                        depth[offset] = dz;
                        img.pixels[offset] = if self.lines
                            && (u < distances[0] || v < distances[1] || 1. - u - v < distances[2])
                        {
                            line
                        } else {
                            fill
                        };
                    }
                }
            }
        }
        img
    }
}
#[test]
fn projection_is_depth_tested() {
    let mut cam = Camera::default();
    cam.frame = 2;
    let near = [1, -4, -4, 1, 4, -4, 1, 0, 4, 1];
    let mut far = near;
    far[0] = 2;
    far[3] = -1;
    far[6] = -1;
    far[9] = -1;
    let im = cam.raster(&[near, far], [64, 64]);
    assert!(im.pixels[32 * 64 + 32].g() > im.pixels[32 * 64 + 32].r());
}
