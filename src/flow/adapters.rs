//! Solver-specific actions. No adapter may authorize itself or choose a new job on failure.
use super::*;
use crate::solver_job;
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(super) const QJOB: &str = "03_project/qflux_runs/job-flow05";
pub(super) const SJOB: &str = "03_project/star_runs/job-flow05";
pub(super) const PRE: &str = "00_agent/flow/prepare/probe.json";
pub(super) const POST: &str = "00_agent/flow/reopen/probe.json";
pub(super) const FROZEN: &str = "00_agent/flow/prepare/model.qfx";
pub(super) const ROUTING: &str = "00_agent/flow/routing.json";
pub(super) const CHECK: &str = "00_agent/flow/check/probe.json";
const AUDIT: &[u8] = include_bytes!("qflux_routes.py");
const SCRIPT: &[u8] = include_bytes!("qflux_read.py");
impl Solver {
    pub(super) fn validate_install(self, install: &Path) -> Result<()> {
        match self {
            Self::Qflux => {
                for name in ["QSolver.exe", "pyQFlux.exe"] {
                    file(&install.join(name))
                        .context("请选择同时包含 pyQFlux.exe 和 QSolver.exe 的可信安装目录")?;
                }
            }
            Self::Star => {
                crate::star::executable(install)?;
            }
        }
        Ok(())
    }
}
impl Request {
    pub(super) fn execute(
        &self,
        install: &Path,
        stage: &mut &'static str,
        contract: Option<&Value>,
    ) -> Result<()> {
        let src = self.root.join(self.solver.source());
        match self.solver {
            Solver::Star => {
                *stage = "star_batch";
                crate::star::run(install, &self.root, ID, &src, self.limit)?;
            }
            Solver::Qflux => {
                *stage = "native_setup";
                let pre = self.probe(install, None)?;
                ensure!(pre["setup"].is_object(), "无设置证据");
                if let Some(c) = contract {
                    mission::match_setup(c, &pre["setup"])?;
                }
                *stage = "isolate_outputs";
                let hash = self.audit_outputs(install)?;
                // The solve gate and the worker bind the isolated QFX, not the original.
                publish(&self.root.join(SETUP), &pre["setup"])?;
                *stage = "precheck";
                let mut cfg = crate::config::Config::default();
                cfg.qflux.root = install.to_string_lossy().into_owned();
                cfg.qflux.cores = self.limit;
                cfg.qflux.live_gui = false;
                cfg.qflux.solve_timeout_mins = 45;
                ensure!(
                    identical(&self.root.join(SETUP), &pre["setup"])?,
                    "预检设置有冲突"
                );
                solver_job::start_flow(&self.root, ID, &src, &hash, &cfg)?;
                *stage = "solve";
                let started = Instant::now();
                let iteration = loop {
                    let s = solver_job::snapshot(&self.root, ID)?;
                    match s["state"].as_str() {
                        Some("queued" | "running")
                            if started.elapsed() < Duration::from_secs(46 * 60) =>
                        {
                            std::thread::sleep(Duration::from_millis(750))
                        }
                        Some("finished") => break s["iteration"].as_u64().context("缺少迭代步")?,
                        _ => bail!("求解未正常结束或进程身份未确认"),
                    }
                };
                *stage = "reopen_dat";
                // The native reader is only allowed to see the verified field, never a path from JSON.
                self.ready_for_readback(iteration)?;
                let post = self.probe(install, Some(iteration))?;
                ensure!(
                    post["setup"] == pre["setup"] && post["ranges"].is_object(),
                    "重开与原生设置不一致"
                );
            }
        }
        Ok(())
    }
    pub(super) fn ready_for_readback(&self, iteration: u64) -> Result<()> {
        use crate::task_view::{self, Acceptance, Origin};
        let view = task_view::snapshot(&self.root)?;
        ensure!(
            !view.truncated
                && view.unreadable == 0
                && view.tasks.len() == 1
                && matches!(&view.tasks[0].key.origin,Origin::Background{job_id} if job_id==ID)
                && view.tasks[0].acceptance == Acceptance::BackgroundArtifactsVerified
                && view.tasks[0].iteration == Some(iteration),
            "缺乏独立的工程、残差及末场核验"
        );
        self.qstate(iteration)?;
        Ok(())
    }
    pub(super) fn qstate(&self, iteration: u64) -> Result<(Value, PathBuf)> {
        let dir = self.root.join(QJOB);
        let s = solver_job::snapshot(&self.root, ID)?;
        // QSolver may use the project-internal name, not the copied QFX stem.
        // Enumerate local children; never follow a path taken from state.json.
        let field = unique_field(&dir, iteration)?;
        let project = dir.join("model.qfx");
        ensure!(
            iteration > 0
                && s["iteration"] == iteration
                && s["exit"] == 0
                && s["state"] == "finished"
                && s["cores"] == self.limit
                && s["source_sha"] == self.launch_hash()?
                && s["source"].as_str().map(Path::new)
                    == Some(self.root.join(self.solver.source()).as_path())
                && s["qfx"].as_str().map(Path::new) == Some(project.as_path())
                && s["field"].as_str().map(Path::new) == Some(field.as_path())
                && s["field_sha"] == digest(&field)?
                && s["qfx_sha"] == digest(&project)?,
            "QFlux 任务或末场身份不符"
        );
        Ok((s, field))
    }
    pub(super) fn launch_hash(&self) -> Result<String> {
        if self.schema == 1 {
            return Ok(self.input_sha256.clone());
        }
        let route = read(&self.root.join(ROUTING))?;
        let hash = digest(&self.root.join(self.solver.source()))?;
        ensure!(
            route["schema"] == 1
                && route["execution"] == hash
                && route["source"] == self.input_sha256
                && digest(&self.root.join(FROZEN))? == self.input_sha256
                && route["monitors"]
                    .as_u64()
                    .is_some_and(|n| (1..=512).contains(&n))
                && digest(&self.root.join("00_agent/flow/check/model.qfx"))? == hash
                && read(&self.root.join(CHECK))?["setup"] == read(&self.root.join(PRE))?["setup"],
            "隔离副本、监测或设置不一致"
        );
        Ok(hash)
    }
    fn audit_outputs(&self, install: &Path) -> Result<String> {
        let project = self.root.join(self.solver.source());
        let hash = digest(&project)?;
        let exe = std::env::var_os("QAGENT_FLOW_PYTHON")
            .or_else(|| std::env::var_os("QAGENT_FAN_PYTHON"))
            .map(PathBuf::from)
            .or_else(|| crate::diagnostics::python(""))
            .context("需要安装 h5py 的 Python 3.11+")?;
        local(&exe)?;
        file(&exe)?;
        let script = self.root.join(STORE).join("routes.py");
        File::create_new(&script)?.write_all(AUDIT)?;
        let mut audit = Command::new(&exe);
        audit
            .current_dir(exe.parent().context("Python 路径无效")?)
            .args(["-B", "-P"])
            .arg(script)
            .arg(&self.root)
            .env_remove("PYTHONPATH")
            .env_remove("PYTHONHOME")
            .env_remove("HDF5_PLUGIN_PATH");
        wait_reader(audit)?;
        let dir = self.root.join(STORE).join("check");
        fs::create_dir(&dir)?;
        copy(&project, &dir.join("model.qfx"), &hash)?;
        self.native(install, &dir)?;
        ensure!(
            self.launch_hash()? == hash && !present(&self.root.join("03_project/model_data"))?,
            "工作工程发生变化或已有监测目录"
        );
        Ok(hash)
    }
    pub(super) fn probe(&self, install: &Path, step: Option<u64>) -> Result<Value> {
        let dir = self
            .root
            .join(STORE)
            .join(if step.is_some() { "reopen" } else { "prepare" });
        let project = dir.join("model.qfx");
        if let Some(n) = step {
            fs::create_dir(&dir)?;
            let (state, field) = self.qstate(n)?;
            let job = self.root.join(QJOB);
            copy(
                &job.join("model.qfx"),
                &project,
                state["qfx_sha"].as_str().context("工程哈希缺失")?,
            )?;
            copy(
                &field,
                &dir.join("result.dat"),
                state["field_sha"].as_str().context("末场哈希缺失")?,
            )?;
        } else {
            ensure!(
                self.schema == 2
                    && digest(&project)? == self.input_sha256
                    && !present(&self.root.join(self.solver.source()))?,
                "原始输入或目标冲突"
            );
        }
        self.native(install, &dir)
    }
    fn native(&self, install: &Path, dir: &Path) -> Result<Value> {
        let script = dir.join("read.py");
        File::create_new(&script)?.write_all(SCRIPT)?;
        let mut cmd = Command::new(install.join("pyQFlux.exe"));
        let mut paths = vec![install.to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        cmd.current_dir(install)
            .arg("file")
            .arg(&script)
            .env("PATH", std::env::join_paths(paths)?)
            .env("QAGENT_FLOW_DIR", dir)
            .env("QAGENT_FLOW_CORES", self.limit.to_string());
        for k in ["PYTHONPATH", "PYTHONHOME", "PYTHONUSERBASE", "PYTHONUTF8"] {
            cmd.env_remove(k);
        }
        wait_reader(cmd)?;
        read(&dir.join("probe.json"))
    }
}

pub(super) fn wait_reader(cmd: Command) -> Result<()> {
    wait_bounded(cmd, Duration::from_secs(180))
}

pub(super) fn wait_bounded(mut cmd: Command, timeout: Duration) -> Result<()> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd.spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? {
            ensure!(status.success(), "原生读取受阻");
            break;
        }
        if start.elapsed() > timeout {
            crate::process::kill_tree(&mut child);
            let _ = child.wait();
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "回读超时").into());
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    Ok(())
}

pub(super) fn unique_field(dir: &Path, step: u64) -> Result<PathBuf> {
    local(dir)?;
    let mut candidate = None;
    for (i, item) in fs::read_dir(dir)?.enumerate() {
        ensure!(i < 4096, "任务目录过大");
        let p = item?.path();
        if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("dat"))
            && p.file_stem()
                .and_then(|x| x.to_str())
                .and_then(|s| s.rsplit_once('-'))
                .is_some_and(|(prefix, suffix)| {
                    !prefix.is_empty()
                        && suffix.bytes().all(|b| b.is_ascii_digit())
                        && suffix.parse() == Ok(step)
                })
        {
            file(&p)?;
            ensure!(candidate.is_none(), "同一步有多份末场，不按文件名排序猜测");
            candidate = Some(p);
        }
    }
    candidate.context("未找到对应末场")
}
