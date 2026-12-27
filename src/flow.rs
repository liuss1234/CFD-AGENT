//! One local operator contract. Never infer execution authority from a file or a tool call.
use crate::{tools::common::paths::real_path, validation::sha256};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
mod adapters;
pub(crate) mod mission;
pub(crate) mod preview;
mod review;
pub(crate) use review::resume;
const RESUME: &str = "00_agent/flow/resume.json";
#[cfg(test)]
mod tests;

const ID: &str = "flow05";
const STORE: &str = "00_agent/flow";
const REQUEST: &str = "00_agent/flow/request.json";
const SEAL: &str = "00_agent/flow/verified.json";
const REPORT: &str = "04_results/report.json";
const SETUP: &str = "03_project/model.setup.json";
pub(crate) const GATE: &str = "00_agent/flow/precheck.json";
const FAILURE: &str = "00_agent/flow/failure.json";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Solver {
    Qflux,
    Star,
}
impl Solver {
    fn recognize(p: &Path) -> Option<Self> {
        let ext = p.extension()?.to_str()?;
        if ext.eq_ignore_ascii_case("qfx") {
            Some(Self::Qflux)
        } else if ext.eq_ignore_ascii_case("sim") {
            Some(Self::Star)
        } else {
            None
        }
    }
    fn source(self) -> &'static str {
        match self {
            Self::Qflux => "03_project/model.qfx",
            Self::Star => "03_project/model.sim",
        }
    }
    fn limit(self) -> u32 {
        match self {
            Self::Qflux => 8,
            Self::Star => crate::star::MAX_STEPS,
        }
    }
    fn schema(self) -> u8 {
        match self {
            Self::Qflux => 2,
            Self::Star => 1,
        }
    }
    fn stages(self, schema: u8) -> &'static [&'static str] {
        match self {
            Self::Qflux if schema == 2 => &[
                "freeze_input",
                "native_setup",
                "isolate_outputs",
                "precheck",
                "solve",
                "reopen_dat",
                "verify",
                "report",
            ],
            Self::Qflux => &[
                "freeze_input",
                "native_setup",
                "precheck",
                "solve",
                "reopen_dat",
                "verify",
                "report",
            ],
            Self::Star => &[
                "freeze_input",
                "check_version",
                "solve",
                "reopen_sim",
                "verify",
                "report",
            ],
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema: u8,
    root: PathBuf,
    solver: Solver,
    input_sha256: String,
    limit: u32,
}

impl Request {
    // v1 receipts predate native Save As; their frozen input was also the launch QFX.
    fn frozen(&self) -> &'static str {
        if self.schema == 2 {
            adapters::FROZEN
        } else {
            self.solver.source()
        }
    }
}

fn local(p: &Path) -> Result<()> {
    let s = p.to_str().context("路径无法表示")?;
    ensure!(
        p.is_absolute()
            && !s.starts_with("\\\\")
            && !s.starts_with("//")
            && !p
                .components()
                .any(|x| matches!(x, std::path::Component::ParentDir))
            && real_path(p) == p,
        "仅支持未重定向的本机绝对路径"
    );
    Ok(())
}
fn present(p: &Path) -> Result<bool> {
    match p.symlink_metadata() {
        Ok(m) => {
            ensure!(!m.is_symlink() && real_path(p) == p, "路径被重定向");
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn file(p: &Path) -> Result<()> {
    ensure!(
        present(p)? && p.is_file() && p.metadata()?.len() > 0,
        "缺少非空原件或路径异常"
    );
    Ok(())
}
fn digest(p: &Path) -> Result<String> {
    file(p)?;
    sha256(p)
}
fn read(p: &Path) -> Result<Value> {
    file(p)?;
    let mut bytes = Vec::new();
    File::open(p)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 1024 * 1024, "回执过大");
    Ok(serde_json::from_slice(&bytes)?)
}
// Compare generated projections in their canonical wire format. Parsing a serialized
// floating-point residual again can change its least significant bit. No tolerance here.
fn identical(p: &Path, v: &impl Serialize) -> Result<bool> {
    file(p)?;
    let expected = serde_json::to_vec_pretty(v)?;
    let mut bytes = Vec::new();
    File::open(p)?
        .take(expected.len() as u64 + 1)
        .read_to_end(&mut bytes)?;
    Ok(bytes == expected)
}
// Publish a fully flushed file without replacing an existing (possibly conflicting) receipt.
fn publish(p: &Path, v: &impl Serialize) -> Result<()> {
    publish_bytes(p, &serde_json::to_vec_pretty(v)?)
}
fn publish_bytes(p: &Path, bytes: &[u8]) -> Result<()> {
    let dir = p.parent().context("缺少输出目录")?;
    local(dir)?;
    ensure!(dir.is_dir() && !present(p)?, "已有记录，拒绝覆盖");
    let tmp = dir.join(format!(".flow-{}.tmp", crate::run_store::unique_id()));
    let mut f = File::create_new(&tmp)?;
    let result = (|| -> Result<()> {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::hard_link(&tmp, p).context("无法独占发布，请检查 NTFS 和目标文件")?;
        Ok(())
    })();
    let _ = fs::remove_file(tmp);
    result
}
fn copy(source: &Path, dest: &Path, expected: &str) -> Result<()> {
    file(source)?;
    let mut out = File::create_new(dest)?;
    std::io::copy(&mut File::open(source)?, &mut out)?;
    out.sync_all()?;
    drop(out);
    ensure!(digest(dest)? == expected, "工程副本指纹不符");
    Ok(())
}

fn candidates(input: &Path) -> Result<Vec<PathBuf>> {
    local(input)?;
    if input.is_file() {
        file(input)?;
        return Ok(if Solver::recognize(input).is_some() {
            vec![input.to_owned()]
        } else {
            vec![]
        });
    }
    ensure!(input.is_dir(), "请选择已有本机工程或案例目录");
    let mut files = vec![];
    // Do not descend into job directories, logs, history or arbitrary archive trees.
    for dir in [input.to_owned(), input.join("03_project")] {
        if !present(&dir)? {
            continue;
        }
        for (n, entry) in fs::read_dir(dir)?.enumerate() {
            ensure!(n < 1024, "目录条目过多，请明确选择工程");
            let path = entry?.path();
            if Solver::recognize(&path).is_some() {
                file(&path)?;
                files.push(path)
            }
        }
    }
    Ok(files)
}
fn decision(state: &str, stage: &str, action: &str, next: &str) -> Value {
    json!({"schema":1,"workflow_state":state,"stage":stage,"action":action,"next":next,
        "auto_resubmit":false,"convergence_verified":false,"read_only":true,"field_verified":false})
}
fn has_existing_outputs(input: &Path) -> Result<bool> {
    for dir in [input.to_owned(), input.join("03_project")] {
        if !present(&dir)? {
            continue;
        }
        for (index, entry) in fs::read_dir(dir)?.enumerate() {
            ensure!(index < 1024, "目录项目过多");
            if entry?
                .path()
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("dat"))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}
fn inspect_inner(input: &Path) -> Result<Value> {
    local(input)?;
    if input.is_dir() {
        if let Some(status) = mission::status(input)? {
            return Ok(status);
        }
    }
    if input.is_dir() && present(&input.join(STORE))? {
        return review::inspect(input, false);
    }
    let paths = candidates(input)?;
    let mut v = match paths.as_slice() {
        [] => decision(
            "blocked",
            "discovery",
            "supply_project",
            "未找到直接可用的 QFX 或 SIM。先完成建模设置；不把网格或末场当工程。",
        ),
        [src] => {
            if input.is_dir()
                && (has_existing_outputs(input)?
                    || [
                        "03_project/qflux_runs",
                        "03_project/star_runs",
                        "03_project/active_run.json",
                        "00_agent/precheck",
                    ]
                    .iter()
                    .any(|p| input.join(p).symlink_metadata().is_ok()))
            {
                return Ok(decision(
                    "blocked",
                    "discovery",
                    "inspect_history",
                    "发现已有执行或预检记录，先在任务页核查。不会自动重投或复用旧目录。",
                ));
            }
            let solver = Solver::recognize(src).context("未知格式")?;
            let mut v=decision("ready","discovery","request_confirmation",match solver {
                Solver::Qflux=>"只读识别到 QFX。授权后在新案例回读网格和边界、生成设置并预检；仅支持单区定常等温层流。",
                Solver::Star=>"只读识别到 SIM。确认可信、自包含、定常且已设置网格物理后，在新案例求解并独立重开。"});
            v["solver"] = json!(solver);
            v["input_sha256"] = json!(digest(src)?);
            v["plan"] = json!(solver.stages(solver.schema()));
            v["input"] = json!(src);
            v["limit_unit"] = json!(if solver == Solver::Qflux {
                "cores"
            } else {
                "additional_steps"
            });
            v
        }
        _ => decision(
            "blocked",
            "discovery",
            "choose_input",
            "发现多个候选工程。请按工况选定一个可信原始工程；不按时间、文件名或求解器偏好猜测。",
        ),
    };
    v["candidates"] = json!(paths.len());
    Ok(v)
}

pub(crate) fn inspect(input: &Path) -> Value {
    inspect_inner(input).unwrap_or_else(|_| {
        decision(
            "blocked",
            "evidence",
            "check_integrity",
            "无法安全核验目录、任务身份、原件或回执。请保留现场检查证据，不覆盖、不重投。",
        )
    })
}
pub(crate) fn assistant(case: &str, args: &Value) -> Result<String> {
    ensure!(
        args.as_object().is_some_and(|m| m.is_empty()) && Path::new(case).is_dir(),
        "只读检查仅限当前案例，不接受参数"
    );
    let mut v = inspect(Path::new(case));
    // Do not pass paths, native labels, process logs or a confirmation token to the model.
    v.as_object_mut().unwrap().retain(|k, _| {
        matches!(
            k.as_str(),
            "solver"
                | "stage"
                | "plan"
                | "action"
                | "next"
                | "workflow_state"
                | "field_verified"
                | "convergence_verified"
                | "auto_resubmit"
                | "read_only"
                | "iteration"
                | "cells"
                | "native_precheck_warning"
                | "finish_reason"
                | "candidates"
        )
    });
    Ok(v.to_string())
}

pub(crate) fn run(
    input: &Path,
    root: &Path,
    install: &Path,
    limit: u32,
    expected: &str,
) -> Result<Value> {
    run_checked(input, root, install, limit, expected, None)
}
fn run_checked(
    input: &Path,
    root: &Path,
    install: &Path,
    limit: u32,
    expected: &str,
    contract: Option<&Value>,
) -> Result<Value> {
    let plan = inspect_inner(input)?;
    ensure!(
        plan["workflow_state"] == "ready" && plan["input_sha256"] == expected,
        "输入选择或指纹已变，需重新检查"
    );
    let src = Path::new(plan["input"].as_str().context("缺少输入")?);
    let solver: Solver = serde_json::from_value(plan["solver"].clone())?;
    ensure!(
        (1..=solver.limit()).contains(&limit),
        "核数或新增步数不在许可范围"
    );
    local(root)?;
    local(install)?;
    ensure!(
        !present(root)?
            && root.parent().is_some_and(Path::is_dir)
            && !root.starts_with(install)
            && !(input.is_dir() && root.starts_with(input)),
        "请指定原案和安装目录外、父目录存在的全新路径。已有目录只允许核查。"
    );
    solver.validate_install(install)?;
    fs::create_dir(root).context("案例已占用，无法重复提交")?;
    for sub in ["00_agent", STORE, "03_project", "04_results"] {
        fs::create_dir(root.join(sub))?;
    }
    let req = Request {
        schema: solver.schema(),
        root: root.into(),
        solver,
        limit,
        input_sha256: expected.into(),
    };
    publish(&root.join(REQUEST), &req)?;
    if solver == Solver::Qflux {
        fs::create_dir(root.join(STORE).join("prepare"))?;
    }
    copy(src, &root.join(req.frozen()), expected)?;
    let mut stage = "prepare";
    let outcome = (|| -> Result<()> {
        req.execute(install, &mut stage, contract)?;
        stage = "verify";
        ensure!(digest(src)? == expected, "原件在运行时发生变化");
        let proof = req.evidence()?;
        publish(&root.join(SEAL), &proof)?;
        Ok(())
    })();
    if let Err(_error) = outcome {
        // Never serialize native/OS error text (potential host, paths or license details).
        publish(&root.join(FAILURE), &json!({"stage":stage}))?;
        let mut v = review::inspect(root, false)?;
        v["read_only"] = json!(false);
        return Ok(v);
    }
    let mut result = review::inspect(root, true)?;
    if let Some(created) = result.as_object_mut().unwrap().remove("restored") {
        result["created"] = created;
    }
    result["action"] = json!("view_result");
    result["read_only"] = json!(false);
    Ok(result)
}
pub(crate) fn recover(root: &Path) -> Result<Value> {
    local(root)?;
    let v = review::inspect(root, false)?;
    ensure!(
        matches!(
            v["action"].as_str(),
            Some("restore_derived" | "view_result")
        ),
        "仅允许补建已封存任务缺失的派生文件"
    );
    review::inspect(root, true)
}

pub(crate) fn cli(args: &[OsString]) -> i32 {
    let result = (|| -> Result<Value> {
        match args{
        [op] if op=="experience"=>mission::inventory(None),
        [op,issue] if op=="experience"=>mission::inventory(Some(issue.to_str().context("检索编码无效")?)),
        [op] if op=="model"=>mission::health(),
        [op,input,out,text] if op=="plan"=>mission::plan(Path::new(input),Path::new(out),text.to_str().context("需求编码无效")?),
        [op,out,install,n,token] if op=="execute"=>mission::execute(Path::new(out),Path::new(install),n.to_str().unwrap_or_default().parse()?,token.to_str().unwrap_or_default()),
        [op,out] if op=="verify" || op=="heal"=>mission::verify(Path::new(out),op=="heal"),
        [op,p] if op=="inspect"=>Ok(inspect(Path::new(p))),
        [op,p] if op=="repair"=>recover(Path::new(p)),
        [op,p,install] if op=="resume"=>resume(Path::new(p),Path::new(install)),
        [op,input,out,install,n,sha] if op=="run"=>run(Path::new(input),Path::new(out),Path::new(install),n.to_str().unwrap_or_default().parse()?,sha.to_str().unwrap_or_default()),
        _=>bail!("--flow experience [问题码] | --flow model | --flow plan 工程 任务新目录 脱敏需求 | --flow execute 任务目录 安装目录 核数或新增步数 计划SHA256 | --flow verify/全流程复核 或 heal/仅补报告 任务目录 | --flow inspect 路径 | --flow run 输入 新目录 安装路径 核数或新增步数 输入SHA256 | --flow repair 结果目录 | --flow resume 结果目录 安装目录"),
    }
    })();
    match result {
        Ok(v) => {
            println!("{v}");
            if matches!(
                v["workflow_state"].as_str(),
                Some("completed" | "ready" | "repairable")
            ) {
                0
            } else {
                2
            }
        }
        Err(e) => {
            let mut v = decision(
                "blocked",
                "guard",
                "check_receipts",
                "核对输入和任务现场，勿重复提交。",
            );
            v["error"] = json!(e.to_string());
            println!("{v}");
            2
        }
    }
}
