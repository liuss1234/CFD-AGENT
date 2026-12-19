//! 只给下一步建议。输入来自已验收的工件、固定动作回执或明确的闸门结果。
//! 不代为执行，不修改完成标志，不用自然语言日志推断成功。

use crate::{tools::common::paths::resolve_case_path, workflow::Workflow};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

mod project;
pub(crate) use project::{checked_project, prechecked};
#[cfg(test)]
mod tests;

const MAX_RECORD: u64 = 512 * 1024;
const MAX_FILES: usize = 256;
const NEXT: &str = "下一步：";

/// args 仅放已知参数；缺工况时单独列出字段，不用虚构的 0、空串或默认水物性占位。
fn call(tool: &str, args: Value, need: &[&str], condition: &str) -> String {
    let mut packet = json!({"tool": tool, "args": args});
    if !need.is_empty() {
        packet["need"] = json!(need);
    }
    if !condition.is_empty() {
        packet["when"] = json!(condition);
    }
    format!("{NEXT}{packet}")
}

fn gui(action: &str, mut args: Value, need: &[&str], condition: &str) -> String {
    debug_assert!(crate::tools::GUI_ACTIONS.contains(&action));
    args["action"] = json!(action);
    if !matches!(action, "inspect" | "solver_status") {
        // 新动作分配新编号；已有动作的重试必须沿用原编号，不能把建议当作重试授权。
        args["operation_id"] = json!(format!("{}-{}", action, crate::run_store::unique_id()));
    }
    call("qflux_execute", args, need, condition)
}

fn hold(reason: &str) -> String {
    format!("{NEXT}{}", json!({"hold":reason}))
}

fn status() -> String {
    gui("solver_status", json!({}), &[], "核对已有任务，不重复提交")
}

fn verify() -> String {
    call(
        "qflux_verify",
        json!({}),
        &[],
        "核验当前工程残差及末场，不重启",
    )
}

fn diagnose() -> String {
    call(
        "qflux_diagnose",
        json!({"stage":"solve"}),
        &[],
        "只诊断，不重投",
    )
}

fn report() -> String {
    call(
        "qflux_report",
        json!({}),
        &[],
        "默认同时交付 HTML 和配套复现卡，按回执给出路径；已通过验图的原图不再重导",
    )
}

fn post(wf: &Workflow) -> String {
    // 旧版将空白 PNG 算作成功。恢复时按当前工程与实际像素检查，不能径直复用旧报告。
    if !wf.case_dir.is_empty() {
        if let Some(args) = crate::report::native::blank_chart_slice(Path::new(&wf.case_dir)) {
            return gui("export_slice", args, &[], "仅在需要曲线时重新导图一次：上次曲线为空或失效，已知截面参数可沿用。无需查 API 或写验图脚本，不重算");
        }
    }
    if wf.post_done {
        return report();
    }
    gui(
        "export_slice",
        json!({}),
        &["axis"],
        "需要附图时先打开后处理与 Residual 窗口，按需求补 position_m、field；缺图不重绘，仅数值报告可直接 qflux_report",
    )
}

/// 面向新建单区的推荐只使用案例内普通文件，拒绝未解析路径、目录链接、超大或损坏记录。
fn file(root: &Path, raw: &str) -> Option<PathBuf> {
    let path = resolve_case_path(root, raw).ok()?;
    let meta = path.metadata().ok()?;
    (meta.is_file() && meta.len() > 0).then_some(path)
}

fn record(root: &Path, raw: &str) -> Option<Value> {
    let path = file(root, raw)?;
    if path.metadata().ok()?.len() > MAX_RECORD {
        return None;
    }
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

fn relative(root: &Path, path: &Path) -> Option<String> {
    let base = resolve_case_path(root, ".").ok()?;
    let s = path.strip_prefix(base).ok()?.to_str()?.replace('\\', "/");
    (s.len() <= 512 && !s.chars().any(char::is_control)).then_some(s)
}

/// 多候选不能取文件名排序最后一个。读取目录失败、存在链接或超限都停止推断。
fn files(root: &Path, dir: &str, suffix: &str) -> Option<Vec<PathBuf>> {
    let folder = root.join(dir);
    if !crate::case_history::plain_directory(&folder) {
        return None;
    }
    let mut list = Vec::new();
    for (i, entry) in std::fs::read_dir(folder).ok()?.enumerate() {
        if i >= MAX_FILES {
            return None;
        }
        let entry = entry.ok()?;
        if entry
            .file_name()
            .to_str()?
            .to_ascii_lowercase()
            .ends_with(suffix)
        {
            if !entry.file_type().ok()?.is_file() {
                return None;
            }
            list.push(file(root, entry.path().to_str()?)?);
        }
    }
    Some(list)
}

fn only(mut list: Vec<PathBuf>) -> Option<PathBuf> {
    if list.len() == 1 {
        list.pop()
    } else {
        None
    }
}

fn validate(root: &Path, input: &Path, expected: &Path, condition: &str) -> Option<String> {
    Some(call(
        "qflux_validate",
        json!({
            "input":relative(root, input)?, "expected":relative(root,expected)?
        }),
        &[],
        condition,
    ))
}

/// 已有模板才提示执行；禁止把文件夹里任意 Python 文件当作建模脚本。
pub(crate) fn geometry(wf: &Workflow) -> Option<String> {
    let root = Path::new(&wf.case_dir);
    if wf.case_dir.is_empty() || !wf.geometry_done || wf.mesh_done {
        return None;
    }
    if !files(root, "02_mesh", ".cgns")?.is_empty() {
        return resume(wf);
    }
    let geo = only(files(root, "02_mesh", ".geo")?)?;
    let output = geo.with_extension("msh");
    if output.try_exists().ok()? {
        return None;
    }
    Some(call(
        "run_mesh",
        json!({"input":relative(root,&geo)?,
        "output":relative(root,&output)?, "dimension":3}),
        &[],
        "确认该 GEO 是本次三维网格输入",
    ))
}

/// 只有网格类型与命名已由 run_mesh 验收、脚本存在时才构造命令；单位未知时要求显式选择。
pub(crate) fn exporter(
    root: &Path,
    mesh: &Path,
    script: &Path,
    bin: &Path,
    units: Option<&str>,
) -> Option<String> {
    let mesh = file(root, mesh.to_str()?)?;
    if mesh.parent()? != resolve_case_path(root, "02_mesh").ok()?
        || !script.is_file()
        || !bin.join("vtkcgns-9.3.dll").is_file()
    {
        return None;
    }
    if mesh.with_extension("cgns").try_exists().ok()?
        || mesh.with_extension("expected.json").try_exists().ok()?
    {
        return Some(hold("同名导出目标已存在，先核对来源，不覆盖"));
    }
    let mut argv = vec![
        script.to_str()?.to_owned(),
        relative(root, &mesh)?,
        "--freecad-bin".into(),
        bin.to_str()?.to_owned(),
    ];
    let mut need = Vec::new();
    if let Some(unit @ ("m" | "mm")) = units {
        argv.extend(["--units".into(), unit.into()]);
    } else {
        need.push("在 args 数组末尾追加 --units 及原坐标单位 m 或 mm");
    }
    Some(call(
        "run_command",
        json!({"program":"python","args":argv}),
        &need,
        "需要米制 CGNS 时，在案例根执行",
    ))
}

/// 识别随包导出器而非任意标准输出的文件名；脚本成功仍不等同于 QFLUX 已验收。
pub(crate) fn exported(root: &Path, args: &[String], script: &Path) -> Option<String> {
    if args.len() < 2 || Path::new(&args[0]).canonicalize().ok()? != script.canonicalize().ok()? {
        return None;
    }
    let src = file(root, &args[1])?;
    if src.parent()? != resolve_case_path(root, "02_mesh").ok()?
        || !src.extension()?.eq_ignore_ascii_case("msh")
    {
        return None;
    }
    let mesh = file(root, src.with_extension("cgns").to_str()?)?;
    let manifest = file(root, src.with_extension("expected.json").to_str()?)?;
    let expected = record(root, manifest.to_str()?)?;
    if expected["units"] != "m" || expected["sha256"] != crate::validation::sha256(&mesh).ok()? {
        return Some(hold("导出清单与网格摘要或单位不一致，停止交接"));
    }
    validate(root, &mesh, &manifest, "独立验收，不用自编回读脚本")
}

/// 新轮次与 get_state 复用同一条建议。没有 CGNS 时只接受唯一候选和仍然匹配的网格回读。
pub(crate) fn current(cfg: &crate::config::Config, wf: &Workflow) -> Option<String> {
    if !cfg.qflux.live_gui || wf.case_dir.trim().is_empty() {
        return None;
    }
    if let Some(hint) = resume(wf) {
        return Some(hint);
    }
    let root = Path::new(&wf.case_dir);
    if !wf.geometry_done || !files(root, "02_mesh", ".cgns")?.is_empty() {
        return None;
    }
    if !wf.mesh_done {
        return geometry(wf);
    }
    if !cfg.enabled_skills.iter().any(|s| s == "freecad-gmsh-qflux") {
        return None;
    }
    let mesh = only(files(root, "02_mesh", ".msh")?)?;
    let (_, report) = crate::precheck::latest_report(root, "mesh")?;
    if report["valid"] != true
        || !crate::tools::mesh::is_named_hex_pipe(&report)
        || report["input_sha256"] != crate::validation::sha256(&mesh).ok()?
    {
        return None;
    }
    let script = crate::skill::skills_root().join("freecad-gmsh-qflux/scripts/export_hex_cgns.py");
    exporter(
        root,
        &mesh,
        &script,
        Path::new(cfg.geometry.exe.trim()).parent()?,
        report["units"].as_str(),
    )
}

/// 在每轮开始、get_state 和文件失效后按当前证据重新计算，不存储可过期的动作队列。
pub(crate) fn resume(wf: &Workflow) -> Option<String> {
    guide(wf, project::open)
}

/// 只有网格、清单、QFX 和 setup 都匹配，且不存在既有任务时，才生成就绪动作。
fn guide(wf: &Workflow, ready: fn() -> String) -> Option<String> {
    if wf.case_dir.trim().is_empty() {
        return None;
    }
    let root = Path::new(&wf.case_dir);
    if wf.solve_done {
        return Some(post(wf));
    }
    if let Some(reason) = project::prior_work(root) {
        if reason == status() && crate::report::native::blank_chart_slice(root).is_some() {
            return Some(call("qflux_verify", json!({}), &[],
                "旧曲线为空或失效，当前 QFX、末场与导图回执一致。若仅续做后处理，先独立回读末场，不提交求解；不据此恢复几何或网格验收"));
        }
        return Some(reason);
    }
    let mesh = only(files(root, "02_mesh", ".cgns")?)?;
    let digest = crate::validation::sha256(&mesh).ok()?;
    let checked = record(root, &format!("00_agent/checks/cgns-{digest}.json"));
    let expected = checked
        .as_ref()
        .and_then(|v| v["expected"].as_str())
        .and_then(|s| file(root, s))
        .or_else(|| file(root, mesh.with_extension("expected.json").to_str()?))?;
    let manifest = record(root, expected.to_str()?)?;
    if manifest["units"] != "m" || (!manifest["sha256"].is_null() && manifest["sha256"] != digest) {
        return Some(hold("CGNS 配套清单已变化，先复核来源"));
    }
    if !wf.mesh_done || checked.is_none() {
        if !wf.geometry_done && !wf.mesh_done {
            return None;
        }
        return validate(
            root,
            &mesh,
            &expected,
            "网格未验收或已失效，确认几何仍匹配后重验",
        );
    }
    let receipt = checked?;
    if receipt["expected_sha256"]
        .as_str()
        .is_some_and(|digest| crate::validation::sha256(&expected).as_deref().ok() != Some(digest))
    {
        return validate(root, &mesh, &expected, "清单在验收后有改动，先重验 CGNS");
    }
    if receipt["sha256"] != digest
        || file(root, receipt["input"].as_str()?)? != mesh
        || receipt["validation"]["passed"] != true
        || receipt["validation"]["units"] != "m"
        || receipt["validation"]["zone_count"] != 1
        || receipt["validation"]["boundary_count"] != 3
        || receipt["motion"] != 0
        || receipt["interfaces"] != 0
    {
        return None;
    }
    if let Some(issue) = crate::tools::solver::project::scale_issue(root, &receipt["zone"]) {
        return Some(hold(&issue));
    }
    project::next(root, &mesh, &expected, &digest, &receipt["zone"], ready)
}

/// 固定动作的末行是内置配方输出的 JSON。只读白名单字段，不信任脚本或文档内的 next 文本。
pub(crate) fn gui_result(wf: &Workflow, raw: &str, output: &str) -> Option<String> {
    let args: Value = serde_json::from_str(raw).ok()?;
    let action = args["action"].as_str()?;
    let event: Value =
        serde_json::from_str(output.lines().rev().find(|l| !l.trim().is_empty())?).ok()?;
    let root = Path::new(&wf.case_dir);
    match action {
        "init_project" | "set_material" | "convert_boundary" if event["action"] == action => {
            resume(wf)
        }
        "save_project" if event["saved"] == true => resume(wf),
        "open_project" | "inspect" => project::inspected(wf, &event),
        "start_solver" if event["submitted"] == true => Some(status()),
        "solver_status" => Some(project::solver_state(root, &event)),
        "set_boundary" if event["changed"] == true => Some(hold(
            "内存边界已变更，另存并同步 setup 后重新验收，不能直接求解",
        )),
        "export_slice"
            if wf.solve_done && event["images"].as_array().is_some_and(|a| !a.is_empty()) =>
        {
            Some(report())
        }
        _ => None,
    }
}

pub(crate) fn verified(wf: &Workflow) -> Option<String> {
    wf.solve_done.then(|| post(wf))
}
