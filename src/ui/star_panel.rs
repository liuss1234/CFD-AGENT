//! An explicit local user action, independent from drafts and assistant tool calls.
use eframe::egui;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::Duration,
};

#[derive(Clone, Copy)]
enum Input {
    Installation,
    Simulation,
    Case,
}
enum Reply {
    Pick(Input, Option<PathBuf>),
    Done(String),
    Fan(String, bool),
}

pub(super) struct Panel {
    install: String,
    sim: String,
    root: String,
    job: String,
    steps: u32,
    confirmed: bool,
    fan_ready: bool,
    fan_confirmed: bool,
    fan_message: String,
    pending: Option<Receiver<Reply>>,
    message: String,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            install: std::env::var("QAGENT_STAR_HOME").unwrap_or_default(),
            sim: String::new(),
            root: String::new(),
            job: String::new(),
            steps: 20,
            confirmed: false,
            fan_ready: false,
            fan_confirmed: false,
            fan_message: String::new(),
            pending: None,
            message: String::new(),
        }
    }
}
impl Panel {
    pub(super) fn busy(&self) -> bool { self.pending.is_some() }
    pub(super) fn changed_case(&mut self) {
        self.confirmed = false;
        self.fan_confirmed = false;
        self.fan_ready = false;
        self.root.clear();
        self.job.clear();
        self.sim.clear();
    }
    fn launch(&mut self, work: impl FnOnce() -> Reply + Send + 'static) {
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        self.fan_confirmed = false;
        self.fan_ready = false;
        self.confirmed = false;
        std::thread::spawn(move || {
            let _ = tx.send(work());
        });
    }
    fn field(&mut self, ui: &mut egui::Ui, kind: Input, title: &str) {
        ui.horizontal(|ui| {
            ui.label(title);
            let field = match kind {
                Input::Installation => &mut self.install,
                Input::Simulation => &mut self.sim,
                Input::Case => &mut self.root,
            };
            let fid = match kind {
                Input::Installation => "h:star.exe",
                Input::Simulation => "h:star.input",
                Input::Case => "h:star.root",
            };
            let input = ui.add(
                egui::TextEdit::singleline(field)
                    .desired_width((ui.available_width() - 64.).max(55.)),
            );
            crate::harness::on(fid, crate::harness::Role::Input, &input, title);
            if input.changed() {
                self.fan_confirmed = false;
                self.confirmed = false;
            }
            if ui.button("浏览").clicked() {
                self.launch(move || {
                    Reply::Pick(
                        kind,
                        match kind {
                            Input::Simulation => rfd::FileDialog::new()
                                .add_filter("STAR-CCM+", &["sim"])
                                .pick_file(),
                            Input::Installation => rfd::FileDialog::new()
                                .add_filter("starccm+", &["exe"])
                                .pick_file(),
                            Input::Case => rfd::FileDialog::new().pick_folder(),
                        },
                    )
                });
            }
        });
    }
    pub(super) fn poll(&mut self, ui: &mut egui::Ui) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => {
                ui.ctx().request_repaint_after(Duration::from_millis(400));
                return;
            }
            Err(TryRecvError::Disconnected) => {
                self.message = "未收到回执，请先检查任务，勿重投。".into()
            }
            Ok(Reply::Done(s)) => self.message = s,
            Ok(Reply::Fan(text, ready)) => {
                self.fan_message = text;
                self.fan_ready = ready;
            }
            Ok(Reply::Pick(kind, Some(p))) => {
                let v = p.to_string_lossy().into_owned();
                match kind {
                    Input::Installation => self.install = v,
                    Input::Simulation => self.sim = v,
                    Input::Case => self.root = v,
                }
            }
            Ok(Reply::Pick(_, None)) => {}
        }
        self.pending = None;
    }
    fn fan(&mut self, ui: &mut egui::Ui, busy: bool) {
        use crate::harness::{on, Role};
        use crate::star::fan;
        let Some([_, reference, run]) = fan::preset() else {
            return;
        };
        ui.group(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong("AxialFan · 60 CFM");
                let check = ui.add_enabled(
                    !busy && self.pending.is_none(),
                    egui::Button::new("检查全流程"),
                );
                on("h:star.fan", Role::Button, &check, "检查 AxialFan 全流程");
                if check.clicked() {
                    self.fan_message = "正在核查基准、阶段回执与末场…".into();
                    self.launch(|| match fan::inspect_preset() {
                        Ok(v) => Reply::Fan(fan::summary(&v), fan::ready(&v)),
                        Err(e) => Reply::Fan(e.to_string(), false),
                    });
                }
                ui.label("QFlux 基准 → STAR 建模设置 → 求解 → 独立重开 → 对比");
            });
            if !self.fan_message.is_empty() {
                let label = ui.label(&self.fan_message);
                on("h:star.fan.result", Role::Label, &label, &self.fan_message);
            }
            if self.fan_ready {
                ui.label(format!(
                    "基准：{}\n新输出：{}\nSTAR：{}",
                    Path::new(&reference).display(),
                    Path::new(&run).display(),
                    self.install
                ));
                let ready = !busy
                    && self.pending.is_none()
                    && Path::new(&self.install).is_absolute()
                    && matches!(Path::new(&run).try_exists(), Ok(false));
                if !ready {
                    self.fan_confirmed = false;
                }
                let consent = ui.add_enabled(
                    ready,
                    egui::Checkbox::new(
                        &mut self.fan_confirmed,
                        "确认仅此一次使用本机许可 · 4 核 · 最多 360 步 · 不覆盖旧案",
                    ),
                );
                on(
                    "h:star.fan.confirm",
                    Role::Toggle,
                    &consent,
                    "确认一次 AxialFan",
                );
                let run = ui.add_enabled(
                    ready && self.fan_confirmed,
                    egui::Button::new("启动 AxialFan 全流程"),
                );
                on("h:star.fan.run", Role::Button, &run, "一次 AxialFan 全流程");
                if run.clicked() {
                    let install = self.install.clone();
                    self.fan_message =
                        "正在执行专项流程。关闭工作台不会中止计算，请勿重投。".into();
                    self.launch(move || {
                        Reply::Fan(
                            fan::submit_preset(&install)
                                .map(|v| fan::summary(&v))
                                .unwrap_or_else(|e| e.to_string()),
                            false,
                        )
                    });
                }
            }
        });
    }
    pub(super) fn show(&mut self, ui: &mut egui::Ui, case: Option<&Path>, busy: bool) {

        self.fan(ui, busy);
        use crate::harness::{on, Role};
        let fold = egui::CollapsingHeader::new("STAR 本机批算 · SIM 副本").id_salt("local-star").show(ui, |ui| {
            ui.label("限可信、自包含的定常流动 SIM，须已配置网格、连续体、接口与边界。单进程，沿用已有解；不转换 QFX，不接管窗口。");
            ui.label("请先移除外部写入、自动导出及未审查的用户代码，避免工程副本仍改动其他文件。");
            ui.add_enabled_ui(self.pending.is_none() && !busy, |ui| {
                self.field(ui, Input::Installation, "STAR 入口");
                let probe = ui.button("检查版本（不提交计算）");
                on("h:star.probe", Role::Button, &probe, "检查 STAR 版本");
                if probe.clicked() {
                    let install = self.install.clone();
                    self.message = "正在检查安装…".into();
                    self.launch(move || Reply::Done(crate::star::check_install(Path::new(&install))
                        .unwrap_or_else(|e| e.to_string())));
                }
                self.field(ui, Input::Simulation, "输入 SIM");
                let root = if let Some(case) = case {
                    ui.label(format!("当前案例：{}", case.display()));
                    case.to_owned()
                } else {
                    self.field(ui, Input::Case, "案例目录");
                    PathBuf::from(&self.root)
                };
                ui.horizontal_wrapped(|ui| {
                    ui.label("任务号");
                    let job = ui.add(egui::TextEdit::singleline(&mut self.job).hint_text("例如 run01").desired_width(115.));
                    on("h:star.job", Role::Input, &job, "任务号");
                    if job.changed() { self.confirmed = false; }
                    ui.label("新增迭代步");
                    let steps = ui.add(egui::DragValue::new(&mut self.steps).range(1..=crate::star::MAX_STEPS));
                    on("h:star.steps", Role::Input, &steps, "新增迭代步");
                    if steps.changed() { self.confirmed = false; }
                });
                let ready = crate::star::valid_id(&self.job) && root.is_absolute()
                    && Path::new(&self.sim).is_absolute() && Path::new(&self.install).is_absolute();
                if ready {
                    ui.label(format!("输出：03_project/star_runs/job-{} · 重号拒绝 · 预留至少三份 SIM 空间", self.job));
                }
                let consent = ui.add_enabled(ready, egui::Checkbox::new(&mut self.confirmed,
                    "已核对工程与任务，同意使用本机许可计算并独立重开"));
                on("h:star.confirm", Role::Toggle, &consent, "同意一次本机计算");
                let button = ui.add_enabled(ready && self.confirmed, egui::Button::new("启动一次 STAR 批算"));
                on("h:star.submit", Role::Button, &button, "启动一次 STAR 批算");
                if button.clicked() {
                    let (install, job, sim, steps) = (self.install.clone(),self.job.clone(),self.sim.clone(),self.steps);
                    self.message = format!("{job} · 正在独立求解和重开。关闭面板不会中止进程，请勿重复提交。");
                    self.launch(move || Reply::Done(crate::star::submit_desktop(&install,&root,&job,&sim,steps)));
                }
            });
            if self.pending.is_some() { ui.spinner(); }
            if !self.message.is_empty() {
                let label = ui.label(&self.message);
                on("h:star.message", Role::Label, &label, &self.message);
            }
        });
        on(
            "h:star.open",
            Role::Collapse,
            &fold.header_response,
            "STAR 本机批算",
        );
    }
}
