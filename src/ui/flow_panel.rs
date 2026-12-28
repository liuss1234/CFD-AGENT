//! Operator-controlled front end to the same planner/runner as `--flow`.
use crate::{
    flow,
    harness::{on, Role},
};
use eframe::egui;
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

enum Reply {
    Pick(Option<PathBuf>),
    Result(anyhow::Result<Value>, Option<String>),
}
#[derive(Default)]
pub(super) struct Panel {
    source: String,
    output: String,
    demand: String,
    install: String,
    limit: u32,
    pub(super) plan: Value,
    pub(super) preview: flow::preview::Preview,
    pub(super) camera: super::viewport::Camera,
    pub(super) steps: Vec<&'static str>,
    pub(super) intake: bool,
    pub(super) assistant_chat: bool,
    pub(super) dirty_index: bool,
    pub(super) entry: bool,
    pub(super) question: Option<usize>,
    progress: Option<Receiver<&'static str>>,
    consent: bool,
    status: String,
    pending: Option<Receiver<(Reply, flow::preview::Preview)>>,
    stale: bool,
    pub(super) activity: Option<&'static str>,
}
impl Panel {
    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }
    pub(super) fn correction(&mut self, hint: &str) {
        if self.busy() {
            return;
        }
        self.changed_case();
        self.new_task();
        self.status = format!("请重新选择输入，填写需求和新的任务路径。{hint}");
    }
    pub(super) fn changed_case(&mut self) {
        self.invalidate();
        self.stale = self.busy();
        self.activity = None;
        self.intake = false;
        self.entry = false;
        self.source.clear();
        self.output.clear();
        self.demand.clear();
    }
    fn invalidate(&mut self) {
        self.consent = false;
        self.plan = Value::Null;
        self.status.clear();
        self.preview = Default::default();
        self.camera = Default::default();
        self.assistant_chat = false;
        self.question = None;
        self.steps.clear();
        self.progress = None;
    }
    pub(super) fn active(&self) -> bool {
        self.plan["plan"].is_object()
    }
    pub(super) fn complete(&self) -> bool {
        self.active() && self.plan["workflow_state"] == "completed"
    }
    pub(super) fn receipt_bar(&mut self, ui: &mut egui::Ui, pal: super::Palette) {
        ui.horizontal_wrapped(|ui| {
            let r = ui
                .colored_label(
                    pal.ok,
                    if self.plan["field_verified"] == true {
                        "末场已核验"
                    } else {
                        "回执已核验"
                    },
                )
                .on_hover_text(&self.status);
            on("h:flow.status", Role::Label, &r, &self.status);
            if !self.intake {
                let check = ui.small_button("重新核验");
                on("h:flow.check", Role::Button, &check, "重新核验");
                if check.clicked() {
                    self.inspect();
                    return;
                }
            }
            if self.plan["report"].is_string() {
                let open = ui.add(
                    egui::Button::new(egui::RichText::new("打开中文报告").color(pal.accent))
                        .fill(pal.accent_soft)
                        .stroke(egui::Stroke::NONE),
                );
                on(
                    "h:mission.report",
                    Role::Button,
                    &open,
                    "打开已复核的中文报告",
                );
                if open.clicked() {
                    if let Err(e) =
                        crate::markdown::open_path(&Path::new(&self.source).join("report.html"))
                    {
                        self.status = e.to_string();
                    }
                }
            }
        });
    }
    pub(super) fn editing(&self) -> bool {
        self.intake || self.busy() || !self.status.is_empty()
    }
    pub(super) fn new_task(&mut self) {
        if self.busy() {
            return;
        }
        if !self.entry || self.active() {
            self.changed_case();
        }
        self.intake = true;
        self.entry = true;
    }
    pub(super) fn inspect_at(&mut self, path: String) {
        if self.busy() {
            return;
        }
        self.changed_case();
        self.source = path;
        self.intake = true;
        self.inspect();
    }
    fn inspect(&mut self) {
        let path = PathBuf::from(&self.source);
        self.spawn(move || Reply::Result(Ok(flow::inspect(&path)), None));
    }
    pub(super) fn toggle(&mut self) {
        if !self.busy() {
            self.intake = !self.intake;
            self.consent = false;
        }
    }
    fn spawn(&mut self, task: impl FnOnce() -> Reply + Send + 'static) {
        self.traced(false, move |_| task());
    }
    fn traced(
        &mut self,
        keep_plan: bool,
        task: impl FnOnce(&dyn Fn(&'static str)) -> Reply + Send + 'static,
    ) {
        if self.busy() {
            return;
        }
        if keep_plan && self.active() && self.plan["workflow_state"] == "ready" {
            // Keep the reviewed mesh visible while executing. The old permission
            // and submit controls must never survive the handoff to the worker.
            self.consent = false;
            self.status.clear();
            self.steps.clear();
            self.assistant_chat = false;
            self.question = None;
        } else {
            self.invalidate();
        }
        let (tx, rx) = mpsc::channel();
        let (send, progress) = mpsc::channel();
        self.pending = Some(rx);
        self.progress = Some(progress);
        std::thread::spawn(move || {
            let notify = |s: &'static str| {
                let _ = send.send(s);
            };
            let result = task(&notify);
            let mut preview = flow::preview::Preview::default();
            if let Reply::Result(Ok(v), _) = &result {
                if let Some(root) = v["plan"]["root"].as_str() {
                    notify("已取得回执，载入本机视图");
                    preview = flow::preview::Preview::load(Path::new(root), v);
                }
            }
            let _ = tx.send((result, preview));
        });
    }
    pub(super) fn poll(&mut self, ui: &egui::Ui, qroot: &str) {
        if let Some(rx) = &self.progress {
            self.steps.extend(rx.try_iter());
        }
        let Some(rx) = &self.pending else {
            return;
        };
        let reply = rx.try_recv();
        if !matches!(reply, Err(TryRecvError::Empty)) {
            self.activity = None;
        }
        if self.stale && !matches!(reply, Err(TryRecvError::Empty)) {
            self.stale = false;
            self.pending = None;
            self.invalidate();
            return;
        }
        if !matches!(reply, Err(TryRecvError::Empty)) && self.active() {
            // Also drop the reviewed plan on error or worker disconnect.
            self.invalidate();
        }
        let reply = reply.map(|(r, preview)| {
            self.preview = preview;
            r
        });
        match reply {
            Err(TryRecvError::Empty) => {
                ui.ctx().request_repaint_after(Duration::from_millis(350));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                self.intake = true;
                self.status = "未取得回执，请检查原案例与进程，不重投。".into()
            }
            Ok(Reply::Pick(p)) => {
                if let Some(p) = p {
                    self.source = p.display().to_string();
                }
            }
            Ok(Reply::Result(Err(e), target)) => {
                if let Some(path) = target {
                    self.source = path;
                    self.entry = false;
                }
                self.intake = true;
                self.dirty_index = true;
                self.status = format!("{e}。先核查原目录，不重复提交。")
            }
            Ok(Reply::Result(Ok(v), result_dir)) => {
                self.dirty_index |= result_dir.is_some() || v["workflow_state"] == "blocked";
                if let Some(dir) = result_dir {
                    self.source = dir;
                }
                let star = v["solver"] == "star";
                self.limit = if star {
                    v["plan"]["intent"]["steps"]
                        .as_u64()
                        .filter(|n| *n > 0)
                        .unwrap_or(20) as u32
                } else {
                    2
                };
                self.install = if star {
                    std::env::var("QAGENT_STAR_HOME").unwrap_or_default()
                } else {
                    std::env::var("QAGENT_QFLUX_HOME").unwrap_or_else(|_| qroot.into())
                };
                self.status = describe(&v);
                if v["plan"].is_object() {
                    self.intake = false;
                    self.entry = false;
                    if v["action"] == "review_plan" {
                        self.output = self.source.clone();
                    }
                } else {
                    self.intake = true;
                }
                self.plan = v;
            }
        }
        self.pending = None;
        self.progress = None;
    }
    fn mission_inputs(&mut self, ui: &mut egui::Ui) {
        let toggle = ui.selectable_label(self.entry, "自然语言任务");
        on("h:mission.open", Role::Collapse, &toggle, "自然语言任务");
        if toggle.clicked() {
            self.entry = !self.entry;
            self.consent = false;
        }
        if !self.entry {
            return;
        }
        ui.label("模型只接收需求与匿名特征。先生成计划和网格，确认后才会求解。请勿填写机密信息。");
        let field=ui.add(egui::TextEdit::multiline(&mut self.demand).desired_rows(3).desired_width(ui.available_width()).hint_text("例如：稳态等温层流空气，沿 +X 入口 0.06 m/s，出口零表压，其他面无滑移，限 30 步，检查压降与质量守恒。"));
        on("h:mission.demand", Role::Input, &field, "计算需求");
        if field.changed() {
            self.invalidate();
        }
        if edit(ui, "新任务路径", "h:mission.target", &mut self.output) {
            self.invalidate();
        }
        let button = ui.add_enabled(
            !self.demand.trim().is_empty()
                && Path::new(&self.source).is_absolute()
                && Path::new(&self.output).is_absolute(),
            egui::Button::new("调用模型并规划 · 不求解"),
        );
        on("h:mission.plan", Role::Button, &button, "调用模型并规划");
        if button.clicked() {
            let (input, target, text) = (
                self.source.clone(),
                self.output.clone(),
                self.demand.clone(),
            );
            self.activity = Some("正在规划智能任务");
            self.traced(false, move |notify| {
                Reply::Result(
                    flow::mission::plan_traced(
                        Path::new(&input),
                        Path::new(&target),
                        &text,
                        notify,
                    ),
                    None,
                )
            });
        }
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, case: Option<&Path>, busy: bool) {
        if self.busy() {
            let stage = self.steps.last().copied().unwrap_or("处理本机工程");
            let r = ui.label(
                egui::RichText::new(format!("当前阶段    {stage}"))
                    .strong()
                    .color(ui.visuals().text_color()),
            );
            on("h:studio.progress", Role::Label, &r, stage);
            if self.active() {
                ui.weak("当前显示已确认的方案。等待本机回读，切换页签不会重复提交。");
            } else {
                ui.weak("请等待本机回执。切换界面不会停止任务。");
                if !self.demand.is_empty() && self.entry {
                    ui.separator();
                    ui.label(&self.demand);
                }
            }
            return;
        }
        ui.add_enabled_ui(!busy, |ui| {
            if self.intake {
                if edit(ui, "工程或目录", "h:flow.source", &mut self.source) {
                    self.invalidate();
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button("选工程").clicked() {
                        self.spawn(|| {
                            Reply::Pick(
                                rfd::FileDialog::new()
                                    .add_filter("本机工程", &["qfx", "sim", "step", "stp"])
                                    .pick_file(),
                            )
                        });
                    }
                    if ui.button("选目录").clicked() {
                        self.spawn(|| Reply::Pick(rfd::FileDialog::new().pick_folder()));
                    }
                    if let Some(case) = case {
                        if ui.button("当前案例").clicked() {
                            self.invalidate();
                            self.source = case.display().to_string();
                        }
                    }
                    if let Ok(sample) = std::env::var("QAGENT_FLOW_EXAMPLE") {
                        if ui.button("本机验证案例").clicked() {
                            self.invalidate();
                            self.source = sample;
                        }
                    }
                    let check = ui.add_enabled(
                        Path::new(&self.source).is_absolute() && !self.busy(),
                        egui::Button::new("只读检查"),
                    );
                    on("h:flow.check", Role::Button, &check, "只读检查");
                    if check.clicked() {
                        self.inspect();
                    }
                });
                if !self.active() {
                    self.mission_inputs(ui);
                }
            }
            if self.complete() {
                return;
            }
            if !self.status.is_empty() {
                let r = ui.label(&self.status);
                on("h:flow.status", Role::Label, &r, &self.status);
                if self.active() && !self.intake && self.plan["action"] != "authorize_mission" {
                    let check = ui.small_button("重新核验");
                    on("h:flow.check", Role::Button, &check, "重新核验");
                    if check.clicked() {
                        self.inspect();
                        return;
                    }
                }
            }
            let resume = self.plan["action"] == "resume_readback";
            let planned =
                self.plan["action"] == "authorize_mission" || self.plan["action"] == "review_plan";
            if !self.active()
                && self.plan["workflow_state"] == "completed"
                && self.plan["report"].is_string()
            {
                let open = ui.button("打开已复核的中文报告");
                on(
                    "h:mission.report",
                    Role::Button,
                    &open,
                    "打开已复核的中文报告",
                );
                if open.clicked() {
                    let path = Path::new(&self.source).join("report.html");
                    if let Err(e) = crate::markdown::open_path(&path) {
                        self.status = e.to_string();
                    }
                }
            } else if self.plan["action"] == "heal_mission" {
                if ui.button("仅恢复缺失的任务报告并复核").clicked() {
                    let root = PathBuf::from(&self.source);
                    self.spawn(move || Reply::Result(flow::mission::verify(&root, true), None));
                }
            } else if self.plan["action"] == "restore_derived" {
                let repair = ui.button("补建缺失文件并复核（不求解）");
                on("h:flow.repair", Role::Button, &repair, "仅补建并复核");
                if repair.clicked() {
                    let root = PathBuf::from(&self.source);
                    self.spawn(move || Reply::Result(flow::recover(&root), None));
                }
            } else if self.plan["action"] == "request_confirmation" || resume || planned {
                let star = self.plan["solver"] == "star";
                if !resume {
                    if !planned {
                        ui.label(format!(
                            "{} · 输入指纹 {}…",
                            self.plan["input"].as_str().unwrap_or_default(),
                            self.plan["input_sha256"]
                                .as_str()
                                .unwrap_or_default()
                                .chars()
                                .take(12)
                                .collect::<String>()
                        ));
                        if edit(ui, "新案例路径", "h:flow.output", &mut self.output) {
                            self.consent = false;
                        }
                    } else {
                        ui.label(format!("任务：{}", self.output));
                    }
                    ui.horizontal(|ui| {
                        ui.label(if star {
                            "新增迭代步"
                        } else {
                            "离线核数"
                        });
                        if ui
                            .add_enabled(
                                !(planned && star && self.plan["plan"]["kind"] == "step"),
                                egui::DragValue::new(&mut self.limit)
                                    .range(1..=if star { crate::star::MAX_STEPS } else { 8 }),
                            )
                            .changed()
                        {
                            self.consent = false;
                        }
                        ui.label(if planned {
                            "仅执行当前计划一次"
                        } else {
                            "使用尚不存在的本机目录，不覆盖、不重投"
                        });
                    });
                }
                if edit(
                    ui,
                    if star {
                        "STAR 入口"
                    } else {
                        "QFlux 安装目录"
                    },
                    "h:flow.install",
                    &mut self.install,
                ) {
                    self.consent = false;
                }
                let ready = Path::new(&self.install).is_absolute()
                    && (resume || Path::new(&self.output).is_absolute());
                let text = if resume {
                    "授权只读打开已核验的工程与末场，不启动求解"
                } else {
                    "工程可信、自包含、无外部脚本与自动写入；授权一次本机离线计算并重开"
                };
                let checkbox = ui.add_enabled(ready, egui::Checkbox::new(&mut self.consent, text));
                on("h:flow.confirm", Role::Toggle, &checkbox, text);
                let label = if resume {
                    "仅继续原生回读"
                } else {
                    "启动本机流程"
                };
                let button = ui.add_enabled(ready && self.consent, egui::Button::new(label));
                on("h:flow.submit", Role::Button, &button, label);
                if button.clicked() {
                    let src = PathBuf::from(&self.source);
                    let target = self.output.clone();
                    let install = PathBuf::from(&self.install);
                    let limit = self.limit;
                    let hash = self.plan[if planned {
                        "plan_sha256"
                    } else {
                        "input_sha256"
                    }]
                    .as_str()
                    .unwrap_or_default()
                    .to_string();
                    self.activity = Some(if resume {
                        "正在回读工程"
                    } else {
                        "正在执行本机任务"
                    });
                    self.traced(planned, move |notify| {
                        if planned {
                            let res = flow::mission::execute_traced(
                                Path::new(&target),
                                &install,
                                limit,
                                &hash,
                                notify,
                            );
                            Reply::Result(res, Some(target))
                        } else if resume {
                            Reply::Result(flow::resume(&src, &install), None)
                        } else {
                            Reply::Result(
                                flow::run(&src, Path::new(&target), &install, limit, &hash),
                                Some(target),
                            )
                        }
                    });
                }
            }
        });
    }
}
fn edit(ui: &mut egui::Ui, title: &str, key: &str, value: &mut String) -> bool {
    ui.horizontal(|ui| {
        ui.label(title);
        let field = ui.add(egui::TextEdit::singleline(value).desired_width(ui.available_width()));
        on(key, Role::Input, &field, title);
        field.changed()
    })
    .inner
}
fn describe(v: &Value) -> String {
    if let Some(entries) = v["entries"].as_array() {
        let mut s = format!(
            "本机证据复核 · {} 条，另有 {} 条失效。仅有动作且 ≥70 分的记录可用于跨项目网格修复。",
            entries.len(),
            v["rejected"]
        );
        for row in entries.iter().take(10) {
            let name = Path::new(row["root"].as_str().unwrap_or_default())
                .parent()
                .and_then(Path::file_name)
                .and_then(|x| x.to_str())
                .unwrap_or("项目");
            let status = match row["outcome"].as_str() {
                Some("verified") => "已核验",
                Some("blocked") => "已拦截",
                _ => "待核实",
            };
            s.push_str(&format!(
                "\n{name} · {status} · {} 分 · {} → {}",
                row["score"],
                row["issue"].as_str().unwrap_or("基线"),
                row["action"].as_str().unwrap_or("无动作")
            ));
        }
        if entries.len() > 10 {
            s.push_str("\n仅显示前 10 条。完整记录见 --flow experience。");
        }
        return s;
    }
    let name = match v["solver"].as_str() {
        Some("qflux") => "QFlux",
        Some("star") => "STAR-CCM+",
        _ => "工程识别",
    };
    let status = match v["workflow_state"].as_str() {
        Some("completed") => "已完成",
        Some("ready") => "待确认",
        Some("repairable") => "可恢复",
        Some("unconfirmed") => "待核实",
        _ => "已阻止",
    };
    let mut s = format!("{name} · {status}");
    if let Some(n) = v["cells"].as_u64() {
        s.push_str(&format!(" · {n} 单元"));
    }
    if let Some(n) = v["iteration"].as_u64() {
        s.push_str(&format!(" · 第 {n} 步"));
    }
    if let Some(n) = v["candidates"].as_u64().filter(|n| *n > 1) {
        s.push_str(&format!(" · {n} 个候选"));
    }
    if v["plan"].is_object() {
        let p = &v["plan"];
        let t = &p["intent"];
        s.push_str(&format!(
            "\n模型 {} · 分析优先项 {}",
            p["model"]["model"].as_str().unwrap_or("—"),
            super::studio::focus(t)
        ));
        if p["kind"] == "step" {
            let a = &p["adaptive"];
            if a.is_object() {
                let via = match a["selected_by"].as_str() {
                    Some("model") => "模型在两套可用后端间选择",
                    Some("capability") => "按安装和分析能力筛选",
                    _ => "方案记录",
                };
                s.push_str(&format!("\n{via} → {name}"));
                if let Some(trace) = a["mesh_trace"].as_array() {
                    s.push_str(&format!(" · 网格处理共 {} 步", trace.len()));
                }
                if p["remedy"]["source"] == "cross_project" {
                    s.push_str(&format!(
                        " · 跨项目经验 {} 分（只复用动作）",
                        p["remedy"]["score"]
                    ));
                }
            }
            let domain = match t["domain"].as_str() {
                Some("external") => "外流 · 低 Z 地面和物体壁面，侧顶对称",
                Some("planar") => "Z 两端对称内流",
                _ => "内流 · 其余无滑移",
            };
            let source = match p["remedy"]["source"].as_str() {
                Some("model") => "模型建议",
                Some("cross_project") => "跨项目经验",
                Some(_) => "本机规则",
                None => "无额外修正",
            };
            s.push_str(&format!(
                "\n{domain} · 稳态等温层流空气 · {} {} m/s → 0 Pa 表压 · 上限 {} 步\n网格采用{} · {source}",
                t["direction"].as_str().unwrap_or("—").to_ascii_uppercase(),
                t["speed"], t["steps"], super::studio::action(&p["recipe"])
            ));
        } else {
            s.push_str("\n沿用原工程设置，不调整物理条件。");
        }
        s.push_str(&format!(
            "\n计划指纹 {}…",
            v["plan_sha256"]
                .as_str()
                .unwrap_or_default()
                .chars()
                .take(12)
                .collect::<String>()
        ));
    }
    format!("{s}\n{}", v["next"].as_str().unwrap_or_default())
}

#[cfg(test)]
mod local08_tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn pending_execution_keeps_review_but_cannot_reauthorize() {
        let mut p = Panel {
            plan: json!({"plan":{"solver":"qflux"},"workflow_state":"ready"}),
            consent: true,
            status: "waiting".into(),
            question: Some(2),
            ..Panel::default()
        };
        p.traced(true, |_| Reply::Pick(None));
        p.new_task();
        assert!(p.busy() && p.active() && !p.complete() && !p.consent);
        assert!(p.status.is_empty() && p.question.is_none());
        let ctx = egui::Context::default();
        let _ = ctx.run(Default::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                for _ in 0..100 {
                    p.poll(ui, "");
                    if !p.busy() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            });
        });
        assert!(!p.busy() && !p.active() && !p.consent);
    }

    #[test]
    fn plan_distinguishes_mesh_operations_from_node_count() {
        let text = describe(&json!({"solver":"qflux","workflow_state":"ready","plan":{
            "kind":"step","model":{"model":"test"},"intent":{"focus":"balance","direction":"+y","steps":24,"speed":0.03},
            "adaptive":{"mesh_trace":["survey","baseline","check_mesh"]},"recipe":"baseline"
        }}));
        for s in ["网格处理共 3 步", "质量守恒", "基础网格", "+Y 0.03 m/s"] {
            assert!(text.contains(s), "{text}");
        }
        assert!(!text.contains("网格节点") && !text.contains('"'));
    }

    #[test]
    fn partial_adaptive_record_does_not_invent_steps_or_routing() {
        let text = describe(&json!({"solver":"star","plan":{"kind":"step","adaptive":{}}}));
        assert!(text.contains("方案记录 → STAR-CCM+"));
        assert!(
            !text.contains("按安装") && !text.contains("模型在") && !text.contains("网格处理共")
        );
    }

    #[test]
    fn new_task_forgets_old_receipt_and_approval() {
        let mut p = Panel {
            plan: json!({"plan":{"root":"prior"},"workflow_state":"completed"}),
            source: "prior".into(),
            output: "previous".into(),
            consent: true,
            assistant_chat: true,
            question: Some(1),
            ..Panel::default()
        };
        p.preview.samples.push([1.; 5]);
        p.steps.push("旧工程");
        assert!(p.complete());
        p.new_task();
        assert!(!p.active() && !p.consent && !p.assistant_chat && p.question.is_none());
        assert!(
            p.source.is_empty()
                && p.output.is_empty()
                && p.steps.is_empty()
                && p.preview.samples.is_empty()
        );
        assert!(p.entry && p.intake);
    }
    #[test]
    fn closed_intake_revokes_submission_but_keeps_the_plan() {
        let mut p = Panel {
            plan: json!({"plan":{"solver":"star"},"workflow_state":"ready"}),
            intake: true,
            consent: true,
            ..Panel::default()
        };
        p.toggle();
        assert!(p.active() && !p.complete() && !p.intake && !p.consent);
    }
}
