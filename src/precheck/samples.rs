//! A1/A2/A5 共用样本：20 个缺陷、10 个正常、20 个诊断日志。
//!
//! 只写合成契约文件（回读报告 + setup + 空 QFX），不启动 FreeCAD/Gmsh/QFLUX；
//! 预检单测与 Bench 都从这里取样本，避免 Bench 指标与单测各算一套。

use serde_json::{json, Value};
use std::path::PathBuf;

pub(crate) struct Case {
    pub root: PathBuf,
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub(crate) fn base_mesh() -> Value {
    json!({
        "kind": "mesh", "valid": true, "units": "m", "dimension": 3,
        "cells": 330000, "nodes": 62000,
        "bbox": [[-3.25, -3.25, 0.0], [3.25, 3.25, 4.0]],
        "min_sicn": 0.42,
        "physical_groups": [
            {"dimension": 2, "name": "Wall"},
            {"dimension": 2, "name": "interface_rotor_stator_stationary"},
            {"dimension": 2, "name": "interface_rotor_stator_rotating"},
            {"dimension": 3, "name": "fluid_stationary"},
            {"dimension": 3, "name": "fluid_rotating"}
        ]
    })
}

pub(crate) fn base_setup() -> Value {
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
            "Wall", "interface_rotor_stator_stationary", "interface_rotor_stator_rotating"
        ],
        "boundary_zones": {
            "fluid_stationary": ["interface_rotor_stator_stationary"],
            "fluid_rotating": ["Wall", "interface_rotor_stator_rotating"]
        },
        "reference_frames": [
            {"zone": "fluid_stationary", "boundaries": [], "frame": 0},
            {"zone": "fluid_rotating", "boundaries": ["Wall"], "frame": 1}
        ],
        "exceptions": {"internal_interface": true},
        "interfaces": [
            {"stationary": "interface_rotor_stator_stationary", "rotating": "interface_rotor_stator_rotating",
             "exception": true, "requires_v1_readback": true}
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

pub(crate) fn make(name: &str, mesh: Option<Value>, setup: Option<Value>, qfx_bytes: Option<usize>) -> Case {
    // 样本名会拼进目录名：Windows 不接受 : * ? " < > | 等字符，统一替换为下划线，
    // 避免个别样本名导致 create_dir_all 报 Os error 267（目录名称无效）。
    let raw = format!("qfa-sample-{}-{name}", crate::run_store::unique_id());
    let safe: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let root = std::env::temp_dir().join(&safe);
    std::fs::create_dir_all(&root)
        .unwrap_or_else(|error| panic!("无法创建样本目录 {}: {error}", root.display()));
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

pub(crate) type Mutate = fn(&mut Value, &mut Value);

/// 20 个已知缺陷：每个样本必须命中指定规则。
pub(crate) fn defect_samples() -> Vec<(&'static str, Mutate, &'static str)> {
    vec![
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
            setup["reference_frames"][0]["boundaries"] = json!(["Wall"]);
            setup["reference_frames"][1]["zone"] = json!("fluid_stationary");
        }, "R2_REFERENCE_FRAME_CONFLICT"),
        ("density-zero", |_, setup| setup["physics"]["density_kg_m3"] = json!(0.0), "R3_MATERIAL_INVALID"),
        ("initial-k-zero", |_, setup| setup["solver"]["initial_k_m2_s2"] = json!(0.0), "R4_INITIAL_INVALID"),
        // S1：只有网格、没有 setup 属于缺陷，不得放进正常样本冒充“mesh-only 可用”。
        ("missing-setup", |_, setup| *setup = Value::Null, "R0_SETUP_MISSING"),
        ("mesh-empty", |mesh, _| mesh["cells"] = json!(0), "R5_MESH_EMPTY"),
        ("quality-zero", |mesh, _| mesh["min_sicn"] = json!(0.0), "R5_MESH_QUALITY"),
        ("yplus-high", |mesh, _| mesh["y_plus"] = json!({"max": 340.0}), "R5_YPLUS_HIGH"),
        ("zone-mismatch", |_, setup| setup["mesh"]["zone_cells"]["fluid_stationary"] = json!(111), "R5_ZONE_CELL_MISMATCH"),
        ("zone-count", |_, setup| {
            setup["mesh"]["zone_cells"] = json!({"fluid_stationary": 330000});
        }, "R5_ZONE_COUNT"),
        ("measurement-geometry", |_, setup| setup["measurement"]["diameter_m"] = json!(2.0), "R6_MEASUREMENT_GEOMETRY"),
        ("mass-imbalance", |_, setup| {
            setup["measurement"]["inlet_mass_flow_kg_s"] = json!(0.42);
            setup["measurement"]["outlet_mass_flow_kg_s"] = json!(0.17);
        }, "R6_MASS_IMBALANCE"),
        ("cores-zero", |_, setup| setup["solver"]["cores"] = json!(0), "R7_CORES_INVALID"),
        ("mrf-no-rotation", |_, setup| setup["physics"]["omega_rad_s"] = json!(0.0), "R7_MRF_NO_ROTATION"),
    ]
}

/// 10 个正常样本：不得产生 blocker/warning。
pub(crate) fn normal_samples() -> Vec<(&'static str, Option<Value>, Option<Value>, Option<usize>)> {
    let mut samples: Vec<(&'static str, Option<Value>, Option<Value>, Option<usize>)> = Vec::new();
    samples.push(("closed-room", Some(base_mesh()), Some(base_setup()), Some(4096)));

    let (mut mesh, mut setup) = (base_mesh(), base_setup());
    mesh["physical_groups"] = json!([
        {"dimension": 2, "name": "inlet"},
        {"dimension": 2, "name": "interface_inlet_stationary"},
        {"dimension": 2, "name": "interface_inlet_rotating"},
        {"dimension": 2, "name": "Wall"},
        {"dimension": 2, "name": "interface_outlet_stationary"},
        {"dimension": 2, "name": "interface_outlet_rotating"},
        {"dimension": 2, "name": "outlet"},
        {"dimension": 3, "name": "fluid_inlet"},
        {"dimension": 3, "name": "fluid_rotating"},
        {"dimension": 3, "name": "fluid_outlet"}
    ]);
    setup["boundaries"] = json!([
        "inlet", "interface_inlet_stationary", "interface_inlet_rotating",
        "Wall",
        "interface_outlet_stationary", "interface_outlet_rotating", "outlet"
    ]);
    setup["boundary_zones"] = json!({
        "fluid_inlet": ["inlet", "interface_inlet_stationary"],
        "fluid_rotating": ["interface_inlet_rotating", "interface_outlet_rotating", "Wall"],
        "fluid_outlet": ["interface_outlet_stationary", "outlet"]
    });
    setup["reference_frames"] = json!([
        {"zone": "fluid_rotating", "boundaries": ["Wall"], "frame": 1}
    ]);
    setup["interfaces"] = json!([]);
    setup["mesh"]["zone_cells"] = json!({"fluid_inlet": 100000, "fluid_rotating": 30000, "fluid_outlet": 200000});
    samples.push(("open-duct", Some(mesh), Some(setup), Some(4096)));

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
    setup["boundary_zones"] = json!({"fluid": ["Wall"]});
    setup["reference_frames"] = json!([]);
    setup["interfaces"] = json!([]);
    setup["exceptions"] = json!({});
    samples.push(("single-zone-static", Some(mesh), Some(setup), Some(1024)));

    for index in 0..3 {
        let mut setup = base_setup();
        setup["solver"]["cores"] = json!(8);
        setup["model"] = json!(format!("valid_variant_{index}"));
        samples.push(("valid-variant", Some(base_mesh()), Some(setup), Some(2048)));
    }
    let mut setup = base_setup();
    setup["solver"]["cores"] = json!(16);
    setup["model"] = json!("valid_variant_extra");
    samples.push(("valid-variant", Some(base_mesh()), Some(setup), Some(2048)));
    let mut setup = base_setup();
    setup["solver"]["cores"] = json!(2);
    setup["model"] = json!("valid_variant_static");
    samples.push(("valid-variant", Some(base_mesh()), Some(setup), Some(2048)));
    samples
}

/// 20 条历史失败日志；Bench 用它计算诊断 top-3 命中率。
pub(crate) fn diagnosis_samples() -> Vec<(&'static str, &'static str, crate::diagnosis::Category)> {
    use crate::diagnosis::Category::*;
    vec![
        ("input-missing", "ERROR: no such file or directory: case.case", InputPath),
        ("permission", "Permission denied while opening 03_project/fan.qfx", InputPath),
        ("cannot-open", "cannot open mesh.cgns for reading", InputPath),
        ("license", "License checkout failed: lmgrd not responding", License),
        ("license-feature", "feature not available in license server", License),
        ("mpi-init", "mpiexec: unable to init hydra, connect refused", Mpi),
        ("mpi-rank", "rank 3 connection refused on port 5000", Mpi),
        ("memory", "bad_alloc: out of memory while allocating field", Memory),
        ("disk", "No space left on device", Memory),
        ("timeout", "Solver timed out after 3600 s", Memory),
        ("negative-volume", "FATAL: negative volume detected in cell 9182", Mesh),
        ("mesh-degenerate", "non-positive volume in 3 elements", Mesh),
        ("boundary-target", "target boundary condition not found: outlet", Boundary),
        ("boundary-interface", "interface group is not paired: interface_inlet", Boundary),
        ("divergence", "residual increased, solution diverged", Divergence),
        ("nan", "NaN detected in continuity residual", Divergence),
        ("version-abi", "pyqflux AttributeError: version mismatch", SolverVersion),
        ("version-symbol", "symbol not found in qfxPyApi dll", SolverVersion),
        ("gui-host", "GUI host not connected: session lost", GuiHost),
        ("gui-window", "绑定失败：宿主窗口已关闭", GuiHost),
    ]
}
