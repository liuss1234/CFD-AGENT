//! 只展示 T01 已判定的状态。任务列表不根据退出码、文件时间或标题重新判定验收。
use super::*;

// 窄窗口下为下方原有预检、报告和结果文件预留空间。长编号在详情中完整显示。
const LIST_HEIGHT: f32 = 88.0;
const DETAIL_MIN: f32 = 146.0;
const DETAIL_MAX: f32 = 226.0;
const SHORT_ID: usize = 16;

pub(super) fn line(ui: &mut Ui, text: impl Into<String>, color: Color32) {
    ui.add(egui::Label::new(RichText::new(text).size(11.5).color(color)).wrap());
}

fn state_text(status: Execution) -> &'static str {
    match status {
        Execution::NotSent => "未发送",
        Execution::Submitted => "已提交",
        Execution::Queued => "排队中",
        Execution::Running => "求解中",
        Execution::CancelPending => "取消待确认",
        Execution::Ended => "已结束",
        Execution::Failed => "执行失败",
        Execution::TimedOut => "已超时",
        Execution::Cancelled => "已取消",
        Execution::ReviewRequired => "状态待核查",
    }
}

fn acceptance_text(acceptance: Acceptance) -> &'static str {
    match acceptance {
        Acceptance::Unverified => "未验收",
        Acceptance::GuiResultVerified => "结果已验收",
        Acceptance::BackgroundArtifactsVerified => "后台产物已核验",
        Acceptance::Conflict => "验收冲突",
        Acceptance::StarFieldVerified => "STAR 末场已重开核验",
    }
}

fn action_text(action: Next) -> &'static str {
    match action {
        Next::Refresh => "刷新状态",
        Next::InspectEvidence => "核查证据",
        Next::ViewResult => "查看结果",
    }
}

fn source(key: &Key) -> (&'static str, &str) {
    match &key.origin {
        Origin::Gui { operation_id, .. } => {
            ("原生窗口", operation_id.as_deref().unwrap_or("编号未知"))
        }
        Origin::Background { job_id } => ("本机后台", job_id),
        Origin::Star { job_id } => ("STAR-CCM+", job_id),
        Origin::Standalone => ("QSolver 文件", "原始输出"),
        Origin::Direct { run_id } => ("本机直算", run_id),
    }
}

fn summary(task: &Task) -> String {
    let (source, id) = source(&task.key);
    let short = if id.chars().count() > SHORT_ID {
        format!("{}…", id.chars().take(SHORT_ID - 1).collect::<String>())
    } else {
        id.to_string()
    };
    let problem = task.evidence.iter().find(|e| e.problem.is_some());
    let step = match task.iteration {
        Some(n) => format!("第 {n} 步"),
        None if problem.is_some() && task.residual_issue.is_some() => "残差缺失".into(),
        None if task.residual_issue == Some(task_view::ResidualIssue::Missing) => {
            "未找到有效残差".into()
        }
        None if task.residual_issue == Some(task_view::ResidualIssue::DifferentSteps) => {
            "末步不一致".into()
        }
        None if task.failure_hint.is_some() => "输入转换异常".into(),
        None if task.execution == Execution::ReviewRequired => "步号待核查".into(),
        None => "未提供步号".into(),
    };
    // 只展示这条任务的证据，优先显示问题文件；不以时间选择或绑定任务。
    let evidence = problem
        .or_else(|| {
            task.evidence
                .iter()
                .find(|ev| ev.file.ends_with("status.json"))
        })
        .or_else(|| task.evidence.first())
        .map(|ev| {
            let file = ev.file.file_name().unwrap_or_default().to_string_lossy();
            let time = modified(ev.modified_unix_ms);
            let short_time = time
                .split_once(' ')
                .map_or(time.as_str(), |(_, clock)| clock);
            let name = if file.chars().count() > 25 {
                format!("{}…", file.chars().take(24).collect::<String>())
            } else {
                file.into_owned()
            };
            format!("{name} {short_time}")
        })
        .unwrap_or_else(|| "无证据".into());
    format!(
        "{source} · {short}    {}  /  {}\n{step}  ·  {evidence}  ·  {}",
        state_text(task.execution),
        acceptance_text(task.acceptance),
        action_text(task.next)
    )
}

/// 文件修改时间只说明证据的新旧，不用它推测提交或结束时间。
fn modified(ms: Option<u64>) -> String {
    ms.and_then(|x| i64::try_from(x).ok())
        .and_then(chrono::DateTime::from_timestamp_millis)
        .map(|date| {
            date.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
        .unwrap_or_else(|| "时间未知".into())
}

/// 筛选只复用快照的下一步，不从状态字符串、时间或进程号另推验收结论。
#[derive(Default)]
pub(super) struct TaskFilter {
    next: Option<Next>,
    query: String,
    scroll_top: bool,
}

impl TaskFilter {
    fn active(&self) -> bool {
        self.next.is_some() || !self.query.is_empty()
    }

    fn matches(&self, task: &Task) -> bool {
        if self.next.is_some_and(|next| task.next != next) {
            return false;
        }
        let query = self.query.trim();
        if query.is_empty() {
            return true;
        }
        let query = query.to_ascii_lowercase();
        let contains = |s: &str| s.to_ascii_lowercase().contains(&query);
        match &task.key.origin {
            Origin::Background { job_id } => contains(job_id),
            Origin::Star { job_id } => contains("STAR-CCM+") || contains(job_id),
            Origin::Standalone => contains("原始输出"),
            Origin::Direct { run_id } => contains(run_id),
            Origin::Gui {
                run_id,
                operation_id,
                ..
            } => {
                run_id.as_deref().is_some_and(contains)
                    || operation_id.as_deref().is_some_and(contains)
                    || task
                        .verified_native_task
                        .is_some_and(|n| contains(&n.to_string()))
            }
        }
    }
}

impl TaskPanel {
    /// 保留完整身份仍可见的原选择；无匹配项时不能展示、核查或操作隐藏行。
    pub(super) fn select_visible(&mut self) {
        let mut rows = self.rows.iter().filter(|t| self.filter.matches(t));
        if !rows.clone().any(|t| Some(&t.key) == self.selected.as_ref()) {
            self.selected = rows.next().map(|t| t.key.clone());
            self.filter.scroll_top = true;
        }
    }
}

/// 只允许程序内置枚举、固定诊断和数字进入剪贴板。不复制回执、文件名或用户录入字段。
pub(super) fn review_summary(task: &Task, review: &task_view::ManualReview) -> String {
    let step = task
        .iteration
        .map_or_else(|| "未知".into(), |v| v.to_string());
    let mut summary = format!(
        "CFD Agent {} · {} · 本地快照\n执行：{}；验收：{}；步号：{}\n问题：{}\n{}",
        crate::VERSION,
        source(&task.key).0,
        state_text(task.execution),
        acceptance_text(task.acceptance),
        step,
        review.reason,
        review.next
    );
    if let Some(hint) = &task.failure_hint {
        summary.push('\n');
        summary.push_str(&hint.message());
    }
    summary
}

impl App {
    fn task_filters(&mut self, ui: &mut Ui) {
        let panel = &mut self.task_panel;
        if panel.rows.len() < 2 && !panel.filter.active() {
            return;
        }
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.;
            ui.spacing_mut().button_padding = Vec2::new(7., 4.);
            for (kind, title, hook, tip) in [
                (None, "全部", "all", "全部已读取的任务"),
                (
                    Some(Next::InspectEvidence),
                    "待核查",
                    "inspect",
                    "需查看原始证据，不能据此重投",
                ),
                (
                    Some(Next::Refresh),
                    "跟踪中",
                    "tracking",
                    "还需刷新状态，包括取消待确认",
                ),
                (
                    Some(Next::ViewResult),
                    "可查看",
                    "results",
                    "有可查看的结果，验收范围以详情为准",
                ),
            ] {
                let count = panel
                    .rows
                    .iter()
                    .filter(|t| kind.is_none_or(|k| t.next == k))
                    .count();
                let label = format!("{title} {count}");
                let response = ui
                    .selectable_label(panel.filter.next == kind, RichText::new(&label).size(12.))
                    .on_hover_text(tip);
                crate::harness::on(
                    &format!("h:chat.results.jobs.filter.{hook}"),
                    crate::harness::Role::Button,
                    &response,
                    &label,
                );
                if response.clicked() && panel.filter.next != kind {
                    panel.filter.next = kind;
                    changed = true;
                }
            }
            let query = ui.add(
                TextEdit::singleline(&mut panel.filter.query)
                    .id_salt(("task-query", &panel.case, &panel.review_root))
                    .hint_text("查任务号 / 运行号")
                    .char_limit(96)
                    .desired_width(152.),
            );
            crate::harness::on(
                "h:chat.results.jobs.query",
                crate::harness::Role::Input,
                &query,
                "查任务号 / 运行号",
            );
            changed |= query.changed();
            if panel.filter.active() && ui.small_button("清除筛选").clicked() {
                panel.filter = TaskFilter::default();
                changed = true;
            }
        });
        if changed {
            panel.filter.scroll_top = true;
            panel.select_visible();
            self.clear_job_offer();
            self.clear_inspection();
        }
    }

    pub(super) fn task_list(&mut self, ui: &mut Ui) {
        self.task_filters(ui);
        if self.task_panel.selected.is_none() {
            line(
                ui,
                "没有符合筛选条件的任务，请更换编号或清除筛选。",
                self.pal.muted,
            );
            return;
        }
        if ui.available_width() >= 800. && self.task_panel.rows.len() > 1 {
            let height = if self.reviewing_case() {
                (ui.available_height() - 44.).max(160.)
            } else {
                (ui.available_height() * 0.46).clamp(192., 320.)
            };
            ui.columns(2, |columns| {
                self.task_rows(&mut columns[0], height);
                self.selected_task(&mut columns[1], height - 14.);
            });
        } else {
            let external = self.reviewing_case();
            self.task_rows(
                ui,
                if external {
                    (ui.available_height() * 0.34).max(LIST_HEIGHT)
                } else {
                    LIST_HEIGHT
                },
            );
            let height = if external {
                (ui.available_height() - 56.).max(DETAIL_MIN)
            } else {
                (ui.available_height() * 0.40).clamp(DETAIL_MIN, DETAIL_MAX)
            };
            self.selected_task(ui, height);
        }
    }

    fn task_rows(&mut self, ui: &mut Ui, height: f32) {
        let pal = self.pal;
        let rows = self.task_panel.rows.clone();
        let id = ui.id().with(("task-list", self.task_panel.source()));
        let mut list = ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, true])
            .max_height(height);
        if std::mem::take(&mut self.task_panel.filter.scroll_top) {
            list = list.vertical_scroll_offset(0.);
        }
        list.show(ui, |ui| {
            // 留出滚动条宽度。行控件、详情和滚动位置都用完整身份，不使用显示短名。
            let width = (ui.available_width() - 10.).max(1.);
            for task in rows.iter() {
                if !self.task_panel.filter.matches(task) {
                    continue;
                }
                let key = &task.key;
                let active = self.task_panel.selected.as_ref() == Some(key);
                let color = if task.acceptance == Acceptance::Conflict
                    || matches!(
                        task.execution,
                        Execution::ReviewRequired | Execution::CancelPending
                    ) {
                    pal.warn
                } else if active {
                    pal.accent
                } else {
                    pal.text
                };
                let label = summary(task);
                let (heading, detail) = label.split_once('\n').unwrap_or((&label, ""));
                let mut text = egui::text::LayoutJob::default();
                text.append(
                    heading,
                    0.,
                    egui::TextFormat::simple(FontId::proportional(12.), color),
                );
                text.append(
                    &format!("\n{detail}"),
                    0.,
                    egui::TextFormat::simple(FontId::proportional(10.5), pal.muted),
                );
                let button = egui::Button::new(text)
                    .min_size(Vec2::new(width, 39.))
                    .wrap()
                    .fill(if active { pal.accent_soft } else { pal.card })
                    .stroke(Stroke::new(
                        1.0_f32,
                        if active { pal.accent } else { pal.stroke },
                    ))
                    .corner_radius(6);
                let response = ui
                    .push_id(key, |ui| {
                        ui.set_max_width(width);
                        ui.add(button)
                    })
                    .inner
                    .on_hover_text(task.note.unwrap_or("选择任务，查看详情与证据"));
                let hook = match &key.origin {
                    Origin::Gui { run_id, .. } => format!(
                        "h:chat.results.jobs.gui.{}",
                        run_id.as_deref().unwrap_or("unknown")
                    ),
                    Origin::Star { job_id } => format!("h:chat.results.jobs.star.{job_id}"),
                    Origin::Standalone => "h:chat.results.jobs.standalone".into(),
                    Origin::Direct { run_id } => format!("h:chat.results.jobs.direct.{run_id}"),
                    Origin::Background { job_id } => {
                        format!("h:chat.results.jobs.item.{job_id}")
                    }
                };
                crate::harness::on(&hook, crate::harness::Role::Button, &response, &label);
                if response.clicked() && !active {
                    self.select_task(key);
                }
            }
        });
    }

    fn selected_task(&mut self, ui: &mut Ui, height: f32) {
        let pal = self.pal;
        let rows = self.task_panel.rows.clone();
        let Some(task) = rows
            .iter()
            .find(|t| Some(&t.key) == self.task_panel.selected.as_ref())
        else {
            return;
        };
        let frame = egui::Frame::NONE
            .fill(pal.card)
            .corner_radius(8)
            .stroke(Stroke::new(1.0_f32, pal.stroke))
            .inner_margin(Margin::symmetric(10, 6));
        let width = (ui.available_width() - frame.total_margin().sum().x).max(1.);
        frame.show(ui, |ui| {
            ui.set_width(width);
            ScrollArea::vertical()
                .id_salt(("task-detail", &task.key))
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_max_width((ui.available_width() - 10.).max(1.));
                    ui.push_id(&task.key, |ui| self.task_detail(ui, task));
                });
        });
    }

    fn task_detail(&mut self, ui: &mut Ui, task: &Task) {
        let pal = self.pal;
        let (source, id) = source(&task.key);
        let progress = task
            .iteration
            .map(|n| format!("第 {n} 步"))
            .unwrap_or_else(|| "步号未知".into());
        let original = match (&task.key.origin, task.raw_state.as_deref()) {
            (Origin::Direct { .. }, Some("ready")) => "前处理就绪",
            (Origin::Direct { .. }, Some("not_ready")) => "前处理未确认",
            (_, raw) => raw.unwrap_or("未知"),
        };
        line(
            ui,
            format!("{source} · {id}  |  {progress}  |  原状态：{original}"),
            pal.text,
        );
        let next_color = match task.next {
            Next::Refresh => pal.accent,
            Next::InspectEvidence => pal.warn,
            Next::ViewResult => pal.ok,
        };
        line(
            ui,
            format!(
                "执行：{}    验收：{}    下一步：{}",
                state_text(task.execution),
                acceptance_text(task.acceptance),
                action_text(task.next)
            ),
            next_color,
        );
        if let Some(review) = task.manual_review.as_ref() {
            self.review_ui(ui, task, review);
        } else if let Some(reason) = task.note {
            line(
                ui,
                reason,
                if task.next == Next::InspectEvidence {
                    pal.warn
                } else {
                    pal.muted
                },
            );
        }
        match &task.key.origin {
            Origin::Star { .. } => {
                if let Some(field) = &task.star_field {
                    line(ui, format!("{} 个区域 · {} 单元 · 起始步 {} · 导出 {} 份报告，{} 个同步残差。",
                        field["regions"], field["cells"], field["start"], field["reports"], field["residuals"]), pal.text);
                }
                if let Some(peak) = task.max_residual {
                    line(ui, format!("末步记录最大残差 {peak:.4e}；不同求解器的归一化不能混用。"), pal.muted);
                }
            }
            Origin::Direct { .. } | Origin::Standalone => {
                if let Some(peak) = task.max_residual {
                    line(
                        ui,
                        format!("观察到的最大残差：{peak:.4e} · 不代表收敛或已完成"),
                        pal.muted,
                    );
                }
            }
            Origin::Gui { run_id, host, .. } => {
                let native = task
                    .verified_native_task
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| "未核实".into());
                line(
                    ui,
                    format!(
                        "宿主：{}    原任务号：{native}    原生图：{}",
                        host.as_deref().unwrap_or("未知"),
                        match task.native_images_verified {
                            Some(true) => "已核验",
                            Some(false) => "未通过",
                            None => "无回执",
                        }
                    ),
                    pal.muted,
                );
                line(
                    ui,
                    format!("运行号：{}", run_id.as_deref().unwrap_or("未核实")),
                    pal.muted,
                );
                if let Some(reference) = task.reference() {
                    line(ui, reference.lines().next().unwrap_or_default(), pal.text);
                    if let Some(conditions) = reference.lines().nth(1) {
                        line(ui, conditions, pal.muted);
                    }
                    let copy = ui
                        .add_enabled(
                            self.jobs_rx.is_none() && self.task_panel.error.is_none(),
                            egui::Button::new("复制复用核对单"),
                        )
                        .on_hover_text(&reference);
                    crate::harness::on(
                        "h:chat.results.jobs.copy_reference",
                        crate::harness::Role::Button,
                        &copy,
                        "复制复用核对单",
                    );
                    if copy.clicked() {
                        ui.ctx().copy_text(reference);
                        self.toast("已复制同工况核对单，不含路径和日志".into(), false);
                    }
                }
            }
            Origin::Background { .. } => {
                // 操作入口与确认弹窗共用同一套目录、来源和任务编号匹配规则。
                if let Some(job) = self.background_job(&task.key).cloned() {
                    if abnormal_state(&job.state) {
                        self.background_actions(ui, task, &job);
                    }
                    let pid = job
                        .pid
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "未知".into());
                    let duration = job
                        .elapsed_s
                        .map(|v| format!("{v:.0} 秒"))
                        .unwrap_or_else(|| "未知".into());
                    let residual = job
                        .residual
                        .iter()
                        .map(|(name, v)| format!("{name}={v:.3e}"))
                        .collect::<Vec<_>>()
                        .join("  ");
                    let mark = match job.residual_converged {
                        Some(true) => "已收敛",
                        Some(false) => "未收敛",
                        None => "未知",
                    };
                    line(
                        ui,
                        format!("PID：{pid}    耗时：{duration}    残差收敛标记：{mark}"),
                        pal.muted,
                    );
                    line(
                        ui,
                        format!(
                            "最新残差：{}",
                            if residual.is_empty() {
                                "暂无同一步数据"
                            } else {
                                &residual
                            }
                        ),
                        pal.muted,
                    );
                    if !abnormal_state(&job.state) {
                        self.background_actions(ui, task, &job);
                    }
                    line(
                        ui,
                        format!(
                            "提交：{}    开始：{}    结束：{}",
                            task.submitted_at.as_deref().unwrap_or("未知"),
                            task.started_at.as_deref().unwrap_or("未知"),
                            task.ended_at.as_deref().unwrap_or("未知")
                        ),
                        pal.muted,
                    );
                }
            }
        }
        if let Some(review) = &task.fan_diagnosis {
            let summary = review["summary"].as_str().unwrap_or_default();
            let action = review["action"].as_str().unwrap_or_default();
            line(ui, format!("风机诊断 · {summary}"), pal.text);
            line(ui, format!("建议：{action}"), pal.muted);
        }
        if !task.last_ten.is_empty() {
            line(
                ui,
                "末 10 步波动 · 极差 / 均值绝对值，仅供观察，不代替工程验收",
                pal.text,
            );
            for w in &task.last_ten {
                line(
                    ui,
                    format!(
                        "{} · {} = {:.5e} · {:.3}%",
                        w.file, w.column, w.last, w.span_pct
                    ),
                    pal.muted,
                );
            }
        }
        ui.separator();
        line(ui, "证据文件 · 本地修改时间", pal.text);
        if task.evidence.is_empty() {
            line(ui, "尚无可核对的证据文件", pal.muted);
        }
        // 有缺证据的区域优先显示，避免长列表里只看见正常记录。
        for (index, ev) in task
            .evidence
            .iter()
            .filter(|e| e.problem.is_some())
            .chain(task.evidence.iter().filter(|e| e.problem.is_none()))
            .enumerate()
        {
            if index != 0 {
                ui.add_space(5.0);
            }
            let evidence = format!(
                "{}  ·  {}",
                ev.file.display(),
                modified(ev.modified_unix_ms)
            );
            if let Some(problem) = ev.problem {
                line(ui, format!("{evidence}  ·  {problem}"), pal.warn);
            } else {
                line(ui, evidence, pal.muted);
            }
        }
    }
}

#[test]
fn review_summary_omits_identifiers_paths_and_untrusted_raw_fields() {
    let mut task = Task::new(
        std::path::Path::new("private-case"),
        Origin::Background {
            job_id: "private-id".into(),
        },
    );
    task.iteration = Some(0);
    task.raw_state = Some("private-raw".into());
    task.review("private-file.json", "缺少作业证据");
    let summary = review_summary(&task, task.manual_review.as_ref().unwrap());
    assert!(
        summary.contains("本机后台")
            && summary.contains("步号：0")
            && summary.contains("缺少作业证据")
    );
    assert!(summary.contains("勿重投") && !summary.contains("private-"));
}
