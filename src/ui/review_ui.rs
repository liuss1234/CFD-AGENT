use super::*;
use crate::review::{Book, Decision, Entry, State, LABELS};

#[derive(Default)]
pub(super) struct Panel {
    pub case: Option<PathBuf>,
    pub loading: bool,
    pub result: Option<Result<Book, String>>,
    pub files: bool,
    notes: std::collections::HashMap<String, String>,
    plane: usize,
}

fn projection(ui: &mut Ui, entry: &Entry, plane: &mut usize, pal: Palette) {
    let Some(points) = entry.metrics["preview_points"].as_array() else {
        return;
    };
    let xy: Vec<_> = points
        .iter()
        .take(900)
        .filter_map(|p| {
            let [x, y, z] = [p[0].as_f64()?, p[1].as_f64()?, p[2].as_f64()?];
            let (u, v) = match *plane {
                1 => (x, y),
                2 => (x, z),
                3 => (y, z),
                _ => ((x - y) * 0.8660254, z - (x + y) * 0.5),
            };
            (u.is_finite() && v.is_finite()).then_some((u, v))
        })
        .collect();
    if xy.is_empty() {
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.small(format!(
            "{}采样 · {} 点",
            if entry.index == 0 { "顶点" } else { "节点" },
            xy.len()
        ));
        for (i, s) in ["轴测", "XY", "XZ", "YZ"].iter().enumerate() {
            ui.selectable_value(plane, i, *s);
        }
    });
    let (rect, _) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 155.), egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 6., pal.input_bg);
    let (mut l, mut r, mut b, mut t) = (xy[0].0, xy[0].0, xy[0].1, xy[0].1);
    for &(x, y) in &xy {
        l = l.min(x);
        r = r.max(x);
        b = b.min(y);
        t = t.max(y);
    }
    let scale = ((rect.width() - 26.) as f64 / (r - l).max(1e-15)).min(129. / (t - b).max(1e-15));
    for (x, y) in xy {
        let pos = rect.center()
            + egui::vec2(
                ((x - l - (r - l) * 0.5) * scale) as f32,
                ((t - y - (t - b) * 0.5) * scale) as f32,
            );
        if pos.is_finite() {
            painter.circle_filled(pos, 1.8, pal.accent);
        }
    }
}

fn card(
    ui: &mut Ui,
    pal: Palette,
    e: &Entry,
    note: &mut String,
    plane: &mut usize,
) -> Option<Decision> {
    let mut decision = None;
    egui::Frame::NONE
        .fill(pal.card)
        .stroke(Stroke::new(1.0_f32, pal.stroke))
        .corner_radius(10)
        .inner_margin(14)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (state, color) = match e.state {
                State::Pending => ("回读通过 · 待审核", pal.warn),
                State::Approved => ("已批准复用", pal.ok),
                State::Rework => ("已退回", pal.err),
                State::Stale => ("已失效", pal.err),
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(LABELS[e.index])
                        .size(16.)
                        .strong()
                        .color(pal.text),
                );
                ui.label(RichText::new(state).size(12.).color(color));
            });
            for path in &e.outputs {
                ui.add(
                    egui::Label::new(RichText::new(path).size(12.).color(pal.muted))
                        .selectable(true)
                        .wrap(),
                );
            }
            ui.add_space(6.);
            ui.horizontal_wrapped(|ui| {
                for (key, name) in [
                    ("solids", "实体"),
                    ("faces", "面"),
                    ("closed", "闭合"),
                    ("dimension", "维度"),
                    ("nodes", "节点"),
                    ("cells", "单元"),
                    ("min_sicn", "最低 SICN"),
                    ("field_iteration", "末场迭代"),
                    ("residual_tolerance", "残差阈值"),
                ] {
                    let value = &e.metrics[key];
                    if value.is_null() {
                        continue;
                    }
                    let text = match (key, value.as_f64(), value.as_bool()) {
                        ("min_sicn", Some(x), _) => format!("{x:.4}"),
                        (_, _, Some(v)) => {
                            if v {
                                "是".into()
                            } else {
                                "否".into()
                            }
                        }
                        _ => value.to_string(),
                    };
                    ui.label(
                        RichText::new(format!("{name}  {text}"))
                            .color(pal.text)
                            .strong(),
                    );
                }
            });
            if let Some(bbox) = e.metrics["bbox"].as_array() {
                let v: Vec<_> = bbox
                    .iter()
                    .flat_map(|x| {
                        x.as_array()
                            .map(|a| a.as_slice())
                            .unwrap_or(std::slice::from_ref(x))
                    })
                    .filter_map(|x| x.as_f64())
                    .collect();
                if v.len() == 6 {
                    ui.small(format!(
                        "包围盒尺寸  {:.5} × {:.5} × {:.5}  {}",
                        v[3] - v[0],
                        v[4] - v[1],
                        v[5] - v[2],
                        e.metrics["units"].as_str().unwrap_or("模型单位")
                    ));
                }
            }
            projection(ui, e, plane, pal);
            ui.add_space(5.);
            if matches!(e.state, State::Pending | State::Approved) {
                ui.add(
                    TextEdit::singleline(note)
                        .char_limit(240)
                        .desired_width(f32::INFINITY)
                        .hint_text("审核意见，例如只加密叶尖区域"),
                );
                ui.horizontal_wrapped(|ui| {
                    if e.state == State::Pending && ui.button("批准复用").clicked() {
                        decision = Some(Decision {
                            id: e.id.clone(),
                            approve: true,
                            note: note.clone(),
                        });
                    }
                    if ui
                        .button("退回修改")
                        .on_hover_text(
                            "保留文件，撤销本环节与所有下游的完成标记。不会自动启动计算。",
                        )
                        .clicked()
                    {
                        decision = Some(Decision {
                            id: e.id.clone(),
                            approve: false,
                            note: note.clone(),
                        });
                    }
                    if ui.small_button("复制记录路径").clicked() {
                        ui.ctx().copy_text(e.id.clone());
                    }
                });
            } else if !e.note.is_empty() {
                ui.colored_label(pal.err, &e.note);
            }
        });
    decision
}

impl App {
    pub(super) fn audit_ui(&mut self, ui: &mut Ui, case: PathBuf) {
        if self.busy {
            ui.label("任务进行中，结束后可审核。");
            return;
        }
        let panel = &mut self.audit;
        let mut request = panel.case.as_ref() != Some(&case);
        let mut decision = None;
        let mut draft = None;
        let pal = self.pal;
        if !request && !panel.loading {
            match panel.result.as_ref() {
                Some(Ok(book)) if !book.entries.is_empty() => {
                    ui.small("批准后可按需复用。请另行核对脚本引用的外部数据。退回将重置本阶段和下游，保留文件。");
                    ScrollArea::vertical()
                        .id_salt("engineering-review")
                        .show(ui, |ui| {
                            for e in &book.entries {
                                ui.add_space(8.);
                                let note = panel
                                    .notes
                                    .entry(e.id.clone())
                                    .or_insert_with(|| e.note.clone());
                                ui.push_id(&e.id, |ui| {
                                    if let Some(d) = card(ui, pal, e, note, &mut panel.plane) {
                                        decision = Some(d);
                                        request = true;
                                    }
                                    if e.state == State::Rework
                                        && ui.button("把修改意见带回对话").clicked()
                                    {
                                        draft = Some(format!(
                                            "请保留仍有效的上游成果，只修改{}。审核意见：{}",
                                            LABELS[e.index], e.note
                                        ));
                                    }
                                });
                            }
                        });
                }
                Some(Err(err)) => {
                    ui.colored_label(pal.err, err);
                }
                _ => {
                    ui.label("暂无可审核成果。使用此版本完成建模、划网格或末场校验后刷新。旧案例仍可查看结果文件。");
                }
            }
        }
        if let Some(text) = draft {
            if !self.input.is_empty() {
                self.input.push('\n');
            }
            self.input.push_str(&text);
            self.view = View::Chat;
            self.focus_input = true;
        }
        if request {
            panel.case = Some(case.clone());
            panel.loading = self
                .cmd_tx
                .send(AgentCmd::Review { case, decision })
                .is_ok();
            if !panel.loading {
                panel.result = Some(Err("审核线程未连接".into()));
            }
        }
        if panel.loading {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("正在核对文件与校验证据…");
            });
        }
    }
}
