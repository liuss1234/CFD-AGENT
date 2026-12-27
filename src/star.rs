//! Local STAR-CCM+ only. A desktop confirmation / explicit CLI request is the only
//! entry for execution. Model tools and external-case browsing are read-only.
use crate::{
    task_view::{self, Acceptance, Execution, Origin, Task},
    tools::common::paths::real_path,
    validation::sha256,
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

mod evidence;
pub(crate) mod fan;
#[cfg(test)]
mod tests;
const MACRO: &str = include_str!("star/LocalStar.java");
const RUNS: &str = "03_project/star_runs";
pub(crate) const MAX_STEPS: u32 = 1000;
const READ_LIMIT: u64 = 1024 * 1024;
const VERIFIED: &str =
    "STAR 独立重开末场：网格、步号、压力和速度场采样及所导出的报告一致；不等于数值收敛或物理精度。";
const INCOMPLETE: &str = "上次观察：已申请本机 STAR 求解，尚无完整回执。先核对进程与证据，勿重投。";
const CONFLICT: &str =
    "STAR 任务目录、输入、末场、步数或重读回执不一致。保留原件，核对指纹，勿重投。";

pub(crate) fn valid_id(id: &str) -> bool {
    id.len() <= 64
        && task_view::public_label(id)
        && id
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || matches!(x, b'-' | b'_'))
}
fn local(path: &Path) -> bool {
    path.is_absolute()
        && !path.to_string_lossy().starts_with("\\\\")
        && !path.to_string_lossy().starts_with("//")
}
pub(crate) fn executable(path: &Path) -> Result<PathBuf> {
    ensure!(local(path), "请选择本机 STAR 的绝对路径");
    let mut list = vec![];
    if path.is_file() {
        list.push(path.to_owned());
    } else if path.is_dir() {
        let direct = path.join("starccm+.exe");
        if direct.is_file() {
            list.push(direct)
        } else {
            // Only two levels under the platform directory, never a general PATH/recursive search.
            for platform in [
                path.join("star/lib/win64"),
                path.join("lib/win64"),
                path.join("../lib/win64"),
            ] {
                let Ok(dirs) = fs::read_dir(platform) else {
                    continue;
                };
                for dir in dirs.flatten() {
                    let p = dir.path().join("lib/starccm+.exe");
                    if p.is_file() {
                        list.push(p)
                    }
                }
            }
        }
    }
    let mut list: Vec<_> = list.iter().map(|p| real_path(p)).collect();
    list.sort();
    list.dedup();
    let [exe] = list.as_slice() else {
        bail!("找不到唯一的入口，请直接选择安装目录下的 starccm+.exe")
    };
    ensure!(
        local(exe)
            && exe
                .file_name()
                .is_some_and(|s| s.eq_ignore_ascii_case("starccm+.exe"))
            && exe
                .ancestors()
                .nth(5)
                .is_some_and(|root| root.join("bin/starccm+.bat").is_file()
                    && root.join("lib/java").is_dir()),
        "请选择 Siemens STAR 安装树内的 starccm+.exe"
    );
    Ok(exe.clone())
}
fn command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c.stdin(Stdio::null());
    c
}
fn version(exe: &Path) -> Result<String> {
    let out = command(exe)
        .current_dir(exe.parent().context("安装路径无效")?)
        .arg("-version")
        .output()?;
    ensure!(out.status.success(), "STAR 版本查询失败");
    let raw = String::from_utf8_lossy(&out.stdout).to_string()
        + "\n"
        + &String::from_utf8_lossy(&out.stderr);
    let line = raw
        .lines()
        .find(|l| l.starts_with("Simcenter STAR-CCM+ ") && l.contains(" Build "))
        .context("无法确认 STAR 版本")?;
    ensure!(task_view::public_label(line), "版本字符串异常");
    Ok(line.to_owned())
}
fn write(dir: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let mut f = File::create_new(dir.join(name))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
fn regular(path: &Path) -> Result<()> {
    ensure!(
        real_path(path) == path && path.symlink_metadata()?.is_file() && path.metadata()?.len() > 0,
        "缺少工程或证据文件，或路径不安全"
    );
    Ok(())
}
fn text(dir: &Path, name: &str) -> Result<String> {
    let p = dir.join(name);
    regular(&p)?;
    let mut text = String::new();
    File::open(&p)?
        .take(READ_LIMIT + 1)
        .read_to_string(&mut text)?;
    ensure!(text.len() as u64 <= READ_LIMIT, "STAR 证据文件过大");
    Ok(text)
}
fn digest(dir: &Path, name: &str) -> Result<String> {
    let path = dir.join(name);
    regular(&path)?;
    sha256(&path)
}
fn dirs(root: &Path) -> Result<PathBuf> {
    let mut p = root.to_owned();
    for part in ["03_project", "star_runs"] {
        p.push(part);
        if !p.try_exists()? {
            fs::create_dir(&p)?;
        }
        ensure!(
            p.symlink_metadata()?.is_dir() && real_path(&p) == p,
            "工程输出路径异常"
        );
    }
    Ok(p)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Problem {
    License,
    Setup,
    Steps,
    Native,
    Reopen,
    Integrity,
}
impl Problem {
    fn reason(self) -> &'static str {
        match self {
            Self::License => "STAR 未取得所需许可。检查本机许可证及并发占用；没有自动重试。",
            Self::Setup => {
                "STAR 工程缺少区域、定常连续体或流场。请先在原生软件核对网格、物理模型和边界。"
            }
            Self::Steps => "STAR 未推进指定步数。核对停止准则、发散与原有迭代数，不自动续算。",
            Self::Native => {
                "STAR 求解进程或宏未正常完成。检查工程版本、依赖与资源，先核查进程，勿重投。"
            }
            Self::Reopen => {
                "STAR 末场独立回读未完成。保留已生成的 SIM，核查许可和末场，不重跑求解。"
            }
            Self::Integrity => CONFLICT,
        }
    }
}
fn problem(log: &str, read: bool) -> Problem {
    if read {
        return Problem::Reopen;
    }
    if ["NEED_FLOW_FIELDS", "NEED_STEADY_CONTINUUM", "NO_REGIONS"]
        .iter()
        .any(|s| log.contains(s))
    {
        return Problem::Setup;
    }
    if log.contains("STEP_MISMATCH") {
        return Problem::Steps;
    }
    let log = log.to_ascii_lowercase();
    if [
        "license checkout failed",
        "cannot check out",
        "unable to checkout",
        "license manager error",
        "no licenses available",
        "许可证签出失败",
        "未能签出",
    ]
    .iter()
    .any(|s| log.contains(s))
    {
        Problem::License
    } else {
        Problem::Native
    }
}
fn batch(exe: &Path, dir: &Path, steps: u32) -> Result<(), Problem> {
    let read = steps == 0;
    let macro_source = MACRO.replace("STEPS = 0;", &format!("STEPS = {steps};"));
    write(dir, "LocalStar.java", macro_source.as_bytes()).map_err(|_| Problem::Integrity)?;
    // No shell, user macro, attach, retry or extra options. Do not save vendor
    // console output: it can contain license server and session information.
    let out = command(exe)
        .current_dir(dir)
        .args([
            "-np",
            "1",
            "-noretry",
            "-batch",
            "LocalStar.java",
            if read { "terminal.sim" } else { "source.sim" },
        ])
        .output()
        .map_err(|_| {
            if read {
                Problem::Reopen
            } else {
                Problem::Native
            }
        })?;
    let log = String::from_utf8_lossy(&out.stdout).to_string()
        + "\n"
        + &String::from_utf8_lossy(&out.stderr);
    if !out.status.success()
        || !log.lines().any(|l| l.trim() == "LOCAL_STAR_COMPLETE")
        || problem(&log, read) == Problem::License
    {
        return Err(problem(&log, read));
    }
    Ok(())
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    schema: u8,
    directory: PathBuf,
    id: String,
    steps: u32,
    version: String,
    input_sha256: String,
    submitted: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proof {
    request: String,
    terminal: String,
    solve: String,
    readback: String,
    ended: String,
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}
fn compute(exe: &Path, dir: &Path, req: &Request, src: &Path) -> Result<(), Problem> {
    let verify = |v: anyhow::Result<String>| v.map_err(|_| Problem::Integrity);
    let request = verify(digest(dir, "request.json"))?;
    batch(exe, dir, req.steps)?;
    let terminal = verify(digest(dir, "terminal.sim"))?;
    let solve = verify(digest(dir, "solve.tsv"))?;
    if terminal == req.input_sha256
        || verify(digest(dir, "source.sim"))? != req.input_sha256
        || verify(sha256(src))? != req.input_sha256
    {
        return Err(Problem::Integrity);
    }
    let rd = dir.join("reopen");
    fs::create_dir(&rd).map_err(|_| Problem::Integrity)?;
    fs::copy(dir.join("terminal.sim"), rd.join("terminal.sim")).map_err(|_| Problem::Integrity)?;
    if verify(digest(&rd, "terminal.sim"))? != terminal {
        return Err(Problem::Integrity);
    }
    batch(exe, &rd, 0)?;
    let proof = Proof {
        request,
        terminal,
        solve,
        readback: verify(digest(&rd, "readback.tsv"))?,
        ended: now(),
    };
    evidence::check(dir, req, &proof).map_err(|_| Problem::Integrity)?;
    write(
        dir,
        "verified.json",
        &serde_json::to_vec_pretty(&proof).map_err(|_| Problem::Integrity)?,
    )
    .map_err(|_| Problem::Integrity)
}
pub(crate) fn run(install: &Path, root: &Path, id: &str, src: &Path, steps: u32) -> Result<Value> {
    ensure!(
        valid_id(id) && (1..=MAX_STEPS).contains(&steps),
        "任务号限 1–64 个字母、数字、-、_；步数限 1–1000"
    );
    ensure!(
        local(root)
            && root.is_dir()
            && local(src)
            && src
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("sim")),
        "需要本机案例根目录和受信任的 .sim 绝对路径"
    );
    let root = real_path(root);
    let src = real_path(src);
    regular(&src)?;
    ensure!(
        local(&root)
            && local(&src)
            && src
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("sim")),
        "不接受远程或重定向到其他类型的输入"
    );
    let exe = executable(install)?;
    let version = version(&exe)?;
    let dir = dirs(&root)?.join(format!("job-{id}"));
    fs::create_dir(&dir).context("任务号已占用或无法建目录，不覆盖、不重复提交")?;
    let req = Request {
        schema: 1,
        directory: dir.clone(),
        id: id.to_owned(),
        steps,
        version,
        input_sha256: sha256(&src)?,
        submitted: now(),
    };
    write(&dir, "request.json", &serde_json::to_vec_pretty(&req)?)?;
    fs::copy(&src, dir.join("source.sim"))?;
    ensure!(
        digest(&dir, "source.sim")? == req.input_sha256,
        "副本指纹不符，未启动"
    );
    if let Err(issue) = compute(&exe, &dir, &req, &src) {
        write(&dir, "failure.json", &serde_json::to_vec(&issue)?)?;
        bail!(issue.reason());
    }
    let mut row = observe(&root, id)?;
    row.finish();
    Ok(json!({"task":row,"auto_resubmit":false,"convergence_verified":false}))
}

pub(crate) fn cli(args: &[OsString]) -> i32 {
    let result = (|| -> Result<Value> {
        match args {
            [op, ..] if op.to_string_lossy().starts_with("--star-fan-") => fan::cli(args),
            [op, dir] if op == "--star-check" => {
                let exe = executable(Path::new(dir))?;
                Ok(json!({"version":version(&exe)?,"executable":exe,"license_tested":false}))
            }
            [op, dir, root, id, sim, n] if op == "--star-run" => run(
                Path::new(dir),
                Path::new(root),
                id.to_str().unwrap_or_default(),
                Path::new(sim),
                n.to_str().unwrap_or_default().parse().context("步数无效")?,
            ),
            _ => bail!(
                "用法：--star-check 安装路径 或 --star-run 安装路径 案例根目录 任务号 可信SIM 步数"
            ),
        }
    })();
    match result {
        Ok(v) => {
            println!("{v}");
            0
        }
        Err(e) => {
            println!("{}", json!({"error":e.to_string(),"auto_resubmit":false}));
            2
        }
    }
}

fn observe(root: &Path, id: &str) -> Result<Task> {
    ensure!(valid_id(id), "STAR 任务号无效");
    let rel = Path::new(RUNS).join(format!("job-{id}"));
    let dir = root.join(&rel);
    let req: Request = serde_json::from_str(&text(&dir, "request.json")?)?;
    ensure!(
        req.schema == 1
            && req.directory == dir
            && req.id == id
            && (1..=MAX_STEPS).contains(&req.steps)
            && chrono::DateTime::parse_from_rfc3339(&req.submitted).is_ok(),
        "任务记录错配"
    );
    let mut t = Task::new(
        root,
        Origin::Star {
            job_id: id.to_owned(),
        },
    );
    t.submitted_at = Some(req.submitted.clone());
    t.record(rel.join("request.json"));
    let verified = dir.join("verified.json").try_exists()?;
    if dir.join("failure.json").try_exists()? {
        ensure!(!verified, "成功与失败记录冲突");
        let issue: Problem = serde_json::from_str(&text(&dir, "failure.json")?)?;
        t.execution = Execution::Failed;
        t.raw_state = Some("failed".into());
        t.record(rel.join("failure.json"));
        t.review(rel.join("failure.json"), issue.reason());
    } else if verified {
        let proof: Proof = serde_json::from_str(&text(&dir, "verified.json")?)?;
        chrono::DateTime::parse_from_rfc3339(&proof.ended)?;
        let a = evidence::check(&dir, &req, &proof)?;
        t.ended_at = Some(proof.ended);
        t.execution = Execution::Ended;
        t.raw_state = Some("reopened".into());
        t.acceptance = Acceptance::StarFieldVerified;
        t.note = Some(VERIFIED);
        t.iteration = Some(a.end);
        t.max_residual = a.residuals.values().copied().reduce(f64::max);
        t.star_field = Some(
            json!({"start":a.start,"cells":a.cells,"regions":a.regions,"volume_mean_pressure":a.pressure,"volume_mean_speed":a.speed,"reports":a.reports.len(),"residuals":a.residuals.len(),"convergence_verified":false}),
        );
        for f in [
            "verified.json",
            "terminal.sim",
            "solve.tsv",
            "reopen/readback.tsv",
        ] {
            t.record(rel.join(f));
        }
    } else {
        t.execution = Execution::ReviewRequired;
        t.raw_state = Some("unconfirmed".into());
        t.review(rel.join("request.json"), INCOMPLETE);
    }
    Ok(t)
}
pub(crate) fn append(root: &Path, view: &mut task_view::Snapshot) {
    let dir = root.join(RUNS);
    if dir
        .symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return;
    }
    if real_path(&dir) != dir || !dir.is_dir() {
        view.unreadable += 1;
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        view.unreadable += 1;
        return;
    };
    for (i, item) in entries.enumerate() {
        if i >= 512 {
            view.truncated = true;
            break;
        }
        let Ok(item) = item else {
            view.unreadable += 1;
            continue;
        };
        let name = item.file_name();
        let Some(id) = name.to_str().and_then(|s| s.strip_prefix("job-")) else {
            continue;
        };
        if !valid_id(id)
            || !item.file_type().is_ok_and(|e| e.is_dir())
            || real_path(&item.path()) != item.path()
        {
            view.unreadable += 1;
            continue;
        }
        match observe(root, id) {
            Ok(t) => view.tasks.push(t),
            Err(_) => {
                view.unreadable += 1;
                let mut t = Task::new(root, Origin::Star { job_id: id.into() });
                t.execution = Execution::ReviewRequired;
                t.acceptance = Acceptance::Conflict;
                let file = Path::new(RUNS).join(name).join("request.json");
                t.record(file.clone());
                t.review(file, CONFLICT);
                view.tasks.push(t);
            }
        }
    }
}
/// No paths, vendor strings, report names or arbitrary macro content in model context.
pub(crate) fn status(case: &str, id: &str) -> Result<String> {
    let root = Path::new(case);
    ensure!(
        local(root) && root.is_dir() && valid_id(id),
        "请先打开本机案例并指定 STAR 任务号"
    );
    let t = observe(&real_path(root), id).map_err(|_| anyhow::anyhow!(CONFLICT))?;
    Ok(json!({"source":"star","execution":t.execution,"acceptance":t.acceptance,"iteration":t.iteration,"max_residual":t.max_residual,"field":t.star_field,"next":t.manual_review.map(|m|m.reason).or(t.note),"read_only":true,"auto_resubmit":false}).to_string())
}

/// Reports in the independent reopen, after the ordinary STAR evidence chain passed.
pub(crate) fn mission_reports(dir: &Path) -> Result<[f64; 4]> {
    let sample = evidence::parse(&text(dir, "reopen/readback.tsv")?)?;
    let value = |kind: &str, name: &str, unit: &str| {
        sample
            .reports
            .get(&(kind.into(), name.into(), unit.into()))
            .copied()
            .context("重开 SIM 缺少指定名称和单位的原生报告")
    };
    Ok([
        value("AreaAverageReport", "MissionPressureIn", "Pa")?,
        value("AreaAverageReport", "MissionPressureOut", "Pa")?,
        value("MassFlowReport", "MissionMassIn", "kg/s")?,
        value("MassFlowReport", "MissionMassOut", "kg/s")?,
    ])
}
pub(crate) fn check_install(install: &Path) -> Result<String> {
    Ok(format!(
        "{} · 仅版本已识别，未检查计算许可",
        version(&executable(install)?)?
    ))
}
/// Spawn a separate supervisor so closing the desktop does not abandon the second phase.
pub(crate) fn submit_desktop(
    install: &str,
    root: &Path,
    job: &str,
    sim: &str,
    steps: u32,
) -> String {
    let reply = (|| -> Result<String> {
        let output = command(&std::env::current_exe()?)
            .arg("--star-run")
            .arg(install)
            .arg(root)
            .arg(job)
            .arg(sim)
            .arg(steps.to_string())
            .output()?;
        let value: Value = serde_json::from_slice(&output.stdout)?;
        if !output.status.success() {
            return Ok(value["error"].as_str().unwrap_or(INCOMPLETE).to_owned());
        }
        ensure!(
            value["task"]["acceptance"] == "star_field_verified",
            INCOMPLETE
        );
        Ok(format!(
            "末场重开已核验 · 第 {} 步。请在结果文件中打开案例目录核对；不代表收敛。",
            value["task"]["iteration"]
        ))
    })();
    format!("{job} · {}", reply.unwrap_or_else(|_| INCOMPLETE.into()))
}
