//! v0.1.59 边界面命名表（单一来源）。
//!
//! 只保留入口、出口、进出口交界面与统一壁面 `Wall`；旋转参考系按网格区
//! （`reference_frames[].zone`）声明，不再用 `Wall_rotating` 之类的壁面名区分。
//! 命名表只允许一类例外：内部旋转/静止交界面 `interface_rotor_stator_*`，
//! 需真机回读（V-1）后在配置中显式启用，`enabled_by_default=false`。
//! 旧名只读兼容并给出迁移提示，新示例、模板与报告一律写本表名称。
//!
//! 文档与脚本读取同一份 `references/boundary-names.json`：本模块在编译期内嵌该文件，
//! 并用测试保证两套技能内的副本完全一致。

use serde::Deserialize;
use std::sync::OnceLock;

pub const NAMING_VERSION: &str = "v0.1.59";
pub const INLET: &str = "inlet";
pub const OUTLET: &str = "outlet";
pub const WALL: &str = "Wall";

/// 命名表原文；与两套技能目录内的 JSON 完全一致（见 tests）。
const TABLE: &str = include_str!("../assets/skills/ceiling-fan-cfd/references/boundary-names.json");
#[cfg(test)]
const SKILL_COPY: &str = include_str!("../assets/skills/freecad-gmsh-qflux/references/boundary-names.json");

#[derive(Clone, Debug, Deserialize)]
#[allow(dead_code)] // 字段与 references/boundary-names.json 一一对应，供文档与回归核对
pub struct NameSpec {
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub side: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub pair: Option<String>,
    #[serde(default)]
    pub reference_frame: u8,
    #[serde(default)]
    pub exception: Option<String>,
    #[serde(default)]
    pub requires_readback: bool,
    #[serde(default = "default_enabled")]
    pub enabled_by_default: bool,
    #[serde(default)]
    pub note: String,
}

fn default_enabled() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize)]
struct LegacyExact {
    exact: std::collections::BTreeMap<String, String>,
    prefix: Vec<LegacyPrefix>,
    ambiguous: Vec<String>,
}

#[derive(Clone, Debug, Deserialize)]
struct LegacyPrefix {
    prefix: String,
    target: String,
    note: String,
}

#[derive(Clone, Debug, Deserialize)]
struct Table {
    naming_version: String,
    names: Vec<NameSpec>,
    legacy: LegacyExact,
}

fn table() -> &'static Table {
    static PARSED: OnceLock<Table> = OnceLock::new();
    PARSED.get_or_init(|| {
        serde_json::from_str(TABLE).expect("内置边界面命名表必须是合法 JSON")
    })
}

/// 命名表版本；报告与复现卡用它记录命名口径。
pub fn naming_version() -> &'static str {
    &table().naming_version
}

pub fn specs() -> &'static [NameSpec] {
    &table().names
}

pub fn lookup(name: &str) -> Option<&'static NameSpec> {
    table().names.iter().find(|spec| spec.name == name)
}

/// 统一壁面名（按参考系区分，不按部件）。
pub fn wall_names() -> Vec<&'static str> {
    table()
        .names
        .iter()
        .filter(|spec| spec.kind == "wall")
        .map(|spec| spec.name.as_str())
        .collect()
}

/// 交界面配对：`(静止侧, 旋转侧, 是否为例外)`。
pub fn interface_pairs() -> Vec<(&'static str, &'static str, bool)> {
    table()
        .names
        .iter()
        .filter(|spec| spec.kind == "interface" && spec.role.as_deref() == Some("stationary"))
        .filter_map(|spec| spec.pair.as_deref().map(|pair| (spec.name.as_str(), pair, spec.exception.is_some())))
        .collect()
}

/// 命名表例外（当前只有内部交界面一对）；报告与检查据此声明「唯一例外」。
#[cfg(test)]
pub fn exceptions() -> Vec<&'static NameSpec> {
    table().names.iter().filter(|spec| spec.exception.is_some()).collect()
}

/// 例外是否默认启用；规格要求为 false，必须由配置显式打开。
#[cfg(test)]
pub fn exception_enabled_by_default(name: &str) -> bool {
    lookup(name).is_some_and(|spec| spec.exception.is_some() && spec.enabled_by_default)
}

/// 名称解析结果；旧名不会被静默当作新名。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Resolution {
    Canonical(&'static str),
    /// 旧名可读，但必须提示迁移目标。
    Legacy { target: &'static str, hint: String },
    /// 旧名语义分不清两侧，必须由人工明确目标名。
    Ambiguous { hint: String },
    Unknown,
}

pub fn resolve(name: &str) -> Resolution {
    if let Some(spec) = lookup(name) {
        return Resolution::Canonical(spec.name.as_str());
    }
    let legacy = &table().legacy;
    if legacy.ambiguous.iter().any(|item| item == name) {
        return Resolution::Ambiguous {
            hint: format!(
                "旧接口名 {name} 分不清静止/旋转两侧，请改用 interface_*_stationary / interface_*_rotating"
            ),
        };
    }
    if let Some(target) = legacy.exact.get(name) {
        return Resolution::Legacy {
            target: lookup(target).map(|spec| spec.name.as_str()).unwrap_or(WALL),
            hint: format!("{name} 是旧名，仅只读兼容；新模板请写 {target}"),
        };
    }
    if let Some(rule) = legacy
        .prefix
        .iter()
        .find(|rule| name.to_ascii_lowercase().starts_with(&rule.prefix))
    {
        return Resolution::Legacy {
            target: lookup(&rule.target).map(|spec| spec.name.as_str()).unwrap_or(WALL),
            hint: format!("{}（{} → {}）", rule.note, name, rule.target),
        };
    }
    Resolution::Unknown
}

/// 审计问题；旧名与未知名分开，避免调用方靠字符串猜测。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AuditIssue {
    Legacy { target: String, hint: String },
    Ambiguous { hint: String },
    Unknown { name: String },
}

/// 校验一组边界名，返回可直接展示的问题清单（空表示全部合规）。
pub fn audit<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<AuditIssue> {
    let mut issues = Vec::new();
    for name in names {
        match resolve(name) {
            Resolution::Canonical(_) => {}
            Resolution::Legacy { target, hint } => issues.push(AuditIssue::Legacy { target: target.into(), hint }),
            Resolution::Ambiguous { hint } => issues.push(AuditIssue::Ambiguous { hint }),
            Resolution::Unknown => issues.push(AuditIssue::Unknown { name: name.into() }),
        }
    }
    issues
}

/// 参考系：静止 `0`、旋转 `1`；例外名在真机回读前仍按表中声明返回。
#[cfg(test)]
pub fn reference_frame(name: &str) -> Option<u8> {
    lookup(name).map(|spec| spec.reference_frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 两套技能必须使用同一份命名表，否则示例与检查会互相矛盾。
    #[test]
    fn skills_share_one_table() {
        assert_eq!(TABLE, SKILL_COPY, "ceiling-fan-cfd 与 freecad-gmsh-qflux 的命名表不一致");
        assert_eq!(naming_version(), "v0.1.59");
        assert_eq!(specs().len(), 9);
        assert!(!TABLE.contains("\"name\": \"Wall_rotating\""), "Wall_rotating 不得再作为规范名");
    }

    /// 命名表正文不得出现逐面/逐部件壁面名；旧名只存在于 legacy 兼容段。
    #[test]
    fn table_has_no_per_face_wall_names() {
        for name in ["wall_blades", "wall_hub", "wall_ceiling", "wall_floor", "wall_duct", "if_rotor_rot"] {
            assert!(lookup(name).is_none(), "{name} 不应出现在命名表正文");
        }
        for spec in specs() {
            assert!(!spec.name.starts_with("wall_"), "{} 仍是逐面壁面名", spec.name);
        }
    }

    #[test]
    fn canonical_names_cover_required_roles() {
        assert_eq!(lookup(INLET).map(|s| s.kind.as_str()), Some("inlet"));
        assert_eq!(lookup(OUTLET).map(|s| s.kind.as_str()), Some("outlet"));
        assert_eq!(lookup(WALL).map(|s| s.kind.as_str()), Some("wall"));
        assert_eq!(reference_frame(WALL), Some(0));
        let pairs = interface_pairs();
        assert_eq!(pairs.len(), 3);
        assert!(pairs.iter().any(|(a, b, _)| *a == "interface_inlet_stationary" && *b == "interface_inlet_rotating"));
        assert!(pairs.iter().any(|(a, b, _)| *a == "interface_outlet_stationary" && *b == "interface_outlet_rotating"));
        assert!(pairs.iter().any(|(a, b, exception)| *a == "interface_rotor_stator_stationary"
            && *b == "interface_rotor_stator_rotating"
            && *exception));
    }

    /// 规格只允许唯一的例外（内部交界面），且不得默认启用。
    #[test]
    fn single_exception_is_declared_and_disabled_by_default() {
        let exceptions = exceptions();
        assert_eq!(exceptions.len(), 2, "例外只允许内部交界面一对");
        for spec in &exceptions {
            assert_eq!(spec.exception.as_deref(), Some("internal_interface"));
            assert!(spec.requires_readback, "{} 必须标注 V-1 待回读", spec.name);
            assert!(!spec.enabled_by_default, "{} 不得默认启用", spec.name);
            assert!(!exception_enabled_by_default(&spec.name));
        }
        assert!(lookup(WALL).is_some());
        assert!(lookup("Wall_rotating").is_none(), "旋转壁面例外必须删除，改按网格区声明");
    }

    /// 旧名只读兼容：迁移提示必须给出目标名，歧义名不得被猜成某一侧。
    #[test]
    fn legacy_names_migrate_with_hint() {
        match resolve("wall_blades") {
            Resolution::Legacy { target, hint } => {
                assert_eq!(target, WALL);
                assert!(hint.contains("仅只读兼容"));
            }
            other => panic!("未识别旧壁面名：{other:?}"),
        }
        match resolve("Wall_rotating") {
            Resolution::Legacy { target, hint } => {
                assert_eq!(target, WALL, "Wall_rotating 必须归一到 Wall");
                assert!(hint.contains("仅只读兼容"));
            }
            other => panic!("未识别旧旋转壁面名：{other:?}"),
        }
        match resolve("if_rotor_stat") {
            Resolution::Legacy { target, hint } => {
                assert_eq!(target, "interface_rotor_stator_stationary");
                assert!(hint.contains("interface_rotor_stator_stationary"));
            }
            other => panic!("未识别旧接口名：{other:?}"),
        }
        assert!(matches!(resolve("interface_rotor_stator"), Resolution::Ambiguous { .. }));
        assert!(matches!(resolve("mystery"), Resolution::Unknown));
        assert!(audit(["inlet", "Wall", "wall_hub"]).len() == 1);
    }

    // ---- A0：随包示例与命名表一致性（编译期内嵌，改动即失败） ----

    const CEILING_SETUP: &str = include_str!("../assets/skills/ceiling-fan-cfd/assets/qflux.setup.example.json");
    const CEILING_SCRIPTS: [&str; 4] = [
        include_str!("../assets/skills/ceiling-fan-cfd/scripts/gmsh_surfaces.py"),
        include_str!("../assets/skills/ceiling-fan-cfd/scripts/qflux_adapter.py"),
        include_str!("../assets/skills/ceiling-fan-cfd/scripts/make_qflux_config.py"),
        include_str!("../assets/skills/ceiling-fan-cfd/scripts/build_room_domain.py"),
    ];
    const FAN_SCRIPTS: [&str; 3] = [
        include_str!("../assets/skills/freecad-gmsh-qflux/scripts/fan_example/build_fan_cfd.py"),
        include_str!("../assets/skills/freecad-gmsh-qflux/scripts/fan_example/export_fan_si.py"),
        include_str!("../assets/skills/freecad-gmsh-qflux/scripts/fan_example/mesh_fan_gmsh.py"),
    ];
    const HANDOFF: &str = include_str!("../assets/skills/freecad-gmsh-qflux/references/qflux-handoff.md");
    const FAN_EXAMPLE: &str = include_str!("../assets/skills/freecad-gmsh-qflux/references/fan-example.md");
    /// 逐面/逐部件壁面名；只允许出现在文档的“旧名，仅只读兼容”附录里。
    const FORBIDDEN: [&str; 10] = [
        "wall_blades", "wall_hub", "wall_ceiling", "wall_floor", "wall_fan_fixed",
        "wall_inner_screen", "wall_outer_screen", "wall_duct", "wall_rotor", "wall_stator",
    ];

    /// ③ 示例 setup 只启用规范名，且与示例脚本输出约定一致（分区并集）。
    #[test]
    fn example_setup_matches_naming_table() {
        let setup: serde_json::Value = serde_json::from_str(CEILING_SETUP).expect("示例 setup 必须是合法 JSON");
        assert_eq!(setup["naming_version"], naming_version());
        let boundaries = setup["boundaries"].as_array().expect("示例必须有 boundaries");
        let boundaries = boundaries.iter().filter_map(|value| value.as_str()).collect::<Vec<_>>();
        for name in &boundaries {
            let spec = lookup(name).unwrap_or_else(|| panic!("示例边界 {name} 不在命名表内"));
            assert!(spec.exception.is_none(), "示例不得默认启用例外 {name}");
        }
        let mut union = Vec::new();
        for (zone, list) in setup["boundary_zones"].as_object().expect("示例必须有 boundary_zones") {
            for name in list.as_array().expect("分区边界必须是数组") {
                let name = name.as_str().expect("边界名必须是字符串");
                assert!(boundaries.contains(&name), "{zone} 的 {name} 未出现在 boundaries");
                union.push(name);
            }
        }
        union.sort();
        union.dedup();
        let mut expected = boundaries.clone();
        expected.sort();
        expected.dedup();
        assert_eq!(union, expected, "boundaries 必须等于各分区边界并集");
        assert_eq!(boundaries, vec![WALL], "壁面只保留统一 Wall，旋转参考系按区声明");
    }

    /// 示例的参考系按网格区声明，例外只作为默认关闭的候选出现。
    #[test]
    fn example_reference_frames_and_interfaces_follow_table() {
        let setup: serde_json::Value = serde_json::from_str(CEILING_SETUP).unwrap();
        for frame in setup["reference_frames"].as_array().expect("示例必须有 reference_frames") {
            let zone = frame["zone"].as_str().expect("参考系必须按网格区声明");
            let expected = if zone.contains("rotating") { 1 } else { 0 };
            assert_eq!(frame["frame"].as_u64(), Some(expected), "{zone} 的参考系与区语义不一致");
            for name in frame["boundaries"].as_array().unwrap() {
                let name = name.as_str().unwrap();
                assert_eq!(lookup(name).map(|spec| spec.kind.as_str()), Some("wall"), "参考系只用于壁面");
                assert!(
                    setup["boundaries"].as_array().unwrap().iter().any(|item| item.as_str() == Some(name)),
                    "{name} 不在 boundaries"
                );
            }
        }
        assert_eq!(setup["interfaces"].as_array().map(Vec::len), Some(0), "默认不启用任何例外配对");
        assert_eq!(setup["exceptions"]["internal_interface"], false);
        let candidates = setup["exception_candidates"].as_array().expect("例外候选必须可追溯");
        assert_eq!(candidates.len(), 1);
        let candidate = &candidates[0];
        let pairs = interface_pairs();
        assert!(pairs.iter().any(|(a, b, exception)| {
            *exception
                && candidate["stationary"].as_str() == Some(*a)
                && candidate["rotating"].as_str() == Some(*b)
        }));
        assert_eq!(candidate["enabled"], false);
        assert_eq!(candidate["requires_v1_readback"], true);
    }

    /// ① 新示例/模板/脚本正文不再出现逐面/逐部件壁面名。
    #[test]
    fn new_assets_emit_no_per_face_wall_names() {
        for (label, text) in CEILING_SCRIPTS
            .iter()
            .map(|text| ("ceiling", *text))
            .chain(FAN_SCRIPTS.iter().map(|text| ("fan_example", *text)))
        {
            for token in FORBIDDEN {
                assert!(!text.contains(token), "{label} 仍出现逐面壁面名 {token}");
            }
        }
        for token in FORBIDDEN {
            assert!(!CEILING_SETUP.contains(token), "示例 setup 仍出现 {token}");
        }
    }

    /// ⑥ 文档保留旧名时必须标注“旧名，仅只读兼容”，且正文改用新表。
    #[test]
    fn handoff_documents_legacy_as_read_only_appendix() {
        assert!(HANDOFF.contains("历史兼容：旧名（仅只读兼容）"), "缺少旧名兼容附录标题");
        assert!(HANDOFF.contains("interface_inlet_stationary"));
        assert!(!HANDOFF.contains("Wall_rotating"), "旧旋转壁面名应完全退役，只保留 wall_* 的只读兼容说明");
        assert!(!FAN_EXAMPLE.contains("Wall_rotating"), "示例文档正文不得再使用 Wall_rotating");
        assert!(FAN_EXAMPLE.contains("interface_outlet_rotating"));
        let (body, appendix) = HANDOFF
            .split_once("历史兼容：旧名（仅只读兼容）")
            .expect("缺少旧名兼容附录标题");
        assert!(appendix.contains("wall_rotor"), "附录必须保留旧名迁移说明");
        for token in FORBIDDEN {
            assert!(!body.contains(token), "正文（附录之前）仍出现旧名 {token}");
            if HANDOFF.contains(token) {
                assert!(appendix.contains(token), "{token} 出现在附录之外");
            }
        }
    }

    /// ⑨ 示例 setup 必须与技能脚本的实际输出对账，不能只与自身 boundary_zones 互证。
    #[test]
    fn example_setup_matches_script_output() {
        let dir = std::env::temp_dir().join(format!("qfa-a0-{}", crate::run_store::unique_id()));
        let case = dir.join("case");
        std::fs::create_dir_all(case.join("03日志脚本").join("03工况配置")).unwrap();
        let mut config: serde_json::Value = serde_json::from_str(include_str!(
            "../assets/skills/ceiling-fan-cfd/assets/case.example.json"
        ))
        .expect("case.example.json 必须是合法 JSON");
        config["case_id"] = serde_json::json!("example_fan");
        config["operating"]["rpm"] = serde_json::json!(0.0);
        config["operating"]["direction_viewed_from_plus_z"] = serde_json::json!("clockwise");
        config["geometry"]["swept_diameter_m"] = serde_json::json!(1.4);
        config["acceptance"]["blade_full_layer_min_fraction"] = serde_json::json!(0.9);
        std::fs::write(
            case.join("03日志脚本").join("03工况配置").join("case.json"),
            serde_json::to_vec(&config).unwrap(),
        )
        .unwrap();
        let mesh = dir.join("mesh.cgns");
        std::fs::write(&mesh, b"a0 fixture mesh").unwrap();
        let quality = dir.join("quality.json");
        std::fs::write(
            &quality,
            serde_json::to_vec(&serde_json::json!({
                "passed": true,
                "mesh_sha256": crate::validation::sha256(&mesh).unwrap(),
                "cells_total": 50,
                "zones": {
                    "fluid_stationary_surfaces_m": {"cells": 50, "boundaries": ["Wall"]}
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let output = dir.join("setup.json");
        let script = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/assets/skills/ceiling-fan-cfd/scripts/make_qflux_config.py"
        );
        let output_result = std::process::Command::new(crate::test_python())
            .arg(script)
            .arg("--case")
            .arg(&case)
            .arg("--quality")
            .arg(&quality)
            .arg("--mesh")
            .arg(&mesh)
            .arg("--target")
            .arg(dir.join("fan.qfx"))
            .arg("--result-dir")
            .arg(dir.join("result"))
            .arg("--output")
            .arg(&output)
            .output()
            .expect("需要 Python 3 运行技能脚本");
        assert!(
            output_result.status.success(),
            "make_qflux_config.py 执行失败：{}",
            String::from_utf8_lossy(&output_result.stderr)
        );
        let produced: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&output).unwrap()).unwrap();
        let example: serde_json::Value = serde_json::from_str(CEILING_SETUP).unwrap();
        assert_eq!(produced["boundaries"], example["boundaries"], "示例与脚本输出的边界集不一致");
        assert_eq!(produced["boundary_zones"], example["boundary_zones"]);
        assert_eq!(produced["reference_frames"], example["reference_frames"]);
        assert_eq!(produced["interfaces"], example["interfaces"]);
        assert_eq!(produced["naming_version"], example["naming_version"]);
        // 双区同名 Wall 的旋转案例属 V-1 待裁定：脚本必须拒绝，而不是生成会被预检阻断的默认示例。
        let two_zone = dir.join("quality-two-zone.json");
        std::fs::write(
            &two_zone,
            serde_json::to_vec(&serde_json::json!({
                "passed": true,
                "mesh_sha256": crate::validation::sha256(&mesh).unwrap(),
                "cells_total": 50,
                "zones": {
                    "fluid_stationary_surfaces_m": {"cells": 30, "boundaries": ["Wall"]},
                    "fluid_rotating_surfaces_m": {"cells": 20, "boundaries": ["Wall"]}
                }
            }))
            .unwrap(),
        )
        .unwrap();
        let rejected = std::process::Command::new(crate::test_python())
            .arg(script)
            .arg("--case").arg(&case)
            .arg("--quality").arg(&two_zone)
            .arg("--mesh").arg(&mesh)
            .arg("--target").arg(dir.join("fan.qfx"))
            .arg("--result-dir").arg(dir.join("result"))
            .arg("--output").arg(dir.join("setup-two-zone.json"))
            .output()
            .unwrap();
        assert!(!rejected.status.success(), "双区同名 Wall 必须被拒绝");
        assert!(String::from_utf8_lossy(&rejected.stderr).contains("V-1"), "{}", String::from_utf8_lossy(&rejected.stderr));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
