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
                let save_resp = ui.add(
                    egui::Button::new(
                        RichText::new("保存")
                            .size(11.0)
                            .strong()
                            .color(pal.on_accent),
                    )
                    .fill(pal.accent)
                    .corner_radius(8)
                    .min_size(Vec2::new(62.0, 24.0)),
                );
                crate::harness::on(
                    "h:settings.top.save",
                    crate::harness::Role::Button,
                    &save_resp,
                    "保存",
                );
                if save_resp.clicked() {
                    if self.draft.load_error.is_some() {
                        self.config_recovery_confirm = true;
                    } else {
                        save = true;
                    }
                }
                let back_resp = ui.add(
                    egui::Button::new(RichText::new("取消").size(11.0).color(pal.muted))
                        .fill(pal.card)
                        .stroke(Stroke::new(1.0_f32, pal.stroke))
                        .corner_radius(8)
                        .min_size(Vec2::new(54.0, 24.0)),
                );
                crate::harness::on(
                    "h:settings.top.back",
                    crate::harness::Role::Button,
                    &back_resp,
                    "取消",
                );
                if back_resp.clicked() {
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
            .show_viewport(ui, |ui, viewport| {
                // 每帧从同一个滚动视口取宽，所有组共享外侧留白；缩放和滚动不沿用旧尺寸。
                let card_width = viewport.width();
                ui.set_width(card_width);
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
                // 每个分组独立成卡片：彩色图标 chip + 彩色标题 + 柔和阴影 + 标签左/控件右
                let c_theme = pal.accent;
                let c_ai = pal.cat_solve;
                let c_geo = pal.cat_geometry;
                let c_qflux = pal.cat_full;
                let c_work = pal.accent;
                let c_ext = pal.cat_solve;

                card_group(ui, card_width, pal, "界面风格", c_theme, GroupIcon::Theme, |ui| {
                    ui.horizontal(|ui| {
                        let dark = ui.radio_value(
                            &mut self.draft.theme,
                            Theme::Dark,
                            Theme::Dark.label(),
                        );
                        crate::harness::on_val(
                            "h:settings.theme.dark",
                            crate::harness::Role::Radio,
                            &dark,
                            Theme::Dark.label(),
                            Theme::Dark.label(),
                        );
                        let qflux = ui.radio_value(
                            &mut self.draft.theme,
                            Theme::Qflux,
                            Theme::Qflux.label(),
                        );
                        crate::harness::on_val(
                            "h:settings.theme.qflux",
                            crate::harness::Role::Radio,
                            &qflux,
                            Theme::Qflux.label(),
                            Theme::Qflux.label(),
                        );
                    });
                });

                card_group(ui, card_width, pal, "多求解器", c_geo, GroupIcon::Extend, |ui| {
                    egui::CollapsingHeader::new("安装位置与接入状态")
                        .id_salt("solver-profiles")
                        .show(ui, |ui| plans::profiles(ui, &mut self.draft, pal));
                });

                card_group(ui, card_width, pal, "AI 引擎", c_ai, GroupIcon::Engine, |ui| {
                    ui.horizontal(|ui| {
                            let provider_openai = ui.radio_value(
                                &mut self.draft.llm.provider,
                                Provider::OpenAi,
                                "OpenAI 兼容",
                            );
                            crate::harness::on_val(
                                "h:settings.ai.provider_openai",
                                crate::harness::Role::Radio,
                                &provider_openai,
                                "OpenAI 兼容",
                                "OpenAI 兼容",
                            );
                            let provider_ollama = ui.radio_value(
                                &mut self.draft.llm.provider,
                                Provider::Ollama,
                                "Ollama 本地",
                            );
                            crate::harness::on_val(
                                "h:settings.ai.provider_ollama",
                                crate::harness::Role::Radio,
                                &provider_ollama,
                                "Ollama 本地",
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
                                    // 右侧先放实际按钮；输入框使用余宽，包含控件边距和 DPI 舍入。
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let clear_resp = ui
                                            .add_enabled(!self.draft.llm.api_key.is_empty(), egui::Button::new("清空").small())
                                            .on_hover_text("清空后点击保存，移除此接口在本机保存的 Key");
                                        crate::harness::on(
                                            "h:settings.ai.clear_key",
                                            crate::harness::Role::Button,
                                            &clear_resp,
                                            "清空",
                                        );
                                        if clear_resp.clicked() {
                                            self.draft.llm.api_key.clear();
                                            self.key_visible = false;
                                            self.connection_result = None;
                                        }
                                        let visible_label = if self.key_visible { "隐藏" } else { "显示" };
                                        let visible_resp = ui.add(
                                            egui::Button::new(
                                                RichText::new(visible_label)
                                                    .size(9.0)
                                                    .color(pal.muted),
                                            )
                                            .fill(Color32::TRANSPARENT)
                                            .stroke(Stroke::NONE),
                                        );
                                        crate::harness::on(
                                            "h:settings.ai.toggle_key_visible",
                                            crate::harness::Role::Button,
                                            &visible_resp,
                                            visible_label,
                                        );
                                        if visible_resp.clicked() {
                                            self.key_visible = !self.key_visible;
                                        }
                                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                            let key_resp = ui.add(
                                                TextEdit::singleline(&mut self.draft.llm.api_key)
                                                    .password(!self.key_visible)
                                                    .hint_text(
                                                        RichText::new("请输入自己的 API Key").color(hint_color(pal)),
                                                    )
                                                    .font(egui::TextStyle::Monospace)
                                                    .desired_width(f32::INFINITY),
                                            );
                                            let key_value = self.draft.llm.api_key.clone();
                                            crate::harness::on_val(
                                                "h:settings.ai.api_key",
                                                crate::harness::Role::Input,
                                                &key_resp,
                                                "API Key",
                                                &key_value,
                                            );
                                        });
                                    });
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
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let busy = self.models_rx.is_some();
                                        let enabled = !busy && !self.draft.llm.api_key.trim().is_empty();
                                        let fetch_resp = ui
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
                                            );
                                        crate::harness::on(
                                            "h:settings.ai.fetch_models",
                                            crate::harness::Role::Button,
                                            &fetch_resp,
                                            "获取模型列表",
                                        );
                                        if fetch_resp.clicked() {
                                            fetch_models = true;
                                        }
                                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                            let model_text = if self.draft.llm.model.trim().is_empty() {
                                                "（未选择）".to_string()
                                            } else {
                                                self.draft.llm.model.trim().to_string()
                                            };
                                            ui.add(egui::Label::new(
                                                RichText::new(model_text).size(9.5).monospace().color(pal.text),
                                            ).wrap());
                                        });
                                    });
                                });
                                ui.horizontal(|ui| {
                                    ui.add_space(82.0);
                                    let hint = if self.model_options.is_empty() {
                                        "在对话页底部切换模型，选择后自动保存。".to_owned()
                                    } else {
                                        format!("已获取 {} 个模型，可在对话页底部切换。", self.model_options.len())
                                    };
                                    ui.add(egui::Label::new(RichText::new(hint).size(9.0).color(pal.muted)).wrap());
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
                        ui.horizontal_wrapped(|ui| {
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
                                let style_resp = ui.add(btn);
                                // 循环内把文案对应的英文键拼进 ID，避免纯下标
                                let style_key = ["strict", "balanced", "flexible"][i];
                                crate::harness::on(
                                    &format!("h:settings.ai.style_{style_key}"),
                                    crate::harness::Role::Button,
                                    &style_resp,
                                    *label,
                                );
                                if style_resp.clicked() {
                                    self.draft.llm.temperature = *value;
                                }
                            }
                            let test_resp = ui
                                .add_enabled(
                                    self.test_rx.is_none(),
                                    egui::Button::new(if self.test_rx.is_some() {
                                        "测试中…"
                                    } else {
                                        "测试连接"
                                    }),
                                );
                            crate::harness::on(
                                "h:settings.ai.test_connection",
                                crate::harness::Role::Button,
                                &test_resp,
                                "测试连接",
                            );
                            if test_resp.clicked() {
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

                });

                // 建模与网格：路径自动关联，识别成功时只读展示，避免用户手填
                card_group(ui, card_width, pal, "建模与网格", c_geo, GroupIcon::Geometry, |ui| {
                    let geo_ok = crate::adapters::detect_exe(
                        &self.draft.geometry.exe,
                        crate::adapters::GEOMETRY_EXE_NAMES,
                    )
                    .is_some();
                    let mesh_ok = crate::adapters::detect_exe(
                        &self.draft.mesh.exe,
                        crate::adapters::MESH_EXE_NAMES,
                    )
                    .is_some();
                    if auto_path_row(ui, "FreeCAD", &self.draft.geometry.exe, geo_ok, pal) {
                        self.start_pick(ctx, picker::Target::GeometryExe);
                    }
                    if auto_path_row(ui, "Gmsh", &self.draft.mesh.exe, mesh_ok, pal) {
                        self.start_pick(ctx, picker::Target::MeshExe);
                    }
                    ui.horizontal_wrapped(|ui| {
                        let geo_vis = ui.checkbox(&mut self.draft.geometry.visualize, "显示建模窗口");
                        crate::harness::on_val(
                            "h:settings.mesh.show_geometry_window",
                            crate::harness::Role::Toggle,
                            &geo_vis,
                            "显示建模窗口",
                            if self.draft.geometry.visualize { "true" } else { "false" },
                        );
                        let mesh_vis = ui.checkbox(&mut self.draft.mesh.visualize, "显示网格窗口");
                        crate::harness::on_val(
                            "h:settings.mesh.show_mesh_window",
                            crate::harness::Role::Toggle,
                            &mesh_vis,
                            "显示网格窗口",
                            if self.draft.mesh.visualize { "true" } else { "false" },
                        );
                    });
                    // 两个分组都有「高级」：CollapsingHeader 默认用标题作文本作 Id，
                    // 同名会共享展开状态（同一帧被切换两次，表现为点了没反应），
                    // 因此必须显式指定不同的 id_salt。
                    let advanced = egui::CollapsingHeader::new("高级")
                        .id_salt("geometry-advanced")
                        .show(ui, |ui| {
                        if self.draft.geometry.visualize
                            && path_row(
                                ui,
                                "FreeCAD GUI",
                                &mut self.draft.geometry.gui_exe,
                                PickMode::File,
                                pal,
                            )
                        {
                            self.start_pick(ctx, picker::Target::GeometryGui);
                        }
                        if self.draft.mesh.visualize
                            && path_row(
                                ui,
                                "网格预览 Python",
                                &mut self.draft.mesh.gui_python,
                                PickMode::File,
                                pal,
                            )
                        {
                            self.start_pick(ctx, picker::Target::MeshGuiPython);
                        }
                        if path_row(
                            ui,
                            "几何校验器",
                            &mut self.draft.geometry.check_exe,
                            PickMode::File,
                            pal,
                        ) {
                            self.start_pick(ctx, picker::Target::GeometryCheck);
                        }
                        labeled(
                            ui,
                            "几何校验参数",
                            &mut self.draft.geometry.check_args_template,
                            "留空使用默认校验",
                            pal,
                        );
                        if path_row(
                            ui,
                            "网格校验器",
                            &mut self.draft.mesh.check_exe,
                            PickMode::File,
                            pal,
                        ) {
                            self.start_pick(ctx, picker::Target::MeshCheck);
                        }
                        labeled(
                            ui,
                            "网格校验参数",
                            &mut self.draft.mesh.check_args_template,
                            "留空使用默认校验",
                            pal,
                        );
                        let redetect = chrome_button_ex(
                            ui,
                            "重新检测本机工具",
                            pal,
                            Some("h:settings.mesh.redetect_tools"),
                        );
                        if redetect.clicked() {
                            crate::adapters::autodetect_config(&mut self.draft);
                        }
                    });
                    crate::harness::on(
                        "h:settings.mesh.advanced",
                        crate::harness::Role::Collapse,
                        &advanced.header_response,
                        "高级",
                    );
                });

                card_group(ui, card_width, pal, "QFLUX", c_qflux, GroupIcon::Qflux, |ui| {
                    let root_ok =
                        crate::adapters::detect_qflux(&self.draft.qflux.root).any();
                    if auto_path_row(ui, "安装目录", &self.draft.qflux.root, root_ok, pal) {
                        self.start_pick(ctx, picker::Target::QfluxRoot);
                    }
                    let auto_host = ui.checkbox(&mut self.draft.qflux.auto_host, "自动启动并核验监听宿主");
                    crate::harness::on_val(
                        "h:settings.qflux.auto_host",
                        crate::harness::Role::Toggle,
                        &auto_host,
                        "自动启动并核验监听宿主",
                        if self.draft.qflux.auto_host { "true" } else { "false" },
                    );
                    let live_gui = ui.checkbox(&mut self.draft.qflux.live_gui, "实时操作 QFLUX 窗口");
                    crate::harness::on_val(
                        "h:settings.qflux.live_gui",
                        crate::harness::Role::Toggle,
                        &live_gui,
                        "实时操作 QFLUX 窗口",
                        if self.draft.qflux.live_gui { "true" } else { "false" },
                    );
                    let qflux_advanced = egui::CollapsingHeader::new("高级")
                        .id_salt("qflux-advanced")
                        .show(ui, |ui| {
                        if path_row(
                            ui,
                            "结果校验 Python",
                            &mut self.draft.qflux.check_exe,
                            PickMode::File,
                            pal,
                        ) {
                            self.start_pick(ctx, picker::Target::QfluxCheck);
                        }
                        // 运行时探测：pyQFlux → 安装目录 Python → 内置 runtime → PATH，
                        // 版本必须与安装目录 python3X.dll 一致，exe 与参数模板成对写入。
                        ui.horizontal_wrapped(|ui| {
                            let probe_runtime = chrome_button_ex(
                                ui,
                                "自动探测运行时",
                                pal,
                                Some("h:settings.qflux.probe_runtime"),
                            );
                            if probe_runtime.clicked() {
                                let probe =
                                    crate::adapters::probe_qflux_runtime(&self.draft.qflux.root);
                                match probe.candidate {
                                    Some(candidate) => {
                                        crate::adapters::apply_runtime(
                                            &mut self.draft.qflux,
                                            &candidate,
                                        );
                                        self.runtime_test_result = None;
                                        let version =
                                            candidate.version.as_deref().unwrap_or("未知");
                                        self.toast(
                                            format!(
                                                "已选择{}（Python {version}）：{}",
                                                candidate.source,
                                                candidate.exe.display()
                                            ),
                                            false,
                                        );
                                    }
                                    None => self.toast(
                                        format!(
                                            "未找到可用运行时：{}",
                                            probe.notes.join("；")
                                        ),
                                        true,
                                    ),
                                }
                            }
                            let testing = self.runtime_test_rx.is_some();
                            let ready = !self.draft.qflux.check_exe.trim().is_empty();
                            let label = if testing {
                                "正在测试…"
                            } else {
                                "测试导入 qfxPyApi"
                            };
                            let test_runtime = chrome_button_ex(
                                ui,
                                label,
                                pal,
                                Some("h:settings.qflux.test_runtime"),
                            );
                            if test_runtime.clicked() && !testing && ready {
                                let exe = self.draft.qflux.check_exe.clone();
                                let template =
                                    if self.draft.qflux.check_args_template.trim().is_empty() {
                                        crate::adapters::default_check_args_template(&exe)
                                            .to_string()
                                    } else {
                                        self.draft.qflux.check_args_template.clone()
                                    };
                                let root = self.draft.qflux.root.clone();
                                let (tx, rx) = std::sync::mpsc::channel();
                                std::thread::spawn(move || {
                                    let result =
                                        crate::adapters::test_runtime_import(&root, &exe, &template)
                                            .map_err(|error| format!("{error:#}"));
                                    let _ = tx.send(result);
                                });
                                self.runtime_test_rx = Some(rx);
                                self.runtime_test_result = None;
                            }
                        });
                        if let Some(version) = crate::adapters::python_minor_in_dir(
                            std::path::Path::new(self.draft.qflux.root.trim()),
                        ) {
                            ui.label(
                                RichText::new(format!(
                                    "安装自带 Python {version}：校验运行时 minor 版本必须一致"
                                ))
                                .size(9.0)
                                .color(pal.muted),
                            );
                        }
                        if let Some(result) = &self.runtime_test_result {
                            let (text, color) = match result {
                                Ok(message) => (format!("导入成功：{message}"), pal.ok),
                                Err(error) => (format!("导入失败：{error}"), pal.err),
                            };
                            ui.add(
                                egui::Label::new(RichText::new(text).size(9.5).color(color))
                                    .wrap(),
                            );
                        }
                        // 厂商改名或安装布局变化时，可在此显式指定宿主入口，避免自动探测失败
                        labeled(
                            ui,
                            "宿主程序",
                            &mut self.draft.qflux.host_exe,
                            "留空自动探测",
                            pal,
                        );
                        ui.label(
                            RichText::new("留空依次探测 QFlux.exe / TF-QFLUX.exe / qfxConsole.exe；可填绝对路径或安装目录下的文件名")
                                .size(9.0)
                                .color(pal.muted),
                        );
                        // 少数安装包只带 TF-QFLUX.exe，旧启动器按 QFlux.exe 探测会判离线：
                        // 一键创建兼容入口，避免用户手动执行 mklink。
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("兼容旧启动器")
                                    .size(10.0)
                                    .color(pal.muted),
                            );
                            let create_alias = chrome_button_ex(
                                ui,
                                "创建 QFlux.exe 别名",
                                pal,
                                Some("h:settings.qflux.create_alias"),
                            );
                            if create_alias.clicked() {
                                match crate::adapters::ensure_qflux_entry(&self.draft.qflux.root) {
                                    Ok(message) => self.toast(message, false),
                                    Err(error) => self.toast(
                                        format!(
                                            "{error:#}；若安装目录在 Program Files，请以管理员身份运行本程序后重试"
                                        ),
                                        true,
                                    ),
                                }
                            }
                        });
                        // 超时配置：命令与求解分开，0 表示不限时
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("命令超时（分钟，0=不限）")
                                    .size(10.0)
                                    .color(pal.muted),
                            );
                            let command_timeout = ui.add(
                                egui::DragValue::new(&mut self.draft.command_timeout_mins)
                                    .range(0..=1440)
                                    .speed(1.0),
                            );
                            crate::harness::on_val(
                                "h:settings.qflux.command_timeout",
                                crate::harness::Role::Slider,
                                &command_timeout,
                                "命令超时（分钟，0=不限）",
                                &format!("{}", self.draft.command_timeout_mins),
                            );
                        });
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new("求解/实时脚本超时（分钟，0=不限，默认120）")
                                    .size(10.0)
                                    .color(pal.muted),
                            );
                            let solve_timeout = ui.add(
                                egui::DragValue::new(&mut self.draft.qflux.solve_timeout_mins)
                                    .range(0..=10080)
                                    .speed(1.0),
                            );
                            crate::harness::on_val(
                                "h:settings.qflux.solve_timeout",
                                crate::harness::Role::Slider,
                                &solve_timeout,
                                "求解/实时脚本超时（分钟，0=不限，默认120）",
                                &format!("{}", self.draft.qflux.solve_timeout_mins),
                            );
                        });
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    "实时模式通过 MCP 绑定 GUI，连接失败不会切换到独立 pyQFlux；离线脚本需关闭实时模式。",
                                )
                                .size(9.5)
                                .color(pal.muted),
                            )
                            .wrap(),
                        );
                    });
                    crate::harness::on(
                        "h:settings.qflux.advanced",
                        crate::harness::Role::Collapse,
                        &qflux_advanced.header_response,
                        "高级",
                    );
                });

                card_group(ui, card_width, pal, "工作目录", c_work, GroupIcon::Folder, |ui| {
                    if auto_path_row(
                        ui,
                        "案例根目录",
                        &self.draft.workspace,
                        !self.draft.workspace.trim().is_empty(),
                        pal,
                    ) {
                        self.start_pick(ctx, picker::Target::Workspace);
                    }
                });

                card_group(ui, card_width, pal, "环境诊断", c_work, GroupIcon::Folder, |ui| {
                    ui.label(RichText::new("检查已保存配置。仅运行版本和依赖探测，不启动 QFLUX 或提交计算。").size(10.0).color(pal.muted));
                    let check=ui.add_enabled(self.diagnostic_rx.is_none() && !self.busy,
                        egui::Button::new(if self.diagnostic_rx.is_some() {"检查中…"} else {"运行本机检查"}));
                    crate::harness::on("h:settings.diagnostics",crate::harness::Role::Button,&check,"运行本机检查");
                    if check.clicked() {
                        let (tx,rx)=std::sync::mpsc::channel();
                        self.diagnostic_lines.clear();
                        let _=self.cmd_tx.send(AgentCmd::Diagnose(tx));
                        self.diagnostic_rx=Some(rx);
                    }
                    if let Some(rx)=&self.diagnostic_rx {
                        match rx.try_recv() {
                            Ok(lines)=>{self.diagnostic_lines=lines;self.diagnostic_rx=None;}
                            Err(TryRecvError::Empty)=>ctx.request_repaint_after(Duration::from_millis(150)),
                            Err(TryRecvError::Disconnected)=>{self.diagnostic_rx=None;self.diagnostic_lines.push("诊断线程已退出，请重试".into());}
                        }
                    }
                    for line in &self.diagnostic_lines {ui.add(egui::Label::new(RichText::new(line).size(11.0)).wrap().selectable(true));}
                    #[cfg(windows)]
                    self.admin_shell_button(ui);
                });

                // ---------------- 技能 & MCP 扩展 ----------------
                card_group(ui, card_width, pal, "技能 · MCP · 知识库", c_ext, GroupIcon::Extend, |ui| {
                    ui.horizontal(|ui| {
                            if tab_label(ui, "技能", self.ext_tab == ExtTab::Skills, pal) {
                                self.ext_tab = ExtTab::Skills;
                            }
                            if tab_label(ui, "MCP", self.ext_tab == ExtTab::Mcp, pal) {
                                self.ext_tab = ExtTab::Mcp;
                            }
                            if tab_label(ui, "知识库", self.ext_tab == ExtTab::Kb, pal) {
                                self.ext_tab = ExtTab::Kb;
                            }
                            // 重扫入口放在页签行右侧，运行期部署的技能无需重启即可看到
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let rescan = chrome_button_ex(
                                    ui,
                                    "重新扫描",
                                    pal,
                                    Some("h:settings.ext.rescan"),
                                );
                                if rescan.clicked() {
                                    self.skills = skill::list();
                                    self.start_kb_scan();
                                    // 文档可能增删改，清空检索缓存避免返回旧结果
                                    kb::invalidate_cache();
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
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let install_resp = ui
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
                                        );
                                    crate::harness::on(
                                        "h:settings.ext.install",
                                        crate::harness::Role::Button,
                                        &install_resp,
                                        "安装",
                                    );
                                    if install_resp.clicked() {
                                        install = true;
                                    }
                                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                        let install_input = ui.add(
                                            egui::TextEdit::singleline(&mut self.skill_install_input)
                                                .hint_text("GitHub 技能仓库地址")
                                                .desired_width(f32::INFINITY)
                                                .font(FontId::proportional(11.0)),
                                        );
                                        let install_text = self.skill_install_input.clone();
                                        crate::harness::on_val(
                                            "h:settings.ext.install_input",
                                            crate::harness::Role::Input,
                                            &install_input,
                                            "GitHub 技能仓库地址",
                                            &install_text,
                                        );
                                    });
                                });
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
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                let skill_toggle = switch(
                                                    ui,
                                                    enabled,
                                                    pal,
                                                    Some(&format!(
                                                        "h:settings.ext.skill_toggle.{}",
                                                        meta.name.to_lowercase()
                                                    )),
                                                    &title,
                                                );
                                                if skill_toggle.clicked() {
                                                    toggle_skill =
                                                        Some((meta.name.clone(), !enabled));
                                                }
                                                if confirming {
                                                    let delete_confirm = ui.add(
                                                        egui::Button::new(
                                                            RichText::new("确认删除")
                                                                .size(10.0)
                                                                .color(pal.err),
                                                        ),
                                                    );
                                                    crate::harness::on(
                                                        &format!(
                                                            "h:settings.ext.skill_delete_confirm.{}",
                                                            meta.name.to_lowercase()
                                                        ),
                                                        crate::harness::Role::Button,
                                                        &delete_confirm,
                                                        "确认删除",
                                                    );
                                                    if delete_confirm.clicked() {
                                                        delete_skill =
                                                            Some(meta.name.clone());
                                                    }
                                                    let cancel_button =
                                                    chrome_button_ex(
                                                        ui,
                                                        "取消",
                                                        pal,
                                                        Some(&format!(
                                                            "h:settings.ext.skill_abort_confirm.{}",
                                                            meta.name.to_lowercase()
                                                        )),
                                                    );
                                                    if cancel_button.clicked() {
                                                        cancel_confirm = true;
                                                    }
                                                } else {
                                                    let delete_id = format!(
                                                        "h:settings.ext.skill_delete.{}",
                                                        meta.name.to_lowercase()
                                                    );
                                                    let delete_button = chrome_button_ex(
                                                        ui,
                                                        "×",
                                                        pal,
                                                        Some(&delete_id),
                                                    )
                                                    .on_hover_text("删除该技能目录");
                                                    if delete_button.clicked() {
                                                        confirm_delete = Some(meta.name.clone());
                                                    }
                                                }
                                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                    ui.add(egui::Label::new(RichText::new(&title).size(11.5).color(pal.text)).wrap());
                                                });
                                            });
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
                        } else if self.ext_tab == ExtTab::Kb {
                            let root = kb::knowledge_root();
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("启用本地知识库").size(11.5).color(pal.text),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let kb_toggle = switch(
                                        ui,
                                        self.draft.kb_enabled,
                                        pal,
                                        Some("h:settings.ext.kb_enabled"),
                                        "启用本地知识库",
                                    );
                                    if kb_toggle.clicked() {
                                        self.draft.kb_enabled = !self.draft.kb_enabled;
                                    }
                                });
                            });
                            ui.label(
                                RichText::new("关闭时不注入提示词、不下发检索工具，不额外消耗 token；开启后模型遇到不确定的问题会先检索知识库。")
                                    .size(9.5)
                                    .color(pal.muted),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                RichText::new(format!("扫描目录：{}", root.display()))
                                    .size(9.5)
                                    .color(pal.muted),
                            );
                            ui.add_space(5.0);
                            if self.kb_docs.is_empty() {
                                empty_hint(
                                    ui,
                                    "知识库为空",
                                    "把 .md / .txt / .pdf 资料放入上述目录后点右上角「重新扫描」（PDF 仅读取文本层）",
                                    pal,
                                );
                            } else {
                                let mut reset = false;
                                ui.horizontal(|ui| {
                                    let summary = if !self.draft.kb_none && self.draft.kb_docs.is_empty() {
                                        format!("{} 篇文档全部参与检索", self.kb_docs.len())
                                    } else {
                                        format!(
                                            "{} / {} 篇文档参与检索",
                                            self.draft.kb_docs.len(),
                                            self.kb_docs.len()
                                        )
                                    };
                                    ui.label(RichText::new(summary).size(10.0).color(pal.muted));
                                    if self.draft.kb_none || !self.draft.kb_docs.is_empty() {
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                let enable_all = chrome_button_ex(
                                                    ui,
                                                    "全部启用",
                                                    pal,
                                                    Some("h:settings.ext.kb_enable_all"),
                                                );
                                                if enable_all.clicked() {
                                                    reset = true;
                                                }
                                            },
                                        );
                                    }
                                });
                                if reset {
                                    self.draft.kb_docs.clear();
                                    self.draft.kb_none = false;
                                }
                                ui.add_space(4.0);
                                let mut toggle_doc: Option<(String, bool)> = None;
                                for meta in self.kb_docs.clone() {
                                    let enabled = kb::doc_enabled(&self.draft, &meta.name);
                                    let size = if meta.size >= 1024 * 1024 {
                                        format!("{:.1} MB", meta.size as f64 / 1048576.0)
                                    } else {
                                        format!("{:.0} KB", meta.size as f64 / 1024.0)
                                    };
                                    egui::Frame::default()
                                        .fill(pal.card)
                                        .stroke(Stroke::new(1.0_f32, pal.stroke))
                                        .corner_radius(8)
                                        .inner_margin(Margin::symmetric(10, 6))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    let doc_toggle = switch(
                                                        ui,
                                                        enabled,
                                                        pal,
                                                        Some(&format!(
                                                            "h:settings.ext.kb_doc_toggle.{}",
                                                            meta.name.to_lowercase()
                                                        )),
                                                        &meta.name,
                                                    );
                                                    if doc_toggle.clicked() {
                                                        toggle_doc = Some((
                                                            meta.name.clone(),
                                                            !enabled,
                                                        ));
                                                    }
                                                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                                                        ui.label(
                                                            RichText::new(&meta.name)
                                                                .size(11.5)
                                                                .color(pal.text),
                                                        );
                                                        ui.label(
                                                            RichText::new(&size)
                                                                .size(9.5)
                                                                .color(pal.muted),
                                                        );
                                                        if meta.title != meta.name {
                                                            ui.label(
                                                                RichText::new(&meta.title)
                                                                    .size(9.5)
                                                                    .color(pal.muted),
                                                            );
                                                        }
                                                        // PDF 必须显示可检索/失败/超限状态与原因。
                                                        if let Some(info) = &meta.pdf {
                                                            let color = if info.status
                                                                == crate::pdf::Status::Ok
                                                            {
                                                                pal.muted
                                                            } else {
                                                                pal.accent
                                                            };
                                                            ui.label(
                                                                RichText::new(kb::pdf_status_text(info))
                                                                    .size(9.5)
                                                                    .color(color),
                                                            )
                                                            .on_hover_text(
                                                                "PDF 只读取文本层，不支持 OCR 与解密；失败文件不参与检索。",
                                                            );
                                                        }
                                                    });
                                                });
                                            });
                                        });
                                    ui.add_space(5.0);
                                }
                                if let Some((name, on)) = toggle_doc {
                                    kb::toggle_doc(&mut self.draft, &self.kb_docs, name, on);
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
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                let mcp_toggle = switch(
                                                    ui,
                                                    enabled,
                                                    pal,
                                                    Some(&format!(
                                                        "h:settings.ext.mcp_toggle.{}",
                                                        name.to_lowercase().replace(' ', "_")
                                                    )),
                                                    &name,
                                                );
                                                if mcp_toggle.clicked() {
                                                    toggle_mcp = Some((idx, !enabled));
                                                }
                                                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                                    ui.add(egui::Label::new(RichText::new(&name).size(11.5).color(pal.text)).wrap());
                                                });
                                            });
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
                        let backup_button = ui.add(egui::Button::new(RichText::new("备份并覆盖").color(pal.on_accent)).fill(pal.err));
                        crate::harness::on(
                            "h:settings.modal.backup_overwrite",
                            crate::harness::Role::Button,
                            &backup_button,
                            "备份并覆盖",
                        );
                        if backup_button.clicked() {
                            confirm = true;
                        }
                        let cancel_button = ui.button("取消");
                        crate::harness::on(
                            "h:settings.modal.dismiss",
                            crate::harness::Role::Button,
                            &cancel_button,
                            "取消",
                        );
                        if cancel_button.clicked() {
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

        #[cfg(windows)]
        self.admin_shell_confirmation(ctx);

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
