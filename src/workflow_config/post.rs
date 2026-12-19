//! 后处理识别沿用现有词表与可读性规则，阶段及完成标志使用内置声明。
use crate::workflow::{Stage,Workflow};
use crate::progress::{snapshot,result_file,Snapshot};
use serde_json::Value;
use std::path::{Path,PathBuf};
fn declaration() -> anyhow::Result<&'static super::StageConfig> {
 super::builtin()?.stages.iter().find(|stage| stage.post_action).ok_or_else(||anyhow::anyhow!("内置后处理声明缺失"))
}
pub fn solver_context(wf: &Workflow) -> bool {
    wf.solve_done || matches!(wf.stage, Stage::Solve | Stage::Post | Stage::Done)
}

pub fn requested(text: &str, wf: &Workflow) -> bool {
    if !solver_context(wf) {
        return false;
    }
    let text = text.to_lowercase();
    [
        "后处理",
        "出结果",
        "输出结果",
        "查看结果",
        "看结果",
        "生成结果",
        "云图",
        "流线",
        "结果图片",
        "结果数据",
        "残差曲线",
        "统计流量",
        "压降统计",
        "postprocess",
        "post-process",
    ]
    .iter()
    .any(|word| text.contains(word))
}

pub fn post_tool(name: &str, arguments: &str) -> bool {
    let args: Value = serde_json::from_str(arguments).unwrap_or(Value::Null);
    let native = name.rsplit("__").next().unwrap_or(name).to_lowercase();
    let terms = [
        "postprocess",
        "post_process",
        "contour",
        "streamline",
        "plot_",
        "plotresults",
        "export_result",
        "load_result",
        "result_statistics",
        "surface_integral",
        "force_report",
        "statistics",
        "mass_flow",
        "pressure_drop",
        "extract_result",
        "integrate_surface",
    ];
    if name.starts_with("mcp__") && terms.iter().any(|term| native.contains(term)) {
        return true;
    }
    let normalized = |text: &str| text.replace('\\', "/").to_lowercase();
    if matches!(name, "write_file" | "read_file" | "list_files") {
        return args
            .get("path")
            .and_then(Value::as_str)
            .is_some_and(|path| normalized(path).split('/').any(|part| part == "04_results"));
    }
    if name == "qflux_execute" && args["action"] == "export_slice" {
        return true;
    }
    if name == "run_command" || name == "qflux_execute" || name.starts_with("mcp__") {
        let command = [
            "program",
            "args",
            "cwd",
            "action",
            "operation",
            "command",
            "script",
            "code",
        ]
        .iter()
        .filter_map(|key| args.get(key))
        .map(Value::to_string)
        .collect::<Vec<_>>()
        .join(" ");
        let command = normalized(&command);
        // 提示词明令禁止离屏渲染出图，因此不能把 matplotlib/pyvista 等当成
        // 后处理完成证据，否则违规行为会被系统反向确认为已完成。
        return command.contains("04_results/")
            || ["plot_results", "plot_contours", "postprocess"]
                .iter()
                .any(|term| command.contains(term));
    }
    false
}

pub fn enter(wf: &mut Workflow) {
 match declaration() {
  Ok(stage)=> { if wf.stage!=stage.stage { stage.start.apply(wf); } },
  Err(error)=>{wf.stage=Stage::Failed;wf.post_done=false;wf.push_log(&format!("后处理配置错误：{error:#}"));}
 }
}

pub fn finish(
    wf: &mut Workflow,
    name: &str,
    arguments: &str,
    ok: bool,
    before: &Snapshot,
    images: &[PathBuf],
) -> bool {
    if !ok
        || matches!(
            name,
            "qflux_run" | "run_geometry" | "run_mesh" | "create_case" | "configure"
        )
    {
        return false;
    }
    // 证据报告是既有产物的摘要，不能用它替代实际后处理。
    if name == "qflux_report" && !wf.post_done {
        return false;
    }
    let explicit = post_tool(name, arguments);
    let image = images.iter().any(|path| result_file(path));
    let after = snapshot(&wf.case_dir);
    let changed = after
        .iter()
        .any(|(path, stamp)| before.get(path) != Some(stamp));
    // 只读操作不建立后处理完成状态：列出旧目录 → 置 post_done 属于假完成。
    // 历史状态的修复由 repair_saved() 承担，它要求 session 中存在真实后处理证据。
    if explicit || (solver_context(wf) && (image || changed)) {
        let previous = (wf.stage, wf.post_done);
        enter(wf);
        if image || changed {
            if let Ok(stage)=declaration() { stage.success.apply(wf); }
        }
        // 同一阶段继续导图、生成监测表或报告时，完成标志可能不变，
        // 但产物指纹已更新。只读查询不为外部改动补签。
        return previous != (wf.stage, wf.post_done)
            || (changed && (explicit || name == "qflux_report")
                && !matches!(name, "read_file" | "list_files"));
    }
    false
}

pub fn repair_saved(wf: &mut Workflow, root: &Path) {
    if !matches!(
        wf.stage,
        Stage::Solve | Stage::Preprocess | Stage::Partition
    ) {
        return;
    }
    if snapshot(&root.to_string_lossy()).is_empty() {
        return;
    }
    let messages = crate::store::load_session(
        &root
            .join(crate::store::DIR_AGENT)
            .join(crate::store::SESSION_FILE),
    );
    let mut evidence = false;
    for message in messages {
        if message.role != "tool" || !message.ok {
            continue;
        }
        let summary = message.summary.replace('\\', "/").to_lowercase();
        // 后续若重新求解，不能沿用此前的图作为本轮后处理完成凭据。
        if summary.contains("qcore")
            || summary.contains("solve.py")
            || message.name.ends_with("start_solver")
        {
            evidence = false;
        }
        if (matches!(message.name.as_str(), "run_command" | "write_file")
            && summary.contains("04_results/"))
            || post_tool(&message.name, "{}")
        {
            evidence = true;
        }
    }
    if evidence {
        enter(wf);
        if let Ok(stage)=declaration() { stage.success.apply(wf); }
    }
}
