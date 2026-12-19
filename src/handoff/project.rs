//! 新建工程的状态来自磁盘回执，不从计划、进度条、文件名或模型自述推算。
use super::*;
use crate::validation::sha256;

const VERIFIED: &str = "00_agent/checks/accepted-project.json";

/// 已有提交、未决写请求和旧末场优先于新建/启动。早期回执没有 action，仍识别 submitted。
pub(super) fn prior_work(root: &Path) -> Option<String> {
    let dir = "00_agent/gui_operations";
    if root.join(dir).exists() {
        let Some(paths) = files(root, dir, ".json") else {
            return Some(hold("GUI 记录无法完整核对，先核查宿主"));
        };
        for path in paths {
            let Some(r) = path.to_str().and_then(|p| record(root, p)) else {
                return Some(hold("GUI 回执不完整，勿重发"));
            };
            if r["action"] == "start_solver" {
                return Some(if r["state"] == "failed" {
                    diagnose()
                } else {
                    status()
                });
            }
            if !matches!(r["state"].as_str(), Some("done" | "failed")) {
                return Some(hold(
                    "GUI 操作仍在执行或状态未知，核对原 operation_id，不重发",
                ));
            }
            if r["state"] == "done"
                && r["output"]
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s.trim()).ok())
                    .is_some_and(|v| v["submitted"] == true)
            {
                return Some(status());
            }
        }
    }
    if root.join("03_project/qflux_runs/latest_job.json").exists() {
        return Some(hold("已有后台任务，核对任务记录，不提交 GUI 求解"));
    }
    if let Some(data) = files(root, "03_project", ".dat") {
        if !data.is_empty() {
            return Some(verify());
        }
    }
    if let Some(qfx) = files(root, "03_project", ".qfx").and_then(only) {
        let log = qfx
            .with_file_name(format!("{}_data", qfx.file_stem()?.to_str()?))
            .join("solver.log");
        if log.exists() {
            return Some(status());
        }
    }
    None
}

/// 同目录同名且仅有一套，必须与 setup 的网格路径和摘要一致。歧义不猜。
fn bundle(root: &Path, checked_mesh: Option<(&Path, &str)>) -> Option<(PathBuf, Value)> {
    let qfx = only(files(root, "03_project", ".qfx")?)?;
    let setup = only(files(root, "03_project", ".setup.json")?)?;
    if setup != qfx.with_extension("setup.json") {
        return None;
    }
    let doc = record(root, setup.to_str()?)?;
    let mesh = file(root, doc["mesh"]["source_cgns"].as_str()?)?;
    if file(root, doc["files"]["QFlux"].as_str()?)? != qfx
        || match checked_mesh {
            Some((path, digest)) => mesh != path || doc["mesh"]["sha256"] != digest,
            None => {
                mesh != only(files(root, "02_mesh", ".cgns")?)?
                    || doc["mesh"]["sha256"] != sha256(&mesh).ok()?
            }
        }
    {
        return None;
    }
    let stamp = json!({"qfx": relative(root,&qfx)?, "sha256":sha256(&qfx).ok()?,
        "setup": sha256(&setup).ok()?, "mesh": doc["mesh"]["sha256"]});
    Some((qfx, stamp))
}

fn accepted(root: &Path) -> Option<PathBuf> {
    let (qfx, stamp) = bundle(root, None)?;
    (record(root, VERIFIED)? == stamp).then_some(qfx)
}

pub(super) fn open() -> String {
    gui(
        "open_project",
        json!({}),
        &[],
        "确认当前为目标工程或空白窗口；已打开则复用",
    )
}

/// 仅由实际 QFX 独立回读成功分支写签收记录。记录只用于导航，不替代任何生产准入检查。
pub(crate) fn checked_project(wf: &Workflow, input: &Path, hash: &str) -> Option<String> {
    let root = Path::new(&wf.case_dir);
    let (qfx, stamp) = bundle(root, None)?;
    if qfx != file(root, input.to_str()?)? || stamp["sha256"] != hash {
        return None;
    }
    crate::run_store::write_json(&resolve_case_path(root, VERIFIED).ok()?, &stamp).ok()?;
    if !wf.mesh_done || wf.solve_done {
        return resume(wf);
    }
    Some(prior_work(root).unwrap_or_else(open))
}

pub(super) fn next(
    root: &Path,
    mesh: &Path,
    expected: &Path,
    digest: &str,
    zone: &Value,
    ready: fn() -> String,
) -> Option<String> {
    let qfxs = files(root, "03_project", ".qfx")?;
    if !qfxs.is_empty() || !files(root, "03_project", ".setup.json")?.is_empty() {
        let (qfx, stamp) = bundle(root, Some((mesh, digest)))?;
        if record(root, VERIFIED).as_ref() == Some(&stamp) {
            return Some(ready());
        }
        return validate(root, &qfx, expected, "仅回读已保存工程，不重新初始化");
    }
    if crate::precheck::latest_setup(root).is_some() {
        return None;
    }
    let draft = "00_agent/gui-project.json";
    if root.join(draft).exists() {
        let state = record(root, draft)?;
        if state["digest"] != digest || file(root, state["input"].as_str()?)? != mesh {
            return Some(hold("草稿与网格来源不符，不复用旧工程"));
        }
        let next = state["next"].as_str()?;
        if !matches!(next, "set_material" | "convert_boundary" | "save_project") {
            return None;
        }
        // 仅传递该动作白名单中的有限数值，缺少的工况由模型按用户要求补齐。
        let mut args = json!({});
        let mut need = Vec::new();
        for &key in crate::tools::solver::project::fields(next)? {
            let value = &state["suggested"][key];
            let valid = value.as_f64().is_some_and(|x| {
                x.is_finite()
                    && match key {
                        "speed_m_s" => x >= 0.0,
                        "gauge_pa" => true,
                        _ => x > 0.0,
                    }
            });
            if valid {
                args[key] = value.clone();
            } else {
                need.push(key);
            }
        }
        let pid = state["pid"].as_u64()?;
        return Some(gui(
            next,
            args,
            &need,
            &format!("仅原 GUI {pid}；以最新用户工况为准"),
        ));
    }
    let mut args = json!({"action":"init_project","input":relative(root,mesh)?});
    let mut need = vec![];
    for (key, default) in [("inlet", "inlet"), ("outlet", "outlet"), ("wall", "Wall")] {
        if !zone["surfaces"]
            .as_array()?
            .iter()
            .any(|s| s["name"] == default)
        {
            need.push(key);
        }
    }
    if need.is_empty() {
        crate::tools::solver::project::bind(root, &args, &mut Value::Object(Default::default()))
            .ok()?;
    }
    args.as_object_mut()?.remove("action");
    let mut condition = "仅空白窗口、单区稳态等温液体层流；含导入；按工况补 cores/max_iterations/residual_limit，可带后续四个参数".to_owned();
    if !need.is_empty() {
        let names: Vec<_> = zone["surfaces"]
            .as_array()?
            .iter()
            .map(|s| s["name"].as_str())
            .collect::<Option<_>>()?;
        if names.len() != 3
            || names
                .iter()
                .any(|n| n.is_empty() || n.len() > 128 || n.chars().any(char::is_control))
        {
            return None;
        }
        condition.push_str(&format!("；按用户工况匹配边界名 {names:?}"));
    }
    Some(gui("init_project", args, &need, &condition))
}

pub(super) fn inspected(wf: &Workflow, event: &Value) -> Option<String> {
    let root = Path::new(&wf.case_dir);
    let solver = &event["solver"];
    if matches!(
        solver["state"].as_str(),
        Some("submitted" | "running" | "failed" | "unknown")
    ) {
        return Some(solver_state(root, solver));
    }
    if let Some(path) = event["project"].as_str().filter(|s| !s.is_empty()) {
        if file(root, path)? != accepted(root)? {
            return None;
        }
        if wf.solve_done {
            return Some(post(wf));
        }
        if let Some(note) = prior_work(root) {
            return Some(note);
        }
        if wf.mesh_done
            && event["result"] == ""
            && event["zone_count"].as_u64()? > 0
            && matches!(solver["state"].as_str(), Some("idle" | "succeeded"))
        {
            return Some(call(
                "qflux_precheck",
                json!({}),
                &[],
                "当前 QFX 已绑定；仅检查，不启动",
            ));
        }
        return None;
    }
    if event["project"] == "" && event["result"] == "" {
        if let Some(draft) = record(root, "00_agent/gui-project.json") {
            if files(root, "03_project", ".qfx")?.is_empty() {
                if draft["pid"].as_u64().is_none()
                    || event["pid"] != draft["pid"]
                    || event["zone_count"] != 1
                {
                    return Some(hold("当前窗口与草稿不符，先核对原宿主，不重新初始化"));
                }
                return resume(wf);
            }
        }
        if event["zone_count"] == 0 {
            return resume(wf);
        }
    }
    None
}

/// 限定为当前回执、当前工程、首算。绝不在建议器里调用 solve_gate（会消耗重试额度）。
pub(crate) fn prechecked(wf: &Workflow, passed: bool) -> Option<String> {
    if !passed {
        return Some(hold("先处理预检阻断，禁止启动或自动豁免"));
    }
    // 再核对网格、清单与签收指纹。只将仍可打开的已验收工程推进为首算建议。
    guide(wf, || {
        gui(
            "start_solver",
            json!({}),
            &[],
            "仅用户明确要求首算、当前窗口为已验收工程且空闲时，提交一次",
        )
    })
}

/// QFX 可能因求解器写回发生变化。检查原签收的路径、setup 和网格仍相同；
/// 不更新签收记录，不把一个成功码当成末场验收，也不因此允许再次提交。
fn completed_project(root: &Path, event: &Value) -> Option<bool> {
    let project = file(root, event["project"].as_str()?)?;
    let (qfx, stamp) = bundle(root, None)?;
    let original = record(root, VERIFIED)?;
    if project != qfx
        || ["qfx", "setup", "mesh"]
            .iter()
            .any(|k| original[*k] != stamp[*k])
    {
        return None;
    }
    if original == stamp {
        return Some(true);
    }
    let result = file(root, event["current_result"].as_str()?)?;
    Some(crate::tools::solver::completed_gui_field(&project, &result))
}

pub(super) fn solver_state(root: &Path, event: &Value) -> String {
    match event["state"].as_str() {
        Some("submitted" | "running") => {
            hold("已提交，等待后再查 solver_status；不要循环轮询或重投")
        }
        Some("failed") => diagnose(),
        Some("succeeded") => {
            if event["exit_code"] == 0 && completed_project(root, event) == Some(true) {
                verify()
            } else {
                hold("成功码未绑定当前已验收工程，先核对末场来源，禁止重投")
            }
        }
        _ => hold("空闲或状态未明不等于求解成功，不据此提交或重投"),
    }
}
