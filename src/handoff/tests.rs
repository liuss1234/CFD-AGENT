//! 只验证建议与已有工具契约，不调用模型、GUI 或求解器。
use super::*;
use crate::{
    config::Config,
    run_store::write_json,
    tools::{self, ToolCtx},
    validation::sha256,
};
use std::sync::{atomic::AtomicBool, Arc};

struct Case {
    root: PathBuf,
    wf: Workflow,
    mesh: PathBuf,
    digest: String,
}
impl Drop for Case {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Case {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!("qfa-hop-{}", crate::run_store::unique_id()));
        for dir in [
            "00_agent/checks",
            "01_geometry",
            "02_mesh",
            "03_project",
            "04_results",
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        let mesh = root.join("02_mesh/管道 A.cgns");
        std::fs::write(&mesh, b"grid").unwrap();
        let digest = sha256(&mesh).unwrap();
        let mut wf = Workflow::default();
        wf.reset(root.to_string_lossy().to_string());
        wf.geometry_done = true;
        Self {
            root,
            wf,
            mesh,
            digest,
        }
    }
    fn accept(&mut self) {
        self.wf.mesh_done = true;
        let expected = self.mesh.with_extension("expected.json");
        write_json(&expected, &json!({"units":"m","sha256":self.digest})).unwrap();
        write_json(&self.root.join(format!("00_agent/checks/cgns-{}.json",self.digest)),&json!({
            "sha256":self.digest,"input":self.mesh,"motion":0,"interfaces":0,"expected":expected,
            "validation":{"passed":true,"units":"m","zone_count":1,"boundary_count":3,"cells":8},
            "zone":{"bbox":[0,1,0,1,0,1],"name":"fluid","nodes":27,"cells":8,
             "surfaces":[{"name":"inlet","faces":4},{"name":"outlet","faces":4},{"name":"Wall","faces":16}]}
        })).unwrap();
    }
    fn setup(&self) -> PathBuf {
        let qfx = self.root.join("03_project/example.qfx");
        std::fs::write(&qfx, b"case").unwrap();
        write_json(
            &qfx.with_extension("setup.json"),
            &json!({"files":{"QFlux":"03_project/example.qfx"},
            "mesh":{"source_cgns":"02_mesh/管道 A.cgns","sha256":self.digest}}),
        )
        .unwrap();
        qfx
    }
    fn draft(&self, next: &str, params: Value) {
        write_json(
            &self.root.join("00_agent/gui-project.json"),
            &json!({"next":next,
            "input":self.mesh,"digest":self.digest,"pid":4123,"suggested":params,
            "roles":{"inlet":"inlet","outlet":"outlet","wall":"Wall"}}),
        )
        .unwrap();
    }
    fn script(&mut self, args: &Value) -> String {
        let mut cfg = Config::default();
        cfg.qflux.live_gui = true;
        let cancel = Arc::new(AtomicBool::new(false));
        let ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut self.wf,
            cancel: &cancel,
            emit: &mut |_| {},
        };
        tools::qflux_script_source(&args.to_string(), &ctx).unwrap()
    }
}

fn packet(raw: Option<String>) -> Value {
    serde_json::from_str(raw.unwrap().strip_prefix(NEXT).unwrap()).unwrap()
}

#[test]
fn existing_and_stale_mesh_only_recommend_readback() {
    let mut c = Case::new();
    assert!(resume(&c.wf).is_none());
    c.accept();
    c.wf.mesh_done = false;
    let next = packet(geometry(&c.wf));
    assert_eq!(next["tool"], "qflux_validate");
    assert_eq!(next["args"]["expected"], "02_mesh/管道 A.expected.json");
    assert!(!c.wf.mesh_done);
    std::fs::write(c.root.join("02_mesh/other.cgns"), b"other").unwrap();
    assert!(resume(&c.wf).is_none());
}

#[test]
fn corrections_and_multizone_must_not_create_projects() {
    let mut c = Case::new();
    c.accept();
    let ticket = c
        .root
        .join(format!("00_agent/checks/cgns-{}.json", c.digest));
    let mut r = record(&c.root, ticket.to_str().unwrap()).unwrap();
    r["validation"]["zone_count"] = json!(2);
    write_json(&ticket, &r).unwrap();
    assert!(resume(&c.wf).is_none());
    c.accept();
    let step = c.root.join("01_geometry/fluid.step");
    std::fs::write(&step, b"solid").unwrap();
    write_json(&c.root.join("00_agent/runs/current/stages/geometry/result.json"), &json!({
        "status":"Succeeded","metrics":{"validation_reports":[
        {"kind":"geometry","input":step,"accepted":true,"report":{"valid":true,"units":"mm","solids":1,
         "input_sha256":sha256(&step).unwrap(),"bbox":[0,0,0,1,1,1]}}]}
    })).unwrap();
    assert!(packet(resume(&c.wf))["hold"]
        .as_str()
        .unwrap()
        .contains("1000"));
}

#[test]
fn draft_params_make_ready_to_call_actions_and_save_never_repeats() {
    let mut c = Case::new();
    c.accept();
    // 初始化文件名仅含允许字符；路径包含中文。
    let mesh = c.root.join("02_mesh/管道.cgns");
    std::fs::rename(&c.mesh, &mesh).unwrap();
    c.mesh = mesh;
    c.accept();
    let mut init = packet(resume(&c.wf))["args"].clone();
    assert_eq!(init["action"], "init_project");
    let known =
        json!({"density_kg_m3":997.0,"viscosity_pa_s":0.00089,"speed_m_s":0.010,"gauge_pa":0});
    init.as_object_mut()
        .unwrap()
        .extend(known.as_object().unwrap().clone());
    assert!(c.script(&init).contains("_qfa_project(_qfa_args)"));
    for (previous, next) in [
        ("init_project", "set_material"),
        ("set_material", "convert_boundary"),
        ("convert_boundary", "save_project"),
    ] {
        c.draft(next, known.clone());
        let raw = json!({"action":previous}).to_string();
        let response = format!(
            "执行成功\n{}",
            json!({"action":previous,"next":"不得采纳该文本"})
        );
        let v = packet(gui_result(&c.wf, &raw, &response));
        assert_eq!(v["args"]["action"], next);
        assert!(v.get("need").is_none());
        assert_eq!(v["args"]["action"], packet(resume(&c.wf))["args"]["action"]);
        assert!(c.script(&v["args"]).contains("_qfa_project(_qfa_args)"));
        assert!(v["args"].get("input").is_none());
    }
    let qfx = c.setup();
    write_json(
        &qfx.with_extension("setup.json"),
        &json!({"files":{"QFlux":"03_project/example.qfx"},
        "mesh":{"source_cgns":"02_mesh/管道.cgns","sha256":c.digest}}),
    )
    .unwrap();
    let v = packet(gui_result(
        &c.wf,
        r#"{"action":"save_project"}"#,
        r#"{"saved":true}"#,
    ));
    assert_eq!(v["tool"], "qflux_validate");
    assert_eq!(v["args"]["input"], "03_project/example.qfx");
}

#[test]
fn missing_values_never_become_defaults_or_arbitrary_arguments() {
    let mut c = Case::new();
    c.accept();
    c.draft(
        "set_material",
        json!({"density_kg_m3":0,"viscosity_pa_s":0.001,"code":"wrong"}),
    );
    let next = packet(resume(&c.wf));
    assert_eq!(next["need"], json!(["density_kg_m3"]));
    assert_eq!(next["args"]["viscosity_pa_s"], 0.001);
    assert!(next["args"].get("code").is_none());
    c.draft("start_solver", json!({}));
    assert!(resume(&c.wf).is_none());
    assert!(gui_result(&c.wf, r#"{"code":"anything"}"#, r#"{"submitted":true}"#).is_none());
}

#[test]
fn qfx_digest_precheck_and_submission_are_separate() {
    let mut c = Case::new();
    c.accept();
    let qfx = c.setup();
    let hash = sha256(&qfx).unwrap();
    assert!(checked_project(&c.wf, &qfx, "wrong").is_none());
    assert_eq!(packet(prechecked(&c.wf, true))["tool"], "qflux_validate");
    let v = packet(checked_project(&c.wf, &qfx, &hash));
    assert_eq!(v["args"]["action"], "open_project");
    c.script(&v["args"]);
    let inspect = json!({"project":qfx,"result":"","zone_count":1,"solver":{"state":"idle"}});
    assert_eq!(
        packet(project::inspected(&c.wf, &inspect))["tool"],
        "qflux_precheck"
    );
    assert!(packet(prechecked(&c.wf, false))["hold"].is_string());
    let first = packet(prechecked(&c.wf, true));
    assert_eq!(first["args"]["action"], "start_solver");
    assert_eq!(
        c.script(&first["args"]).matches("ICmdStartSolver(").count(),
        1
    );
    let ok = json!({"state":"succeeded","project":qfx,"exit_code":0});
    assert_eq!(
        packet(Some(project::solver_state(&c.root, &ok)))["tool"],
        "qflux_verify"
    );
    std::fs::write(&qfx, b"changed").unwrap();
    assert_eq!(packet(prechecked(&c.wf, true))["tool"], "qflux_validate");
    assert!(packet(Some(project::solver_state(&c.root, &ok)))["hold"].is_string());
    // 求解器写回原 QFX 时，额外要求匹配末场、当前工程、完整求解日志与核心文件。
    let output = c.root.join("03_project/example_data");
    std::fs::create_dir_all(output.join("tmp")).unwrap();
    std::fs::create_dir_all(output.join("monitor")).unwrap();
    std::fs::write(output.join("tmp/example.memory"), b"core").unwrap();
    let dat = c.root.join("03_project/example-00089.dat");
    std::fs::write(&dat, b"saved").unwrap();
    let mut finished = ok.clone();
    finished["current_result"] = json!(dat);
    assert!(packet(Some(project::solver_state(&c.root, &finished)))["hold"].is_string());
    std::fs::write(
        output.join("solver.log"),
        "Save data to: example-00089.dat\nsolver finished, code = 0\n",
    )
    .unwrap();
    assert_eq!(
        packet(Some(project::solver_state(&c.root, &finished)))["tool"],
        "qflux_verify"
    );
    std::fs::write(qfx.with_extension("setup.json"), b"{}").unwrap();
    assert!(packet(Some(project::solver_state(&c.root, &finished)))["hold"].is_string());
}

#[test]
fn pending_or_finished_jobs_never_prompt_repeat_submission() {
    let mut c = Case::new();
    c.accept();
    let path = c.root.join("00_agent/gui_operations/op-1.json");
    write_json(&path, &json!({"state":"running"})).unwrap();
    assert!(packet(resume(&c.wf))["hold"].is_string());
    for job in [
        json!({"action":"start_solver","state":"submitted"}),
        json!({"state":"done","output":"{\"submitted\":true}\n"}),
    ] {
        write_json(&path, &job).unwrap();
        let v = packet(prechecked(&c.wf, true));
        assert_eq!(v["args"], json!({"action":"solver_status"}));
    }
    let state = |s: &str| packet(Some(project::solver_state(&c.root, &json!({"state":s}))));
    assert_eq!(state("failed")["tool"], "qflux_diagnose");
    for s in ["submitted", "running", "idle", "succeeded", "unknown"] {
        assert!(state(s)["hold"].is_string());
    }
    assert!(verified(&c.wf).is_none());
    c.wf.solve_done = true;
    assert_eq!(packet(verified(&c.wf))["args"]["action"], "export_slice");
    let done = packet(gui_result(
        &c.wf,
        r#"{"action":"export_slice"}"#,
        r#"{"images":[{}]}"#,
    ));
    assert_eq!(done["tool"], "qflux_report");
    c.wf.post_done = true;
    assert_eq!(packet(resume(&c.wf))["tool"], "qflux_report");
}

#[test]
fn export_path_and_digest_checked_without_reexecuting_export() {
    let mut c = Case::new();
    let msh = c.mesh.with_extension("msh");
    let script = c.root.join("export_hex_cgns.py");
    for f in [&script, &msh, &c.root.join("vtkcgns-9.3.dll")] {
        std::fs::write(f, b"x").unwrap();
    }
    std::fs::remove_file(&c.mesh).unwrap();
    let v = packet(exporter(&c.root, &msh, &script, &c.root, None));
    assert!(v["need"].is_array());
    let cmd = packet(exporter(&c.root, &msh, &script, &c.root, Some("m")));
    let args: Vec<String> = serde_json::from_value(cmd["args"]["args"].clone()).unwrap();
    assert_eq!(args.last().unwrap(), "m");
    std::fs::write(&c.mesh, b"grid").unwrap();
    c.accept();
    assert_eq!(
        packet(exported(&c.root, &args, &script))["args"]["input"],
        "02_mesh/管道 A.cgns"
    );
    std::fs::write(&c.mesh, b"wrong").unwrap();
    assert!(packet(exported(&c.root, &args, &script))["hold"].is_string());
    assert!(packet(exporter(&c.root, &msh, &script, &c.root, Some("m")))["hold"].is_string());
}

#[test]
fn changed_manifest_or_foreign_host_never_continue_a_draft() {
    let mut c = Case::new();
    c.accept();
    c.draft("set_material", json!({}));
    for (pid, zones) in [(4123, 0), (9876, 1)] {
        let event = json!({"project":"","result":"","pid":pid,"zone_count":zones,"solver":{"state":"idle"}});
        assert!(packet(project::inspected(&c.wf, &event))["hold"].is_string());
    }
    let ticket = c
        .root
        .join(format!("00_agent/checks/cgns-{}.json", c.digest));
    let mut r = record(&c.root, ticket.to_str().unwrap()).unwrap();
    let expected = c.mesh.with_extension("expected.json");
    r["expected_sha256"] = json!(sha256(&expected).unwrap());
    write_json(&ticket, &r).unwrap();
    let qfx = c.setup();
    checked_project(&c.wf, &qfx, &sha256(&qfx).unwrap()).unwrap();
    write_json(
        &expected,
        &json!({"units":"m","sha256":c.digest,"regions":{}}),
    )
    .unwrap();
    let recheck = packet(prechecked(&c.wf, true));
    assert_eq!(recheck["args"]["input"], "02_mesh/管道 A.cgns");
    std::fs::write(&c.mesh, b"changed").unwrap();
    assert!(packet(resume(&c.wf))["hold"].is_string());
}

#[test]
fn resume_uses_unique_geo_only_in_live_mode() {
    let c = Case::new();
    std::fs::remove_file(&c.mesh).unwrap();
    let mut cfg = Config::default();
    let geo = c.root.join("02_mesh/a.geo");
    std::fs::write(&geo, b"geo").unwrap();
    cfg.qflux.live_gui = false;
    assert!(current(&cfg, &c.wf).is_none());
    cfg.qflux.live_gui = true;
    let v = packet(current(&cfg, &c.wf));
    assert_eq!(v["tool"], "run_mesh");
    assert_eq!(v["args"]["output"], "02_mesh/a.msh");
    std::fs::write(c.root.join("02_mesh/b.geo"), b"geo").unwrap();
    assert!(current(&cfg, &c.wf).is_none());
}
