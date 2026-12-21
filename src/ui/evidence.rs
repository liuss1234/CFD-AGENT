//! v0.1.59 结果页「预检与证据」卡片：预检结论、证据跳转、报告与复现卡导出。
//!
//! 只读案例内落盘证据；预检与报告生成都是本地文件操作，不启动求解、不联网。

use super::*;

/// 卡片展示状态；每次操作后重建，避免每帧读盘。
#[derive(Clone, Default)]
pub(super) struct EvidenceView {
    pub gate: Option<bool>,
    pub blockers: usize,
    pub warnings: usize,
    /// (code, 标题, 证据路径)
    pub findings: Vec<(String, String, String)>,
    pub report: Option<String>,
    pub card_hash: Option<String>,
    pub message: Option<String>,
    pub error: Option<String>,
    /// 生效中的豁免：(id, code, 有效期)。
    pub waivers: Vec<(String, String, String)>,
    /// 待处理的失败诊断编号；有值时显示「确认重跑」两步确认。
    pub rerun_id: Option<String>,
    pub confirming_rerun: bool,
}

impl App {
    pub(super) fn evidence_ui(&mut self, ui: &mut Ui) {
        let Some(root) = self.case_dir.clone() else { return };
        if self.evidence.is_none() {
            self.evidence = Some(load_view(&root));
        }
        let pal = self.pal;
        ui.horizontal(|ui| {
            ui.heading("预检与证据");
            let refresh = ui.button("刷新");
            crate::harness::on("h:chat.evidence.refresh", crate::harness::Role::Button, &refresh, "刷新");
            if refresh.clicked() {
                self.evidence = Some(load_view(&root));
            }
            if let Some(view) = &self.evidence {
                let (text, color) = match view.gate {
                    Some(true) => ("预检通过", pal.ok),
                    Some(false) => ("预检未通过", pal.accent),
                    None => ("尚未预检", pal.muted),
                };
                ui.label(RichText::new(text).size(10.0).color(color));
                if view.blockers + view.warnings > 0 {
                    ui.label(
                        RichText::new(format!("blocker {} / warning {}", view.blockers, view.warnings))
                            .size(9.5)
                            .color(pal.muted),
                    );
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            let run = ui.button("运行预检");
            crate::harness::on("h:chat.evidence.precheck", crate::harness::Role::Button, &run, "运行预检");
            if run.clicked() {
                let result = crate::precheck::run(&root, &self.cfg);
                self.evidence = Some(match result {
                    Ok(report) => view_from_report(&report),
                    Err(error) => EvidenceView { error: Some(format!("预检失败：{error:#}")), ..Default::default() },
                });
            }
            let report = ui.button("生成证据报告");
            crate::harness::on("h:chat.evidence.report", crate::harness::Role::Button, &report, "生成证据报告");
            if report.clicked() {
                let result = crate::report::build(&root, &self.cfg);
                let mut view = self.evidence.clone().unwrap_or_default();
                match result {
                    Ok(report) => {
                        view.report = Some(report.path.display().to_string());
                        view.card_hash = Some(report.card.deterministic_hash.clone());
                        view.message = Some("证据报告已生成（离线 HTML）".into());
                        view.error = None;
                    }
                    Err(error) => view.error = Some(format!("报告生成失败：{error:#}")),
                }
                self.evidence = Some(view);
            }
            let card = ui.button("导出复现卡");
            crate::harness::on("h:chat.evidence.card", crate::harness::Role::Button, &card, "导出复现卡");
            if card.clicked() {
                let result = crate::repro::build(&root, &self.cfg)
                    .and_then(|card| crate::repro::export(&root, &card).map(|path| (path, card.deterministic_hash)));
                let mut view = self.evidence.clone().unwrap_or_default();
                match result {
                    Ok((path, hash)) => {
                        view.card_hash = Some(hash);
                        view.message = Some(format!("复现卡：{}", path.display()));
                        view.error = None;
                    }
                    Err(error) => view.error = Some(format!("复现卡导出失败：{error:#}")),
                }
                self.evidence = Some(view);
            }
        });
        let Some(view) = self.evidence.clone() else { return };
        if let Some(message) = &view.message {
            ui.label(RichText::new(message).size(10.0).color(pal.muted));
        }
        if let Some(error) = &view.error {
            ui.label(RichText::new(error).size(10.0).color(pal.accent));
        }
        if let Some(hash) = &view.card_hash {
            ui.label(RichText::new(format!("确定性哈希 {hash}")).size(9.5).color(pal.muted));
        }
        if let Some(path) = &view.report {
            let open = ui.button("打开报告");
            crate::harness::on("h:chat.evidence.open_report", crate::harness::Role::Button, &open, "打开报告");
            if open.clicked() {
                if let Err(error) = crate::markdown::open_path(std::path::Path::new(path)) {
                    self.evidence = Some(EvidenceView { error: Some(format!("打开报告失败：{error:#}")), ..view.clone() });
                }
            }
        }
        for (code, title, evidence) in view.findings.iter().take(4) {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("[{code}] {title}")).size(10.0).color(pal.text));
                let open = ui.small_button("证据");
                crate::harness::on("h:chat.evidence.open", crate::harness::Role::Button, &open, "证据");
                if open.clicked() {
                    let path = evidence.split('#').next().unwrap_or(evidence);
                    let target = if std::path::Path::new(path).is_absolute() { PathBuf::from(path) } else { root.join(path) };
                    if let Err(error) = crate::markdown::open_path(&target) {
                        self.evidence = Some(EvidenceView { error: Some(format!("打开证据失败：{error:#}")), ..view.clone() });
                    }
                }
            });
        }
        if view.findings.len() > 4 {
            ui.label(RichText::new(format!("另有 {} 条结论，见预检报告", view.findings.len() - 4)).size(9.5).color(pal.muted));
        }
        // 生效中的豁免：显示有效期并允许撤销；旧记录保留在 waivers.json 供追溯。
        for (id, code, expires_at) in view.waivers.iter().take(4) {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(format!("豁免 {code}（{id}，至 {expires_at}）")).size(10.0).color(pal.text));
                let revoke = ui.small_button("撤销");
                crate::harness::on("h:chat.evidence.revoke_waiver", crate::harness::Role::Button, &revoke, "撤销");
                if revoke.clicked() {
                    let mut next = view.clone();
                    match crate::precheck::revoke_waiver(&root, id, None) {
                        Ok(waiver) => {
                            next.message = Some(format!("已撤销豁免 {}（{}）", waiver.code, waiver.id));
                            next.error = None;
                        }
                        Err(error) => next.error = Some(format!("撤销豁免失败：{error:#}")),
                    }
                    self.evidence = Some(next);
                }
            });
        }
        // 人工确认重跑：模型不能自签，必须由界面写入 rerun-request.json。
        if let Some(id) = &view.rerun_id {
            ui.horizontal_wrapped(|ui| {
                if view.confirming_rerun {
                    ui.label(RichText::new("确认授权一次重跑？仍失败需人工复核。").size(10.0).color(pal.accent));
                    let yes = ui.small_button("确认重跑");
                    crate::harness::on("h:chat.evidence.rerun_confirm", crate::harness::Role::Button, &yes, "确认重跑");
                    if yes.clicked() {
                        let mut next = view.clone();
                        match crate::diagnosis::request_rerun(&root, id, None) {
                            Ok(request) => {
                                next.confirming_rerun = false;
                                next.message = Some(format!(
                                    "已写入人工重跑申请（{}，诊断 {}），模型可据此授权一次",
                                    request.operator, request.diagnosis_id
                                ));
                                next.error = None;
                            }
                            Err(error) => next.error = Some(format!("写入重跑申请失败：{error:#}")),
                        }
                        self.evidence = Some(next);
                    }
                    let no = ui.small_button("取消");
                    if no.clicked() {
                        let mut next = view.clone();
                        next.confirming_rerun = false;
                        self.evidence = Some(next);
                    }
                } else {
                    ui.label(RichText::new(format!("待处理失败诊断 {id}")).size(10.0).color(pal.muted));
                    let ask = ui.small_button("确认重跑…");
                    crate::harness::on("h:chat.evidence.rerun_ask", crate::harness::Role::Button, &ask, "确认重跑");
                    if ask.clicked() {
                        let mut next = view.clone();
                        next.confirming_rerun = true;
                        self.evidence = Some(next);
                    }
                }
            });
        }
    }
}

fn view_from_report(report: &crate::precheck::Report) -> EvidenceView {
    use crate::precheck::Severity;
    EvidenceView {
        gate: Some(report.gate.passed),
        blockers: report.count(Severity::Blocker),
        warnings: report.count(Severity::Warning),
        findings: report
            .findings
            .iter()
            .filter(|finding| finding.severity != Severity::Info)
            .map(|finding| (finding.code.clone(), finding.title.clone(), finding.evidence.clone()))
            .collect(),
        waivers: report
            .waivers
            .iter()
            .filter(|waiver| waiver.revoked_at.is_none())
            .map(|waiver| (waiver.id.clone(), waiver.code.clone(), waiver.expires_at.clone()))
            .collect(),
        report: None,
        card_hash: None,
        message: None,
        error: None,
        rerun_id: None,
        confirming_rerun: false,
    }
}

/// 从案例目录读取最近一次预检结论；没有记录时只显示“尚未预检”。
pub(super) fn load_view(root: &std::path::Path) -> EvidenceView {
    let path = root.join(crate::store::DIR_AGENT).join("precheck/latest.json");
    let mut view = match std::fs::read(&path) {
        Ok(bytes) => match serde_json::from_slice::<crate::precheck::Report>(&bytes) {
            Ok(report) => view_from_report(&report),
            Err(_) => EvidenceView {
                error: Some("预检记录格式不匹配，请重新运行预检".into()),
                ..Default::default()
            },
        },
        Err(_) => EvidenceView::default(),
    };
    let state = crate::diagnosis::rerun_state(root);
    if !state.signature.is_empty() {
        view.rerun_id = Some(state.diagnosis_id.clone());
    }
    view
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 卡片只读案例内 latest.json：闸门状态、计数与证据路径都能还原。
    #[test]
    fn view_restores_gate_and_evidence_from_record() {
        let root = std::env::temp_dir().join(format!("qfa-evidence-{}", crate::run_store::unique_id()));
        std::fs::create_dir_all(root.join("00_agent/precheck")).unwrap();
        std::fs::create_dir_all(root.join("03_project")).unwrap();
        std::fs::write(root.join("03_project/fan.qfx"), b"qfx").unwrap();
        let cfg = crate::config::Config::default();
        let report = crate::precheck::run(&root, &cfg).unwrap();
        let view = load_view(&root);
        assert_eq!(view.gate, Some(report.gate.passed));
        assert_eq!(view.blockers, report.count(crate::precheck::Severity::Blocker));
        assert_eq!(view.findings.len(), report.findings.iter().filter(|finding| finding.severity != crate::precheck::Severity::Info).count());
        assert!(view.error.is_none());
        // 缺失记录时只显示“尚未预检”，不猜测通过。
        let empty = std::env::temp_dir().join(format!("qfa-evidence-empty-{}", crate::run_store::unique_id()));
        std::fs::create_dir_all(&empty).unwrap();
        assert_eq!(load_view(&empty).gate, None);
        let _ = std::fs::remove_dir_all(root);
        let _ = std::fs::remove_dir_all(empty);
    }
}
