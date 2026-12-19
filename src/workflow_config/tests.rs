//! 内置配置及产物门禁的行为测试；合成文件不代表真实 CFD 验收。
use super::*;
use crate::{config::Config, tools::{ToolCtx, ToolEv, ToolOut, execute, execute_configured}, workflow::Workflow};
use std::sync::{Arc, atomic::AtomicBool};

#[test]
fn builtin_config_rejects_unknown_tools_unsafe_globs_and_stage_dependencies() {
    assert!(load(BUILTIN).is_ok());
    let original:Value=serde_json::from_str(BUILTIN).unwrap();
    let mut bad=original.clone(); bad["stages"][0]["tools"]=json!(["invented_tool"]);
    assert!(load(&bad.to_string()).is_err());
    for path in ["../outside.step", "C:/outside.step", "/outside.step", "01_geometry/../../outside.step"] {
        let mut bad=original.clone(); bad["stages"][0]["outputs"][0]["path_glob"]=json!(path);
        assert!(load(&bad.to_string()).is_err(),"{path}");
    }
    let mut bad=original; bad["stages"][0]["prerequisites"]=json!([{"type":"stage_done","stage":"geometry"}]);
    assert!(load(&bad.to_string()).is_err());
}

#[test]
fn cyclic_artifact_dependencies_are_rejected() {
    let mut data:Value=serde_json::from_str(BUILTIN).unwrap();
    let mut a=data["stages"][0].clone(); let mut b=a.clone();
    a["name"]=json!("a"); b["name"]=json!("b");
    a["outputs"]=json!([{"path_glob":"a.dat","artifact_kind":"a","require_verified":false}]);
    b["outputs"]=json!([{"path_glob":"b.dat","artifact_kind":"b","require_verified":false}]);
    a["prerequisites"]=json!([{"type":"artifact_kind","path_glob":"b.dat","artifact_kind":"b"}]);
    b["prerequisites"]=json!([{"type":"artifact_kind","path_glob":"a.dat","artifact_kind":"a"}]);
    data["stages"]=json!([a,b]);
    assert!(load(&data.to_string()).unwrap_err().to_string().contains("循环"));
}

#[test]
fn a_declaration_alone_adds_a_result_manifest_stage_using_write_file() {
    let root=std::env::temp_dir().join(format!("workflow-declaration-{}",crate::run_store::unique_id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut data:Value=serde_json::from_str(BUILTIN).unwrap();
    let mut stage=data["stages"][0].clone();
    stage["name"]=json!("result_manifest"); stage["tools"]=json!(["write_file"]); stage["stage"]=json!("post");
    stage["prerequisites"]=json!([{"type":"file_exists","input":{"source":"literal","path_glob":"seed.txt"}}]);
    stage["outputs"]=json!([{"path_glob":"04_results/manifest.json","artifact_kind":"manifest","require_verified":false}]);
    stage["start"]=json!({"stage":null,"geometry_done":null,"mesh_done":null,"solve_done":null,"post_done":null});
    stage["success"]=json!({"stage":"post","geometry_done":null,"mesh_done":null,"solve_done":null,"post_done":true});
    data["stages"]=json!([stage]);
    let config=load(&data.to_string()).unwrap();
    let mut cfg=Config::default(); cfg.workspace=root.to_string_lossy().into();
    let mut wf=Workflow::default(); wf.reset(cfg.workspace.clone());
    let cancel=Arc::new(AtomicBool::new(false)); let mut emit=|_| {};
    let mut ctx=ToolCtx {cfg:&mut cfg,wf:&mut wf,cancel:&cancel,emit:&mut emit};
    let args=r#"{"path":"04_results/manifest.json","content":"{\"fixture\":true}"}"#;
    let blocked=execute_configured(&config,"write_file",args,&mut ctx);
    assert!(!blocked.ok && blocked.content.contains("前置产物不存在"));
    assert!(!root.join("04_results/manifest.json").exists(),"前置条件失败不得执行写入");
    std::fs::write(root.join("seed.txt"),"fixture input").unwrap();
    let result=execute_configured(&config,"write_file",args,&mut ctx);
    assert!(result.ok,"{}",result.content);
    assert_eq!(ctx.wf.stage,Stage::Post); assert!(ctx.wf.post_done && !ctx.wf.solve_done);
    let records=history(&root).unwrap();
    assert_eq!(records.len(),2); assert_eq!(records.iter().map(|r|r.run.attempt).max(),Some(2));
    let passed=records.iter().find(|r|r.status==Some(ToolStatus::Succeeded)).unwrap();
    assert_eq!(passed.artifacts[0].kind,"manifest");
    assert_eq!(passed.artifacts[0].sha256,crate::validation::sha256(&root.join("04_results/manifest.json")).unwrap());
}

#[test]
fn unknown_tool_is_rejected() {
 let mut data:Value=serde_json::from_str(BUILTIN).unwrap(); data["stages"][0]["tools"]=json!(["unknown"]); assert!(load(&data.to_string()).is_err());
}
#[test]
fn duplicate_stage_name_is_rejected() {
 let mut data:Value=serde_json::from_str(BUILTIN).unwrap(); let duplicate=data["stages"][0].clone(); data["stages"].as_array_mut().unwrap().push(duplicate); assert!(load(&data.to_string()).is_err());
}
#[test]
fn escaping_or_complex_glob_is_rejected() {
 for pattern in ["../*.step", "C:/outside/*.step", "/outside/*.step", "a/[x].step"] { assert!(check_glob(pattern).is_err()); }
}
#[test]
fn glob_search_includes_root_and_nested_inputs() {
 assert!(glob_matches("**/*.geo","model.geo")); assert!(glob_matches("**/*.geo","01_geometry/model.geo")); assert!(!glob_matches("01_geometry/*.geo","01_geometry/deep/model.geo"));
}
#[test]
fn file_exists_error_is_explicit() {
 let root=std::env::temp_dir().join(crate::run_store::unique_id()); std::fs::create_dir_all(&root).unwrap(); assert!(match_files(&root,"*.geo").unwrap().is_empty());
}
#[test]
fn unknown_condition_is_rejected() {
 let mut data:Value=serde_json::from_str(BUILTIN).unwrap(); data["stages"][0]["prerequisites"]=json!([{"type":"any_of","options":[]}]); assert!(load(&data.to_string()).is_err());
}
#[test]
fn schema_unknown_fields_are_rejected() {
 let mut data:Value=serde_json::from_str(BUILTIN).unwrap(); data["unexpected"]=json!(true); assert!(load(&data.to_string()).is_err());
}
#[test]
fn artifact_conditions_are_deserializable() {
 for kind in ["artifact_kind","artifact_fresh","artifact_verified"] {
 let value=json!({"type":kind,"path_glob":"02_mesh/*.msh","artifact_kind":"mesh"}); assert!(serde_json::from_value::<Prerequisite>(value).is_ok());
 }
}
#[test]
fn undeclared_argument_is_rejected() {
 let mut data:Value=serde_json::from_str(BUILTIN).unwrap(); data["stages"][0]["prerequisites"][0]["input"]["name"]=json!("not_a_parameter"); assert!(load(&data.to_string()).is_err());
}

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
        // 本组测试模拟命令行求解流程，需关闭实时 GUI 以放行 qflux_run
        cfg.qflux.live_gui = false;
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
fn root_geo_existing_mesh_and_explicit_missing_input_are_checked() {
 let mut fixture=Fixture::new("workflow-mesh");
 std::fs::write(fixture.root.join("root.geo"),"// synthetic geo input").unwrap();
 let first=fixture.call("run_mesh",r#"{"output":"02_mesh/fixture.msh"}"#); assert!(first.ok,"{}",first.content); assert!(!fixture.wf.geometry_done && fixture.wf.mesh_done);
 let second=fixture.call("run_mesh",r#"{"input":"02_mesh/fixture.msh","output":"02_mesh/again.msh"}"#); assert!(second.ok,"{}",second.content);
 let steps=fixture.wf.steps.len(); let missing=fixture.call("run_mesh",r#"{"input":"absent.geo"}"#); assert!(!missing.ok && missing.content.contains("网格输入文件不存在")); assert_eq!(fixture.wf.steps.len(),steps,"门禁失败不可执行目标工具");
}
/// P2-2：直接使用导入的几何文件划网格，不要求先跑 run_geometry；
/// 阶段只推进到网格，导入的几何文件不得被改写，也不能被记成本次生成的几何。
#[test]
fn imported_geometry_meshes_without_regenerating_geometry() {
 let mut fixture=Fixture::new("workflow-imported-geometry");
 let imported=fixture.root.join("01_geometry/imported.step");
 std::fs::write(&imported,"ISO-10303-21; synthetic imported geometry").unwrap();
 let before=crate::validation::sha256(&imported).unwrap();
 let out=fixture.call("run_mesh",r#"{"input":"01_geometry/imported.step","output":"02_mesh/imported.msh"}"#);
 assert!(out.ok,"{}",out.content);
 assert!(fixture.wf.mesh_done && !fixture.wf.geometry_done,"导入几何不应被当作本次建模产物");
 assert_eq!(fixture.wf.stage,Stage::Mesh,"阶段只应推进到网格");
 assert_eq!(crate::validation::sha256(&imported).unwrap(),before,"网格划分不得改写导入的几何文件");
 assert!(fixture.root.join("02_mesh/imported.msh").is_file());
}

/// P2-2：导入的网格不能靠"文件已存在"冒充本次产物；
/// 网格命令没有生成/更新文件时必须失败，且不能标记网格完成。
#[test]
fn imported_mesh_cannot_be_reused_as_fresh_artifact() {
 let mut fixture=Fixture::new("workflow-imported-mesh");
 std::fs::write(fixture.root.join("02_mesh/imported.msh"),"synthetic imported mesh").unwrap();
 // 空操作网格命令：退出码 0 但不写任何文件，模拟直接复用导入网格。
 fixture.cfg.mesh.args_template=format!("\"{{exe}}\" \"{}\"",fixture.root.join("noop.py").display());
 let out=fixture.call("run_mesh",r#"{"input":"02_mesh/imported.msh","output":"02_mesh/imported.msh"}"#);
 assert!(!out.ok,"复用旧网格不得判定成功：{}",out.content);
 assert!(out.content.contains("本次没有生成/更新非空网格文件"),"{}",out.content);
 assert!(!fixture.wf.mesh_done,"未重新生成时不能标记网格完成");
 assert_eq!(fixture.wf.stage,Stage::Failed);
}

#[test]
fn failed_partial_output_is_isolated_before_same_stage_retry() {
 let mut fixture=Fixture::new("workflow-retry");
 std::fs::write(fixture.root.join("partial.py"),"from pathlib import Path\nPath('01_geometry/partial.step').write_bytes(b'partial fixture')\nraise SystemExit(7)\n").unwrap();
 let first=fixture.call("run_geometry",r#"{"script":"partial.py"}"#); assert!(!first.ok);
 assert_eq!(fixture.results().len(),1); let records=history(&fixture.root).unwrap(); assert_eq!(records.len(),1); assert!(records[0].artifacts.iter().any(|a|a.created_or_updated));
 let old=records[0].run.run_id.clone();
 let second=fixture.call("run_geometry",r#"{"script":"noop.py"}"#); assert!(!second.ok && second.content.contains("本次未生成"),"{}",second.content);
 assert!(!fixture.root.join("01_geometry/partial.step").exists());
 assert!(fixture.root.join(crate::store::DIR_AGENT).join("workflow/isolated").join(old).join("01_geometry/partial.step").exists());
 assert!(fixture.call("run_geometry",r#"{"script":"geometry.py"}"#).ok);
 let records=history(&fixture.root).unwrap(); assert_eq!(records.iter().map(|r|r.run.attempt).collect::<Vec<_>>(),vec![1,2,3]);
 assert_eq!(records.iter().map(|r|&r.run.run_id).collect::<BTreeSet<_>>().len(),3);
}
#[test]
fn restored_mesh_is_independently_rechecked_before_declared_action() {
 let mut fixture=Fixture::new("workflow-restore"); std::fs::write(fixture.root.join("02_mesh/imported.msh"),"synthetic imported mesh").unwrap();
 let mut config=load(BUILTIN).unwrap(); let mut stage=config.stages[0].clone(); stage.name="restore_mesh".into(); stage.tools=vec!["write_file".into()];
 stage.prerequisites=vec![Prerequisite::ArtifactVerified {path_glob:"02_mesh/*.msh".into(),artifact_kind:"mesh".into(),dimension:Some(3)}];
 stage.outputs=vec![OutputSpec {path_glob:"04_results/restored.json".into(),artifact_kind:"manifest".into(),require_verified:false}];
 config.stages=vec![stage];
 let mut emit=|_| {}; let mut ctx=ToolCtx {cfg:&mut fixture.cfg,wf:&mut fixture.wf,cancel:&fixture.cancel,emit:&mut emit};
 let args=r#"{"path":"04_results/restored.json","content":"{}"}"#;
 assert!(execute_configured(&config,"write_file",args,&mut ctx).ok);
 std::fs::remove_file(fixture.root.join("04_results/restored.json")).unwrap();
 std::fs::write(fixture.root.join("checker.py"),CHECKER.replace("Path(r['report']).write_text","report['valid']=False\nreport['error']='changed fixture rejected'\nPath(r['report']).write_text")).unwrap();
 let rejected=execute_configured(&config,"write_file",args,&mut ctx); assert!(!rejected.ok && rejected.content.contains("changed fixture rejected")); assert!(!fixture.root.join("04_results/restored.json").exists());
}

#[test]
fn serial_and_parallel_solver_contracts_reject_stale_fields_and_survive_cancellation() {
 // 原生 CLI 夹具只验证参数调度、状态与证据，不执行 CFD，也不模拟真实 MPI 数值计算。
 const SOURCE:&str=r##"use std::{path::PathBuf,process::Command};
fn main(){let a=std::env::args().skip(1).collect::<Vec<_>>();
 if std::env::current_exe().unwrap().file_stem().unwrap().to_string_lossy().contains("mpi_fixture"){
  let s=Command::new(&a[2]).args(&a[3..]).status().unwrap();std::process::exit(s.code().unwrap_or(1));
 }
 if std::env::current_exe().unwrap().file_stem().unwrap().to_string_lossy().contains("partition_fixture") {
  let case=PathBuf::from(a.last().unwrap()).parent().unwrap().to_path_buf();let output=case.join("parallel");std::fs::create_dir_all(&output).unwrap();
  println!("old partial absent {}",!output.join("rank.pts").exists());
  std::fs::write(output.join("rank.pts"),"synthetic partial decomposition").unwrap();
  if !std::path::Path::new("partition-ok.marker").exists(){std::process::exit(7);}
  std::fs::write(output.join("rank.map"),"synthetic map").unwrap();std::fs::write(output.join("rank.topo"),"synthetic topology").unwrap();return;
 }
 println!("fixture solver args {:?}",a);
 if a.iter().any(|x|x=="--noop"){return;}
 let i=a.iter().position(|x|x=="-d").unwrap();let data=PathBuf::from(&a[i+1]);std::fs::create_dir_all(&data).unwrap();
 std::fs::write(data.join("fluid-Residual.dat"),"#iter continuity\n1 1e-7\n").unwrap();
 std::fs::write(data.join("SaveData-00001.dat"),"synthetic field fixture").unwrap();
}"##;
 let build=std::env::temp_dir().join(format!("workflow-native-fixture-{}",crate::run_store::unique_id()));std::fs::create_dir_all(&build).unwrap();
 let source=build.join("fixture.rs");std::fs::write(&source,SOURCE).unwrap();
 let binary=build.join(if cfg!(windows){"qcore_fixture.exe"}else{"qcore_fixture"});
 // 使用运行本项目的 Cargo 同目录工具链，不额外要求用户设置 RUSTC 环境变量。
 let rustc=PathBuf::from(env!("CARGO")).with_file_name(if cfg!(windows){"rustc.exe"}else{"rustc"});
 assert!(rustc.is_file(),"Cargo 同目录缺少工具链编译器：{}",rustc.display());
 assert!(std::process::Command::new(rustc).arg(&source).arg("-o").arg(&binary).status().unwrap().success());
 let mpi=build.join(if cfg!(windows){"mpi_fixture.exe"}else{"mpi_fixture"});std::fs::copy(&binary,&mpi).unwrap();
 let partition=build.join(if cfg!(windows){"partition_fixture.exe"}else{"partition_fixture"});std::fs::copy(&binary,&partition).unwrap();
 for serial in [true,false] {
  let mut fixture=Fixture::new(if serial {"serial"}else{"parallel"});
  let project=fixture.root.join("03_project");std::fs::create_dir_all(project.join("core/case")).unwrap();
  std::fs::write(project.join("core/case/SaveData.memory"),"synthetic case").unwrap();std::fs::write(project.join("input.qfx"),"synthetic qfx").unwrap();
  // S2-11：求解前预检要求 setup 存在，缺失不得降级为 mesh-only 通过。
  std::fs::write(project.join("fixture.setup.json"),serde_json::to_vec(&crate::precheck::samples::base_setup()).unwrap()).unwrap();
  fixture.cfg.qflux.qcore=binary.to_string_lossy().into();fixture.cfg.qflux.mpi=if serial {String::new()}else{mpi.to_string_lossy().into()};fixture.cfg.qflux.cores=if serial {1}else{2};
  fixture.cfg.qflux.check_exe=crate::test_python();fixture.cfg.qflux.check_args_template=fixture.cfg.geometry.check_args_template.clone();
  let checker=CHECKER.replace("Path(r['report']).write_text", "if r['kind']=='field': report.update(qfx_sha256=hashlib.sha256(Path(r['qfx']).read_bytes()).hexdigest(),zones=[{'cells':1,'fields':{'p':{}}}],native_residual_limits={'fluid':{'continuity':0.001}})\nPath(r['report']).write_text");std::fs::write(fixture.root.join("checker.py"),checker).unwrap();
  if !serial {
   fixture.cfg.qflux.partition=partition.to_string_lossy().into();
   let failed=fixture.call("qflux_run",r#"{"stage":"partition"}"#);assert!(!failed.ok);
   // r4：分区失败也计入重跑额度，未确认前第二次直接阻断。
   let blocked=fixture.call("qflux_run",r#"{"stage":"partition"}"#);
   assert!(!blocked.ok && blocked.content.contains("重跑"),"{}",blocked.content);
   let state=crate::diagnosis::rerun_state(&fixture.root);
   assert_eq!(state.stage,"partition");
   crate::diagnosis::request_rerun(&fixture.root,&state.diagnosis_id,Some("测试工程师".into())).unwrap();
   crate::diagnosis::authorize(&fixture.root,&state.diagnosis_id,true).unwrap();
   std::fs::write(project.join("partition-ok.marker"),"fixture").unwrap();
   let retried=fixture.call("qflux_run",r#"{"stage":"partition"}"#);assert!(retried.ok && retried.content.contains("old partial absent true"),"{}",retried.content);
   let records=history(&fixture.root).unwrap();assert!(records.iter().filter(|r|r.run.stage_name=="partition_parallel").flat_map(|r|&r.artifacts).all(|a|!a.verified),"记录分区文件不等于独立 CFD 验证通过");
  }
  let solved=fixture.call("qflux_run",r#"{"stage":"solve"}"#);assert!(solved.ok,"{}",solved.content);assert!(fixture.wf.solve_done && !fixture.wf.post_done);
  assert_eq!(solved.content.contains("--partall"),!serial);
  fixture.cfg.qflux.extra_solve_args="--noop".into();let stale=fixture.call("qflux_run",r#"{"stage":"solve"}"#);assert!(!stale.ok && stale.content.contains("拒绝沿用旧结果"),"{}",stale.content);
  fixture.cancel.store(true,std::sync::atomic::Ordering::SeqCst);let cancelled=fixture.call("qflux_run",r#"{"stage":"solve"}"#);assert!(!cancelled.ok && !fixture.wf.solve_done && !fixture.wf.post_done);assert_eq!(fixture.results().last().unwrap().status,ToolStatus::Cancelled);
  fixture.cancel.store(false,std::sync::atomic::Ordering::SeqCst);fixture.cfg.qflux.extra_solve_args.clear();assert!(fixture.call("qflux_run",r#"{"stage":"solve"}"#).ok);
 }
}

#[test]
fn historical_artifact_kind_and_freshness_are_bound_to_current_file_hash() {
 let mut source=Fixture::new("legacy-evidence-source"); assert!(source.call("run_geometry",r#"{"script":"geometry.py"}"#).ok);
 let mut legacy=serde_json::to_value(&source.results()[0]).unwrap(); legacy.as_object_mut().unwrap().remove("workflow");
 let mut fixture=Fixture::new("legacy-evidence-consumer");std::fs::copy(source.root.join("01_geometry/part.step"),fixture.root.join("01_geometry/part.step")).unwrap();
 let old=fixture.root.join(crate::store::DIR_AGENT).join("runs/legacy/stages/geometry");std::fs::create_dir_all(&old).unwrap();std::fs::write(old.join("result.json"),serde_json::to_vec(&legacy).unwrap()).unwrap();
 let mut config=load(BUILTIN).unwrap();let mut stage=config.stages[0].clone();stage.name="consume_geometry".into();stage.tools=vec!["write_file".into()];stage.outputs=vec![OutputSpec {path_glob:"04_results/consumed.json".into(),artifact_kind:"manifest".into(),require_verified:false}];config.stages=vec![stage];
 let mut emit=|_|{};let mut ctx=ToolCtx {cfg:&mut fixture.cfg,wf:&mut fixture.wf,cancel:&fixture.cancel,emit:&mut emit};
 let args=r#"{"path":"04_results/consumed.json","content":"{}"}"#;
 for prerequisite in [Prerequisite::ArtifactKind{path_glob:"01_geometry/*.step".into(),artifact_kind:"geometry".into()},Prerequisite::ArtifactFresh{path_glob:"01_geometry/*.step".into(),artifact_kind:"geometry".into()}] {
  config.stages[0].prerequisites=vec![prerequisite];assert!(execute_configured(&config,"write_file",args,&mut ctx).ok);
 }
 std::fs::remove_file(fixture.root.join("04_results/consumed.json")).unwrap();std::fs::write(fixture.root.join("01_geometry/part.step"),"modified synthetic artifact").unwrap();
 for prerequisite in [Prerequisite::ArtifactKind{path_glob:"01_geometry/*.step".into(),artifact_kind:"geometry".into()},Prerequisite::ArtifactFresh{path_glob:"01_geometry/*.step".into(),artifact_kind:"geometry".into()}] {
  config.stages[0].prerequisites=vec![prerequisite];assert!(!execute_configured(&config,"write_file",args,&mut ctx).ok);assert!(!fixture.root.join("04_results/consumed.json").exists());
 }
}

#[test]
fn uppercase_extensions_remain_valid_geometry_and_mesh_outputs() {
 let mut fixture=Fixture::new("uppercase");let script=std::fs::read_to_string(fixture.root.join("geometry.py")).unwrap().replace("part.step","PART.STEP");std::fs::write(fixture.root.join("geometry.py"),script).unwrap();
 let geometry=fixture.call("run_geometry",r#"{"script":"geometry.py"}"#);assert!(geometry.ok,"{}",geometry.content);
 let mesh=fixture.call("run_mesh",r#"{"input":"01_geometry/PART.STEP","output":"02_mesh/OUTPUT.MSH"}"#);assert!(mesh.ok,"{}",mesh.content);
 assert!(glob_matches("?.step","风.STEP"));
}
#[test]
fn overlapping_globs_cannot_hide_a_cycle() {
 assert!(glob_overlap("a?.step","?b.step"));assert!(!glob_overlap("a/*.step","b/*.msh"));
 let mut data:Value=serde_json::from_str(BUILTIN).unwrap();let mut a=data["stages"][0].clone();let mut b=a.clone();a["name"]=json!("overlap_a");b["name"]=json!("overlap_b");
 a["outputs"]=json!([{"path_glob":"a/*.step","artifact_kind":"geometry","require_verified":true}]);b["outputs"]=json!([{"path_glob":"b/*.msh","artifact_kind":"mesh","require_verified":true}]);
 a["prerequisites"]=json!([{"type":"file_exists","input":{"source":"literal","path_glob":"b/*"}}]);b["prerequisites"]=json!([{"type":"file_exists","input":{"source":"literal","path_glob":"a/*"}}]);data["stages"]=json!([a,b]);assert!(load(&data.to_string()).is_err());
}

#[test]
fn advance_tool_moves_forward_without_going_back() {
    let mut wf = Workflow::default();
    assert_eq!(wf.stage, Stage::Idle);
    assert!(advance_tool(&mut wf, "run_geometry", "{}"));
    assert_eq!(wf.stage, Stage::Geometry);
    assert!(advance_tool(&mut wf, "run_mesh", "{}"));
    assert_eq!(wf.stage, Stage::Mesh);
    // 重跑前序环节不能把阶段条退回去
    assert!(!advance_tool(&mut wf, "run_geometry", "{}"));
    assert_eq!(wf.stage, Stage::Mesh);
    // QFLUX 原生调用与 MCP 工具统一归入求解计算
    assert!(advance_tool(&mut wf, "mcp__qflux-mcp__run_qfx_python", "{}"));
    assert_eq!(wf.stage, Stage::Solve);
    assert!(!advance_tool(&mut wf, "qflux_execute", "{}"));
    assert_eq!(wf.stage, Stage::Solve);
}

/// 宿主绑定、宿主查询与只读列表不代表进入求解计算；
/// 让这些调用推进阶段会让宿主门禁被自己的调用绕过。
#[test]
fn host_binding_and_listing_tools_do_not_advance_stage() {
    let mut wf = Workflow::default();
    for tool in [
        "mcp__qflux-mcp__list_qflux_hosts",
        "mcp__qflux-mcp__select_qflux_host",
        "mcp__qflux-mcp__get_qflux_host_info",
        "mcp__qflux-mcp__reset_qfx_python_context",
    ] {
        assert!(!advance_tool(&mut wf, tool, "{}"), "{tool} 不得推进阶段");
        assert_eq!(wf.stage, Stage::Idle, "{tool} 后阶段应保持空闲");
    }
    assert!(advance_tool(&mut wf, "mcp__qflux-mcp__run_qfx_python", "{}"));
    assert_eq!(wf.stage, Stage::Solve);
}

/// 宿主控制白名单必须是精确匹配，不能因为名字里带 qflux 就误判。
#[test]
fn host_control_whitelist_matches_exact_names_only() {
    for tool in [
        "qflux_execute",
        "mcp__qflux-mcp__select_qflux_host",
        "mcp__qflux-mcp__get_qflux_host_info",
        "mcp__qflux-mcp__run_qfx_python",
        "mcp__qflux-mcp__reset_qfx_python_context",
        "mcp__qflux-mcp__ensure_qflux_host",
    ] {
        assert!(is_host_control_tool(tool), "{tool} 应属于宿主控制工具");
    }
    for tool in [
        "list_qflux_hosts",
        "mcp__qflux-mcp__list_qflux_hosts",
        "mcp__qflux-mcp__list_qfx_api_modules",
        "run_qfx_python_extra",
        "qflux_validate",
    ] {
        assert!(!is_host_control_tool(tool), "{tool} 不应被拦截");
    }
}

#[test]
fn advance_tool_recognizes_workspace_directories() {
    let mut wf = Workflow::default();
    assert!(!advance_tool(&mut wf, "run_command", r#"{"program":"python","args":["00_agent/grep_qfx_api.py"],"purpose":"查 03_project/p.qfx"}"#));
    assert!(!advance_tool(&mut wf, "run_command", r#"{"program":"python","args":["-c","print('03_project/p.qfx')"]}"#));
    assert_eq!(wf.stage, Stage::Idle);
    assert!(advance_tool(&mut wf, "run_command", r#"{"command":["python","01_geometry/wing.py"]}"#));
    assert_eq!(wf.stage, Stage::Geometry);
    assert!(advance_tool(&mut wf, "run_command", r#"{"command":["python","02_mesh/build.py"]}"#));
    assert_eq!(wf.stage, Stage::Mesh);
    assert!(advance_tool(&mut wf, "run_command", r#"{"command":["python","03_project/run.py"]}"#));
    assert_eq!(wf.stage, Stage::Solve);
    let mut wf = Workflow::default();
    assert!(advance_tool(&mut wf, "run_command", "{\"command\":[\"python\",\"C:\\\\case\\\\02_mesh\\\\b.py\"]}"));
    assert_eq!(wf.stage, Stage::Mesh);
    // 与环节无关的工具不改变阶段
    let mut wf = Workflow::default();
    assert!(!advance_tool(&mut wf, "write_file", "{}"));
    assert_eq!(wf.stage, Stage::Idle);
}

/// 后处理完成必须有产物或图片证据：仅列目录不置 post_done（M20）
#[test]
fn listing_existing_results_does_not_complete_post() {
    let root = std::env::temp_dir().join(format!("post-list-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(root.join("04_results")).unwrap();
    std::fs::write(root.join("04_results/old.png"), b"fixture").unwrap();
    let mut wf = Workflow::default();
    wf.reset(root.to_string_lossy().to_string());
    wf.stage = Stage::Solve;
    wf.solve_done = true;
    let before = crate::progress::snapshot(&wf.case_dir);
    super::post::finish(
        &mut wf,
        "list_files",
        r#"{"path":"04_results"}"#,
        true,
        &before,
        &[],
    );
    assert!(!wf.post_done, "列目录不能作为后处理完成证据");
    let _ = std::fs::remove_dir_all(&root);
}

/// matplotlib 等离屏渲染不再是后处理特征词：违规出图不被确认为完成（M19）
#[test]
fn matplotlib_command_does_not_complete_post() {
    let root = std::env::temp_dir().join(format!("post-mpl-{}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&root).unwrap();
    let mut wf = Workflow::default();
    wf.reset(root.to_string_lossy().to_string());
    wf.stage = Stage::Solve;
    wf.solve_done = true;
    let before = crate::progress::snapshot(&wf.case_dir);
    super::post::finish(
        &mut wf,
        "run_command",
        r#"{"program":"python","args":["matplotlib_plot.py"]}"#,
        true,
        &before,
        &[],
    );
    assert_eq!(wf.stage, Stage::Solve, "matplotlib 不应推进后处理阶段");
    assert!(!wf.post_done, "matplotlib 不能作为后处理完成证据");
    let _ = std::fs::remove_dir_all(&root);
}
