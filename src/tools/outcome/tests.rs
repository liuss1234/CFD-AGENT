//! 合成夹具只验证调度和结果契约，不代表真实几何、网格质量或 CFD 验收。

use super::*;
use crate::{config::Config, tools::{execute, ToolCtx, ToolEv}, workflow::Workflow};
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};

// 夹具中的超大整数用于检测 f64 精度丢失，不表示真实网格节点数。
const FIXTURE_NODES: u64 = 9_007_199_254_740_993;
const TIMEOUT_MS: u64 = 200;
const CHECKER: &str = r#"import sys,json,hashlib
from pathlib import Path
r=json.loads(Path(sys.argv[1]).with_suffix('.json').read_text(encoding='utf-8'))
data=Path(r['input']).read_bytes()
report={'kind':r['kind'],'valid':True,'input_sha256':hashlib.sha256(data).hexdigest(),'fixture':True}
if r['kind']=='geometry':
    report.update(faces=6,solids=1,closed=True,bbox=[[0,0,0],[1,1,1]])
else:
    report.update(dimension=r['dimension'],nodes=9007199254740993,cells=1,min_sicn=0.5,bbox=[[0,0,0],[1,1,1]],physical_groups=[{'dimension':3,'name':'fixture_fluid'}])
Path(r['report']).write_text(json.dumps(report),encoding='utf-8')
print('fixture validation')
"#;

struct Fixture {
    root: PathBuf,
    cfg: Config,
    wf: Workflow,
    cancel: Arc<AtomicBool>,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("qflux-outcome-{label}-{}", crate::run_store::unique_id()));
        std::fs::create_dir_all(root.join("01_geometry")).unwrap();
        std::fs::create_dir_all(root.join("02_mesh")).unwrap();
        std::fs::write(root.join("geometry.py"), "from pathlib import Path\nPath('01_geometry/part.step').write_bytes(b'synthetic geometry fixture')\nprint('fixture geometry')\n").unwrap();
        std::fs::write(root.join("mesh.py"), "import sys\nfrom pathlib import Path\nPath(sys.argv[1]).write_bytes(b'synthetic mesh fixture')\nprint('fixture mesh')\n").unwrap();
        std::fs::write(root.join("noop.py"), "print('fixture noop')\n").unwrap();
        let checker = root.join("checker.py");
        std::fs::write(&checker, CHECKER).unwrap();
        let mut cfg = Config::default();
        cfg.workspace = root.to_string_lossy().into_owned();
        cfg.geometry.exe = "python".into();
        cfg.geometry.visualize = false;
        cfg.geometry.args_template = "\"{exe}\" \"{script}\"".into();
        cfg.geometry.check_exe = "python".into();
        cfg.geometry.check_args_template = format!("\"{{exe}}\" \"{}\" \"{{script}}\"", checker.display());
        cfg.mesh.exe = "python".into();
        cfg.mesh.visualize = false;
        cfg.mesh.args_template = format!("\"{{exe}}\" \"{}\" \"{{output}}\"", root.join("mesh.py").display());
        cfg.mesh.check_exe = "python".into();
        cfg.mesh.check_args_template = cfg.geometry.check_args_template.clone();
        let mut wf = Workflow::default();
        wf.reset(cfg.workspace.clone());
        Self { root, cfg, wf, cancel: Arc::new(AtomicBool::new(false)) }
    }

    fn call(&mut self, name: &str, args: &str) -> ToolOut {
        let mut emit = |_event: ToolEv| {};
        execute(name, args, &mut ToolCtx {
            cfg:&mut self.cfg, wf:&mut self.wf, cancel:&self.cancel, emit:&mut emit,
        })
    }

    fn results(&self) -> Vec<ToolOutcome> {
        let root = self.root.join(crate::store::DIR_AGENT).join("runs");
        let mut runs = std::fs::read_dir(root).unwrap().map(|r| r.unwrap().path()).collect::<Vec<_>>();
        runs.sort();
        runs.into_iter().map(|run| {
            let stages = std::fs::read_dir(run.join("stages")).unwrap().collect::<Vec<_>>();
            assert_eq!(stages.len(), 1);
            let result = stages[0].as_ref().unwrap().path().join("result.json");
            serde_json::from_slice(&std::fs::read(result).unwrap()).unwrap()
        }).collect()
    }
}

#[test]
fn geometry_and_mesh_inventory_hashes_metrics_and_text_are_preserved() {
    let mut fixture = Fixture::new("inventory");
    let geometry = fixture.call("run_geometry", r#"{"script":"geometry.py"}"#);
    assert!(geometry.ok, "{}", geometry.content);
    let mesh = fixture.call("run_mesh", r#"{"input":"01_geometry/part.step","output":"02_mesh/fixture.msh"}"#);
    assert!(mesh.ok, "{}", mesh.content);
    let results = fixture.results();
    assert_eq!(results.len(), 2);
    for (result, output, stage, path) in [
        (&results[0], &geometry, Stage::Geometry, "01_geometry/part.step"),
        (&results[1], &mesh, Stage::Mesh, "02_mesh/fixture.msh"),
    ] {
        assert_eq!(result.status, ToolStatus::Succeeded);
        assert_eq!(result.stage, Some(stage));
        assert!(result.error.is_none());
        assert_eq!(result.message, output.content);
        assert_eq!(result.artifacts.len(), 1);
        let artifact = &result.artifacts[0];
        assert_eq!(artifact.path, path);
        assert!(!Path::new(&artifact.path).is_absolute());
        assert!(artifact.created_or_updated && artifact.verified);
        assert_eq!(artifact.producer_stage, Some(stage));
        let actual = fixture.root.join(&artifact.path);
        assert_eq!(artifact.size, actual.metadata().unwrap().len());
        assert_eq!(artifact.sha256, crate::validation::sha256(&actual).unwrap());
    }
    assert_eq!(results[0].metrics["faces"].as_u64(), Some(6));
    assert_eq!(results[0].metrics["solids"].as_u64(), Some(1));
    assert_eq!(results[0].metrics["closed"].as_bool(), Some(true));
    assert_eq!(results[1].metrics["nodes"].as_u64(), Some(FIXTURE_NODES));
    assert_eq!(results[1].metrics["min_sicn"].as_f64(), Some(0.5));
    assert_eq!(results[1].metrics["physical_groups"][0]["name"], "fixture_fluid");
}

#[test]
fn failed_execution_is_persisted_with_nonempty_error_and_legacy_text() {
    let mut fixture = Fixture::new("failed");
    let output = fixture.call("run_geometry", r#"{"script":"absent.py"}"#);
    assert!(!output.ok);
    let results = fixture.results();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].status, ToolStatus::Failed);
    assert!(results[0].error.as_ref().is_some_and(|error| !error.is_empty()));
    assert!(results[0].artifacts.is_empty());
    assert_eq!(results[0].message, output.content);
    assert_eq!(output.content, format!("执行失败：脚本不存在：{}", fixture.root.join("absent.py").display()));
    assert!(!results[0].metrics.contains_key("faces"));
}

#[test]
fn old_geometry_and_mesh_remain_unverified_and_cannot_complete_the_stage() {
    let mut fixture = Fixture::new("stale");
    assert!(fixture.call("run_geometry", r#"{"script":"geometry.py"}"#).ok);
    assert!(fixture.call("run_mesh", r#"{"input":"01_geometry/part.step","output":"02_mesh/fixture.msh"}"#).ok);
    let geometry = fixture.call("run_geometry", r#"{"script":"noop.py"}"#);
    assert!(!geometry.ok && geometry.content.contains("已有旧产物不能证明本次建模成功"));
    fixture.cfg.mesh.args_template = format!("\"{{exe}}\" \"{}\"", fixture.root.join("noop.py").display());
    let mesh = fixture.call("run_mesh", r#"{"input":"01_geometry/part.step","output":"02_mesh/fixture.msh"}"#);
    assert!(!mesh.ok && mesh.content.contains("不能使用旧网格标记完成"));
    assert!(!fixture.wf.geometry_done && !fixture.wf.mesh_done);
    let results = fixture.results();
    for result in &results[2..] {
        assert_eq!(result.status, ToolStatus::Failed);
        assert!(!result.error.as_ref().unwrap().is_empty());
        assert_eq!(result.artifacts.len(), 1);
        assert!(!result.artifacts[0].created_or_updated);
        assert!(!result.artifacts[0].verified);
        assert!(result.artifacts[0].producer_stage.is_none());
    }
}

#[test]
fn rejected_validation_report_is_retained_without_verified_artifacts() {
    let mut fixture = Fixture::new("rejected");
    std::fs::write(fixture.root.join("checker.py"), CHECKER.replace("Path(r['report']).write_text", "report['valid']=False\nreport['error']='fixture rejection'\nPath(r['report']).write_text")).unwrap();
    let output = fixture.call("run_geometry", r#"{"script":"geometry.py"}"#);
    assert!(!output.ok && output.content.contains("fixture rejection"));
    let results = fixture.results();
    let result = &results[0];
    assert_eq!(result.status, ToolStatus::Failed);
    assert!(!result.error.as_ref().unwrap().is_empty());
    assert!(result.artifacts[0].created_or_updated && !result.artifacts[0].verified);
    assert_eq!(result.metrics["validation_reports"][0]["accepted"], false);
    assert_eq!(result.metrics["validation_reports"][0]["report"]["error"], "fixture rejection");
    assert!(!result.metrics.contains_key("faces"));
}

#[test]
fn cancelled_and_timed_out_statuses_use_actual_control_signals() {
    let mut fixture = Fixture::new("cancelled");
    fixture.cancel.store(true, Ordering::SeqCst);
    let output = fixture.call("run_geometry", r#"{"script":"geometry.py"}"#);
    assert!(!output.ok);
    assert_eq!(fixture.results()[0].status, ToolStatus::Cancelled);
    assert!(!fixture.root.join("01_geometry/part.step").exists());
    let mut spec = crate::process::CmdSpec::new("python");
    spec.args = vec!["-c".into(), "import time;time.sleep(2)".into()];
    let mut limits = crate::process::Limits::new();
    limits.timeout = Some(std::time::Duration::from_millis(TIMEOUT_MS));
    let process = crate::process::run(&spec, &Arc::new(AtomicBool::new(false)), limits, |_, _| {}).unwrap();
    assert!(process.timed_out);
    let mut outcome = ToolOutcome::new(Some(Stage::Solve));
    outcome.process("timeout_fixture", &process);
    outcome.finish(ToolOut { ok:false, content:"timeout fixture".into() });
    assert_eq!(outcome.status, ToolStatus::TimedOut);
    assert!(!outcome.error.unwrap().is_empty());
}

#[test]
fn persistence_failure_is_visible_without_replaying_or_losing_the_tool_result() {
    let mut fixture = Fixture::new("save-error");
    std::fs::create_dir_all(fixture.root.join(crate::store::DIR_AGENT)).unwrap();
    std::fs::write(fixture.root.join(crate::store::DIR_AGENT).join("runs"), "blocked by fixture").unwrap();
    let output = fixture.call("run_geometry", r#"{"script":"geometry.py"}"#);
    assert!(output.ok && fixture.wf.geometry_done);
    assert!(output.content.contains("几何独立回读"));
    assert!(output.content.contains("结构化结果保存失败"));
    assert!(fixture.wf.last_output.iter().any(|line| line.contains("结构化结果保存失败")));
}

impl Fixture {
    fn expert(&mut self, role: &str, action: &str, content: &str) -> anyhow::Result<crate::tools::ToolOut> {
        let call = crate::llm::ToolCall {
            name: format!("deliver_{role}"),
            arguments: json!({"content":content}).to_string(),
            ..Default::default()
        };
        self.submit(role, action, &[call], true)
    }

    fn submit(&mut self, role: &str, action: &str, calls: &[crate::llm::ToolCall], allow: bool) -> anyhow::Result<crate::tools::ToolOut> {
        crate::team::delivery::exercise(&mut ToolCtx {
            cfg: &mut self.cfg, wf: &mut self.wf, cancel: &self.cancel, emit: &mut |_| {},
        }, role, action, calls, allow)
    }
}

#[test]
fn expert_geometry_and_mesh_execute_once_and_report_current_evidence() {
    let mut f = Fixture::new("expert");
    let script = std::fs::read_to_string(f.root.join("geometry.py")).unwrap();
    for (role, text) in [("geometry", script.as_str()), ("mesh", "// synthetic mesh input")] {
        let result = f.expert(role, "run", text).unwrap();
        assert!(result.ok, "{}", result.content);
        assert!(!result.content.contains(text));
        let data: Value = serde_json::from_str(&result.content).unwrap();
        assert_eq!(data["verified"], true);
        assert!(f.root.join(data["record"].as_str().unwrap()).is_file());
        assert!(f.root.join(data["artifacts"][0].as_str().unwrap()).is_file());
        let source = f.root.join(data["source"].as_str().unwrap());
        assert_eq!(data["sha256"], crate::validation::sha256(&source).unwrap());
        if role == "mesh" { assert_eq!(data["cells"], 1); }
    }
    assert_eq!(f.results().len(), 2);
    assert!(f.wf.geometry_done && f.wf.mesh_done);
}

#[test]
fn expert_rejects_injected_tools_paths_extra_calls_and_cancellation() {
    let mut f = Fixture::new("expert-deny");
    let mut call = crate::llm::ToolCall {
        name: "deliver_mesh".into(), arguments: r#"{"content":"// fixture"}"#.into(), ..Default::default()
    };
    assert!(f.submit("mesh","run",&[call.clone()],false).is_err());
    assert!(f.submit("mesh","save",&[call.clone(),call.clone()],true).is_err());
    assert!(f.submit("geometry","save",&[call.clone()],true).is_err());
    call.arguments = r#"{"content":"// bad","path":"../outside"}"#.into();
    assert!(f.submit("mesh","save",&[call.clone()],true).is_err());
    call.name = "run_command".into();
    call.arguments = r#"{"content":"no"}"#.into();
    assert!(f.submit("mesh","save",&[call],true).is_err());
    assert!(f.expert("post","run","print(1)").is_err());
    assert!(f.expert("optimization","save","not json").is_err());
    f.cancel.store(true,Ordering::SeqCst);
    assert!(f.expert("mesh","save","// cancelled").is_err());
    assert_eq!(std::fs::read_dir(f.root.join("02_mesh")).unwrap().count(),0);
}

#[test]
fn expert_failure_preserves_source_and_never_claims_old_geometry() {
    let mut f = Fixture::new("expert-failure");
    let old = f.root.join("01_geometry/old.step");
    std::fs::write(&old, "old").unwrap();
    let result = f.expert("geometry","run","print('no geometry')").unwrap();
    assert!(!result.ok);
    let data: Value = serde_json::from_str(&result.content).unwrap();
    assert_eq!(data["verified"],false);
    assert!(f.root.join(data["source"].as_str().unwrap()).is_file());
    assert_eq!(std::fs::read_to_string(old).unwrap(), "old");
    assert_eq!(f.results().len(),1);
}

#[test]
#[ignore = "需要 QAGENT_GMSH 和 QAGENT_GMSH_PYTHON，以真实 Gmsh 划分并独立回读单位立方体"]
fn expert_real_gmsh_roundtrip() {
    let mut f = Fixture::new("expert-real-gmsh");
    f.cfg.mesh = crate::config::ToolPaths::mesh_default();
    f.cfg.mesh.exe = std::env::var("QAGENT_GMSH").unwrap();
    f.cfg.mesh.check_exe = std::env::var("QAGENT_GMSH_PYTHON").unwrap();
    f.cfg.mesh.visualize = false;
    let result = f.expert("mesh", "run", r#"
SetFactory("OpenCASCADE");
Box(1) = {0,0,0,1,1,1};
Physical Volume("fluid") = {1};
Mesh.MeshSizeMin = 0.25;
Mesh.MeshSizeMax = 0.25;
"#).unwrap();
    println!("{} {}", f.root.display(), result.content);
    assert!(result.ok, "{}", result.content);
    let data: Value = serde_json::from_str(&result.content).unwrap();
    assert_eq!(data["dimension"], 3);
    assert!(data["cells"].as_u64().unwrap() > 0);
    assert!(data["min_sicn"].as_f64().unwrap() > 0.0);
    assert!(f.wf.mesh_done && !f.wf.solve_done);
}

#[test]
fn expert_saved_files_are_distinct_and_not_verified_outputs() {
    let mut f = Fixture::new("expert-save");
    for (role, dir, extension, text) in [
        ("solver", "03_project", "json", r#"{"zones":["fluid"]}"#),
        ("optimization", "03_project", "json", r#"{"rpm":[100,200]}"#),
        ("post", "04_results", "py", "# post"),
    ] {
        let mut previous = String::new();
        for _ in 0..2 {
            let output = f.expert(role, "save", text).unwrap();
            let data: Value = serde_json::from_str(&output.content).unwrap();
            let source = data["source"].as_str().unwrap();
            assert!(source.starts_with(dir) && source.ends_with(extension));
            assert_ne!(source, previous);
            previous = source.to_owned();
            assert_eq!(std::fs::read_to_string(f.root.join(source)).unwrap(), text);
            assert_eq!(data["verified"], false);
            assert!(crate::team::delivery::summary(&data).unwrap().contains("未执行"));
        }
    }
    assert!(!f.wf.solve_done && !f.wf.post_done);
}

#[test]
fn review_approval_reuse_and_rework_preserve_only_valid_stages() {
    use crate::review::{review, reuse, Decision, State};
    let mut f=Fixture::new("review-flow");
    assert!(f.call("run_geometry", r#"{"script":"geometry.py"}"#).ok);
    assert!(f.call("run_mesh", r#"{"input":"01_geometry/part.step","output":"02_mesh/fixture.msh"}"#).ok);
    let book=review(&mut f.wf,&f.cfg,None).unwrap();
    assert_eq!(book.entries.len(),2);
    assert!(reuse(&mut f.wf,&f.cfg,"geometry").is_err());
    for e in &book.entries {
        let decision=Decision{id:e.id.clone(),approve:true,note:"ok".into()};
        review(&mut f.wf,&f.cfg,Some(decision)).unwrap();
    }
    let mut restored=Workflow::default();
    restored.reset(f.wf.case_dir.clone());
    crate::store::load_state_into(&mut restored,&f.root);
    assert_eq!(reuse(&mut restored,&f.cfg,"mesh").unwrap()["status"],"reused");
    restored.solve_done=true;
    restored.post_done=true;
    let reject=Decision{id:book.entries[1].id.clone(),approve:false,note:"加密叶尖".into()};
    let b=review(&mut restored,&f.cfg,Some(reject)).unwrap();
    assert_eq!(b.entries[1].state,State::Rework);
    assert!(!restored.mesh_done && !restored.solve_done && !restored.post_done);
    assert!(crate::review::hint(&restored).contains("加密叶尖"));
    assert!(reuse(&mut restored,&f.cfg,"geometry").is_ok());
    assert!(reuse(&mut restored,&f.cfg,"mesh").is_err());
    assert!(f.root.join("02_mesh/fixture.msh").is_file());
    assert_eq!(f.results().len(),2);
}

#[test]
fn review_does_not_reuse_changed_source_output_record_or_config() {
    use crate::review::{review, reuse, Decision, State};
    for target in ["geometry.py","01_geometry/part.step","report","config"] {
        let mut f=Fixture::new("review-invalidate");
        assert!(f.call("run_geometry", r#"{"script":"geometry.py"}"#).ok);
        let id=review(&mut f.wf,&f.cfg,None).unwrap().entries[0].id.clone();
        review(&mut f.wf,&f.cfg,Some(Decision{id:id.clone(),approve:true,note:String::new()})).unwrap();
        assert!(reuse(&mut f.wf,&f.cfg,"geometry").is_ok());
        if target=="config" {f.cfg.geometry.check_exe="other".into();}
        else {std::fs::write(f.root.join(if target=="report"{&id}else{target}),"modified").unwrap();}
        assert!(reuse(&mut f.wf,&f.cfg,"geometry").is_err());
        assert!(!f.wf.geometry_done);
        assert_eq!(review(&mut f.wf,&f.cfg,None).unwrap().entries[0].state,State::Stale);
    }
}

#[test]
fn review_rejects_outdated_click_and_failed_replacement() {
    use crate::review::{review, Decision};
    let mut f=Fixture::new("review-replacement");
    assert!(f.call("run_geometry", r#"{"script":"geometry.py"}"#).ok);
    let old=review(&mut f.wf,&f.cfg,None).unwrap().entries[0].id.clone();
    std::fs::remove_file(f.root.join("01_geometry/part.step")).unwrap();
    assert!(f.call("run_geometry", r#"{"script":"geometry.py"}"#).ok);
    assert!(review(&mut f.wf,&f.cfg,Some(Decision{id:old,approve:true,note:String::new()})).is_err());
    assert!(!f.call("run_geometry",r#"{"script":"noop.py"}"#).ok);
    assert!(review(&mut f.wf,&f.cfg,None).unwrap().entries.is_empty());
}
