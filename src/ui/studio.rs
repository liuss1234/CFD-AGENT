//! 原生工作台只投影规划器和验收器的事实，不在 UI 合成工程结论。
use super::{
    flow_panel::Panel,
    workbench::{matrix, number, panel},
    Palette,
};
use crate::harness::{on, Role};
use eframe::egui::{self, pos2, vec2, Align2, FontId, RichText, ScrollArea, Sense, Stroke, Ui};
use serde_json::Value;
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

pub(super) fn solver(v: &Value) -> &'static str {
    match v.as_str() {
        Some("qflux") => "QFlux",
        Some("star") => "STAR-CCM+",
        _ => "待识别",
    }
}
pub(super) fn name(s: &str) -> String {
    let path = Path::new(s);
    let last = path
        .file_name()
        .and_then(|x| x.to_str())
        .unwrap_or("仿真任务");
    if matches!(last, "job" | "verified" | "mission") {
        path.parent()
            .and_then(Path::file_name)
            .and_then(|x| x.to_str())
            .unwrap_or(last)
    } else {
        last
    }
    .to_owned()
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("—")
}
fn brief(v: &Value) -> String {
    text(v).chars().take(12).collect()
}
fn pct(v: &Value) -> String {
    v.as_f64()
        .map(|a| format!("{:.3}%", a * 100.))
        .unwrap_or_else(|| "—".into())
}
fn issue(v: &Value) -> &str {
    match v.as_str() {
        Some("narrow_gap") => "窄缝分辨率不足",
        Some("volume_mismatch") => "离散体积偏差",
        Some("execution_incomplete") => "执行未完成",
        Some("survey") => "几何勘查",
        Some("baseline") => "基础网格",
        Some("remesh") => "重新划分",
        Some("check_mesh") => "检查网格",
        Some(s) => s,
        None => "基线",
    }
}
pub(super) fn action(v: &Value) -> &str {
    match v.as_str() {
        Some("baseline") => "基础网格",
        Some("local_refine") => "局部加密",
        Some("curve_refine") => "缩短曲面弦长",
        Some("global_refine") => "全域加密",
        Some(s) => s,
        None => "未记录修复动作",
    }
}
fn reason(v: &Value) -> &str {
    match v.as_str() {
        Some("eligible") => "可用",
        Some("not_installed") => "未安装",
        Some("requires_2510") => "版本不符",
        Some("explicit_other") => "需求指定其他软件",
        Some("unsupported_patches") => "边界类型不支持",
        Some("no_field_extrema") => "不支持场极值回读",
        Some(s) => s,
        None => "未评估",
    }
}
fn heading(ui: &mut Ui, p: Palette, label: &str) {
    ui.label(RichText::new(label).size(14.).strong().color(p.text));
    ui.add_space(4.);
}
pub(super) fn tabs(ui: &mut Ui, p: Palette, current: usize) -> Option<usize> {
    let short = ui.available_width() < 475.;
    let mut chosen = None;
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 39.), Sense::hover());
    ui.painter().hline(
        rect.x_range(),
        rect.bottom(),
        Stroke::new(1.0_f32, p.stroke),
    );
    let spacing = (rect.width() / 5.).min(120.);
    for (i, label) in ["概览", "几何与网格", "工况设置", "求解监控", "结果与报告"]
        .iter()
        .enumerate()
    {
        let area = egui::Rect::from_min_size(
            rect.min + vec2(spacing * i as f32, 0.),
            vec2(spacing, rect.height()),
        );
        let response = ui
            .interact(area, ui.id().with(("project-page", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(*label);
        on(&format!("h:studio.tab.{i}"), Role::Radio, &response, label);
        if response.clicked() {
            chosen = Some(i);
        }
        let s = if short {
            ["概览", "网格", "工况", "监控", "报告"][i]
        } else {
            *label
        };
        let fg = if current == i || response.hovered() {
            p.accent
        } else {
            p.muted
        };
        let r = ui.painter().text(
            area.center(),
            Align2::CENTER_CENTER,
            s,
            FontId::proportional(13.5),
            fg,
        );
        if current == i {
            ui.painter().hline(
                r.expand(6.).x_range(),
                area.bottom() - 1.,
                Stroke::new(2.5_f32, p.accent),
            );
        }
    }
    chosen
}
fn row(
    ui: &mut Ui,
    p: Palette,
    i: usize,
    title: &str,
    detail: String,
    link: (&str, usize),
    page: &mut usize,
) {
    let top = ui.cursor().top();
    let x = ui.cursor().left() + 9.;
    ui.horizontal_top(|ui| {
        ui.add_space(25.);
        ui.vertical(|ui| {
            let r = ui.label(RichText::new(title).size(13.5).strong().color(p.text));
            on(&format!("h:studio.decision.{i}"), Role::Label, &r, &detail);
            ui.label(RichText::new(detail).size(12.5).color(p.muted));
            if ui
                .link(
                    RichText::new(format!("{}  ›", link.0))
                        .color(p.accent)
                        .size(12.),
                )
                .clicked()
            {
                *page = link.1;
            }
            ui.add_space(8.);
        });
    });
    let c = pos2(x, top + 9.);
    let painter = ui.painter();
    painter.vline(
        x,
        top + 16.0..=ui.cursor().top(),
        Stroke::new(1.0_f32, p.stroke),
    );
    painter.circle_filled(c, 9., p.accent_soft);
    painter.text(
        c,
        Align2::CENTER_CENTER,
        i.to_string(),
        FontId::proportional(11.),
        p.accent,
    );
}
fn selection(v: &Value) -> String {
    let a = &v["plan"]["adaptive"];
    let by = match a["selected_by"].as_str() {
        Some("model") => "模型选择",
        Some("capability") => "能力筛选",
        _ => "方案指定",
    };
    let mut s = format!("{by} {}", solver(&v["solver"]));
    if a["assessments"].is_object() {
        let r = &a["assessments"];
        s.push_str(&format!(
            "。QFlux：{}；STAR：{}。",
            reason(&r["qflux"]),
            reason(&r["star"])
        ));
    }
    s
}
fn remedy(p: &Value) -> String {
    let r = &p["remedy"];
    let why = issue(&r["issue"]);
    let how = action(&r["action"]);
    match r["source"].as_str() {
        Some("cross_project") => format!(
            "{why}，复用 {} 方案 {} 的{how}（{} 分）。仅沿用网格动作，不继承工况或结果。",
            solver(&r["from_solver"]),
            brief(&r["from_plan"]),
            r["score"]
        ),
        Some("model") => format!("{why}，模型选择{how}。"),
        _ if r["action"].is_string() => format!("{why}：{how}。"),
        _ => "未记录额外网格修复。".into(),
    }
}
pub(super) fn focus(t: &Value) -> &str {
    match t["focus"].as_str() {
        Some("pressure_drop") => "静压差",
        Some("balance") => "质量守恒",
        Some("field_range") => "流场范围",
        Some(s) => s,
        None => "原生回读",
    }
}

fn conditions(t: &Value) -> [String; 3] {
    if t["domain"] == "native" {
        return std::array::from_fn(|_| "沿用原工程".to_owned());
    }
    [
        number(&t["steps"], " 步"),
        number(&t["speed"], " m/s"),
        text(&t["direction"]).to_ascii_uppercase(),
    ]
}

fn budget(t: &Value) -> String {
    let priority = focus(t);
    if t["domain"] == "native" {
        return format!("优先检查{priority}。工况与步数沿用原工程。");
    }
    let [steps, speed, direction] = conditions(t);
    format!("优先检查{priority}，计划 {steps}。入口 {speed}，方向 {direction}。")
}

pub(super) fn advisor(ui: &mut Ui, pal: Palette, v: &Value, page: &mut usize, running: bool) {
    let p = &v["plan"];
    let t = &p["intent"];
    let m = &p["mesh"];
    ui.set_width(ui.available_width());
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(pal.accent, "需求解析");
        ui.weak(text(&p["model"]["model"]));
    });
    egui::Frame::NONE
        .corner_radius(8)
        .inner_margin(9)
        .fill(pal.panel)
        .show(ui, |ui| {
            ui.label(
                RichText::new(text(&p["request"]))
                    .size(12.5)
                    .color(pal.text),
            );
        });
    ui.add_space(6.);
    ui.separator();
    ui.add_space(6.);
    row(
        ui,
        pal,
        1,
        "确定任务与预算",
        budget(t),
        ("查看工况", 2),
        page,
    );
    row(
        ui,
        pal,
        2,
        "选择求解器",
        selection(v),
        ("能力依据", 2),
        page,
    );
    if m["cells"].is_number() {
        let gap = if p["facts"]["clearance_mm"].is_number() {
            format!("实测间隙 {}。", number(&p["facts"]["clearance_mm"], " mm"))
        } else {
            String::new()
        };
        row(
            ui,
            pal,
            3,
            if p["remedy"]["action"].is_string() {
                "诊断与修复网格"
            } else {
                "检查网格"
            },
            format!(
                "{gap}{}复查 {} 单元，最小 SICN {}。",
                remedy(p),
                m["cells"],
                number(&m["min_sicn"], "")
            ),
            ("查看网格", 1),
            page,
        );
    } else {
        row(
            ui,
            pal,
            3,
            "检查输入来源",
            format!("原生工程副本，输入指纹 {}。", brief(&p["input_sha256"])),
            ("查看输入", 2),
            page,
        );
    }
    if v["workflow_state"] == "completed" {
        row(
            ui,
            pal,
            4,
            "核验计算回执",
            format!(
                "末步 {}，最大残差 {}。{}",
                number(&v["iteration"], ""),
                number(&v["max_residual"], ""),
                if v["native_precheck_warning"] == true {
                    "原生预检有提示，需复查。"
                } else {
                    ""
                }
            ),
            ("查看监控", 3),
            page,
        );
        let d = &v["diagnosis"];
        let source = if d["triage"]["source"] == "model" {
            "模型排序"
        } else {
            "记录顺序"
        };
        row(
            ui,
            pal,
            5,
            "复核与交付",
            format!(
                "{source} · {}",
                d["findings"][0]["finding"]
                    .as_str()
                    .or(v["next"].as_str())
                    .unwrap_or("查看核验记录。")
            ),
            ("查看结果与报告", 4),
            page,
        );
    } else if !running {
        ui.colored_label(
            pal.warn,
            if v["workflow_state"] == "ready" {
                "计划已生成，等待确认。未提交求解。"
            } else {
                "尚未取得完整回执，请先核验。"
            },
        );
    }
    ui.weak(format!("计划指纹  {}", brief(&v["plan_sha256"])))
        .on_hover_text(text(&v["plan_sha256"]));
}
fn kpis(ui: &mut Ui, pal: Palette, v: &Value) {
    let metrics = &v["analysis"]["metrics"];
    let m = &v["plan"]["mesh"];
    let count = v["cells"]
        .as_u64()
        .or(m["cells"].as_u64())
        .map(|n| grouped(n))
        .unwrap_or_else(|| "—".into());
    let values = [
        ("网格单元", count),
        (
            "迭代步 / 计划",
            if v["iteration"].is_number() && v["plan"]["kind"] == "step" {
                format!("{} / {}", v["iteration"], v["plan"]["intent"]["steps"])
            } else {
                number(&v["iteration"], "")
            },
        ),
        (
            "静压差 · Pa",
            number(&metrics["pressure_drop"]["delta_pa"], ""),
        ),
        ("质量不平衡", pct(&metrics["balance"]["relative_error"])),
    ];
    let cols = if ui.available_width() < 465. { 2 } else { 4 };
    for group in values.chunks(cols) {
        ui.columns(cols, |columns| {
            for (col, (key, val)) in columns.iter_mut().zip(group) {
                egui::Frame::NONE
                    .fill(pal.card)
                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                    .corner_radius(8)
                    .inner_margin(9)
                    .show(col, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(*key).size(11.5).color(pal.muted));
                        ui.add(
                            egui::Label::new(RichText::new(val).size(16.).strong().color(pal.text))
                                .truncate(),
                        )
                        .on_hover_text(val);
                    });
            }
        });
    }
}
fn caveat(ui: &mut Ui, pal: Palette, v: &Value) {
    if v["workflow_state"] != "completed" {
        return;
    }
    if v["convergence_verified"] == true
        && v["native_precheck_warning"] != true
        && v["analysis"]["metrics"]["balance"]["review_required"] != true
    {
        return;
    }
    let mut labels = Vec::new();
    if v["native_precheck_warning"] == true {
        labels.push("原生预检有警告");
    }
    if v["analysis"]["metrics"]["balance"]["review_required"] == true {
        labels.push("质量不平衡待查");
    }
    if v["convergence_verified"] != true {
        labels.push("完成指定步数不代表收敛，仍需检查稳定性");
    }
    egui::Frame::NONE
        .fill(pal.warn.gamma_multiply(0.09))
        .corner_radius(6)
        .inner_margin(9)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let message = labels.join("  ·  ");
            let r = ui.colored_label(pal.warn, &message);
            on("h:studio.warning", Role::Label, &r, &message);
        });
}

fn residuals(ui: &mut Ui, pal: Palette, f: &Panel) {
    let data = &f.preview.samples;
    let Some(last) = data.last() else {
        ui.weak(if f.preview.plot_note.is_empty() {
            "尚无可核验的监控数据"
        } else {
            &f.preview.plot_note
        });
        return;
    };
    let names = ["连续性", "X 动量", "Y 动量", "Z 动量"];
    let colors = [pal.accent, pal.ok, pal.warn, pal.cat_solve];
    let msg = if data.len() == 1 {
        "仅有末步记录，不绘制趋势线".into()
    } else {
        format!("{} 个实测点 · 对数坐标 · 零值不连线", data.len())
    };
    let r = ui.colored_label(pal.muted, &msg);
    on("h:studio.samples", Role::Label, &r, &msg);
    let (mut lo, mut hi) = (f64::INFINITY, f64::NEG_INFINITY);
    for v in data.iter().flat_map(|s| s[1..].iter()).filter(|v| **v > 0.) {
        let a = v.log10();
        lo = lo.min(a.floor());
        hi = hi.max(a.ceil());
    }
    if data.len() >= 2 && lo.is_finite() && last[0] > data[0][0] {
        if hi <= lo {
            hi = lo + 1.;
        }
        let (bounds, _) = ui.allocate_exact_size(vec2(ui.available_width(), 230.), Sense::hover());
        let chart =
            egui::Rect::from_min_max(bounds.min + vec2(54., 12.), bounds.max - vec2(16., 24.));
        let p = ui.painter_at(bounds);
        let x = |it: f64| {
            chart.left() + chart.width() * ((it - data[0][0]) / (last[0] - data[0][0])) as f32
        };
        let y = |a: f64| chart.top() + chart.height() * ((hi - a) / (hi - lo)) as f32;
        for k in 0..=4 {
            let a = lo + (hi - lo) * k as f64 / 4.;
            let y = y(a);
            p.hline(chart.x_range(), y, Stroke::new(1.0_f32, pal.stroke));
            p.text(
                pos2(chart.left() - 7., y),
                Align2::RIGHT_CENTER,
                format!("{:.1e}", 10f64.powf(a)),
                FontId::monospace(10.),
                pal.muted,
            );
            let s = &data[k * (data.len() - 1) / 4];
            p.text(
                pos2(x(s[0]), chart.bottom() + 12.),
                Align2::CENTER_CENTER,
                format!("{:.0}", s[0]),
                FontId::monospace(11.),
                pal.muted,
            );
        }
        for (i, c) in colors.iter().enumerate() {
            let mut previous = None;
            for sample in data {
                let n = sample[i + 1];
                if n <= 0. {
                    previous = None;
                    continue;
                }
                let pt = pos2(x(sample[0]), y(n.log10()));
                if let Some(prev) = previous {
                    p.line_segment([prev, pt], Stroke::new(1.7_f32, *c));
                }
                p.circle_filled(pt, 1.75, *c);
                previous = Some(pt);
            }
        }
    }
    ui.horizontal_wrapped(|ui| {
        for i in 0..4 {
            ui.colored_label(colors[i], format!("{}  {:.3e}", names[i], last[i + 1]));
            ui.add_space(6.);
        }
    });
}
fn diagnostics(ui: &mut Ui, pal: Palette, v: &Value) {
    heading(ui, pal, "检查与诊断");
    if let Some(findings) = v["diagnosis"]["findings"].as_array() {
        for f in findings {
            ui.horizontal_wrapped(|ui| {
                let code = text(&f["check"]);
                let label = match code {
                    "flux_signs" => "流向与守恒",
                    "vendor_evidence" => "原生预检",
                    "inlet_reference" => "入口复核",
                    "stop_reason" => "终止原因",
                    "pressure_drop" => "压差复核",
                    "field_range" => "场值范围",
                    s => s,
                };
                ui.colored_label(pal.accent, label).on_hover_text(code);
                ui.label(text(&f["finding"]));
            });
            ui.add_space(4.);
        }
    }
    if let Some(s) = v["next"].as_str() {
        ui.colored_label(pal.muted, s);
    }
}
pub(super) fn project(
    ui: &mut Ui,
    pal: Palette,
    f: &mut Panel,
    page: &mut usize,
    h: f32,
    inline: bool,
) {
    let v = &f.plan;
    let p = &v["plan"];
    let m = &p["mesh"];
    let t = &p["intent"];
    let metrics = &v["analysis"]["metrics"];
    let cols = if ui.available_width() > 520. { 3 } else { 2 };
    let tab = *page;
    if tab == 0 || tab == 1 {
        panel(ui, pal, |ui| {
            if !f.preview.frames[0].is_empty() {
                let height = if tab == 0 {
                    (h * 0.50).clamp(207., 510.)
                } else {
                    (h * 0.62).clamp(250., 620.)
                };
                f.camera.draw(ui, pal, &f.preview, height);
            } else {
                heading(
                    ui,
                    pal,
                    if m.is_object() {
                        "网格预览"
                    } else {
                        "原生工程"
                    },
                );
                ui.colored_label(
                    pal.muted,
                    if f.preview.mesh_note.is_empty() {
                        "没有经核验的 CGNS 网格，不替代显示其他工程。"
                    } else {
                        &f.preview.mesh_note
                    },
                );
            }
        });
        ui.add_space(8.);
    }
    if tab == 0 || tab == 4 {
        kpis(ui, pal, v);
        ui.add_space(7.);
    }
    if matches!(tab, 0 | 3 | 4) {
        caveat(ui, pal, v);
        ui.add_space(7.);
    }
    match tab {
        0 => {
            panel(ui, pal, |ui| {
                if f.busy() {
                    heading(ui, pal, "本次计划");
                    ui.label(budget(t));
                    ui.weak("计算进度以当前执行阶段为准，末场与报告将在核验后显示。");
                    return;
                }
                heading(ui, pal, "任务进展");
                let done = v["workflow_state"] == "completed";
                let flags = [
                    ("需求", p["intent"].is_object()),
                    ("选型", p["solver"].is_string()),
                    ("授权", v["authorization_sha256"].is_string()),
                    ("末场", v["field_verified"] == true),
                    ("报告", done && v["report"].is_string()),
                ];
                ui.horizontal_wrapped(|ui| {
                    for (i, (label, ok)) in flags.iter().enumerate() {
                        if i != 0 {
                            ui.colored_label(pal.muted, "›");
                        }
                        ui.colored_label(
                            if *ok { pal.ok } else { pal.muted },
                            format!("{} {label}", if *ok { "●" } else { "○" }),
                        );
                    }
                });
                if let Some(s) = v["next"].as_str() {
                    ui.colored_label(pal.muted, s);
                }
            });
            if inline {
                ui.add_space(8.);
                panel(ui, pal, |ui| {
                    heading(ui, pal, "Agent 决策记录");
                    advisor(ui, pal, v, page, f.busy());
                });
            }
        }
        1 => panel(ui, pal, |ui| {
            heading(ui, pal, "网格核验");
            if m.is_object() {
                matrix(
                    ui,
                    pal,
                    &[
                        ("单元数", m["cells"].to_string()),
                        ("节点数", m["nodes"].to_string()),
                        ("最小 SICN", number(&m["min_sicn"], "")),
                        ("全局尺寸", number(&m["global_mm"], " mm")),
                        (
                            "局部特征边长中位数",
                            number(&m["feature_median_edge_mm"], " mm"),
                        ),
                        ("相对体积偏差", pct(&m["volume_relative_error"])),
                    ],
                    cols,
                );
                ui.separator();
                ui.label(remedy(p));
                if let Some(actions) = p["adaptive"]["mesh_trace"].as_array() {
                    ui.colored_label(
                        pal.muted,
                        actions.iter().map(issue).collect::<Vec<_>>().join("  →  "),
                    );
                }
            } else {
                ui.weak("原生工程的网格由源文件提供，没有独立网格质量记录。");
            }
        }),
        2 => {
            panel(ui, pal, |ui| {
                heading(ui, pal, "计算需求");
                let [steps, speed, direction] = conditions(t);
                ui.label(text(&p["request"]));
                ui.add_space(8.);
                matrix(
                    ui,
                    pal,
                    &[
                        ("求解器", solver(&v["solver"]).to_owned()),
                        ("迭代预算", steps),
                        ("输入类型", text(&p["kind"]).to_uppercase()),
                        ("速度", speed),
                        ("方向", direction),
                        (
                            "流域",
                            match t["domain"].as_str() {
                                Some("internal") => "内流",
                                Some("external") => "外流",
                                Some("planar") => "内流 · Z 两端对称",
                                _ => "原生设置",
                            }
                            .to_owned(),
                        ),
                    ],
                    cols,
                );
                ui.label(selection(v));
                ui.add_space(6.);
                ui.colored_label(
                    pal.muted,
                    "只读方案。改变输入或工况需要新建任务并重新确认。",
                );
            });
            ui.add_space(9.);
            panel(ui, pal, |ui| {
                heading(ui, pal, "来源与复核");
                for (k, val) in [
                    ("模型", &p["model"]["model"]),
                    ("工程目录", &p["root"]),
                    ("输入指纹", &p["input_sha256"]),
                    ("计划指纹", &v["plan_sha256"]),
                    ("授权指纹", &v["authorization_sha256"]),
                ] {
                    ui.colored_label(pal.muted, k);
                    ui.add(egui::Label::new(text(val)).wrap().selectable(true));
                }
            });
        }
        3 if f.busy() => panel(ui, pal, |ui| {
            heading(ui, pal, "求解监控");
            ui.label("尚未收到本次计算的归档监测数据。核验后显示实际采样点。");
            ui.weak(budget(t));
        }),
        3 => {
            panel(ui, pal, |ui| {
                heading(ui, pal, "残差监控");
                residuals(ui, pal, f);
            });
            ui.add_space(8.);
            panel(ui, pal, |ui| {
                heading(ui, pal, "末步检查");
                matrix(
                    ui,
                    pal,
                    &[
                        ("末步迭代", number(&v["iteration"], "")),
                        ("最大残差", number(&v["max_residual"], "")),
                        ("质量不平衡", pct(&metrics["balance"]["relative_error"])),
                    ],
                    cols,
                );
                diagnostics(ui, pal, v);
            });
        }
        _ => {
            if f.complete() {
                panel(ui, pal, |ui| {
                    heading(ui, pal, "末场回读");
                    let b = &metrics["balance"];
                    let d = &metrics["pressure_drop"];
                    let u = &metrics["field_range"]["U.mag"];
                    matrix(
                        ui,
                        pal,
                        &[
                            ("入口静压", number(&d["inlet_pa"], " Pa")),
                            ("出口静压", number(&d["outlet_pa"], " Pa")),
                            ("最大速度", number(&u[1], " m/s")),
                            ("流入质量流量", number(&b["inlet_kg_s"], " kg/s")),
                            ("流出质量流量", number(&b["outlet_kg_s"], " kg/s")),
                            ("最小速度", number(&u[0], " m/s")),
                        ],
                        cols,
                    );
                    ui.weak("— 表示该任务没有对应的已核验数值。");
                });
                ui.add_space(8.);
                panel(ui, pal, |ui| {
                    diagnostics(ui, pal, v);
                    ui.separator();
                    ui.label(text(&p["root"]));
                });
            } else {
                ui.colored_label(pal.muted, "等待完整的求解、独立重开与报告核验回执。");
            }
        }
    }
}

// 经验是本机索引指针；进入项目时仍须重新核验，不能把列表缓存当作提交依据。
#[derive(Default)]
pub(super) struct Catalogue {
    rows: Vec<Value>,
    rejected: u64,
    selection: usize,
    search: String,
    error: Option<String>,
    started: bool,
    again: bool,
    rx: Option<Receiver<anyhow::Result<Value>>>,
}
fn candidate(v: &Value) -> bool {
    v["outcome"] == "verified"
        && v["scope"] == "mesh_only"
        && v["score"].as_i64().is_some_and(|s| s >= 70)
        && matches!(
            (v["issue"].as_str(), v["action"].as_str()),
            (Some("narrow_gap"), Some("local_refine" | "global_refine"))
                | (Some("volume_mismatch"), Some("curve_refine"))
        )
}
impl Catalogue {
    pub(super) fn refresh(&mut self) {
        if self.rx.is_some() {
            self.again = true;
        } else {
            self.started = false;
        }
        self.rows.clear();
        self.error = None;
        self.rejected = 0;
    }
    pub(super) fn poll(&mut self, ui: &Ui) {
        if !self.started {
            self.started = true;
            if std::env::var_os("QAGENT_EXPERIENCE_DIR").is_none() {
                self.error = Some("未配置本机经验目录。仍可从工作台打开工程文件夹。".into());
                return;
            }
            let (tx, rx) = mpsc::channel();
            self.rx = Some(rx);
            std::thread::spawn(move || {
                let mut out = crate::flow::mission::inventory(None);
                if let Ok(data) = &mut out {
                    if let Some(entries) = data["entries"].as_array_mut() {
                        entries.sort_by_cached_key(|v| {
                            std::cmp::Reverse(
                                std::fs::metadata(text(&v["root"]))
                                    .and_then(|m| m.modified())
                                    .ok(),
                            )
                        });
                    }
                }
                let _ = tx.send(out);
            });
        }
        let Some(rx) = &self.rx else {
            return;
        };
        ui.ctx().request_repaint_after(Duration::from_millis(180));
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Ok(Ok(mut data)) => {
                self.rejected = data["rejected"].as_u64().unwrap_or(0);
                self.rows = data["entries"]
                    .as_array_mut()
                    .map(std::mem::take)
                    .unwrap_or_default();
            }
            Ok(Err(e)) => self.error = Some(e.to_string()),
            Err(_) => self.error = Some("索引核验中断，请刷新".into()),
        }
        self.rx = None;
        if std::mem::take(&mut self.again) {
            self.refresh();
        }
    }
    pub(super) fn recent(
        &self,
        ui: &mut Ui,
        pal: Palette,
        v: &Value,
        enabled: bool,
    ) -> Option<String> {
        let mut selected = None;
        for item in self
            .rows
            .iter()
            .filter(|x| x["outcome"] == "verified")
            .take(4)
        {
            let s = text(&item["root"]);
            let current = v["plan"]["root"] == s;
            let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 47.), Sense::click());
            let paint = ui.painter_at(rect);
            if current || r.hovered() {
                paint.rect_filled(rect, 7., pal.card);
                paint.rect_stroke(
                    rect,
                    7.,
                    Stroke::new(1.0_f32, pal.stroke),
                    egui::StrokeKind::Inside,
                );
            }
            let c = pos2(rect.left() + 17., rect.center().y);
            let fg = if current { pal.accent } else { pal.muted };
            for path in [
                vec![
                    (-7., -4.),
                    (0., -8.),
                    (7., -4.),
                    (7., 4.),
                    (0., 8.),
                    (-7., 4.),
                    (-7., -4.),
                    (0., 0.),
                    (7., -4.),
                ],
                vec![(0., 0.), (0., 8.)],
            ] {
                paint.add(egui::Shape::line(
                    path.into_iter().map(|(x, y)| c + vec2(x, y)).collect(),
                    Stroke::new(1.1_f32, fg),
                ));
            }
            paint.text(
                pos2(rect.left() + 33., c.y - 9.),
                Align2::LEFT_CENTER,
                name(s),
                FontId::proportional(13.),
                if current { pal.accent } else { pal.text },
            );
            paint.text(
                pos2(rect.left() + 33., c.y + 9.),
                Align2::LEFT_CENTER,
                format!("{} · 已核验", solver(&item["solver"])),
                FontId::proportional(10.5),
                pal.muted,
            );
            if r.on_hover_text(s)
                .on_hover_cursor(if enabled {
                    egui::CursorIcon::PointingHand
                } else {
                    egui::CursorIcon::Default
                })
                .clicked()
                && enabled
            {
                selected = Some(s.to_owned());
            }
            ui.add_space(7.);
        }
        selected
    }
    pub(super) fn list(
        &mut self,
        ui: &mut Ui,
        pal: Palette,
        library: bool,
        enabled: bool,
    ) -> Option<String> {
        ui.horizontal_wrapped(|ui| {
            if library {
                ui.heading("经验库");
            }
            ui.weak(format!(
                "已核对 {} 条   ·   排除 {} 条失效记录",
                self.rows.len(),
                self.rejected
            ));
            if ui.button("重新核对").clicked() {
                self.refresh();
            }
            if self.rx.is_some() {
                ui.spinner();
            }
        });
        if library {
            ui.colored_label(pal.muted,"只复用网格动作。候选须达到 70 分；执行前还要检查问题类型、输入指纹、项目目录和预算。");
        }
        if let Some(msg) = &self.error {
            ui.colored_label(pal.warn, msg);
            return None;
        }
        ui.add_space(6.);
        ui.horizontal_wrapped(|ui| {
            if library {
                for (i, k) in ["全部", "可复用候选", "仅记录", "中断与拦截"]
                    .iter()
                    .enumerate()
                {
                    let r = ui.selectable_label(self.selection == i, *k);
                    on(&format!("h:studio.filter.{i}"), Role::Radio, &r, k);
                    if r.clicked() {
                        self.selection = i;
                    }
                }
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("按项目、求解器或问题查找")
                    .desired_width(198.),
            );
        });
        ui.add_space(8.);
        let q = self.search.trim().to_lowercase();
        let mut open = None;
        ScrollArea::vertical()
            .id_salt(("evidence-list", library, self.selection, &q))
            .show(ui, |ui| {
                let mut count = 0;
                for v in &self.rows {
                    let ok = v["outcome"] == "verified";
                    let reuse = candidate(v);
                    if library
                        && match self.selection {
                            1 => !reuse,
                            2 => !ok || reuse,
                            3 => ok,
                            _ => false,
                        }
                    {
                        continue;
                    }
                    let path = text(&v["root"]);
                    let display = name(path);
                    let engine = solver(&v["solver"]);
                    let problem = issue(&v["issue"]);
                    if !format!("{display} {engine} {problem} {}", text(&v["issue"]))
                        .to_lowercase()
                        .contains(&q)
                    {
                        continue;
                    }
                    panel(ui, pal, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&display).strong().color(pal.text));
                            ui.colored_label(pal.accent, engine);
                            ui.colored_label(
                                if ok { pal.ok } else { pal.warn },
                                if reuse {
                                    "候选"
                                } else if ok {
                                    "已核验"
                                } else if v["outcome"] == "blocked" {
                                    "已拦截"
                                } else {
                                    "待核实"
                                },
                            );
                            let r = ui.add_enabled(enabled, egui::Button::new("打开核验"));
                            on(
                                &format!("h:studio.record.{count}"),
                                Role::Button,
                                &r,
                                &display,
                            );
                            if r.clicked() {
                                open = Some(path.to_owned());
                            }
                        });
                        if library {
                            ui.label(format!(
                                "{problem}  ·  {}  ·  {} 分",
                                action(&v["action"]),
                                v["score"]
                            ));
                        }
                        ui.add(egui::Label::new(RichText::new(path).color(pal.muted)).truncate())
                            .on_hover_text(path);
                    });
                    count += 1;
                    ui.add_space(7.);
                }
                if count == 0 && self.rx.is_none() {
                    ui.weak("没有匹配的本机记录。");
                }
            });
        open
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn local_reuse_needs_score_scope_and_supported_pair() {
        let v = json!({"scope":"mesh_only","outcome":"verified","action":"local_refine","issue":"narrow_gap","score":70});
        assert!(candidate(&v));
        for (key, bad) in [
            ("scope", json!("solver")),
            ("outcome", json!("blocked")),
            ("score", json!(69)),
            ("issue", json!("volume_mismatch")),
            ("action", Value::Null),
        ] {
            let mut b = v.clone();
            b[key] = bad;
            assert!(!candidate(&b));
        }
    }
    #[test]
    fn decision_text_carries_actual_source() {
        let p = json!({"remedy":{"source":"cross_project","from_solver":"star","from_plan":"abcde","action":"curve_refine","issue":"volume_mismatch","score":87}});
        let s = remedy(&p);
        for key in ["abcde", "87", "STAR-CCM+", "缩短曲面弦长"] {
            assert!(s.contains(key));
        }
        assert!(!remedy(&Value::Null).contains("复用"));
    }
    #[test]
    fn native_settings_do_not_display_sentinel_inputs() {
        let t =
            json!({"domain":"native","steps":0,"speed":0,"direction":"keep","focus":"field_range"});
        assert!(conditions(&t).iter().all(|s| s == "沿用原工程"));
        assert_eq!(budget(&t), "优先检查流场范围。工况与步数沿用原工程。");
    }

    #[test]
    fn missing_values_not_rendered_as_success() {
        assert_eq!(pct(&Value::Null), "—");
        assert_eq!(pct(&json!(0.001)), "0.100%");
        assert_eq!(name("A/verified"), "A");
        assert_eq!(name("source/duct"), "duct");
    }
}

fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}
// 主标题只取需求里已有的短语，不生成项目属性或修改档案名。
pub(super) fn project_title(path: &str, demand: &Value) -> String {
    let key = name(path);
    let mut s = text(demand).trim_start_matches(['请', '帮', '我', '先']);
    for cmd in ["计算", "求解", "跑", "模拟"] {
        if let Some(rest) = s.strip_prefix(cmd) {
            s = rest;
            break;
        }
    }
    let title = s
        .split(['，', '。', '、', ',', '的', '；', '\n'])
        .next()
        .unwrap_or("")
        .trim_end_matches("内流")
        .trim();
    if (2..=12).contains(&title.chars().count()) && title != key {
        format!("{title}  ·  {key}")
    } else {
        key
    }
}
pub(super) fn live(ui: &mut Ui, p: Palette, f: &Panel, page: &mut usize) {
    let steps = &f.steps;
    heading(ui, p, "Agent 执行记录");
    if steps.is_empty() {
        ui.weak("等待本机工作线程返回阶段记录。");
        return;
    }
    ScrollArea::vertical().id_salt("flow-live").show(ui, |ui| {
        for (i, s) in steps.iter().enumerate() {
            let latest = i + 1 == steps.len();
            ui.horizontal_wrapped(|ui| {
                if latest {
                    ui.spinner();
                } else {
                    ui.colored_label(p.muted, format!("{:02}", i + 1));
                }
                ui.colored_label(if latest { p.accent } else { p.text }, *s);
            });
            ui.add_space(8.);
        }
        ui.separator();
        if f.active() {
            ui.add_space(7.);
            advisor(ui, p, &f.plan, page, true);
        } else {
            ui.weak("按实际阶段更新。最终状态以独立回读和核验记录为准。");
        }
    });
}
pub(super) fn questions(ui: &mut Ui, p: Palette, f: &mut Panel) {
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        for (i, s) in ["为什么选它？", "网格策略", "收敛了吗？"]
            .iter()
            .enumerate()
        {
            let r = ui.small_button(*s);
            on(&format!("h:studio.ask.{i}"), Role::Button, &r, s);
            if r.clicked() {
                f.question = if f.question == Some(i) { None } else { Some(i) };
            }
        }
    });
    if let Some(i) = f.question {
        let v = &f.plan;
        let plan = &v["plan"];
        let answer = match i {
            0 => {
                let extra = match plan["adaptive"]["strategy"].as_str() {
                    Some("native_surface_reports") => "以原生表面报告复核进出口。",
                    Some("field_and_monitors") => "读取末场和监控记录。",
                    _ => "",
                };
                format!("{} {extra}", selection(v))
            }
            1 => {
                let m = &plan["mesh"];
                let local = &m["feature_median_edge_mm"];
                if local.is_number() {
                    format!(
                        "{}本案特征边长中位数 {}。",
                        remedy(plan),
                        number(local, " mm")
                    )
                } else {
                    remedy(plan)
                }
            }
            _ if !f.complete() => "尚未取得核验后的末场。".into(),
            _ if v["convergence_verified"] == true => {
                "此记录包含收敛核验，不等同于物理精度确认。".into()
            }
            _ => format!(
                "尚未确认。末步 {}，最大残差 {}；末场可重开不代表物理量稳定。",
                number(&v["iteration"], ""),
                number(&v["max_residual"], "")
            ),
        };
        let r = ui.colored_label(p.muted, format!("本机记录  ·  {answer}"));
        on("h:studio.answer", Role::Label, &r, &answer);
    }
}
