//! 把自然语言后处理请求、通用绘图脚本和 MCP 结果映射到同一阶段状态。
//! 阶段与产出完成标记独立于求解收敛验收，不能通过出图伪造 solve_done。
use crate::workflow::{Stage, Workflow};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::SystemTime,
};

const MAX_RESULT_FILES: usize = 400;
const MAX_RESULT_DIRS: usize = 64;
pub type Snapshot = BTreeMap<PathBuf, (u64, SystemTime)>;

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

/// 只分析执行参数/目标路径，不把 write_file 的脚本正文误当作执行动作。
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
        return command.contains("04_results/")
            || [
                "matplotlib",
                "pyvista",
                "pvpython",
                "paraview",
                "plot_results",
                "plot_contours",
                "postprocess",
            ]
            .iter()
            .any(|term| command.contains(term));
    }
    false
}

pub fn enter(wf: &mut Workflow) {
    if wf.stage != Stage::Post {
        wf.post_done = false;
    }
    wf.stage = Stage::Post;
}

/// 只把实际可读的图像、统计表和报告作为后处理产物；脚本、原始流场与残差日志不算。
fn result_file(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() || meta.len() == 0 {
        return false;
    }
    let extension = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_lowercase();
    if matches!(
        extension.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp"
    ) {
        return image::ImageReader::open(path)
            .ok()
            .and_then(|reader| reader.with_guessed_format().ok())
            .and_then(|reader| reader.into_dimensions().ok())
            .is_some_and(|(width, height)| width > 0 && height > 0);
    }
    matches!(
        extension.as_str(),
        "csv" | "tsv" | "xlsx" | "md" | "pdf" | "html" | "svg" | "json" | "txt"
    )
}

pub fn snapshot(case: &str) -> Snapshot {
    let mut output = Snapshot::new();
    if case.trim().is_empty() {
        return output;
    }
    let mut directories = vec![Path::new(case).join("04_results")];
    let mut visited = 0;
    while let Some(directory) = directories.pop() {
        visited += 1;
        if visited > MAX_RESULT_DIRS || output.len() >= MAX_RESULT_FILES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                directories.push(entry.path());
            } else if kind.is_file() && result_file(&entry.path()) {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                output.insert(
                    entry.path(),
                    (
                        meta.len(),
                        meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                    ),
                );
            }
            if output.len() >= MAX_RESULT_FILES {
                break;
            }
        }
    }
    output
}

/// 处理成功产物后再设置 post_done；失败、只写脚本或只合并流场时不冒充后处理完成。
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
    let explicit = post_tool(name, arguments);
    let image = images.iter().any(|path| result_file(path));
    let after = snapshot(&wf.case_dir);
    let changed = after
        .iter()
        .any(|(path, stamp)| before.get(path) != Some(stamp));
    let view_existing = explicit && matches!(name, "read_file" | "list_files") && !after.is_empty();
    if explicit || (solver_context(wf) && (image || changed)) {
        let previous = (wf.stage, wf.post_done);
        enter(wf);
        if image || changed || view_existing {
            wf.post_done = true;
        }
        return previous != (wf.stage, wf.post_done);
    }
    false
}

/// 旧版本可能已经完成绘图，但把状态存成 solve。仅有成功后处理记录及真实产物才修复。
pub fn repair_saved(wf: &mut Workflow, root: &Path) {
    if !wf.solve_done && crate::review::returned_solve(root) { return; }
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
        wf.post_done = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn plotting_paths_and_native_tools_are_postprocessing() {
        assert!(post_tool(
            "run_command",
            r#"{"program":"python","args":["04_results\\plot_contours.py"]}"#
        ));
        assert!(post_tool("mcp__qflux-mcp__create_contour", "{}"));
        assert!(post_tool(
            "run_command",
            r#"{"program":"python","args":["-c","import matplotlib.pyplot as plt"]}"#
        ));
        assert!(!post_tool(
            "write_file",
            r#"{"path":"01_geometry/geo.py","content":"04_results/plot_results.py"}"#
        ));
    }
    #[test]
    fn asking_for_results_changes_stage_without_claiming_convergence() {
        let mut wf = Workflow::default();
        wf.stage = Stage::Solve;
        assert!(requested("计算完了，出结果和速度云图", &wf));
        enter(&mut wf);
        assert_eq!(wf.stage, Stage::Post);
        assert!(!wf.solve_done && !wf.post_done);
        wf.stage = Stage::Geometry;
        assert!(!requested("先建模，然后出结果", &wf));
    }
    #[test]
    fn real_plot_advances_post_but_script_and_failed_tool_do_not_complete_it() {
        let root = std::env::temp_dir().join(format!("agent-post-progress-{}", std::process::id()));
        std::fs::create_dir_all(root.join("04_results")).unwrap();
        let mut wf = Workflow::default();
        wf.case_dir = root.to_string_lossy().into();
        wf.stage = Stage::Solve;
        let before = snapshot(&wf.case_dir);
        std::fs::write(root.join("04_results/plot.py"), "print('plot')").unwrap();
        finish(
            &mut wf,
            "write_file",
            r#"{"path":"04_results/plot.py"}"#,
            true,
            &before,
            &[],
        );
        assert_eq!(wf.stage, Stage::Post);
        assert!(!wf.post_done);
        let image = root.join("04_results/velocity.png");
        image::RgbImage::new(8, 8).save(&image).unwrap();
        finish(
            &mut wf,
            "run_command",
            r#"{"args":["04_results/plot.py"]}"#,
            false,
            &before,
            &[],
        );
        assert!(!wf.post_done);
        finish(
            &mut wf,
            "run_command",
            r#"{"args":["04_results/plot.py"]}"#,
            true,
            &before,
            &[],
        );
        assert_eq!(wf.stage, Stage::Post);
        assert!(wf.post_done);
        assert!(!wf.solve_done);
        std::fs::remove_file(image).unwrap();
        std::fs::remove_file(root.join("04_results/plot.py")).unwrap();
        std::fs::remove_dir(root.join("04_results")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn restore_existing_plots_recovers_post_phase_and_survives_state_roundtrip() {
        let root = std::env::temp_dir().join(format!("agent-post-restore-{}", std::process::id()));
        std::fs::create_dir_all(root.join("04_results")).unwrap();
        std::fs::create_dir_all(root.join(crate::store::DIR_AGENT)).unwrap();
        let image = root.join("04_results/velocity.png");
        image::RgbImage::new(8, 8).save(&image).unwrap();
        let session = root
            .join(crate::store::DIR_AGENT)
            .join(crate::store::SESSION_FILE);
        std::fs::write(&session,serde_json::json!({"role":"tool","name":"run_command","ok":true,"summary":"命令：python 04_results/plot_contours.py"}).to_string()+"\n").unwrap();
        let mut wf = Workflow::default();
        wf.stage = Stage::Solve;
        wf.case_dir = root.to_string_lossy().into();
        crate::store::write_state(&root, &wf, None, None).unwrap();
        let mut restored = Workflow::default();
        restored.case_dir = wf.case_dir.clone();
        crate::store::load_state_into(&mut restored, &root);
        assert_eq!(restored.stage, Stage::Post);
        assert!(restored.post_done);
        assert!(!restored.solve_done);
        // 如果最后的成功动作是重新求解，旧图不作为本轮已完成后处理的证据。
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&session)
            .unwrap();
        use std::io::Write;
        writeln!(file,"{}",serde_json::json!({"role":"tool","name":"qflux_run","ok":true,"summary":"命令：qcore.exe case.memory"})).unwrap();
        drop(file);
        let mut retry = Workflow::default();
        retry.stage = Stage::Solve;
        repair_saved(&mut retry, &root);
        assert_eq!(retry.stage, Stage::Solve);
        assert!(!retry.post_done);
        std::fs::remove_file(image).unwrap();
        std::fs::remove_file(session).unwrap();
        std::fs::remove_file(
            root.join(crate::store::DIR_AGENT)
                .join(crate::store::STATE_FILE),
        )
        .unwrap();
        std::fs::remove_dir(root.join("04_results")).unwrap();
        std::fs::remove_dir(root.join(crate::store::DIR_AGENT)).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn geometry_screenshot_does_not_become_postprocessing() {
        let image =
            std::env::temp_dir().join(format!("agent-geometry-preview-{}.png", std::process::id()));
        image::RgbImage::new(8, 8).save(&image).unwrap();
        let mut wf = Workflow::default();
        wf.stage = Stage::Geometry;
        assert!(!finish(
            &mut wf,
            "mcp__qflux__capture_viewport",
            "{}",
            true,
            &Snapshot::new(),
            &[image.clone()]
        ));
        assert_eq!(wf.stage, Stage::Geometry);
        assert!(!wf.post_done);
        wf.stage = Stage::Solve;
        assert!(finish(
            &mut wf,
            "mcp__qflux__capture_viewport",
            "{}",
            true,
            &Snapshot::new(),
            &[image.clone()]
        ));
        assert_eq!(wf.stage, Stage::Post);
        assert!(wf.post_done);
        assert!(!wf.solve_done);
        std::fs::remove_file(image).unwrap();
    }
}
