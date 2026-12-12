//! 对话区、历史案例回看与输入区。
//!
//! 拆分自 `ui.rs`，仅做位置搬移，行为保持不变。

use super::widgets::*;
use super::*;

impl App {
    pub(super) fn chat_ui(&mut self, ui: &mut Ui) -> Option<String> {
        let pal = self.pal;
        let mut example: Option<String> = None;
        let busy = self.busy;
        let show_all = self.cfg.show_process;
        let logo = self.logo.clone();
        let user_icon = self.user_icon.clone();
        let experience_skills=self.skills.clone();
        let mut experience_action=None;
        let bases: Vec<PathBuf> = self
            .case_dir
            .iter()
            .cloned()
            .chain(std::iter::once(PathBuf::from(&self.cfg.workspace)))
            .collect();

        if self.bubbles.is_empty() {
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                // 标志：圆角方块内三条流程条，暗示「流程编排」
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(52.0), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(rect, CornerRadius::same(14), pal.accent_soft);
                for (i, w) in [24.0_f32, 16.0, 20.0].into_iter().enumerate() {
                    let y = rect.center().y + (i as f32 - 1.0) * 9.0;
                    painter.rect_filled(
                        egui::Rect::from_center_size(
                            egui::pos2(rect.center().x, y),
                            Vec2::new(w, 3.0),
                        ),
                        CornerRadius::same(2),
                        pal.accent,
                    );
                }
                ui.add_space(14.0);
                ui.label(
                    RichText::new("这次想完成哪一步？")
                        .size(17.0)
                        .strong()
                        .color(pal.text),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("可以从建模开始，也可以导入已有模型或网格继续。")
                        .size(11.0)
                        .color(pal.muted),
                );
                ui.add_space(22.0);
            });

            // 快速开始：小标题 + 细分割线
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                ui.label(
                    RichText::new("选择任务 · 点击填入，可编辑后发送")
                        .size(10.0)
                        .strong()
                        .color(pal.muted),
                );
                let (r, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 1.0),
                    egui::Sense::hover(),
                );
                ui.painter()
                    .hline(r.x_range(), r.center().y, Stroke::new(1.0_f32, pal.stroke));
            });
            ui.add_space(8.0);

            let examples = [
                (
                    "新建案例 naca0012-2d：弦长 1 m、计算域 10c，用 FreeCAD 建 NACA0012 并导出 STEP",
                    "几何",
                ),
                (
                    "对 naca0012-2d 划网格：翼面 4 mm、远场 0.3 m、边界层 8 层，导出后检查负体积与边界组",
                    "网格",
                ),
                (
                    "对 naca0012-2d 设来流 20 m/s、迎角 4°、8 核求解，残差 1e-5 后输出 Cl/Cd 与压力云图",
                    "求解+后处理",
                ),
                (
                    "从零跑通圆柱绕流：D=0.1 m、U=0.03 m/s（Re=200），建几何、划网格、求解到出现涡街并出涡量云图",
                    "完整流程",
                ),
            ];
            for (text, tag) in examples {
                let resp = egui::Frame::default()
                    .fill(pal.card)
                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            egui::Frame::default()
                                .fill(pal.accent_soft)
                                .corner_radius(4)
                                .inner_margin(Margin::symmetric(6, 2))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(tag).size(9.0).strong().color(pal.accent),
                                    );
                                });
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(match tag {
                                        "几何" => "建立翼型几何，导出 STEP",
                                        "网格" => "设置网格尺寸与边界层，检查网格质量",
                                        "求解+后处理" => "配置边界条件，求解并检查收敛",
                                        _ => "从圆柱绕流开始，体验完整流程",
                                    })
                                    .size(12.5)
                                    .color(pal.text),
                                )
                                .wrap(),
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(RichText::new("›").size(15.0).color(pal.muted));
                            });
                        });
                    })
                    .response;
                let resp = resp.interact(egui::Sense::click());
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.on_hover_text("仅填入输入框，不会立即执行").clicked() {
                    example = Some(text.to_string());
                }
                ui.add_space(7.0);
            }
        }

        // 按「轮」渲染：用户消息开启一轮，其后是过程气泡与最终回答
        let len = self.bubbles.len();
        let mut i = 0usize;
        while i < len {
            if let Bubble::User { text, files } = &self.bubbles[i] {
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                    draw_avatar_user(ui, pal, &user_icon);
                    ui.add_space(7.0);
                    let max_w = (ui.available_width() - 8.0) * 0.82;
                    egui::Frame::default()
                        .fill(pal.user_bg)
                        .stroke(Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.20)))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width(max_w);
                            // 气泡内改为自上而下、左对齐排版，长文本才会按左对齐换行
                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                ui.set_max_width(max_w);
                                if !text.trim().is_empty() {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(text.as_str()).size(12.5).color(pal.text),
                                        )
                                        .wrap(),
                                    );
                                }
                                if !files.is_empty() {
                                    ui.add_space(2.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!("附件：{}", files.join("、 ")))
                                                .size(9.5)
                                                .color(pal.muted),
                                        )
                                        .wrap(),
                                    );
                                }
                            });
                        });
                });
                i += 1;
                continue;
            }

            let seg_end = self.bubbles[i..]
                .iter()
                .position(|b| matches!(*b, Bubble::User { .. }))
                .map_or(len, |p| i + p);

            let proc_n = self.bubbles[i..seg_end]
                .iter()
                .filter(|b| match *b {
                    Bubble::Assistant { process, .. } => *process,
                    Bubble::Tool(_) => true,
                    _ => false,
                })
                .count();

            if proc_n > 0 && !show_all {
                let open = self.process_open.contains(&i);
                ui.add_space(6.0);
                let label = if open {
                    format!("收起中间过程 · {proc_n} 步")
                } else {
                    format!("展开中间过程 · {proc_n} 步")
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).size(10.0).color(pal.muted))
                            .fill(if open { pal.accent_soft } else { pal.card })
                            .stroke(Stroke::new(1.0_f32, pal.stroke))
                            .corner_radius(20),
                    )
                    .clicked()
                {
                    if open {
                        self.process_open.retain(|k| *k != i);
                    } else {
                        self.process_open.push(i);
                    }
                }
            }

            let open = show_all || self.process_open.contains(&i);
            // 同一轮里可能有多次工具调用。把它们收拢成一个摘要入口，
            // 失败与运行中的组仍显示摘要，详细命令和日志点开后再看。
            let tool_indices: Vec<usize> = (i..seg_end)
                .filter(|index| matches!(self.bubbles.get(*index), Some(Bubble::Tool(_))))
                .collect();
            let grouped_tools = tool_indices.len() > 1;
            let tool_group_first = tool_indices.first().copied();
            let tool_group_open = tool_group_first
                .is_some_and(|first| self.tool_groups_open.contains(&first));
            let mut tool_running = 0usize;
            let mut tool_failed = 0usize;
            let mut tool_interrupted = 0usize;
            let mut active_tool = None::<String>;
            for index in &tool_indices {
                if let Some(Bubble::Tool(card)) = self.bubbles.get(*index) {
                    match card.status {
                        ToolStatus::Running => {
                            tool_running += 1;
                            active_tool = Some(tool_title(&card.name).to_string());
                        }
                        ToolStatus::Err => tool_failed += 1,
                        ToolStatus::Interrupted => tool_interrupted += 1,
                        ToolStatus::Ok => {}
                    }
                }
            }
            let show_tool_group = open
                || tool_group_open
                || tool_running > 0
                || tool_failed > 0
                || tool_interrupted > 0;
            self.output_viewer
                .begin_document(ui.id().with(("conversation-turn", i)));
            for k in i..seg_end {
                if grouped_tools && matches!(self.bubbles.get(k), Some(Bubble::Tool(_))) {
                    let Some(first) = tool_group_first else {
                        continue;
                    };
                    if k != first || !show_tool_group {
                        continue;
                    }
                    let (title, status, status_color) = if let Some(active) = active_tool.as_deref()
                    {
                        (
                            format!("正在执行：{active} · {} 项", tool_indices.len()),
                            if tool_failed > 0 {
                                format!("{tool_failed} 项失败")
                            } else {
                                "进行中".to_string()
                            },
                            if tool_failed > 0 { pal.err } else { pal.accent },
                        )
                    } else if tool_failed > 0 {
                        (
                            format!("工具执行记录 · {} 项", tool_indices.len()),
                            format!("{tool_failed} 项失败"),
                            pal.err,
                        )
                    } else if tool_interrupted > 0 {
                        (
                            format!("工具执行记录 · {} 项", tool_indices.len()),
                            format!("{tool_interrupted} 项中断"),
                            pal.warn,
                        )
                    } else {
                        (
                            format!("工具执行记录 · {} 项", tool_indices.len()),
                            "全部完成".to_string(),
                            pal.ok,
                        )
                    };
                    ui.add_space(6.0);
                    let response = ui
                        .push_id(("tool-group", first), |ui| {
                            draw_tool_group_summary(
                                ui,
                                &title,
                                &status,
                                status_color,
                                tool_running > 0,
                                tool_group_open,
                                pal,
                            )
                        })
                        .inner;
                    if response.clicked() {
                        if tool_group_open {
                            self.tool_groups_open.retain(|key| *key != first);
                        } else {
                            self.tool_groups_open.push(first);
                        }
                    }
                    if self.tool_groups_open.contains(&first) {
                        ui.add_space(4.0);
                        for tool_index in &tool_indices {
                            if let Some(Bubble::Tool(card)) = self.bubbles.get_mut(*tool_index) {
                                ui.add_space(5.0);
                                ui.push_id(("tool", *tool_index), |ui| {
                                    draw_tool_card(ui, card, pal)
                                });
                            }
                        }
                    }
                    continue;
                }

                let is_last = k + 1 == len;
                match &mut self.bubbles[k] {
                    Bubble::Experience(prompt)=>{
                        ui.add_space(8.0);
                        if let Some(action)=super::experience_ui::draw_prompt(ui,prompt,&experience_skills,busy,pal) {
                            experience_action=Some(action);
                        }
                    }
                    Bubble::Artifact(path) => {
                        let st = crate::markdown::MdStyle {
                            text: pal.text,
                            muted: pal.muted,
                            accent: pal.accent,
                            code_bg: pal.input_bg,
                            stroke: pal.stroke,
                            size: 14.0,
                        };
                        ui.push_id(("artifact", k), |ui| {
                            self.output_viewer.picture(
                                ui,
                                "工具结果图片",
                                &path.to_string_lossy(),
                                &bases,
                                &st,
                            )
                        });
                    }
                    Bubble::User { .. } => {}
                    Bubble::Assistant { text, process } => {
                        // 流式请求先创建占位消息；尚无正文时不绘制头像和纵向间距。
                        // 顶部进度栏已经表达等待状态，工具轮询无需留下多行空白头像。
                        if text.trim().is_empty() {
                            continue;
                        }
                        if *process && !open {
                            continue;
                        }
                        ui.add_space(7.0);
                        let shown = text.clone();
                        // 助手回答按 Markdown 排版，不套重卡片（贴近 Codex / Trae 的对话区）
                        ui.horizontal_top(|ui| {
                            draw_avatar_logo(ui, &logo, pal);
                            ui.add_space(8.0);
                            let body_w = (ui.available_width() - 4.0).max(80.0);
                            egui::Frame::default()
                                .inner_margin(Margin::symmetric(2, 3))
                                .show(ui, |ui| {
                                    ui.set_max_width(body_w);
                                    let st = crate::markdown::MdStyle {
                                        text: pal.text,
                                        muted: pal.muted,
                                        accent: pal.accent,
                                        code_bg: pal.input_bg,
                                        stroke: pal.stroke,
                                        size: 14.0,
                                    };
                                    // 必须改用纵向布局：外层是 horizontal_top，
                                    // 若沿用横向布局，后续段落会并排挤在右侧并被压成竖排单字。
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.set_max_width(body_w);
                                        ui.push_id(("answer", k), |ui| {
                                            crate::markdown::render(
                                                ui,
                                                &shown,
                                                &st,
                                                &mut self.output_viewer,
                                                &bases,
                                            )
                                        });
                                        if !*process
                                            && !(busy && is_last)
                                            && !text.trim().is_empty()
                                        {
                                            if ui.small_button("复制回答").clicked() {
                                                ui.ctx().copy_text(text.clone());
                                            }
                                        }
                                    });
                                });
                        });
                    }
                    Bubble::Tool(card) => {
                        // 失败入口始终可见，不能藏在默认折叠的中间过程中。
                        if !open
                            && !matches!(card.status, ToolStatus::Err | ToolStatus::Interrupted)
                        {
                            continue;
                        }
                        ui.add_space(6.0);
                        ui.push_id(("tool", k), |ui| draw_tool_card(ui, card, pal));
                    }
                    Bubble::Notice { text, error } => {
                        ui.add_space(6.0);
                        let color = if *error { pal.err } else { pal.warn };
                        egui::Frame::default()
                            .fill(pal.card)
                            .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.35)))
                            .corner_radius(8)
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    let (r, _) = ui.allocate_exact_size(
                                        Vec2::new(14.0, 14.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().circle_filled(
                                        r.center(),
                                        6.0,
                                        color.gamma_multiply(0.16),
                                    );
                                    ui.painter().text(
                                        r.center(),
                                        Align2::CENTER_CENTER,
                                        "!",
                                        FontId::new(9.0, FontFamily::Proportional),
                                        color,
                                    );
                                    ui.add_space(2.0);
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(text.as_str()).size(11.5).color(color),
                                        )
                                        .wrap(),
                                    );
                                });
                            });
                    }
                }
            }
            i = seg_end;
        }

        ui.add_space(8.0);
        if let Some(action)=experience_action {self.experience_action(action);}
        example
    }

    // -----------------------------------------------------------------------
    // 历史案例页：列表 → 只读回看 → 继续对话
    // -----------------------------------------------------------------------
    pub(super) fn history_ui(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let busy = self.busy || self.history_job.is_some();
        let mut back = false;
        let mut refresh = false;
        let mut continue_case: Option<crate::store::HistoryItem> = None;
        let mut open_case: Option<crate::store::HistoryItem> = None;
        let mut management: Option<(crate::store::HistoryItem, HistoryAction)> = None;
        if let Some(error) = self.history_error.clone() {
            egui::ScrollArea::vertical()
                .id_salt("history-error")
                .max_height(90.0)
                .show(ui, |ui| {
                    ui.label(RichText::new(error).color(pal.err));
                    if ui.small_button("关闭提示").clicked() {
                        self.history_error = None;
                    }
                });
        }
        if self.history_job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("正在处理案例，请稍候…");
            });
        }

        if let Some(item) = self.history_open.clone() {
            ui.horizontal(|ui| {
                if chrome_button(ui, "‹ 返回", pal).clicked() {
                    back = true;
                }
                ui.add_space(2.0);
                ui.label(
                    RichText::new(item.name.as_str())
                        .size(13.0)
                        .strong()
                        .color(pal.text),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui
                        .add_enabled(
                            !busy && !self.history_archived && item.stage != "删除未完成",
                            egui::Button::new(
                                RichText::new("继续对话")
                                    .size(10.5)
                                    .strong()
                                    .color(pal.accent),
                            )
                            .fill(pal.accent_soft)
                            .stroke(Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.45)))
                            .corner_radius(20)
                            .min_size(Vec2::new(0.0, 22.0)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_disabled_hover_text(if self.history_archived {
                            "请返回列表，恢复已归档案例后再继续"
                        } else if item.stage == "删除未完成" {
                            "删除未完成，请先检查残留文件"
                        } else {
                            "当前任务或案例管理执行中，请等待完成"
                        })
                        .clicked()
                    {
                        continue_case = Some(item.clone());
                    }
                });
            });
            ui.add_space(2.0);
            ui.label(
                RichText::new(format!(
                    "{} · {} · 更新 {}",
                    item.stamp, item.stage, item.updated
                ))
                .size(9.5)
                .color(pal.muted),
            );
            ui.add_space(4.0);

            let msgs = self.history_msgs.clone();
            if msgs.is_empty() {
                ui.add_space(12.0);
                ui.label(
                    RichText::new("该案例暂无会话记录")
                        .size(11.0)
                        .color(pal.muted),
                );
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height((ui.available_height() - 4.0).max(60.0))
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let mut turn = 0;
                    for (message_index, m) in msgs.iter().enumerate() {
                        if m.role == "user" {
                            turn += 1;
                        }
                        self.output_viewer
                            .begin_document(ui.id().with(("history-turn", turn)));
                        match m.role.as_str() {
                            "user" => {
                                ui.add_space(8.0);
                                ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                                    let max_w = (ui.available_width() - 8.0) * 0.86;
                                    egui::Frame::default()
                                        .fill(pal.user_bg)
                                        .stroke(Stroke::new(
                                            1.0_f32,
                                            pal.accent.gamma_multiply(0.20),
                                        ))
                                        .corner_radius(8)
                                        .inner_margin(Margin::symmetric(10, 7))
                                        .show(ui, |ui| {
                                            ui.set_max_width(max_w);
                                            ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                                ui.set_max_width(max_w);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(m.text.as_str())
                                                            .size(11.5)
                                                            .color(pal.text),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                        });
                                });
                            }
                            "assistant" => {
                                if m.text.trim().is_empty() {
                                    continue;
                                }
                                ui.add_space(7.0);
                                let st = crate::markdown::MdStyle {
                                    text: pal.text,
                                    muted: pal.muted,
                                    accent: pal.accent,
                                    code_bg: pal.input_bg,
                                    stroke: pal.stroke,
                                    size: 14.0,
                                };
                                ui.horizontal_top(|ui| {
                                    ui.add_space(2.0);
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.set_max_width(ui.available_width() - 4.0);
                                        ui.push_id(("history-answer", message_index), |ui| {
                                            crate::markdown::render(
                                                ui,
                                                &m.text,
                                                &st,
                                                &mut self.output_viewer,
                                                &[item.dir.clone()],
                                            )
                                        });
                                    });
                                });
                            }
                            "tool" => {
                                ui.add_space(2.0);
                                let mark = if m.ok { "✓" } else { "✗" };
                                let color = if m.ok { pal.ok } else { pal.err };
                                let time = m.ts.split(' ').nth(1).unwrap_or("");
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(time).size(8.5).color(pal.muted));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "{} {} {}",
                                                m.name, mark, m.summary
                                            ))
                                            .size(9.5)
                                            .color(color),
                                        )
                                        .truncate(),
                                    );
                                });
                            }
                            _ => {}
                        }
                    }
                    ui.add_space(12.0);
                });
        } else {
            ui.horizontal(|ui| {
                if ui
                    .selectable_label(!self.history_archived, "历史案例")
                    .clicked()
                {
                    self.history_archived = false;
                    refresh = true;
                }
                if ui
                    .selectable_label(self.history_archived, "已归档")
                    .clicked()
                {
                    self.history_archived = true;
                    refresh = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if chrome_button(ui, "刷新", pal).clicked() {
                        refresh = true;
                    }
                });
            });
            ui.label(
                RichText::new(format!("工作目录：{}", self.cfg.workspace))
                    .size(9.5)
                    .color(pal.muted),
            );
            ui.label(
                RichText::new("归档只从列表隐藏；删除会清理案例目录全部文件。")
                    .size(10.0)
                    .color(pal.muted),
            );
            ui.add_space(6.0);

            if refresh {
                self.refresh_history();
                refresh = false;
            }
            let items = self.history.clone();
            if items.is_empty() {
                ui.add_space(18.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(if self.history_archived {
                            "暂无归档案例"
                        } else {
                            "暂无历史案例"
                        })
                        .size(12.0)
                        .strong()
                        .color(pal.text),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(
                            "完成一次仿真对话后，案例目录下会生成 00_agent/session.jsonl",
                        )
                        .size(10.0)
                        .color(pal.muted),
                    );
                });
                return;
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height((ui.available_height() - 2.0).max(60.0))
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for (idx, item) in items.iter().enumerate() {
                        ui.push_id(idx, |ui| {
                            egui::Frame::default()
                                .fill(pal.card)
                                .stroke(Stroke::new(1.0_f32, pal.stroke))
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    let body = ui
                                        .with_layout(Layout::top_down(Align::Min), |ui| {
                                            ui.horizontal(|ui| {
                                                let name_width =
                                                    (ui.available_width() - 100.0).max(80.0);
                                                // 固定标题区域的宽度，并明确左对齐；add_sized 会把短标题居中。
                                                ui.allocate_ui_with_layout(
                                                    Vec2::new(name_width, 20.0),
                                                    Layout::left_to_right(Align::Center),
                                                    |ui| {
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(item.name.as_str())
                                                                    .size(12.0)
                                                                    .strong()
                                                                    .color(pal.text),
                                                            )
                                                            .truncate(),
                                                        )
                                                        .on_hover_text(&item.name);
                                                    },
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(item.stage.as_str())
                                                                .size(9.0)
                                                                .color(
                                                                    if item.stage == "删除未完成"
                                                                    {
                                                                        pal.err
                                                                    } else {
                                                                        pal.accent
                                                                    },
                                                                ),
                                                        );
                                                    },
                                                );
                                            });
                                            ui.add_space(2.0);
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} · {} 轮 · {}",
                                                    item.stamp, item.turns, item.updated
                                                ))
                                                .size(9.0)
                                                .color(pal.muted),
                                            );
                                            if !item.first_user.is_empty() {
                                                ui.add_space(3.0);
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(item.first_user.as_str())
                                                            .size(10.0)
                                                            .color(pal.muted),
                                                    )
                                                    .truncate(),
                                                );
                                            }
                                        })
                                        .response;
                                    let open = ui.interact(
                                        body.rect,
                                        ui.id().with("open-case-body"),
                                        egui::Sense::click(),
                                    );
                                    if open.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if open.clicked() {
                                        open_case = Some(item.clone());
                                    }
                                    ui.add_space(5.0);
                                    ui.horizontal(|ui| {
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if ui
                                                    .add_enabled(
                                                        !busy,
                                                        egui::Button::new(
                                                            RichText::new("删除").color(pal.err),
                                                        )
                                                        .small(),
                                                    )
                                                    .on_hover_text(
                                                        "永久删除整个案例目录；点击后先确认路径",
                                                    )
                                                    .on_disabled_hover_text(
                                                        "任务运行或案例管理期间不可操作",
                                                    )
                                                    .clicked()
                                                {
                                                    management =
                                                        Some((item.clone(), HistoryAction::Delete));
                                                }
                                                let label = if self.history_archived {
                                                    "恢复"
                                                } else {
                                                    "归档"
                                                };
                                                if ui
                                            .add_enabled(!busy, egui::Button::new(label).small())
                                            .on_hover_text(
                                                "归档只隐藏列表，保留全部原文件；已归档案例可恢复",
                                            )
                                            .clicked()
                                        {
                                            management = Some((
                                                item.clone(),
                                                if self.history_archived {
                                                    HistoryAction::Restore
                                                } else {
                                                    HistoryAction::Archive
                                                },
                                            ));
                                        }
                                            },
                                        );
                                    });
                                })
                        });
                        ui.add_space(6.0);
                    }
                });
        }

        if back {
            self.history_open = None;
            self.history_msgs.clear();
        }
        if refresh {
            self.refresh_history();
        }
        if let Some(item) = open_case {
            let session = item
                .dir
                .join(crate::store::DIR_AGENT)
                .join(crate::store::SESSION_FILE);
            self.history_msgs = crate::store::load_session(&session);
            self.history_open = Some(item);
        }
        if let Some(item) = continue_case {
            self.resume_case(&item);
        }
        if let Some((item, action)) = management {
            self.history_error = None;
            self.request_history_action(&item, action);
        }
    }

    /// 启动时恢复最近一个案例（沿用历史页的 resume 流程）
    pub(super) fn restore_last_case(&mut self) {
        if let Err(error) = crate::case_history::load(std::path::Path::new(&self.cfg.workspace)) {
            self.toast(format!("历史索引读取失败，未自动恢复案例：{error:#}"), true);
            return;
        }
        if let Some(newest) = crate::store::scan_cases(&self.cfg.workspace)
            .into_iter()
            .find(|item| item.stage != "删除未完成")
        {
            self.resume_case(&newest);
        }
    }

    /// 载入历史案例到对话区，并让 Agent 恢复上下文
    pub(super) fn resume_case(&mut self, item: &crate::store::HistoryItem) {
        if self.busy || self.history_job.is_some() {
            self.toast(
                "请等待当前任务或案例管理操作完成后再继续历史对话。".into(),
                true,
            );
            return;
        }
        let catalog = match crate::case_history::load(std::path::Path::new(&self.cfg.workspace)) {
            Ok(catalog) => catalog,
            Err(error) => {
                self.toast(format!("无法继续案例：{error:#}"), true);
                return;
            }
        };
        if !crate::case_history::plain_directory(&item.dir.join(crate::store::DIR_AGENT))
            || catalog.is_archived(&item.dir)
            || catalog.pending_item(&item.dir).is_some()
        {
            self.toast(
                "案例已移除、已归档或删除未完成；请刷新列表，归档案例需先恢复。".into(),
                true,
            );
            self.refresh_history();
            return;
        }
        let session = item
            .dir
            .join(crate::store::DIR_AGENT)
            .join(crate::store::SESSION_FILE);
        let msgs = crate::store::load_session(&session);
        self.bubbles = msgs
            .iter()
            .filter_map(|m| match m.role.as_str() {
                "user" => Some(Bubble::User {
                    text: m.text.clone(),
                    files: Vec::new(),
                }),
                "assistant" if !m.text.trim().is_empty() => Some(Bubble::Assistant {
                    text: m.text.clone(),
                    process: false,
                }),
                "tool" => Some(Bubble::Tool(ToolCard {
                    name: m.name.clone(),
                    detail: String::new(),
                    logs: Vec::new(),
                    status: if m.ok {
                        ToolStatus::Ok
                    } else {
                        ToolStatus::Err
                    },
                    summary: m.summary.clone(),
                    expanded: false,
                })),
                _ => None,
            })
            .collect();
        self.process_open.clear();
        self.tool_groups_open.clear();
        self.completed_stages = [false; 4];
        self.scroll_to_latest = true;
        self.focus_input = true;
        self.stage_notes.clear();
        self.live_log.clear();
        self.stage = item.stage.clone();
        self.audit = Default::default();
        self.case_dir = Some(item.dir.clone());
        self.experience_dialog=None;
        self.restore_experience_prompts();
        let case_dir = item.dir.display().to_string();
        let _ = self.cmd_tx.send(AgentCmd::Resume {
            case_dir,
            session: session.display().to_string(),
        });
        self.history_open = None;
        self.history_msgs.clear();
        self.view = View::Chat;
        self.toast(format!("已载入历史案例：{}", item.name), false);
    }

    /// 汇总已归档结果，不要求模型先给出 Markdown 链接；限制文件数，避免大型场目录拖慢 UI。
    pub(super) fn refresh_results(&mut self) {
        self.result_files.clear();
        let Some(case) = &self.case_dir else {
            return;
        };
        let base = case.join("04_results");
        let current = crate::run_store::latest_archive(&base);
        let mut directories = vec![base.clone()];
        if let Some(current) = &current {
            directories.push(current.clone());
        }
        let mut visited = 0;
        while let Some(directory) = directories.pop() {
            visited += 1;
            if visited > 64 || self.result_files.len() >= 200 {
                break;
            }
            let Ok(entries) = std::fs::read_dir(directory) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else {
                    continue;
                };
                if kind.is_dir() {
                    if current.is_some() && entry.path() == base.join("runs") {
                        continue;
                    }
                    directories.push(entry.path());
                } else if kind.is_file() {
                    if current.is_some()
                        && entry.path().parent() == Some(base.as_path())
                        && entry.path().extension().is_some_and(|ext| {
                            matches!(
                                ext.to_string_lossy().to_lowercase().as_str(),
                                "dat" | "res" | "out" | "chk"
                            )
                        })
                    {
                        continue;
                    }
                    self.result_files.push(entry.path());
                }
                if self.result_files.len() >= 200 {
                    break;
                }
            }
        }
        self.result_files.sort_by_key(|path| {
            (
                current
                    .as_ref()
                    .map_or(true, |current| !path.starts_with(current)),
                path.clone(),
            )
        });
    }

    pub(super) fn results_ui(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        ui.horizontal(|ui| {
            ui.heading("结果与审核");
            if ui.add_enabled(!self.busy && !self.audit.loading,egui::Button::new("刷新")).clicked() {
                let files = self.audit.files;
                self.audit = Default::default();
                self.audit.files = files;
                self.refresh_results();
            }
        });
        let Some(case) = self.case_dir.clone() else {
            ui.label("请先创建案例或从历史案例继续对话，之后可在这里查看结果。");
            return;
        };
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.audit.files, false, "工程审核");
            ui.selectable_value(&mut self.audit.files, true, "结果文件");
        });
        if !self.audit.files {
            self.audit_ui(ui,case);
            return;
        }
        ui.add(
            egui::Label::new(
                RichText::new(case.join("04_results").display().to_string())
                    .size(11.0)
                    .color(pal.muted),
            )
            .wrap()
            .selectable(true),
        );
        ui.label(
            RichText::new(format!(
                "显示 {} 个文件（最多 200 个）；优先本次归档，其它后处理文件请核对来源。历史求解版本保留在 runs 目录。",
                self.result_files.len()
            ))
            .size(11.0)
            .color(pal.muted),
        );
        if self.result_files.is_empty() {
            ui.label("尚无已归档结果。执行后处理后点击刷新；未通过验收的求解结果不会自动归档。");
        }
        let style = crate::markdown::MdStyle {
            text: pal.text,
            muted: pal.muted,
            accent: pal.accent,
            code_bg: pal.input_bg,
            stroke: pal.stroke,
            size: 14.0,
        };
        ScrollArea::vertical()
            .id_salt("case-results")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for path in &self.result_files {
                    ui.push_id(path, |ui| {
                        egui::Frame::NONE
                            .fill(pal.card)
                            .stroke(Stroke::new(1.0_f32, pal.stroke))
                            .corner_radius(8)
                            .inner_margin(Margin::symmetric(12, 10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let name = path.file_name().unwrap_or_default().to_string_lossy();
                                self.output_viewer.begin_document(ui.id().with(path));
                                if crate::media::is_image(path) {
                                    self.output_viewer.picture(
                                        ui,
                                        &name,
                                        &path.to_string_lossy(),
                                        &[],
                                        &style,
                                    );
                                } else {
                                    self.output_viewer.link(
                                        ui,
                                        &name,
                                        &path.to_string_lossy(),
                                        &[],
                                        &style,
                                    );
                                }
                            });
                        ui.add_space(6.0);
                    });
                }
            });
    }

    /// 底部面板先布局，输入、附件增减都不再依赖上一帧估计高度。
    pub(super) fn chat_panel(&mut self, ui: &mut Ui, ctx: &egui::Context) -> Option<String> {
        let editor_h = self.editor_height(ui, ctx);
        let composer_h = editor_h
            + COMPOSER_CHROME_H
            + if self.attachments.is_empty() {
                0.0
            } else {
                ATTACHMENT_ROW_H
            };
        egui::TopBottomPanel::bottom("chat-composer")
            .exact_height(composer_h)
            .frame(egui::Frame::NONE.inner_margin(Margin::symmetric(12, 8)))
            .show_inside(ui, |ui| self.input_ui(ui, ctx));
        if !self.pending.is_empty() {
            egui::TopBottomPanel::bottom("pending-panel")
                .resizable(false)
                .max_height(190.0)
                .frame(egui::Frame::NONE.inner_margin(Margin::symmetric(12, 4)))
                .show_inside(ui, |ui| self.queue_ui(ui));
        }
        if self.busy || self.history_job.is_some() {
            self.task_feedback(ui);
        }
        let jump = self.scroll_to_latest;
        self.scroll_to_latest = false;
        let mut example = None;
        let output = ScrollArea::vertical()
            .id_salt("conversation")
            .drag_to_scroll(false)
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(16, 4))
                    .show(ui, |ui| {
                        example = self.chat_ui(ui);
                    });
                if jump {
                    ui.scroll_to_cursor(Some(Align::BOTTOM));
                }
            });
        if output.content_size.y > output.inner_rect.height() + 12.0
            && output.state.offset.y + output.inner_rect.height() < output.content_size.y - 24.0
        {
            // 用户回看历史时保持阅读位置；通过明确入口返回最新输出。
            egui::Area::new(egui::Id::new("latest-message"))
                .fixed_pos(egui::pos2(
                    output.inner_rect.center().x - 46.0,
                    output.inner_rect.bottom() - 36.0,
                ))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    if ui.button("回到最新消息").clicked() {
                        self.scroll_to_latest = true;
                    }
                });
        }
        example
    }

    /// 按真实字体与可用宽度测量换行，不依赖上一帧面板高度，长输入首帧也不溢出。
    fn editor_height(&self, ui: &Ui, ctx: &egui::Context) -> f32 {
        let max_h =
            (ctx.input(|i| i.screen_rect().height()) * 0.22).clamp(INPUT_MIN_H, INPUT_MAX_H);
        let wrap_width = (ctx.input(|i| i.screen_rect().width()) - 72.0).max(200.0);
        let height = ui.fonts(|fonts| {
            fonts
                .layout(
                    self.input.clone(),
                    FontId::proportional(13.0),
                    self.pal.text,
                    wrap_width,
                )
                .size()
                .y
        });
        (height + 8.0).clamp(INPUT_MIN_H, max_h)
    }

    /// 任务反馈固定在消息滚动区上方，阅读旧消息时也能看到当前操作和停止状态。
    fn task_feedback(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        egui::Frame::NONE
            .fill(pal.accent_soft)
            .inner_margin(Margin::symmetric(16, 8))
            .show(ui, |ui| {
                let elapsed = self.history_job_elapsed().unwrap_or_else(|| self
                    .turn_started
                    .map(|t| t.elapsed().as_secs())
                    .unwrap_or(0));
                let current = self.bubbles.iter().rev().find_map(|b| match b {
                    Bubble::Tool(card) if card.status == ToolStatus::Running => {
                        Some(tool_title(&card.name))
                    }
                    _ => None,
                });
                ui.horizontal(|ui| {
                    ui.spinner();
                    let external_wait = self.stopping && self.bubbles.iter().rev().any(|bubble| matches!(bubble, Bubble::Tool(card) if card.status==ToolStatus::Running && card.name.starts_with("mcp__")));
                    let label = if self.history_job.is_some() { "正在处理案例目录，请稍候" } else if external_wait { "等待外部工具确认停止" } else if self.stopping {
                        "正在停止，请稍候"
                    } else if self.experience_generating.is_some() {
                        "正在整理经验草稿"
                    } else {
                        current.unwrap_or("正在生成回复")
                    };
                    ui.add_sized(
                        [(ui.available_width() - 64.0).max(100.0), 24.0],
                        egui::Label::new(RichText::new(label).size(12.0).color(pal.accent))
                            .truncate(),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{}:{:02}", elapsed / 60, elapsed % 60))
                                .size(11.0)
                                .color(pal.muted),
                        );
                    });
                });
                if current.is_some() && !self.live_log.is_empty() {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&self.live_log)
                                .monospace()
                                .size(11.0)
                                .color(pal.muted),
                        )
                        .truncate(),
                    )
                    .on_hover_text(&self.live_log);
                }
            });
    }

    pub(super) fn input_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let mut do_send = false;
        let mut do_stop = false;
        let mut do_insert = false;

        let mut model_changed = false;
        let mut scope_changed = false;
        // 模型、过程窗口、执行目录三列并排；窄窗口优先保留操作控件，右侧提示允许截断。
        let selector_width = (ui.available_width() * 0.25).clamp(110.0, 142.0);
        // 接口获取的模型 + 内置预设，供聊天页与设置页共用
        let model_options = self.model_options();
        ui.horizontal(|ui| {
            // 模型下拉始终可选：切换模型不影响正在运行的任务，
            // 避免 Agent 忙时被整体灰显、被误认为功能不可用。
            if self.cfg.llm.provider == Provider::OpenAi {
                egui::ComboBox::from_id_salt("chat-model")
                    .selected_text(self.cfg.llm.active_model())
                    .width(selector_width)
                    .truncate()
                    .show_ui(ui, |ui| {
                        for model in &model_options {
                            if ui
                                .selectable_value(
                                    &mut self.cfg.llm.model,
                                    model.clone(),
                                    model.as_str(),
                                )
                                .changed()
                            {
                                model_changed = true;
                            }
                        }
                    });
            } else {
                ui.add_sized(
                    [selector_width, ui.spacing().interact_size.y],
                    egui::Label::new(
                        RichText::new(self.cfg.llm.active_model())
                            .size(11.0)
                            .color(pal.muted),
                    )
                    .truncate(),
                );
            }
            // 与模型控件使用相同作用域层级，保持下拉框边框的纵向位置一致。
            ui.scope(|ui| {
                egui::ComboBox::from_id_salt("preview-next")
                    .selected_text(match self.preview_next {
                        None => "过程窗口：按设置",
                        Some(true) => "过程窗口：本次打开",
                        Some(false) => "过程窗口：本次关闭",
                    })
                    .width(selector_width)
                    .truncate()
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.preview_next, None, "按各工具设置");
                        ui.selectable_value(&mut self.preview_next, Some(true), "本次打开");
                        ui.selectable_value(&mut self.preview_next, Some(false), "本次关闭");
                    });
            });
            // 执行目录范围：全局固定在案例根目录，工作目录跟随当前案例。
            // 悬停显示真实执行路径，避免只凭文字猜测。
            let scope_tip = match self.cfg.exec_scope {
                ExecScope::Global => format!("命令在案例根目录执行：{}", self.cfg.workspace),
                ExecScope::Case => self
                    .case_dir
                    .as_ref()
                    .map(|p| format!("命令在当前案例目录执行：{}", p.display()))
                    .unwrap_or_else(|| {
                        format!("尚未创建案例，将在案例根目录执行：{}", self.cfg.workspace)
                    }),
            };
            ui.add_enabled_ui(!self.busy, |ui| {
                egui::ComboBox::from_id_salt("exec-scope")
                    .selected_text(match self.cfg.exec_scope {
                        ExecScope::Global => "目录：全局",
                        ExecScope::Case => "目录：工作目录",
                    })
                    .width(selector_width)
                    .truncate()
                    .show_ui(ui, |ui| {
                        if ui
                            .selectable_value(
                                &mut self.cfg.exec_scope,
                                ExecScope::Case,
                                "工作目录（当前案例）",
                            )
                            .clicked()
                        {
                            scope_changed = true;
                        }
                        if ui
                            .selectable_value(
                                &mut self.cfg.exec_scope,
                                ExecScope::Global,
                                "全局（案例根目录）",
                            )
                            .clicked()
                        {
                            scope_changed = true;
                        }
                    })
                    .response
                    .on_hover_text(scope_tip);
            });
            if let Some(state) = &self.preview_state {
                if ui.small_button("查看工具窗口").clicked() {
                    if let Err(error) = crate::preview::focus(state) {
                        self.toast(error.to_string(), true);
                    }
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (input, output, cached, _) = self.usage;
                let usage = if input + output + cached > 0 {
                    format!("输入 {} · 输出 {}", input + cached, output)
                } else {
                    "Enter 换行 · Ctrl+Enter 发送".into()
                };
                ui.add(
                    egui::Label::new(RichText::new(self.turn_budget.as_ref().unwrap_or(&usage)).size(10.0).color(pal.muted)).truncate(),
                )
                .on_hover_text(match &self.turn_budget {
                    Some(budget) => format!("本轮 {budget}（含估算）\n会话统计 · {usage}"),
                    None => usage,
                });
            });
        });
        egui::Frame::NONE
            .fill(pal.card)
            .stroke(Stroke::new(1.0_f32, pal.stroke))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if !self.attachments.is_empty() {
                    let mut remove = None;
                    ScrollArea::horizontal()
                        .id_salt("pending-files")
                        .max_height(30.0)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for (idx, file) in self.attachments.iter().enumerate() {
                                    let name =
                                        file.file_name().unwrap_or_default().to_string_lossy();
                                    let short = name.chars().take(24).collect::<String>();
                                    if ui
                                        .button(format!(
                                            "{}{}  ×",
                                            short,
                                            if name.chars().count() > 24 { "…" } else { "" }
                                        ))
                                        .on_hover_text(format!("{}\n点击移除附件", file.display()))
                                        .clicked()
                                    {
                                        remove = Some(idx);
                                    }
                                }
                            });
                        });
                    if let Some(idx) = remove {
                        self.attachments.remove(idx);
                    }
                }
                let input_id = egui::Id::new("message-input");
                let focused = ctx.memory(|m| m.has_focus(input_id));
                // 先消费快捷键，再渲染多行编辑器，避免 Ctrl+Enter 产生多余换行。
                if focused
                    && ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Enter))
                {
                    do_send = true;
                }
                let max_h = self.editor_height(ui, ctx);
                ScrollArea::vertical()
                    .id_salt("message-editor")
                    .max_height(max_h)
                    .min_scrolled_height(max_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let resp = ui.add(
                            TextEdit::multiline(&mut self.input)
                                .id(input_id)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .font(FontId::proportional(13.0))
                                .hint_text(if self.busy {
                                    "补充需求：发送可排队，点 ↪ 立即插入…"
                                } else {
                                    "描述目标，或拖入模型、网格与截图…"
                                })
                                .frame(false),
                        );
                        if self.focus_input {
                            resp.request_focus();
                            self.focus_input = false;
                        }
                        let ctrl_v = resp.has_focus() && ctx.input(|i| i.focused) && ctrl_v_down();
                        if ctrl_v && !self.prev_ctrl_v {
                            self.paste_image_if_pure();
                        }
                        self.prev_ctrl_v = ctrl_v;
                    });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if ui
                        .button("＋ 附件")
                        .on_hover_text("添加模型、网格、截图或其他文件；也可拖入窗口")
                        .clicked()
                    {
                        if let Some(files) = rfd::FileDialog::new().pick_files() {
                            self.attachments.extend(files);
                        }
                    }
                    if shot_chip(ui, pal).on_hover_text("粘贴剪贴板截图").clicked() {
                        self.grab_clipboard();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ready = !self.input.trim().is_empty() || !self.attachments.is_empty();
                        if ui
                            .add_enabled(
                                ready,
                                egui::Button::new(
                                    RichText::new(
                                        if self.busy
                                            || self.history_job.is_some()
                                            || !self.pending.is_empty()
                                        {
                                            "加入队列"
                                        } else {
                                            "发送"
                                        },
                                    )
                                    .strong()
                                    .color(pal.on_accent),
                                )
                                .fill(pal.accent)
                                .min_size(Vec2::new(72.0, 30.0)),
                            )
                            .clicked()
                        {
                            do_send = true;
                        }
                        if self.busy
                            || self.history_job.is_some()
                            || !self.pending.is_empty()
                            || self.queue_paused
                        {
                            if ui
                                .add_enabled(
                                    ready && self.history_job.is_none(),
                                    egui::Button::new("↪").min_size(Vec2::new(30.0, 30.0)),
                                )
                                .on_hover_text("立即插入：中断当前操作，按这条补充继续")
                                .clicked()
                            {
                                do_insert = true;
                            }
                        }
                        if self.busy
                            && ui
                                .add_enabled(
                                    !self.stopping,
                                    egui::Button::new(
                                        RichText::new(if self.stopping {
                                            "正在停止…"
                                        } else {
                                            "停止"
                                        })
                                        .color(pal.err),
                                    )
                                    .min_size(Vec2::new(46.0, 30.0)),
                                )
                                .clicked()
                        {
                            do_stop = true;
                        }
                    });
                });
            });
        // 文件拖放只添加到草稿，不会触发执行；同一路径只添加一次。
        for file in ctx.input(|i| i.raw.dropped_files.clone()) {
            if let Some(path) = file.path {
                if path.is_file() && !self.attachments.contains(&path) {
                    self.attachments.push(path);
                }
            }
        }
        if model_changed || scope_changed {
            if let Err(e) = self.cfg.save() {
                self.toast(format!("设置保存失败：{e}"), true);
            }
            let _ = self.cmd_tx.send(AgentCmd::Config(self.cfg.clone()));
            self.draft.llm.model = self.cfg.llm.model.clone();
            self.draft.exec_scope = self.cfg.exec_scope;
        }
        if do_insert {
            self.insert_input();
        } else if do_send {
            self.send_input();
        }
        if do_stop {
            self.stop();
        }
    }
}
