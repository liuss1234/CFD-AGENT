//! 求解器目录、独立草稿和设置。改选目标从不更改当前案例、执行配置或已提交的任务。
use super::*;
use crate::solver_catalog::{self, catalog, Mode, Plan, Solver};

#[derive(Default)]
pub(super) struct Library {
    items: Vec<Plan>,
    editing: Option<Plan>,
    original: Option<Plan>,
    choosing: bool,
    message: Option<String>,
}

impl Library {
    pub fn folder() -> PathBuf {
        if crate::harness::active() {
            return std::env::temp_dir()
                .join("qflux-harness")
                .join(std::process::id().to_string())
                .join("solver-plans");
        }
        crate::config::Config::path().with_file_name("solver-plans")
    }

    pub fn reload(&mut self) {
        match Plan::list(&Library::folder()) {
            Ok((items, invalid)) => {
                self.items = items;
                self.message =
                    (invalid > 0).then(|| format!("{invalid} 份草稿无法识别，已原样保留。"));
            }
            Err(e) => self.message = Some(format!("读取草稿失败：{e:#}")),
        }
    }
}

fn pill(solver: Solver, pal: Palette) -> RichText {
    RichText::new(solver.status())
        .color(if solver.is_qflux() { pal.ok } else { pal.warn })
        .size(11.)
}

fn choice(ui: &mut Ui, solver: Solver, label: &str, active: bool) -> bool {
    let resp = ui.selectable_label(active, label);
    crate::harness::on(
        &format!("h:plans.target.{}", solver.descriptor().key),
        crate::harness::Role::Radio,
        &resp,
        label,
    );
    resp.clicked()
}

/// 所有字段只写入设置草稿；沿用设置页的保存、恢复和取消机制。
pub(super) fn profiles(ui: &mut Ui, cfg: &mut Config, pal: Palette) {
    ui.label(
        RichText::new("安装位置仅作记录，不授权启动程序，也不代表连接已通过。")
            .size(11.)
            .color(pal.muted),
    );
    for solver in catalog() {
        let spec = solver.descriptor();
        ui.push_id(solver.name(), |ui| {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(solver.name()).strong().color(pal.text));
                ui.label(pill(solver, pal));
                ui.colored_label(pal.muted, spec.format.as_str());
            });
            ui.colored_label(pal.muted, spec.bridge.as_str());
            if solver.is_qflux() {
                let path = cfg.qflux.root.trim();
                ui.add(
                    egui::Label::new(if path.is_empty() {
                        "在 QFLUX 卡片中设置安装目录"
                    } else {
                        path
                    })
                    .truncate(),
                )
                .on_hover_text(path);
            } else {
                let mut path = cfg
                    .solver_profiles
                    .get(solver.name())
                    .cloned()
                    .unwrap_or_default();
                let resp = ui.add(
                    TextEdit::singleline(&mut path)
                        .char_limit(2048)
                        .hint_text("安装目录或环境标识")
                        .desired_width(ui.available_width()),
                );
                crate::harness::on(
                    &format!("h:plans.profile.{}", spec.key),
                    crate::harness::Role::Input,
                    &resp,
                    solver.name(),
                );
                if resp.changed() {
                    // 配置合并会保留未提供的键，清空时要显式保存空字符串。
                    cfg.solver_profiles.insert(solver.name().into(), path);
                }
            }
        });
    }
}

impl App {
    pub(super) fn open_plans(&mut self, choose: bool) {
        if self.plans.editing.is_none() {
            self.plans.reload();
            self.plans.choosing = choose;
        } else if choose {
            self.toast("已恢复未保存的草稿。请先保存或取消编辑。".into(), false);
        }
        self.view = View::Plans;
    }

    pub(super) fn new_plan(&mut self, solver: Solver) {
        let steps = self
            .board
            .reader
            .data
            .as_ref()
            .and_then(run_view::Snapshot::iterations)
            .unwrap_or(300);
        let mut plan = Plan::new(
            self.case_dir.as_deref(),
            solver,
            self.cfg.qflux.cores,
            steps,
        );
        if solver.is_qflux() && !self.cfg.qflux.live_gui {
            plan.target.mode = Mode::Batch;
        }
        self.plans.original = None;
        self.plans.editing = Some(plan);
        self.plans.choosing = false;
        self.plans.message = None;
    }

    pub(super) fn plans_ui(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let editing = self.plans.editing.is_some();
        let choosing = self.plans.choosing;
        ui.horizontal(|ui| {
            ui.heading(if editing {
                "编辑计算方案"
            } else if choosing {
                "选择求解器"
            } else {
                "方案草稿"
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if editing {
                    let save = ui.button("保存草稿");
                    crate::harness::on(
                        "h:plans.save",
                        crate::harness::Role::Button,
                        &save,
                        "保存草稿",
                    );
                    if save.clicked() {
                        let draft = self.plans.editing.as_ref().unwrap();
                        match draft.save(&Library::folder(), self.plans.original.as_ref()) {
                            Ok(()) => {
                                self.plans.editing = None;
                                self.plans.original = None;
                                self.plans.reload();
                                self.toast(
                                    "已保存独立 JSON 草稿，未修改工程或提交求解。".into(),
                                    false,
                                );
                            }
                            Err(e) => self.plans.message = Some(format!("保存失败：{e:#}")),
                        }
                    }
                }
                if editing || choosing {
                    if ui.button("取消").clicked() {
                        self.plans.editing = None;
                        self.plans.original = None;
                        self.plans.choosing = false;
                        self.plans.reload();
                    }
                } else {
                    if ui.button("新建方案").clicked() {
                        self.open_plans(true);
                    }
                    if ui.button("刷新").clicked() {
                        self.plans.reload();
                    }
                }
            });
        });
        ui.separator();
        if let Some(message) = &self.plans.message {
            ui.colored_label(pal.warn, message);
        }
        let scroll_id = (
            "plan-body",
            self.plans.choosing,
            self.plans.editing.is_some(),
        );
        ScrollArea::vertical()
            .id_salt(scroll_id)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if let Some(draft) = &mut self.plans.editing {
                    editor(ui, pal, draft, &self.cfg);
                } else if self.plans.choosing {
                    let case = solver_catalog::source_id(self.case_dir.as_deref())
                        .unwrap_or_else(|| "未绑定案例".into());
                    ui.add(egui::Label::new(format!("来源：{case}")).truncate())
                        .on_hover_text(case);
                    ui.colored_label(
                        pal.muted,
                        "新建独立方案，不转换原工程、不继承结果、不提交计算。",
                    );
                    for solver in catalog() {
                        let spec = solver.descriptor();
                        ui.add_space(4.);
                        panel(ui, pal, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(RichText::new(solver.name()).strong().color(pal.text));
                                ui.label(pill(solver, pal));
                                ui.colored_label(pal.muted, spec.format.as_str());
                            });
                            ui.horizontal_wrapped(|ui| {
                                if choice(ui, solver, "选择", false) {
                                    self.new_plan(solver);
                                }
                                ui.colored_label(pal.muted, spec.bridge.as_str());
                            });
                        });
                    }
                } else {
                    self.plan_list(ui);
                }
            });
    }

    fn plan_list(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        ui.label("仅保存方案参数，不含求解结果。切换求解器不会更改当前 TF-QFLUX 会话。");
        if self.plans.items.is_empty() {
            ui.add_space(18.);
            ui.colored_label(pal.muted, "尚无草稿。点击“新建方案”选择求解器。");
            return;
        }
        if ui
            .button("打开 JSON 目录")
            .on_hover_text(Library::folder().display().to_string())
            .clicked()
        {
            if let Err(error) = crate::markdown::open_path(&Library::folder()) {
                self.toast(error, true);
            }
        }
        let current = self
            .case_dir
            .as_deref()
            .map(solver_catalog::Source::from_root);
        let mut edit = None;
        let mut prompt = None;
        for (i, item) in self.plans.items.iter().enumerate() {
            ui.add_space(5.);
            let t = &item.target;
            let solver = t.backend;
            ui.push_id(&item.id, |ui| {
                panel(ui, pal, |ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&item.name).color(pal.text).strong().size(14.),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&item.name);
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(pal.accent, solver.name());
                        ui.label(pill(t.backend, pal));
                        ui.label(format!(
                            "{} · {} · {} 核 · {} 步",
                            t.mode.label(),
                            t.option,
                            t.cores,
                            t.iterations
                        ));
                    });
                    let case = item
                        .source
                        .as_ref()
                        .map(|s| s.case_id.as_str())
                        .unwrap_or("未绑定案例");
                    ui.add(
                        egui::Label::new(RichText::new(format!("来源：{case}")).color(pal.muted))
                            .truncate(),
                    )
                    .on_hover_text(case);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("编辑").clicked() {
                            edit = Some(i);
                        }
                        if ui
                            .button("复制 JSON")
                            .on_hover_text(format!("{}.json", item.id))
                            .clicked()
                        {
                            if let Ok(text) = serde_json::to_string_pretty(item) {
                                ui.ctx().copy_text(text);
                            }
                        }
                        if t.backend.is_qflux() {
                            let enabled = current == item.source
                                && !self.busy
                                && self.pending.is_empty()
                                && self.history_job.is_none();
                            if ui
                                .add_enabled(enabled, egui::Button::new("填入助手"))
                                .on_disabled_hover_text("先回到来源案例并等待队列空闲")
                                .on_hover_text("仅追加参数到输入框，仍需手动发送")
                                .clicked()
                            {
                                prompt = Some(format!(
                                    "请先核对当前案例与以下 TF-QFLUX 方案的兼容性：\
                                     {}，{}，{} 核，最多 {} 步。仅检查，不修改工程或提交求解。",
                                    t.mode.label(),
                                    t.option,
                                    t.cores,
                                    t.iterations
                                ));
                            }
                        }
                    });
                });
            });
        }
        if let Some(i) = edit {
            self.plans.editing = Some(self.plans.items[i].clone());
            self.plans.original = self.plans.editing.clone();
            self.plans.message = None;
        }
        if let Some(text) = prompt {
            self.insert_example(text);
            self.navigate(View::Chat);
        }
    }
}

fn editor(ui: &mut Ui, pal: Palette, draft: &mut Plan, cfg: &Config) {
    let src = draft
        .source
        .as_ref()
        .map(|s| s.case_id.as_str())
        .unwrap_or("未绑定案例");
    ui.add(egui::Label::new(format!("来源：{src}")).truncate())
        .on_hover_text(src);
    ui.add_space(6.);
    panel(ui, pal, |ui| {
        ui.label(RichText::new("方案名称").strong().color(pal.text));
        ui.add(
            TextEdit::singleline(&mut draft.name)
                .char_limit(65)
                .desired_width(ui.available_width()),
        );
        ui.add_space(4.);
        ui.label(RichText::new("目标求解器").strong().color(pal.text));
        ui.horizontal_wrapped(|ui| {
            for solver in catalog() {
                if choice(ui, solver, solver.name(), solver == draft.target.backend) {
                    draft.switch(solver);
                }
            }
        });
        ui.separator();
        let t = &mut draft.target;
        let solver = t.backend;
        let spec = solver.descriptor();
        ui.horizontal_wrapped(|ui| {
            ui.label("运行方式");
            for &mode in &spec.modes {
                ui.selectable_value(&mut t.mode, mode, mode.label());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(spec.field.as_str());
            for option in &spec.options {
                ui.selectable_value(&mut t.option, option.to_owned(), option.as_str());
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("CPU 核数");
            ui.add(egui::DragValue::new(&mut t.cores).range(1..=solver_catalog::MAX_CORES));
            ui.label("最大迭代步");
            ui.add(egui::DragValue::new(&mut t.iterations).range(1..=solver_catalog::MAX_STEPS));
        });
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("兼容性提示").strong().color(pal.text));
            ui.label(pill(solver, pal));
            ui.colored_label(pal.muted, spec.format.as_str());
        });
        let path = if solver.is_qflux() {
            Some(&cfg.qflux.root)
        } else {
            cfg.solver_profiles.get(solver.name())
        };
        if let Some(p) = path.filter(|p| !p.is_empty()) {
            ui.add(egui::Label::new(format!("环境：{p}")).truncate())
                .on_hover_text(p);
        }
        ui.label(spec.note.as_str());
        if t.mode == Mode::Batch && spec.modes.contains(&Mode::Window) {
            ui.colored_label(pal.warn, "后台计算和原生窗口出图分开验收。");
        }
        ui.colored_label(
            pal.muted,
            "仅记录意图，参数需确认。报告只接受可核验的原生窗口图片。",
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafting_is_never_a_command_or_a_case_change() {
        let (mut app, commands, _) = super::super::tests::fixture();
        let root = PathBuf::from("case/20260508-1000_pipe");
        app.case_dir = Some(root.clone());
        app.input = "保留输入".into();
        app.busy = true;
        app.stage = "求解计算".into();
        app.result_files.push(root.join("result.dat"));
        app.new_plan(Solver::lookup("Fluent").unwrap());
        let draft = app.plans.editing.as_mut().unwrap();
        draft.switch(Solver::lookup("OpenFOAM").unwrap());
        let exported = serde_json::to_value(draft).unwrap();
        assert_eq!(exported["source"]["backend"], "TF-QFLUX");
        assert_eq!(exported["target"]["backend"], "OpenFOAM");
        assert!(exported.get("results").is_none() && exported.get("llm").is_none());
        assert!(!exported["executable"].as_bool().unwrap());
        assert_eq!(app.case_dir, Some(root));
        assert_eq!(app.stage, "求解计算");
        assert!(app.busy && !app.cancel.load(Ordering::SeqCst));
        assert_eq!(app.input, "保留输入");
        assert_eq!(app.result_files.len(), 1);
        assert!(commands.try_recv().is_err());
    }

    #[test]
    fn moving_to_another_case_drops_old_evidence_not_the_draft() {
        let (mut app, commands, _) = super::super::tests::fixture();
        app.case_dir = Some("case_a".into());
        app.new_plan(Solver::lookup("TF-QFLUX").unwrap());
        app.evidence = Some(evidence::EvidenceView::default());
        app.board.reader.data = Some(run_view::Snapshot::default());
        app.jobs_pending_stop = Some("previous".into());
        app.result_files.push(PathBuf::from("old.dat"));
        app.on_event(AgentEv::CaseDir("case_b".into()));
        assert!(app.evidence.is_none() && app.board.reader.data.is_none());
        assert!(app.result_files.is_empty() && app.jobs_pending_stop.is_none());
        let source = app.plans.editing.unwrap().source.unwrap();
        assert_eq!(source.case_id, "case_a");
        assert!(commands.try_recv().is_err());
    }
}
