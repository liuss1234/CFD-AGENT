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

impl App {
    pub(super) fn task_list(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let rows = self.task_panel.rows.clone();
        let id = ui.id().with(("task-list", &self.task_panel.case));
        ScrollArea::vertical()
            .id_salt(id)
            .auto_shrink([false, true])
            .max_height(LIST_HEIGHT)
            .show(ui, |ui| {
                // 留出滚动条宽度。行控件、详情和滚动位置都用完整身份，不使用显示短名。
                let width = (ui.available_width() - 10.).max(1.);
                for task in rows.iter() {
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
                        .wrap()
                        .fill(if active { pal.accent_soft } else { pal.card })
                        .stroke(Stroke::new(
                            1.0_f32,
                            if active { pal.accent } else { pal.stroke },
                        ))
                        .corner_radius(6);
                    let response = ui
                        .push_id(key, |ui| ui.add_sized([width, 39.], button))
                        .inner
                        .on_hover_text(task.note.unwrap_or("选择任务，查看下方详情与证据"));
                    let hook = match &key.origin {
                        Origin::Gui { run_id, .. } => format!(
                            "h:chat.results.jobs.gui.{}",
                            run_id.as_deref().unwrap_or("unknown")
                        ),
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
        let Some(task) = rows
            .iter()
            .find(|t| Some(&t.key) == self.task_panel.selected.as_ref())
        else {
            return;
        };
        let height = (ui.available_height() * 0.40).clamp(DETAIL_MIN, DETAIL_MAX);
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
        let original = task.raw_state.as_deref().unwrap_or("未知");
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
