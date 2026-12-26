//! A3 证据报告回归：自包含离线、数值与来源一致、20 个案例全部生成。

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

#[allow(clippy::type_complexity)]
fn make(name: &str, cells: u64, sicn: f64, rpm: f64, with_precheck: bool) -> Case {
    let root = std::env::temp_dir().join(format!("qfa-report-{}-{name}", crate::run_store::unique_id()));
    std::fs::create_dir_all(root.join("03_project")).unwrap();
    std::fs::create_dir_all(root.join("00_agent/runs/run-1/stages/mesh")).unwrap();
    std::fs::write(root.join("03_project/fan.qfx"), b"qfx fixture for report").unwrap();
    let mut setup = json!({
        "naming_version": "v0.1.59", "model": "example_fan", "rpm": rpm,
        "mesh": {"zone_cells": {"fluid_stationary": cells / 2, "fluid_rotating": cells / 2}},
        "boundaries": ["Wall", "interface_rotor_stator_stationary", "interface_rotor_stator_rotating"],
        "physics": {"omega_rad_s": rpm * std::f64::consts::PI / 30.0, "energy": false, "gravity": false,
            "density_kg_m3": 1.184, "viscosity_Pa_s": 1.849e-05, "temperature_K": 298.15, "reference_pressure_Pa": 101325.0},
        "solver": {"cores": 4, "max_iterations": 3000, "save_interval": 100,
            "initial_k_m2_s2": 0.00375, "initial_epsilon_m2_s3": 0.00866430437576842},
        "exceptions": {"internal_interface": true},
        "reference_frames": [
            {"zone": "fluid_stationary", "boundaries": [], "frame": 0},
            {"zone": "fluid_rotating", "boundaries": ["Wall"], "frame": 1}
        ],
        "measurement": {"radius_m": 0.7, "diameter_m": 1.4, "center_m": [0.0, 0.0, 1.0]},
    });
    // 让网格哈希来自实际文件，保证预检可通过。
    setup["mesh"]["sha256"] = json!(crate::validation::sha256(&root.join("03_project/fan.qfx")).unwrap());
    std::fs::write(root.join("03_project/fan.setup.json"), serde_json::to_vec(&setup).unwrap()).unwrap();
    let mesh = json!({
        "kind": "mesh", "valid": true, "units": "m", "dimension": 3,
        "cells": cells, "nodes": cells / 5, "min_sicn": sicn,
        "bbox": [[-3.25, -3.25, 0.0], [3.25, 3.25, 4.0]],
        "physical_groups": [
            {"dimension": 2, "name": "Wall"},
            {"dimension": 2, "name": "interface_rotor_stator_stationary"},
            {"dimension": 2, "name": "interface_rotor_stator_rotating"}
        ],
        "gmsh_version": "4.13.1"
    });
    let outcome = json!({
        "status": "Succeeded", "stage": "mesh",
        "metrics": {"validation_reports": [{"input": "02_mesh/mesh.msh", "kind": "mesh", "accepted": true, "report": mesh}]},
        "artifacts": [], "message": "", "error": null, "workflow": null
    });
    std::fs::write(root.join("00_agent/runs/run-1/stages/mesh/result.json"), serde_json::to_vec(&outcome).unwrap()).unwrap();
    if with_precheck {
        let cfg = crate::config::Config::default();
        crate::precheck::run(&root, &cfg).unwrap();
    }
    Case { root }
}

/// 20 个案例 100% 生成，且报告中的关键数值与来源 JSON 一致。
#[test]
fn twenty_cases_generate_with_consistent_numbers() {
    let cfg = crate::config::Config::default();
    for index in 0..20 {
        let cells = 100_000 + index * 13_700;
        let sicn = 0.11 + index as f64 * 0.017;
        let rpm = 90.0 + index as f64 * 15.0;
        let case = make(&format!("case{index}"), cells, sicn, rpm, index % 2 == 0);
        let report = build(&case.root, &cfg).unwrap();
        assert!(report.path.is_file(), "案例 {index} 未生成报告");
        let snapshot: Value = serde_json::from_slice(&std::fs::read(report.path.with_extension("card.json")).unwrap()).unwrap();
        assert_eq!(snapshot["deterministic_hash"], report.card.deterministic_hash);
        for expected in [cells.to_string(), format!("{sicn:.6}"), format!("{rpm:.1}")] {
            assert!(report.html.contains(&expected), "案例 {index} 报告缺少数值 {expected}");
        }
        let sha = report.card.inputs["qfx"]["sha256"].as_str().unwrap();
        assert_eq!(sha.len(), 64);
        assert!(report.html.contains(sha), "报告缺少输入哈希");
        assert!(report.html.contains(&report.card.deterministic_hash));
        let _ = std::fs::remove_dir_all(&case.root);
    }
}

/// 报告离线自包含：不含外部脚本/样式/链接，也不引用 http(s)。
#[test]
fn report_is_offline_and_self_contained() {
    let cfg = crate::config::Config::default();
    let case = make("offline", 330_000, 0.42, 180.0, true);
    let report = build(&case.root, &cfg).unwrap();
    for banned in ["http://", "https://", "<script src", "<link rel=\"stylesheet\"", "@import"] {
        assert!(!report.html.contains(banned), "报告不应包含 {banned}");
    }
    assert!(report.html.contains("<style>"));
    assert!(report.html.contains("不构成网格无关性、实验精度或工程验收结论"));
    assert!(report.html.contains("预检通过"), "预检结论应进入报告");
    assert!(report.html.contains("Wall"));
}

/// 缺字段标注“未记录”，且不因缺证据编造数值。
#[test]
fn missing_evidence_is_marked_not_invented() {
    let root = std::env::temp_dir().join(format!("qfa-report-empty-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&root).unwrap();
    let cfg = crate::config::Config::default();
    let report = build(&root, &cfg).unwrap();
    assert!(report.html.contains("未记录"));
    assert!(!report.html.contains("预检通过"), "没有预检时不得声称通过");
    assert!(!report.html.contains("<polyline"), "没有残差时不得绘制曲线");
    assert!(report.card.missing.iter().any(|item| item.contains("未记录")));
    let _ = std::fs::remove_dir_all(root);
}

/// 只有残差数据时保留摘要，不能把数据序列重绘为图。
#[test]
fn residual_series_does_not_synthesize_chart() {
    let cfg = crate::config::Config::default();
    let case = make("residual", 210_000, 0.31, 120.0, false);
    let file = case.root.join("04_results/monitor-residual.dat");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    let mut text = String::from("# iter continuity x-momentum y-momentum z-momentum\n");
    for iter in 1..=50 {
        let value = 1.0e-2 * (0.9_f64).powi(iter);
        text.push_str(&format!("{iter} {value:.6e} {value:.6e} {value:.6e} {value:.6e}\n"));
    }
    std::fs::write(&file, text).unwrap();
    let report = build(&case.root, &cfg).unwrap();
    assert!(!report.html.contains("<polyline") && !report.html.contains("<svg"));
    assert!(report.html.contains("残差曲线缺图"));
    assert!(report.html.contains("迭代 1 → 50"));
    assert_eq!(report.data["residuals"].as_array().unwrap().len(), 50);
}

/// 存量 PNG 只在单测中当作二进制夹具；验证原样嵌入、窗口类型和来源绑定。
#[test]
fn only_intact_window_exports_from_the_current_run_are_embedded() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use crate::validation::sha256;
    use std::fs;
    let case = make("native", 1000, 0.25, 50.0, false);
    let root = &case.root;
    let project = root.join("03_project");
    let qfx = project.join("fan.qfx");
    let dat = project.join("fan-00002.dat");
    let run = project.join("fan_data");
    let jobs = root.join("00_agent/gui_operations");
    let dest = root.join("04_results/slices/post1");
    for dir in [run.join("tmp"), run.join("monitor"), jobs.clone(), dest.clone()] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::write(run.join("tmp/fan.memory"), b"memory").unwrap();
    fs::write(&dat, b"field").unwrap();
    fs::write(run.join("solver.log"), "Save data to: fan-00002.dat\nsolver finished, code = 0\n").unwrap();
    let png = include_bytes!("../../assets/QFlux.png");
    let file = dest.join("speed.png");
    let chart = dest.join("residual.png");
    fs::write(&file, png).unwrap();
    fs::write(&chart, png).unwrap();
    let width = u32::from_be_bytes(png[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(png[20..24].try_into().unwrap());
    let hash = sha256(&file).unwrap();
    let mut batch = json!({
        "source":"qflux_ui_v1", "axis":"z", "position_m":0.0,
        "qfx":qfx, "dat":dat, "qfx_sha256":sha256(&qfx).unwrap(), "dat_sha256":sha256(&dat).unwrap(),
        "images":[{"source":"ICmdExportPostImage","field":"U.mag","window":0,
                   "path":file, "sha256":hash, "width":width, "height":height}],
        "chart":{"source":"ICmdExportChartWindowImage", "window":"Residual",
                 "path":chart, "sha256":hash,"width":width,"height":height}
    });
    let publish = |b: &Value| {
        let rec = json!({"state":"done","action":"export_slice","id":"post1","host":"gui-1",
                         "token":"001","output":b.to_string()});
        fs::write(jobs.join("op-post1.json"), rec.to_string()).unwrap();
    };
    let page = || native::Images::read(root).html();
    assert!(!page().contains("<img"), "无回执时不能按文件名猜图");
    publish(&batch);
    let report = build(root, &crate::config::Config::default()).unwrap();
    assert_eq!(report.html.matches(&STANDARD.encode(png)).count(), 2);
    assert!(native::check_export(root,"post1",&batch.to_string()).is_ok());
    assert!(!report.html.contains("<svg"));
    assert!(native::blank_chart_slice(root).is_none());
    fs::write(&chart,b"invalid").unwrap();
    let retry = native::blank_chart_slice(root).unwrap();
    assert_eq!(retry, json!({"axis":"z","position_m":0.0,"field":"speed"}));
    let mut workflow = crate::workflow::Workflow::default();
    workflow.case_dir = root.to_string_lossy().into_owned();
    workflow.solve_done = true;
    workflow.post_done = true;
    let hint = crate::handoff::verified(&workflow).unwrap();
    assert!(hint.contains("export_slice") && !hint.contains("post1"));
    fs::write(&chart, png).unwrap();
    batch["chart"]["window"] = json!("mass_inlet");
    publish(&batch);
    assert_eq!(page().matches("<img").count(), 1);
    batch["images"][0]["path"] = json!(chart);
    publish(&batch);
    assert!(!page().contains("<img"), "同摘要的其他文件也不能替代指定路径");
    batch["images"][0]["path"] = json!(file);
    batch["chart"]["window"] = json!("Residual");
    batch["source"] = Value::Null;
    publish(&batch);
    assert!(!page().contains("<img"), "旧版回执没有窗口来源");
    batch["source"] = json!("qflux_ui_v1");
    publish(&batch);
    fs::write(&file, b"changed").unwrap();
    assert!(native::check_export(root,"post1",&batch.to_string()).is_err());
    assert_eq!(page().matches("<img").count(), 1);
    fs::write(dat, b"new field").unwrap();
    assert!(!page().contains("<img"), "末场变更后整组图片失效");
}

/// 报告从同一工况、同一迭代的实际列读数；错步、过期回读或设置被替换时不出数字。
#[test]
fn native_monitor_table_rejects_mixed_evidence() {
    use crate::validation::sha256;
    use std::fs;
    let case = make("native-monitor", 1000, 0.25, 50.0, false);
    let root = &case.root;
    let project = root.join("03_project");
    let qfx = project.join("fan.qfx");
    let dat = project.join("fan-00002.dat");
    let paths = project.join("fan_data");
    let monitor = paths.join("monitor");
    let check = project.join("00_agent/validation/check");
    let stamps = root.join("00_agent/checks");
    for dir in [paths.join("tmp"), monitor.clone(), check.clone(), stamps.clone()] {
        fs::create_dir_all(dir).unwrap();
    }
    let settings = project.join("fan.setup.json");
    let setup = json!({
        "files":{"QFlux":"03_project/fan.qfx"}, "model":"steady_laminar",
        "mesh":{"sha256":"test-mesh"}, "solver":{"residual_limit":1e-5},
        "roles":{"inlet":"inlet","outlet":"outlet"},
        "boundary_monitors":{
            "mass_inlet":{"boundary":"inlet","variable":"rho","method":6},
            "mass_outlet":{"boundary":"outlet","variable":"rho","method":6},
            "pressure_inlet":{"boundary":"inlet","variable":"p","method":0},
            "pressure_outlet":{"boundary":"outlet","variable":"p","method":0}
        }
    });
    fs::write(&settings,setup.to_string()).unwrap();
    fs::write(stamps.join("accepted-project.json"),json!({"mesh":"test-mesh","setup":sha256(&settings).unwrap()}).to_string()).unwrap();
    fs::write(paths.join("tmp/fan.memory"),b"memory").unwrap();
    fs::write(&dat,b"field").unwrap();
    fs::write(paths.join("solver.log"),"Save data to: fan-00002.dat\nsolver finished, code = 0\n").unwrap();
    fs::write(check.join("check.result.json"),json!({"kind":"field","valid":true,
        "input_sha256":sha256(&dat).unwrap(),"qfx_sha256":sha256(&qfx).unwrap()}).to_string()).unwrap();
    fs::write(monitor.join("zone-Residual.dat"),"#iter continuity U.x U.y U.z\n2 1e-6 2e-6 3e-6 4e-6\n").unwrap();
    for (file,col,value) in [("mass_inlet","massFlowRate","-10"),("mass_outlet","massFlowRate","9.8"),
                              ("pressure_inlet","p","7"),("pressure_outlet","p","2")] {
        fs::write(monitor.join(format!("zone-{file}.dat")),format!("#iter {col}\n2 {value}\n")).unwrap();
    }
    let read = || crate::tools::solver::monitors::for_report(root,&setup);
    let values = read().unwrap();
    assert_eq!(values["pressure_drop"], 5.0);
    assert!((values["imbalance_pct"].as_f64().unwrap()-2.0).abs() < 1e-10);
    let body = monitor_rows(&json!({"setup":setup,"monitors":values}),&[]);
    assert!(body.contains("四项末步残差均达到") && body.contains("静压差") && body.contains("相对质量不平衡"));
    let outlet = monitor.join("zone-pressure_outlet.dat");
    fs::write(&outlet, "#iter p\n3 8\n").unwrap();
    assert!(read().is_none());
    fs::write(&outlet, "#iter p\n2 2\n").unwrap();
    fs::write(&dat,b"changed").unwrap();
    assert!(read().is_none());
    fs::write(&dat,b"field").unwrap();
    fs::write(&settings,b"{}").unwrap();
    assert!(read().is_none());
}

/// 历史案例没有阶段解释器时，HTML 必须逐项列出和独立卡片相同的缺项。
#[test]
fn review71_html_reports_stage_gaps_from_card() {
    let case = make("stage-gaps", 1000, 0.43, 150.0, false);
    let report = build(&case.root, &crate::config::Config::default()).unwrap();
    let raw = std::fs::read(report.path.with_extension("card.json")).unwrap();
    let saved: Card = serde_json::from_slice(&raw).unwrap();
    assert_eq!(saved.missing, report.card.missing);
    assert!(!report.html.contains("所有必填字段均有记录"));
    for (key, label) in [
        ("geometry", "几何"), ("mesh", "网格"), ("export", "CGNS 导出"), ("field", "末场回读"),
    ] {
        assert!(saved.environment["python_stages"][key].is_null());
        for field in ["版本", "路径"] {
            let item = saved.missing.iter().find(|item| {
                item.contains(label) && item.contains("Python") && item.contains(field)
            }).unwrap_or_else(|| panic!("缺少 {label} Python {field}"));
            assert!(report.html.contains(&format!("<li>{}</li>", escape(item))));
        }
    }
}
