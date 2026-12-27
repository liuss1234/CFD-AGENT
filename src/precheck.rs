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

/// 豁免记录：追加式留痕，必须带 code 校验、作用域、操作者与有效期。
/// 新豁免不再覆盖旧记录，撤销以 `revoked_at` 标记，闸门只认未撤销且未过期的条目。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Waiver {
    #[serde(default)]
    pub id: String,
    pub code: String,
    /// 绑定创建该豁免时的预检报告编号，避免用旧报告或别的证据覆盖。
    #[serde(default)]
    pub precheck_id: String,
    /// 绑定的 finding 证据（案例内相对路径 + JSON 指针），不可为空。
    #[serde(default)]
    pub evidence: String,
    /// 作用域：`solve`（默认）或 `case`（整个案例）。
    #[serde(default)]
    pub scope: String,
    pub reason: String,
    #[serde(default)]
    pub operator: Option<String>,
    /// 兼容旧记录：旧字段名为 `at`。
    #[serde(default, alias = "at")]
    pub created_at: String,
    #[serde(default)]
    pub expires_at: String,
    #[serde(default)]
    pub revoked_at: Option<String>,
    #[serde(default)]
    pub revoked_by: Option<String>,
}

impl Waiver {
    /// 是否仍生效：未撤销、未过期，且作用域覆盖当前阶段。
    pub fn active(&self, stage: &str, now: &str) -> bool {
        if self.revoked_at.is_some() {
            return false;
        }
        if !self.expires_at.trim().is_empty() && self.expires_at.as_str() <= now {
            return false;
        }
        let scope = self.scope.trim();
        scope.is_empty() || scope == "case" || scope == stage
    }
}

/// 预检支持的全部稳定 code；豁免只能引用其中之一，避免拼写错误永久生效。
pub fn known_codes() -> &'static [&'static str] {
    &[
        "R0_NO_EVIDENCE", "R0_SETUP_MISSING",
        "R1_UNITS_NOT_METRIC", "R1_UNITS_UNKNOWN", "R1_BBOX_SCALE", "R1_SECTION_AREA",
        "R2_LEGACY_BOUNDARY_NAME", "R2_UNKNOWN_BOUNDARY_NAME", "R2_INTERFACE_UNPAIRED",
        "R2_NO_BOUNDARY_NAMES", "R2_REFERENCE_FRAME_CONFLICT", "R2_REFERENCE_FRAME_UNSUPPORTED", "R2_EXCEPTION_NOT_ENABLED", "R2_INTERFACE_MISSING",
        "R3_MATERIAL_INVALID",
        "R4_INITIAL_INVALID", "R4_INITIAL_TEMPERATURE",
        "R5_MESH_EMPTY", "R5_MESH_DIMENSION", "R5_MESH_QUALITY", "R5_MESH_QUALITY_WARN",
        "R5_ZONE_CELLS_MISSING", "R5_ZONE_CELL_MISMATCH", "R5_ZONE_COUNT",
        "R5_YPLUS_HIGH", "R5_YPLUS_UNKNOWN", "R5_BOUNDARY_LAYER_MISSING",
        "R6_MEASUREMENT_MISSING", "R6_MEASUREMENT_GEOMETRY", "R6_MEASUREMENT_OUTSIDE",
        "R6_MASS_IMBALANCE", "R6_ENERGY_IMBALANCE", "R6_CONSERVATION_EVIDENCE_UNKNOWN",
        "R7_CORES_INVALID", "R7_MRF_NO_ROTATION", "R7_ROTATING_WALL_MISSING",
        "R7_UNSUPPORTED_PHYSICS", "R7_CONFIG_CORES",
        "R8_NAMING_VERSION_OLD", "R8_NAMING_VERSION_MISSING", "R8_MESH_HASH_PLACEHOLDER",
        "R8_SOURCE_MESH_MISSING", "R8_QFX_EMPTY", "R8_QFX_MISSING", "R8_QFLUX_ROOT",
        "R9_TEMPLATE_SOLVER", "R9_TEMPLATE_BOUNDARY", "R9_TEMPLATE_MATERIAL",
        "R9_TEMPLATE_MESH", "R9_TEMPLATE_REPAIR", "R9_TEMPLATE_VERSION_MISSING",
    ]
}

/// 当前操作系统登录名；豁免留痕缺省用它，仍可由调用方显式覆盖。
pub fn current_operator() -> Option<String> {
    ["USERNAME", "USER", "LOGNAME"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.trim().is_empty()))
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
    /// 报告编号：豁免与审计据此绑定同一次预检，不能只按 code 放行。
    #[serde(default)]
    pub id: String,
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
    let (path, items) = latest_reports(root, kind)?;
    Some((path, items.last()?["report"].clone()))
}

/// 同一轮可同时生成 STEP、辅助 BREP 等；不能依赖文件枚举顺序选择物理尺寸。
pub(crate) fn latest_reports(root: &Path, kind: &str) -> Option<(String, Vec<Value>)> {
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
        let items: Vec<_> = reports.iter()
            .filter(|item| item["kind"] == kind && item["accepted"] == true)
            .cloned().collect();
        if !items.is_empty() {
            return Some((format!("{}#/metrics/validation_reports", relative(root, &file)), items));
        }
    }
    None
}

/// 比较实际的单体 STEP(mm) 与单区网格(m)。只认三轴同时接近千倍的错误；
/// 若同一批有多个 STEP，必须全部同向失配。忽略辅助 BREP、旧文件、二维及证据不足的情况。
pub(crate) fn step_scale_issue(root: &Path, mesh_m: [f64; 3]) -> Option<String> {
    const REL_TOL: f64 = 0.02;
    let (_, items) = latest_reports(root, "geometry")?;
    let mut mismatch = None;
    for item in items {
        let raw = item["input"].as_str()?;
        if !Path::new(raw).extension().is_some_and(|s| {
            s.eq_ignore_ascii_case("step") || s.eq_ignore_ascii_case("stp")
        }) {
            continue;
        }
        let cad = &item["report"];
        if cad["units"] != "mm" || cad["solids"] != 1 || cad["valid"] != true {
            return None;
        }
        let path = crate::tools::common::paths::resolve_case_path(root, raw).ok()?;
        if !path.is_file() || crate::validation::sha256(&path).ok()? != cad["input_sha256"].as_str()? {
            return None;
        }
        // FreeCAD 回读按 [xmin,ymin,zmin,xmax,ymax,zmax] 排列。
        let bbox = cad["bbox"].as_array()?;
        let mut mm = [0.0; 3];
        for (i, d) in mm.iter_mut().enumerate() {
            *d = bbox.get(i + 3)?.as_f64()? - bbox.get(i)?.as_f64()?;
            if !d.is_finite() || *d <= 0.0 || !mesh_m[i].is_finite() || mesh_m[i] <= 0.0 {
                return None;
            }
        }
        let factor = [1000.0, 0.001].into_iter().find(|f| {
            (0..3).all(|i| (mesh_m[i] * 1000.0 / mm[i] / f - 1.0).abs() <= REL_TOL)
        })?;
        if mismatch.is_some_and(|(previous, _)| previous != factor) {
            return None;
        }
        mismatch = Some((factor, mm));
    }
    let (factor, mm) = mismatch?;
    Some(format!(
        "STEP 三轴尺寸 {mm:?} mm，网格 {mesh_m:?} m；网格实际尺寸约为 STEP 的 {factor} 倍。核对设计尺寸，FreeCAD Part 长度传 mm，只修正错误的一侧，再独立回读。"
    ))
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
    while let Some(path) = candidates.pop() {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else { continue };
        // 残缺/`null` 的 setup 不能算“存在”，否则缺设置会被降级为其他规则。
        if value.is_object() {
            return Some((relative(root, &path), value));
        }
    }
    None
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
    root: PathBuf,
    mesh: Option<(String, Value)>,
    geometry: Option<(String, Value)>,
    setup: Option<(String, Value)>,
    qfx: Option<(String, u64)>,
    /// 是否存在任何已落盘的阶段运行记录。
    run_records: bool,
}

impl Facts {
    fn collect(root: &Path) -> Self {
        let mesh = latest_report(root, "mesh");
        let geometry = latest_report(root, "geometry");
        let setup = latest_setup(root);
        let qfx = qfx(root, setup.as_ref().map(|(_, value)| value));
        let run_records = has_run_records(root);
        Self { root: root.to_path_buf(), mesh, geometry, setup, qfx, run_records }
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

fn has_run_records(root: &Path) -> bool {
    let runs = root.join(crate::store::DIR_AGENT).join("runs");
    let Ok(entries) = std::fs::read_dir(runs) else { return false };
    entries.flatten().any(|entry| {
        let Ok(stages) = std::fs::read_dir(entry.path().join("stages")) else { return false };
        stages.flatten().any(|stage| stage.path().join("result.json").is_file())
    })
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
    evidence_rule(facts, &mut findings);
    units_rule(facts, &mut findings);
    boundary_rule(facts, &mut findings);
    material_rule(facts, &mut findings);
    initial_rule(facts, &mut findings);
    mesh_rule(facts, &mut findings);
    if let Some(section) = crate::mesh_study::review(&facts.root) {
        let (detail, next) = section.finding();
        let severity = if section.exceeds_screen() { Severity::Warning } else { Severity::Info };
        push(&mut findings, "R1", "R1_SECTION_AREA", severity, "圆截面离散偏差", detail,
            facts.mesh_evidence("/circular_sections"), next);
    }
    conservation_rule(facts, &mut findings);
    solver_rule(facts, &mut findings, cfg);
    files_rule(facts, &mut findings, cfg);
    template_rule(facts, &mut findings);
    findings
}

/// ⑨ 模板偏差：只检查案例显式引用的模板版本，缺失版本只告警，不回退到最新版本。
fn template_rule(facts: &Facts, findings: &mut Vec<Finding>) {
    let (deviations, missing) =
        crate::templates::deviations(&facts.root, facts.setup(), facts.mesh());
    for name in missing {
        push(
            findings, "R9", "R9_TEMPLATE_VERSION_MISSING", Severity::Warning,
            "引用的模板版本不可用",
            format!("案例引用了模板 {name}，但模板库中找不到该版本；不能静默改用最新版本。"),
            format!("templates/applied.json#/{name}"),
            "导入缺失版本或由用户明确重新引用新版本。",
        );
    }
    for deviation in deviations {
        let severity = match deviation.severity.as_str() {
            "blocker" => Severity::Blocker,
            "info" => Severity::Info,
            _ => Severity::Warning,
        };
        push(
            findings, "R9", &deviation.code, severity, &deviation.title, &deviation.detail,
            &deviation.evidence, &deviation.suggestion,
        );
    }
}

/// ⓪ 证据存在性：没有任何回读报告、setup、QFX 或运行记录时不得判为通过。
fn evidence_rule(facts: &Facts, findings: &mut Vec<Finding>) {
    if facts.mesh.is_none() && facts.setup.is_none() && facts.qfx.is_none() && !facts.run_records {
        push(
            findings, "R0", "R0_NO_EVIDENCE", Severity::Blocker,
            "案例没有任何可核对证据",
            "未找到网格/几何回读报告、setup 配置、QFX 工程或阶段运行记录；空案例不能判为预检通过。",
            "00_agent/runs",
            "先完成几何、网格与前处理并落盘独立回读证据，再运行预检。",
        );
    }
    // S2-11：只有网格回读、没有 setup 时不能降级为「仅网格证据通过」。
    if facts.setup.is_none() {
        push(
            findings, "R0", "R0_SETUP_MISSING", Severity::Blocker,
            "缺少求解设置",
            "案例只有网格/几何证据，没有 setup 配置；缺少边界、物性与求解器设置无法完成求解前判定。",
            "03_project",
            "先按实际网格和工况写入 03_project/*.setup.json，包含网格来源与哈希、物性、边界、湍流模型及核数，再生成 QFX 并执行 qflux_precheck。明确层流用 physics.turbulence=Laminar，不填 k/ε；不要反复提交求解。",
        );
    }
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
        None if facts.setup().is_some_and(|setup|crate::pipeline::qflux::metric_handoff(&facts.root,setup)) => {
            // 不回填 MSH 的单位：确认的是求解入口使用的 CGNS 坐标。
        }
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
/// 旧名到规范名的只读映射；未知名保持原样，交给后续规则阻断。
fn canonical_boundary(name: &str) -> String {
    match boundary_names::resolve(name) {
        boundary_names::Resolution::Canonical(target)
        | boundary_names::Resolution::Legacy { target, .. } => target.to_string(),
        boundary_names::Resolution::Ambiguous { .. } | boundary_names::Resolution::Unknown => {
            name.to_string()
        }
    }
}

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
                format!("未知边界名 {name}：命名表只允许 inlet、outlet、interface_*_stationary/rotating、Wall（唯一例外 interface_rotor_stator_* 默认关闭）"),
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
        let has_stationary = names.iter().any(|name| canonical_boundary(name) == stationary);
        let has_rotating = names.iter().any(|name| canonical_boundary(name) == rotating);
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
            let zone = frame["zone"].as_str().unwrap_or("");
            let Some(boundaries) = frame["boundaries"].as_array() else { continue };
            for boundary in boundaries.iter().filter_map(Value::as_str) {
                // 参考系按网格区声明：同名壁面（Wall）出现在不同区属正常，不再视为冲突。
                let conflict = frames.iter().enumerate().any(|(other_index, other)| {
                    let other_rotating = other["frame"].as_u64() == Some(1);
                    other_index != index
                        && other["zone"].as_str().unwrap_or("") == zone
                        && other_rotating != rotating
                        && other["boundaries"].as_array().is_some_and(|items| items.iter().any(|item| item.as_str() == Some(boundary)))
                });
                if conflict {
                    push(
                        findings, "R2", "R2_REFERENCE_FRAME_CONFLICT", Severity::Blocker,
                        "同一网格区内壁面被分配到两个参考系",
                        format!("{boundary} 在同一区（{}）同时出现在旋转与静止参考系配置中；同一壁面不能同时属于两套参考系。", if zone.is_empty() { "未声明 zone" } else { zone }),
                        facts.setup_evidence("/reference_frames"),
                        "按网格区拆开 reference_frames 并补 zone 字段；不同区同名 Wall 不冲突，不要恢复逐面壁面名。",
                    );
                }
            }
        }
        // QFLUX 按边界名设置参考系：同一名称不能同时属于静止与旋转参考系。
        // V-1 未回读前按失败关闭处理，避免适配器静默跳过而预检仍判通过。
        let mut name_frames: std::collections::BTreeMap<&str, u64> = std::collections::BTreeMap::new();
        let mut unsupported = Vec::new();
        for frame in frames {
            let frame_id = frame["frame"].as_u64().unwrap_or(0);
            let Some(boundaries) = frame["boundaries"].as_array() else { continue };
            for name in boundaries.iter().filter_map(Value::as_str) {
                match name_frames.get(name) {
                    Some(existing) if *existing != frame_id && !unsupported.contains(&name) => unsupported.push(name),
                    _ => {
                        name_frames.insert(name, frame_id);
                    }
                }
            }
        }
        if !unsupported.is_empty() {
            push(
                findings, "R2", "R2_REFERENCE_FRAME_UNSUPPORTED", Severity::Blocker,
                "同名壁面跨区参考系无法按名称表达",
                format!("{unsupported:?} 同时出现在静止与旋转参考系；QFLUX 的参考系接口只接受边界名，同一 Wall 不能同时设为两套参考系。V-1 尚未真机回读，适配器会拒绝生成设置，预检不再判通过。"),
                facts.setup_evidence("/reference_frames"),
                "等待 V-1 回读：若求解器支持按区参考系则扩展适配器；否则按命名表唯一例外为内部交界面单独命名，不恢复逐面壁面名。",
            );
        }
    }
    // 双区（静止+旋转）必须显式声明内部交界面；缺省时不能靠「例外默认关闭」蒙混过闸。
    if let Some(setup) = facts.setup() {
        let zones = setup.pointer("/mesh/zone_cells").and_then(Value::as_object);
        let two_zone = zones.is_some_and(|zones| {
            zones.contains_key("fluid_stationary") && zones.contains_key("fluid_rotating")
        });
        if two_zone {
            let names = setup["boundaries"]
                .as_array()
                .map(|items| items.iter().filter_map(Value::as_str).map(canonical_boundary).collect::<Vec<_>>())
                .unwrap_or_default();
            let missing = boundary_names::interface_pairs()
                .iter()
                .filter(|(_, _, exception)| *exception)
                .flat_map(|(stationary, rotating, _)| [*stationary, *rotating])
                .filter(|name| !names.iter().any(|value| value == *name))
                .collect::<Vec<_>>();
            if !missing.is_empty() {
                push(
                    findings, "R2", "R2_INTERFACE_MISSING", Severity::Blocker,
                    "双区网格缺少内部交界面",
                    format!("存在 fluid_stationary 与 fluid_rotating 双区，但 boundaries 缺少 {missing:?}；双区必须声明内部交界面，即使例外默认关闭也不能省略。"),
                    facts.setup_evidence("/boundaries"),
                    "在网格中标注 interface_rotor_stator_stationary/rotating 并成对声明；V-1 回读前该案例只作待裁定，不进入默认示例。",
                );
            }
        }
    }
    // 运行态同样要查：网格回读里出现双区却没有交界面组时，设置文件写没写都不能放过。
    if let Some(mesh) = facts.mesh() {
        let groups = mesh["physical_groups"].as_array().cloned().unwrap_or_default();
        let zone = |name: &str| {
            groups.iter().any(|group| group["dimension"] == 3 && group["name"] == name)
        };
        let declared = groups.iter().any(|group| {
            group["name"].as_str().is_some_and(|name| {
                // S2-02：legacy if_rotor_* 视为交界面别名，只读兼容并告警，不因新规则阻断。
                let canonical = canonical_boundary(name);
                boundary_names::lookup(&canonical).is_some_and(|spec| spec.kind == "interface")
                    || canonical.starts_with("interface_")
            })
        });
        let already = findings.iter().any(|finding| finding.code == "R2_INTERFACE_MISSING");
        if zone("fluid_stationary") && zone("fluid_rotating") && !declared && !already {
            push(
                findings, "R2", "R2_INTERFACE_MISSING", Severity::Blocker,
                "网格回读缺少内部交界面",
                "网格物理组同时包含 fluid_stationary 与 fluid_rotating，但没有 interface_* 组；双区网格必须声明内部交界面，设置文件无法替代网格侧标注。",
                facts.mesh_evidence("/physical_groups"),
                "在网格中标注 interface_rotor_stator_stationary/rotating 并重新回读，再声明到 boundaries。",
            );
        }
    }
    // 未验证例外必须由配置显式启用；默认配置里出现例外名只提示，不静默当作通过。
    if let Some(setup) = facts.setup() {
        let enabled = |exception: &str| {
            setup.pointer(&format!("/exceptions/{exception}")).and_then(Value::as_bool) == Some(true)
        };
        let unverified = setup["boundaries"]
            .as_array()
            .map(|items| items.iter().filter_map(Value::as_str).collect::<Vec<_>>())
            .unwrap_or_default()
            .iter()
            .filter_map(|name| boundary_names::lookup(name))
            .filter(|spec| spec.exception.is_some() && !enabled(spec.exception.as_deref().unwrap_or_default()))
            .map(|spec| spec.name.clone())
            .collect::<Vec<_>>();
        if !unverified.is_empty() {
            push(
                findings, "R2", "R2_EXCEPTION_NOT_ENABLED", Severity::Warning,
                "命名表例外未显式启用",
                format!("{unverified:?} 属未验证例外，但 setup 的 exceptions 开关未启用；它们只应在 V-1 回读后显式打开。"),
                facts.setup_evidence("/exceptions"),
                "在 case.json 显式设置 exceptions.internal_interface=true（需真机回读依据），或改回规范名并重新划网格。",
            );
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

/// 仅显式声明为层流时免查 k/ε。模型缺失、未知或互相矛盾时沿用严格检查。
fn declared_laminar(setup: &Value) -> bool {
    let mut found = false;
    for pointer in ["/physics/turbulence", "/physics/turbulence_model", "/solver/turbulence_model"] {
        let Some(value) = setup.pointer(pointer) else { continue };
        let name = value.as_str().or_else(|| value["model"].as_str()).or_else(|| value["type"].as_str());
        if !name.is_some_and(|s| s.trim().eq_ignore_ascii_case("laminar") || s.trim() == "层流") {
            return false;
        }
        found = true;
    }
    found
}

/// ④ 初始场：层流不求解湍流方程，但温度和材料规则仍然适用。
fn initial_rule(facts: &Facts, findings: &mut Vec<Finding>) {
    let Some(setup) = facts.setup() else { return };
    if !declared_laminar(setup) {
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
    match y_plus_max(facts.mesh()) {
        Some((value, pointer)) if value > 200.0 => push(
            findings, "R5", "R5_YPLUS_HIGH", Severity::Blocker,
            "壁面 y+ 远超壁面函数适用范围",
            format!("回读报告记录 y+ 最大值 {value:.1}；>200 时壁面函数与首层高度假设不再成立，近壁结果不可用。"),
            facts.mesh_evidence(pointer),
            "核对首层高度、层数与湍流壁面处理；按目标 y+ 重划边界层并重新回读，不要只改求解器设置。",
        ),
        Some((value, pointer)) if value > 100.0 => push(
            findings, "R5", "R5_YPLUS_HIGH", Severity::Warning,
            "壁面 y+ 偏高",
            format!("回读报告记录 y+ 最大值 {value:.1}；已超出常用壁面函数区间（30~100）的上界。"),
            facts.mesh_evidence(pointer),
            "确认壁面函数类型与 y+ 目标一致；必要时加密首层后重新回读。",
        ),
        None if y_plus_declared(facts.mesh()) => push(
            findings, "R5", "R5_YPLUS_UNKNOWN", Severity::Warning,
            "y+ 证据存在但无法识别",
            "回读报告包含 y+ 字段，但不是数字或 max/p99 形状；不能把无法解析当作没有证据。",
            facts.mesh_evidence("/y_plus"),
            "把 y+ 最大值写成数字或 {\"max\": 数值}，或补充边界层参数；不要静默跳过。",
        ),
        None => push(
            findings, "R5", "R5_BOUNDARY_LAYER_MISSING", Severity::Info,
            "缺少 y+ 或边界层证据",
            "回读报告没有 y+，setup 也没有边界层配置；第⑤类只能降级为未核对，不能视为通过。",
            facts.mesh_evidence("/y_plus"),
            "在网格回读中记录 y+ 分布（或至少最大值）与边界层参数，再运行预检。",
        ),
        _ => {}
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

/// 兼容常见 y+ 记录位置：数字、`{"max":…}`、`{"p99":…}` 或边界层子对象。
/// 返回实际命中的 JSON 指针，证据跳转与判定使用同一来源。
fn y_plus_max(mesh: Option<&Value>) -> Option<(f64, &'static str)> {
    let mesh = mesh?;
    for pointer in [
        "/y_plus",
        "/y_plus/max",
        "/y_plus/p99",
        "/y_plus_max",
        "/boundary_layer/y_plus_max",
        "/wall_y_plus/max",
    ] {
        if let Some(value) = number(mesh.pointer(pointer)) {
            return Some((value, pointer));
        }
    }
    None
}

/// 是否声明了 y+ 证据（即使形状无法解析），用于区分「缺失」与「无法识别」。
fn y_plus_declared(mesh: Option<&Value>) -> bool {
    mesh.is_some_and(|mesh| {
        ["/y_plus", "/y_plus_max", "/boundary_layer/y_plus_max", "/wall_y_plus"]
            .iter()
            .any(|pointer| mesh.pointer(pointer).is_some_and(|value| !value.is_null()))
    })
}

/// 读取进出口流量/热量：兼容 `measurement.*`、`*_kg_s` 与独立 `mass_flow`/`energy_balance` 段。
fn pair_from(setup: &Value, section: &str, inlet_keys: &[&str], outlet_keys: &[&str]) -> Option<(f64, f64)> {
    let section = setup.get(section).filter(|value| value.is_object());
    for key in inlet_keys {
        let inlet = section.and_then(|value| number(value.get(*key)));
        let outlet = outlet_keys
            .iter()
            .find_map(|outlet_key| section.and_then(|value| number(value.get(*outlet_key))));
        if let (Some(inlet), Some(outlet)) = (inlet, outlet) {
            return Some((inlet, outlet));
        }
    }
    // 嵌套写法：{"mass_flow": {"inlet": 0.42, "outlet": 0.17}}
    let nested = setup.get("mass_flow").filter(|value| value.is_object());
    let inlet = nested.and_then(|value| number(value.get("inlet")))?;
    let outlet = nested.and_then(|value| number(value.get("outlet")))?;
    Some((inlet, outlet))
}

/// ⑥a 流量守恒：进出口质量流量相对偏差 >1% 警告、>20% 阻断。
fn mass_balance(setup: &Value, facts: &Facts, findings: &mut Vec<Finding>) {
    let Some((inlet, outlet)) = pair_from(
        setup,
        "measurement",
        &["inlet_mass_flow_kg_s", "mass_in_kg_s", "inlet_kg_s"],
        &["outlet_mass_flow_kg_s", "mass_out_kg_s", "outlet_kg_s"],
    ) else {
        return;
    };
    let scale = inlet.abs().max(outlet.abs());
    if scale <= 0.0 {
        return;
    }
    let relative = (inlet - outlet).abs() / scale;
    let code = "R6_MASS_IMBALANCE";
    if relative > 0.2 {
        push(
            findings, "R6", code, Severity::Blocker,
            "进出口质量流量严重不守恒",
            format!("入口 {inlet:.6} kg/s、出口 {outlet:.6} kg/s，相对偏差 {:.1}%；超过 20% 说明边界流量或分区设置有误。", relative * 100.0),
            facts.setup_evidence("/measurement"),
            "核对入口/出口流量来源、密度与面积换算，确认没有漏设出口或重复计入交界面通量。",
        );
    } else if relative > 0.01 {
        push(
            findings, "R6", code, Severity::Warning,
            "进出口质量流量偏差偏大",
            format!("入口 {inlet:.6} kg/s、出口 {outlet:.6} kg/s，相对偏差 {:.1}%（阈值 1%）。", relative * 100.0),
            facts.setup_evidence("/measurement"),
            "先确认监测面完整覆盖进出口，再检查流量给定方式与密度来源。",
        );
    }
}

/// ⑥b 能量守恒：仅在开启能量方程时核对进出口热流；>5% 警告。
fn energy_balance(setup: &Value, facts: &Facts, findings: &mut Vec<Finding>) {
    let Some((inlet, outlet)) = pair_from(
        setup,
        "energy_balance",
        &["inlet_W", "heat_in_W"],
        &["outlet_W", "heat_out_W"],
    ) else {
        return;
    };
    let scale = inlet.abs().max(outlet.abs());
    if scale <= 0.0 {
        return;
    }
    let relative = (inlet - outlet).abs() / scale;
    if relative > 0.05 {
        push(
            findings, "R6", "R6_ENERGY_IMBALANCE", Severity::Warning,
            "进出口能量不守恒",
            format!("入口 {inlet:.6} W、出口 {outlet:.6} W，相对偏差 {:.1}%（阈值 5%）。", relative * 100.0),
            facts.setup_evidence("/energy_balance"),
            "核对能量方程、壁面热流与出入口总温；偏差不能只靠放宽收敛阈值处理。",
        );
    }
}

/// ⑥ 质量/能量守恒与流量一致性：检测面几何自洽、落在计算域内且进出口流量/热量自洽。
fn conservation_rule(facts: &Facts, findings: &mut Vec<Finding>) {
    let Some(setup) = facts.setup() else { return };
    mass_balance(setup, facts, findings);
    if setup["physics"]["energy"].as_bool() == Some(true) {
        energy_balance(setup, facts, findings);
    }
    // 有流量/能量证据段但键名无法识别时明确提示，不能静默当作没有证据。
    let flow_declared = setup["measurement"]
        .as_object()
        .is_some_and(|measurement| measurement.keys().any(|key| key.contains("flow") || key.contains("kg_s")))
        || setup.get("mass_flow").is_some();
    let flow_parsed = pair_from(
        setup,
        "measurement",
        &["inlet_mass_flow_kg_s", "mass_in_kg_s", "inlet_kg_s"],
        &["outlet_mass_flow_kg_s", "mass_out_kg_s", "outlet_kg_s"],
    )
    .is_some();
    if flow_declared && !flow_parsed {
        push(
            findings, "R6", "R6_CONSERVATION_EVIDENCE_UNKNOWN", Severity::Warning,
            "流量证据存在但无法识别",
            "measurement/mass_flow 含流量字段，但没有可配对识别的进出口数值；无法核对守恒。",
            facts.setup_evidence("/measurement"),
            "按 inlet_mass_flow_kg_s / outlet_mass_flow_kg_s 或 mass_flow.inlet/outlet 记录数值，并注明来源。",
        );
    }
    let energy_declared = setup.get("energy_balance").is_some();
    let energy_parsed = pair_from(setup, "energy_balance", &["inlet_W", "heat_in_W"], &["outlet_W", "heat_out_W"]).is_some();
    if setup["physics"]["energy"].as_bool() == Some(true) && energy_declared && !energy_parsed {
        push(
            findings, "R6", "R6_CONSERVATION_EVIDENCE_UNKNOWN", Severity::Warning,
            "能量证据存在但无法识别",
            "energy_balance 含字段，但没有可配对识别的进出口热流；无法核对能量守恒。",
            facts.setup_evidence("/energy_balance"),
            "按 inlet_W / outlet_W 记录数值，或在报告中标明未核对。",
        );
    }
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
        let frames = setup["reference_frames"].as_array().cloned().unwrap_or_default();
        let rotating_zones = setup
            .pointer("/mesh/zone_cells")
            .and_then(Value::as_object)
            .map(|zones| zones.keys().filter(|name| name.contains("rotating")).cloned().collect::<Vec<_>>())
            .unwrap_or_default();
        let missing_zone = rotating_zones.iter().find(|zone| {
            !frames.iter().any(|frame| {
                frame["frame"].as_u64() == Some(1) && frame["zone"].as_str() == Some(zone.as_str())
            })
        });
        if let Some(zone) = missing_zone {
            push(
                findings, "R7", "R7_ROTATING_WALL_MISSING", Severity::Blocker,
                "旋转区没有声明参考系",
                format!("{zone} 是旋转网格区，但 reference_frames 中没有该区 frame=1 的记录；壁面会按静止处理。"),
                facts.setup_evidence("/reference_frames"),
                "按网格区补 reference_frames（zone + frame=1 + 该区壁面），不要新增旋转壁面名。",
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
            // 相对路径按案例根目录解析，不能依赖进程 CWD。
            let exists = if path.is_absolute() { path.is_file() } else { facts.root.join(path).is_file() };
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



pub fn load_waivers(root: &Path) -> Result<Vec<Waiver>> {
    let file = dir(root).join("waivers.json");
    match std::fs::read(&file) {
        Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("豁免记录损坏：{}", file.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(error.into()),
    }
}

/// 追加豁免：code 必须在支持清单内、理由与操作者必填、有效期默认 7 天且最多 30 天。
/// 旧记录不删除也不覆盖，撤销通过 `revoke_waiver` 留痕。
pub fn add_waiver(
    root: &Path,
    code: &str,
    reason: &str,
    operator: Option<String>,
    scope: Option<String>,
    days: Option<u32>,
) -> Result<Waiver> {
    if !known_codes().contains(&code) {
        bail!("未知预检 code：{code}；豁免只能引用预检报告里的稳定 code");
    }
    if reason.trim().is_empty() {
        bail!("豁免必须填写理由");
    }
    let operator = operator
        .or_else(current_operator)
        .filter(|value| !value.trim().is_empty())
        .context("豁免必须记录操作者（无法从系统登录名推断时请显式传入 operator）")?;
    let scope = scope.unwrap_or_else(|| "solve".into());
    if !matches!(scope.trim(), "" | "case" | "solve" | "preprocess" | "partition" | "recombine") {
        bail!("豁免作用域不合法：{scope}；只接受 solve / case / preprocess / partition / recombine");
    }
    let days = days.unwrap_or(7);
    if !(1..=30).contains(&days) {
        bail!("豁免有效期必须在 1~30 天之间");
    }
    // S2-10：豁免必须绑定最近一次预检报告编号与具体 finding 证据，不能创建孤立豁免。
    let latest: Report = std::fs::read(dir(root).join("latest.json"))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .context("豁免必须绑定预检报告：请先运行 qflux_precheck 生成最新报告")?;
    if latest.id.trim().is_empty() {
        bail!("最近预检报告缺少编号，请重新运行 qflux_precheck 后再登记豁免");
    }
    let finding = latest
        .findings
        .iter()
        .find(|finding| finding.code == code)
        .with_context(|| format!("最近一次预检没有 {code}，不能豁免未出现的结论"))?;
    if finding.evidence.trim().is_empty() {
        bail!("{code} 缺少证据路径，不能登记豁免");
    }
    let precheck_id = latest.id.clone();
    let evidence = finding.evidence.clone();
    let created_at = now();
    let expires_at = (chrono::Local::now() + chrono::Duration::days(days as i64))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let waiver = Waiver {
        id: format!("W-{}", crate::run_store::unique_id()),
        code: code.into(),
        precheck_id,
        evidence,
        scope: scope.trim().into(),
        reason: reason.trim().into(),
        operator: Some(operator),
        created_at,
        expires_at,
        revoked_at: None,
        revoked_by: None,
    };
    let mut waivers = load_waivers(root)?;
    waivers.push(waiver.clone());
    save_waivers(root, &waivers)?;
    Ok(waiver)
}

/// 撤销豁免：按 id 或 code 匹配当前生效记录，写入撤销时间与操作者。
pub fn revoke_waiver(root: &Path, id_or_code: &str, operator: Option<String>) -> Result<Waiver> {
    let operator = operator
        .or_else(current_operator)
        .filter(|value| !value.trim().is_empty())
        .context("撤销豁免必须记录操作者")?;
    let mut waivers = load_waivers(root)?;
    let stamp = now();
    let waiver = waivers
        .iter_mut()
        .rev()
        .find(|waiver| {
            (waiver.id == id_or_code || waiver.code == id_or_code)
                && waiver.revoked_at.is_none()
                && waiver.active("solve", &stamp)
        })
        .with_context(|| format!("没有可撤销的生效豁免：{id_or_code}"))?;
    waiver.revoked_at = Some(stamp);
    waiver.revoked_by = Some(operator);
    let revoked = waiver.clone();
    save_waivers(root, &waivers)?;
    Ok(revoked)
}

fn save_waivers(root: &Path, waivers: &[Waiver]) -> Result<()> {
    let directory = dir(root);
    std::fs::create_dir_all(&directory)?;
    crate::run_store::write_json(&directory.join("waivers.json"), &serde_json::to_value(waivers)?)
}

/// 当前阶段生效的豁免 code。
#[allow(dead_code)]
pub fn active_codes(root: &Path, stage: &str) -> Result<Vec<String>> {
    let stamp = now();
    Ok(load_waivers(root)?
        .iter()
        .filter(|waiver| waiver.active(stage, &stamp))
        .map(|waiver| waiver.code.clone())
        .collect())
}

fn evaluate(findings: Vec<Finding>, waivers: &[Waiver], stage: &str) -> Gate {
    let stamp = now();
    let active = waivers
        .iter()
        .filter(|waiver| waiver.active(stage, &stamp))
        .map(|waiver| waiver.code.as_str())
        .collect::<Vec<_>>();
    let mut blockers = Vec::new();
    let mut waived = Vec::new();
    for finding in findings.iter().filter(|finding| finding.severity == Severity::Blocker) {
        if active.contains(&finding.code.as_str()) {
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
    run_for(root, cfg, "solve")
}

/// 按阶段运行预检：豁免只对匹配作用域生效（`case` 覆盖全部阶段）。
pub fn run_for(root: &Path, cfg: &crate::config::Config, stage: &str) -> Result<Report> {
    if !root.is_dir() {
        bail!("案例目录不存在：{}", root.display());
    }
    let facts = Facts::collect(root);
    let findings = rules(&facts, cfg);
    let waivers = load_waivers(root)?;
    let gate = evaluate(findings.clone(), &waivers, stage);
    let generated_at = now();
    let id = report_id(&findings, &generated_at, stage);
    let report = Report {
        schema: SCHEMA,
        id,
        naming_version: boundary_names::naming_version().into(),
        generated_at,
        findings,
        waivers,
        gate,
        inputs: json!({
            "stage": stage,
            "mesh_report": facts.mesh.as_ref().map(|(path, _)| path.clone()),
            "geometry_report": facts.geometry.as_ref().map(|(path, _)| path.clone()),
            "setup": facts.setup.as_ref().map(|(path, _)| path.clone()),
            "qfx": facts.qfx.as_ref().map(|(path, bytes)| json!({"path": path, "bytes": bytes})),
            "run_records": facts.run_records,
        }),
    };
    persist(root, &report)?;
    Ok(report)
}

/// 报告编号：绑定 findings、阶段与生成时间；豁免只认与本次报告一致的编号。
fn report_id(findings: &[Finding], generated_at: &str, stage: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(stage.as_bytes());
    digest.update(generated_at.as_bytes());
    for finding in findings {
        digest.update(finding.code.as_bytes());
        digest.update(finding.evidence.as_bytes());
    }
    let hex = format!("{:x}", digest.finalize());
    format!("PC-{}", &hex[..16])
}

fn persist(root: &Path, report: &Report) -> Result<()> {    let directory = dir(root);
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
    crate::diagnosis::rerun_gate(root, "solve")?;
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
        lines.push("- 阶段闸门：禁止进入 Solve。豁免须用 qflux_precheck 的 waive_code/waive_reason 并记录操作者，有效期默认 7 天（最多 30 天），可用 revoke_code 撤销。".into());
    }
    let active = report.waivers.iter().filter(|waiver| waiver.revoked_at.is_none()).count();
    if !report.waivers.is_empty() {
        lines.push(format!(
            "- 豁免记录 {} 条（未撤销 {} 条）；理由、操作者、有效期与撤销记录见 00_agent/precheck/waivers.json。",
            report.waivers.len(),
            active
        ));
    }
    lines.join("\n")
}

/// `qflux_precheck` 工具入口：可选登记/撤销豁免，然后重新预检并返回摘要。
pub fn tool(args: &Value, ctx: &mut crate::tools::ToolCtx) -> Result<String> {
    use crate::tools::common::{get_str, paths::case_root};
    let root = case_root(ctx);
    let stage = get_str(args, "stage").unwrap_or_else(|| "solve".into());
    // 先落盘最新报告，豁免才能绑定报告编号与证据；登记后再重跑以反映闸门结果。
    let first = run_for(&root, ctx.cfg, &stage)?;
    let changed = args["waive_code"].as_str().is_some() || args["revoke_code"].as_str().is_some();
    if let Some(code) = get_str(args, "waive_code") {
        let reason = get_str(args, "waive_reason").unwrap_or_default();
        let waiver = add_waiver(
            &root,
            &code,
            &reason,
            get_str(args, "operator"),
            get_str(args, "waive_scope"),
            args["waive_days"].as_u64().map(|value| value as u32),
        )?;
        (ctx.emit)(crate::tools::ToolEv::Log(format!(
            "预检豁免已登记：{}（{}，绑定 {}，作用域 {}，有效至 {}）",
            waiver.code, waiver.id, waiver.precheck_id, waiver.scope, waiver.expires_at
        )));
    }
    if let Some(code) = get_str(args, "revoke_code") {
        let waiver = revoke_waiver(&root, &code, get_str(args, "operator"))?;
        (ctx.emit)(crate::tools::ToolEv::Log(format!(
            "预检豁免已撤销：{}（{}）",
            waiver.code,
            waiver.revoked_at.unwrap_or_default()
        )));
    }
    let report = if changed { run_for(&root, ctx.cfg, &stage)? } else { first };
    let mut text = render(&report, args["include_info"].as_bool().unwrap_or(false));
    if ctx.cfg.qflux.live_gui && stage == "solve" && !changed && !ctx.wf.case_dir.is_empty() {
        if let Some(next) = crate::handoff::prechecked(ctx.wf, report.gate.passed) {
            text.push('\n');
            text.push_str(&next);
        }
    }
    Ok(text)
}

#[allow(dead_code)]
pub(crate) mod samples;
#[cfg(test)]
mod tests;
