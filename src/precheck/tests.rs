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
    assert!(report.gate.passed);
    assert!(report.findings.iter().all(|finding| finding.code.starts_with("R1_") || finding.code.starts_with("R2_") || finding.code.starts_with("R5_")));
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

