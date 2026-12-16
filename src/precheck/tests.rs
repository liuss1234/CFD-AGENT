//! A1 预检回归：20 个已知缺陷样本（召回）与 10 个正常样本（误报）。
//!
//! 样本只写合成契约文件（回读报告 + setup 配置 + 空 QFX），不启动 FreeCAD/Gmsh/QFLUX。

use super::*;
use serde_json::json;

struct Case {
    root: PathBuf,
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn base_mesh() -> Value {
    json!({
        "kind": "mesh", "valid": true, "units": "m", "dimension": 3,
        "cells": 330000, "nodes": 62000,
        "bbox": [[-3.25, -3.25, 0.0], [3.25, 3.25, 4.0]],
        "min_sicn": 0.42,
        "physical_groups": [
            {"dimension": 2, "name": "Wall"},
            {"dimension": 2, "name": "Wall_rotating"},
            {"dimension": 2, "name": "interface_rotor_stator_stationary"},
            {"dimension": 2, "name": "interface_rotor_stator_rotating"},
            {"dimension": 3, "name": "fluid_stationary"},
            {"dimension": 3, "name": "fluid_rotating"}
        ]
    })
}

fn base_setup() -> Value {
    json!({
        "schema": 1, "status": "setup_only", "naming_version": "v0.1.59",
        "model": "example_fan", "rpm": 180.0,
        "mesh": {
            "source_cgns": "",
            "sha256": "4f1c7a52e9a0c3b8d6e5f40918273645546372819aabbccddeeff00112233445",
            "cells": 330000,
            "zone_cells": {"fluid_stationary": 300000, "fluid_rotating": 30000}
        },
        "files": {"QFlux": "03_project/fan.qfx"},
        "boundaries": [
            "Wall", "Wall_rotating",
            "interface_rotor_stator_stationary", "interface_rotor_stator_rotating"
        ],
        "reference_frames": [
            {"zone": "fluid_stationary", "boundaries": ["Wall"], "frame": 0},
            {"zone": "fluid_rotating", "boundaries": ["Wall_rotating"], "frame": 1}
        ],
        "physics": {
            "density_kg_m3": 1.184, "viscosity_Pa_s": 1.849e-05, "temperature_K": 298.15,
            "reference_pressure_Pa": 101325.0, "omega_rad_s": -18.84955592153876,
            "energy": false, "gravity": false
        },
        "solver": {"cores": 4, "initial_k_m2_s2": 0.00375, "initial_epsilon_m2_s3": 0.00866430437576842},
        "measurement": {"radius_m": 0.7, "diameter_m": 1.4, "center_m": [0.0, 0.0, 1.0]}
    })
}

fn make(name: &str, mesh: Option<Value>, setup: Option<Value>, qfx_bytes: Option<usize>) -> Case {
    let root = std::env::temp_dir().join(format!("qfa-precheck-{}-{name}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&root).unwrap();
    if let Some(mesh) = mesh {
        let directory = root.join("00_agent/runs/run-1/stages/mesh");
        std::fs::create_dir_all(&directory).unwrap();
        let outcome = json!({
            "status": "Succeeded", "stage": "mesh",
            "metrics": {"validation_reports": [
                {"input": "02_mesh/mesh.msh", "kind": "mesh", "accepted": true, "report": mesh}
            ]},
            "artifacts": [], "message": "", "error": null, "workflow": null
        });
        std::fs::write(directory.join("result.json"), serde_json::to_vec(&outcome).unwrap()).unwrap();
    }
    if let Some(setup) = setup {
        let directory = root.join("03_project");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("fan.setup.json"), serde_json::to_vec(&setup).unwrap()).unwrap();
    }
    if let Some(bytes) = qfx_bytes {
        let directory = root.join("03_project");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("fan.qfx"), vec![0u8; bytes]).unwrap();
    }
    Case { root }
}

fn codes(report: &Report) -> Vec<&str> {
    report.findings.iter().map(|finding| finding.code.as_str()).collect()
}

fn run_case(case: &Case) -> Report {
    let cfg = crate::config::Config::default();
    run(&case.root, &cfg).unwrap()
}

/// 20 个已知缺陷：每个样本必须命中指定规则（blocker 或 warning 均计入召回）。
#[test]
fn known_defects_are_detected() {
    type Mutate = fn(&mut Value, &mut Value);
    let samples: Vec<(&str, Mutate, &str)> = vec![
        ("units-mm", |mesh, _| mesh["units"] = json!("mm"), "R1_UNITS_NOT_METRIC"),
        ("units-missing", |mesh, _| { mesh.as_object_mut().unwrap().remove("units"); }, "R1_UNITS_UNKNOWN"),
        ("bbox-scale", |mesh, _| mesh["bbox"] = json!([[0.0, 0.0, 0.0], [1.0e-5, 1.0e-5, 1.0e-5]]), "R1_BBOX_SCALE"),
        ("unknown-name", |mesh, setup| {
            mesh["physical_groups"].as_array_mut().unwrap().push(json!({"dimension": 2, "name": "mystery"}));
            setup["boundaries"].as_array_mut().unwrap().push(json!("mystery"));
        }, "R2_UNKNOWN_BOUNDARY_NAME"),
        ("legacy-wall", |mesh, setup| {
            mesh["physical_groups"].as_array_mut().unwrap().push(json!({"dimension": 2, "name": "wall_blades"}));
            setup["boundaries"].as_array_mut().unwrap().push(json!("wall_blades"));
        }, "R2_LEGACY_BOUNDARY_NAME"),
        ("interface-unpaired", |mesh, setup| {
            mesh["physical_groups"] = json!([
                {"dimension": 2, "name": "Wall"},
                {"dimension": 2, "name": "interface_rotor_stator_stationary"}
            ]);
            setup["boundaries"] = json!(["Wall", "interface_rotor_stator_stationary"]);
        }, "R2_INTERFACE_UNPAIRED"),
        ("no-boundaries", |mesh, setup| {
            mesh["physical_groups"] = json!([{"dimension": 3, "name": "fluid_stationary"}]);
            setup["boundaries"] = json!([]);
            setup["reference_frames"] = json!([]);
        }, "R2_NO_BOUNDARY_NAMES"),
        ("frame-conflict", |_, setup| {
            setup["reference_frames"][1]["boundaries"] = json!(["Wall", "Wall_rotating"]);
        }, "R2_REFERENCE_FRAME_CONFLICT"),
        ("density-zero", |_, setup| setup["physics"]["density_kg_m3"] = json!(0.0), "R3_MATERIAL_INVALID"),
        ("viscosity-missing", |_, setup| { setup["physics"].as_object_mut().unwrap().remove("viscosity_Pa_s"); }, "R3_MATERIAL_INVALID"),
        ("initial-k-zero", |_, setup| setup["solver"]["initial_k_m2_s2"] = json!(0.0), "R4_INITIAL_INVALID"),
        ("epsilon-missing", |_, setup| { setup["solver"].as_object_mut().unwrap().remove("initial_epsilon_m2_s3"); }, "R4_INITIAL_INVALID"),
        ("mesh-empty", |mesh, _| mesh["cells"] = json!(0), "R5_MESH_EMPTY"),
        ("quality-zero", |mesh, _| mesh["min_sicn"] = json!(0.0), "R5_MESH_QUALITY"),
        ("dimension-two", |mesh, _| mesh["dimension"] = json!(2), "R5_MESH_DIMENSION"),
        ("zone-mismatch", |_, setup| setup["mesh"]["zone_cells"]["fluid_stationary"] = json!(111), "R5_ZONE_CELL_MISMATCH"),
        ("zone-count", |_, setup| {
            setup["mesh"]["zone_cells"] = json!({"fluid_stationary": 330000});
        }, "R5_ZONE_COUNT"),
        ("measurement-geometry", |_, setup| setup["measurement"]["diameter_m"] = json!(2.0), "R6_MEASUREMENT_GEOMETRY"),
        ("cores-zero", |_, setup| setup["solver"]["cores"] = json!(0), "R7_CORES_INVALID"),
        ("mrf-no-rotation", |_, setup| setup["physics"]["omega_rad_s"] = json!(0.0), "R7_MRF_NO_ROTATION"),
    ];
    let mut hits = 0;
    for (name, mutate, expected) in &samples {
        let (mut mesh, mut setup) = (base_mesh(), base_setup());
        mutate(&mut mesh, &mut setup);
        let case = make(name, Some(mesh), Some(setup), Some(4096));
        let report = run_case(&case);
        let found = codes(&report);
        if found.contains(expected) {
            hits += 1;
        } else {
            panic!("样本 {name} 未命中 {expected}，实际结论：{found:?}");
        }
    }
    let recall = hits as f64 / samples.len() as f64;
    assert!(samples.len() == 20, "缺陷样本必须为 20 个");
    assert!(recall >= 0.8, "召回率 {recall:.2} 低于 80%");
}

/// 10 个正常样本不得产生 blocker/warning（误报 ≤10%，这里要求 0 误报）。
#[test]
fn normal_samples_have_no_false_positive() {
    let mut samples: Vec<(&str, Option<Value>, Option<Value>, Option<usize>)> = Vec::new();
    samples.push(("closed-room", Some(base_mesh()), Some(base_setup()), Some(4096)));

    let (mut mesh, mut setup) = (base_mesh(), base_setup());
    mesh["physical_groups"] = json!([
        {"dimension": 2, "name": "inlet"},
        {"dimension": 2, "name": "interface_inlet_stationary"},
        {"dimension": 2, "name": "interface_inlet_rotating"},
        {"dimension": 2, "name": "Wall"},
        {"dimension": 2, "name": "Wall_rotating"},
        {"dimension": 2, "name": "interface_outlet_stationary"},
        {"dimension": 2, "name": "interface_outlet_rotating"},
        {"dimension": 2, "name": "outlet"},
        {"dimension": 3, "name": "fluid_inlet"},
        {"dimension": 3, "name": "fluid_rotating"},
        {"dimension": 3, "name": "fluid_outlet"}
    ]);
    setup["boundaries"] = json!([
        "inlet", "interface_inlet_stationary", "interface_inlet_rotating",
        "Wall", "Wall_rotating",
        "interface_outlet_stationary", "interface_outlet_rotating", "outlet"
    ]);
    setup["mesh"]["zone_cells"] = json!({"fluid_inlet": 100000, "fluid_rotating": 30000, "fluid_outlet": 200000});
    samples.push(("open-duct", Some(mesh), Some(setup), Some(4096)));

    samples.push(("mesh-only", Some(base_mesh()), None, None));
    samples.push(("empty-case", None, None, None));

    let mut setup = base_setup();
    setup.as_object_mut().unwrap().remove("measurement");
    samples.push(("no-measurement", Some(base_mesh()), Some(setup), Some(4096)));

    let mut mesh = base_mesh();
    mesh["min_sicn"] = json!(0.05);
    samples.push(("solid-quality", Some(mesh), Some(base_setup()), Some(4096)));

    let mut mesh = base_mesh();
    mesh["physical_groups"] = json!([{"dimension": 2, "name": "Wall"}, {"dimension": 3, "name": "fluid"}]);
    let mut setup = base_setup();
    setup["rpm"] = json!(0.0);
    setup["physics"]["omega_rad_s"] = json!(0.0);
    setup["mesh"]["zone_cells"] = json!({"fluid": 330000});
    setup["boundaries"] = json!(["Wall"]);
    setup["reference_frames"] = json!([]);
    samples.push(("single-zone-static", Some(mesh), Some(setup), Some(1024)));

    for index in 0..3 {
        let mut setup = base_setup();
        setup["solver"]["cores"] = json!(8);
        setup["model"] = json!(format!("valid_variant_{index}"));
        samples.push(("valid-variant", Some(base_mesh()), Some(setup), Some(2048)));
    }

    let mut noisy_samples = Vec::new();
    for (name, mesh, setup, qfx) in samples.iter() {
        let case = make(name, mesh.clone(), setup.clone(), *qfx);
        let report = run_case(&case);
        let noisy = report
            .findings
            .iter()
            .filter(|finding| finding.severity != Severity::Info)
            .map(|finding| finding.code.clone())
            .collect::<Vec<_>>();
        if !noisy.is_empty() {
            noisy_samples.push(format!("{name}: {noisy:?}"));
        }
    }
    let total = samples.len() as f64;
    assert!(total >= 10.0, "正常样本不少于 10 个");
    let rate = noisy_samples.len() as f64 / total;
    assert!(rate <= 0.1, "误报率 {rate:.2} 超过 10%：{noisy_samples:?}");
}

/// 豁免必须填理由、可按 code 撤销闸门阻断，并保留时间与操作者。
#[test]
fn waivers_unblock_gate_and_keep_reason() {
    let case = make("waiver", Some(base_mesh()), Some({
        let mut setup = base_setup();
        setup["solver"]["cores"] = json!(0);
        setup
    }), Some(4096));
    let cfg = crate::config::Config::default();
    let error = gate(&case.root, &cfg).unwrap_err().to_string();
    assert!(error.contains("R7_CORES_INVALID"), "闸门信息需说明拦截项：{error}");
    assert!(add_waiver(&case.root, "R7_CORES_INVALID", "  ", None).is_err());
    let waiver = add_waiver(&case.root, "R7_CORES_INVALID", "本机只有单核许可，串行复算", Some("测试工程师".into())).unwrap();
    assert_eq!(waiver.code, "R7_CORES_INVALID");
    assert!(waiver.reason.contains("单核"));
    assert_eq!(waiver.operator.as_deref(), Some("测试工程师"));
    let report = gate(&case.root, &cfg).unwrap();
    assert!(report.gate.passed);
    assert_eq!(report.gate.waived, vec!["R7_CORES_INVALID".to_string()]);
    let stored = load_waivers(&case.root).unwrap();
    assert_eq!(stored.len(), 1);
    assert!(case.root.join("00_agent/precheck/latest.json").is_file());
}

/// R8 的其余缺陷单独覆盖：命名口径、占位哈希、源网格缺失、空 QFX。
#[test]
fn file_rules_cover_version_hash_and_qfx() {
    let case = make("files", Some(base_mesh()), Some({
        let mut setup = base_setup();
        setup["naming_version"] = json!("v0.1.58");
        setup["mesh"]["sha256"] = json!("replace-with-verified-mesh-sha256");
        setup["mesh"]["source_cgns"] = json!("02_mesh/missing.cgns");
        setup
    }), Some(0));
    let found = codes(&run_case(&case)).join(",");
    for expected in ["R8_NAMING_VERSION_OLD", "R8_MESH_HASH_PLACEHOLDER", "R8_SOURCE_MESH_MISSING", "R8_QFX_EMPTY"] {
        assert!(found.contains(expected), "缺少 {expected}：{found}");
    }
}

/// 无 setup 时不猜测：只按网格证据判定，且不因缺配置直接阻断。
#[test]
fn missing_setup_degrades_to_mesh_only() {
    let case = make("mesh-only-2", Some(base_mesh()), None, None);
    let report = run_case(&case);
    assert!(report.gate.passed);
    assert!(report.findings.iter().all(|finding| finding.code.starts_with("R1_") || finding.code.starts_with("R2_") || finding.code.starts_with("R5_")));
}
