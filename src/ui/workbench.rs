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
    pub(super) flow: super::flow_panel::Panel,
    catalog: studio::Catalogue,
    pub(super) page: usize,
    pub(super) browser: projects::Browser,
    chat_cases: bool,
    initial_read: bool,
    star: super::star_panel::Panel,
    pub reader: Reader,
    pub restore_maximized: bool,
    mode: LayoutMode,
    pub chart: usize,
    zoom: bool,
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
    use widgets::NavIcon;
    let icon = match label {
        "对话" => NavIcon::Chat,
        "项目" => NavIcon::History,
        "设置" => NavIcon::Settings,
        _ => NavIcon::Progress,
    };
    let (rect, r) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 36.), egui::Sense::click());
    let r = r.on_hover_cursor(egui::CursorIcon::PointingHand);
    let (color, bg) = if primary {
        (pal.on_accent, pal.accent)
    } else if selected {
        (pal.accent, pal.accent_soft)
    } else if r.hovered() {
        (pal.accent, pal.card)
    } else {
        (pal.text, Color32::TRANSPARENT)
    };
    let p = ui.painter();
    p.rect_filled(rect, 7., bg);
    let pos = egui::pos2(rect.left() + 21., rect.center().y);
    if !primary {
        widgets::nav_icon(
            p,
            egui::Rect::from_center_size(pos, Vec2::splat(16.)),
            color,
            icon,
        );
    }
    p.text(
        if primary {
            rect.center()
        } else {
            pos + egui::vec2(19., 0.)
        },
        if primary {
            egui::Align2::CENTER_CENTER
        } else {
            egui::Align2::LEFT_CENTER
        },
        label,
        egui::FontId::proportional(13.5),
        color,
    );
    crate::harness::on(id, crate::harness::Role::Button, &r, label);
    r.clicked()
}

impl App {
    pub(super) fn case_changed(&mut self) {
        self.board.flow.changed_case();
        self.board.star.changed_case();
        self.board.reader.invalidate();
        self.board.zoom = false;
        self.board.chart = 0;
        self.board.page = 0;
        self.board.axis = 0;
        self.board.recent_workspace = None;
        self.evidence = None;
        self.result_files.clear();
        self.reset_job_panel();
        self.output_viewer = Default::default();
    }

    /// 统一处理入口副作用。切换布局不触发 resume，不改未发送文本。
    pub(super) fn navigate(&mut self, target: View) {
        if target == View::History {
            self.board.chat_cases = false;
            self.board
                .browser
                .enter(self.board.flow.plan["plan"]["root"].as_str());
        }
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
        if !self.board.initial_read {
            self.board.initial_read = true;
            if let Ok(s) = std::env::var("QAGENT_OPEN_MISSION") {
                if std::path::Path::new(&s).is_absolute()
                    && !self.board.flow.editing()
                    && self.case_dir.is_none()
                {
                    self.board.flow.inspect_at(s);
                }
            }
        }
        self.board.flow.poll(ui, &self.cfg.qflux.root);
        self.board.star.poll(ui);
        if std::mem::take(&mut self.board.flow.dirty_index) {
            self.board.catalog.refresh();
            self.board.browser.reset_preview();
        }
        if mode != LayoutMode::Floating
            || matches!(self.view, View::History | View::Library | View::Results)
        {
            self.board.catalog.poll(ui);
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
                        .frame(egui::Frame::NONE.fill(pal.card))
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
                                        if self.board.flow.active() {
                                            ui.colored_label(
                                                pal.muted,
                                                studio::solver(&self.board.flow.plan["solver"]),
                                            );
                                        }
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
                            if self.board.flow.active() && !self.board.flow.busy() {
                                egui::Frame::NONE
                                    .inner_margin(Margin::symmetric(14, 4))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            for (chat, name) in
                                                [(false, "决策记录"), (true, "对话")]
                                            {
                                                let r = ui.selectable_label(
                                                    self.board.flow.assistant_chat == chat,
                                                    name,
                                                );
                                                crate::harness::on(
                                                    if chat {
                                                        "h:studio.chat"
                                                    } else {
                                                        "h:studio.decisions"
                                                    },
                                                    crate::harness::Role::Button,
                                                    &r,
                                                    name,
                                                );
                                                if r.clicked() {
                                                    self.board.flow.assistant_chat = chat;
                                                }
                                            }
                                        });
                                    });
                            }
                            if self.board.flow.busy() && !self.busy {
                                egui::Frame::NONE
                                    .inner_margin(Margin::symmetric(17, 14))
                                    .show(ui, |ui| {
                                        studio::live(
                                            ui,
                                            pal,
                                            &self.board.flow,
                                            &mut self.board.page,
                                        )
                                    });
                            } else if self.board.flow.active() && !self.board.flow.assistant_chat {
                                egui::TopBottomPanel::bottom("engineering-answers")
                                    .resizable(false)
                                    .frame(
                                        egui::Frame::NONE
                                            .fill(pal.card)
                                            .inner_margin(Margin::symmetric(14, 8)),
                                    )
                                    .show_inside(ui, |ui| {
                                        studio::questions(ui, pal, &mut self.board.flow)
                                    });
                                egui::Frame::NONE
                                    .inner_margin(Margin::symmetric(15, 8))
                                    .show(ui, |ui| {
                                        ScrollArea::vertical()
                                            .id_salt((
                                                "advisor-record",
                                                self.board.flow.plan["plan"]["root"].as_str(),
                                            ))
                                            .show(ui, |ui| {
                                                studio::advisor(
                                                    ui,
                                                    pal,
                                                    &self.board.flow.plan,
                                                    &mut self.board.page,
                                                    false,
                                                )
                                            });
                                    });
                            } else {
                                if !self.board.flow.active() {
                                    if !self.board.flow.editing() {
                                        self.advisor_summary(ui);
                                    }
                                } else {
                                    ui.weak("  对话工作区与已核验工程独立，消息不改写回执。");
                                }
                                example = self.chat_panel(ui, ctx);
                            }
                        });
                }
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(16, 8))
                    .show(ui, |ui| self.dashboard(ui));
            }
            View::Library => {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(20, 16))
                    .show(ui, |ui| {
                        if ui.button("‹ 返回项目").clicked() {
                            self.navigate(View::History);
                        }
                        self.browse(ui, mode, true);
                    });
            }
            View::Plans => {
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(16, 8))
                    .show(ui, |ui| self.plans_ui(ui));
            }
            View::History => {
                if self.board.chat_cases {
                    egui::Frame::NONE
                        .inner_margin(Margin::symmetric(12, 6))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                if ui.button("‹ 项目").clicked() {
                                    self.board.chat_cases = false;
                                }
                                ui.heading("对话案例");
                            });
                            ui.separator();
                            self.history_ui(ui);
                        });
                } else {
                    self.project_browser(ui, mode);
                }
            }
            View::Results => {
                if self.prev_view != View::Results {
                    self.refresh_jobs(true);
                }
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(16, 8))
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.heading("作业管理");
                            if ui
                                .button(if self.board.flow.busy() {
                                    "查看运行中的智能任务"
                                } else {
                                    "返回项目"
                                })
                                .clicked()
                            {
                                if self.board.flow.busy() {
                                    self.navigate(if mode == LayoutMode::Desktop {
                                        View::Chat
                                    } else {
                                        View::Workbench
                                    });
                                } else {
                                    self.navigate(View::History);
                                }
                            }
                        });
                        self.results_ui(ui);
                    });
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
                            self.board.page = 4;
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
        egui::TopBottomPanel::bottom("workspace-settings")
            .resizable(false)
            .exact_height(48.)
            .frame(egui::Frame::NONE.fill(pal.panel))
            .show_inside(ui, |ui| {
                ui.separator();
                if nav(
                    ui,
                    pal,
                    "设置",
                    "h:widgets.nav.settings",
                    self.view == View::Settings,
                    false,
                ) {
                    self.navigate(View::Settings);
                }
            });
        if ui
            .add_enabled_ui(!self.board.flow.busy(), |ui| {
                nav(ui, pal, "＋   新建任务", "h:studio.new", false, true)
            })
            .inner
        {
            self.navigate(home);
            self.board.page = 0;
            self.board.flow.new_task();
        }
        ui.add_space(14.);
        if nav(
            ui,
            pal,
            "工作台",
            "h:widgets.nav.workbench",
            matches!(self.view, View::Chat | View::Workbench),
            false,
        ) {
            self.navigate(home);
        }
        if nav(
            ui,
            pal,
            "项目",
            "h:widgets.nav.history",
            matches!(
                self.view,
                View::History | View::Plans | View::Results | View::Library
            ),
            false,
        ) {
            self.navigate(View::History);
        }
        if !matches!(self.view, View::Chat | View::Workbench) {
            return;
        }
        ui.add_space(12.);
        ui.separator();
        ui.add_space(6.);
        ui.horizontal(|ui| {
            ui.colored_label(pal.muted, "最近项目");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let r = ui.small_button("＋ 草稿");
                crate::harness::on(
                    "h:plans.new",
                    crate::harness::Role::Button,
                    &r,
                    "新建计算方案",
                );
                if r.clicked() {
                    self.open_plans(true);
                }
            });
        });
        ui.add_space(6.);
        self.poll_recent();
        let mut resume = None;
        let mut inspect = None;
        ScrollArea::vertical()
            .id_salt("recent-cases")
            .show(ui, |ui| {
                let enabled = !self.busy && !self.board.flow.busy() && !self.board.star.busy();
                inspect = self
                    .board
                    .catalog
                    .recent(ui, pal, &self.board.flow.plan, enabled);
                for item in &self.board.recent {
                    let active = self.case_dir.as_ref() == Some(&item.dir);
                    let enabled = enabled && self.history_job.is_none() && self.pending.is_empty();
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
                if ui.small_button("刷新列表").clicked() {
                    self.board.recent_workspace = None;
                    self.board.catalog.refresh();
                }
            });
        if let Some(p) = inspect {
            self.open_project(home, p);
        }
        if let Some((item, active)) = resume {
            if active {
                if !self.board.flow.busy() {
                    self.board.flow.changed_case();
                    self.board.page = 0;
                }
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

    fn open_project(&mut self, home: View, path: String) {
        if self.board.flow.busy() || self.board.star.busy() || self.busy {
            return;
        }
        self.navigate(home);
        self.board.page = 0;
        self.board.flow.inspect_at(path);
    }
    fn browse(&mut self, ui: &mut Ui, mode: LayoutMode, library: bool) {
        let enabled = !self.busy && !self.board.flow.busy() && !self.board.star.busy();
        if let Some(p) = self.board.catalog.list(ui, self.pal, library, enabled) {
            self.open_project(
                if mode == LayoutMode::Desktop {
                    View::Chat
                } else {
                    View::Workbench
                },
                p,
            );
        }
    }
    fn project_browser(&mut self, ui: &mut Ui, mode: LayoutMode) {
        use projects::Action;
        let home = if mode == LayoutMode::Desktop {
            View::Chat
        } else {
            View::Workbench
        };
        let enabled = !self.busy && !self.board.flow.busy() && !self.board.star.busy();
        let flow = &self.board.flow;
        let activity = flow
            .activity
            .map(|fallback| flow.steps.last().copied().unwrap_or(fallback))
            .or_else(|| self.board.star.busy().then_some("STAR-CCM+ 正在处理"))
            .or_else(|| self.busy.then_some("对话任务正在处理"));
        let next = self
            .board
            .browser
            .show(ui, self.pal, &self.board.catalog, activity, enabled);
        match next {
            Some(Action::Open(path)) => self.open_project(home, path),
            Some(Action::Navigate(v)) => self.navigate(v),
            Some(Action::ChatCases) => {
                self.refresh_history();
                self.board.chat_cases = true;
            }
            Some(Action::Refresh) => {
                self.board.browser.reset_preview();
                self.board.catalog.refresh();
            }
            Some(Action::Current) => {
                if self.board.star.busy() {
                    self.board.page = 0;
                }
                self.navigate(if self.busy && !self.board.flow.busy() {
                    View::Chat
                } else {
                    home
                });
            }
            Some(Action::Revise(hint)) if enabled => {
                self.board.flow.correction(hint);
                self.board.page = 0;
                self.navigate(home);
            }
            _ => {}
        }
    }

    fn dashboard(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let active = self.board.flow.active();
        let legacy = self.case_dir.is_some() && !self.board.flow.editing();
        let title = if active {
            self.board.flow.plan["plan"]["root"]
                .as_str()
                .unwrap_or_default()
                .to_owned()
        } else if legacy {
            source_id(self.case_dir.as_deref()).unwrap_or_default()
        } else {
            String::new()
        };
        let name = if active {
            studio::project_title(&title, &self.board.flow.plan["plan"]["request"])
        } else if !title.is_empty() {
            crate::store::display_name(&title)
        } else if self.board.flow.busy() {
            "正在处理工程".into()
        } else {
            "仿真工作台".into()
        };
        let compact = ui.available_width() < 490.;
        ui.horizontal(|ui| {
            let w = (ui.available_width() - if compact { 127. } else { 192. }).max(70.);
            ui.allocate_ui_with_layout(
                egui::vec2(w, 34.),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&name)
                                .color(pal.text)
                                .size(if compact { 16. } else { 19. })
                                .strong(),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&title);
                    if active && !compact && ui.available_width() > 101. {
                        ui.colored_label(
                            pal.accent,
                            studio::solver(&self.board.flow.plan["solver"]),
                        );
                    }
                },
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let intake = ui.add_enabled(
                    !self.board.flow.busy(),
                    egui::Button::new(if self.board.flow.intake {
                        "收起"
                    } else if compact {
                        "打开"
                    } else {
                        "打开工程"
                    }),
                );
                crate::harness::on(
                    "h:flow.open",
                    crate::harness::Role::Button,
                    &intake,
                    "工程检查",
                );
                if intake.clicked() {
                    self.board.flow.toggle();
                    if !self.board.flow.active() {
                        self.board.page = 0;
                    }
                }
                let b = ui.button(if compact { "方案" } else { "起草方案" });
                crate::harness::on(
                    "h:plans.choose",
                    crate::harness::Role::Button,
                    &b,
                    "选择求解器",
                );
                if b.clicked() {
                    self.open_plans(true);
                }
            });
        });
        if self.board.flow.complete() {
            self.board.flow.receipt_bar(ui, pal);
        }
        if legacy || self.busy {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(pal.muted, &self.stage);
                if self.busy {
                    if ui
                        .add_enabled(!self.stopping, egui::Button::new("停止"))
                        .clicked()
                    {
                        self.stop();
                    }
                } else {
                    if let Some(data) = &self.board.reader.data {
                        ui.weak(format!("快照 · {}", data.read_at));
                    } else if let Some(msg) = &self.board.reader.error {
                        ui.colored_label(pal.warn, msg);
                    } else {
                        ui.spinner();
                    }
                    if ui.small_button("刷新").clicked() {
                        self.board.reader.invalidate();
                    }
                }
            });
            if legacy {
                self.stage_bar(ui);
            }
        }
        if let Some(page) = ui
            .add_enabled_ui(active || !self.board.flow.busy(), |ui| {
                studio::tabs(ui, pal, self.board.page)
            })
            .inner
        {
            self.board.page = page;
            if legacy {
                self.board.chart = match page {
                    1 => 0,
                    3 => 3,
                    4 => 1,
                    _ => self.board.chart,
                };
            }
        }
        let page = self.board.page;
        let height = ui.available_height();
        ScrollArea::vertical()
            .id_salt(("workbench", &title, page))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add_space(6.);
                if self.board.flow.editing()
                    && (!self.board.flow.complete() || self.board.flow.intake)
                {
                    panel(ui, pal, |ui| {
                        self.board.flow.show(
                            ui,
                            self.case_dir.as_deref(),
                            self.busy || self.board.star.busy(),
                        )
                    });
                    ui.add_space(8.);
                }
                if self.board.flow.active() {
                    studio::project(
                        ui,
                        pal,
                        &mut self.board.flow,
                        &mut self.board.page,
                        height,
                        self.view != View::Chat,
                    );
                } else if !self.board.flow.editing() {
                    if page == 0 || page == 2 || self.board.star.busy() {
                        self.board.star.show(
                            ui,
                            self.case_dir.as_deref(),
                            self.busy || self.board.flow.busy(),
                        );
                        ui.add_space(8.);
                    }
                    if self.case_dir.is_none() {
                        self.welcome(ui);
                    } else {
                        if page != 2 {
                            panel(ui, pal, |ui| {
                                self.board.gallery(
                                    ui,
                                    pal,
                                    (height - 180.).clamp(168., 455.),
                                    self.busy,
                                )
                            });
                            ui.add_space(8.);
                        }
                        if matches!(page, 0 | 2 | 4) {
                            panel(ui, pal, |ui| {
                                if let Some(data) = &self.board.reader.data {
                                    if page == 4 {
                                        checks(ui, pal, data);
                                    } else {
                                        conditions(ui, pal, data);
                                    }
                                } else {
                                    ui.colored_label(pal.muted, "暂无当前案例的已核验快照");
                                }
                                if page == 4 && ui.button("打开预检、报告与复现卡").clicked()
                                {
                                    self.navigate(View::Results);
                                }
                            });
                        }
                    }
                }
            });
    }
    fn welcome(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        panel(ui, pal, |ui| {
            ui.add_space(6.);
            let (title,note)=match self.board.page{
                1=>("还没有网格","打开已核验的任务，查看表面、剖切和中截面。"),
                2=>("从需求生成工况","选取源文件并描述流体、方向、边界与迭代预算。确认方案后才会提交。"),
                3=>("暂无监控数据","从项目打开计算回执，查看残差采样与守恒检查。"),
                4=>("暂无已核验结果","打开工程目录核验末场、诊断记录与中文报告。"),
                _=>("从一项仿真需求开始","选择 STEP、QFX 或 SIM 文件。Agent 先检查输入和求解器能力，再生成供你确认的方案。"),
            };
            ui.label(RichText::new(title).size(18.).strong().color(pal.text));
            ui.add_space(4.);
            ui.colored_label(pal.muted, note);
            ui.add_space(10.);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("新建智能任务").color(pal.on_accent))
                            .fill(pal.accent),
                    )
                    .clicked()
                {
                    self.board.flow.new_task();
                }
                if ui.button("浏览项目").clicked() {
                    self.navigate(View::History);
                }
                if ui.button("打开对话").clicked() {
                    self.navigate(View::Chat);
                    self.focus_input = true;
                }
            });
            ui.add_space(6.);
        });
        ui.add_space(10.);
        panel(ui, pal, |ui| {
            ui.label(RichText::new("工程流程").strong().color(pal.text));
            ui.add_space(5.);
            for (i, (k, v)) in [
                ("需求与选型", "根据工况和已安装软件选择 QFlux 或 STAR-CCM+"),
                ("建模与检查", "核验几何、网格和边界，匹配本机修复经验"),
                ("求解与交付", "确认后计算，重开原生工程，核对末场并生成报告"),
            ]
            .iter()
            .enumerate()
            {
                ui.horizontal(|ui| {
                    ui.colored_label(pal.accent, format!("0{}", i + 1));
                    ui.label(RichText::new(*k).strong().color(pal.text));
                });
                ui.colored_label(pal.muted, *v);
                ui.add_space(6.);
            }
            ui.collapsing("查看求解器与格式支持", |ui| {
                for solver in crate::solver_catalog::catalog() {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(pal.accent, solver.name());
                        ui.label(solver.descriptor().format.as_str());
                        ui.label(solver.status());
                    });
                }
            });
        });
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
pub(super) fn number(v: &serde_json::Value, unit: &str) -> String {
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

pub(super) fn matrix(ui: &mut Ui, pal: Palette, values: &[(&str, String)], cols: usize) {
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
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(w, h))),
            ..Default::default()
        };
        let _ = ctx.run(raw, |ctx| {
            assert_eq!(layout_suspended(ctx), paused);
            egui::CentralPanel::default().show(ctx, |ui| {
                app.screen(ui, ctx);
            });
        });
        assert_eq!(app.board.mode, LayoutMode::Split);
        assert!(app.view == View::Workbench && !app.collapsed);
        assert_eq!(app.input, "保留未发送内容");
    }
}
