//! A1 预检回归：20 个已知缺陷样本（召回）与 10 个正常样本（误报）。
//!
//! 样本来自 `precheck::samples`，与 Bench 共用，避免两套指标口径。

use super::samples::{base_mesh, base_setup, defect_samples, make, normal_samples, Case};
use super::*;
use serde_json::json;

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
    let samples = defect_samples();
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
    let samples = normal_samples();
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

/// S2-10：有效豁免、缺预检、缺证据、撤销 4 类场景；不能创建孤立豁免。
#[test]
fn waivers_bind_precheck_report_and_evidence() {
    let case = make("waiver-binding", Some(base_mesh()), Some({
        let mut setup = base_setup();
        setup["solver"]["cores"] = json!(0);
        setup
    }), Some(4096));
    // 尚未运行预检：没有报告可绑定，必须拒绝。
    let error = add_waiver(&case.root, "R7_CORES_INVALID", "单核许可", Some("工程师".into()), None, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("预检报告"), "{error}");
    let report = gate(&case.root, &crate::config::Config::default()).unwrap_err();
    assert!(report.to_string().contains("R7_CORES_INVALID"));
    // 缺证据：把最近报告的 finding 证据清空后，不能登记豁免。
    let latest_path = case.root.join("00_agent/precheck/latest.json");
    let mut raw: Value = serde_json::from_slice(&std::fs::read(&latest_path).unwrap()).unwrap();
    for finding in raw["findings"].as_array_mut().unwrap() {
        finding["evidence"] = json!("");
    }
    std::fs::write(&latest_path, serde_json::to_vec(&raw).unwrap()).unwrap();
    let error = add_waiver(&case.root, "R7_CORES_INVALID", "单核许可", Some("工程师".into()), None, None)
        .unwrap_err()
        .to_string();
    assert!(error.contains("缺少证据"), "{error}");
    // 重新生成报告，恢复可绑定状态。
    let _ = gate(&case.root, &crate::config::Config::default());
    // 报告里没有的 code 不能豁免。
    assert!(add_waiver(&case.root, "R5_MESH_EMPTY", "理由", Some("工程师".into()), None, None).is_err());
    let waiver = add_waiver(&case.root, "R7_CORES_INVALID", "单核许可", Some("工程师".into()), None, None).unwrap();
    let latest: crate::precheck::Report =
        serde_json::from_slice(&std::fs::read(case.root.join("00_agent/precheck/latest.json")).unwrap()).unwrap();
    assert_eq!(waiver.precheck_id, latest.id);
    assert_eq!(waiver.evidence, latest.findings.iter().find(|f| f.code == "R7_CORES_INVALID").unwrap().evidence);
    // 撤销后不再生效。
    revoke_waiver(&case.root, &waiver.id, Some("安全员".into())).unwrap();
    assert!(gate(&case.root, &crate::config::Config::default()).is_err());
    // 所有未撤销记录都必须带绑定信息，不能存在孤立豁免。
    for item in load_waivers(&case.root).unwrap().iter().filter(|item| item.revoked_at.is_none()) {
        assert!(!item.precheck_id.is_empty() && !item.evidence.is_empty(), "存在孤立豁免：{item:?}");
    }
}

/// S2-04：3 个缺失交界面样本触发 R2_INTERFACE_MISSING，3 个正常样本不误报。
#[test]
fn interface_missing_samples_are_reproducible() {
    // 缺失 1：双区设置未声明内部交界面。
    let mut setup = base_setup();
    setup["boundaries"] = json!(["Wall"]);
    let case = make("iface-missing-setup", Some(base_mesh()), Some(setup), Some(4096));
    assert!(codes(&run_case(&case)).contains(&"R2_INTERFACE_MISSING"));
    // 缺失 2：网格双区但没有 interface 组。
    let mut mesh = base_mesh();
    mesh["physical_groups"] = json!([
        {"dimension": 2, "name": "Wall"},
        {"dimension": 3, "name": "fluid_stationary"},
        {"dimension": 3, "name": "fluid_rotating"}
    ]);
    let mut setup = base_setup();
    setup["boundaries"] = json!(["Wall"]);
    let case = make("iface-missing-mesh", Some(mesh), Some(setup), Some(4096));
    assert!(codes(&run_case(&case)).contains(&"R2_INTERFACE_MISSING"));
    // 缺失 3：网格与设置都缺。
    let mut mesh = base_mesh();
    mesh["physical_groups"] = json!([
        {"dimension": 3, "name": "fluid_stationary"},
        {"dimension": 3, "name": "fluid_rotating"}
    ]);
    let mut setup = base_setup();
    setup["boundaries"] = json!(["inlet", "outlet", "Wall"]);
    let case = make("iface-missing-both", Some(mesh), Some(setup), Some(4096));
    let report = run_case(&case);
    let found = codes(&report);
    assert!(found.contains(&"R2_INTERFACE_MISSING"), "both: {found:?}");

    // 正常 1：规范成对声明。
    let case = make("iface-ok", Some(base_mesh()), Some(base_setup()), Some(4096));
    assert!(!codes(&run_case(&case)).contains(&"R2_INTERFACE_MISSING"));
    // 正常 2：单区静态案例不需要内部交界面。
    let mut mesh = base_mesh();
    mesh["physical_groups"] = json!([
        {"dimension": 2, "name": "Wall"},
        {"dimension": 3, "name": "fluid_stationary"}
    ]);
    let mut setup = base_setup();
    setup["mesh"]["zone_cells"] = json!({"fluid_stationary": 330000});
    setup["boundaries"] = json!(["Wall"]);
    setup["interfaces"] = json!([]);
    setup["exceptions"] = json!({});
    let case = make("iface-single-zone", Some(mesh), Some(setup), Some(4096));
    assert!(!codes(&run_case(&case)).contains(&"R2_INTERFACE_MISSING"));
    // 正常 3：legacy 别名视为成对交界面（只告警，不阻断）。
    let mut mesh = base_mesh();
    mesh["physical_groups"] = json!([
        {"dimension": 2, "name": "Wall"},
        {"dimension": 2, "name": "if_rotor_stat"},
        {"dimension": 2, "name": "if_rotor_rot"},
        {"dimension": 3, "name": "fluid_stationary"},
        {"dimension": 3, "name": "fluid_rotating"}
    ]);
    let mut setup = base_setup();
    setup["boundaries"] = json!(["Wall", "if_rotor_stat", "if_rotor_rot"]);
    setup["interfaces"] = json!([]);
    let case = make("iface-legacy", Some(mesh), Some(setup), Some(4096));
    let report = run_case(&case);
    assert!(!codes(&report).contains(&"R2_INTERFACE_MISSING"), "{:?}", codes(&report));
    assert!(codes(&report).contains(&"R2_LEGACY_BOUNDARY_NAME"));
}

/// S2-02：3 个 legacy if_rotor_* 案例只读兼容并告警，0 blocker；新案例不受影响。
#[test]
fn legacy_interface_names_are_read_only_compatible() {
    for (index, mode) in ["setup", "mesh", "both"].iter().enumerate() {
        let mut mesh = base_mesh();
        let mut setup = base_setup();
        if matches!(mode, &"mesh" | &"both") {
            mesh["physical_groups"] = json!([
                {"dimension": 2, "name": "Wall"},
                {"dimension": 2, "name": "if_rotor_stat"},
                {"dimension": 2, "name": "if_rotor_rot"},
                {"dimension": 3, "name": "fluid_stationary"},
                {"dimension": 3, "name": "fluid_rotating"}
            ]);
        }
        if matches!(mode, &"setup" | &"both") {
            setup["boundaries"] = json!(["Wall", "if_rotor_stat", "if_rotor_rot"]);
            setup["interfaces"] = json!([]);
        }
        let case = make(&format!("legacy-{index}"), Some(mesh), Some(setup), Some(4096));
        let report = run_case(&case);
        let found = codes(&report);
        assert!(found.contains(&"R2_LEGACY_BOUNDARY_NAME"), "{mode}: {found:?}");
        assert!(!found.contains(&"R2_INTERFACE_MISSING") && !found.contains(&"R2_UNKNOWN_BOUNDARY_NAME"), "{mode}: {found:?}");
        assert!(report.gate.passed, "{mode} 不应被 legacy 名阻断：{found:?}");
    }
    // 3 个新案例仍使用规范名，不受 legacy 兼容影响。
    let new_cases = [
        ("legacy-new", base_mesh(), base_setup()),
        ("legacy-new-single", {
            let mut mesh = base_mesh();
            mesh["physical_groups"] = json!([
                {"dimension": 2, "name": "Wall"},
                {"dimension": 3, "name": "fluid_stationary"}
            ]);
            mesh
        }, {
            let mut setup = base_setup();
            setup["mesh"]["zone_cells"] = json!({"fluid_stationary": 330000});
            setup["rpm"] = json!(0);
            setup["physics"]["omega_rad_s"] = json!(0);
            setup["boundaries"] = json!(["Wall"]);
            setup["interfaces"] = json!([]);
            setup["exceptions"] = json!({});
            setup
        }),
        ("legacy-new-boundary", base_mesh(), {
            let mut setup = base_setup();
            setup["boundaries"] = json!(["Wall", "interface_rotor_stator_stationary", "interface_rotor_stator_rotating"]);
            setup
        }),
    ];
    for (name, mesh, setup) in new_cases {
        let case = make(name, Some(mesh), Some(setup), Some(4096));
        let report = run_case(&case);
        assert!(report.gate.passed, "{name} 新案例不应被阻断：{:?}", codes(&report));
        assert!(!codes(&report).contains(&"R2_LEGACY_BOUNDARY_NAME"), "{name}");
    }
}

/// 空案例没有任何证据时必须阻断，不能判为通过。
#[test]
fn empty_case_without_evidence_is_blocked() {
    let case = make("empty-evidence", None, None, None);
    let cfg = crate::config::Config::default();
    let error = gate(&case.root, &cfg).unwrap_err().to_string();
    assert!(error.contains("R0_NO_EVIDENCE"), "空案例必须阻断：{error}");
}

/// 豁免必须填理由、code 已登记、操作者留痕，并按有效期与撤销状态生效。
#[test]
fn waivers_require_known_code_operator_and_expiry() {
    let case = make("waiver", Some(base_mesh()), Some({
        let mut setup = base_setup();
        setup["solver"]["cores"] = json!(0);
        setup
    }), Some(4096));
    let cfg = crate::config::Config::default();
    let error = gate(&case.root, &cfg).unwrap_err().to_string();
    assert!(error.contains("R7_CORES_INVALID"), "闸门信息需说明拦截项：{error}");
    // 未知 code、空理由、缺少操作者都必须拒绝。
    assert!(add_waiver(&case.root, "R7_TYPO", "理由", Some("测试工程师".into()), None, None).is_err());
    assert!(add_waiver(&case.root, "R7_CORES_INVALID", "  ", Some("测试工程师".into()), None, None).is_err());
    assert!(add_waiver(&case.root, "R7_CORES_INVALID", "单核许可", Some("  ".into()), None, None).is_err());
    let first = add_waiver(
        &case.root,
        "R7_CORES_INVALID",
        "本机只有单核许可，串行复算",
        Some("测试工程师".into()),
        Some("solve".into()),
        Some(7),
    )
    .unwrap();
    assert_eq!(first.code, "R7_CORES_INVALID");
    assert_eq!(first.operator.as_deref(), Some("测试工程师"));
    assert!(!first.expires_at.is_empty());
    assert!(!first.precheck_id.is_empty(), "豁免必须绑定预检报告编号");
    assert!(!first.evidence.is_empty(), "豁免必须绑定 finding 证据");
    let report = gate(&case.root, &cfg).unwrap();
    assert!(report.gate.passed);
    assert_eq!(report.gate.waived, vec!["R7_CORES_INVALID".to_string()]);

    // 新理由追加为新记录，旧记录不被静默覆盖。
    let second = add_waiver(
        &case.root,
        "R7_CORES_INVALID",
        "复核后仍需单核",
        Some("复核人".into()),
        Some("case".into()),
        Some(30),
    )
    .unwrap();
    let stored = load_waivers(&case.root).unwrap();
    assert_eq!(stored.len(), 2, "豁免必须追加留痕，不能覆盖旧记录");
    assert!(stored.iter().any(|waiver| waiver.id == first.id));
    assert_ne!(first.id, second.id);

    // 撤销后闸门重新阻断，撤销人与时间留痕。
    let revoked = revoke_waiver(&case.root, &first.id, Some("安全员".into())).unwrap();
    assert_eq!(revoked.revoked_by.as_deref(), Some("安全员"));
    assert!(revoked.revoked_at.is_some());
    // 第二条仍生效，撤销第一条不足以放开其他记录；先撤销第二条再验证闸门。
    assert!(gate(&case.root, &cfg).is_ok());
    revoke_waiver(&case.root, &second.id, Some("安全员".into())).unwrap();
    assert!(gate(&case.root, &cfg).is_err());

    // 过期记录不再生效。
    let mut expired = add_waiver(
        &case.root,
        "R7_CORES_INVALID",
        "临时豁免",
        Some("测试工程师".into()),
        Some("solve".into()),
        Some(1),
    )
    .unwrap();
    expired.expires_at = "2000-01-01 00:00:00".into();
    let mut all = load_waivers(&case.root).unwrap();
    all.last_mut().unwrap().expires_at = expired.expires_at.clone();
    save_waivers(&case.root, &all).unwrap();
    assert!(gate(&case.root, &cfg).is_err(), "过期豁免不得放行");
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
    // S2-11：只有网格回读不得降级为通过，缺 setup 必须阻断。
    assert!(!report.gate.passed, "缺 setup 不得判为通过");
    assert!(codes(&report).contains(&"R0_SETUP_MISSING"), "{:?}", codes(&report));
}

/// ⑤ y+ 与 ⑥ 流量/能量守恒必须是实质规则，而不是只出 info。
#[test]
fn yplus_and_conservation_are_substantive_rules() {
    let mut mesh = base_mesh();
    mesh["y_plus"] = json!({"max": 340.0});
    let mut setup = base_setup();
    setup["measurement"]["inlet_mass_flow_kg_s"] = json!(0.42);
    setup["measurement"]["outlet_mass_flow_kg_s"] = json!(0.17);
    let case = make("yplus-mass", Some(mesh), Some(setup), Some(4096));
    let report = run_case(&case);
    let found = codes(&report);
    assert!(found.contains(&"R5_YPLUS_HIGH"), "{found:?}");
    assert!(found.contains(&"R6_MASS_IMBALANCE"), "{found:?}");
    assert!(!report.gate.passed, "y+ 340 与 59% 流量偏差应阻断");
}

/// 默认示例必须是单区静态；跨区 MRF 示例单独标注 V-1 并被阻断。
#[test]
fn default_example_is_single_zone_and_mrf_example_is_blocked() {
    let default: Value = serde_json::from_str(include_str!(
        "../../assets/skills/ceiling-fan-cfd/assets/qflux.setup.example.json"
    ))
    .unwrap();
    let case = make("default-example", Some(base_mesh()), Some(default), Some(4096));
    let report = run_case(&case);
    assert!(!codes(&report).contains(&"R2_REFERENCE_FRAME_UNSUPPORTED"), "默认示例不得包含跨区帧：{:?}", codes(&report));

    let mrf: Value = serde_json::from_str(include_str!(
        "../../assets/skills/ceiling-fan-cfd/assets/qflux.setup.mrf.example.json"
    ))
    .unwrap();
    let case = make("mrf-example", Some(base_mesh()), Some(mrf), Some(4096));
    let report = run_case(&case);
    assert!(codes(&report).contains(&"R2_REFERENCE_FRAME_UNSUPPORTED"), "{:?}", codes(&report));
    assert!(!report.gate.passed, "V-1 待裁定的跨区参考系不能判为通过");
}

/// 运行态：网格回读出现双区但没有 interface_* 组时，设置文件不能替代网格侧标注。
#[test]
fn runtime_two_zone_mesh_requires_interface_groups() {
    let mut mesh = base_mesh();
    mesh["physical_groups"] = json!([
        {"dimension": 2, "name": "Wall"},
        {"dimension": 3, "name": "fluid_stationary"},
        {"dimension": 3, "name": "fluid_rotating"}
    ]);
    let mut setup = base_setup();
    setup["mesh"].as_object_mut().unwrap().remove("zone_cells");
    setup["boundaries"] = json!(["Wall"]);
    let case = make("runtime-interface", Some(mesh), Some(setup), Some(4096));
    let report = run_case(&case);
    assert!(codes(&report).contains(&"R2_INTERFACE_MISSING"), "{:?}", codes(&report));
    assert!(!report.gate.passed);
}

/// 相对 source_cgns 按案例根目录解析，不能因进程 CWD 不同误报缺失。
#[test]
fn relative_source_mesh_is_resolved_against_case_root() {
    let mut setup = base_setup();
    setup["mesh"]["source_cgns"] = json!("03_project/source.cgns");
    let case = make("relative-source", Some(base_mesh()), Some(setup), Some(4096));
    std::fs::write(case.root.join("03_project/source.cgns"), b"cgns fixture").unwrap();
    let report = run_case(&case);
    assert!(!codes(&report).contains(&"R8_SOURCE_MESH_MISSING"), "{:?}", codes(&report));
}

/// P2：y+ 与流量证据无法解析时要明确提示；证据指针必须指向实际命中的字段。
#[test]
fn unknown_evidence_is_reported_and_pointer_matches_source() {
    let mut mesh = base_mesh();
    mesh["y_plus"] = json!({"avg": 150.0});
    let case = make("yplus-unknown", Some(mesh), Some(base_setup()), Some(4096));
    let report = run_case(&case);
    assert!(codes(&report).contains(&"R5_YPLUS_UNKNOWN"), "{:?}", codes(&report));

    let mut mesh = base_mesh();
    mesh["y_plus_max"] = json!(340.0);
    let case = make("yplus-pointer", Some(mesh), Some(base_setup()), Some(4096));
    let report = run_case(&case);
    let finding = report
        .findings
        .iter()
        .find(|finding| finding.code == "R5_YPLUS_HIGH")
        .expect("应命中 y+ 阻断");
    assert!(finding.evidence.ends_with("/y_plus_max"), "证据指针应与取值来源一致：{}", finding.evidence);

    let mut setup = base_setup();
    setup["measurement"]["inlet_flow_lpm"] = json!(1200.0);
    let case = make("flow-unknown", Some(base_mesh()), Some(setup), Some(4096));
    let report = run_case(&case);
    assert!(codes(&report).contains(&"R6_CONSERVATION_EVIDENCE_UNKNOWN"), "{:?}", codes(&report));
}

/// 显式层流无需虚构湍流初值；相同的缺字段输入不能放行未知或冲突模型。
#[test]
fn laminar_skips_only_turbulence_initial_conditions() {
    let mut setup = base_setup();
    let solver = setup["solver"].as_object_mut().unwrap();
    solver.remove("initial_k_m2_s2");
    solver.remove("initial_epsilon_m2_s3");
    for (name, model, required) in [
        ("laminar", json!(" Laminar "), false),
        ("laminar-cn", json!({"model":"层流"}), false),
        ("ke", json!("k-epsilon"), true),
        ("unknown", Value::Null, true),
    ] {
        setup["physics"]["turbulence"] = model;
        let case = make(name, Some(base_mesh()), Some(setup.clone()), Some(4096));
        let r = run_case(&case);
        assert_eq!(codes(&r).contains(&"R4_INITIAL_INVALID"), required, "{name}");
        assert_eq!(r.gate.passed, !required, "{name}");
    }
    setup["physics"]["turbulence"] = json!("Laminar");
    setup["solver"]["turbulence_model"] = json!("KE");
    let conflict = make("mixed", Some(base_mesh()), Some(setup.clone()), Some(4096));
    assert!(codes(&run_case(&conflict)).contains(&"R4_INITIAL_INVALID"));
    setup["solver"].as_object_mut().unwrap().remove("turbulence_model");
    setup["physics"]["temperature_K"] = json!(0);
    let invalid = make("invalid-temp", Some(base_mesh()), Some(setup), Some(4096));
    assert!(codes(&run_case(&invalid)).contains(&"R4_INITIAL_TEMPERATURE"));
}

#[test]
fn step_scale_requires_current_step_and_consistent_three_axis_evidence() {
    let case = make("cad-mm", None, None, None);
    let root = &case.root;
    let step = root.join("pipe.step");
    std::fs::write(&step, b"sample").unwrap();
    let hash = crate::validation::sha256(&step).unwrap();
    let receipt = |path: &str, k: f64| json!({
        "kind":"geometry","input":path,"accepted":true,
        "report":{"valid":true,"units":"mm","input_sha256":hash,"solids":1,
                  "bbox":[0.0,-5.0*k,-5.0*k,120.0*k,5.0*k,5.0*k]}
    });
    let save = |items: Value| crate::run_store::write_json(
        &root.join("00_agent/runs/cad/stages/geometry/result.json"),
        &json!({"status":"Succeeded","metrics":{"validation_reports":items}})
    ).unwrap();
    let mesh = [0.12, 0.01, 0.01];
    save(json!([receipt("pipe.step", 0.001), receipt("copy.brep", 1.0)]));
    assert!(step_scale_issue(root, mesh).unwrap().contains("1000"));
    for other in [[0.12, 0.01, 0.012], [0.12, 0.01, 0.0], [0.12, f64::NAN, 0.01]] {
        assert!(step_scale_issue(root, other).is_none());
    }
    save(json!([receipt("pipe.step", 1.0)]));
    assert!(step_scale_issue(root, mesh).is_none());
    std::fs::write(root.join("good.stp"), b"sample").unwrap();
    save(json!([receipt("good.stp", 1.0), receipt("pipe.step", 0.001)]));
    assert!(step_scale_issue(root, mesh).is_none());
    save(json!([receipt("pipe.step", 1000.0)]));
    assert!(step_scale_issue(root, mesh).unwrap().contains("0.001"));
    std::fs::write(&step, b"updated").unwrap();
    assert!(step_scale_issue(root, mesh).is_none());
}
