//! 对话区、历史案例回看与输入区。
//!
//! 拆分自 `ui.rs`，仅做位置搬移，行为保持不变。

use super::*;
use super::widgets::*;

impl App {
    pub(super) fn chat_ui(&mut self, ui: &mut Ui) -> Option<String> {
        let pal = self.pal;
        let mut example: Option<String> = None;
        let busy = self.busy;
        let show_all = self.cfg.show_process;
        let logo = self.logo.clone();
        let user_icon = self.user_icon.clone();

        if self.bubbles.is_empty() {
            ui.add_space(28.0);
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
                    RichText::new("从一句话，到完整 CFD 结果")
                        .size(17.0)
                        .strong()
                        .color(pal.text),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new("几何建模 → 网格划分 → 求解计算 → 后处理，全过程由智能体编排")
                        .size(11.0)
                        .color(pal.muted),
                );
                ui.add_space(22.0);
            });

            // 快速开始：小标题 + 细分割线
            ui.horizontal(|ui| {
                ui.add_space(2.0);
                ui.label(
                    RichText::new("快速开始")
                        .size(10.0)
                        .strong()
                        .color(pal.muted),
                );
                let (r, _) =
                    ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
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
                                        RichText::new(tag)
                                            .size(9.0)
                                            .strong()
                                            .color(pal.accent),
                                    );
                                });
                            ui.add_space(6.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(text).size(11.5).color(pal.text),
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
                if resp.clicked() {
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
            for k in i..seg_end {
                let is_last = k + 1 == len;
                match &mut self.bubbles[k] {
                    Bubble::User { .. } => {}
                    Bubble::Assistant { text, process } => {
                        if *process && !open {
                            continue;
                        }
                        ui.add_space(7.0);
                        let mut shown = text.clone();
                        if busy && is_last {
                            shown.push_str(" ▍");
                        }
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
                                        size: 12.5,
                                    };
                                    // 必须改用纵向布局：外层是 horizontal_top，
                                    // 若沿用横向布局，后续段落会并排挤在右侧并被压成竖排单字。
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.set_max_width(body_w);
                                        crate::markdown::render(ui, &shown, &st);
                                    });
                                });
                        });
                    }
                    Bubble::Tool(card) => {
                        if !open {
                            continue;
                        }
                        ui.add_space(6.0);
                        draw_tool_card(ui, card, pal);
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
                                    ui.painter()
                                        .circle_filled(r.center(), 6.0, color.gamma_multiply(0.16));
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

        if self.busy {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.add_space(6.0);
                let mut text = if self.stage.trim().is_empty() || self.stage == "待开始" {
                    "正在处理…".to_string()
                } else {
                    format!("正在处理 · {}", self.stage)
                };
                // 累计用量与上下文占用：便于判断是否接近上下文上限
                let (u_in, u_out, u_cached, ctx) = self.usage;
                if u_in + u_out + u_cached > 0 {
                    text.push_str(&format!(" · ↑{} ↓{}", u_in + u_cached, u_out));
                }
                if ctx > 0 {
                    text.push_str(&format!(" · 上下文 {:.1}k 字", ctx as f64 / 1000.0));
                }
                ui.label(RichText::new(text).size(11.0).color(pal.muted));
            });
            // 最新一行命令输出（实时刷新，便于观察求解迭代等长任务）
            if !self.live_log.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(self.live_log.as_str())
                                .size(10.0)
                                .color(pal.muted),
                        )
                        .truncate(),
                    );
                });
            }
            // 环节级结果逐行展示：保持最新状态，成功的也保留
            for (label, ok) in &self.stage_notes {
                ui.horizontal(|ui| {
                    ui.add_space(18.0);
                    ui.label(
                        RichText::new(format!("{} {}", label, if *ok { "成功" } else { "失败" }))
                            .size(10.5)
                            .color(if *ok { pal.ok } else { pal.err }),
                    );
                });
            }
        }
        ui.add_space(8.0);
        example
    }

    // -----------------------------------------------------------------------
    // 历史案例页：列表 → 只读回看 → 继续对话
    // -----------------------------------------------------------------------
    pub(super) fn history_ui(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let busy = self.busy;
        let mut back = false;
        let mut refresh = false;
        let mut continue_case: Option<crate::store::HistoryItem> = None;
        let mut open_case: Option<crate::store::HistoryItem> = None;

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
                            !busy,
                            egui::Button::new(
                                RichText::new("继续对话").size(10.5).strong().color(pal.accent),
                            )
                            .fill(pal.accent_soft)
                            .stroke(Stroke::new(1.0_f32, pal.accent.gamma_multiply(0.45)))
                            .corner_radius(20)
                            .min_size(Vec2::new(0.0, 22.0)),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_disabled_hover_text("当前任务执行中，结束后再继续历史对话")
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
                    RichText::new("该案例暂无会话记录").size(11.0).color(pal.muted),
                );
            }
            ScrollArea::vertical()
                .auto_shrink([false, false])
                .max_height((ui.available_height() - 4.0).max(60.0))
                .drag_to_scroll(true)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for m in &msgs {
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
                                    size: 11.5,
                                };
                                ui.horizontal_top(|ui| {
                                    ui.add_space(2.0);
                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                        ui.set_max_width(ui.available_width() - 4.0);
                                        crate::markdown::render(ui, &m.text, &st);
                                    });
                                });
                            }
                            "tool" => {
                                ui.add_space(2.0);
                                let mark = if m.ok { "✓" } else { "✗" };
                                let color = if m.ok { pal.ok } else { pal.err };
                                let time = m.ts.split(' ').nth(1).unwrap_or("");
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(time)
                                            .size(8.5)
                                            .color(pal.muted),
                                    );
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
                ui.label(
                    RichText::new("历史案例")
                        .size(13.0)
                        .strong()
                        .color(pal.text),
                );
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
            ui.add_space(6.0);

            let items = self.history.clone();
            if items.is_empty() {
                ui.add_space(18.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new("暂无历史案例")
                            .size(12.0)
                            .strong()
                            .color(pal.text),
                    );
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new("完成一次仿真对话后，案例目录下会生成 00_agent/session.jsonl")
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
                        let resp = ui
                            .push_id(idx, |ui| {
                                egui::Frame::default()
                                    .fill(pal.card)
                                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                                    .corner_radius(8)
                                    .inner_margin(Margin::symmetric(10, 8))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(item.name.as_str())
                                                        .size(12.0)
                                                        .strong()
                                                        .color(pal.text),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        ui.label(
                                                            RichText::new(item.stage.as_str())
                                                                .size(9.0)
                                                                .color(pal.accent),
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
                                        });
                                    })
                                    .response
                            })
                            .inner
                            .interact(egui::Sense::click());
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            open_case = Some(item.clone());
                        }
                        ui.add_space(6.0);
                    }
                });
        }

        if back {
            self.history_open = None;
            self.history_msgs.clear();
        }
        if refresh {
            self.history = crate::store::scan_cases(&self.cfg.workspace);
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
    }

    /// 启动时恢复最近一个案例（沿用历史页的 resume 流程）
    pub(super) fn restore_last_case(&mut self) {
        let mut items = crate::store::scan_cases(&self.cfg.workspace);
        if items.is_empty() {
            return;
        }
        // 案例目录名带时间戳，按名称倒序即最近优先
        items.sort_by(|a, b| b.name.cmp(&a.name));
        let newest = items.remove(0);
        self.resume_case(&newest);
    }

    /// 载入历史案例到对话区，并让 Agent 恢复上下文
    pub(super) fn resume_case(&mut self, item: &crate::store::HistoryItem) {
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
                    status: if m.ok { ToolStatus::Ok } else { ToolStatus::Err },
                    summary: m.summary.clone(),
                    expanded: false,
                })),
                _ => None,
            })
            .collect();
        self.process_open.clear();
        self.stage_notes.clear();
        self.live_log.clear();
        self.stage = item.stage.clone();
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

    pub(super) fn input_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let mut do_send = false;
        let mut do_stop = false;
        let mut model_changed = false;
        // 本帧输入区起始位置，用于测量实际高度
        let start_top = ui.cursor().top();

        // 输入区顶部分隔线
        let (line, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter()
            .hline(line.x_range(), line.center().y, Stroke::new(1.0_f32, pal.stroke));
        ui.add_space(9.0);

        let active = !self.input.trim().is_empty() || !self.attachments.is_empty();
        egui::Frame::default()
            .fill(pal.card)
            .stroke(Stroke::new(
                1.0_f32,
                if active {
                    pal.accent.gamma_multiply(0.55)
                } else {
                    pal.stroke
                },
            ))
            .corner_radius(8)
            .inner_margin(Margin::symmetric(12, 10))
            .shadow(egui::epaint::Shadow {
                offset: [0, 3],
                blur: 14,
                spread: 0,
                color: Color32::from_black_alpha(if pal.dark { 64 } else { 18 }),
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());

                // 待发送附件（图片用蓝色浅底，文件用中性底）
                if !self.attachments.is_empty() {
                    let names: Vec<String> = self
                        .attachments
                        .iter()
                        .map(|p| {
                            p.file_name()
                                .map(|s| s.to_string_lossy().to_string())
                                .unwrap_or_else(|| p.display().to_string())
                        })
                        .collect();
                    let mut remove: Option<usize> = None;
                    // 固定单行、超出后横向滚动：无论粘贴多少截图都不会撑高输入区
                    ScrollArea::horizontal()
                        .max_height(26.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                for (idx, name) in names.iter().enumerate() {
                                    let is_img = crate::media::is_image(&self.attachments[idx]);
                                    let (fill, fg) = if is_img {
                                        (pal.accent_soft, pal.accent)
                                    } else {
                                        (pal.card_hover, pal.text)
                                    };
                                    let label = format!(
                                        "{} {}   ×",
                                        if is_img { "截图" } else { "文件" },
                                        name
                                    );
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(label).size(9.5).color(fg),
                                            )
                                            .fill(fill)
                                            .stroke(Stroke::new(1.0_f32, pal.stroke))
                                            .corner_radius(20),
                                        )
                                        .clicked()
                                    {
                                        remove = Some(idx);
                                    }
                                }
                            });
                        });
                    if let Some(i) = remove {
                        self.attachments.remove(i);
                    }
                    ui.add_space(7.0);
                }

                // 固定 2 行高度：文本过长时在框内滚动，不再向上挤压对话区
                let resp = ui.add_sized(
                    [ui.available_width(), 44.0],
                    TextEdit::multiline(&mut self.input)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .hint_text(
                            RichText::new("描述你的目标，支持 Ctrl+V 粘贴截图或附件")
                                .color(hint_color(pal)),
                        )
                        .frame(false),
                );
                if resp.has_focus()
                    && ctx.input(|i| i.key_pressed(egui::Key::Enter) && i.modifiers.ctrl)
                {
                    do_send = true;
                }
                // Ctrl+V：egui-winit 会把该组合键转成粘贴事件并吞掉按键事件，只能用系统按键状态检测。
                // 只在窗口处于前台时响应，并按 120ms 补采一帧，确保松手后能复位边沿状态。
                let focused = ui.ctx().input(|i| i.focused);
                let ctrl_v = focused && ctrl_v_down();
                if ctrl_v && !self.prev_ctrl_v {
                    self.paste_image_if_pure();
                }
                if ctrl_v || self.prev_ctrl_v {
                    ui.ctx()
                        .request_repaint_after(Duration::from_millis(120));
                }
                self.prev_ctrl_v = ctrl_v;
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    let chip = |ui: &mut Ui, text: &str| -> egui::Response {
                        ui.add(
                            egui::Button::new(RichText::new(text).size(10.0).color(pal.text))
                                .fill(pal.card_hover)
                                .stroke(Stroke::new(1.0_f32, pal.stroke))
                                .corner_radius(8),
                        )
                    };
                    if chip(ui, "＋ 附件")
                        .on_hover_text("添加本地文件（图片会作为截图发送）")
                        .clicked()
                    {
                        if let Some(files) = rfd::FileDialog::new().pick_files() {
                            self.attachments.extend(files);
                        }
                    }
                    if shot_chip(ui, pal).on_hover_text("粘贴剪贴板截图").clicked() {
                        self.grab_clipboard();
                    }
                    ui.label(RichText::new("Ctrl+Enter 发送").size(9.0).color(pal.muted));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let can_send = !self.busy
                            && (!self.input.trim().is_empty() || !self.attachments.is_empty());
                        if ui
                            .add_enabled(
                                can_send,
                                egui::Button::new(
                                    RichText::new("发送").size(11.5).strong().color(pal.on_accent),
                                )
                                .fill(pal.accent)
                                .corner_radius(18)
                                .min_size(Vec2::new(56.0, 26.0)),
                            )
                            .clicked()
                        {
                            do_send = true;
                        }
                        if self.busy {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("停止").size(10.5).color(pal.err),
                                    )
                                    .fill(pal.card)
                                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                                    .corner_radius(18),
                                )
                                .clicked()
                            {
                                do_stop = true;
                            }
                        }
                        // 模型可直接在对话页切换（OpenAI 兼容取预设，Ollama 显示本地模型名）
                        if self.cfg.llm.provider == Provider::OpenAi {
                            egui::ComboBox::from_id_salt("chat-model")
                                .selected_text(
                                    RichText::new(self.cfg.llm.active_model())
                                        .size(9.0)
                                        .color(pal.muted),
                                )
                                .width(104.0)
                                .show_ui(ui, |ui| {
                                    for m in MODEL_PRESETS {
                                        if ui
                                            .selectable_label(
                                                self.cfg.llm.model == m,
                                                RichText::new(m).size(10.0),
                                            )
                                            .clicked()
                                        {
                                            self.cfg.llm.model = m.to_string();
                                            model_changed = true;
                                        }
                                    }
                                });
                        } else {
                            egui::Frame::default()
                                .fill(pal.card_hover)
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(8, 3))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(self.cfg.llm.active_model())
                                            .size(9.0)
                                            .color(pal.muted),
                                    );
                                });
                        }
                    });
                });
            });
        ui.add_space(9.0);
        // 记录输入区实际高度，下一帧据此为对话区留出空间
        let used = ui.cursor().top() - start_top;
        if (used - self.input_h).abs() > 0.5 {
            self.input_h = used;
            ctx.request_repaint();
        }
        if model_changed {
            let _ = self.cfg.save();
            let _ = self.cmd_tx.send(AgentCmd::Config(self.cfg.clone()));
        }
        if do_send {
            self.send_input();
        }
        if do_stop {
            self.stop();
        }
    }
}
