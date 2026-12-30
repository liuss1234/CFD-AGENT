//! TF-QFLUX 首个本机执行适配器。桥接现有 GUI 作业，不再启动第二个求解器。
//! 仅接管固定动作创建的、有明确 HEX8 交接类型的工程。手工工程沿用原路径。
use super::execution::{capability, Dispatcher, ExecutionAdapter};
use crate::{
    run_store,
    tools::{common::paths::resolve_case_path, solver},
    validation::sha256,
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};

pub(crate) const MESH: &str = "file:mesh.cgns.single_hex8_m.v1";
mod failure;
pub(crate) use failure::FailureHint;
mod inputs;
mod recovery;
mod review;
pub(crate) mod tasks;
#[cfg(test)]
mod tests;
const SOLVE: &str = "TF-QFLUX/solve.gui";
const SESSION: &str = "session:qflux.verified.v1";
const POST: &str = "TF-QFLUX/post.native";
const IMAGES: &str = "file:qflux.native_images.v1";
const VERSION: u32 = 1;
const TICKET: &str = "00_agent/pipeline/solve.json";
const STATUS: &str = "00_agent/pipeline/status.json";
pub(crate) const RESULT: &str = "00_agent/pipeline/result.json";
const NATIVE: &str = "00_agent/pipeline/native.json";
type Reply = (String, Vec<PathBuf>);

/// 原生状态仅用于判断能否继续验收，不能代替工作流的 solve_done。
/// 目前厂商只定义了 0..4，未返回取消终态时，绝不按取消完成处理。
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Submitted,
    Running,
    Ended,
    Failed,
    CancelRequested,
    Cancelled,
    Unknown,
}

fn phase(s: &Value) -> Phase {
    match s["state"].as_str() {
        Some("submitted") => Phase::Submitted,
        Some("running") => Phase::Running,
        Some("succeeded") if s["exit_code"] == 0 => Phase::Ended,
        Some("failed") => Phase::Failed,
        Some("cancelled") => Phase::Cancelled,
        _ => Phase::Unknown,
    }
}

/// 一次提交只绑定一个原生工程。QFX 求解时会重写，输入签名和结果签名分别保存。
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    adapter_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dispatch_protocol: Option<u8>,
    uses: String,
    worker: String,
    run_id: String,
    step_id: String,
    attempt: u32,
    job_id: String,
    host: String,
    qfx: String,
    qfx_before: String,
    setup_sha256: String,
    mesh_sha256: String,
    expected_sha256: String,
    sources: inputs::Sources,
}
struct Local<'a> {
    root: &'a Path,
    host: &'a str,
}

fn path(root: &Path, name: &str) -> Result<PathBuf> {
    let p = resolve_case_path(root, name)?;
    ensure!(
        p == resolve_case_path(root, ".")?.join(name),
        "运行记录路径被重定向：{name}"
    );
    Ok(p)
}
fn record_bytes(file: &Path) -> Result<Vec<u8>> {
    let info = file
        .symlink_metadata()
        .with_context(|| format!("缺少回执：{}", file.display()))?;
    ensure!(
        info.is_file() && info.len() <= 1024 * 1024,
        "无效回执或超出大小限制"
    );
    Ok(fs::read(file)?)
}
fn read(file: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&record_bytes(file)?)?)
}
fn output(text: &str) -> Result<Value> {
    Ok(serde_json::from_str(
        text.trim_end()
            .lines()
            .next_back()
            .context("缺少宿主回执")?,
    )?)
}
fn identifier(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn load(root: &Path) -> Result<Option<Job>> {
    let p = path(root, TICKET)?;
    if !p.try_exists()? {
        // 已经进入标准链路的案例不允许通过丢失票据降级到旧版直连。
        ensure!(
            ![RESULT, STATUS, NATIVE, recovery::SEND]
                .iter()
                .any(|f| root.join(f).exists())
                && !recovery::has_cancel(root)?,
            "缺少本次提交票据，请核对运行记录，勿重投"
        );
        return Ok(None);
    }
    let j: Job = serde_json::from_value(read(&p)?)?;
    ensure!(
        j.adapter_version == VERSION
            && matches!(j.dispatch_protocol, None | Some(1))
            && j.uses == SOLVE
            && j.worker == "local"
            && j.step_id == "solve"
            && j.attempt == 1
            && identifier(&j.run_id)
            && identifier(&j.job_id),
        "执行记录版本、动作或编号错误"
    );
    Ok(Some(j))
}
fn mesh_info(root: &Path, hash: &str) -> Result<(Value, String)> {
    ensure!(
        hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "CGNS 摘要格式错误"
    );
    let v = read(&path(root, &format!("00_agent/checks/cgns-{hash}.json"))?)?;
    let manifest = resolve_case_path(root, v["expected"].as_str().context("缺少网格清单")?)?;
    let digest = sha256(&manifest)?;
    ensure!(
        v["artifact_type"] == MESH
            && v["sha256"] == hash
            && v["expected_sha256"] == digest
            && v["validation"]["passed"] == true,
        "网格或清单与独立验收不符，请重验 CGNS"
    );
    Ok((v, digest))
}

impl Local<'_> {
    fn check_binding(&self, j: &Job) -> Result<Value> {
        ensure!(
            self.host == j.host,
            "本操作绑定原宿主 {}，不能转移窗口",
            j.host
        );
        let dir = path(self.root, "03_project")?;
        let qfx = path(self.root, &j.qfx)?;
        ensure!(
            run_store::active(&dir)? == dir
                && run_store::input_for_run(&dir)?.canonicalize()? == qfx.canonicalize()?,
            "活动工程与提交记录不符"
        );
        j.sources.check_files(self.root)?;
        let setup = qfx.with_extension("setup.json");
        let cfg = read(&setup)?;
        let mesh = resolve_case_path(
            self.root,
            cfg["mesh"]["source_cgns"]
                .as_str()
                .context("缺少网格路径")?,
        )?;
        let (v, digest) = mesh_info(self.root, &j.mesh_sha256)?;
        ensure!(
            cfg["mesh"]["artifact_type"] == MESH
                && cfg["files"]["QFlux"] == j.qfx
                && cfg["mesh"]["sha256"] == j.mesh_sha256
                && sha256(&setup)? == j.setup_sha256
                && sha256(&mesh)? == j.mesh_sha256
                && digest == j.expected_sha256
                && resolve_case_path(self.root, v["input"].as_str().context("缺少验收网格路径")?)?
                    == mesh,
            "工况、网格或清单自提交后已变化，不能沿用结果"
        );
        Ok(cfg)
    }
    /// 超时恢复只读取原操作文件；没有提交回执不猜任务号。
    fn submission(&self, j: &Job) -> Result<Value> {
        let op = read(&path(
            self.root,
            &format!("00_agent/gui_operations/op-{}.json", j.job_id),
        )?)?;
        self.submission_from(j, &op)
    }
    /// 读盘恢复与原提交入口共用同一回执校验，不用最新任务替代原操作。
    fn submission_from(&self, j: &Job, op: &Value) -> Result<Value> {
        ensure!(
            op["host"] == j.host
                && op["id"] == j.job_id
                && op["action"] == "start_solver"
                && op["state"] == "done",
            "求解提交尚未确认，核对原操作，勿重投"
        );
        let event = output(op["output"].as_str().context("缺少原生提交记录")?)?;
        ensure!(event["submitted"] == true, "未确认提交");
        Ok(event)
    }
    fn same_task(&self, j: &Job, event: &Value) -> Result<u64> {
        let submit = self.submission(j)?;
        let id = event["task"]
            .as_u64()
            .filter(|n| *n > 0)
            .context("无有效原生任务号")?;
        let original = &submit["native"];
        ensure!(
            self.host == j.host
                && original["task"] == id
                && submit["previous_task"] != id
                && ["submitted", "running", "succeeded", "failed"]
                    .contains(&original["state"].as_str().unwrap_or_default()),
            "宿主或原生任务号与本次提交不一致，未使用最近一次任务状态"
        );
        for status in [original, event] {
            let p = resolve_case_path(
                self.root,
                status["project"].as_str().context("宿主未返回工程")?,
            )?;
            ensure!(p == path(self.root, &j.qfx)?, "状态不是当前工程");
        }
        Ok(id)
    }
}

impl ExecutionAdapter for Local<'_> {
    type Job = Job;
    type Reply = Reply;
    type Output = Value;
    fn describe(&self) -> Result<()> {
        capability(SOLVE, MESH, SESSION)?;
        capability(POST, SESSION, IMAGES)
    }
    fn probe(&self) -> Result<()> {
        // Agent 已在同次调用中通过 MCP 选择并回读原生窗口；此处再核对 PID。
        let pid = self
            .host
            .strip_prefix("gui-")
            .and_then(|s| s.parse::<u32>().ok())
            .filter(|n| *n > 0)
            .context("要求已绑定的本机 GUI 宿主")?;
        ensure!(crate::agent::pid_alive(pid), "原生宿主已退出");
        Ok(())
    }
    fn validate(&self, operation: &str) -> Result<Job> {
        ensure!(identifier(operation), "无效操作编号");
        let stamp = read(&path(self.root, "00_agent/checks/accepted-project.json")?)?;
        let field = |k: &str| {
            stamp[k]
                .as_str()
                .map(str::to_owned)
                .context("缺少 QFX 独立验收记录")
        };
        let mesh = field("mesh")?;
        let (_, digest) = mesh_info(self.root, &mesh)?;
        let job = Job {
            adapter_version: VERSION,
            dispatch_protocol: Some(1),
            uses: SOLVE.into(),
            worker: "local".into(),
            run_id: run_store::unique_id(),
            step_id: "solve".into(),
            attempt: 1,
            job_id: operation.into(),
            host: self.host.into(),
            qfx: field("qfx")?,
            qfx_before: field("sha256")?,
            setup_sha256: field("setup")?,
            mesh_sha256: mesh.clone(),
            expected_sha256: digest,
            sources: inputs::capture(self.root, &mesh)?,
        };
        self.check_binding(&job)?;
        ensure!(
            sha256(&path(self.root, &job.qfx)?)? == job.qfx_before,
            "源 QFX 已变化，请重新独立验收"
        );
        ensure!(
            !path(
                self.root,
                &format!("00_agent/gui_operations/op-{operation}.json")
            )?
            .try_exists()?,
            "操作编号已存在，禁止认领历史回执"
        );
        Ok(job)
    }
    fn submit(&self, j: &Job, send: impl FnOnce() -> Result<Reply>) -> Result<Reply> {
        let ticket = path(self.root, TICKET)?;
        fs::create_dir_all(ticket.parent().unwrap())?;
        // 跨进程互斥；即使断电留下残缺记录也只允许人工核对，不能重发。
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(ticket)
            .context("无法独占提交，本工程可能已有求解请求；请查 solver_status")?;
        f.write_all(&serde_json::to_vec_pretty(j)?)?;
        f.sync_all()?;
        // 票据已落盘但发送标记尚未写入时中断，检查工具可区分未发送与传输不明。
        recovery::mark_send(self.root, j)?;
        let response =
            send().context("提交回执待核查：请运行 --inspect-submission 案例根目录，勿重投")?;
        let event = self.submission(j)?;
        self.same_task(j, &event["native"])?;
        Ok(response)
    }
    fn status(&self, j: &Job, query: impl FnOnce() -> Result<Reply>) -> Result<Reply> {
        let destination = path(self.root, STATUS)?;
        // 完成验收后历史证据只读；在验收前，查询失败不允许沿用旧的成功状态。
        let frozen = path(self.root, RESULT)?.try_exists()?;
        // 先核对原派发链。未绑定时只返回观察结果，不覆盖此前可能用于人工核查的状态。
        let mut binding = recovery::inspect(self, j)?;
        if !frozen && binding["submission"] == "bound" {
            recovery::preserve_legacy(self, j, &destination)?;
            run_store::write_json(
                &destination,
                &json!({"run_id":j.run_id,"phase":Phase::Unknown}),
            )?;
        }
        let response = query().map_err(|err| {
            if !frozen && binding["submission"] == "bound" {
                if let Some(hint) = review::read(self, j).failure_hint {
                    return err.context(hint.message());
                }
            }
            err
        })?;
        let s = output(&response.0)?;
        // 查询期间回执也可能发生变化；有过绑定的任务须再次核验才能更新状态。
        if binding["submission"] == "bound" {
            binding = recovery::inspect(self, j)?;
        }
        if binding["submission"] != "bound" {
            binding["observation"] =
                json!({"state":s["state"],"task":s["task"],"project":s["project"]});
            binding["phase"] = json!(Phase::Unknown);
            return Ok((binding.to_string(), Vec::new()));
        }
        let task = self.same_task(j, &s)?;
        if !frozen {
            let mut observed = json!({"run_id":j.run_id,"phase":phase(&s),"native":s});
            // 先固定终态时的输入输出，防止在独立回读之前被同名工程或场文件顶替。
            if phase(&s) == Phase::Ended {
                if let Some(raw) = s["current_result"].as_str().filter(|v| !v.is_empty()) {
                    let result = resolve_case_path(self.root, raw)?;
                    ensure!(
                        result.parent() == Some(path(self.root, "03_project")?.as_path()),
                        "末场不属于当前工程目录"
                    );
                    observed["dat_sha256"] = json!(sha256(&result)?);
                    observed["qfx_sha256"] = json!(sha256(&path(self.root, &j.qfx)?)?);
                }
            }
            recovery::apply_cancel(self.root, j, task, &mut observed)?;
            run_store::write_json(&destination, &observed)?;
            if let Some(intent) = observed.get("cancel_intent") {
                let mut detail = s;
                detail["cancel_intent"] = intent.clone();
                detail["phase"] = observed["phase"].clone();
                if matches!(phase(&detail), Phase::Running | Phase::Submitted)
                    && intent["decision"] != "rejected"
                {
                    detail["next"] = json!("取消已受理或待核查，仍须查询原任务，不得重复取消");
                }
                return Ok((detail.to_string(), response.1));
            }
        }
        Ok(response)
    }
    fn cancel(&self, j: &Job, task: u64, send: impl FnOnce() -> Result<Reply>) -> Result<Reply> {
        let binding = recovery::inspect(self, j)?;
        ensure!(
            binding["submission"] == "bound",
            "取消未下发：{}；{}",
            binding["reason"].as_str().unwrap_or("未核实任务"),
            binding["next"].as_str().unwrap_or("请人工核查")
        );
        let state = read(&path(self.root, STATUS)?)?;
        let s = &state["native"];
        ensure!(
            state["run_id"] == j.run_id
                && self.same_task(j, s)? == task
                && matches!(s["state"].as_str(), Some("submitted" | "running")),
            "不是本次在算的原生任务，请先查询 solver_status"
        );
        ensure!(
            !path(self.root, RESULT)?.try_exists()? && state["phase"] != "cancel_requested",
            "已验收或已请求取消，未再次发送"
        );
        let destination = path(self.root, STATUS)?;
        let (mut intent, record) = recovery::begin_cancel(self.root, j, task)?;
        run_store::write_json(
            &destination,
            &json!({"run_id":j.run_id,"phase":Phase::Unknown}),
        )?;
        // 配方在厂商进程中再次核对任务号，返回值只表示收到请求，不能标记为已停止。
        let response = send().context("取消传输结果不明，保留意图；仅查询原任务，不重发")?;
        let receipt = output(&response.0)?;
        if receipt["task"] == task && receipt["cancel_requested"].is_boolean() {
            intent["decision"] = json!(if receipt["cancel_requested"] == true {
                "accepted"
            } else {
                "rejected"
            });
            intent["receipt"] = receipt.clone();
            run_store::write_json(&record, &intent)?;
        }
        ensure!(
            receipt["task"] == task && receipt["cancel_requested"] == true,
            "原生取消请求未确认，请查询 solver_status"
        );
        run_store::write_json(
            &destination,
            &json!({"run_id":j.run_id,"phase":Phase::CancelRequested,"native":s,"cancel":receipt}),
        )?;
        Ok(response)
    }
    fn collect(&self, j: &Job) -> Result<Value> {
        let setup = self.check_binding(j)?;
        let state = read(&path(self.root, STATUS)?)
            .context("先调用 solver_status 读取原任务终态，勿重复提交")?;
        let s = &state["native"];
        let task = self.same_task(j, s)?;
        ensure!(
            recovery::inspect(self, j)?["submission"] == "bound",
            "提交证据变更，请人工核查"
        );
        ensure!(
            state["run_id"] == j.run_id && phase(s) == Phase::Ended,
            "原生任务尚未正常结束，请查询 solver_status"
        );
        let dir = path(self.root, "03_project")?;
        let qfx = path(self.root, &j.qfx)?;
        let (step, dat) = solver::validation::final_field(&dir)?;
        let current = resolve_case_path(
            self.root,
            s["current_result"].as_str().context("宿主未返回末场")?,
        )?;
        ensure!(
            current.canonicalize()? == dat.canonicalize()?
                && step > 0
                && s["step"].as_u64().is_none_or(|n| n == step),
            "原生任务步号或加载的 DAT 与独立回读不符"
        );
        let monitors = solver::monitors::for_report(self.root, &setup)
            .context("缺少同一工程、同一末步的质量、静压、残差或独立读场证据")?;
        let limit = setup["solver"]["residual_limit"]
            .as_f64()
            .filter(|v| *v > 0.0)
            .context("缺少收敛判据")?;
        ensure!(
            monitors["iteration"] == step
                && monitors["residuals"]
                    .as_object()
                    .is_some_and(|r| r.len() == 4
                        && r.values()
                            .all(|v| v.as_f64().is_some_and(|x| x >= 0. && x <= limit))),
            "监测步号或逐方程残差不满足求解设置"
        );
        let dat_hash = sha256(&dat)?;
        let qfx_hash = sha256(&qfx)?;
        // 已签收的 v1 记录用不可变 result.json 对照；新验收还必须匹配宿主终态时的指纹。
        if state.get("dat_sha256").is_some() || !path(self.root, RESULT)?.try_exists()? {
            check_terminal_hashes(&state, &qfx_hash, &dat_hash)?;
        }
        Ok(
            json!({"schema":1,"run":j,"native_task":task,"artifact_type":SESSION,
            "qfx_sha256":qfx_hash,"dat_sha256":dat_hash,"dat":dat.file_name().and_then(|p|p.to_str()),
            "units":{"mass":"kg/s","imbalance":"%","pressure":"Pa","residual":"1"},
            "residual_limit":limit,"monitors":monitors}),
        )
    }
}

fn check_terminal_hashes(state: &Value, qfx_hash: &str, dat_hash: &str) -> Result<()> {
    ensure!(
        state["dat_sha256"] == dat_hash && state["qfx_sha256"] == qfx_hash,
        "宿主终态之后 DAT 或 QFX 发生变化，请核对求解来源"
    );
    Ok(())
}

/// 验收与读回为同一入口；复查时重新验算并逐项对比，绝不把历史 JSON 当作当前证据。
fn session(local: &Local, j: &Job, issue: bool) -> Result<Value> {
    let p = path(local.root, RESULT)?;
    let evidence = Dispatcher(local).collect(j, issue && !p.try_exists()?)?;
    if !p.try_exists()? && issue {
        run_store::write_json(&p, &evidence)?;
    } else {
        // JSON 数字按同一解码路径比较，避免序列化末位舍入差异。
        let normalized: Value = serde_json::from_slice(&serde_json::to_vec(&evidence)?)?;
        ensure!(
            read(&p)? == normalized,
            "末场、工程或监测表与本次验收不一致"
        );
    }
    Ok(evidence)
}

/// 仅在 qflux_verify 完成日志、残差和官方独立读场之后签发会话。旧案例没有票据。
pub(crate) fn verify(root: &Path) -> Result<Option<Value>> {
    let Some(j) = load(root)? else {
        return Ok(None);
    };
    session(
        &Local {
            root,
            host: &j.host,
        },
        &j,
        true,
    )
    .map(Some)
}

pub(crate) fn audit(root: &Path) -> Result<Option<Value>> {
    let Some(j) = load(root)? else {
        return Ok(None);
    };
    session(
        &Local {
            root,
            host: &j.host,
        },
        &j,
        false,
    )
    .map(Some)
}

fn collect_images(
    local: &Local,
    j: &Job,
    id: &str,
    evidence: &Value,
    response: &str,
) -> Result<()> {
    let batch = output(response)?;
    let images = crate::report::native::Images::read(local.root);
    let fields = batch["images"].as_array().context("缺少原生图回执")?;
    ensure!(
        batch["qfx_sha256"] == evidence["qfx_sha256"]
            && batch["dat_sha256"] == evidence["dat_sha256"]
            && images.fields.len() == fields.len()
            && images.chart.is_some(),
        "原生图未与本次结果成套匹配；请检查残差窗口并用新编号重导，勿重算"
    );
    let (latest, _) = crate::report::native::latest(local.root).context("找不到当前导出批次")?;
    ensure!(latest == id, "最新导出操作已变更，未签收旧图");
    let files = images
        .fields
        .iter()
        .chain(images.chart.iter())
        .map(|p| json!({"file":p.file,"sha256":p.hash}))
        .collect::<Vec<_>>();
    run_store::write_json(
        &path(local.root, NATIVE)?,
        &json!({"schema":1,"uses":POST,"adapter_version":VERSION,
        "artifact_type":IMAGES,"step_id":"figures","input":SESSION,"run_id":j.run_id,"worker":j.worker,
        "host":j.host,"job_id":id,"dat_sha256":evidence["dat_sha256"],"qfx_sha256":evidence["qfx_sha256"],"files":files}),
    )
}

/// 导出记录不代替图像校验。生成报告时重新核对最新一批原始 PNG 和绑定宿主。
pub(crate) fn native_receipt(root: &Path, ev: &Value) -> Result<Option<Value>> {
    let file = path(root, NATIVE)?;
    if !file.try_exists()? {
        return Ok(None);
    }
    let r = read(&file)?;
    let (id, _) = crate::report::native::latest(root).context("缺少当前工程的原生图片回执")?;
    ensure!(
        identifier(&id)
            && r["job_id"] == id
            && r["run_id"] == ev["run"]["run_id"]
            && r["host"] == ev["run"]["host"]
            && r["artifact_type"] == IMAGES
            && r["uses"] == POST
            && r["dat_sha256"] == ev["dat_sha256"]
            && r["qfx_sha256"] == ev["qfx_sha256"],
        "旧图、批次或末场来源不符，不能签收"
    );
    let op = read(&path(
        root,
        &format!("00_agent/gui_operations/op-{id}.json"),
    )?)?;
    let imgs = crate::report::native::Images::read(root);
    let files = imgs
        .fields
        .iter()
        .chain(imgs.chart.iter())
        .map(|p| json!({"file":p.file,"sha256":p.hash}))
        .collect::<Vec<_>>();
    ensure!(
        op["host"] == r["host"] && r["files"] == json!(files) && imgs.chart.is_some(),
        "原生图变更、缺失或来源不符"
    );
    Ok(Some(r))
}

/// MSH 本身没有单位字段。只在与原 MSH、单区米制 CGNS、STEP 回读和输入指纹都匹配时消除误告警。
pub(crate) fn metric_handoff(root: &Path, setup: &Value) -> bool {
    setup["mesh"]["artifact_type"] == MESH
        && setup["mesh"]["sha256"]
            .as_str()
            .is_some_and(|digest| inputs::capture(root, digest).is_ok())
}

/// 所有真正发送仍走原 GUI 操作日志和 MCP。查询与取消绝不走提交路径。
pub(crate) fn dispatch(
    root: &Path,
    host: &str,
    args: &Value,
    send: impl FnOnce() -> Result<Reply>,
) -> Result<Reply> {
    let action = args["action"].as_str().unwrap_or_default();
    if !matches!(
        action,
        "start_solver" | "solver_status" | "cancel_solver" | "export_slice"
    ) {
        return send();
    }
    let local = Local { root, host };
    let id = args["operation_id"].as_str().unwrap_or_default();
    let Some(j) = load(root)? else {
        ensure!(action != "cancel_solver", "没有本执行器提交的任务");
        if action != "start_solver"
            || !crate::precheck::latest_setup(root)
                .is_some_and(|(_, s)| s["mesh"]["artifact_type"] == MESH)
        {
            return send();
        }
        return Dispatcher(&local).launch(id, send);
    };
    ensure!(host == j.host, "原生会话不可跨宿主，原宿主为 {}", j.host);
    let dispatch = Dispatcher(&local);
    match action {
        "solver_status" => dispatch.status(&j, send),
        "cancel_solver" => {
            dispatch.cancel(&j, args["task_id"].as_u64().context("未指定任务号")?, send)
        }
        "export_slice" => {
            local.probe()?;
            let evidence = session(&local, &j, false)?;
            let reply = send()?;
            collect_images(&local, &j, id, &evidence, &reply.0)?;
            Ok(reply)
        }
        _ => bail!(
            "本工程已登记操作 {}，未重复提交；请用 --inspect-submission 案例根目录 核对原票据及 solver_status",
            j.job_id
        ),
    }
}

/// 本地只读核查，不加载用户配置、不探测进程、不写历史状态。
pub(crate) fn inspect_submission(root: &Path) -> Result<Value> {
    let j = match load(root) {
        Ok(job) => job.context("本案例没有标准提交票据")?,
        Err(_) => return Ok(review::damaged_ticket(root)),
    };
    let local = Local {
        root,
        host: &j.host,
    };
    let mut restored = review::read(&local, &j);
    if let Some(hint) = restored.failure_hint {
        restored.binding["failure_hint"] = json!(hint);
    }
    Ok(restored.binding)
}
