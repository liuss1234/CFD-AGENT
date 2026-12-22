//! 一个 App、一条命令通道。布局只决定同一份状态如何展示，不创建第二个助手。
use super::*;
use crate::solver_catalog::source_id;
use run_view::{Reader, Snapshot};

const SPLIT_WIDTH: f32 = 760.;
const DESKTOP_WIDTH: f32 = 1130.;
const NAV_WIDTH: f32 = 178.;
const ADVISOR_MIN: f32 = 366.;
const ADVISOR_MAX: f32 = 462.;
const TABS: [&str; 4] = ["网格视图", "速度云图", "压力云图", "收敛曲线"];
const FILES: [&str; 4] = ["", "speed.png", "pressure.png", "residual.png"];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) enum LayoutMode {
    #[default]
    Floating,
    Split,
    Desktop,
}

impl LayoutMode {
    pub fn for_width(width: f32) -> Self {
        if width >= DESKTOP_WIDTH {
            Self::Desktop
        } else if width >= SPLIT_WIDTH {
            Self::Split
        } else {
            Self::Floating
        }
    }
}

#[derive(Default)]
pub(super) struct Board {
    pub reader: Reader,
    pub restore_maximized: bool,
    mode: LayoutMode,
    pub chart: usize,
    zoom: bool,
    pub detail: usize,
    axis: usize,
    recent: Vec<crate::store::HistoryItem>,
    recent_workspace: Option<String>,
    recent_rx: Option<Receiver<Vec<crate::store::HistoryItem>>>,
}

pub(super) fn panel(ui: &mut Ui, pal: Palette, body: impl FnOnce(&mut Ui)) {
    let frame = egui::Frame::NONE
        .fill(pal.card)
        .corner_radius(11)
        .stroke(Stroke::new(1.0_f32, pal.stroke))
        .inner_margin(Margin::symmetric(14, 12));
    let width = (ui.available_width() - frame.total_margin().sum().x).max(0.);
    frame.show(ui, |ui| {
        ui.set_width(width);
        body(ui);
    });
}

fn nav(ui: &mut Ui, pal: Palette, label: &str, id: &str, selected: bool, primary: bool) -> bool {
    let (color, bg) = if primary {
        (pal.on_accent, pal.accent)
    } else if selected {
        (pal.accent, pal.accent_soft)
    } else {
        (pal.text, Color32::TRANSPARENT)
    };
    let resp = ui.add_sized(
        [ui.available_width(), 34.],
        egui::Button::new(RichText::new(label).size(12.5).color(color).strong())
            .fill(bg)
            .stroke(Stroke::NONE)
            .corner_radius(8),
    );
    crate::harness::on(id, crate::harness::Role::Button, &resp, label);
    resp.clicked()
}

impl App {
    pub(super) fn case_changed(&mut self) {
        self.board.reader.invalidate();
        self.board.zoom = false;
        self.board.chart = 0;
        self.board.detail = 0;
        self.board.axis = 0;
        self.board.recent_workspace = None;
        self.evidence = None;
        self.result_files.clear();
        self.jobs_rx = None;
        self.jobs.clear();
        self.jobs_error = None;
        self.jobs_refreshed = None;
        self.jobs_unreadable = 0;
        self.jobs_inspect = None;
        self.jobs_expanded = None;
        self.jobs_pending_stop = None;
        self.jobs_pending_resolve = None;
        self.output_viewer = Default::default();
    }

    /// 统一处理入口副作用。切换布局不触发 resume，不改未发送文本。
    pub(super) fn navigate(&mut self, target: View) {
        if target == self.view {
            return;
        }
        match target {
            View::History => {
                self.refresh_history();
                self.history_open = None;
                self.history_msgs.clear();
            }
            View::Results => self.refresh_results(),
            View::Chat => self.focus_input = true,
            View::Plans => {
                self.open_plans(false);
                return;
            }
            _ => {}
        }
        self.view = target;
    }

    pub(super) fn screen(&mut self, ui: &mut Ui, ctx: &egui::Context) -> Option<String> {
        if layout_suspended(ctx) {
            return None;
        }
        if self.collapsed {
            self.collapsed_ui(ui, ctx);
            return None;
        }
        // 以客户区逻辑点为准。中等尺寸用同一块空间交替显示工作台和助手。
        let mode = LayoutMode::for_width(ctx.screen_rect().width());
        if self.board.mode != mode {
            // 任务进行中或已在输入时，缩放不能把当前对话和停止按钮挤走。
            if mode == LayoutMode::Split
                && self.view == View::Chat
                && !self.busy
                && self.input.is_empty()
                && self.attachments.is_empty()
            {
                self.view = View::Workbench;
            }
            if self.board.mode == LayoutMode::Split
                && self.view == View::Workbench
                && mode == LayoutMode::Desktop
            {
                self.view = View::Chat;
            }
            self.board.mode = mode;
        }
        self.title_bar(ui, ctx);
        let pal = self.pal;
        if mode == LayoutMode::Floating && self.view == View::Chat {
            self.stage_bar(ui);
        }
        let (rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.), egui::Sense::hover());
        ui.painter().hline(
            rect.x_range(),
            rect.center().y,
            Stroke::new(1.0_f32, pal.stroke),
        );
        if mode != LayoutMode::Floating {
            egui::SidePanel::left("case-navigation")
                .exact_width(NAV_WIDTH)
                .resizable(false)
                .frame(
                    egui::Frame::NONE
                        .fill(pal.panel)
                        .inner_margin(Margin::same(12)),
                )
                .show_inside(ui, |ui| self.sidebar(ui, mode));
        }
        let mut example = None;
        let active_view = self.view;
        match active_view {
            View::Chat if mode != LayoutMode::Desktop => {
                if mode == LayoutMode::Split {
                    self.stage_bar(ui);
                }
                example = self.chat_panel(ui, ctx);
            }
            View::Workbench | View::Chat => {
                self.board.reader.poll(self.case_dir.as_deref(), self.busy);
                if active_view == View::Chat {
                    let width = (ctx.screen_rect().width() * 0.275).clamp(ADVISOR_MIN, ADVISOR_MAX);
                    egui::SidePanel::right("simulation-advisor")
                        .exact_width(width)
                        .resizable(false)
                        .frame(egui::Frame::NONE.fill(pal.panel))
                        .show_inside(ui, |ui| {
                            egui::Frame::NONE
                                .inner_margin(Margin::symmetric(14, 6))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new("仿真助手")
                                                .size(14.)
                                                .strong()
                                                .color(pal.text),
                                        );
                                        ui.colored_label(pal.muted, "TF-QFLUX");
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if chrome_button_ex(
                                                    ui,
                                                    "×",
                                                    pal,
                                                    Some("h:workbench.hide_advisor"),
                                                )
                                                .on_hover_text("隐藏助手，保留任务")
                                                .clicked()
                                                {
                                                    self.view = View::Workbench;
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.separator();
                            self.advisor_summary(ui);
                            example = self.chat_panel(ui, ctx);
                        });
                }
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(16, 8))
                    .show(ui, |ui| self.dashboard(ui));
            }
            View::Plans => {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(16, 8))
                    .show(ui, |ui| self.plans_ui(ui));
            }
            View::History => {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(12, 6))
                    .show(ui, |ui| self.history_ui(ui));
            }
            View::Results => {
                if self.prev_view != View::Results {
                    self.refresh_jobs(true);
                }
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(16, 8))
                    .show(ui, |ui| self.results_ui(ui));
            }
            View::Settings => {
                if self.prev_view != View::Settings {
                    self.skills = skill::list();
                    self.start_kb_scan();
                    crate::adapters::autodetect_config(&mut self.draft);
                }
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(12, 6))
                    .show(ui, |ui| self.settings_ui(ui, ctx));
            }
        }
        self.prev_view = active_view;
        example
    }

    /// 由核验快照直接生成摘要；没有模型请求，按钮只填入输入框。
    fn advisor_summary(&mut self, ui: &mut Ui) {
        let Some(data) = &self.board.reader.data else {
            return;
        };
        if self.busy || !self.pending.is_empty() || ui.available_height() < 595. {
            return;
        }
        let fields = data
            .pictures
            .iter()
            .filter(|p| p.file != "residual.png")
            .count();
        let chart = data.pictures.iter().any(|p| p.file == "residual.png");
        let status = match data.residuals_met() {
            Some(true) => "四项末步残差已达标",
            Some(false) => "末步残差未达标",
            None => "末步指标待核对",
        };
        let hint = if data.monitors.is_null() {
            "核对工程、末场回读和监测步。"
        } else if !chart || fields < 2 {
            "核对原生窗口导图，保留当前末场。"
        } else {
            "核对守恒、收敛性与报告完整度。"
        };
        let pal = self.pal;
        let mut request = false;
        egui::Frame::NONE
            .inner_margin(Margin::symmetric(12, 2))
            .show(ui, |ui| {
                panel(ui, pal, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("交付检查").strong().color(pal.text));
                        ui.colored_label(pal.muted, "本地核验");
                    });
                    ui.label(status);
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            if fields == 2 { pal.ok } else { pal.warn },
                            format!("原生云图 {fields} / 2"),
                        );
                        ui.colored_label(
                            if chart { pal.ok } else { pal.warn },
                            if chart {
                                "收敛曲线已验图"
                            } else {
                                "收敛曲线待核验"
                            },
                        );
                    });
                    ui.colored_label(pal.muted, hint);
                    ui.horizontal(|ui| {
                        if ui.small_button("查看验收").clicked() {
                            self.board.detail = 1;
                        }
                        request = ui
                            .small_button("填入核对要求")
                            .on_hover_text("仅填入对话输入框，不发送")
                            .clicked();
                    });
                });
            });
        if request {
            self.insert_example(format!(
                "请先只读检查当前案例。{hint}列出缺项及依据，不重算，不用离屏渲染替代原生图片。"
            ));
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, mode: LayoutMode) {
        let pal = self.pal;
        let home = if mode == LayoutMode::Desktop {
            View::Chat
        } else {
            View::Workbench
        };
        if nav(ui, pal, "＋  新建计算方案", "h:plans.new", false, true) {
            self.open_plans(true);
        }
        ui.add_space(10.);
        let desktop = mode == LayoutMode::Desktop;
        let home_active = self.view == View::Workbench || (desktop && self.view == View::Chat);
        if nav(
            ui,
            pal,
            "工作台",
            "h:widgets.nav.workbench",
            home_active,
            false,
        ) {
            self.navigate(home);
        }
        if !desktop
            && nav(
                ui,
                pal,
                "对话",
                "h:widgets.nav.chat",
                self.view == View::Chat,
                false,
            )
        {
            self.navigate(View::Chat);
        }
        for (view, label, id) in [
            (View::History, "历史案例", "h:widgets.nav.history"),
            (View::Plans, "方案草稿", "h:widgets.nav.plans"),
            (View::Results, "结果文件", "h:widgets.nav.results"),
            (
                View::Settings,
                if desktop { "软件设置" } else { "设置" },
                "h:widgets.nav.settings",
            ),
        ] {
            let current = self.view == view;
            if nav(ui, pal, label, id, current, false) {
                self.navigate(view);
            }
        }
        ui.add_space(6.);
        ui.separator();
        ui.horizontal(|ui| {
            ui.colored_label(pal.muted, "最近案例");
            if ui.small_button("刷新").clicked() {
                self.board.recent_workspace = None;
            }
        });
        self.poll_recent();
        let mut resume = None;
        ScrollArea::vertical()
            .id_salt("recent-cases")
            .show(ui, |ui| {
                for item in &self.board.recent {
                    let active = self.case_dir.as_ref() == Some(&item.dir);
                    let enabled =
                        !self.busy && self.history_job.is_none() && self.pending.is_empty();
                    ui.add_enabled_ui(enabled || active, |ui| {
                        let name = RichText::new(&item.name)
                            .color(if active { pal.accent } else { pal.text })
                            .size(11.5);
                        let resp = ui
                            .add(
                                egui::Label::new(name)
                                    .truncate()
                                    .sense(egui::Sense::click()),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .on_hover_text(format!(
                                "{} · {}\n点击继续此案例",
                                item.stamp, item.stage
                            ));
                        if resp.clicked() {
                            resume = Some((item.clone(), active));
                        }
                        ui.label(RichText::new(&item.stage).size(10.).color(pal.muted));
                    });
                    ui.add_space(3.);
                }
                if self.board.recent.is_empty() {
                    ui.colored_label(pal.muted, "暂无可继续的案例");
                }
            });
        if let Some((item, active)) = resume {
            if active {
                self.navigate(home);
            } else {
                self.resume_case(&item);
            }
        }
    }

    /// 与归档视图分开，避免最近列表覆盖历史页的筛选或删除确认。
    fn poll_recent(&mut self) {
        if self.board.recent_workspace.as_ref() != Some(&self.cfg.workspace) {
            self.board.recent.clear();
            let (tx, rx) = std::sync::mpsc::channel();
            let workspace = self.cfg.workspace.clone();
            self.board.recent_workspace = Some(workspace.clone());
            self.board.recent_rx = Some(rx);
            std::thread::spawn(move || {
                let items = crate::store::scan_cases(&workspace)
                    .into_iter()
                    .filter(|item| item.stage != "删除未完成")
                    .take(6)
                    .collect();
                let _ = tx.send(items);
            });
        }
        if let Some(rx) = &self.board.recent_rx {
            match rx.try_recv() {
                Ok(items) => {
                    self.board.recent = items;
                    self.board.recent_rx = None;
                }
                Err(TryRecvError::Disconnected) => self.board.recent_rx = None,
                Err(TryRecvError::Empty) => {}
            }
        }
    }

    fn dashboard(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let title = source_id(self.case_dir.as_deref()).unwrap_or_default();
        let name = if title.is_empty() {
            "仿真工作台".into()
        } else {
            crate::store::display_name(&title)
        };
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 158.).max(70.);
            ui.allocate_ui_with_layout(
                egui::vec2(w, 32.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(RichText::new(name).color(pal.text).size(18.).strong())
                            .truncate(),
                    )
                    .on_hover_text(&title);
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let solver = ui.button(RichText::new("TF-QFLUX  ▼").color(pal.accent));
                crate::harness::on(
                    "h:plans.choose",
                    crate::harness::Role::Button,
                    &solver,
                    "选择求解器",
                );
                if solver.on_hover_text("选择目标软件并起草独立方案").clicked() {
                    self.open_plans(true);
                }
                if ui
                    .add_enabled(!self.busy, egui::Button::new("刷新"))
                    .on_hover_text("重新核对本案例证据")
                    .clicked()
                {
                    self.board.reader.invalidate();
                }
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(if self.busy { pal.accent } else { pal.muted }, &self.stage);
            if self.busy {
                ui.colored_label(pal.muted, "任务执行中，结束后刷新验收记录");
                if ui
                    .add_enabled(!self.stopping, egui::Button::new("停止"))
                    .clicked()
                {
                    self.stop();
                }
            } else if let Some(data) = &self.board.reader.data {
                ui.colored_label(pal.muted, format!("只读快照 · {}", data.read_at));
            } else if self.case_dir.is_some() {
                if let Some(msg) = &self.board.reader.error {
                    ui.colored_label(pal.warn, msg);
                } else {
                    ui.spinner();
                    ui.colored_label(pal.muted, "正在核验案例文件");
                }
            } else {
                ui.colored_label(pal.muted, "从助手开始新任务，或继续历史案例");
            }
        });
        self.stage_bar(ui);
        let height = (ui.available_height() - 425.).clamp(168., 455.);
        ScrollArea::vertical()
            .id_salt(("workbench", &title))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.case_dir.is_none() {
                    self.welcome(ui);
                } else {
                    panel(ui, pal, |ui| self.board.gallery(ui, pal, height, self.busy));
                    ui.add_space(8.);
                    panel(ui, pal, |ui| self.details(ui));
                }
            });
    }

    fn welcome(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        panel(ui, pal, |ui| {
            ui.add_space(8.);
            ui.label(
                RichText::new("从哪里开始？")
                    .size(17.)
                    .strong()
                    .color(pal.text),
            );
            ui.label("在助手中描述需求或附加几何、网格、工程。当前可执行后端为 TF-QFLUX。");
            ui.add_space(8.);
            ui.horizontal_wrapped(|ui| {
                if ui.button("打开助手").clicked() {
                    self.navigate(View::Chat);
                    self.focus_input = true;
                }
                if ui.button("继续历史案例").clicked() {
                    self.navigate(View::History);
                }
                if ui.button("新建计算方案").clicked() {
                    self.open_plans(true);
                }
            });
            ui.add_space(8.);
        });
        ui.add_space(8.);
        panel(ui, pal, |ui| {
            ui.label(RichText::new("求解器与数据格式").strong().color(pal.text));
            for solver in crate::solver_catalog::catalog() {
                ui.separator();
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(pal.accent, solver.name());
                    ui.colored_label(pal.muted, solver.descriptor().format.as_str());
                    ui.label(solver.status());
                });
            }
        });
    }

    fn details(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        ui.horizontal_wrapped(|ui| {
            for (i, label) in ["工况参数", "验收记录", "结果文件"].iter().enumerate() {
                if ui
                    .selectable_label(self.board.detail == i, *label)
                    .clicked()
                {
                    if i == 2 {
                        self.navigate(View::Results);
                    } else {
                        self.board.detail = i;
                    }
                }
            }
        });
        ui.separator();
        if let Some(data) = &self.board.reader.data {
            if self.board.detail == 0 {
                conditions(ui, pal, data);
            } else {
                checks(ui, pal, data);
            }
        } else {
            ui.colored_label(pal.muted, "暂无当前案例的已核验快照");
        }
        if self.board.detail == 1 {
            ui.add_space(6.);
            if ui.button("打开预检、报告与复现卡").clicked() {
                self.navigate(View::Results);
            }
        }
    }
}

fn tabs(ui: &mut Ui, index: &mut usize) {
    ui.horizontal_wrapped(|ui| {
        for (i, name) in TABS.iter().enumerate() {
            let resp = ui.selectable_label(*index == i, *name);
            crate::harness::on(
                &format!("h:workbench.chart.{i}"),
                crate::harness::Role::Radio,
                &resp,
                name,
            );
            if resp.clicked() {
                *index = i;
            }
        }
    });
}

impl Board {
    fn gallery(&mut self, ui: &mut Ui, pal: Palette, height: f32, busy: bool) {
        let before = self.chart;
        tabs(ui, &mut self.chart);
        if before != self.chart {
            self.zoom = false;
        }
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(ui.available_width(), height),
            egui::Sense::hover(),
        );
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 8, pal.bg);
        let empty = |msg: &str| {
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                msg,
                FontId::proportional(12.),
                pal.muted,
            );
        };
        let Some(data) = &mut self.reader.data else {
            empty(if busy {
                "任务进行中 · 暂不展示上轮结果"
            } else {
                "等待案例快照"
            });
            return;
        };
        if self.chart == 0 {
            if let Some(mesh) = &data.surface {
                for i in 1..(rect.width() / 28.) as usize {
                    painter.vline(
                        rect.left() + i as f32 * 28.,
                        rect.y_range(),
                        Stroke::new(0.6_f32, pal.stroke),
                    );
                }
                for i in 1..(rect.height() / 28.) as usize {
                    painter.hline(
                        rect.x_range(),
                        rect.top() + i as f32 * 28.,
                        Stroke::new(0.6_f32, pal.stroke),
                    );
                }
                mesh.paint(&painter, rect.shrink(18.), pal, self.axis);
                ui.horizontal_wrapped(|ui| {
                    for (i, label) in ["轴测", "XY", "YZ", "XZ"].iter().enumerate() {
                        ui.selectable_value(&mut self.axis, i, *label);
                    }
                    ui.colored_label(
                        pal.muted,
                        if mesh.sampled {
                            "表面线框 · 抽样"
                        } else {
                            "表面线框"
                        },
                    );
                });
                ui.add(
                    egui::Label::new(
                        RichText::new(format!(
                            "网格文件：{} · 仅供预览，不代表求解输入已验收",
                            mesh.file
                        ))
                        .size(10.5)
                        .color(pal.muted),
                    )
                    .truncate(),
                )
                .on_hover_text(&mesh.file);
            } else {
                empty("暂无可预览的表面网格");
                ui.colored_label(pal.muted,"仅预览 02_mesh 内唯一的小型 MSH 2.x ASCII 三角形或四边形表面，其他格式仍可使用原流程。");
            }
        } else if let Some(pic) = data
            .pictures
            .iter_mut()
            .find(|pic| pic.file == FILES[self.chart])
        {
            let tex = pic.texture(ui.ctx());
            let scale = rect.width() / tex.size_vec2().x;
            let size = tex.size_vec2() * scale.min(rect.height() / tex.size_vec2().y);
            let target = egui::Rect::from_center_size(rect.center(), size);
            painter.image(
                tex.id(),
                target,
                egui::Rect::from_min_max(egui::pos2(0., 0.), egui::pos2(1., 1.)),
                Color32::WHITE,
            );
            let click = ui.interact(
                rect,
                ui.id().with("native-image-zoom"),
                egui::Sense::click(),
            );
            if click
                .on_hover_cursor(egui::CursorIcon::ZoomIn)
                .on_hover_text("放大查看原生图片")
                .clicked()
            {
                self.zoom = true;
            }
            if self.zoom {
                let result =
                    egui::Modal::new(egui::Id::new("verified-preview")).show(ui.ctx(), |ui| {
                        let max = ui.ctx().screen_rect().size() * 0.9 - egui::vec2(18., 62.);
                        let size = tex.size_vec2();
                        ui.image((tex.id(), size * (max.x / size.x).min(max.y / size.y)));
                        ui.button("关闭预览").clicked()
                    });
                if result.should_close() || result.inner {
                    self.zoom = false;
                }
            }
            let caption = format!(
                "{} · TF-QFLUX 原生窗口 · SHA-256 {}",
                pic.title,
                &pic.hash[..12]
            );
            ui.add(egui::Label::new(RichText::new(caption).size(11.).color(pal.ok)).truncate())
                .on_hover_text(&pic.hash);
        } else {
            empty("缺少可核验的原生窗口图");
            ui.colored_label(
                pal.warn,
                "未导出、图像空白或来源不符。请核对当前末场和窗口，不补画、不沿用旧图。",
            );
        }
        ui.separator();
        let cells = data.mesh["cells"]
            .as_u64()
            .or_else(|| data.setup["mesh"]["cells"].as_u64());
        let numbers = [
            ("网格单元", integer(cells)),
            ("末步", integer(data.monitors["iteration"].as_u64())),
            ("静压差", number(&data.monitors["pressure_drop"], " Pa")),
            ("质量不平衡", number(&data.monitors["imbalance_pct"], " %")),
        ];
        matrix(
            ui,
            pal,
            &numbers,
            if ui.available_width() > 490. { 4 } else { 2 },
        );
    }
}

fn integer(v: Option<u64>) -> String {
    v.map_or_else(|| "—".into(), |n| n.to_string())
}
fn number(v: &serde_json::Value, unit: &str) -> String {
    v.as_f64().map_or_else(
        || "—".into(),
        |v| {
            if v.abs() >= 1e5 || (v.abs() < 0.001 && v != 0.) {
                format!("{v:.4e}{unit}")
            } else {
                format!(
                    "{}{unit}",
                    format!("{v:.5}")
                        .trim_end_matches('0')
                        .trim_end_matches('.')
                )
            }
        },
    )
}

fn matrix(ui: &mut Ui, pal: Palette, values: &[(&str, String)], cols: usize) {
    for row in values.chunks(cols) {
        ui.columns(cols, |uis| {
            for (col, (key, value)) in uis.iter_mut().zip(row) {
                col.label(RichText::new(*key).size(10.5).color(pal.muted));
                col.add(
                    egui::Label::new(RichText::new(value).size(13.).strong().color(pal.text))
                        .truncate(),
                )
                .on_hover_text(value);
            }
        });
        ui.add_space(3.);
    }
}

fn conditions(ui: &mut Ui, pal: Palette, data: &Snapshot) {
    let s = &data.setup;
    let physics = &s["physics"];
    let model = match s["model"].as_str() {
        Some("steady_laminar") => "稳态层流",
        Some(other) => other,
        None => "—",
    };
    let mut vals = vec![
        ("物理模型", model.into()),
        ("密度", number(&physics["density_kg_m3"], " kg/m³")),
        ("动力黏度", number(&physics["viscosity_Pa_s"], " Pa·s")),
        (
            "最大迭代步",
            integer(s["solver"]["max_iterations"].as_u64()),
        ),
        ("残差目标", number(&s["solver"]["residual_limit"], "")),
        ("计算核数", integer(s["solver"]["cores"].as_u64())),
    ];
    if !s["rpm"].is_null() {
        vals.push(("转速", number(&s["rpm"], " RPM")));
    }
    if !physics["inlet_velocity"].is_null() {
        vals.push(("入口速度", number(&physics["inlet_velocity"], " m/s")));
        vals.push((
            "出口表压",
            number(&physics["outlet_gauge_pressure_Pa"], " Pa"),
        ));
    }
    matrix(
        ui,
        pal,
        &vals,
        if ui.available_width() >= 495. { 3 } else { 2 },
    );
    ui.colored_label(pal.muted, "来自案例的设置记录，未记录项显示为 —。");
}

fn checks(ui: &mut Ui, pal: Palette, data: &Snapshot) {
    let fields = data
        .pictures
        .iter()
        .filter(|p| p.file != "residual.png")
        .count();
    let chart = data.pictures.iter().any(|p| p.file == "residual.png");
    for (label, state) in [
        ("最近一次预检", data.gate),
        (
            "末场与监测量同步",
            (!data.monitors.is_null()).then_some(true),
        ),
        ("四项末步残差达到目标", data.residuals_met()),
        ("速度与压力原生云图", (fields == 2).then_some(true)),
        ("原生收敛曲线", chart.then_some(true)),
    ] {
        let (text, color) = match state {
            Some(true) => ("通过", pal.ok),
            Some(false) => ("未通过", pal.err),
            None => ("缺少证据", pal.warn),
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(label);
            ui.colored_label(color, text);
        });
    }
    let residuals = &data.monitors["residuals"];
    if !residuals.is_null() {
        let vals =
            ["continuity", "U.x", "U.y", "U.z"].map(|key| (key, number(&residuals[key], "")));
        matrix(ui, pal, &vals, 2);
    }
    ui.colored_label(pal.muted, "单项验收不代表整案收敛或报告完整。");
}

#[test]
fn iconic_frame_never_becomes_a_floating_navigation_target() {
    let (mut app, _rx, _tx) = super::tests::fixture();
    let ctx = super::tests::context();
    app.input = "保留未发送内容".into();
    app.board.mode = LayoutMode::Split;
    app.view = View::Workbench;
    for (w, h, paused) in [(159.1875, 27.1875, true), (880., 720., false)] {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(w,h))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            assert_eq!(layout_suspended(ctx), paused);
            egui::CentralPanel::default().show(ctx, |ui| { app.screen(ui, ctx); });
        });
        assert_eq!(app.board.mode, LayoutMode::Split);
        assert!(app.view == View::Workbench && !app.collapsed);
        assert_eq!(app.input, "保留未发送内容");
    }
}
