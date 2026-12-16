//! v0.1.60 B3 模板库：5 类内置模板、版本化引用、企业标准导入导出与预检偏差检查。
//!
//! 模板只描述“期望设置”，不自动改写工程；历史案例在应用控制目录的
//! `template-control/<案例键>/applied.json` 固定引用具体版本，内置模板升级不会静默改变已引用案例。
//! 控制目录不在案例内，模型无法通过 write_file 绕过 apply/import 伪造引用。

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;
pub const KINDS: [&str; 5] = ["solver", "boundary", "material", "mesh", "repair"];

const BUILTINS: [&str; 5] = [
    include_str!("../assets/templates/solver-baseline.json"),
    include_str!("../assets/templates/boundary-baseline.json"),
    include_str!("../assets/templates/material-air-298k.json"),
    include_str!("../assets/templates/mesh-baseline.json"),
    include_str!("../assets/templates/repair-baseline.json"),
];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Check {
    #[serde(default = "setup_source")]
    pub source: String,
    pub pointer: String,
    pub op: String,
    #[serde(default)]
    pub value: Value,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    pub severity: String,
    pub title: String,
    #[serde(default)]
    pub suggestion: String,
}

fn setup_source() -> String {
    "setup".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Template {
    pub schema: u32,
    pub kind: String,
    pub id: String,
    pub version: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub scope: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub checks: Vec<Check>,
}

/// 历史案例固定的引用记录；只追加/替换同 kind，不随模板升级漂移。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Applied {
    pub kind: String,
    pub id: String,
    pub version: String,
    #[serde(default)]
    pub source: String,
    pub applied_at: String,
}

#[derive(Clone, Debug)]
pub struct Deviation {
    pub code: String,
    pub severity: String,
    pub title: String,
    pub detail: String,
    pub evidence: String,
    pub suggestion: String,
}

pub fn dir(root: &Path) -> PathBuf {
    control_root().join(case_key(root))
}

/// 应用控制目录：生产环境放在配置文件同级，测试环境放临时目录。
fn control_root() -> PathBuf {
    #[cfg(test)]
    {
        return std::env::temp_dir().join("qflux-agent-template-control");
    }
    #[cfg(not(test))]
    {
        crate::config::Config::path()
            .parent()
            .map(|parent| parent.join("template-control"))
            .unwrap_or_else(|| std::env::temp_dir().join("qflux-agent-template-control"))
    }
}

fn case_key(root: &Path) -> String {
    use sha2::{Digest, Sha256};
    let path = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let mut digest = Sha256::new();
    digest.update(path.to_string_lossy().as_bytes());
    format!("{:x}", digest.finalize())[..32].to_string()
}

pub fn builtin() -> Vec<Template> {
    BUILTINS
        .iter()
        .map(|text| serde_json::from_str::<Template>(text).expect("内置模板必须是合法 JSON"))
        .collect()
}

fn library_dir(root: &Path) -> PathBuf {
    dir(root).join("library")
}

fn library(root: &Path) -> Vec<Template> {
    let mut items = Vec::new();
    let Ok(entries) = std::fs::read_dir(library_dir(root)) else { return items };
    for entry in entries.flatten() {
        if let Ok(bytes) = std::fs::read(entry.path()) {
            if let Ok(template) = serde_json::from_slice::<Template>(&bytes) {
                items.push(template);
            }
        }
    }
    items.sort_by(|a, b| (a.kind.as_str(), a.id.as_str(), a.version.as_str()).cmp(&(b.kind.as_str(), b.id.as_str(), b.version.as_str())));
    items
}

pub fn all(root: &Path) -> Vec<Template> {
    let mut items = builtin();
    items.extend(library(root));
    items
}

pub fn find(root: &Path, kind: &str, id: &str, version: &str) -> Option<Template> {
    all(root)
        .into_iter()
        .find(|item| item.kind == kind && item.id == id && item.version == version)
}

fn applied_path(root: &Path) -> PathBuf {
    dir(root).join("applied.json")
}

pub fn load_applied(root: &Path) -> Vec<Applied> {
    std::fs::read(applied_path(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// 固定引用某个模板版本；同一 kind 只保留一条，历史案例不会被更新版本改写。
pub fn apply(root: &Path, kind: &str, id: &str, version: &str) -> Result<Applied> {
    let template = find(root, kind, id, version)
        .with_context(|| format!("模板不存在：{kind}/{id}@{version}"))?;
    if template.checks.is_empty() {
        bail!("模板 {kind}/{id}@{version} 没有检查项，不能应用");
    }
    let mut applied = load_applied(root);
    applied.retain(|item| item.kind != kind);
    let record = Applied {
        kind: kind.into(),
        id: id.into(),
        version: version.into(),
        source: template.source,
        applied_at: crate::store::now_text(),
    };
    applied.push(record.clone());
    std::fs::create_dir_all(dir(root))?;
    crate::run_store::write_json(&applied_path(root), &serde_json::to_value(&applied)?)?;
    Ok(record)
}

fn validate(template: &Template) -> Result<()> {
    if template.schema != SCHEMA {
        bail!("模板 schema 必须为 {SCHEMA}");
    }
    if !KINDS.contains(&template.kind.as_str()) {
        bail!("模板类型不合法：{}；只接受 {:?}", template.kind, KINDS);
    }
    if template.id.trim().is_empty() || template.version.trim().is_empty() {
        bail!("模板 id 与 version 不能为空");
    }
    if template.checks.is_empty() {
        bail!("模板必须至少包含一个检查项");
    }
    for check in &template.checks {
        if !matches!(check.severity.as_str(), "warning" | "blocker" | "info") {
            bail!("检查项 severity 不合法：{}", check.severity);
        }
        if !matches!(check.op.as_str(), "exists" | "contains" | "min" | "max" | "range" | "eq") {
            bail!("检查项 op 不合法：{}", check.op);
        }
        if check.pointer.is_empty() || !check.pointer.starts_with('/') {
            bail!("检查项 pointer 必须是 JSON 指针：{}", check.pointer);
        }
    }
    Ok(())
}

/// 导入企业标准：来源与版本原样保留；同名同版本已存在时拒绝覆盖。
pub fn import(root: &Path, path: &Path, source_label: Option<String>) -> Result<(Template, PathBuf)> {
    let bytes = std::fs::read(path).with_context(|| format!("无法读取模板：{}", path.display()))?;
    let mut template: Template = serde_json::from_slice(&bytes)
        .with_context(|| format!("模板不是合法 JSON：{}", path.display()))?;
    if let Some(label) = source_label.filter(|value| !value.trim().is_empty()) {
        template.source = label;
    }
    if template.source.trim().is_empty() {
        template.source = "imported".into();
    }
    validate(&template)?;
    let directory = library_dir(root);
    std::fs::create_dir_all(&directory)?;
    let file = directory.join(format!("{}-{}-{}.json", template.kind, template.id, template.version));
    if file.exists() {
        bail!("模板已存在：{}；升级请使用新版本号，不能静默覆盖历史引用", file.display());
    }
    crate::run_store::write_json(&file, &serde_json::to_value(&template)?)?;
    Ok((template, file))
}

/// 导出模板到案例内 `04_results/templates/export/`，用于企业标准交换。
pub fn export(root: &Path, template: &Template) -> Result<PathBuf> {
    validate(template)?;
    let directory = root.join(crate::tools::DIR_RESULTS).join("templates").join("export");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join(format!("{}-{}-{}.json", template.kind, template.id, template.version));
    crate::run_store::write_json(&path, &serde_json::to_value(template)?)?;
    Ok(path)
}

fn number_at(value: &Value, pointer: &str) -> Option<f64> {
    value.pointer(pointer).and_then(Value::as_f64)
}

fn violated(check: &Check, setup: &Value, mesh: Option<&Value>) -> bool {
    let source = if check.source == "mesh" { mesh.cloned().unwrap_or(Value::Null) } else { setup.clone() };
    let actual = source.pointer(&check.pointer);
    match check.op.as_str() {
        "exists" => actual.is_none_or(Value::is_null),
        "contains" => actual
            .and_then(Value::as_array)
            .is_none_or(|items| !items.iter().any(|item| item == &check.value)),
        "min" => number_at(&source, &check.pointer)
            .zip(check.value.as_f64())
            .is_none_or(|(actual, want)| actual < want),
        "max" => number_at(&source, &check.pointer)
            .zip(check.value.as_f64())
            .is_none_or(|(actual, want)| actual > want),
        "range" => number_at(&source, &check.pointer)
            .is_none_or(|actual| check.min.is_some_and(|min| actual < min) || check.max.is_some_and(|max| actual > max)),
        "eq" => actual != Some(&check.value),
        _ => true,
    }
}

fn code_for(kind: &str) -> &'static str {
    match kind {
        "solver" => "R9_TEMPLATE_SOLVER",
        "boundary" => "R9_TEMPLATE_BOUNDARY",
        "material" => "R9_TEMPLATE_MATERIAL",
        "mesh" => "R9_TEMPLATE_MESH",
        "repair" => "R9_TEMPLATE_REPAIR",
        _ => "R9_TEMPLATE_SOLVER",
    }
}

/// 按已引用模板检查偏差；缺失版本只告警，不回退到最新版本。
pub fn deviations(root: &Path, setup: Option<&Value>, mesh: Option<&Value>) -> (Vec<Deviation>, Vec<String>) {
    let mut findings = Vec::new();
    let mut missing_versions = Vec::new();
    for applied in load_applied(root) {
        let Some(template) = find(root, &applied.kind, &applied.id, &applied.version) else {
            missing_versions.push(format!("{}/{}@{}", applied.kind, applied.id, applied.version));
            continue;
        };
        let Some(setup) = setup else {
            findings.push(Deviation {
                code: code_for(&applied.kind).into(),
                severity: "warning".into(),
                title: format!("模板 {} 无法核对", template.id),
                detail: format!("案例引用了模板 {}@{}，但缺少 setup 配置。", template.id, template.version),
                evidence: "03_project".into(),
                suggestion: "生成 setup 后再运行预检。".into(),
            });
            continue;
        };
        for check in &template.checks {
            if violated(check, setup, mesh) {
                findings.push(Deviation {
                    code: code_for(&applied.kind).into(),
                    severity: check.severity.clone(),
                    title: format!("{}（{}）", check.title, template.id),
                    detail: format!(
                        "案例引用模板 {}@{}（来源 {}，范围 {}）；{} {} 未满足模板要求。",
                        template.id, template.version, template.source, template.scope,
                        check.source, check.pointer
                    ),
                    evidence: format!(
                        "templates/applied.json#/{}/{}@{}",
                        template.kind, template.id, template.version
                    ),
                    suggestion: check.suggestion.clone(),
                });
            }
        }
    }
    (findings, missing_versions)
}

fn render_list(root: &Path) -> String {
    let applied = load_applied(root);
    let mut lines = vec![format!(
        "模板库（{} 类）：内置 {}，导入 {}，案例引用 {} 条。",
        KINDS.len(),
        builtin().len(),
        library(root).len(),
        applied.len()
    )];
    for template in all(root) {
        lines.push(format!(
            "- {}/{}@{}（{}，{}）{}",
            template.kind,
            template.id,
            template.version,
            template.source,
            template.scope,
            if applied.iter().any(|item| item.kind == template.kind && item.id == template.id && item.version == template.version) {
                " [已引用]"
            } else {
                ""
            }
        ));
    }
    lines.join("\n")
}

/// `qflux_template` 工具入口。
pub fn tool(args: &Value, ctx: &mut crate::tools::ToolCtx) -> Result<String> {
    use crate::tools::common::{get_str, paths::case_root};
    let root = case_root(ctx);
    let action = get_str(args, "action").unwrap_or_else(|| "list".into());
    match action.as_str() {
        "list" => Ok(render_list(&root)),
        "show" => {
            let kind = get_str(args, "kind").unwrap_or_default();
            let id = get_str(args, "id").unwrap_or_default();
            let version = get_str(args, "version").unwrap_or_default();
            let template = find(&root, &kind, &id, &version)
                .with_context(|| format!("模板不存在：{kind}/{id}@{version}"))?;
            Ok(serde_json::to_string_pretty(&template)?)
        }
        "apply" => {
            let kind = get_str(args, "kind").unwrap_or_default();
            let id = get_str(args, "id").unwrap_or_default();
            let version = get_str(args, "version").unwrap_or_default();
            let record = apply(&root, &kind, &id, &version)?;
            Ok(format!(
                "已引用模板：{}/{}@{}（来源 {}，引用时间 {}）。历史案例固定此版本，后续升级不会静默改写。",
                record.kind, record.id, record.version, record.source, record.applied_at
            ))
        }
        "import" => {
            let path = get_str(args, "path").context("import 需要 path 指向企业模板 JSON")?;
            let resolved = crate::tools::common::paths::resolve_path(ctx, &path)?;
            let (template, file) = import(&root, &resolved, get_str(args, "source"))?;
            let shown = file
                .strip_prefix(&root)
                .map(|path| path.display().to_string())
                .unwrap_or_else(|_| {
                    format!(
                        "template-control/{}/{}",
                        case_key(&root),
                        file.strip_prefix(dir(&root)).unwrap_or(&file).display()
                    )
                });
            Ok(format!(
                "已导入模板：{}/{}@{}（来源 {}）\n落盘：{}",
                template.kind,
                template.id,
                template.version,
                template.source,
                shown
            ))
        }
        "export" => {
            let kind = get_str(args, "kind").unwrap_or_default();
            let id = get_str(args, "id").unwrap_or_default();
            let version = get_str(args, "version").unwrap_or_default();
            let template = find(&root, &kind, &id, &version)
                .with_context(|| format!("模板不存在：{kind}/{id}@{version}"))?;
            let path = export(&root, &template)?;
            Ok(format!(
                "已导出模板：{}（来源 {}，版本 {}）",
                path.strip_prefix(&root).unwrap_or(&path).display(),
                template.source,
                template.version
            ))
        }
        "check" => {
            let report = crate::precheck::run(&root, ctx.cfg)?;
            let lines = report
                .findings
                .iter()
                .filter(|finding| finding.code.starts_with("R9_TEMPLATE_"))
                .map(|finding| format!("- [{}] {}：{}", finding.severity.as_str(), finding.code, finding.title))
                .collect::<Vec<_>>();
            Ok(format!(
                "模板偏差检查：{} 条。\n{}",
                lines.len(),
                if lines.is_empty() { "- 未发现模板偏差（或案例尚未引用模板）".to_string() } else { lines.join("\n") }
            ))
        }
        other => bail!("未知模板动作：{other}；只接受 list / show / apply / import / export / check"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::precheck::samples;
    use serde_json::json;

    fn case(name: &str, setup: Option<Value>, mesh: Option<Value>) -> samples::Case {
        samples::make(name, mesh.or_else(|| Some(samples::base_mesh())), setup.or_else(|| Some(samples::base_setup())), Some(4096))
    }

    /// TC-B3-01：5 类模板都有最小可用样例，字段齐全。
    #[test]
    fn five_template_kinds_are_available() {
        let builtin = builtin();
        assert_eq!(builtin.len(), 5);
        for kind in KINDS {
            let template = builtin.iter().find(|item| item.kind == kind).expect(kind);
            assert!(!template.checks.is_empty());
            assert!(!template.version.is_empty() && !template.source.is_empty() && !template.scope.is_empty());
        }
    }

    /// TC-B3-02/05：引用固定版本；新增版本不静默改写历史案例。
    #[test]
    fn applied_version_is_pinned_and_not_rewritten() {
        let case = case("template-pin", None, None);
        let applied = apply(&case.root, "solver", "solver-baseline", "v0.1.60.1").unwrap();
        assert_eq!(applied.version, "v0.1.60.1");
        let mut upgraded: Template = find(&case.root, "solver", "solver-baseline", "v0.1.60.1").unwrap();
        upgraded.version = "v0.1.60.2".into();
        let directory = library_dir(&case.root);
        std::fs::create_dir_all(&directory).unwrap();
        crate::run_store::write_json(&directory.join("solver-solver-baseline-v0.1.60.2.json"), &serde_json::to_value(&upgraded).unwrap()).unwrap();
        let still = load_applied(&case.root);
        assert_eq!(still.len(), 1);
        assert_eq!(still[0].version, "v0.1.60.1", "历史引用不得被新版本改写");
        // 历史案例的预检结论不因模板升级而改变。
        let before = crate::precheck::run(&case.root, &crate::config::Config::default()).unwrap();
        let before_codes = before.findings.iter().map(|finding| (finding.code.clone(), finding.evidence.clone())).collect::<Vec<_>>();
        let after = crate::precheck::run(&case.root, &crate::config::Config::default()).unwrap();
        let after_codes = after.findings.iter().map(|finding| (finding.code.clone(), finding.evidence.clone())).collect::<Vec<_>>();
        assert_eq!(before_codes, after_codes, "模板升级不得改写历史案例结论");
        assert!(!after_codes.iter().any(|(code, _)| code == "R9_TEMPLATE_VERSION_MISSING"));
    }

    /// TC-B3-03：5 类模板各有偏差样本，预检输出 warning/blocker 与证据。
    #[test]
    fn five_deviation_samples_are_detected() {
        let cases = [
            ("solver", json!({"solver": {"cores": 0, "max_residual": 0.1, "max_iterations": 50}}), None),
            ("boundary", json!({"boundaries": ["Wall"]}), None),
            ("material", json!({"physics": {"density_kg_m3": 0.2, "viscosity_Pa_s": 0.01, "temperature_K": 400.0}}), None),
            ("mesh", json!({}), Some(json!({"kind": "mesh", "units": "m", "dimension": 3, "cells": 10, "nodes": 8, "bbox": [[-1.0, -1.0, 0.0], [1.0, 1.0, 2.0]], "min_sicn": 0.01, "physical_groups": [{"dimension": 2, "name": "Wall"}]}))),
            ("repair", json!({"repair": {"max_retries": 9}}), None),
        ];
        for (kind, patch, mesh) in cases {
            let mut setup = samples::base_setup();
            for (key, value) in patch.as_object().unwrap() {
                setup[key] = value.clone();
            }
            let case = case(&format!("template-dev-{kind}"), Some(setup), mesh);
            let template = builtin().into_iter().find(|item| item.kind == kind).unwrap();
            apply(&case.root, &template.kind, &template.id, &template.version).unwrap();
            let report = crate::precheck::run(&case.root, &crate::config::Config::default()).unwrap();
            let finding = report.findings.iter().find(|finding| finding.code == code_for(kind));
            assert!(finding.is_some(), "{kind} 偏差未识别：{:?}", report.findings.iter().map(|f| &f.code).collect::<Vec<_>>());
            assert!(!finding.unwrap().evidence.is_empty(), "{kind} 缺少证据");
            assert!(
                finding.unwrap().evidence.contains(&format!("{}@{}", template.id, template.version)),
                "{kind} 证据未包含模板 id/版本：{}",
                finding.unwrap().evidence
            );
        }
    }

    /// TC-B3-04：3 个企业标准导入/导出成功，来源可见且 round-trip 一致。
    #[test]
    fn import_export_round_trip_three_templates() {
        let case = case("template-import", None, None);
        for (index, kind) in ["solver", "material", "repair"].iter().enumerate() {
            let mut template = builtin().into_iter().find(|item| item.kind == *kind).unwrap();
            template.id = format!("corp-{kind}");
            template.version = format!("v0.1.60.{}", index + 1);
            template.source = "企业标准".into();
            let file = dir(&case.root).join(format!("input-{kind}.json"));
            std::fs::create_dir_all(dir(&case.root)).unwrap();
            crate::run_store::write_json(&file, &serde_json::to_value(&template).unwrap()).unwrap();
            let (imported, _) = import(&case.root, &file, None).unwrap();
            assert_eq!(imported.source, "企业标准");
            let exported = export(&case.root, &imported).unwrap();
            let back: Template = serde_json::from_slice(&std::fs::read(exported).unwrap()).unwrap();
            assert_eq!(back.id, template.id);
            assert_eq!(back.version, template.version);
            assert_eq!(back.source, "企业标准");
        }
    }
}
