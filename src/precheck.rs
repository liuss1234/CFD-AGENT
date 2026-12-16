//! v0.1.59 A1 求解前预检：8 类规则、blocker/warning/info 三级结论、豁免留痕与阶段闸门。
//!
//! 预检只读案例内已落盘证据（独立回读报告、setup 配置、产物文件），不调用外部程序，
//! 不修改工程文件。缺少某类证据时降级为 info，不凭空判定通过或失败。

use crate::boundary_names;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;
/// blocker/warning 之外的 info 不进闸门，只用于解释预检覆盖范围。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Blocker,
    Warning,
    Info,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Blocker => "blocker",
            Severity::Warning => "warning",
            Severity::Info => "info",
        }
    }
}

/// 一条预检结论；code 稳定，用于豁免与回归比对。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Finding {
    pub rule: String,
    pub code: String,
    pub severity: Severity,
    pub title: String,
    pub detail: String,
    /// 案例内相对路径，可带 `#/json/pointer`，供界面与报告跳转。
    pub evidence: String,
    pub suggestion: String,
}

/// 豁免必须带理由；这里与报告一起留痕，可在复现卡与证据报告中追溯。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Waiver {
    pub code: String,
    pub reason: String,
    pub at: String,
    #[serde(default)]
    pub operator: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Gate {
    pub passed: bool,
    /// 未豁免的 blocker code。
    pub blockers: Vec<String>,
    /// 已豁免但仍记录在案的 blocker code。
    pub waived: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report {
    pub schema: u32,
    pub naming_version: String,
    pub generated_at: String,
    pub findings: Vec<Finding>,
    pub waivers: Vec<Waiver>,
    pub gate: Gate,
    /// 参与判定的事实来源摘要；不写入路径以外的内容。
    pub inputs: Value,
}

impl Report {
    pub fn count(&self, severity: Severity) -> usize {
        self.findings.iter().filter(|f| f.severity == severity).count()
    }
}

fn now() -> String {
    crate::store::now_text()
}

pub fn dir(root: &Path) -> PathBuf {
    root.join(crate::store::DIR_AGENT).join("precheck")
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// 读取案例内最近一次被接受的外部回读报告；返回 `(案例内相对路径, 报告)`。
pub(crate) fn latest_report(root: &Path, kind: &str) -> Option<(String, Value)> {
    let runs = root.join(crate::store::DIR_AGENT).join("runs");
    let mut entries = std::fs::read_dir(runs).ok()?.flatten().collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries.into_iter().rev() {
        let file = entry.path().join("stages").join(kind).join("result.json");
        let Ok(bytes) = std::fs::read(&file) else { continue };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else { continue };
        if value["status"] != "Succeeded" {
            continue;
        }
        let Some(reports) = value["metrics"]["validation_reports"].as_array() else { continue };
        for item in reports.iter().rev() {
            if item["kind"] == kind && item["accepted"] == true {
                return Some((format!("{}#/metrics/validation_reports", relative(root, &file)), item["report"].clone()));
            }
        }
    }
    None
}

/// setup 配置来自案例内 `*.setup.json`（技能脚本生成的 QFLUX 设置）。
pub(crate) fn latest_setup(root: &Path) -> Option<(String, Value)> {
    let mut candidates = Vec::new();
    let mut pending = vec![(root.to_path_buf(), 0usize)];
    while let Some((current, depth)) = pending.pop() {
        if depth > 3 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&current) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name == crate::store::DIR_AGENT) {
                    continue;
                }
                pending.push((path, depth + 1));
            } else if path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".setup.json"))
            {
                candidates.push(path);
            }
        }
    }
    candidates.sort();
    let path = candidates.pop()?;
    let value = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
    Some((relative(root, &path), value))
}

fn qfx(root: &Path, setup: Option<&Value>) -> Option<(String, u64)> {
    if let Some(text) = setup.and_then(|setup| setup.pointer("/files/QFlux")).and_then(Value::as_str) {
        let path = Path::new(text);
        let resolved = if path.is_absolute() { path.to_path_buf() } else { root.join(path) };
        if let Ok(meta) = resolved.metadata() {
            return Some((relative(root, &resolved), meta.len()));
        }
    }
    // 没有 setup 时按交付目录约定查找唯一的 QFX，避免把缺失当作通过。
    let project = root.join(crate::tools::DIR_PROJECT);
    let mut found = Vec::new();
    collect_ext(&project, "qfx", 0, &mut found);
    found.sort();
    match found.len() {
        1 => found.pop().map(|path| {
            let len = path.metadata().map(|meta| meta.len()).unwrap_or(0);
            (relative(root, &path), len)
        }),
        _ => None,
    }
}

fn collect_ext(dir: &Path, extension: &str, depth: usize, output: &mut Vec<PathBuf>) {
    if depth > 4 || output.len() > 32 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_ext(&path, extension, depth + 1, output);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
        {
            output.push(path);
        }
    }
}

struct Facts {
    mesh: Option<(String, Value)>,
    geometry: Option<(String, Value)>,
    setup: Option<(String, Value)>,
    qfx: Option<(String, u64)>,
}

impl Facts {
    fn collect(root: &Path) -> Self {
        let mesh = latest_report(root, "mesh");
        let geometry = latest_report(root, "geometry");
        let setup = latest_setup(root);
        let qfx = qfx(root, setup.as_ref().map(|(_, value)| value));
        Self { mesh, geometry, setup, qfx }
    }

    fn mesh(&self) -> Option<&Value> {
        self.mesh.as_ref().map(|(_, value)| value)
    }

    fn setup(&self) -> Option<&Value> {
        self.setup.as_ref().map(|(_, value)| value)
    }

    fn mesh_evidence(&self, pointer: &str) -> String {
        self.mesh
            .as_ref()
            .map(|(path, _)| format!("{path}{pointer}"))
            .unwrap_or_else(|| "00_agent/runs".into())
    }

    fn setup_evidence(&self, pointer: &str) -> String {
        self.setup
            .as_ref()
            .map(|(path, _)| format!("{path}{pointer}"))
            .unwrap_or_else(|| "03_project".into())
    }
}

fn number(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|v| v.is_finite())
}

fn positive(setup: &Value, pointer: &str) -> bool {
    number(setup.pointer(pointer)).is_some_and(|value| value > 0.0)
}

fn push(findings: &mut Vec<Finding>, rule: &str, code: &str, severity: Severity, title: impl Into<String>, detail: impl Into<String>, evidence: impl Into<String>, suggestion: impl Into<String>) {
    findings.push(Finding {
        rule: rule.into(),
        code: code.into(),
        severity,
        title: title.into(),
        detail: detail.into(),
        evidence: evidence.into(),
        suggestion: suggestion.into(),
    });
}

/// 8 类规则；顺序固定，便于回归比对。
fn rules(facts: &Facts, cfg: &crate::config::Config) -> Vec<Finding> {
    let mut findings = Vec::new();
    units_rule(facts, &mut findings);
    boundary_rule(facts, &mut findings);
    material_rule(facts, &mut findings);
    initial_rule(facts, &mut findings);
    mesh_rule(facts, &mut findings);
    conservation_rule(facts, &mut findings);
    solver_rule(facts, &mut findings, cfg);
    files_rule(facts, &mut findings, cfg);
    findings
}

/// ① 单位/量纲：网格必须是米制，且包围盒量级合理。
fn units_rule(facts: &Facts, findings: &mut Vec<Finding>) {
    let Some(mesh) = facts.mesh() else { return };
    match mesh["units"].as_str() {
        Some("m") => {}
        Some(other) => push(
            findings, "R1", "R1_UNITS_NOT_METRIC", Severity::Blocker,
            "网格单位不是米制",
            format!("独立回读报告记录 units={other}；求解与后处理按米制解释尺寸，面积/体积会相差 1e6/1e9 量级。"),
            facts.mesh_evidence("/units"),
            "在网格导出时把节点坐标换算为 m（mm 乘 0.001），再重新回读确认包围盒。",
        ),
        None => push(
            findings, "R1", "R1_UNITS_UNKNOWN", Severity::Warning,
            "网格单位未记录",
            "独立回读报告没有 units 字段，无法确认米制；不能把缺失当作通过。",
            facts.mesh_evidence("/units"),
            "在网格校验配置中显式声明输入单位，并重新回读。",
        ),
    }
    if let Some(bbox) = mesh["bbox"].as_array() {
        let extents = (0..3)
            .filter_map(|axis| {
                let low = bbox.first()?.get(axis)?.as_f64()?;
                let high = bbox.get(1)?.get(axis)?.as_f64()?;
                Some((high - low).abs())
            })
            .collect::<Vec<_>>();
        if let Some(max) = extents.iter().cloned().fold(None, |acc: Option<f64>, v| Some(acc.map_or(v, |a| a.max(v)))) {
            if max.is_finite() && (max < 1.0e-4 || max > 1.0e5) {
                push(
                    findings, "R1", "R1_BBOX_SCALE", Severity::Blocker,
                    "网格包围盒量级异常",
                    format!("最大边长 {max:.6e} m；常见缩放错误是 mm 未换算或重复换算。"),
                    facts.mesh_evidence("/bbox"),
                    "核对节点实际坐标与单位换算，至少用一个已知尺寸（如管径）反算。",
                );
            }
        }
    }
}

/// ② 边界类型与命名（含交界面配对）：新命名表 + 旧名只读兼容。
fn boundary_rule(facts: &Facts, findings: &mut Vec<Finding>) {
    let mut names = Vec::new();
    if let Some(groups) = facts.mesh().and_then(|mesh| mesh["physical_groups"].as_array()) {
        for group in groups {
            if group["dimension"].as_u64() == Some(2) {
                if let Some(name) = group["name"].as_str() {
                    names.push(name.to_string());
                }
            }
        }
    }
    if let Some(boundaries) = facts.setup().and_then(|setup| setup["boundaries"].as_array()) {
        for boundary in boundaries {
            if let Some(name) = boundary.as_str() {
                names.push(name.to_string());
            }
        }
    }
    names.sort();
    names.dedup();
    if names.is_empty() {
        if facts.mesh().is_some() {
            push(
                findings, "R2", "R2_NO_BOUNDARY_NAMES", Severity::Warning,
                "网格没有命名边界面",
                "独立回读报告没有 2D 物理组，边界条件无法按名绑定。",
                facts.mesh_evidence("/physical_groups"),
                "按命名表导出 inlet/outlet/interface_*/Wall，并重新回读。",
            );
        }
        return;
    }
    for issue in boundary_names::audit(names.iter().map(String::as_str)) {
        // 旧名可读但要迁移；未知名直接阻断，避免用户照错名建模。
        let (code, severity, title, detail) = match issue {
            boundary_names::AuditIssue::Legacy { target, hint } => (
                "R2_LEGACY_BOUNDARY_NAME",
                Severity::Warning,
                "边界名是旧口径",
                format!("{hint}；当前读取为 {target}（未改写原文件）"),
            ),
            boundary_names::AuditIssue::Ambiguous { hint } => {
                ("R2_LEGACY_BOUNDARY_NAME", Severity::Warning, "边界名无法判断交界面侧", hint)
            }
            boundary_names::AuditIssue::Unknown { name } => (
                "R2_UNKNOWN_BOUNDARY_NAME",
                Severity::Blocker,
                "边界名不在命名表内",
                format!("未知边界名 {name}：命名表只允许 inlet、outlet、interface_*_stationary/rotating、Wall、Wall_rotating"),
            ),
        };
        push(
            findings, "R2", code, severity, title, detail,
            facts.mesh_evidence("/physical_groups"),
            format!(
                "按 {} 命名表改用 {}、{}、interface_*_stationary/rotating、{}；旧名只读兼容，不再用于新模板。",
                boundary_names::naming_version(),
                boundary_names::INLET,
                boundary_names::OUTLET,
                boundary_names::WALL
            ),
        );
    }
    for (stationary, rotating, exception) in boundary_names::interface_pairs() {
        let has_stationary = names.iter().any(|name| name == stationary);
        let has_rotating = names.iter().any(|name| name == rotating);
        if has_stationary != has_rotating {
            let missing = if has_stationary { rotating } else { stationary };
            push(
                findings, "R2", "R2_INTERFACE_UNPAIRED", Severity::Blocker,
                "交界面只有一侧",
                format!("{stationary} 与 {rotating} 必须成对出现，当前缺少 {missing}。"),
                facts.mesh_evidence("/physical_groups"),
                if exception {
                    "若 QFLUX 要求内部交界面独立配对，先完成 V-1 真机回读再启用该例外；否则改回单一进出口交界面。"
                } else {
                    "在网格中同时标注交界面两侧，并确认两侧节点对应关系。"
                },
            );
        }
    }
    if let Some(frames) = facts.setup().and_then(|setup| setup["reference_frames"].as_array()) {
        for (index, frame) in frames.iter().enumerate() {
            let rotating = frame["frame"].as_u64() == Some(1);
            let Some(boundaries) = frame["boundaries"].as_array() else { continue };
            for boundary in boundaries.iter().filter_map(Value::as_str) {
                let conflict = frames.iter().enumerate().any(|(other_index, other)| {
                    let other_rotating = other["frame"].as_u64() == Some(1);
                    other_index != index
                        && other_rotating != rotating
                        && other["boundaries"].as_array().is_some_and(|items| items.iter().any(|item| item.as_str() == Some(boundary)))
                });
                if conflict {
                    push(
                        findings, "R2", "R2_REFERENCE_FRAME_CONFLICT", Severity::Blocker,
                        "同一壁面名被分配到两个参考系",
                        format!("{boundary} 同时出现在旋转与静止参考系配置中；QFLUX 按名称设置参考系时无法区分区域。"),
                        facts.setup_evidence("/reference_frames"),
                        "旋转壁面改用 Wall_rotating（唯一例外），或改用按区域设置的接口；不要恢复逐面壁面名。",
                    );
                }
            }
        }
    }
}

/// ③ 材料/物性：密度、粘度、温度必须为正的有限值。
fn material_rule(facts: &Facts, findings: &mut Vec<Finding>) {
    let Some(setup) = facts.setup() else { return };
    for (pointer, label) in [
        ("/physics/density_kg_m3", "密度"),
        ("/physics/viscosity_Pa_s", "粘度"),
        ("/physics/temperature_K", "温度"),
        ("/physics/reference_pressure_Pa", "参考压力"),
    ] {
        if !positive(setup, pointer) {
            push(
                findings, "R3", "R3_MATERIAL_INVALID", Severity::Blocker,
                format!("{label}缺失或非正"),
                format!("{pointer} 必须是正的有限值；缺失值不能作为默认物性参与求解。"),
                facts.setup_evidence(pointer),
                "按试验条件填写物性，或改为由材料库回读确认的值。",
            );
        }
    }
}

/// ④ 初始场：湍流量与温度必须显式给出，避免自动初值掩盖配置错误。
fn initial_rule(facts: &Facts, findings: &mut Vec<Finding>) {
    let Some(setup) = facts.setup() else { return };
    for (pointer, label) in [
        ("/solver/initial_k_m2_s2", "初始湍动能 k"),
        ("/solver/initial_epsilon_m2_s3", "初始耗散率 ε"),
    ] {
        if !positive(setup, pointer) {
            push(
                findings, "R4", "R4_INITIAL_INVALID", Severity::Blocker,
                format!("{label}缺失或非正"),
                format!("{pointer} 必须为正；自动初值会在工况写入后被重算，导致回读与设置不一致。"),
                facts.setup_evidence(pointer),
                "按入口湍流强度与特征长度估算 k、ε，并在设置后回读确认。",
            );
        }
    }
    if !positive(setup, "/physics/temperature_K") {
        push(
            findings, "R4", "R4_INITIAL_TEMPERATURE", Severity::Blocker,
            "初始温度缺失",
            "显式初值要求给出温度；缺省会造成回读与设置不一致。",
            facts.setup_evidence("/physics/temperature_K"),
            "填写等温工况温度并回读确认。",
        );
    }
}

/// ⑤ 网格-物理匹配：单元数、维度、质量与分区统计必须一致。
fn mesh_rule(facts: &Facts, findings: &mut Vec<Finding>) {
    let Some(mesh) = facts.mesh() else { return };
    let cells = mesh["cells"].as_u64().unwrap_or(0);
    if cells == 0 {
        push(
            findings, "R5", "R5_MESH_EMPTY", Severity::Blocker,
            "网格没有体单元",
            "回读报告 cells=0，无法进入求解。",
            facts.mesh_evidence("/cells"),
            "重新生成体网格并回读单元数与质量。",
        );
    }
    if mesh["dimension"].as_u64().is_some_and(|dimension| dimension != 3) {
        push(
            findings, "R5", "R5_MESH_DIMENSION", Severity::Blocker,
            "网格维度不是三维",
            format!("回读 dimension={}；三维求解需要体单元。", mesh["dimension"]),
            facts.mesh_evidence("/dimension"),
            "改为三维体网格，或明确这是二维算例并改用对应设置。",
        );
    }
    if let Some(sicn) = number(mesh.get("min_sicn")) {
        if sicn <= 0.0 {
            push(
                findings, "R5", "R5_MESH_QUALITY", Severity::Blocker,
                "存在非正质量单元",
                format!("minSICN={sicn:.6e} ≤ 0，单元退化或倒置。"),
                facts.mesh_evidence("/min_sicn"),
                "定位最差单元区域并重划网格；不要靠放宽阈值通过。",
            );
        } else if sicn < 1.0e-3 {
            push(
                findings, "R5", "R5_MESH_QUALITY_WARN", Severity::Warning,
                "网格质量偏低",
                format!("minSICN={sicn:.6e}，低于 1e-3 观察阈值。"),
                facts.mesh_evidence("/min_sicn"),
                "检查局部尺寸与薄壁/小间隙，必要时局部加密后重新回读。",
            );
        }
    }
    let Some(setup) = facts.setup() else { return };
    if let Some(zones) = setup.pointer("/mesh/zone_cells").and_then(Value::as_object) {
        let declared = zones.values().filter_map(Value::as_u64).sum::<u64>();
        if declared == 0 {
            push(
                findings, "R5", "R5_ZONE_CELLS_MISSING", Severity::Blocker,
                "分区单元数缺失",
                "setup 的 zone_cells 全为 0，无法与网格回读对齐。",
                facts.setup_evidence("/mesh/zone_cells"),
                "用质量报告的实际分区单元数回填 setup，再生成设置。",
            );
        } else if cells != 0 && declared != cells {
            push(
                findings, "R5", "R5_ZONE_CELL_MISMATCH", Severity::Blocker,
                "分区单元数与网格不一致",
                format!("zone_cells 合计 {declared}，网格回读 {cells}。"),
                facts.setup_evidence("/mesh/zone_cells"),
                "重新生成本次设置，确保分区统计来自同一份网格回读。",
            );
        }
        if zones.len() < 2 && facts.setup().and_then(|setup| setup["rpm"].as_f64()).is_some_and(|rpm| rpm != 0.0) {
            push(
                findings, "R5", "R5_ZONE_COUNT", Severity::Blocker,
                "旋转算例缺少双区网格",
                "设置了转速但只有一个网格区，MRF 旋转区无法建立。",
                facts.setup_evidence("/mesh/zone_cells"),
                "划分静止区与旋转区两套网格，并重新回读区名与单元数。",
            );
        }
    }
}

/// ⑥ 质量/能量守恒与流量一致性：检测面几何自洽且落在计算域内。
fn conservation_rule(facts: &Facts, findings: &mut Vec<Finding>) {
    let Some(setup) = facts.setup() else { return };
    let measurement = &setup["measurement"];
    if !measurement.is_object() {
        push(
            findings, "R6", "R6_MEASUREMENT_MISSING", Severity::Info,
            "未配置检测面",
            "没有检测面时无法核对流量守恒与监测一致性。",
            facts.setup_evidence("/measurement"),
            "需要风量/流量结论时设置检测面并记录面积与法向。",
        );
        return;
    }
    let radius = number(measurement.get("radius_m"));
    let diameter = number(measurement.get("diameter_m"));
    if let (Some(radius), Some(diameter)) = (radius, diameter) {
        if (diameter / 2.0 - radius).abs() > 1.0e-9 * diameter.max(1.0) {
            push(
                findings, "R6", "R6_MEASUREMENT_GEOMETRY", Severity::Blocker,
                "检测面半径与直径不一致",
                format!("radius_m={radius}，diameter_m={diameter}；两者必须满足 d=2r。"),
                facts.setup_evidence("/measurement"),
                "统一由一个来源换算检测面几何，再回读圆面积 πr²。",
            );
        }
    } else if radius.is_none() && diameter.is_none() {
        push(
            findings, "R6", "R6_MEASUREMENT_GEOMETRY", Severity::Blocker,
            "检测面缺少尺寸",
            "既没有 radius_m 也没有 diameter_m，面积无法核对。",
            facts.setup_evidence("/measurement"),
            "填写检测面半径或直径，并核对面积。",
        );
    }
    if let (Some(center), Some(bbox)) = (measurement.get("center_m").and_then(Value::as_array), facts.mesh().and_then(|mesh| mesh["bbox"].as_array())) {
        if center.len() == 3 && bbox.len() == 2 {
            let inside = (0..3).all(|axis| {
                let value = center[axis].as_f64().unwrap_or(f64::NAN);
                let low = bbox[0][axis].as_f64().unwrap_or(f64::NAN);
                let high = bbox[1][axis].as_f64().unwrap_or(f64::NAN);
                value.is_finite() && low.is_finite() && high.is_finite() && value >= low && value <= high
            });
            if !inside {
                push(
                    findings, "R6", "R6_MEASUREMENT_OUTSIDE", Severity::Warning,
                    "检测面中心不在网格包围盒内",
                    format!("center_m={center:?}，bbox={bbox:?}。"),
                    facts.setup_evidence("/measurement/center_m"),
                    "核对检测面坐标与安装基准，确认没有被单位换算或坐标变换带偏。",
                );
            }
        }
    }
}

/// ⑦ 求解器/模型选择：核数、MRF 旋转与参考系壁面、适配器支持的物理范围。
fn solver_rule(facts: &Facts, findings: &mut Vec<Finding>, cfg: &crate::config::Config) {
    let Some(setup) = facts.setup() else { return };
    if let Some(cores) = setup.pointer("/solver/cores") {
        let cores = cores.as_u64().unwrap_or(0);
        if cores == 0 || cores > 1024 {
            push(
                findings, "R7", "R7_CORES_INVALID", Severity::Blocker,
                "并行核数不合法",
                format!("solver.cores={cores}；必须为 1~1024 的整数。"),
                facts.setup_evidence("/solver/cores"),
                "按本机可用核数与许可证填写并行核数。",
            );
        }
    }
    let omega = number(setup.pointer("/physics/omega_rad_s"));
    let has_rotating_zone = setup
        .pointer("/mesh/zone_cells")
        .and_then(Value::as_object)
        .is_some_and(|zones| zones.keys().any(|name| name.contains("rotating")));
    if has_rotating_zone {
        if omega.is_none_or(|value| value == 0.0) {
            push(
                findings, "R7", "R7_MRF_NO_ROTATION", Severity::Blocker,
                "MRF 旋转区没有角速度",
                "存在 fluid_rotating 网格区，但 omega_rad_s 为 0 或缺失。",
                facts.setup_evidence("/physics/omega_rad_s"),
                "填写转速并按 rad/s 换算（RPM × π/30），方向与轴向要成对确认。",
            );
        }
        let walls = setup["boundaries"].as_array().cloned().unwrap_or_default();
        let has_rotating_wall = walls.iter().filter_map(Value::as_str).any(|name| boundary_names::reference_frame(name) == Some(1));
        let frames_declared = setup["reference_frames"].as_array().is_some_and(|frames| !frames.is_empty());
        if !has_rotating_wall && !frames_declared {
            push(
                findings, "R7", "R7_ROTATING_WALL_MISSING", Severity::Blocker,
                "旋转壁面没有声明参考系",
                "既有旋转区，但边界表里没有 Wall_rotating，也没有 reference_frames；壁面会按静止处理。",
                facts.setup_evidence("/boundaries"),
                format!("按命名表把旋转壁面标为 {}（唯一例外），或在 reference_frames 中显式声明。", boundary_names::WALL_ROTATING),
            );
        }
    }
    for (pointer, label) in [("/physics/energy", "能量方程"), ("/physics/gravity", "重力")] {
        if setup.pointer(pointer).and_then(Value::as_bool) == Some(true) {
            push(
                findings, "R7", "R7_UNSUPPORTED_PHYSICS", Severity::Blocker,
                format!("{label}超出当前适配器范围"),
                format!("{pointer}=true；当前适配器只支持无重力、等温空气 MRF，直接运行会在写入时中断。"),
                facts.setup_evidence(pointer),
                "改回等温无重力工况，或先扩展适配器并做回读验证。",
            );
        }
    }
    if cfg.qflux.cores == 0 {
        push(
            findings, "R7", "R7_CONFIG_CORES", Severity::Info,
            "软件配置未设置核数",
            "配置中的 QFLUX 核数为 0，运行时可能退回串行或启动失败。",
            "设置页 · 求解核数",
            "在设置页填写核数，或确认单机串行是本次预期。",
        );
    }
}

/// ⑧ 文件/路径/版本：QFX、源网格、命名口径版本与占位值。
fn files_rule(facts: &Facts, findings: &mut Vec<Finding>, cfg: &crate::config::Config) {
    let Some(setup) = facts.setup() else { return };
    if let Some(version) = setup["naming_version"].as_str() {
        if version != boundary_names::naming_version() {
            push(
                findings, "R8", "R8_NAMING_VERSION_OLD", Severity::Warning,
                "命名口径版本落后",
                format!("setup 记录 naming_version={version}，当前命名表为 {}。", boundary_names::naming_version()),
                facts.setup_evidence("/naming_version"),
                "用当前技能重新生成设置与报告，使示例、检查与报告口径一致。",
            );
        }
    } else {
        push(
            findings, "R8", "R8_NAMING_VERSION_MISSING", Severity::Warning,
            "setup 未记录命名口径版本",
            "无法判断该设置是否按 v0.1.59 命名表生成。",
            facts.setup_evidence(""),
            "重新生成 setup 并写入 naming_version。",
        );
    }
    if let Some(sha) = setup.pointer("/mesh/sha256").and_then(Value::as_str) {
        if sha.trim().is_empty() || sha.contains("replace-with") {
            push(
                findings, "R8", "R8_MESH_HASH_PLACEHOLDER", Severity::Blocker,
                "网格哈希仍是占位值",
                "setup 的 mesh.sha256 未被本次网格回读替换，来源无法核对。",
                facts.setup_evidence("/mesh/sha256"),
                "重新生成本次设置，让网格哈希来自实际文件。",
            );
        }
    }
    if let Some(source) = setup.pointer("/mesh/source_cgns").and_then(Value::as_str) {
        if !source.trim().is_empty() {
            let path = Path::new(source);
            let exists = if path.is_absolute() { path.is_file() } else { setup_path_dir(facts).join(path).is_file() };
            if !exists {
                push(
                    findings, "R8", "R8_SOURCE_MESH_MISSING", Severity::Blocker,
                    "源网格文件不存在",
                    format!("mesh.source_cgns={source} 无法读取；求解无法复现网格来源。"),
                    facts.setup_evidence("/mesh/source_cgns"),
                    "重新导出网格并更新设置，或改正记录路径。",
                );
            }
        }
    }
    match &facts.qfx {
        Some((path, 0)) => push(
            findings, "R8", "R8_QFX_EMPTY", Severity::Blocker,
            "QFX 工程为空",
            format!("{path} 大小为 0 字节。"),
            path.clone(),
            "重新保存工程并回读；空文件不能作为求解输入。",
        ),
        None => push(
            findings, "R8", "R8_QFX_MISSING", Severity::Warning,
            "未找到 QFX 工程",
            "案例内没有可定位的 .qfx，预检无法核对工程来源。",
            "03_project",
            "先完成前处理生成 QFX，再运行预检。",
        ),
        _ => {}
    }
    if cfg.qflux.root.trim().is_empty() {
        push(
            findings, "R8", "R8_QFLUX_ROOT", Severity::Info,
            "未配置 QFLUX 安装目录",
            "预检无法核对求解器版本与许可证环境。",
            "设置页 · QFLUX 安装目录",
            "在设置页填写安装目录，或用「自动探测运行时」。",
        );
    }
}

fn setup_path_dir(facts: &Facts) -> PathBuf {
    facts
        .setup
        .as_ref()
        .map(|(path, _)| path.split('#').next().unwrap_or(path).to_string())
        .map(PathBuf::from)
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_default()
}

pub fn load_waivers(root: &Path) -> Result<Vec<Waiver>> {
    let file = dir(root).join("waivers.json");
    match std::fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("豁免记录损坏：{}", file.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

/// 追加豁免：同一 code 只保留最新一条，理由必填。
pub fn add_waiver(root: &Path, code: &str, reason: &str, operator: Option<String>) -> Result<Waiver> {
    if reason.trim().is_empty() {
        bail!("豁免必须填写理由");
    }
    let mut waivers = load_waivers(root)?;
    waivers.retain(|waiver| waiver.code != code);
    let waiver = Waiver { code: code.into(), reason: reason.trim().into(), at: now(), operator };
    waivers.push(waiver.clone());
    let directory = dir(root);
    std::fs::create_dir_all(&directory)?;
    crate::run_store::write_json(&directory.join("waivers.json"), &serde_json::to_value(&waivers)?)?;
    Ok(waiver)
}

fn evaluate(findings: Vec<Finding>, waivers: &[Waiver]) -> Gate {
    let mut blockers = Vec::new();
    let mut waived = Vec::new();
    for finding in findings.iter().filter(|finding| finding.severity == Severity::Blocker) {
        if waivers.iter().any(|waiver| waiver.code == finding.code) {
            waived.push(finding.code.clone());
        } else {
            blockers.push(finding.code.clone());
        }
    }
    blockers.sort();
    blockers.dedup();
    waived.sort();
    waived.dedup();
    Gate { passed: blockers.is_empty(), blockers, waived }
}

/// 运行预检并落盘：`00_agent/precheck/latest.json` + 带时间戳的历史副本。
pub fn run(root: &Path, cfg: &crate::config::Config) -> Result<Report> {
    if !root.is_dir() {
        bail!("案例目录不存在：{}", root.display());
    }
    let facts = Facts::collect(root);
    let findings = rules(&facts, cfg);
    let waivers = load_waivers(root)?;
    let gate = evaluate(findings.clone(), &waivers);
    let report = Report {
        schema: SCHEMA,
        naming_version: boundary_names::naming_version().into(),
        generated_at: now(),
        findings,
        waivers,
        gate,
        inputs: json!({
            "mesh_report": facts.mesh.as_ref().map(|(path, _)| path.clone()),
            "geometry_report": facts.geometry.as_ref().map(|(path, _)| path.clone()),
            "setup": facts.setup.as_ref().map(|(path, _)| path.clone()),
            "qfx": facts.qfx.as_ref().map(|(path, bytes)| json!({"path": path, "bytes": bytes})),
        }),
    };
    persist(root, &report)?;
    Ok(report)
}

fn persist(root: &Path, report: &Report) -> Result<()> {
    let directory = dir(root);
    std::fs::create_dir_all(&directory)?;
    let value = serde_json::to_value(report)?;
    crate::run_store::write_json(&directory.join("latest.json"), &value)?;
    let history = directory.join("history");
    std::fs::create_dir_all(&history)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    crate::run_store::write_json(&history.join(format!("{stamp}.json")), &value)?;
    Ok(())
}

/// 阶段闸门：存在未豁免 blocker 时禁止进入 Solve。
pub fn gate(root: &Path, cfg: &crate::config::Config) -> Result<Report> {
    let report = run(root, cfg)?;
    if !report.gate.passed {
        let lines = report
            .findings
            .iter()
            .filter(|finding| report.gate.blockers.contains(&finding.code))
            .map(|finding| format!("- [{}] {}：{}\n  证据：{}\n  建议：{}", finding.code, finding.title, finding.detail, finding.evidence, finding.suggestion))
            .collect::<Vec<_>>()
            .join("\n");
        bail!(
            "求解前预检未通过，已阻止进入 Solve（{} 个 blocker）：\n{}\n预检报告：{}",
            report.gate.blockers.len(),
            lines,
            relative(root, &dir(root).join("latest.json"))
        );
    }
    Ok(report)
}

/// 所有求解入口统一的准入闸门：预检 blocker + 重跑额度。
///
/// `qflux_run`/`qflux_job`/`qflux_execute`/MCP `run_qfx_python` 与 `run_command`
/// 启动求解器时都必须走这里，避免只在前台路径生效、后台/MCP 路径被绕过。
pub fn solve_gate(root: &Path, cfg: &crate::config::Config) -> Result<Report> {
    let report = gate(root, cfg)?;
    crate::diagnosis::rerun_gate(root)?;
    crate::diagnosis::consume(root);
    Ok(report)
}

/// 面向模型的文本摘要；完整结论在 latest.json。
pub fn render(report: &Report, include_info: bool) -> String {    let mut lines = vec![format!(
        "求解前预检：{}（blocker {} / warning {} / info {}，命名表 {}）",
        if report.gate.passed { "通过" } else { "未通过" },
        report.count(Severity::Blocker),
        report.count(Severity::Warning),
        report.count(Severity::Info),
        report.naming_version
    )];
    for severity in [Severity::Blocker, Severity::Warning] {
        for finding in report.findings.iter().filter(|finding| finding.severity == severity) {
            let waived = report.gate.waived.contains(&finding.code);
            lines.push(format!(
                "- [{}] [{}] {}{}：{}\n  证据：{}\n  建议：{}",
                severity.as_str(),
                finding.code,
                finding.title,
                if waived { "（已豁免）" } else { "" },
                finding.detail,
                finding.evidence,
                finding.suggestion
            ));
        }
    }
    if include_info {
        for finding in report.findings.iter().filter(|finding| finding.severity == Severity::Info) {
            lines.push(format!("- [info:{}] {}：{}", finding.code, finding.title, finding.detail));
        }
    }
    if report.gate.passed {
        lines.push("- 阶段闸门：允许进入 Solve。结论来自已有回读证据，不等于网格/物理已被证明正确。".into());
    } else {
        lines.push("- 阶段闸门：禁止进入 Solve。豁免必须用 qflux_precheck 的 waive_code/waive_reason 填写理由并留痕。".into());
    }
    if !report.waivers.is_empty() {
        lines.push(format!("- 已登记豁免 {} 条，理由与时间见 00_agent/precheck/waivers.json。", report.waivers.len()));
    }
    lines.join("\n")
}

/// `qflux_precheck` 工具入口：可选登记豁免，然后重新预检并返回摘要。
pub fn tool(args: &Value, ctx: &mut crate::tools::ToolCtx) -> Result<String> {
    use crate::tools::common::{get_str, paths::case_root};
    let root = case_root(ctx);
    if let Some(code) = get_str(args, "waive_code") {
        let reason = get_str(args, "waive_reason").unwrap_or_default();
        let waiver = add_waiver(&root, &code, &reason, get_str(args, "operator"))?;
        (ctx.emit)(crate::tools::ToolEv::Log(format!(
            "预检豁免已登记：{}（{}）",
            waiver.code, waiver.at
        )));
    }
    let report = run(&root, ctx.cfg)?;
    Ok(render(&report, args["include_info"].as_bool().unwrap_or(false)))
}

#[cfg(test)]
mod tests;
