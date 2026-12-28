//! 项目列表与工作台共享核验结果。这里不持有执行许可，也不提交任务。
use super::{
    studio::{self, Catalogue},
    viewport::Camera,
    Palette, View,
};
use crate::{
    flow::{mission::reusable, preview::Preview},
    harness::{on, Role},
};
use eframe::egui::{self, pos2, vec2, Align2, FontId, RichText, ScrollArea, Sense, Stroke, Ui};
use serde_json::Value;
use std::{
    path::Path,
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Filter {
    #[default]
    All,
    Running,
    Attention,
}
#[derive(Default)]
pub(super) struct Browser {
    query: String,
    filter: Filter,
    solver: usize,
    methods: bool,
    pub(super) tools: bool,
    filters: bool,
    selected: String,
    last_row_click: Option<String>,
    focus: bool,
    more: bool,
    proof: bool,
    mesh: Mesh,
}
#[derive(Default)]
struct Mesh {
    key: String,
    camera: Camera,
    data: Preview,
    pending: Option<Receiver<(String, Preview)>>,
}
pub(super) enum Action {
    Open(String),
    Navigate(View),
    Refresh,
    ChatCases,
    Revise(&'static str),
    Current,
}

fn root(r: &Value) -> &str {
    r["root"].as_str().unwrap_or_default()
}
fn verified(r: &Value) -> bool {
    r["outcome"] == "verified"
}
fn title(r: &Value) -> String {
    if verified(r) {
        let s = studio::project_title(root(r), &r["detail"]["request"]);
        s.split("  ·  ").next().unwrap_or(&s).to_owned()
    } else {
        studio::issue(&r["issue"]).to_owned()
    }
}
fn source<'a>(r: &Value, rows: &'a [Value]) -> Option<&'a Value> {
    let fix = &r["detail"]["remedy"];
    if !verified(r) || fix["source"] != "cross_project" {
        return None;
    }
    let plan = fix["from_plan"].as_str()?;
    let proof = fix["proof"].as_str()?;
    rows.iter().find(|s| {
        reusable(s)
            && s["from_plan"] == plan
            && s["proof"] == proof
            && s["action"] == fix["action"]
            && s["issue"] == fix["issue"]
            && s["solver"] == fix["from_solver"]
    })
}

fn instruction(r: &Value) -> &'static str {
    match r["issue"].as_str() {
        Some("single_fluid_only") => "检测到多个流体区域。请先核对接口，选择已配置好的原生工程。",
        Some("check_units") => "请核对 STEP 的长度单位、包围盒和实际尺寸，再选择修正后的几何。",
        Some("execution_incomplete") => "缺少完整执行回执。先核实原目录和进程状态，勿重复提交。",
        _ => "请核对原始输入和规划记录，补充缺失信息。",
    }
}
fn button(ui: &mut Ui, id: &str, label: &str) -> bool {
    let r = ui.button(label);
    on(id, Role::Button, &r, label);
    r.clicked()
}
fn choice(ui: &mut Ui, id: &str, label: &str, selected: bool) -> bool {
    let r = ui.selectable_label(selected, label);
    on(id, Role::Radio, &r, label);
    r.clicked()
}
fn metric(ui: &mut Ui, p: Palette, label: &str, value: String) {
    ui.horizontal(|ui| {
        ui.colored_label(p.muted, label);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.colored_label(p.text, value);
        });
    });
}
impl Mesh {
    // Coalesce rapid selection changes into one outstanding read. The digest
    // must match even after a refresh at the same path.
    fn show(&mut self, ui: &mut Ui, p: Palette, row: &Value) {
        let key = format!("{}|{}", root(row), row["proof"]);
        if let Some(rx) = &self.pending {
            match rx.try_recv() {
                Ok((finished, data)) => {
                    self.pending = None;
                    if finished == key {
                        self.data = data;
                        self.key = finished;
                        self.camera = Camera::surface();
                    }
                }
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.key = key.clone();
                    self.data = Preview::default();
                    self.data.mesh_note = "预览读取中断，请刷新项目。".into();
                }
            }
        }
        if self.key != key {
            if self.pending.is_none() {
                let path = root(row).to_owned();
                let details = row["detail"].clone();
                let (tx, rx) = mpsc::channel();
                self.pending = Some(rx);
                std::thread::spawn(move || {
                    let data = Preview::load(Path::new(&path), &details);
                    let _ = tx.send((key, data));
                });
            }
            ui.ctx().request_repaint_after(Duration::from_millis(120));
            ui.vertical_centered(|ui| {
                ui.add_space(50.);
                ui.spinner();
                ui.weak("核对表面网格");
                ui.add_space(50.);
            });
        } else if self.data.frames[0].is_empty() {
            ui.weak(&self.data.mesh_note);
        } else {
            let h = (ui.available_width() * 0.59).clamp(138., 235.);
            self.camera.thumbnail(ui, p, &self.data, h);
        }
    }
}

impl Browser {
    pub(super) fn reset_preview(&mut self) {
        self.mesh.key.clear();
        self.more = false;
        self.proof = false;
    }
    pub(super) fn enter(&mut self, path: Option<&str>) {
        self.last_row_click = None;
        self.focus = false;
        self.tools = false;
        if let Some(path) = path {
            if self.selected != path {
                self.select(path);
                self.focus = false;
            }
        }
    }
    fn select(&mut self, key: &str) {
        if key != self.selected {
            self.selected = key.to_owned();
            self.more = false;
            self.proof = false;
        }
        self.focus = true;
    }
    fn row_click(
        &mut self,
        path: &str,
        previous: Option<&str>,
        repeated: bool,
        enabled: bool,
    ) -> Option<Action> {
        self.select(path);
        self.last_row_click = Some(path.to_owned());
        (enabled && repeated && previous == Some(path)).then(|| Action::Open(path.to_owned()))
    }
    fn matches(&self, r: &Value, q: &str) -> bool {
        if self.filter == Filter::Running
            || self.filter == Filter::Attention && verified(r)
            || self.methods && !reusable(r)
            || self.solver == 1 && r["solver"] != "qflux"
            || self.solver == 2 && r["solver"] != "star"
        {
            return false;
        }
        if q.is_empty() {
            return true;
        }
        let how = if reusable(r) {
            studio::action(&r["action"])
        } else {
            ""
        };
        format!(
            "{} {} {} {} {}",
            studio::name(root(r)),
            title(r),
            studio::solver(&r["solver"]),
            studio::issue(&r["issue"]),
            how
        )
        .to_lowercase()
        .contains(q)
    }
    fn tools(&mut self, ui: &mut Ui, p: Palette, cat: &Catalogue) -> Option<Action> {
        let mut action = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("项目").size(21.).strong().color(p.text));
            let width = (ui.available_width() - 104.).clamp(110., 255.);
            ui.add_space((ui.available_width() - width - 86.).max(0.));
            let r = ui.add(
                egui::TextEdit::singleline(&mut self.query)
                    .hint_text(RichText::new("搜索项目、求解器或方法").color(p.muted))
                    .margin(egui::Margin::symmetric(9, 6))
                    .desired_width(width),
            );
            on("h:projects.search", Role::Input, &r, "搜索项目");
            if r.changed() {
                self.focus = false;
            }
            if choice(ui, "h:projects.tools", "更多", self.tools) {
                self.tools = !self.tools
            }
        });
        if self.tools {
            ui.horizontal_wrapped(|ui| {
                if button(ui, "h:projects.cases", "对话案例") {
                    action = Some(Action::ChatCases)
                }
                if button(ui, "h:widgets.nav.results", "作业管理") {
                    action = Some(Action::Navigate(View::Results))
                }
                if button(ui, "h:widgets.nav.plans", "方案草稿") {
                    action = Some(Action::Navigate(View::Plans))
                }
                if button(ui, "h:widgets.nav.library", "核验记录") {
                    action = Some(Action::Navigate(View::Library))
                }
                if button(ui, "h:projects.refresh", "刷新") {
                    action = Some(Action::Refresh)
                }
            });
        }
        if cat.rejected > 0 {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("已排除 {} 条与原工程不符的记录", cat.rejected),
            );
        }
        action
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        p: Palette,
        cat: &Catalogue,
        activity: Option<&str>,
        enabled: bool,
    ) -> Option<Action> {
        // egui counts rapid clicks across widgets. Only the same project may
        // consume a second click. A filter, menu or blank click breaks the pair.
        let previous = if ui.input(|i| i.pointer.any_click()) {
            self.last_row_click.take()
        } else {
            None
        };
        let mut action = self.tools(ui, p, cat);
        ui.add_space(12.);
        let attention = cat.rows.iter().filter(|v| !verified(v)).count();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            for (key, text, f, n) in [
                (
                    "all",
                    "全部",
                    Filter::All,
                    cat.rows.len() + usize::from(activity.is_some()),
                ),
                (
                    "running",
                    "运行中",
                    Filter::Running,
                    usize::from(activity.is_some()),
                ),
                ("attention", "待处理", Filter::Attention, attention),
            ] {
                let label = if cat.loading() && f != Filter::Running {
                    text.to_owned()
                } else {
                    format!("{text}  {n}")
                };
                if choice(ui, &format!("h:projects.{key}"), &label, self.filter == f) {
                    self.filter = f;
                    self.focus = false;
                }
            }
            let applied = self.methods || self.solver != 0;
            let full = ui.available_width() > 118.;
            ui.add_space((ui.available_width() - if applied && full { 115. } else { 65. }).max(0.));
            if choice(
                ui,
                "h:projects.filter",
                if applied && full {
                    "筛选 · 已启用"
                } else {
                    "筛选"
                },
                self.filters || applied,
            ) {
                self.filters = !self.filters;
            }
        });
        if self.filters {
            ui.horizontal_wrapped(|ui| {
                for (i, s) in ["全部后端", "QFlux", "STAR-CCM+"].iter().enumerate() {
                    if choice(ui, &format!("h:projects.solver.{i}"), s, self.solver == i) {
                        self.solver = i;
                    }
                }
                let r = ui.checkbox(&mut self.methods, "有可复用方法");
                on("h:projects.methods", Role::Button, &r, "有可复用方法");
            });
        }
        ui.separator();
        if let Some(msg) = &cat.error {
            ui.colored_label(p.warn, msg);
        }
        if cat.loading() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak("正在核对本机工程");
            });
        }
        let q = self.query.trim().to_lowercase();
        let visible: Vec<_> = cat.rows.iter().filter(|v| self.matches(v, &q)).collect();
        if !visible.iter().any(|r| root(r) == self.selected) {
            if let Some(first) = visible.first() {
                self.select(root(first));
                self.focus = false;
            } else if !cat.loading() {
                self.selected.clear();
                self.focus = false;
            }
        }
        let live = activity.filter(|_| self.filter != Filter::Attention);
        if let Some(text) = live {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.colored_label(p.accent, text);
                if button(ui, "h:projects.current", "查看进度") {
                    action = Some(Action::Current)
                }
            });
            ui.separator();
        }
        if self.filter == Filter::Running
            && !self.tools
            && button(ui, "h:projects.jobs", "核对已有作业")
        {
            action = Some(Action::Navigate(View::Results));
        }
        if visible.is_empty() {
            if !cat.loading() && live.is_none() {
                ui.add_space(30.);
                ui.vertical_centered(|ui| {
                    ui.weak(if self.filter == Filter::Running {
                        "当前没有正在处理的智能任务"
                    } else if self.filter == Filter::Attention {
                        "当前筛选下没有待处理项目"
                    } else if cat.rows.is_empty() {
                        "新任务完成核验后会自动显示在这里"
                    } else {
                        "没有符合条件的项目"
                    });
                    if button(ui, "h:projects.show_all", "查看全部项目") {
                        self.query.clear();
                        self.methods = false;
                        self.solver = 0;
                        self.filter = Filter::All;
                    }
                });
            }
            return action;
        }
        let w = ui.available_width() - 12.;
        let stamp = w >= 515.;
        let solver = w >= 340.;
        let status_x = if stamp {
            (w * 0.68).min(w - 177.)
        } else {
            w - 86.
        };
        let solver_x = if stamp {
            (w * 0.44).min(status_x - 99.)
        } else {
            status_x - 99.
        };
        let label_x = if solver { solver_x } else { status_x };
        let (rect, _) = ui.allocate_exact_size(vec2(w, 30.), Sense::hover());
        for (x, label, show) in [
            (12., "项目名称", true),
            (solver_x, "求解器", solver),
            (status_x, "运行状态", true),
            (w - 84., "最近更新 ↓", stamp),
        ] {
            if show {
                ui.painter().text(
                    pos2(rect.left() + x, rect.center().y),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(12.),
                    p.muted,
                );
            }
        }
        ScrollArea::vertical()
            .id_salt((
                "project-list",
                self.filter as u8,
                self.solver,
                self.methods,
                &q,
            ))
            .auto_shrink([false, false])
            .show_rows(ui, 61., visible.len(), |ui, range| {
                for i in range {
                    let row = visible[i];
                    let path = root(row);
                    let selected = self.selected == path;
                    let (r, resp) = ui.allocate_exact_size(vec2(w, 61.), Sense::click());
                    let resp = resp
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(path);
                    let paint = ui.painter_at(r);
                    let y = r.center().y;
                    let x = r.left();
                    if selected || resp.hovered() {
                        paint.rect_filled(
                            r,
                            8.,
                            if selected {
                                p.accent_soft
                            } else {
                                p.card_hover
                            },
                        );
                        if selected {
                            paint.rect_filled(
                                egui::Rect::from_min_size(pos2(x, y - 13.), vec2(3., 26.)),
                                2.,
                                p.accent,
                            );
                        }
                    } else {
                        paint.hline(r.x_range(), r.bottom(), Stroke::new(0.7_f32, p.stroke));
                    }
                    let mut left = x + 12.;
                    if w >= 476. {
                        let c = pos2(left + 14., y);
                        let color = if selected { p.accent } else { p.muted };
                        paint.rect_filled(
                            egui::Rect::from_center_size(c, vec2(30., 30.)),
                            7.,
                            if selected { p.card } else { p.panel },
                        );
                        let mut last = None;
                        for (a, b) in [
                            (0., -9.),
                            (8., -4.),
                            (8., 5.),
                            (0., 10.),
                            (-8., 5.),
                            (-8., -4.),
                            (0., -9.),
                        ] {
                            let pt = c + vec2(a, b);
                            if let Some(l) = last {
                                paint.line_segment([l, pt], Stroke::new(1.25_f32, color));
                            }
                            last = Some(pt);
                        }
                        for (a, b) in [(8., -4.), (-8., -4.), (0., 10.)] {
                            paint.line_segment(
                                [c + vec2(0., 1.), c + vec2(a, b)],
                                Stroke::new(1.1_f32, color),
                            );
                        }
                        left += 40.;
                    }
                    let clipped = paint.with_clip_rect(egui::Rect::from_min_max(
                        r.min,
                        pos2(x + label_x - 5., r.bottom()),
                    ));
                    let label = title(row);
                    let key = studio::name(path);
                    clipped.text(
                        pos2(left, y - 10.),
                        Align2::LEFT_CENTER,
                        &label,
                        FontId::proportional(14.),
                        p.text,
                    );
                    let second = if reusable(row) {
                        format!("{key}  ·  {}", studio::action(&row["action"]))
                    } else if label == key {
                        "本机工程".to_string()
                    } else {
                        key.clone()
                    };
                    clipped.text(
                        pos2(left, y + 11.),
                        Align2::LEFT_CENTER,
                        second,
                        FontId::proportional(11.5),
                        if reusable(row) { p.accent } else { p.muted },
                    );
                    if solver {
                        paint.text(
                            pos2(x + solver_x, y),
                            Align2::LEFT_CENTER,
                            if row["solver"].is_string() {
                                studio::solver(&row["solver"])
                            } else {
                                "—"
                            },
                            FontId::proportional(12.),
                            p.text,
                        );
                    }
                    let (status, color) = if verified(row) {
                        ("末场已核验", p.ok)
                    } else if row["outcome"] == "blocked" {
                        ("待处理", p.warn)
                    } else {
                        ("待核实", p.warn)
                    };
                    let a = pos2(x + status_x, y - 11.);
                    paint.rect_filled(
                        egui::Rect::from_min_size(a, vec2(75., 22.)),
                        5.,
                        color.gamma_multiply(0.10),
                    );
                    paint.text(
                        a + vec2(37.5, 11.),
                        Align2::CENTER_CENTER,
                        status,
                        FontId::proportional(12.),
                        color,
                    );
                    if stamp {
                        paint.text(
                            pos2(x + w - 7., y),
                            Align2::RIGHT_CENTER,
                            row["stamp"].as_str().unwrap_or("—"),
                            FontId::proportional(11.5),
                            p.muted,
                        );
                    }
                    on(
                        &format!("h:projects.row.{i}"),
                        Role::Button,
                        &resp,
                        &format!("{key} · {label} · {status}"),
                    );
                    if resp.clicked() {
                        action = self.row_click(
                            path,
                            previous.as_deref(),
                            resp.double_clicked() || resp.triple_clicked(),
                            enabled,
                        );
                    }
                }
            });
        action
    }

    fn detail(
        &mut self,
        ui: &mut Ui,
        p: Palette,
        row: &Value,
        rows: &[Value],
        enabled: bool,
        narrow: bool,
    ) -> Option<Action> {
        let mut action = None;
        ui.horizontal(|ui| {
            if narrow && button(ui, "h:projects.back", "‹ 返回项目") {
                self.focus = false;
            }
            ui.colored_label(p.muted, "项目详情");
        });
        ui.add_space(8.);
        let path = root(row);
        let title = title(row);
        let r = ui.label(RichText::new(&title).strong().size(18.).color(p.text));
        on("h:projects.title", Role::Label, &r, &title);
        let d = &row["detail"];
        let key = studio::name(path);
        let name = if row["solver"].is_string() {
            studio::solver(&row["solver"])
        } else {
            "预检"
        };
        ui.colored_label(p.muted, format!("{key}    ·    {name}"));
        ui.add_space(11.);
        if verified(row) {
            self.mesh.show(ui, p, row);
            ui.add_space(10.);
            ui.horizontal(|ui| {
                ui.label(RichText::new("最近一次运行").color(p.text).strong());
                ui.add_space((ui.available_width() - 82.).max(0.));
                if choice(ui, "h:projects.log", "运行记录", self.more) {
                    self.more = !self.more;
                }
            });
            ui.add_space(4.);
            if let Some(c) = d["cells"].as_u64() {
                metric(ui, p, "网格单元", studio::grouped(c));
            }
            if let Some(n) = d["iteration"].as_u64() {
                let label = match d["limit"].as_u64() {
                    Some(k) if k > 0 => format!("{n} / {k}"),
                    _ => n.to_string(),
                };
                metric(ui, p, "迭代步数", label);
            }
            if let Some(b) = d["balance"].as_f64() {
                metric(ui, p, "质量不平衡", format!("{:.3}%", b * 100.));
            }
            if d["warning"] == true {
                ui.colored_label(p.warn, "原生预检有提示，请核对日志。");
            }
            if d["convergence"] != true {
                ui.colored_label(p.muted, "末场已回读，数值收敛尚未核实。");
            }
        } else {
            ui.colored_label(
                p.warn,
                if row["outcome"] == "blocked" {
                    "求解前已拦截"
                } else {
                    "执行回执待核实"
                },
            );
            let r = ui.label(instruction(row));
            on("h:projects.issue", Role::Label, &r, instruction(row));
            if row["outcome"] == "blocked" {
                ui.add_enabled_ui(enabled, |ui| {
                    if button(ui, "h:projects.revise", "起草修正任务") {
                        action = Some(Action::Revise(instruction(row)));
                    }
                });
            }
            if choice(ui, "h:projects.log", "查看记录", self.more) {
                self.more = !self.more;
            }
        }
        if self.more {
            ui.add_space(5.);
            ui.label(RichText::new(path).size(11.5).color(p.muted));
            if let Some(hash) = row["from_plan"].as_str() {
                ui.weak(format!(
                    "计划指纹  {}…",
                    hash.chars().take(12).collect::<String>()
                ));
            }
            if let Some(text) = d["request"].as_str() {
                ui.label(text);
            }
        }
        let fix = &d["remedy"];
        let cross = verified(row) && fix["source"] == "cross_project";
        if cross || reusable(row) {
            ui.add_space(12.);
            let origin = source(row, rows);
            let msg = if cross {
                origin
                    .map(|v| format!("复用了 {} 的方法", studio::name(root(v))))
                    .unwrap_or_else(|| "跨项目复用记录".into())
            } else {
                "可复用方法".into()
            };
            egui::Frame::NONE
                .fill(p.accent_soft)
                .corner_radius(9.)
                .inner_margin(12.)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let r = ui.label(RichText::new(&msg).strong().color(p.accent));
                    on("h:projects.method", Role::Label, &r, &msg);
                    ui.add_space(3.);
                    let evidence = if cross { fix } else { row };
                    ui.label(format!(
                        "{} · {}",
                        studio::issue(&evidence["issue"]),
                        studio::action(&evidence["action"])
                    ));
                    if choice(
                        ui,
                        "h:projects.evidence",
                        if self.proof {
                            "收起依据"
                        } else {
                            "查看依据 ›"
                        },
                        self.proof,
                    ) {
                        self.proof = !self.proof;
                    }
                    if self.proof {
                        ui.label("仅复用网格动作。输入、工况、网格尺寸和预算按本案重新核对。");
                        if let Some(f) = d["local_mm"].as_f64() {
                            ui.label(format!("本案局部尺寸  {f:.3} mm"));
                        }
                        if let Some(src) = origin {
                            if let Some(f) = src["detail"]["local_mm"].as_f64() {
                                ui.label(format!("来源局部尺寸  {f:.3} mm"));
                            }
                            ui.add_enabled_ui(enabled, |ui| {
                                if button(ui, "h:projects.source", "查看来源工程") {
                                    action = Some(Action::Open(root(src).to_owned()));
                                }
                            });
                        } else if cross {
                            ui.colored_label(p.warn, "来源未在当前索引中核验，保留原始决策记录。");
                        }
                        if let Some(score) = evidence["score"].as_u64() {
                            ui.weak(format!("方法筛选分 {score} · 候选门槛 70"));
                        }
                    }
                });
        }
        ui.add_space(14.);
        let label = if verified(row) {
            "打开工作台  →"
        } else {
            "只读核对现场"
        };
        let (rect, r) = ui.allocate_exact_size(
            vec2(ui.available_width(), 35.),
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let r = if enabled {
            r.on_hover_cursor(egui::CursorIcon::PointingHand)
        } else {
            r
        };
        ui.painter()
            .rect_filled(rect, 7., if enabled { p.accent } else { p.muted });
        ui.painter().text(
            rect.center(),
            Align2::CENTER_CENTER,
            label,
            FontId::proportional(14.),
            p.on_accent,
        );
        on("h:projects.open", Role::Button, &r, label);
        if r.clicked() {
            action = Some(Action::Open(path.to_owned()));
        }
        action
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        p: Palette,
        cat: &Catalogue,
        activity: Option<&str>,
        enabled: bool,
    ) -> Option<Action> {
        let w = ui.available_width();
        let narrow = w < 795.;
        let mut action = None;
        let selected = cat.rows.iter().find(|r| root(r) == self.selected);
        if narrow && self.focus && selected.is_some() {
            self.last_row_click = None;
            if let Some(row) = selected {
                return ScrollArea::vertical()
                    .id_salt(("detail-narrow", root(row)))
                    .show(ui, |ui| self.detail(ui, p, row, &cat.rows, enabled, true))
                    .inner;
            }
        }
        if !narrow {
            egui::SidePanel::right("project-details")
                .exact_width((w * 0.32).clamp(275., 368.))
                .resizable(false)
                .frame(egui::Frame::NONE.fill(p.card).inner_margin(16.))
                .show_inside(ui, |ui| {
                    if let Some(row) =
                        selected.filter(|r| self.matches(r, &self.query.trim().to_lowercase()))
                    {
                        ScrollArea::vertical()
                            .id_salt(("project-detail", root(row)))
                            .show(ui, |ui| {
                                action = self.detail(ui, p, row, &cat.rows, enabled, false);
                            });
                    } else {
                        ui.colored_label(p.muted, "选中项目后查看详情");
                    }
                });
        }
        let before = self.selected.clone();
        let content_rect = ui.available_rect_before_wrap();
        let click = egui::Frame::NONE
            .fill(p.bg)
            .inner_margin(if narrow { 10. } else { 18. })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_clip_rect(ui.clip_rect().intersect(content_rect));
                self.list(ui, p, cat, activity, enabled)
            })
            .inner;
        if before != self.selected {
            ui.ctx().request_repaint();
        }
        click.or(action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row() -> Value {
        json!({"root":"old/B12/job","solver":"qflux","outcome":"verified","scope":"mesh_only",
            "issue":"narrow_gap","action":"local_refine","from_plan":"a1","proof":"b1","score":85,
            "detail":{"request":"求解收扩腔体的空气流动。"}})
    }
    #[test]
    fn high_score_is_not_an_action() {
        let mut v = row();
        let b = Browser {
            methods: true,
            ..Default::default()
        };
        assert!(b.matches(&v, "局部加密"));
        v["score"] = json!(100);
        v["action"] = Value::Null;
        assert!(!b.matches(&v, ""));
        assert!(Browser::default().matches(&v, "收扩"));
    }
    #[test]
    fn method_source_requires_record_identity_and_action() {
        let mut target = row();
        target["detail"]["remedy"] = json!({"source":"cross_project","from_plan":"a1","proof":"b1",
                "from_solver":"qflux","action":"local_refine","issue":"narrow_gap"});
        assert!(source(&target, &[row()]).is_some());
        for k in [
            "proof",
            "from_plan",
            "action",
            "solver",
            "issue",
            "scope",
            "outcome",
        ] {
            let mut bad = row();
            bad[k] = json!("other");
            assert!(source(&target, &[bad]).is_none(), "{k}");
        }
        assert!(source(&Value::Null, &[row()]).is_none());
    }
    #[test]
    fn archive_and_queue_never_overlap() {
        let mut b = Browser::default();
        let done = row();
        let blocked =
            json!({"root":"project/p06/job","issue":"single_fluid_only","outcome":"blocked"});
        assert!(b.matches(&done, "b12") && b.matches(&blocked, "p06"));
        b.filter = Filter::Running;
        assert!(!b.matches(&done, "") && !b.matches(&blocked, ""));
        b.filter = Filter::Attention;
        assert!(!b.matches(&done, "") && b.matches(&blocked, "多区域"));
        assert!(b.matches(&json!({"outcome":"unconfirmed"}), ""));
        b.filter = Filter::All;
        b.solver = 1;
        assert!(b.matches(&done, "qflux") && !b.matches(&blocked, ""));
        b.solver = 2;
        assert!(!b.matches(&done, ""));
    }
    #[test]
    fn fast_clicks_open_only_the_same_project() {
        let mut b = Browser::default();
        assert!(b.row_click("a", None, false, true).is_none());
        let prior = b.last_row_click.take();
        assert!(b.row_click("b", prior.as_deref(), true, true).is_none());
        assert_eq!(b.selected, "b");
        let prior = b.last_row_click.take();
        assert!(
            matches!(b.row_click("b", prior.as_deref(), true, true), Some(Action::Open(path)) if path == "b")
        );
        assert!(b.row_click("b", Some("b"), true, false).is_none());
        b.enter(Some("b"));
        assert!(b.last_row_click.is_none());
        assert!(b.row_click("b", None, true, true).is_none());
    }
    #[test]
    fn changing_selection_collapses_old_evidence() {
        let mut b = Browser::default();
        b.select("a");
        b.proof = true;
        b.more = true;
        b.select("b");
        assert!(!b.proof && !b.more && b.focus);
        b.enter(Some("b"));
        assert!(!b.focus);
    }
}
