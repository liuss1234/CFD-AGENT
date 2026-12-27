//! Never use the derived report to decide whether a solver finished. The receipt seals
//! fixed evidence slots; repair only recreates deterministic projections after replay.
use super::{adapters::*, *};
use crate::task_view::{self, Acceptance, Execution, Origin};
use std::collections::BTreeMap;

fn gate_path(root: &Path) -> Result<&'static str> {
    // Prototype receipts used latest.json. The slot name is part of the seal, so
    // removing a newer immutable snapshot can never silently downgrade it.
    Ok(if present(&root.join(GATE))? {
        GATE
    } else {
        "00_agent/precheck/latest.json"
    })
}

// An advisory classification is recomputed, not itself an authority to sign or retry.
pub(super) fn assessment(
    solver: Solver,
    step: u64,
    max: Option<u64>,
    reported: bool,
) -> (&'static str, &'static str) {
    match solver {
        Solver::Star=>("requested_steps","已完成指定步数并独立重开。不要把固定步数等同于数值收敛或物理精度。"),
        Solver::Qflux if reported=>("solver_reported_residual","末场回读一致。求解器报告达到残差条件，仍需按任务核查守恒和监控量，不自动签收物理精度。"),
        Solver::Qflux if max==Some(step)=>("iteration_limit","末场回读一致，但已到迭代上限，未见残差达标回执。先检查监控趋势和定常假设，不自动续算。"),
        Solver::Qflux=>("stop_unclassified","末场回读一致，但未确认停步原因。请检查停止条件和监控记录，不自动续算。"),
    }
}

impl Request {
    pub(super) fn evidence(&self) -> Result<Value> {
        let root = &self.root;
        let view = task_view::snapshot(root)?;
        ensure!(
            !view.truncated && view.unreadable == 0 && view.tasks.len() == 1,
            "任务缺失、冲突或核验不完整"
        );
        let task = &view.tasks[0];
        ensure!(task.execution == Execution::Ended, "尚无成功结束证据");
        let step = task.iteration.context("末步不确定")?;
        let mut slots = BTreeMap::new();
        let mut seal = |name: &str| -> Result<()> {
            slots.insert(name.to_owned(), digest(&root.join(name))?);
            Ok(())
        };
        seal(REQUEST)?;
        seal(self.solver.source())?;
        let mut result = decision(
            "completed",
            "report",
            "view_result",
            "独立末场回读与原始记录一致。可查看结果；不等于数值收敛、网格无关或物理精度。 ",
        );
        result["solver"] = json!(self.solver);
        result["stage_history"] = json!(self.solver.stages(self.schema));
        result["iteration"] = json!(step);
        result["acceptance"] = json!(task.acceptance);
        result["field_verified"] = json!(true);
        result["input_sha256"] = json!(self.input_sha256);
        result["max_residual"] = json!(task.max_residual);
        result["job_id"] = json!(ID);
        match (&self.solver, &task.key.origin, task.acceptance) {
            (Solver::Star, Origin::Star { job_id }, Acceptance::StarFieldVerified)
                if job_id == ID =>
            {
                let req = read(&root.join(SJOB).join("request.json"))?;
                ensure!(
                    req["steps"] == self.limit && req["input_sha256"] == self.input_sha256,
                    "STAR 请求不匹配"
                );
                for name in [
                    "request.json",
                    "verified.json",
                    "source.sim",
                    "solve.tsv",
                    "terminal.sim",
                    "reopen/terminal.sim",
                    "reopen/readback.tsv",
                ] {
                    seal(&format!("{SJOB}/{name}"))?;
                }
                let sample = task.star_field.as_ref().context("缺少 STAR 重开记录")?;
                result["cells"] = sample["cells"].clone();
                result["sample"] = sample.clone();
            }
            (
                Solver::Qflux,
                Origin::Background { job_id },
                Acceptance::BackgroundArtifactsVerified,
            ) if job_id == ID => {
                let (state, field) = self.qstate(step)?;
                let field_name = field
                    .file_name()
                    .and_then(|x| x.to_str())
                    .context("末场文件名无效")?;
                if present(&root.join(RESUME))? {
                    ensure!(
                        read(&root.join(FAILURE))?["stage"] == "reopen_dat"
                            && read(&root.join(RESUME))? == self.resume_binding(step)?,
                        "恢复回执冲突"
                    );
                    seal(FAILURE)?;
                    seal(RESUME)?;
                    result["resumed_from"] = json!("reopen_dat");
                }
                let pre = read(&root.join(PRE))?;
                let post = read(&root.join(POST))?;
                let gate = read(&root.join(gate_path(root)?))?;
                ensure!(
                    gate["gate"]["passed"] == true
                        && gate["gate"]["waived"] == json!([])
                        && gate["inputs"]["setup"] == SETUP
                        && gate["inputs"]["qfx"]["path"] == self.solver.source(),
                    "预检证据冲突"
                );
                ensure!(
                    pre["setup"].is_object()
                        && pre["setup"] == post["setup"]
                        && pre["setup"]["solver"]["cores"] == self.limit,
                    "前后工程设置不一致"
                );
                let ranges = &post["ranges"];
                for key in ["p", "U.x", "U.y", "U.z", "U.mag"] {
                    let r = ranges[key].as_array().context("缺少场量回读")?;
                    ensure!(
                        r.len() == 2
                            && r[0]
                                .as_f64()
                                .zip(r[1].as_f64())
                                .is_some_and(|(a, b)| a.is_finite() && b.is_finite() && a <= b),
                        "场量范围异常"
                    );
                }
                for f in [
                    PRE,
                    POST,
                    gate_path(root)?,
                    "00_agent/flow/prepare/model.qfx",
                    "00_agent/flow/reopen/model.qfx",
                    "00_agent/flow/reopen/result.dat",
                ] {
                    seal(f)?;
                }
                if self.schema == 2 {
                    for f in [
                        ROUTING,
                        CHECK,
                        "00_agent/flow/check/model.qfx",
                        "03_project/qflux_runs/job-flow05/stdout.log",
                    ] {
                        seal(f)?;
                    }
                }
                for f in ["state.json", "model.qfx", field_name] {
                    seal(&format!("{QJOB}/{f}"))?;
                }
                for item in fs::read_dir(root.join(QJOB))? {
                    let name = item?
                        .file_name()
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("无法识别表名"))?;
                    if name.to_ascii_lowercase().ends_with("-residual.dat") {
                        seal(&format!("{QJOB}/{name}"))?;
                    }
                }
                ensure!(
                    slots["00_agent/flow/prepare/model.qfx"] == self.input_sha256
                        && state["field_sha"] == slots["00_agent/flow/reopen/result.dat"]
                        && state["qfx_sha"] == slots["00_agent/flow/reopen/model.qfx"],
                    "回读副本错配"
                );
                result["cells"] = pre["setup"]["mesh"]["cells"].clone();
                result["sample"] = ranges.clone();
                result["adjustments"] = json!([
                    "derive_setup_from_native",
                    "map_roles_by_boundary_type",
                    "recheck_before_solve",
                    "resolve_field_by_receipt"
                ]);
                if self.schema == 2 {
                    ensure!(
                        slots["00_agent/flow/check/model.qfx"] == slots[self.solver.source()],
                        "执行副本与检查副本不符"
                    );
                    // Vendor preflight may fail even though the independent Agent gate
                    // passed and the native worker later produced a valid field.
                    let mut header = Vec::new();
                    File::open(root.join(QJOB).join("stdout.log"))?
                        .take(4096)
                        .read_to_end(&mut header)?;
                    result["native_precheck_warning"] = json!(String::from_utf8_lossy(&header)
                        .lines()
                        .any(|line| line.trim() == "qsolver: case precheck threw an exception"));
                    result["execution_sha256"] = state["source_sha"].clone();
                    result["isolated_monitors"] = read(&root.join(ROUTING))?["monitors"].clone();
                    result["adjustments"]
                        .as_array_mut()
                        .unwrap()
                        .insert(0, json!("isolate_native_outputs"));
                }
                result["warnings"] = json!(gate["findings"]
                    .as_array()
                    .context("预检结论缺失")?
                    .iter()
                    .filter(|f| f["severity"] == "warning")
                    .map(|f| &f["code"])
                    .collect::<Vec<_>>());
            }
            _ => bail!("求解器、作业或签收类型不匹配"),
        }
        ensure!(
            slots[self.frozen()] == self.input_sha256
                && result["cells"].as_u64().is_some_and(|n| n > 0),
            "输入指纹或网格冲突"
        );
        Ok(json!({"evidence":slots,"summary":result}))
    }
}

fn failure(req: &Request) -> Result<Value> {
    let root = &req.root;
    let record = read(&root.join(FAILURE))?;
    let stage = record["stage"].as_str().context("阶段缺失")?;
    let (action, next) = match stage {
        "native_setup" => {
            let probe = read(&root.join(PRE)).unwrap_or_default();
            match probe["issue"].as_str(){
                Some("transient")=>("select_transient_workflow","原生回读为瞬态。保留时间步和初值，不能按定常求解；请切换瞬态工作流。"),
                Some("routes")=>("review_output_paths","原生另存或监测命名核验失败，不能确保输出隔离，不启动求解。"),
                Some("external_code")=>("review_dependencies","工程包含外部代码，停止处理。请先由操作者审查依赖。"),
                Some("boundary")=>("review_boundaries","网格与边界类型不匹配或类型不受支持。核对入口、出口、壁面、对称面的原生设置，不按名称推断。"),
                Some("physics"|"regions"|"variable_property")=>("review_physics","超出单区、等温、无重力、常物性层流范围。请选匹配的求解流程，不改动物理模型。"),
                Some("budget")=>("review_budget","核数或工程迭代上限超出本机流程范围。请先核实资源。"),
                _=>("check_project","原生读取未通过。检查本机许可、工程版本、网格及自包含性；未授权求解。"),
            }
        }
        "isolate_outputs" => (
            "review_output_paths",
            "无法验证隔离工程的监测路径或设置。检查 Python 3.11+、h5py、工程另存及原生回读，不启动求解。",
        ),
        "precheck" => (
            "inspect_precheck",
            "核对 00_agent/precheck/latest.json、绑定工程和提交记录；不可豁免或重投。",
        ),
        "star_batch" => {
            let t = task_view::snapshot(root)?;
            let reason = t
                .tasks
                .first()
                .and_then(|t| t.note)
                .unwrap_or("请核对 STAR 版本、进程和原生回执，不重投。");
            ("inspect_star", reason)
        }
        "solve" => (
            "check_process",
            "先查原任务进程、退出码、残差和末场。未确认前不回读、不重投。",
        ),
        "reopen_dat" if !present(&root.join(STORE).join("reopen"))? && crate::solver_job::snapshot(root, ID)
            .is_ok_and(|s| s["state"]=="finished" && s["progress"].as_array().is_some_and(Vec::is_empty)) => (
            "inspect_monitors", "进程已结束但本任务缺少残差表。检查原工程监测输出路径，不借用目录外的表，不重投。",
        ),
        "reopen_dat" => (
            "inspect_field",
            "核对 QFX、DAT、独立回读与设置。保留计算现场，不重算。",
        ),
        "verify" => ("check_integrity", "原始证据不一致，禁止生成报告。"),
        _ => bail!("记录的阶段无效"),
    };
    let mut v = decision("blocked", stage, action, next);
    v["solver"] = json!(req.solver);
    Ok(v)
}

pub(super) fn inspect(root: &Path, repair: bool) -> Result<Value> {
    let req: Request = serde_json::from_value(read(&root.join(REQUEST))?)?;
    ensure!(
        (req.schema == 1 || req.schema == req.solver.schema())
            && req.root == root
            && (1..=req.solver.limit()).contains(&req.limit)
            && digest(&root.join(req.frozen()))? == req.input_sha256,
        "案例绑定或源工程衔接失败"
    );
    let sealed = present(&root.join(SEAL))?;
    let failed = present(&root.join(FAILURE))?;
    let resumed = present(&root.join(RESUME))?;
    ensure!(
        !resumed || (failed && req.solver == Solver::Qflux),
        "无前次失败的恢复回执"
    );
    if failed && !resumed {
        ensure!(!sealed, "成功和失败记录冲突");
        if let Ok(step) = req.resume_step() {
            let mut v = decision(
                "repairable",
                "reopen_dat",
                "resume_readback",
                "退出码、残差、工程和唯一末场均已验证。可只启动原生回读并补报告，不重投求解。 ",
            );
            v["iteration"] = json!(step);
            v["solver"] = json!(req.solver);
            return Ok(v);
        }
        return failure(&req);
    }
    if !sealed {
        let mut v = decision(
            "unconfirmed",
            "execution",
            "check_process",
            "尚未收到完整回执。检查进程和原任务，不启动第二次求解。",
        );
        v["solver"] = json!(req.solver);
        if req.solver == Solver::Qflux && present(&root.join(QJOB).join("state.json"))? {
            let state = crate::solver_job::snapshot(root, ID)?;
            if matches!(state["state"].as_str(), Some("queued" | "running"))
                && state["warning"].is_null()
            {
                v["stage"] = json!("solve");
                v["action"] = json!("refresh");
                v["iteration"] = state["progress"][0]["iteration"].clone();
            } else if state["state"] == "finished" {
                v["stage"] = json!("reopen_dat");
            }
        }
        return Ok(v);
    }
    let proof = req.evidence()?;
    ensure!(
        identical(&root.join(SEAL), &proof)?,
        "任务封存记录与现场不一致"
    );
    let mut summary = proof["summary"].clone();
    let mut derived = vec![(REPORT, summary.clone())];
    if req.solver == Solver::Qflux {
        derived.push((SETUP, read(&root.join(PRE))?["setup"].clone()));
    }
    // Validate *all* existing projections first: never paper over a conflict by filling another slot.
    let mut missing = vec![];
    for (name, value) in derived {
        let p = root.join(name);
        if present(&p)? {
            ensure!(
                identical(&p, &value)?,
                "已有报告或设置与独立证据冲突，拒绝覆盖"
            );
        } else {
            missing.push((name, value))
        }
    }
    if missing.is_empty() {
        let (max, reported) = if req.solver == Solver::Qflux {
            let setup = read(&root.join(PRE))?;
            let state = read(&root.join(QJOB).join("state.json"))?;
            (
                setup["setup"]["solver"]["max_iterations"].as_u64(),
                state["residual_converged"] == true,
            )
        } else {
            (None, false)
        };
        let (reason, next) = assessment(
            req.solver,
            summary["iteration"].as_u64().context("缺少末步")?,
            max,
            reported,
        );
        summary["finish_reason"] = json!(reason);
        summary["next"] = if summary["native_precheck_warning"] == true {
            json!(format!("{next} QSolver 自带预检曾报异常，请核查作业日志。"))
        } else {
            json!(next)
        };
        return Ok(summary);
    }
    let paths = json!(missing.iter().map(|(k, _)| k).collect::<Vec<_>>());
    if !repair {
        summary["workflow_state"] = json!("repairable");
        summary["action"] = json!("restore_derived");
        summary["missing"] = paths;
        summary["next"] =
            json!("原件和独立末场回读有效，可从已核验证据补建缺失的派生文件，无需重新计算。");
        return Ok(summary);
    }
    for (name, value) in missing {
        publish(&root.join(name), &value)?;
    }
    let mut checked = inspect(root, false)?;
    ensure!(checked["workflow_state"] == "completed", "补建后复核未通过");
    checked["read_only"] = json!(false);
    checked["restored"] = paths;
    Ok(checked)
}

impl Request {
    fn resume_binding(&self, step: u64) -> Result<Value> {
        let root = &self.root;
        Ok(
            json!({"step":step,"request":digest(&root.join(REQUEST))?,"prior_failure":digest(&root.join(FAILURE))?,
            "state":digest(&root.join(QJOB).join("state.json"))?,"pre":digest(&root.join(PRE))?,
            "gate":digest(&root.join(gate_path(root)?))?,"solver_submitted":false}),
        )
    }
    fn resume_step(&self) -> Result<u64> {
        let root = &self.root;
        ensure!(
            self.solver == Solver::Qflux
                && read(&root.join(FAILURE))?["stage"] == "reopen_dat"
                && !present(&root.join(STORE).join("reopen"))?
                && !present(&root.join(REPORT))?
                && !present(&root.join(RESUME))?
                && !present(&root.join(SEAL))?,
            "回读已尝试或存在冲突"
        );
        let gate = read(&root.join(gate_path(root)?))?;
        ensure!(
            gate["gate"]["passed"] == true
                && gate["gate"]["waived"] == json!([])
                && gate["inputs"]["setup"] == SETUP
                && gate["inputs"]["qfx"]["path"] == self.solver.source()
                && digest(&root.join(STORE).join("prepare/model.qfx"))? == self.input_sha256
                && identical(&root.join(SETUP), &read(&root.join(PRE))?["setup"])?,
            "前置证据不一致"
        );
        let step = crate::solver_job::snapshot(root, ID)?["iteration"]
            .as_u64()
            .context("缺少迭代步")?;
        self.ready_for_readback(step)?;
        Ok(step)
    }
}
// A narrowly scoped continuation, never a call back into execute/start/solve.
pub(crate) fn resume(root: &Path, install: &Path) -> Result<Value> {
    local(root)?;
    local(install)?;
    ensure!(
        inspect(root, false)?["action"] == "resume_readback",
        "当前任务不具备补读条件"
    );
    let req: Request = serde_json::from_value(read(&root.join(REQUEST))?)?;
    ensure!(
        req.root == root && req.solver == Solver::Qflux,
        "案例身份不符"
    );
    req.solver.validate_install(install)?;
    let step = req.resume_step()?;
    publish(&root.join(RESUME), &req.resume_binding(step)?)?;
    req.probe(install, Some(step))?;
    publish(&root.join(SEAL), &req.evidence()?)?;
    let mut v = inspect(root, true)?;
    v["read_only"] = json!(false);
    Ok(v)
}
