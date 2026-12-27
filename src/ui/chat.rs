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
        let logo = self.logo.clone();
        let user_icon = self.user_icon.clone();
        let experience_skills=self.skills.clone();
        let mut experience_action=None;
        // 用本帧消息区的初始宽度布局工具卡，避免早先的宽内容影响后续卡片。
        let card_width = ui.available_width();
        let bases: Vec<PathBuf> = self
            .case_dir
            .iter()
            .cloned()
            .chain(std::iter::once(PathBuf::from(&self.cfg.workspace)))
            .collect();

        if self.bubbles.is_empty() {
            // 中等高度的消息区要同时放下标志、标题和任务卡；优先收紧装饰留白而非挤压输入框。
            let compact = ui.clip_rect().height() < 520.0;
            ui.add_space(if compact { 4.0 } else { 20.0 });
            ui.vertical_centered(|ui| {
                let side = if compact { 34.0 } else { 52.0 };
                let (rect, badge) = ui.allocate_exact_size(Vec2::splat(side), egui::Sense::hover());
                crate::harness::on("h:chat.welcome.logo", crate::harness::Role::Label, &badge, "流程标志");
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
                ui.add_space(if compact { 4.0 } else { 14.0 });
                ui.label(
                    RichText::new("这次想完成哪一步？")
                        .size(17.0)
                        .strong()
                        .color(pal.text),
                );
                ui.add_space(if compact { 2.0 } else { 6.0 });
                // 窄窗按可用宽度排版，再用实际左上角绘制；居中的锚点不能作为字形左边界。
                let hint = ui.painter().layout(
                    "可以从建模开始，也可以导入已有模型或网格继续。".into(),
                    egui::FontId::proportional(11.0),
                    pal.muted,
                    ui.available_width(),
                );
                let (line, _) = ui.allocate_exact_size(hint.size(), egui::Sense::hover());
                ui.painter().galley(line.min, hint, pal.muted);
                ui.add_space(if compact { 6.0 } else { 22.0 });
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
                // 分类标签转英文键，保证示例卡片 ID 稳定可读
                let tag_key = match tag {
                    "几何" => "geometry",
                    "网格" => "mesh",
                    "求解+后处理" => "solve_post",
                    _ => "full_flow",
                };
                let resp = egui::Frame::default()
                    .fill(pal.card)
                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            // 左侧分类色条（几何青/网格琥珀/求解紫/完整流程绿）
                            let cat = pal.category(tag);
                            let (bar, _) =
                                ui.allocate_exact_size(Vec2::new(4.0, 34.0), egui::Sense::hover());
                            ui.painter()
                                .rect_filled(bar, egui::CornerRadius::same(2), cat);
                            ui.add_space(8.0);
                            ui.label(RichText::new(tag).size(12.5).strong().color(cat));
                            ui.add_space(8.0);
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
                crate::harness::on(
                    &format!("h:chat.examples.{tag_key}"),
                    crate::harness::Role::Button,
                    &resp,
                    tag,
                );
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
                    let max_w = (ui.available_width() - 8.0) * 0.75;
                    egui::Frame::default()
                        .fill(pal.user_bg)
                        .stroke(Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.20)))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(12, 16))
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
                                    ui.add_space(6.0);
                                    // 逐个附件渲染为卡片：类型徽标 + 文件名 + 大小，点击用系统程序打开。
                                    for path in files {
                                        attachment_card(ui, path, pal);
                                    }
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

            // 当前轮的执行计划：常显在用户消息下方，随时能看到在做第几步、还剩几步
            if !self.plan.is_empty() {
                ui.add_space(6.0);
                let done = self
                    .plan
                    .iter()
                    .filter(|step| step.status == PlanStatus::Done)
                    .count();
                let failed = self
                    .plan
                    .iter()
                    .filter(|step| step.status == PlanStatus::Failed)
                    .count();
                let mut head = format!("执行计划 · {done}/{}", self.plan.len());
                if failed > 0 {
                    head.push_str(&format!(" · {failed} 项失败"));
                }
                egui::Frame::default()
                    .fill(pal.card)
                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(head).size(10.5).strong().color(pal.text));
                        ui.add_space(3.0);
                        for step in &self.plan {
                            let (color, title_color, suffix) = match step.status {
                                PlanStatus::Pending => (pal.muted, pal.muted, ""),
                                PlanStatus::Active => (pal.accent, pal.text, "（进行中）"),
                                PlanStatus::Done => (pal.ok, pal.muted, ""),
                                PlanStatus::Failed => (pal.err, pal.err, "（失败）"),
                            };
                            ui.horizontal(|ui| {
                                // 用绘制圆点表示状态，避免字体缺字显示成方框
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::splat(10.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().circle_filled(rect.center(), 3.0, color);
                                // 横向布局默认不换行；计划文字必须按状态圆点后的剩余宽度换行。
                                ui.add(egui::Label::new(
                                    RichText::new(format!("{}{suffix}", step.title))
                                        .size(10.5)
                                        .strong()
                                        .color(title_color),
                                ).wrap());
                            });
                        }
                    });
            }

            // 过程内容默认直接展示；工序很长时可在用户消息下方手动收起整轮过程，
            // 收起后仅保留最终回答、产物与提示。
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
            self.output_viewer
                .begin_document(ui.id().with(("conversation-turn", i)));
            // 本轮可收起的过程项数：助手过渡文本 + 工具卡片
            let process_steps = (i..seg_end)
                .filter(|k| match self.bubbles.get(*k) {
                    Some(Bubble::Tool(_)) => true,
                    Some(Bubble::Assistant {
                        text,
                        process: true,
                    }) => !text.trim().is_empty(),
                    _ => false,
                })
                .count();
            let mut folded = self.process_closed.contains(&i);
            if process_steps > 0 {
                ui.add_space(6.0);
                let label = if folded {
                    format!("展开过程 · {process_steps} 项")
                } else {
                    format!("收起过程 · {process_steps} 项")
                };
                let response = ui
                    .push_id(("process-toggle", i), |ui| {
                        ui.horizontal(|ui| {
                            // 用绘制三角代替字形，避免字体缺字显示成方框
                            let (rect, _) =
                                ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                            let c = rect.center();
                            let caret = if folded {
                                vec![
                                    c + Vec2::new(-3.0, -4.5),
                                    c + Vec2::new(4.0, 0.0),
                                    c + Vec2::new(-3.0, 4.5),
                                ]
                            } else {
                                vec![
                                    c + Vec2::new(-4.5, -3.0),
                                    c + Vec2::new(4.5, -3.0),
                                    c + Vec2::new(0.0, 4.0),
                                ]
                            };
                            ui.painter()
                                .add(egui::Shape::convex_polygon(caret, pal.muted, Stroke::NONE));
                            ui.add(
                                egui::Label::new(RichText::new(label).size(10.0).color(pal.muted))
                                    .selectable(false),
                            );
                        })
                        .response
                    })
                    .inner
                    .interact(egui::Sense::click());
                crate::harness::on(
                    &format!("h:chat.turn.{i}.process_toggle"),
                    crate::harness::Role::Collapse,
                    &response,
                    if folded { "展开过程" } else { "收起过程" },
                );
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if response.clicked() {
                    folded = !folded;
                    if folded {
                        self.process_closed.push(i);
                    } else {
                        self.process_closed.retain(|key| *key != i);
                    }
                }
            }
            for k in i..seg_end {
                if grouped_tools && matches!(self.bubbles.get(k), Some(Bubble::Tool(_))) {
                    if folded {
                        continue;
                    }
                    let Some(first) = tool_group_first else {
                        continue;
                    };
                    if k != first {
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
                            ui.set_width(card_width);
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
                    crate::harness::on(
                        &format!("h:chat.turn.{i}.tool_group"),
                        crate::harness::Role::Collapse,
                        &response,
                        &title,
                    );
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
                                    ui.set_width(card_width);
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
                            size: 13.0,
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
                        // 已收起整轮过程时，只跳过过渡语，最终回答仍完整展示
                        if folded && *process {
                            continue;
                        }
                        // 流式请求先创建占位消息；尚无正文时不绘制头像和纵向间距。
                        // 顶部进度栏已经表达等待状态，工具轮询无需留下多行空白头像。
                        if text.trim().is_empty() {
                            continue;
                        }
                        ui.add_space(7.0);
                        let shown = text.clone();
                        // 助手回答按 Markdown 排版，不套重卡片（贴近 Codex / Trae 的对话区）
                        ui.horizontal_top(|ui| {
                            let row_right = ui.max_rect().right();
                            draw_avatar_logo(ui, &logo, pal);
                            ui.add_space(8.0);
                            // horizontal_top 是换行横向布局，available_width() 返回整行宽度而非剩余宽度；
                            // 用行右边界减当前光标位置，否则正文按整行宽排版会越出窗口右缘被裁切。
                            let body_w = (row_right - ui.cursor().min.x - 4.0).max(80.0);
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
                                        size: 13.0,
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
                                            let resp = ui.small_button("复制回答");
                                            crate::harness::on(
                                                &format!("h:chat.answer.{k}.copy"),
                                                crate::harness::Role::Button,
                                                &resp,
                                                "复制回答",
                                            );
                                            if resp.clicked() {
                                                ui.ctx().copy_text(text.clone());
                                            }
                                        }
                                    });
                                });
                        });
                    }
                    Bubble::Tool(card) => {
                        if folded {
                            continue;
                        }
                        ui.add_space(6.0);
                        ui.push_id(("tool", k), |ui| {
                            ui.set_width(card_width);
                            draw_tool_card(ui, card, pal);
                        });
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
                    let resp = ui.small_button("关闭提示");
                    crate::harness::on(
                        "h:chat.history.error_close",
                        crate::harness::Role::Button,
                        &resp,
                        "关闭提示",
                    );
                    if resp.clicked() {
                        self.history_error = None;
                    }                });
        }
        if self.history_job.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("正在处理案例，请稍候…");
            });
        }

        if let Some(item) = self.history_open.clone() {
            ui.horizontal(|ui| {
                let resp = chrome_button_ex(ui, "‹ 返回", pal, Some("h:chat.history.back"));
                if resp.clicked() {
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
                    let resp = ui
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
                        });
                    crate::harness::on(
                        "h:chat.history.continue",
                        crate::harness::Role::Button,
                        &resp,
                        "继续对话",
                    );
                    if resp.clicked() {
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
                                    size: 13.0,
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
                let resp = ui.selectable_label(!self.history_archived, "历史案例");
                crate::harness::on_val(
                    "h:chat.history.tab.active",
                    crate::harness::Role::Radio,
                    &resp,
                    "历史案例",
                    "历史案例",
                );
                if resp.clicked() {
                    self.history_archived = false;
                    refresh = true;
                }
                let resp = ui.selectable_label(self.history_archived, "已归档");
                crate::harness::on_val(
                    "h:chat.history.tab.archived",
                    crate::harness::Role::Radio,
                    &resp,
                    "已归档",
                    "已归档",
                );
                if resp.clicked() {
                    self.history_archived = true;
                    refresh = true;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let resp = chrome_button_ex(ui, "刷新", pal, Some("h:chat.history.refresh"));
                    if resp.clicked() {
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
                            // 用案例目录名作为稳定业务键
                            let case_key = item
                                .dir
                                .file_name()
                                .map(|name| name.to_string_lossy().to_lowercase())
                                .unwrap_or_else(|| format!("case{idx}"));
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
                                    crate::harness::on(
                                        &format!("h:chat.history.case.{case_key}.open"),
                                        crate::harness::Role::Button,
                                        &open,
                                        &item.name,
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
                                                let resp = ui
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
                                                    );
                                                crate::harness::on(
                                                    &format!(
                                                        "h:chat.history.case.{case_key}.delete"
                                                    ),
                                                    crate::harness::Role::Button,
                                                    &resp,
                                                    "删除",
                                                );
                                                if resp.clicked() {
                                                    management =
                                                        Some((item.clone(), HistoryAction::Delete));
                                                }
                                                let label = if self.history_archived {
                                                    "恢复"
                                                } else {
                                                    "归档"
                                                };
                                                let resp = ui
                                                    .add_enabled(!busy, egui::Button::new(label).small())
                                                    .on_hover_text(
                                                        "归档只隐藏列表，保留全部原文件；已归档案例可恢复",
                                                    );
                                                crate::harness::on(
                                                    &format!(
                                                        "h:chat.history.case.{case_key}.archive"
                                                    ),
                                                    crate::harness::Role::Button,
                                                    &resp,
                                                    label,
                                                );
                                                if resp.clicked() {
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
                    purpose: String::new(),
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
        self.tool_groups_open.clear();
        self.process_closed.clear();
        self.plan.clear();
        self.completed_stages = [false; 4];
        self.scroll_to_latest = true;
        self.focus_input = true;
        self.stage_notes.clear();
        self.live_log.clear();
        self.turn_tools = 0;
        self.turn_failures = 0;
        self.last_event_at = None;
        self.stage = item.stage.clone();
        self.case_dir = Some(item.dir.clone());
        self.case_changed();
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

    /// 结果文件展示分类：图片、数据、脚本、报告与日志、其它。
    /// 分组避免求解脚本、场数据与图片在窄面板里混排成一长串。
    fn result_category(path: &std::path::Path) -> (&'static str, u8) {
        if crate::media::is_image(path) {
            return ("图片", 0);
        }
        let ext = path
            .extension()
            .map(|ext| ext.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "dat" | "res" | "out" | "chk" | "csv" | "json" | "h5" | "vtk" | "vtu" | "tec" => {
                ("数据", 1)
            }
            "py" | "ps1" | "sh" | "bat" | "cmd" | "js" => ("脚本", 2),
            "log" | "txt" | "md" => ("报告与日志", 3),
            _ => ("其它", 4),
        }
    }

    pub(super) fn results_ui(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        // 「求解任务」区块位于结果文件列表之前，不新增顶级导航。
        self.jobs_ui(ui);
        // 外部核查不得混入当前对话的预检、报告、复现卡和归档文件入口。
        if self.reviewing_case() {
            return;
        }
        ui.separator();
        // 任务区上方保持可见。将预检、归档说明和文件一起滚动，避免悬浮窗下长路径挤掉内容。
        ScrollArea::vertical()
            .id_salt(("case-results", &self.case_dir))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width((ui.available_width() - 10.).max(1.));
                if self.case_dir.is_some() {
                    self.evidence_ui(ui);
                    ui.separator();
                }
                self.archived_files_ui(ui, pal);
            });
    }

    fn archived_files_ui(&mut self, ui: &mut Ui, pal: Palette) {
        ui.horizontal(|ui| {
            ui.heading("结果文件");
            let resp = ui.button("刷新");
            crate::harness::on(
                "h:chat.results.refresh",
                crate::harness::Role::Button,
                &resp,
                "刷新",
            );
            if resp.clicked() {
                self.refresh_results();
            }
        });
        let Some(case) = self.case_dir.clone() else {
            ui.label("请先创建案例或从历史案例继续对话，之后可在这里查看结果。");
            return;
        };
        let folder = case.join("04_results").display().to_string();
        ui.add(
            egui::Label::new(RichText::new(&folder).size(11.).color(pal.muted))
                .truncate()
                .selectable(true),
        )
        .on_hover_text(&folder);
        if self.result_files.is_empty() {
            ui.label("尚无已归档结果。完成验收和后处理后刷新。");
            return;
        }
        ui.label(
            RichText::new(format!(
                "显示 {} 个文件（最多 200 个）；优先本次归档，其它后处理文件请核对来源。历史求解版本保留在 runs 目录。",
                self.result_files.len()
            ))
            .size(11.0)
            .color(pal.muted),
        );
        let style = crate::markdown::MdStyle {
            text: pal.text,
            muted: pal.muted,
            accent: pal.accent,
            code_bg: pal.input_bg,
            stroke: pal.stroke,
            size: 14.0,
        };
        // 先按类别聚合，再在每组内按文件名排序，避免不同用途文件混排。
        let mut groups: std::collections::BTreeMap<u8, (&'static str, Vec<&std::path::PathBuf>)> =
            std::collections::BTreeMap::new();
        for path in &self.result_files {
            let (label, order) = Self::result_category(path);
            groups
                .entry(order)
                .or_insert((label, Vec::new()))
                .1
                .push(path);
        }
        ui.push_id("file-groups", |ui| {
            for (order, (label, mut files)) in groups {
                files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
                // 图片是核心交付物默认展开；其余类别折叠，先看分类再看明细。
                let group_key = match order {
                    0 => "images",
                    1 => "data",
                    2 => "scripts",
                    3 => "reports",
                    4 => "other",
                    _ => "misc",
                };
                let resp = egui::CollapsingHeader::new(format!("{label}（{}）", files.len()))
                    .id_salt(("result-group", order))
                    .default_open(order == 0)
                    .show(ui, |ui| {
                        for path in files {
                            ui.push_id(path, |ui| {
                                egui::Frame::NONE
                                    .fill(pal.card)
                                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                                    .corner_radius(8)
                                    .inner_margin(Margin::symmetric(12, 10))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        let name =
                                            path.file_name().unwrap_or_default().to_string_lossy();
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
                crate::harness::on(
                    &format!("h:chat.results.group.{group_key}"),
                    crate::harness::Role::Collapse,
                    &resp.header_response,
                    label,
                );
            }
        });
    }

    /// 底部面板先布局，输入、附件增减都不再依赖上一帧估计高度。
    pub(super) fn chat_panel(&mut self, ui: &mut Ui, ctx: &egui::Context) -> Option<String> {
        let viewport_width = ui.available_width();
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
        // 只对真实对话跟随最新消息。欢迎页使用独立滚动位置，避免继承长对话底部偏移。
        let conversation = !self.bubbles.is_empty();
        let jump = conversation && self.scroll_to_latest;
        self.scroll_to_latest = false;
        let mut example = None;
        let output = ScrollArea::vertical()
            .id_salt(if conversation { "conversation" } else { "chat-welcome" })
            .max_width(viewport_width)
            .drag_to_scroll(false)
            .auto_shrink([false, false])
            .stick_to_bottom(conversation)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::Frame::NONE
                    .inner_margin(Margin::symmetric(12, 4))
                    .show(ui, |ui| {
                        example = self.chat_ui(ui);
                    });
                if jump {
                    ui.scroll_to_cursor(Some(Align::BOTTOM));
                }
            });
        if conversation && output.content_size.y > output.inner_rect.height() + 12.0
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
                    let resp = ui.button("回到最新消息");
                    crate::harness::on(
                        "h:chat.scroll.latest",
                        crate::harness::Role::Button,
                        &resp,
                        "回到最新消息",
                    );
                    if resp.clicked() {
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
        // 右侧助手与悬浮窗复用输入框，换行依据所在面板而非整块屏幕。
        let wrap_width = (ui.available_width() - 60.0).max(200.0);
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
                        // 同上：RTL 中 Label 必须左锚点，否则计时会从右边界向外绘制。
                        ui.add(
                            egui::Label::new(
                                RichText::new(format!("{}:{:02}", elapsed / 60, elapsed % 60))
                                    .size(11.0)
                                    .color(pal.muted),
                            )
                            .halign(Align::LEFT),
                        );
                    });
                });
                // 第二行只展示最近输出或长时间静默提示；
                // 步数与失败数已在对话区的工具执行记录中展示，这里不再重复。
                if self.history_job.is_none() {
                    let silent = self
                        .last_event_at
                        .map(|t| t.elapsed().as_secs())
                        .unwrap_or(0);
                    let line = if !self.stopping && silent >= 15 {
                        // 静默超过 15 秒：明确告知仍在等待，而不是看起来卡死。
                        format!("已 {silent} 秒无新输出，仍在等待")
                    } else {
                        self.live_log.clone()
                    };
                    if !line.is_empty() {
                        let hover = self.live_log.clone();
                        let label = ui.add(
                            egui::Label::new(
                                RichText::new(&line).monospace().size(11.0).color(pal.muted),
                            )
                            .truncate(),
                        );
                        if !hover.is_empty() {
                            label.on_hover_text(&hover);
                        }
                    }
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
        // 模型、过程窗口、执行目录三列并排。宽度必须由外层显式分配：
        // ComboBox 的 truncate 依赖当前 Ui 的可用宽度换行，直接放进横向布局时
        // 长模型名会把整行乃至父面板一起撑宽，导致卡片与按钮越出窗口。
        let full_w = ui.available_width();
        // 同一行先给操作项和用量留空间，窄窗口用短标签而非把“目录：受限”截成“目…”。
        let compact = full_w < 492.0 || (self.preview_state.is_some() && full_w < 575.0);
        let gap = if compact { 4.0 } else { ui.spacing().item_spacing.x };
        let tool_btn_w = match (self.preview_state.is_some(), compact) {
            (false, _) => 0.0,
            (true, true) => 40.0,
            (true, false) => 80.0,
        };
        let preview_width = if compact { 66.0 } else { 128.0 };
        let scope_width = if compact { 50.0 } else { 96.0 };
        let gaps = if tool_btn_w > 0.0 { 4.0 } else { 3.0 };
        let remaining = full_w - tool_btn_w - preview_width - scope_width - gap * gaps - 2.0;
        let (input, output, cached, _) = self.usage;
        let has_usage = input + output + cached > 0;
        let usage = if has_usage {
            format!("输入 {} · 输出 {}", input + cached, output)
        } else {
            "Enter 换行 · Ctrl+Enter 发送".into()
        };
        let measure = |text: &str| {
            ui.fonts(|fonts| fonts.layout_no_wrap(
                text.to_owned(), FontId::proportional(10.0), pal.muted,
            ).size().x.ceil() + 3.0)
        };
        let limit = (remaining - 58.0).max(0.0);
        let hint = if measure(&usage) <= limit {
            usage.clone()
        } else if has_usage {
            format!("入{} · 出{}", input + cached, output)
        } else {
            "Ctrl+Enter 发送".into()
        };
        let usage_w = measure(&hint).min(limit);
        let model_width = (remaining - usage_w).max(0.0);
        let combo_h = ui.spacing().interact_size.y;
        // 用固定宽度包裹下拉框：子 Ui 的 max_rect 宽度即 selector_width，
        // selected_text 按该宽度截断，三列合计绝不会超过面板宽度。
        macro_rules! fixed_combo {
            ($ui:expr, $width:expr, $id:expr, $harness:expr, $value:expr, $text:expr, $menu:expr) => {{
                let selector_width = $width;
                $ui.allocate_ui_with_layout(
                    Vec2::new(selector_width, combo_h),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_width(selector_width);
                        let text = $text.to_string();
                        let resp = egui::ComboBox::from_id_salt($id)
                            .selected_text(text.clone())
                            .width(selector_width)
                            .truncate()
                            .show_ui(ui, $menu);
                        crate::harness::on_val(
                            $harness,
                            crate::harness::Role::Combo,
                            &resp.response,
                            &text,
                            &$value.to_string(),
                        );
                        resp.response.on_hover_text($value.to_string());
                    },
                );
            }};
        }
        // 接口获取的模型 + 内置预设，供聊天页与设置页共用
        let model_options = self.model_options();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            if compact {
                ui.spacing_mut().button_padding.x = 5.0;
                ui.spacing_mut().icon_width = 11.0;
                ui.spacing_mut().icon_spacing = 3.0;
            }
            // 模型下拉始终可选：切换模型不影响正在运行的任务，
            // 避免 Agent 忙时被整体灰显、被误认为功能不可用。
            if self.cfg.llm.provider == Provider::OpenAi {
                fixed_combo!(
                    ui, model_width,
                    "chat-model",
                    "h:chat.combo.model",
                    self.cfg.llm.active_model(),
                    self.cfg.llm.active_model(),
                    |ui: &mut Ui| {
                        for model in &model_options {
                            let resp = ui.selectable_value(
                                &mut self.cfg.llm.model,
                                model.clone(),
                                model.as_str(),
                            );
                            crate::harness::on_val(
                                &format!("h:chat.combo.model.option.{}", model.to_lowercase()),
                                crate::harness::Role::Radio,
                                &resp,
                                model.as_str(),
                                model.as_str(),
                            );
                            if resp.changed() {
                                model_changed = true;
                            }
                        }
                    }
                );
            } else {
                ui.add_sized(
                    [model_width, combo_h],
                    egui::Label::new(
                        RichText::new(self.cfg.llm.active_model())
                            .size(11.0)
                            .color(pal.muted),
                    )
                    .truncate(),
                ).on_hover_text(self.cfg.llm.active_model());
            }
            fixed_combo!(
                ui, preview_width,
                "preview-next",
                "h:chat.combo.preview",
                match self.preview_next {
                    None => "按设置",
                    Some(true) => "本次打开",
                    Some(false) => "本次关闭",
                },
                match self.preview_next {
                    None if compact => "按设置",
                    Some(true) if compact => "窗口开",
                    Some(false) if compact => "窗口关",
                    None => "过程窗口：按设置",
                    Some(true) => "过程窗口：本次打开",
                    Some(false) => "过程窗口：本次关闭",
                },
                |ui: &mut Ui| {
                    let resp = ui.selectable_value(&mut self.preview_next, None, "按各工具设置");
                    crate::harness::on_val(
                        "h:chat.combo.preview.option.settings",
                        crate::harness::Role::Radio,
                        &resp,
                        "按各工具设置",
                        "按设置",
                    );
                    let resp = ui.selectable_value(&mut self.preview_next, Some(true), "本次打开");
                    crate::harness::on_val(
                        "h:chat.combo.preview.option.open",
                        crate::harness::Role::Radio,
                        &resp,
                        "本次打开",
                        "本次打开",
                    );
                    let resp = ui.selectable_value(&mut self.preview_next, Some(false), "本次关闭");
                    crate::harness::on_val(
                        "h:chat.combo.preview.option.close",
                        crate::harness::Role::Radio,
                        &resp,
                        "本次关闭",
                        "本次关闭",
                    );
                }
            );
            // 目录权限两档：受限（案例 + 软件目录）/ 全局（完全访问所有目录）。
            // 悬停同时显示权限范围与真实执行路径，避免只凭文字猜测。
            let scope_tip = match self.cfg.exec_scope {
                ExecScope::Global => format!(
                    "全局：可读写任意目录（含系统目录，请谨慎）；命令默认在案例根目录执行：{}",
                    self.cfg.workspace
                ),
                ExecScope::Case => {
                    let exec = self
                        .case_dir
                        .as_ref()
                        .map(|p| format!("命令在当前案例目录执行：{}", p.display()))
                        .unwrap_or_else(|| {
                            format!("尚未创建案例，将在案例根目录执行：{}", self.cfg.workspace)
                        });
                    format!("受限：只允许案例目录与软件安装目录；{exec}")
                }
            };
            let scope_resp = ui.add_enabled_ui(!self.busy, |ui| {
                fixed_combo!(
                    ui, scope_width,
                    "exec-scope",
                    "h:chat.combo.scope",
                    match self.cfg.exec_scope {
                        ExecScope::Global => "全局",
                        ExecScope::Case => "受限",
                    },
                    match self.cfg.exec_scope {
                        ExecScope::Global if compact => "全局",
                        ExecScope::Case if compact => "受限",
                        ExecScope::Global => "目录：全局",
                        ExecScope::Case => "目录：受限",
                    },
                    |ui: &mut Ui| {
                        let resp = ui.selectable_value(
                            &mut self.cfg.exec_scope,
                            ExecScope::Case,
                            "案例 + 软件目录（受限）",
                        );
                        crate::harness::on_val(
                            "h:chat.combo.scope.option.case",
                            crate::harness::Role::Radio,
                            &resp,
                            "案例 + 软件目录（受限）",
                            "受限",
                        );
                        if resp.clicked() {
                            scope_changed = true;
                        }
                        let resp = ui.selectable_value(
                            &mut self.cfg.exec_scope,
                            ExecScope::Global,
                            "全局（完全访问所有目录）",
                        );
                        crate::harness::on_val(
                            "h:chat.combo.scope.option.global",
                            crate::harness::Role::Radio,
                            &resp,
                            "全局（完全访问所有目录）",
                            "全局",
                        );
                        if resp.clicked() {
                            scope_changed = true;
                        }
                    }
                );
            });
            scope_resp.response.on_hover_text(scope_tip);
            if let Some(state) = &self.preview_state {
                let resp = ui
                    .add_sized(
                        [tool_btn_w, combo_h],
                        egui::Button::new(RichText::new(if compact { "查看" } else { "查看工具窗口" }).size(11.0)),
                    )
                    .on_hover_text("切换到外部工具窗口");
                crate::harness::on(
                    "h:chat.tool_window.focus",
                    crate::harness::Role::Button,
                    &resp,
                    "查看工具窗口",
                );
                if resp.clicked() {
                    if let Err(error) = crate::preview::focus(state) {
                        self.toast(error.to_string(), true);
                    }
                }
            }
            // 右侧用量/快捷键提示按实测文本宽度分配，必要时才截断。
            ui.allocate_ui_with_layout(
                Vec2::new(usage_w, combo_h),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.set_width(usage_w);
                    ui.add(
                        egui::Label::new(RichText::new(&hint).size(10.0).color(pal.muted))
                            .halign(Align::LEFT)
                            .truncate(),
                    )
                    .on_hover_text(&usage);
                },
            );
        });
        let frame = egui::Frame::NONE
            .fill(pal.card)
            .stroke(Stroke::new(1.0_f32, pal.stroke))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(12, 10));
        // 内边距和描边都占用宽度，输入区域与上方工具卡片对齐。
        let body_width = (full_w - frame.total_margin().sum().x).max(0.0);
        frame
            .show(ui, |ui| {
                ui.set_width(body_width);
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
                                    let resp = ui
                                        .button(format!(
                                            "{}{}  ×",
                                            short,
                                            if name.chars().count() > 24 { "…" } else { "" }
                                        ))
                                        .on_hover_text(format!("{}\n点击移除附件", file.display()));
                                    crate::harness::on(
                                        &format!(
                                            "h:chat.composer.attachment.{}.remove",
                                            name.to_lowercase()
                                        ),
                                        crate::harness::Role::Button,
                                        &resp,
                                        "移除附件",
                                    );
                                    if resp.clicked() {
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
                // 有排队/运行中时，Shift+Enter 与点 ↪ 等价：立即插入并中断当前操作；
                // 空闲时不消费，保留编辑器默认的换行行为。
                let can_insert = self.busy
                    || self.history_job.is_some()
                    || !self.pending.is_empty()
                    || self.queue_paused;
                if focused
                    && can_insert
                    && ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter))
                {
                    do_insert = true;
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
                                    if full_w < 370.0 {
                                        "可排队，按 Shift+Enter 立即插入"
                                    } else {
                                        "补充需求：可排队，点 ↪ 或 Shift+Enter 立即插入…"
                                    }
                                } else {
                                    "描述目标，或拖入模型、网格与截图…"
                                })
                                .frame(false),
                        );
                        crate::harness::on_val(
                            "h:chat.composer.input",
                            crate::harness::Role::Input,
                            &resp,
                            "消息输入框",
                            &self.input,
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
                    if full_w < 370.0 {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.spacing_mut().button_padding.x = 5.0;
                    }
                    let resp = ui
                        .button("＋ 附件")
                        .on_hover_text("添加模型、网格、截图或其他文件；也可拖入窗口");
                    crate::harness::on(
                        "h:chat.composer.attach",
                        crate::harness::Role::Button,
                        &resp,
                        "＋ 附件",
                    );
                    if resp.clicked() {
                        // 对话框在后台线程打开：选择文件时悬浮窗仍可拖动
                        self.start_pick(ui.ctx(), picker::Target::AttachFiles);
                    }
                    let resp = shot_chip(ui, pal).on_hover_text("粘贴剪贴板截图");
                    crate::harness::on(
                        "h:chat.composer.screenshot",
                        crate::harness::Role::Button,
                        &resp,
                        "粘贴截图",
                    );
                    if resp.clicked() {
                        self.grab_clipboard();
                    }
                    let polish_label = if self.polish_job.is_some() {
                        "润色中…"
                    } else {
                        "润色"
                    };
                    let resp = ui
                        .add_enabled(
                            self.polish_job.is_none(),
                            egui::Button::new(RichText::new(polish_label).size(11.0)),
                        )
                        .on_hover_text(
                            "按当前环节补全任务条件：已填内容保留，缺的条件用【】留空待填",
                        );
                    crate::harness::on(
                        "h:chat.composer.polish",
                        crate::harness::Role::Button,
                        &resp,
                        polish_label,
                    );
                    if resp.clicked() {
                        self.start_polish(ui.ctx());
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let ready = !self.input.trim().is_empty() || !self.attachments.is_empty();
                        let send_label = if self.busy
                            || self.history_job.is_some()
                            || !self.pending.is_empty()
                        {
                            "加入队列"
                        } else {
                            "发送"
                        };
                        let resp = ui
                            .add_enabled(
                                ready,
                                egui::Button::new(
                                    RichText::new(send_label)
                                        .strong()
                                        .color(pal.on_accent),
                                )
                                .fill(pal.accent)
                                .min_size(Vec2::new(72.0, 30.0)),
                            );
                        crate::harness::on(
                            "h:chat.composer.send",
                            crate::harness::Role::Button,
                            &resp,
                            send_label,
                        );
                        if resp.clicked() {
                            do_send = true;
                        }
                        if self.busy
                            || self.history_job.is_some()
                            || !self.pending.is_empty()
                            || self.queue_paused
                        {
                            let resp = ui
                                .add_enabled(
                                    ready && self.history_job.is_none(),
                                    egui::Button::new("↪").min_size(Vec2::new(30.0, 30.0)),
                                )
                                .on_hover_text("立即插入（Shift+Enter）：中断当前操作，按这条补充继续");
                            crate::harness::on(
                                "h:chat.composer.insert",
                                crate::harness::Role::Button,
                                &resp,
                                "立即插入",
                            );
                            if resp.clicked() {
                                do_insert = true;
                            }
                        }
                        if self.busy {
                            let stop_label = if self.stopping {
                                "正在停止…"
                            } else {
                                "停止"
                            };
                            let resp = ui
                                .add_enabled(
                                    !self.stopping,
                                    egui::Button::new(RichText::new(stop_label).color(pal.err))
                                        .min_size(Vec2::new(46.0, 30.0)),
                                );
                            crate::harness::on(
                                "h:chat.composer.stop",
                                crate::harness::Role::Button,
                                &resp,
                                stop_label,
                            );
                            if resp.clicked() {
                                do_stop = true;
                            }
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

/// 用户附件卡片：类型徽标 + 文件名 + 大小，点击用系统默认程序打开。
///
/// 渲染在借用 `&self.bubbles` 的闭包内，只能调用自由函数 `crate::markdown::open_path`。
fn attachment_card(ui: &mut Ui, path: &std::path::Path, pal: Palette) {
    let exists = path.is_file();
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    // 附件 ID 使用文件名作为稳定业务键
    let attachment_key = name.to_lowercase();
    // 类型徽标取扩展名，过长时截断到 4 个字符。
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_uppercase())
        .filter(|e| !e.is_empty())
        .unwrap_or_else(|| "文件".to_string());
    let badge_text: String = ext.chars().take(4).collect();
    let size = if exists {
        std::fs::metadata(path)
            .map(|m| human_size(m.len()))
            .unwrap_or_default()
    } else {
        String::new()
    };

    // 图片附件直接在气泡内显示缩略图，其余类型仍用文件名卡片。
    // 纹理按路径缓存在 egui 临时数据里，避免每帧重复解码。
    if exists && crate::media::is_image(path) {
        if let Some(tex) = attachment_texture(ui, path) {
            let natural = tex.size_vec2();
            let max_w = ui.available_width().min(300.0).max(80.0);
            let scale = (max_w / natural.x).min(180.0 / natural.y).min(1.0);
            let draw = (natural * scale).max(Vec2::splat(1.0));
            let resp = ui
                .add(egui::Image::new(&tex).fit_to_exact_size(draw))
                .interact(egui::Sense::click());
            crate::harness::on(
                &format!("h:chat.attachment.{attachment_key}.image"),
                crate::harness::Role::Button,
                &resp,
                &name,
            );
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp
                .on_hover_text(format!("点击用系统默认程序打开\n{}", path.display()))
                .clicked()
            {
                let _ = crate::markdown::open_path(path);
            }
            ui.horizontal(|ui| {
                ui.add(
                    egui::Label::new(RichText::new(&name).size(10.5).color(pal.muted)).truncate(),
                )
                .on_hover_text(&name);
                if !size.is_empty() {
                    ui.label(RichText::new(&size).size(9.5).color(pal.muted));
                }
            });
            ui.add_space(4.0);
            return;
        }
    }

    let width = ui.available_width().min(260.0).max(140.0);
    let resp = egui::Frame::NONE
        .fill(pal.card)
        .stroke(Stroke::new(1.0_f32, pal.stroke))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(8, 5))
        .show(ui, |ui| {
            ui.set_width(width - 16.0);
            ui.horizontal(|ui| {
                let (badge, _) =
                    ui.allocate_exact_size(Vec2::new(30.0, 16.0), egui::Sense::hover());
                let painter = ui.painter();
                painter.rect_filled(badge, CornerRadius::same(3), pal.accent);
                painter.text(
                    badge.center(),
                    Align2::CENTER_CENTER,
                    &badge_text,
                    FontId::monospace(9.0),
                    pal.on_accent,
                );
                ui.add_space(6.0);
                ui.add(
                    egui::Label::new(
                        RichText::new(&name)
                            .size(11.5)
                            .color(if exists { pal.text } else { pal.muted }),
                    )
                    .truncate(),
                )
                .on_hover_text(&name);
                if !size.is_empty() {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(&size).size(9.5).color(pal.muted));
                    });
                }
            });
        })
        .response;
    let resp = resp.interact(egui::Sense::click());
    crate::harness::on(
        &format!("h:chat.attachment.{attachment_key}.card"),
        crate::harness::Role::Button,
        &resp,
        &name,
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let tip = if exists {
        format!("点击用系统默认程序打开\n{}", path.display())
    } else {
        format!("文件不存在：{}", path.display())
    };
    if resp.on_hover_text(tip).clicked() && exists {
        let _ = crate::markdown::open_path(path);
    }
    ui.add_space(4.0);
}

/// 读取图片附件并缓存缩略纹理（按路径缓存，避免每帧解码）。
fn attachment_texture(ui: &mut Ui, path: &std::path::Path) -> Option<egui::TextureHandle> {
    let ctx = ui.ctx().clone();
    let key = egui::Id::new(("chat-attachment", path.to_string_lossy().into_owned()));
    if let Some(texture) = ctx.data_mut(|data| data.get_temp::<egui::TextureHandle>(key)) {
        return Some(texture);
    }
    let image = image::open(path).ok()?.thumbnail(720, 540).to_rgba8();
    let (width, height) = image.dimensions();
    let color =
        egui::ColorImage::from_rgba_unmultiplied([width as usize, height as usize], image.as_raw());
    let texture = ctx.load_texture(
        format!("chat-attachment-{}", path.to_string_lossy()),
        color,
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|data| data.insert_temp(key, texture.clone()));
    Some(texture)
}

/// 人类可读文件大小：B / KB / MB / GB。
fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}
