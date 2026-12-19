//! 编译内置的产物工作流；不读取用户可编辑配置，不自动重试或递归执行前序阶段。

use crate::{tools::{ToolCtx, outcome::{Artifact, ToolOutcome, ToolStatus}}, workflow::{Stage, Workflow}};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, sync::OnceLock};

// 配置与扫描上限集中定义；超限明确失败，不截断后当作通过。
const BUILTIN: &str = include_str!("workflow_config/builtin.json");
const MAX_FILES: usize = 20_000;
const MAX_DIRS: usize = 2_000;
const MAX_HISTORY_BYTES: u64 = 16 * 1024 * 1024;
static CONFIG: OnceLock<std::result::Result<WorkflowConfig, String>> = OnceLock::new();

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkflowConfig { pub stages: Vec<StageConfig>, pub passthrough_tools: Vec<String> }

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StageConfig {
    pub name: String,
    pub tools: Vec<String>,
    pub outputs: Vec<OutputSpec>,
    pub prerequisites: Vec<Prerequisite>,
    pub stage: Stage,
    pub operation: Option<String>,
    pub serial: Option<bool>,
    pub title: String,
    pub start: Transition,
    pub success: Transition,
    pub invalid: Transition,
    pub require_outputs: bool,
    pub fresh_outputs: bool,
    pub allow_existing_input: bool,
    pub post_action: bool,
    pub active_run_outputs: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct OutputSpec {
    pub path_glob: String,
    pub artifact_kind: String,
    pub require_verified: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag="type", rename_all="snake_case", deny_unknown_fields)]
pub(crate) enum Prerequisite {
    FileExists { input: InputSpec },
    ArtifactKind { path_glob: String, artifact_kind: String },
    ArtifactFresh { path_glob: String, artifact_kind: String },
    ArtifactVerified { path_glob: String, artifact_kind: String, dimension: Option<u8> },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag="source", rename_all="snake_case", deny_unknown_fields)]
pub(crate) enum InputSpec {
    Argument { name: String, directories: Vec<String>, extensions: Vec<String>, missing: String, absent: String },
    CoreCase,
    Literal { path_glob: String },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Transition {
    pub stage: Option<Stage>,
    pub geometry_done: Option<bool>, pub mesh_done: Option<bool>,
    pub solve_done: Option<bool>, pub post_done: Option<bool>,
}

impl Transition {
    pub fn apply(&self, wf: &mut Workflow) {
        if let Some(stage) = self.stage { wf.stage = stage; }
        if let Some(value) = self.geometry_done { wf.geometry_done = value; }
        if let Some(value) = self.mesh_done { wf.mesh_done = value; }
        if let Some(value) = self.solve_done { wf.solve_done = value; }
        if let Some(value) = self.post_done { wf.post_done = value; }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkflowRun {
    pub run_id: String,
    pub attempt: u32,
    pub stage_name: String,
    pub tool: String,
    pub inputs: Vec<PathBuf>,
    pub config: StageConfig,
    pub before: Vec<SavedStamp>,
    pub ready: bool,
    pub output_root: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SavedStamp { file_name: String, size: u64, sha256: String, modified: String }

fn saved_stamp(path: &Path) -> Result<SavedStamp> {
    let stamp=crate::validation::stamp(path)?;
    Ok(SavedStamp { file_name:path.file_name().context("产物没有文件名")?.to_string_lossy().into(), size:stamp.bytes, sha256:stamp.digest, modified:format!("{:?}",stamp.modified) })
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct AttemptRecord {
    run: WorkflowRun,
    status: Option<ToolStatus>,
    artifacts: Vec<Artifact>,
}

pub(crate) fn load(text: &str) -> Result<WorkflowConfig> {
    let cfg: WorkflowConfig = serde_json::from_str(text)?;
    let definitions = crate::tools::defs();
    let tools: BTreeSet<_> = definitions.iter().map(|d| d.name.as_str()).collect();
    if cfg.passthrough_tools.iter().any(|tool| !tools.contains(tool.as_str())) { bail!("未纳入工作流的工具清单包含未知工具"); }
    let mut names = BTreeSet::new();
    for stage in &cfg.stages {
        if stage.name.is_empty() || !stage.name.chars().all(|c| c.is_ascii_alphanumeric() || c=='_') || !names.insert(&stage.name) {
            bail!("阶段名称为空、非法或重复：{}", stage.name);
        }
        if stage.tools.is_empty() || stage.tools.iter().any(|tool| !tools.contains(tool.as_str())) {
            bail!("阶段 {} 包含未注册工具", stage.name);
        }
        for output in &stage.outputs { check_glob(&output.path_glob)?; }
        for prerequisite in &stage.prerequisites {
            match prerequisite {
                Prerequisite::FileExists { input: InputSpec::Argument { name, directories, .. } } => {
                    for directory in directories { check_glob(directory)?; }
                    if stage.tools.iter().any(|tool| !definitions.iter().find(|d| &d.name==tool).unwrap().parameters["properties"].get(name).is_some()) {
                        bail!("阶段 {} 引用了工具未声明的参数 {name}", stage.name);
                    }
                }
                Prerequisite::FileExists { input: InputSpec::Literal { path_glob } } |
                Prerequisite::ArtifactKind { path_glob, .. } |
                Prerequisite::ArtifactFresh { path_glob, .. } |
                Prerequisite::ArtifactVerified { path_glob, .. } => check_glob(path_glob)?,
                _ => {}
            }
        }
    }
    // 依赖从产物类型或声明的字面路径推导，不引入 StageDone 约束。
    let mut edges = vec![Vec::new(); cfg.stages.len()];
    for (consumer, stage) in cfg.stages.iter().enumerate() {
        for prerequisite in &stage.prerequisites {
            for (producer, source) in cfg.stages.iter().enumerate() {
                let depends = source.outputs.iter().any(|output| match prerequisite {
                    Prerequisite::ArtifactKind { artifact_kind, .. } |
                    Prerequisite::ArtifactFresh { artifact_kind, .. } |
                    Prerequisite::ArtifactVerified { artifact_kind, .. } => &output.artifact_kind==artifact_kind && match prerequisite { Prerequisite::ArtifactKind{path_glob,..}|Prerequisite::ArtifactFresh{path_glob,..}|Prerequisite::ArtifactVerified{path_glob,..}=>glob_overlap(&output.path_glob,path_glob),_=>false },
                    Prerequisite::FileExists { input: InputSpec::Literal { path_glob } } => glob_overlap(&output.path_glob,path_glob),
                    _ => false,
                });
                if depends && !(producer==consumer && stage.allow_existing_input) { edges[producer].push(consumer); }
            }
        }
    }
    fn visit(node: usize, edges: &[Vec<usize>], state: &mut [u8]) -> Result<()> {
        if state[node]==1 { bail!("产物依赖存在循环"); }
        if state[node]==2 { return Ok(()); }
        state[node]=1;
        for next in &edges[node] { visit(*next, edges, state)?; }
        state[node]=2;
        Ok(())
    }
    let mut state=vec![0; edges.len()];
    for i in 0..edges.len() { visit(i, &edges, &mut state)?; }
    Ok(cfg)
}

pub(crate) fn builtin() -> Result<&'static WorkflowConfig> {
    CONFIG.get_or_init(|| load(BUILTIN).map_err(|e| format!("{e:#}"))).as_ref()
        .map_err(|error| anyhow::anyhow!("内置工作流配置无效：{error}"))
}

fn check_glob(pattern: &str) -> Result<()> {
    let normalized=pattern.replace('\\', "/");
    if normalized.is_empty() || normalized.len()>512 || normalized.starts_with('/') || normalized.contains(':')
        || normalized.split('/').any(|part| part==".." || part.is_empty())
        || normalized.contains(['[',']','{','}']) {
        bail!("产物 glob 必须为案例内相对路径，仅支持 *、**、?：{pattern}");
    }
    Ok(())
}

/// 扩展名沿用原工具的不区分大小写语义；Windows 路径整体按大小写不敏感处理。
fn glob_text(text: &str) -> String {
 let text=text.replace('\\',"/");
 if cfg!(windows) { return text.to_ascii_lowercase(); }
 match text.rsplit_once('.') { Some((stem,extension))=>format!("{stem}.{}",extension.to_ascii_lowercase()),None=>text }
}
pub(crate) fn glob_matches(pattern: &str, path: &str) -> bool {
 fn matches(p: &[char], s: &[char], memo: &mut BTreeMap<(usize,usize),bool>) -> bool {
  let key=(p.len(),s.len());if let Some(value)=memo.get(&key){return *value;}
  let yes=if p.is_empty(){s.is_empty()}
   else if p.starts_with(&['*','*','/']) && matches(&p[3..],s,memo){true}
   else if p.starts_with(&['*','*']){matches(&p[2..],s,memo)||(!s.is_empty()&&matches(p,&s[1..],memo))}
   else if p[0]=='*'{matches(&p[1..],s,memo)||(!s.is_empty()&&s[0]!='/'&&matches(p,&s[1..],memo))}
   else if !s.is_empty()&&((p[0]=='?'&&s[0]!='/')||p[0]==s[0]){matches(&p[1..],&s[1..],memo)}else{false};
  memo.insert(key,yes);yes
 }
 matches(&glob_text(pattern).chars().collect::<Vec<_>>(),&glob_text(path).chars().collect::<Vec<_>>(),&mut BTreeMap::new())
}
/// 对通配语言做状态交集，避免只比较 glob 字面值漏掉范围不同的依赖环。
fn glob_overlap(a: &str,b: &str) -> bool {
 #[derive(Clone,Copy)]enum Symbol{Exact(char),Any,NonSlash}
 fn transitions(p:&[char],i:usize)->(Vec<usize>,Vec<(Symbol,usize)>){
  if i==p.len(){return(vec![],vec![]);}
  if p[i..].starts_with(&['*','*']) {
   let mut epsilon=vec![i+2];if p.get(i+2)==Some(&'/'){epsilon.push(i+3);}
   (epsilon,vec![(Symbol::Any,i)])
  }else if p[i]=='*'{(vec![i+1],vec![(Symbol::NonSlash,i)])}
  else if p[i]=='?'{(vec![],vec![(Symbol::NonSlash,i+1)])}
  else{(vec![],vec![(Symbol::Exact(p[i]),i+1)])}
 }
 fn intersects(a:Symbol,b:Symbol)->bool{match(a,b){
  (Symbol::Exact(a),Symbol::Exact(b))=>a==b,
  (Symbol::Exact(c),Symbol::NonSlash)|(Symbol::NonSlash,Symbol::Exact(c))=>c!='/',_=>true,
 }}
 let a=glob_text(a).chars().collect::<Vec<_>>();let b=glob_text(b).chars().collect::<Vec<_>>();
 let mut pending=vec![(0,0)];let mut visited=BTreeSet::new();
 while let Some((i,j))=pending.pop(){
  if !visited.insert((i,j)){continue;}if i==a.len()&&j==b.len(){return true;}
  let(ea,ta)=transitions(&a,i);let(eb,tb)=transitions(&b,j);
  pending.extend(ea.into_iter().map(|next|(next,j)));pending.extend(eb.into_iter().map(|next|(i,next)));
  for (x,next_a) in &ta {for(y,next_b)in &tb {if intersects(*x,*y){pending.push((*next_a,*next_b));}}}
 }false
}

fn files(root: &Path) -> Result<Vec<PathBuf>> {
    if !root.is_dir() { bail!("案例目录不存在：{}", root.display()); }
    let mut pending=vec![root.to_path_buf()]; let mut visited=0; let mut output=Vec::new();
    while let Some(dir)=pending.pop() {
        visited+=1;
        if visited>MAX_DIRS || output.len()>MAX_FILES { bail!("工作流产物扫描超出配置上限"); }
        for entry in std::fs::read_dir(dir)? {
            let entry=entry?; let kind=entry.file_type()?;
            if entry.path()==root.join(crate::store::DIR_AGENT) { continue; }
            if kind.is_dir() { pending.push(entry.path()); }
            else if kind.is_file() { output.push(entry.path()); }
        }
    }
    output.sort(); Ok(output)
}

fn match_files(root: &Path, pattern: &str) -> Result<Vec<PathBuf>> {
    check_glob(pattern)?;
    Ok(files(root)?.into_iter().filter(|path| glob_matches(pattern,&path.strip_prefix(root).unwrap().to_string_lossy())).collect())
}

fn resolve_input(input: &InputSpec, args: &Value, ctx: &ToolCtx) -> Result<Vec<PathBuf>> {
    use crate::tools::common::{get_str, find_first_in_dirs, paths::{case_root, resolve_path}};
    match input {
        InputSpec::Argument { name, directories, extensions, missing, absent } => {
            let path=if let Some(value)=get_str(args,name) { resolve_path(ctx,&value)? }
                else {
                    let dirs=directories.iter().map(String::as_str).collect::<Vec<_>>();
                    let exts=extensions.iter().map(String::as_str).collect::<Vec<_>>();
                    find_first_in_dirs(&case_root(ctx),&dirs,&exts).with_context(|| missing.clone())?
                };
            if !path.is_file() { bail!("{}",absent.replace("{path}",&path.display().to_string())); }
            Ok(vec![path])
        }
        InputSpec::CoreCase => {
            let project=case_root(ctx).join(crate::tools::DIR_PROJECT);
            let active=crate::run_store::active(&project)?;
            Ok(vec![crate::adapters::resolve_core_memory(&active.join(crate::adapters::CORE_SUBDIR).join("case"))?])
        }
        InputSpec::Literal { path_glob } => {
            let result=match_files(&case_root(ctx),path_glob)?;
            if result.is_empty() { bail!("前置产物不存在：{path_glob}"); }
            Ok(result)
        }
    }
}

fn history(root: &Path) -> Result<Vec<AttemptRecord>> {
    let directory=root.join(crate::store::DIR_AGENT).join("workflow/attempts");
    if !directory.exists() { return Ok(Vec::new()); }
    if !crate::tools::common::paths::real_path(&directory).starts_with(crate::tools::common::paths::real_path(root)) { bail!("工作流尝试记录目录越出当前案例"); }
    let mut records=Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let entry=entry?;
        if !entry.file_type()?.is_file() || entry.path().extension().is_none_or(|ext| ext!="json") { continue; }
        if entry.metadata()?.len()>MAX_HISTORY_BYTES { bail!("工作流尝试记录异常过大"); }
        records.push(serde_json::from_slice::<AttemptRecord>(&std::fs::read(entry.path())?).context("工作流尝试记录损坏，禁止默认放行")?);
    }
    records.sort_by(|a,b| a.run.run_id.cmp(&b.run.run_id));
    if records.len()>MAX_FILES { bail!("工作流历史记录数量超出上限"); }
    Ok(records)
}

fn write_attempt(root: &Path, record: &AttemptRecord) -> Result<()> {
    let directory=root.join(crate::store::DIR_AGENT).join("workflow/attempts");
    if !crate::tools::common::paths::real_path(&directory).starts_with(crate::tools::common::paths::real_path(root)) { bail!("工作流记录目录越出当前案例"); }
    std::fs::create_dir_all(&directory)?;
    crate::run_store::write_json(&directory.join(format!("{}.json",record.run.run_id)),&serde_json::to_value(record)?)
}

pub(crate) fn prepare(cfg: &WorkflowConfig, name: &str, args: &Value, ctx: &mut ToolCtx, outcome: &mut ToolOutcome) -> Result<()> {
    let candidates=cfg.stages.iter().filter(|s| (!s.post_action || post::post_tool(name,&args.to_string())) && s.tools.iter().any(|t| t==name)
        && s.operation.as_deref().is_none_or(|op| args["stage"].as_str()==Some(op))
        && s.serial.is_none_or(|serial| serial==crate::adapters::qflux_is_serial(ctx.cfg))).collect::<Vec<_>>();
    if candidates.is_empty() {
        if cfg.passthrough_tools.iter().any(|tool| tool==name) { return Ok(()); }
        bail!("工具 {name} 的该操作没有内置工作流声明");
    }
    if candidates.len()!=1 { bail!("工作流配置对工具 {name} 匹配了多个执行阶段"); }
    let stage=candidates[0];
    let root=crate::tools::common::paths::case_root(ctx);
    let records=history(&root)?;
    let attempt=records.iter().filter(|r| r.run.stage_name==stage.name).map(|r| r.run.attempt).max().unwrap_or(0)
        .checked_add(1).context("工作流尝试次数溢出")?;
    outcome.workflow=Some(WorkflowRun { run_id:crate::run_store::unique_id(),attempt,stage_name:stage.name.clone(),tool:name.into(),inputs:Vec::new(),config:stage.clone(),before:Vec::new(),ready:false,output_root:None });
    outcome.stage=Some(stage.stage);
    write_attempt(&root,&AttemptRecord {run:outcome.workflow.clone().unwrap(),status:None,artifacts:Vec::new()})?;
    for prerequisite in &stage.prerequisites {
        match prerequisite {
            Prerequisite::FileExists { input } => {
                outcome.workflow.as_mut().unwrap().inputs.extend(resolve_input(input,args,ctx)?);
            }
            Prerequisite::ArtifactKind { path_glob, artifact_kind } |
            Prerequisite::ArtifactFresh { path_glob, artifact_kind } |
            Prerequisite::ArtifactVerified { path_glob, artifact_kind, .. } => {
                let candidates=match_files(&root,path_glob)?;
                if candidates.is_empty() { bail!("前置产物不存在：{path_glob}"); }
                for path in candidates {
                    let relative=path.strip_prefix(&root)?.to_string_lossy().replace('\\',"/");
                    let digest=crate::validation::sha256(&path)?;
                    let mut evidence=records.iter().rev().filter(|r| r.status==Some(ToolStatus::Succeeded)).flat_map(|r| &r.artifacts).cloned().collect::<Vec<_>>();
                    // 阶段二已经保存的结构化结果也可复用；仍逐次核对实际文件哈希。
                    let runs=root.join(crate::store::DIR_AGENT).join("runs");
                    if runs.is_dir() {
                        if !crate::tools::common::paths::real_path(&runs).starts_with(crate::tools::common::paths::real_path(&root)) { bail!("历史结果目录越出当前案例"); }
                        for entry in std::fs::read_dir(&runs)? {
                            let entry=entry?; if !entry.file_type()?.is_dir() { continue; }
                            let stages=entry.path().join("stages");
                            if !stages.is_dir() { continue; }
                            for stage in std::fs::read_dir(stages)? {
                                let file=stage?.path().join("result.json");
                                if !file.is_file() { continue; }
                                if !crate::tools::common::paths::real_path(&file).starts_with(crate::tools::common::paths::real_path(&root)) { bail!("历史结果文件越出当前案例"); }
                                if file.metadata()?.len()>MAX_HISTORY_BYTES { bail!("历史结果记录异常过大"); }
                                let result:ToolOutcome=serde_json::from_slice(&std::fs::read(file)?).context("历史结构化结果损坏，未放行")?;
                                if result.status==ToolStatus::Succeeded { evidence.extend(result.artifacts); }
                            }
                        }
                    }
                    let current_size=path.metadata()?.len();
                    let proven=evidence.iter().find(|a| a.path==relative && a.kind==*artifact_kind && a.sha256==digest && a.size==current_size);
                    match prerequisite {
                        Prerequisite::ArtifactKind { .. } if proven.is_none() => bail!("产物类型缺少当前哈希的结构化证据：{relative}"),
                        Prerequisite::ArtifactFresh { .. } if !proven.is_some_and(|a| a.created_or_updated) => bail!("产物缺少新生成/更新证据：{relative}"),
                        Prerequisite::ArtifactVerified { dimension, .. } => {
                            if !matches!(artifact_kind.as_str(),"geometry"|"mesh"|"field") { bail!("现有读取器不支持该产物类型：{artifact_kind}"); }
                            let dimension=match (artifact_kind.as_str(), dimension) {
                                ("mesh",Some(value @ (2|3)))=>*value,
                                ("mesh",_)=>bail!("网格独立回读必须在内置产物声明中明确 dimension=2 或 3"),
                                _=>3, // 几何和场继续使用现有独立读取器的固定接口。
                            };
                            let mut observed=None;
                            let result=crate::validation::run_observed(ctx.cfg,&root,&path,artifact_kind,dimension,ctx.cancel,|event| (ctx.emit)(event),|event| match event {
                                crate::validation::Observation::Process(process)=>outcome.process("workflow_validation",process),
                                crate::validation::Observation::Report(report)=>observed=Some(report.clone()),
                            });
                            if let Some(report)=observed { outcome.report(&path,artifact_kind,&report,result.is_ok()); }
                            let report=result?;
                            outcome.artifact(&root,&path,artifact_kind,None,false,report["input_sha256"].as_str());
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    // 仅隔离同阶段失败尝试实际生成且未被外部修改的产物；不会回退执行其他阶段。
    if let Some(previous)=records.iter().filter(|r| r.run.stage_name==stage.name && r.status.is_some_and(|s| s!=ToolStatus::Succeeded)).max_by_key(|r| r.run.attempt) {
        for artifact in previous.artifacts.iter().filter(|a| a.created_or_updated) {
            check_glob(&artifact.path)?;
            if previous.run.run_id.is_empty() || !previous.run.run_id.chars().all(|c| c.is_ascii_alphanumeric() || c=='-') { bail!("旧尝试的 run_id 非法"); }
            if !stage.outputs.iter().any(|spec| spec.artifact_kind==artifact.kind && glob_matches(&spec.path_glob,&artifact.path)) { bail!("失败记录包含本阶段未声明的产物，拒绝移动：{}",artifact.path); }
            let path=root.join(&artifact.path);
            if !crate::tools::common::paths::real_path(&path).starts_with(crate::tools::common::paths::real_path(&root)) { bail!("待隔离产物越出当前案例"); }
            if !path.is_file() { continue; }
            if crate::validation::sha256(&path)? != artifact.sha256 { continue; } // 外部修改的文件不再属于该失败尝试。
            let destination=root.join(crate::store::DIR_AGENT).join("workflow/isolated").join(&previous.run.run_id).join(&artifact.path);
            if !crate::tools::common::paths::real_path(&destination).starts_with(crate::tools::common::paths::real_path(&root)) { bail!("失败产物隔离目录越界"); }
            std::fs::create_dir_all(destination.parent().context("隔离路径没有父目录")?)?;
            let protected=outcome.workflow.as_ref().unwrap().inputs.iter().any(|input| crate::tools::common::paths::real_path(input)==crate::tools::common::paths::real_path(&path));
            if destination.exists() {
                if crate::validation::sha256(&destination)? != artifact.sha256 { bail!("失败产物隔离副本的哈希不一致"); }
                if !protected { std::fs::remove_file(&path)?; }
            } else if protected {
                std::fs::copy(&path,&destination)?;
                if crate::validation::sha256(&destination)? != artifact.sha256 { bail!("失败产物复制期间发生变化"); }
            } else {
                std::fs::rename(&path,&destination).context("无法隔离上次失败产物，未启动重试")?;
            }
        }
    }
    // v0.1.59 A1/A2：进入 Solve 前强制预检与重跑额度检查；未通过时不启动求解。
    if name=="qflux_run" && stage.operation.as_deref()==Some("solve") {
        crate::precheck::solve_gate(&root,ctx.cfg).map_err(|error| anyhow::anyhow!("{error:#}"))?;
    }
    let output_root=if stage.active_run_outputs { crate::run_store::active(&root.join(crate::tools::DIR_PROJECT))? } else {root.clone()};
    outcome.workflow.as_mut().unwrap().output_root=Some(output_root.clone());
    for path in files(&output_root)? {
        let relative=path.strip_prefix(&root)?.to_string_lossy();
        if stage.outputs.iter().any(|output| glob_matches(&output.path_glob,&relative)) && path.metadata()?.len()>0 {
            outcome.workflow.as_mut().unwrap().before.push(saved_stamp(&path)?);
        }
    }
    outcome.workflow.as_mut().unwrap().ready=true;
    write_attempt(&root,&AttemptRecord {run:outcome.workflow.clone().unwrap(),status:None,artifacts:Vec::new()})?;
    Ok(())
}

fn selected(outcome: &ToolOutcome) -> Result<&StageConfig> {
    Ok(&outcome.workflow.as_ref().context("该工具未绑定内置工作流阶段")?.config)
}

pub(crate) fn input(outcome: &ToolOutcome) -> Result<PathBuf> {
    outcome.workflow.as_ref().and_then(|r| r.inputs.first()).cloned().context("工作流未提供已校验的输入产物")
}

pub(crate) fn start(wf: &mut Workflow, outcome: &ToolOutcome) -> Result<Stage> {
    let stage=selected(outcome)?; stage.start.apply(wf); Ok(stage.stage)
}

pub(crate) fn finish(ctx: &mut ToolCtx, outcome: &mut ToolOutcome) -> Result<()> {
    let Some(run)=outcome.workflow.clone() else { return Ok(()); };
    let stage=run.config.clone();
    let root=crate::tools::common::paths::case_root(ctx);
    // 失败进程也可能留下部分文件；只收集配置声明的输出，隔离时不会误动其他文件。
    for path in if run.ready { files(run.output_root.as_deref().context("尝试缺少输出范围记录")?)? } else { Vec::new() } {
        let relative=path.strip_prefix(&root)?.to_string_lossy().replace('\\',"/");
        if path.metadata()?.len()==0 || outcome.artifacts.iter().any(|a| a.path==relative) { continue; }
        if let Some(spec)=stage.outputs.iter().find(|spec| glob_matches(&spec.path_glob,&relative)) {
            let stamp=saved_stamp(&path)?;
            let fresh=!run.before.iter().any(|old| old.file_name==stamp.file_name && old.size==stamp.size && old.sha256==stamp.sha256 && old.modified==stamp.modified);
            let digest=if spec.artifact_kind=="post_result" && crate::progress::result_file(&path) { Some(stamp.sha256.as_str()) } else { None };
            outcome.artifact(&root,&path,&spec.artifact_kind,Some(stage.stage),fresh,digest);
        }
    }
    let acceptance=(|| -> Result<()> {
    if outcome.status==ToolStatus::Succeeded && stage.require_outputs {
        let kinds=stage.outputs.iter().map(|o| o.artifact_kind.as_str()).collect::<BTreeSet<_>>();
        for kind in kinds {
            let matched=outcome.artifacts.iter().any(|artifact| artifact.kind==kind
                && (!stage.fresh_outputs || artifact.created_or_updated)
                && stage.outputs.iter().any(|spec| spec.artifact_kind==kind && glob_matches(&spec.path_glob,&artifact.path) && (!spec.require_verified || artifact.verified)));
            if !matched { bail!("阶段 {} 缺少满足新鲜度/回读要求的 {kind} 产物",stage.name); }
        }
    }
    Ok(())
    })();
    if let Err(error)=acceptance {
        let reason=format!("工作流产物验收失败：{error:#}");
        outcome.status=ToolStatus::Failed; outcome.error=Some(reason.clone());
        outcome.message.push_str(&format!("\n{reason}")); stage.invalid.apply(ctx.wf);
    } else if outcome.status==ToolStatus::Succeeded && !stage.post_action {
        stage.success.apply(ctx.wf);
        // A2：求解成功即清除失败诊断的重跑额度，避免阻断后续正常重算。
        if stage.operation.as_deref()==Some("solve") { crate::diagnosis::clear(&root); }
    }
    write_attempt(&root,&AttemptRecord {run,status:Some(outcome.status),artifacts:outcome.artifacts.clone()})
}

pub(crate) fn invalidate(wf: &mut Workflow, outcome: &ToolOutcome) {
    if let Ok(stage)=selected(outcome) { stage.invalid.apply(wf); }
}

#[cfg(test)]
mod tests;

/// 求解器保留数值核验；阶段和四环节标志由已选择的配置统一映射。
pub(crate) fn verified_result(wf: &mut Workflow, outcome: &ToolOutcome, passed: bool) -> Result<()> {
 let stage=selected(outcome)?;
 if passed { stage.success.apply(wf); } else { stage.invalid.apply(wf); }
 Ok(())
}
pub(crate) fn solve_result(wf: &mut Workflow, passed: bool) -> Result<()> {
 let stage=builtin()?.stages.iter().find(|s|s.operation.as_deref()==Some("solve")).context("内置求解阶段缺失")?;
 if passed { stage.success.apply(wf); } else { stage.invalid.apply(wf); }
 Ok(())
}
pub(crate) fn execution(outcome: &ToolOutcome) -> Result<(String,Stage)> {
 let stage=selected(outcome)?; Ok((stage.title.clone(),stage.stage))
}

pub(crate) mod post;

// 通用命令的显示阶段识别保持原有优先级，不作为产物通过证据。
// 路径统一为 / 分隔后，先看软件/工具关键字，再看 01_geometry、02_mesh 等目录。
fn infer_stage(program: &str, args: &[String]) -> Option<Stage> {
    let joined = format!("{} {}", program, args.join(" ")).replace('\\', "/").to_lowercase();
    let stage = if joined.contains("gmsh") {
        Stage::Mesh
    } else if joined.contains("freecad") || joined.contains(".fcmacro") {
        Stage::Geometry
    } else if joined.contains("qsolver") || joined.contains("qcore") {
        Stage::Solve
    } else if joined.contains("uitocore") {
        Stage::Preprocess
    } else if joined.contains("partition") {
        Stage::Partition
    } else if joined.contains("recombine") {
        Stage::Solve
    } else if joined.contains("04_results/") {
        Stage::Post
    } else if joined.contains("02_mesh/") || joined.contains("mesh.py") || joined.contains("mesh.geo") {
        Stage::Mesh
    } else if joined.contains("01_geometry/") || joined.contains("geometry.py") || joined.contains("geo.py") {
        Stage::Geometry
    } else if joined.contains("03_project/") || joined.contains("solve.py") || joined.contains(".qfx") {
        Stage::Solve
    } else {
        return None;
    };
    Some(stage)
}
fn stage_rank(s: Stage) -> u8 {
    match s {
        Stage::Idle => 0,
        Stage::Geometry => 1,
        Stage::Mesh => 2,
        Stage::Preprocess | Stage::Partition | Stage::Solve => 3,
        Stage::Post => 4,
        Stage::Done => 5,
        Stage::Failed => 0,
    }
}
pub(crate) fn advance_command(wf: &mut Workflow, program: &str, args: &[String]) {
 if let Some(stage)=infer_stage(program,args) { if stage_rank(wf.stage)<stage_rank(stage) { wf.stage=stage; } }
}

/// 按当前正在使用的工具推断所处环节（无论该工具走内置实现还是 MCP）。
/// 只允许向前推进，重跑前序环节不会把阶段条退回去；返回是否真的发生了变化。
pub(crate) fn advance_tool(wf: &mut Workflow, tool: &str, arguments: &str) -> bool {
    let name = tool.strip_prefix("mcp__").unwrap_or(tool).to_lowercase();
    let stage = match name.as_str() {
        "run_geometry" => Some(Stage::Geometry),
        "run_mesh" => Some(Stage::Mesh),
        // 只推断程序与文件参数，不把内联文本、用途、API 名等当成阶段证据。
        "run_command" => {
            let parsed = serde_json::from_str::<Value>(arguments).unwrap_or_default();
            let mut parts = Vec::new();
            if let Some(program) = parsed["program"].as_str() {
                parts.push(program.to_owned());
            }
            let raw = parsed.get("args").unwrap_or(&parsed["command"]);
            if let Some(text) = raw.as_str() {
                parts.extend(crate::adapters::split_args(text));
            } else if let Some(args) = raw.as_array() {
                parts.extend(args.iter().filter_map(Value::as_str).map(str::to_owned));
            }
            if parts.iter().any(|s| matches!(s.as_str(), "-c" | "-m" | "--eval")) {
                None
            } else {
                infer_stage("", &parts)
            }
        }
        // 只有真正发起 QFLUX 计算的调用才代表进入求解环节。
        // 宿主绑定、宿主查询、API 列表等只读/控制工具不得推进阶段，
        // 否则宽泛的 contains("qflux") 会让门禁被自己的调用绕过。
        _ if is_qflux_compute_tool(&name) => Some(Stage::Solve),
        _ => None,
    };
    match stage {
        Some(next) if stage_rank(wf.stage) < stage_rank(next) => {
            wf.stage = next;
            true
        }
        _ => false,
    }
}

/// 会拉起、绑定或直接操作 QFLUX 宿主的工具白名单（精确匹配工具名或 `...__<名称>` 后缀）。
///
/// 该清单是代码层门禁的唯一判定依据：几何建模、网格划分阶段既不下发这些工具，
/// 也会在调用入口直接拒绝。`list_qflux_hosts` 等只读查询不在其中，不会被拦截。
///
/// `ensure_qflux_host` 虽名义上是“确保宿主存在”，实际会拉起 GUI 并在多宿主时
/// 返回“请调用 select_qflux_host”。若不下发选择工具却保留它，模型会收到指向
/// 不可见工具的死胡同提示，因此一并纳入门禁。
pub(crate) const HOST_CONTROL_TOOLS: [&str; 6] = [
    "select_qflux_host",
    "get_qflux_host_info",
    "run_qfx_python",
    "reset_qfx_python_context",
    "qflux_execute",
    "ensure_qflux_host",
];

/// 判断工具是否属于宿主控制白名单；兼容 MCP 前缀（如 `mcp__qflux-mcp__select_qflux_host`）。
pub(crate) fn is_host_control_tool(name: &str) -> bool {
    let name = name.trim().to_lowercase();
    HOST_CONTROL_TOOLS
        .iter()
        .any(|tool| name == *tool || name.ends_with(&format!("__{tool}")))
}

/// 判断工具是否真正发起 QFLUX 计算（决定是否把阶段推进到求解）。
/// 只认精确名或 `...__<名称>` 后缀，不再用 contains 兜底：
/// 宽泛匹配会让任意名字含关键字的调用先把阶段推进到求解，从而绕过宿主门禁。
fn is_qflux_compute_tool(name: &str) -> bool {
    ["qflux_execute", "qflux_run", "run_qfx_python"]
        .iter()
        .any(|tool| name == *tool || name.ends_with(&format!("__{tool}")))
}
