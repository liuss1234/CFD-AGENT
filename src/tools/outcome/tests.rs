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
        cfg.geometry.exe = crate::test_python();
        cfg.geometry.visualize = false;
        cfg.geometry.args_template = "\"{exe}\" \"{script}\"".into();
        cfg.geometry.check_exe = crate::test_python();
        cfg.geometry.check_args_template = format!("\"{{exe}}\" \"{}\" \"{{script}}\"", checker.display());
        cfg.mesh.exe = crate::test_python();
        cfg.mesh.visualize = false;
        cfg.mesh.args_template = format!("\"{{exe}}\" \"{}\" \"{{output}}\"", root.join("mesh.py").display());
        cfg.mesh.check_exe = crate::test_python();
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
    let mut spec = crate::process::CmdSpec::new(crate::test_python());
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
