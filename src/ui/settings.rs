//! 设置页（模型 · 工具 · 扩展）。
//!
//! 拆分自 `ui.rs`，仅做位置搬移，行为保持不变。

use super::widgets::*;
use super::*;

impl App {
    pub(super) fn settings_ui(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let mut save = false;
        let mut back = false;
        let mut test = false;
        let mut fetch_models = false;
        let mut install = false;
        let mut recovery_confirmed = false;

        // 技能安装任务在后台线程执行；回到设置页时收取结果并刷新列表
        let job_result = self.skill_job.as_ref().map(|rx| rx.try_recv());
        match job_result {
            Some(Ok(Ok(name))) => {
                self.skill_job = None;
                self.skills = skill::list();
                self.skill_install_input.clear();
                self.toast(format!("技能已安装：{name}"), false);
            }
            Some(Ok(Err(e))) => {
                self.skill_job = None;
                self.toast(format!("技能安装失败：{e}"), true);
            }
            Some(Err(TryRecvError::Disconnected)) => {
                self.skill_job = None;
                self.toast("技能安装线程已退出".into(), true);
            }
            _ => {}
        }

        // 顶部固定操作栏：保存/取消始终可见，不随长内容滚走
        ui.horizontal(|ui| {
            ui.add_space(2.0);
            ui.label(RichText::new("设置").size(14.0).strong().color(pal.text));
            ui.add_space(6.0);
            ui.label(
                RichText::new("模型 · 工具 · 扩展")
                    .size(9.5)
                    .color(pal.muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("保存")
                                .size(11.0)
                                .strong()
                                .color(pal.on_accent),
                        )
                        .fill(pal.accent)
                        .corner_radius(8)
                        .min_size(Vec2::new(62.0, 24.0)),
                    )
                    .clicked()
                {
                    if self.draft.load_error.is_some() {
                        self.config_recovery_confirm = true;
                    } else {
                        save = true;
                    }
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("取消").size(11.0).color(pal.muted))
                            .fill(pal.card)
                            .stroke(Stroke::new(1.0_f32, pal.stroke))
                            .corner_radius(8)
                            .min_size(Vec2::new(54.0, 24.0)),
                    )
                    .clicked()
                {
                    back = true;
                }
            });
        });
        ui.add_space(5.0);
        let (hline_rect, _) =
            ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().hline(
            hline_rect.x_range(),
            hline_rect.center().y,
            Stroke::new(1.0_f32, pal.stroke),
        );
        ui.add_space(8.0);

        let height = (ui.available_height() - 6.0).max(120.0);
        ScrollArea::vertical()
            .drag_to_scroll(false)
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // 固定为当前视口宽度，避免窗口拖拽后沿用旧的内容宽度。
                ui.set_width(ui.available_width());
                if let Some(error) = self.draft.load_error.as_deref() {
                    egui::Frame::default()
                        .fill(pal.err.gamma_multiply(0.10))
                        .stroke(Stroke::new(1.0_f32, pal.err))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(10, 8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new("配置未加载，原文件已保护").strong().color(pal.err));
                            ui.label(RichText::new(error).size(10.0).color(pal.text));
                            ui.label(RichText::new("普通保存不会覆盖它。若要使用当前页面的设置替换，请点“保存”并在二次确认中确认备份。")
                                .size(10.0).color(pal.muted));
                        });
                    ui.add_space(8.0);
                }
                egui::Frame::default()
                    .fill(pal.card)
                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        section(ui, "界面风格", pal);
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.draft.theme, Theme::Dark, Theme::Dark.label());
                            ui.radio_value(
                                &mut self.draft.theme,
                                Theme::Qflux,
                                Theme::Qflux.label(),
                            );
                        });
                        ui.checkbox(
                            &mut self.draft.show_process,
                            RichText::new("对话区展示中间过程").size(11.0),
                        );

                        section(ui, "多智能体 · V0.2", pal);
                        let team = &mut self.draft.team;
                        ui.checkbox(&mut team.enabled, "按需派单，每轮最多一批");
                        if team.enabled {
                            ui.horizontal_wrapped(|ui| {
                                ui.label("每轮模型调用上限");
                                ui.add(egui::DragValue::new(&mut team.calls).range(3..=300));
                                ui.label("Token 预算");
                                ui.add(egui::DragValue::new(&mut team.tokens).range(1000..=2_000_000).speed(500));
                            });
                            ui.horizontal_wrapped(|ui| {
                                ui.label("并发专家上限");
                                ui.add(egui::DragValue::new(&mut team.parallel).range(1..=3));
                                ui.small("1 仅单项，2–3 开启批量派单");
                            });
                            ui.small("一批最多 3 项。独立请求可并行，写入和运行按顺序执行。");
                            ui.checkbox(&mut team.run_scripts, "允许专家直接运行新建的建模和网格脚本");
                            ui.small("脚本使用本机程序权限运行，无进程沙箱。关闭时专家仍可保存文件、核验求解输入。");
                            ui.small("主控与专家共享预算，含缓存输入。请求前估算，实际用量可能超出。");
                        }

                        section(ui, "AI 引擎", pal);
                        ui.horizontal(|ui| {
                            ui.radio_value(
                                &mut self.draft.llm.provider,
                                Provider::OpenAi,
                                "OpenAI 兼容",
                            );
                            ui.radio_value(
                                &mut self.draft.llm.provider,
                                Provider::Ollama,
                                "Ollama 本地",
                            );
                        });
                        match self.draft.llm.provider {
                            Provider::OpenAi => {
                                let previous_url = self.draft.llm.base_url.clone();
                                labeled(
                                    ui,
                                    "Base URL",
                                    &mut self.draft.llm.base_url,
                                    "https://api.deepseek.com/v1",
                                    pal,
                                );
                                if self.draft.llm.base_url != previous_url {
                                    // 换接口后旧凭证与旧模型名都失效：Key 必须重新填写，
                                    // 模型留空，待「获取模型列表」后自动选中新接口首个可用模型。
                                    self.draft.llm.api_key.clear();
                                    self.draft.llm.model.clear();
                                    self.key_visible = false;
                                    self.connection_result = None;
                                }
                                // 密钥默认掩码显示，点「显示」才临时明文展示
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [82.0, 20.0],
                                        egui::Label::new(
                                            RichText::new("API Key").size(10.0).color(pal.muted),
                                        ),
                                    );
                                    let w = (ui.available_width() - 82.0).max(72.0);
                                    ui.add(
                                        TextEdit::singleline(&mut self.draft.llm.api_key)
                                            .password(!self.key_visible)
                                            .hint_text(
                                                RichText::new("请输入自己的 API Key").color(hint_color(pal)),
                                            )
                                            .font(egui::TextStyle::Monospace)
                                            .desired_width(w),
                                    );
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(if self.key_visible {
                                                    "隐藏"
                                                } else {
                                                    "显示"
                                                })
                                                .size(9.0)
                                                .color(pal.muted),
                                            )
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE),
                                        )
                                        .clicked()
                                    {
                                        self.key_visible = !self.key_visible;
                                    }
                                    if ui.add_enabled(!self.draft.llm.api_key.is_empty(), egui::Button::new("清空").small())
                                        .on_hover_text("清空后点击保存，移除此接口在本机保存的 Key")
                                        .clicked() {
                                        self.draft.llm.api_key.clear();
                                        self.key_visible = false;
                                        self.connection_result = None;
                                    }
                                });
                                ui.label(RichText::new(if self.draft.llm.api_key.is_empty() {
                                    "未配置 Key，请填写你自己的凭证。"
                                } else if cfg!(windows) {
                                    "Key 已填写；保存后仅记住在本机当前 Windows 账户。"
                                } else {
                                    "Key 已填写；保存后记住在当前用户配置中。"
                                }).size(9.0).color(pal.muted));
                                // 模型由对话页底部下拉统一选择（选择即保存生效）；
                                // 设置页只读展示当前值，避免两处输入不一致导致模型名失效。
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [82.0, 20.0],
                                        egui::Label::new(
                                            RichText::new("当前模型").size(10.0).color(pal.muted),
                                        ),
                                    );
                                    // 预留右侧按钮与状态文字宽度，剩余给模型名（超长截断）
                                    let model_w = (ui.available_width() - 196.0).max(60.0);
                                    let model_text = if self.draft.llm.model.trim().is_empty() {
                                        "（未选择）".to_string()
                                    } else {
                                        self.draft.llm.model.trim().to_string()
                                    };
                                    ui.add_sized(
                                        [model_w, 20.0],
                                        egui::Label::new(
                                            RichText::new(model_text)
                                                .size(9.5)
                                                .color(if self.draft.llm.model.trim().is_empty() {
                                                    pal.muted
                                                } else {
                                                    pal.text
                                                })
                                                .monospace(),
                                        )
                                        .truncate(),
                                    );
                                    let busy = self.models_rx.is_some();
                                    let enabled = !busy && !self.draft.llm.api_key.trim().is_empty();
                                    if ui
                                        .add_enabled(
                                            enabled,
                                            egui::Button::new(if busy {
                                                "获取中…"
                                            } else {
                                                "获取模型列表"
                                            })
                                            .small(),
                                        )
                                        .on_hover_text(
                                            "调用接口 GET /models 读取可用模型，结果填充到对话页模型下拉",
                                        )
                                        .clicked()
                                    {
                                        fetch_models = true;
                                    }
                                    if !self.model_options.is_empty() {
                                        ui.label(
                                            RichText::new(format!(
                                                "已获取 {} 个模型",
                                                self.model_options.len()
                                            ))
                                            .size(9.0)
                                            .color(pal.muted),
                                        );
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.add_space(88.0);
                                    ui.label(
                                        RichText::new(
                                            "模型在对话页底部下拉中切换，选择后立即生效并保存；此处仅显示当前值。",
                                        )
                                        .size(9.0)
                                        .color(pal.muted),
                                    );
                                });
                            }
                            Provider::Ollama => {
                                labeled(
                                    ui,
                                    "服务地址",
                                    &mut self.draft.llm.ollama_base_url,
                                    "http://127.0.0.1:11434",
                                    pal,
                                );
                                labeled(
                                    ui,
                                    "模型",
                                    &mut self.draft.llm.ollama_model,
                                    "qwen2.5:7b",
                                    pal,
                                );
                                ui.label(
                            RichText::new(
                                "需先启动 ollama serve，并已 ollama pull 该模型（需支持工具调用）",
                            )
                            .size(9.5)
                            .color(pal.muted),
                        );
                            }
                        }
                        // 用「严谨 / 平衡 / 灵活」替代温度数值，避免滚动误改与术语困惑
                        ui.horizontal(|ui| {
                            ui.add_sized(
                                [82.0, 20.0],
                                egui::Label::new(
                                    RichText::new("回答风格").size(10.0).color(pal.muted),
                                ),
                            );
                            let cur = if self.draft.llm.temperature < 0.25 {
                                0
                            } else if self.draft.llm.temperature < 0.6 {
                                1
                            } else {
                                2
                            };
                            for (i, (label, value)) in
                                [("严谨", 0.1_f32), ("平衡", 0.4), ("灵活", 0.8)]
                                    .iter()
                                    .enumerate()
                            {
                                let active = cur == i;
                                let btn = egui::Button::new(
                                    RichText::new(*label).size(10.0).color(if active {
                                        pal.accent
                                    } else {
                                        pal.muted
                                    }),
                                )
                                .fill(if active {
                                    pal.accent_soft
                                } else {
                                    Color32::TRANSPARENT
                                })
                                .stroke(Stroke::new(
                                    1.0_f32,
                                    if active {
                                        pal.accent.gamma_multiply(0.4)
                                    } else {
                                        pal.stroke
                                    },
                                ))
                                .corner_radius(6)
                                .min_size(Vec2::new(0.0, 20.0));
                                if ui.add(btn).clicked() {
                                    self.draft.llm.temperature = *value;
                                }
                            }
                            if ui
                                .add_enabled(
                                    self.test_rx.is_none(),
                                    egui::Button::new(if self.test_rx.is_some() {
                                        "测试中…"
                                    } else {
                                        "测试连接"
                                    }),
                                )
                                .clicked()
                            {
                                test = true;
                            }
                        });
                        if let Some(result) = &self.connection_result {
                            let (label, color) = match result {
                                Ok(message) => (format!("上次测试成功：{message}"), pal.ok),
                                Err(message) => (format!("上次测试失败：{message}"), pal.err),
                            };
                            ui.add(
                                egui::Label::new(RichText::new(label).size(11.0).color(color))
                                    .wrap()
                                    .selectable(true),
                            );
                        }

                        section(ui, "几何工具", pal);
                        if path_row(
                            ui,
                            "安装路径",
                            &mut self.draft.geometry.exe,
                            PickMode::File,
                            pal,
                        ) {
                            self.link_geometry();
                        }

                        ui.checkbox(&mut self.draft.geometry.visualize, "建模时显示 FreeCAD 窗口");
                        if self.draft.geometry.visualize {
                            path_row(ui,"FreeCAD GUI",&mut self.draft.geometry.gui_exe,PickMode::File,pal);
                            ui.label("GUI 路径留空则从 FreeCADCmd 同目录定位；脚本结束后窗口保留，产物另行校验。");
                        }
                        section(ui, "网格软件", pal);
                        if path_row(
                            ui,
                            "安装路径",
                            &mut self.draft.mesh.exe,
                            PickMode::File,
                            pal,
                        ) {
                            self.link_mesh();
                        }
                        ui.checkbox(&mut self.draft.mesh.visualize, "划分时显示 Gmsh 窗口");
                        if self.draft.mesh.visualize {
                            path_row(ui,"网格预览 Python",&mut self.draft.mesh.gui_python,PickMode::File,pal);
                            ui.label("需要该 Python 的 gmsh 模块支持 FLTK。可视化使用此 API，日志显示实际版本；默认 python。");
                        }
                        ui.collapsing("产物校验设置",|ui| {
                            path_row(ui,"几何校验器",&mut self.draft.geometry.check_exe,PickMode::File,pal);
                            labeled(ui,"几何校验参数",&mut self.draft.geometry.check_args_template,"留空使用默认校验",pal);
                            path_row(ui,"网格校验器",&mut self.draft.mesh.check_exe,PickMode::File,pal);
                            labeled(ui,"网格校验参数",&mut self.draft.mesh.check_args_template,"留空使用默认校验",pal);
                            ui.label("默认由 FreeCAD 独立回读几何，由 python+gmsh 回读网格；缺少依赖时会明确提示未通过校验。");
                        });

                        section(ui, "QFLUX", pal);
                        path_row(ui,"结果校验 Python",&mut self.draft.qflux.check_exe,PickMode::File,pal);
                        if path_row(
                            ui,
                            "安装根目录",
                            &mut self.draft.qflux.root,
                            PickMode::Folder,
                            pal,
                        ) {
                            self.link_qflux();
                        }
                        ui.label(
                            RichText::new("选定安装目录后自动识别所需可执行文件，无需逐项填写")
                                .size(9.0)
                                .color(pal.muted),
                        );
                        ui.checkbox(&mut self.draft.qflux.auto_host, "控制 QFLUX 前自动启动并核验监听宿主");
                        ui.checkbox(&mut self.draft.qflux.live_gui, "实时操作 QFLUX 窗口（导入、设置与后处理）");
                        ui.add(egui::Label::new(RichText::new("实时模式通过 MCP 绑定 GUI，连接失败不会切换到独立 pyQFlux。命令行求解与内部独立验收仍在后台运行；离线脚本需明确关闭实时模式。")
                            .size(9.5).color(pal.muted)).wrap());
                        ui.add(egui::Label::new(RichText::new("MCP 通道连接成功不代表宿主已就绪；无宿主时拦截控制操作，多个宿主须明确选择。")
                            .size(9.5).color(pal.muted)).wrap());
                        // 超时配置：命令与求解分开，0 表示不限时
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("命令超时（分钟，0=不限）")
                                    .size(10.0)
                                    .color(pal.muted),
                            );
                            ui.add(
                                egui::DragValue::new(&mut self.draft.command_timeout_mins)
                                    .range(0..=1440)
                                    .speed(1.0),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("求解超时（分钟，0=不限）")
                                    .size(10.0)
                                    .color(pal.muted),
                            );
                            ui.add(
                                egui::DragValue::new(&mut self.draft.qflux.solve_timeout_mins)
                                    .range(0..=10080)
                                    .speed(1.0),
                            );
                        });

                        section(ui, "工作目录", pal);
                        path_row(
                            ui,
                            "案例根目录",
                            &mut self.draft.workspace,
                            PickMode::Folder,
                            pal,
                        );

                        // ---------------- 技能 & MCP 扩展 ----------------
                        section(ui, "技能与 MCP", pal);
                        ui.horizontal(|ui| {
                            if tab_label(ui, "技能", self.ext_tab == ExtTab::Skills, pal) {
                                self.ext_tab = ExtTab::Skills;
                            }
                            if tab_label(ui, "MCP", self.ext_tab == ExtTab::Mcp, pal) {
                                self.ext_tab = ExtTab::Mcp;
                            }
                            // 重扫入口放在页签行右侧，运行期部署的技能无需重启即可看到
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if chrome_button(ui, "重新扫描", pal).clicked() {
                                    self.skills = skill::list();
                                }
                            });
                        });
                        ui.add_space(6.0);
                        if self.ext_tab == ExtTab::Skills {
                            // 显示实际扫描目录，便于核对界面与提示词读的是同一处
                            ui.label(
                                RichText::new(format!(
                                    "扫描目录：{}",
                                    skill::skills_root().display()
                                ))
                                .size(9.5)
                                .color(pal.muted),
                            );
                            ui.add_space(5.0);
                            // 新增：从 GitHub 仓库安装技能（后台执行，不阻塞界面）
                            let installing = self.skill_job.is_some();
                            ui.horizontal(|ui| {
                                let edit_w = (ui.available_width() - 64.0).max(120.0);
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.skill_install_input)
                                        .hint_text("GitHub 技能仓库地址，如 https://github.com/owner/skill")
                                        .desired_width(edit_w)
                                        .font(FontId::proportional(11.0)),
                                );
                                if ui
                                    .add_enabled(
                                        !installing
                                            && !self.skill_install_input.trim().is_empty(),
                                        egui::Button::new(
                                            RichText::new(if installing {
                                                "安装中…"
                                            } else {
                                                "安装"
                                            })
                                            .size(11.0),
                                        ),
                                    )
                                    .clicked()
                                {
                                    install = true;
                                }
                            });
                            ui.add_space(6.0);
                            // 已启用但目录缺失的悬挂项：显式报出，避免只看到空白页签
                            let missing = skill::missing_enabled(&self.draft);
                            if !missing.is_empty() {
                                ui.label(
                                    RichText::new(format!(
                                        "已启用但未找到技能目录（提示词中不会生效）：{}",
                                        missing.join("、")
                                    ))
                                    .size(10.0)
                                    .color(pal.err),
                                );
                                ui.add_space(5.0);
                            }
                            let mut any = false;
                            let mut toggle_skill: Option<(String, bool)> = None;
                            // 删除需要二次确认：第一次点 × 只进入确认态，不直接删目录
                            let mut delete_skill: Option<String> = None;
                            let mut confirm_delete: Option<String> = None;
                            let mut cancel_confirm = false;
                            for meta in self.skills.clone() {
                                any = true;
                                let title = if meta.title.trim().is_empty() {
                                    meta.name.clone()
                                } else {
                                    meta.title.clone()
                                };
                                let enabled =
                                    self.draft.enabled_skills.iter().any(|n| n == &meta.name);
                                let confirming =
                                    self.skill_delete_confirm.as_deref() == Some(meta.name.as_str());
                                egui::Frame::default()
                                    .fill(pal.card)
                                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                                    .corner_radius(8)
                                    .inner_margin(Margin::symmetric(10, 6))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&title).size(11.5).color(pal.text),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if switch(ui, enabled, pal).clicked() {
                                                        toggle_skill =
                                                            Some((meta.name.clone(), !enabled));
                                                    }
                                                    if confirming {
                                                        if ui
                                                            .add(egui::Button::new(
                                                                RichText::new("确认删除")
                                                                    .size(10.0)
                                                                    .color(pal.err),
                                                            ))
                                                            .clicked()
                                                        {
                                                            delete_skill =
                                                                Some(meta.name.clone());
                                                        }
                                                        if chrome_button(ui, "取消", pal)
                                                            .clicked()
                                                        {
                                                            cancel_confirm = true;
                                                        }
                                                    } else if chrome_button(ui, "×", pal)
                                                        .on_hover_text("删除该技能目录")
                                                        .clicked()
                                                    {
                                                        confirm_delete = Some(meta.name.clone());
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(5.0);
                            }
                            if !any {
                                let root = skill::skills_root();
                                if root.is_dir() {
                                    empty_hint(
                                        ui,
                                        "技能目录为空",
                                        "把技能放到 <技能名>/SKILL.md 后点「重新扫描」",
                                        pal,
                                    );
                                } else {
                                    empty_hint(
                                        ui,
                                        "未找到技能目录",
                                        &format!("目录不存在：{}", root.display()),
                                        pal,
                                    );
                                }
                            } else if !self.skills.iter().any(|m| {
                                self.draft.enabled_skills.iter().any(|n| n == &m.name)
                            }) {
                                ui.label(
                                    RichText::new("技能已安装但均未启用，提示词中不会注入")
                                        .size(9.5)
                                        .color(pal.muted),
                                );
                            }
                            if let Some((name, on)) = toggle_skill {
                                if on {
                                    if !self.draft.enabled_skills.iter().any(|x| x == &name) {
                                        self.draft.enabled_skills.push(name);
                                    }
                                } else {
                                    self.draft.enabled_skills.retain(|x| x != &name);
                                }
                            }
                            if cancel_confirm {
                                self.skill_delete_confirm = None;
                            }
                            if let Some(name) = confirm_delete {
                                self.skill_delete_confirm = Some(name);
                            }
                            if let Some(name) = delete_skill {
                                match skill::remove(&name) {
                                    Ok(()) => {
                                        self.draft.enabled_skills.retain(|n| n != &name);
                                        self.skill_delete_confirm = None;
                                        self.skills = skill::list();
                                        self.toast(format!("已删除技能：{name}"), false);
                                    }
                                    Err(e) => self.toast(format!("删除失败：{e:#}"), true),
                                }
                            }
                        } else {
                            let mut any = false;
                            let mut toggle_mcp: Option<(usize, bool)> = None;
                            for idx in 0..self.draft.mcp_servers.len() {
                                let name = {
                                    let s = &self.draft.mcp_servers[idx];
                                    if s.name.trim().is_empty() {
                                        format!("MCP {}", idx + 1)
                                    } else {
                                        s.name.clone()
                                    }
                                };
                                let enabled = self.draft.mcp_servers[idx].enabled;
                                any = true;
                                egui::Frame::default()
                                    .fill(pal.card)
                                    .stroke(Stroke::new(1.0_f32, pal.stroke))
                                    .corner_radius(8)
                                    .inner_margin(Margin::symmetric(10, 6))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(&name).size(11.5).color(pal.text),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(Align::Center),
                                                |ui| {
                                                    if switch(ui, enabled, pal).clicked() {
                                                        toggle_mcp = Some((idx, !enabled));
                                                    }
                                                },
                                            );
                                        });
                                    });
                                ui.add_space(5.0);
                            }
                            if !any {
                                empty_hint(
                                    ui,
                                    "暂无已安装的 MCP",
                                    "MCP 工具由 AI 自动接入，接入后会在此列出",
                                    pal,
                                );
                            }
                            if let Some((i, on)) = toggle_mcp {
                                self.draft.mcp_servers[i].enabled = on;
                            }
                        }

                        ui.add_space(8.0);
                    });
            });

        if self.config_recovery_confirm {
            let mut confirm = false;
            let mut cancel = false;
            let response = egui::Modal::new(egui::Id::new("config-recovery-confirm"))
                .show(ctx, |ui| {
                    ui.set_width((ctx.screen_rect().width() - 64.0).clamp(240.0, 460.0));
                    ui.heading("备份后覆盖损坏配置？");
                    ui.label("当前配置解析失败。原文件会先保留为 config.json.bak，并轮转保留最近 3 份备份。确认后，当前设置将写入 config.json。 ");
                    if let Some(error) = self.draft.load_error.as_deref() {
                        ui.add_space(4.0);
                        ui.label(RichText::new(error).size(10.0).color(pal.muted));
                    }
                    ui.add_space(8.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("备份并覆盖").color(pal.on_accent)).fill(pal.err)).clicked() {
                            confirm = true;
                        }
                        if ui.button("取消").clicked() {
                            cancel = true;
                        }
                    });
                });
            if confirm {
                self.config_recovery_confirm = false;
                recovery_confirmed = true;
            } else if cancel || response.should_close() {
                self.config_recovery_confirm = false;
            }
        }

        if install {
            let url = self.skill_install_input.trim().to_string();
            let (tx, rx) = std::sync::mpsc::channel();
            self.skill_job = Some(rx);
            std::thread::spawn(move || {
                let r = skill::install_github(&url).map_err(|e| format!("{e:#}"));
                let _ = tx.send(r);
            });
            self.toast("正在安装技能…".into(), false);
        }
        if fetch_models {
            let cfg = self.draft.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            self.models_rx = Some(rx);
            std::thread::spawn(move || {
                let r = crate::llm::openai::list_models(&cfg.llm).map_err(|e| format!("{e:#}"));
                let _ = tx.send(r);
            });
            self.toast("正在获取模型列表…".into(), false);
        }
        if test {
            self.connection_result = None;
            let cfg = self.draft.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            self.test_rx = Some(rx);
            std::thread::spawn(move || {
                let r = crate::llm::test_connection(&cfg.llm).map_err(|e| format!("{e:#}"));
                let _ = tx.send(r);
            });
            self.toast("正在测试连接…".into(), false);
        }
        if save || recovery_confirmed {
            // 修改安装根目录后保存即可登记 MCP，无需再重启软件才能发现组件。
            crate::mcp::autodetect(&mut self.draft);
            let result = if recovery_confirmed {
                self.draft.save_recovery()
            } else {
                self.draft.save()
            };
            if let Err(e) = result {
                self.toast(format!("保存配置失败：{e}"), true);
            } else {
                // 接口地址更换后，旧接口的模型列表不再适用，立即清空并提示重新获取
                let base_changed = self.cfg.llm.base_url.trim() != self.draft.llm.base_url.trim();
                self.cfg = self.draft.clone();
                self.key_visible = false;
                let _ = self.cmd_tx.send(AgentCmd::Config(self.cfg.clone()));
                self.toast("配置已保存".into(), false);
                if base_changed {
                    self.model_options.clear();
                    crate::config::Config::clear_model_cache();
                    self.toast("接口已更换：模型列表已清空，请重新点击「获取模型列表」".into(), false);
                }
                self.apply_on_top(ctx);
                self.view = View::Chat;
                self.focus_input = true;
            }
        }
        if back {
            self.key_visible = false;
            self.draft = self.cfg.clone();
            self.view = View::Chat;
            self.focus_input = true;
        }
    }
}
