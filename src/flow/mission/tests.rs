use super::intent::Intent;
use super::*;
const DEMAND: &str = "计算稳态空气内流沿 +X 入口 0.08 m/s，出口 0 Pa，限 24 步，报告压降和质量平衡";
fn task() -> Intent {
    serde_json::from_value(json!({"domain":"internal","direction":"+x","steps":24,"speed":0.08,"focus":"balance","tasks":["geometry","mesh","setup","precheck","solve","reopen","balance","pressure_drop","report"]})).unwrap()
}
fn facts() -> Value {
    json!({"axes":["x"],"shells":1})
}
#[test]
fn blocks_sensitive_demand_before_model_or_files() {
    for text in [
        r"D:\a\a.step",
        "计划 secret/token",
        "sk-test123",
        "a@b.com",
        "DEEPSEEK_API_KEY=abc",
        "Bearer xxxxx",
        "用户密码",
        "a\nb",
    ] {
        assert!(intent::clean(text).is_err(), "{text}");
    }
    intent::clean(DEMAND).unwrap();
}
#[test]
fn model_output_cannot_add_tools_or_skip_gate() {
    let mut j = serde_json::to_value(task()).unwrap();
    j["shell"] = json!("run.exe");
    assert!(serde_json::from_value::<Intent>(j).is_err());
    let mut t = task();
    t.validate(DEMAND, "step", &facts()).unwrap();
    t.tasks.swap(3, 4);
    assert!(t.validate(DEMAND, "step", &facts()).is_err());
    t.tasks = Vec::new();
    assert!(t.validate(DEMAND, "step", &facts()).is_err());
}
#[test]
fn intent_cannot_invent_change_or_reverse_parameters() {
    for other in [
        "24 步",
        "25 步",
        "3.5 m/s",
        "0.08 m/s",
        "+Y",
        "-X",
        "质量守恒",
    ] {
        let input = match other {
            "25 步" => DEMAND.replace("24 步", other),
            "质量守恒" => DEMAND.replace("0 Pa", "30 Pa"),
            _ => format!("{DEMAND} {other}"),
        };
        assert!(
            task().validate(&input, "step", &facts()).is_err(),
            "{other}"
        );
    }
    assert!(task()
        .validate(&DEMAND.replace("+X", "-X"), "step", &facts())
        .is_err());
    assert!(task()
        .validate(DEMAND, "step", &json!({"axes":["y"],"shells":1}))
        .is_err());
}
#[test]
fn constraints_cannot_be_silently_downgraded() {
    for label in [
        "只规划",
        "仅检查",
        "瞬态",
        "传热",
        "湍流",
        "液体",
        "多区",
        "超算",
        "输出速度范围",
    ] {
        assert!(task()
            .validate(&format!("{DEMAND}，{label}"), "step", &facts())
            .is_err());
    }
    let mut t = task();
    t.tasks[6] = "pressure_drop".into();
    assert!(t.validate(DEMAND, "step", &facts()).is_err());
}
#[test]
fn external_needs_envelope_and_explicit_ground() {
    let mut t = task();
    t.domain = "external".into();
    let f = json!({"axes":["x","y","z"],"ports":{"-x":1,"+x":2,"-y":3,"+y":4,"-z":5,"+z":6},"shells":2});
    let request = format!("{DEMAND}，地面壁，侧顶对称");
    assert!(t.validate(&request, "step", &f).is_ok());
    assert!(t.validate(DEMAND, "step", &f).is_err());
    assert!(t.validate(&request, "step", &facts()).is_err());
}
#[test]
fn native_reuse_does_not_change_existing_physics_or_steps() {
    let native:Intent=serde_json::from_value(json!({"domain":"native","direction":"keep","steps":0,"speed":0,"focus":"field_range","tasks":["native_setup","precheck","solve","reopen","field_range","report"]})).unwrap();
    for kind in ["sim", "qfx"] {
        native
            .validate("沿用原工程求解并回读场范围", kind, &Value::Null)
            .unwrap();
        assert!(native.validate(DEMAND, kind, &Value::Null).is_err());
    }
}
#[test]
fn experience_must_be_applicable_and_within_new_budget() {
    assert!(intent::allowed("narrow_gap", "local_refine", false));
    assert!(!intent::allowed("volume_mismatch", "local_refine", true));
    assert!(!intent::allowed("narrow_gap", "global_refine", false));
    assert!(!intent::allowed("narrow_gap", "resubmit", true));
    assert!(!within_budget(
        &json!({"volume_mm3":751750,"clearance_mm":3})
    ));
    assert!(within_budget(&json!({"volume_mm3":20232,"clearance_mm":3})));
}
#[test]
fn measured_feature_not_requested_h_controls_acceptance() {
    let f = json!({"gap_risk":true,"clearance_mm":3});
    let r = json!({"issue":"narrow_gap","action":"local_refine"});
    let mut m = json!({"units":"m","cells":500,"volume_relative_error":0.01,"min_sicn":0.2,"recipe":"local_refine","local_mm":1.0,"feature_median_edge_mm":2.});
    assert!(check_mesh(&f, &m, &r).is_err());
    m["feature_median_edge_mm"] = json!(1.1);
    check_mesh(&f, &m, &r).unwrap();
    m["volume_relative_error"] = json!(0.026);
    assert!(check_mesh(&f, &m, &r).is_err());
}
#[test]
fn native_domain_or_speed_drift_rejected_before_launch() {
    let p = json!({"intent":task(),"mesh":{"nodes":108,"cells":23,"faces":{"Wall":90,"inlet":7,"outlet":9}}});
    let mut setup = json!({"model":"steady_laminar","mesh":{"cells":23},"native_roles":{"inlet":["inlet"],"outlet":["outlet"],"Wall":["Wall"]},"native_symmetry":[],"native_zone":{"nodes":108,"faces":p["mesh"]["faces"]},"solver":{"max_iterations":24},"physics":{"inlet_velocity":0.08,"density_kg_m3":1.2,"viscosity_Pa_s":0.000018,"outlet_gauge_pressure_Pa":0.}});
    match_setup(&p, &setup).unwrap();
    setup["physics"]["inlet_velocity"] = json!(1.0);
    assert!(match_setup(&p, &setup).is_err());
    setup["physics"]["inlet_velocity"] = json!(0.08);
    setup["native_zone"]["faces"]["Wall"] = json!(91);
    assert!(match_setup(&p, &setup).is_err());
}
#[test]
fn malformed_tail_is_not_previous_valid_sample() {
    let d = crate::flow::tests::empty();
    fs::write(d.join("air-Residual.dat"), "#iter p\n3 0.1\n").unwrap();
    let path = d.join("air-mass_inlet.dat");
    fs::write(&path, "#iter massFlowRate\n3 -1.2\n4 NaN\n").unwrap();
    assert!(crate::solver_job::final_tables(&d).is_err());
    fs::write(&path, "#iter massFlowRate\n3 -1.2\n").unwrap();
    assert_eq!(
        crate::solver_job::final_tables(&d).unwrap()[0]["iteration"],
        3
    );
}
#[test]
fn fake_memory_and_fake_authorization_cannot_sign_a_run() {
    let d = crate::flow::tests::empty();
    let sub = d.join("old");
    fs::create_dir(&sub).unwrap();
    publish(
        &sub.join("lesson.json"),
        &json!({"schema":SCHEMA,"issue":"narrow_gap","action":"local_refine","from_input":"other"}),
    )
    .unwrap();
    assert!(evidence::recall(&d.join("new"), "narrow_gap", "new", true).is_none());
    publish(&sub.join(EXECUTE), &json!({"plan_sha256":"invalid"})).unwrap();
    assert!(verify(&sub, true).is_err());
    assert!(!sub.join("summary.json").exists());
    assert!(publish(&sub.join(EXECUTE), &json!({})).is_err());
}

#[test]
fn blocked_planning_root_is_never_a_fresh_candidate() {
    let d = crate::flow::tests::empty();
    fs::write(d.join("source.qfx"), b"private").unwrap();
    publish(
        &d.join("stopped.json"),
        &json!({"schema":SCHEMA,"stage":"geometry"}),
    )
    .unwrap();
    publish(
        &d.join("geometry-issue.json"),
        &json!({"issue":"single_fluid_only"}),
    )
    .unwrap();
    let v = inspect(&d);
    assert_eq!(v["action"], "select_multiregion_workflow");
    assert_eq!(v["workflow_state"], "blocked");
    assert!(v["input"].is_null());
    assert_eq!(v["auto_resubmit"], false);
}
#[test]
fn model_must_not_execute_a_replaced_geometry_adapter() {
    let d = crate::flow::tests::empty();
    fs::write(d.join("geometry.py"), b"# not the embedded reader").unwrap();
    assert!(run_geometry(&d, "survey", "").is_err());
    assert!(!d.join("survey.json").exists());
}
