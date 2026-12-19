//! 网格工具调度与原有产物核验。

use crate::workflow::{Stage};
use anyhow::Result;
use serde_json::{Value};
use crate::tools::{DIR_MESH, ToolCtx};
use crate::tools::common::{check_artifact, artifact_failure, run_and_report_with_outcome as run_and_report, get_str};
use crate::tools::common::paths::{case_root, resolve_path};

pub(super) fn tool_run_mesh(args: &Value, ctx: &mut ToolCtx, outcome: &mut super::outcome::ToolOutcome) -> Result<String> {
    let root = case_root(ctx);
    let input=crate::workflow_config::input(outcome)?;
    let output = match get_str(args, "output") {
        Some(p) => resolve_path(ctx, &p)?,
        None => root.join(DIR_MESH).join("mesh.msh"),
    };
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let dimension = args["dimension"].as_u64().unwrap_or(3) as u8;
    let mut before = crate::validation::Snapshot::new();
    if let Ok(stamp) = crate::validation::stamp(&output) {
        before.insert(output.clone(), stamp);
    }
    let mut spec = crate::preview::mesh(ctx.cfg, &root, &input, &output, dimension)?;
    // 默认 Gmsh 模板与请求维度保持一致，自定义模板仍由用户显式控制。
    if dimension == 2
        && (ctx.cfg.mesh.args_template.is_empty()
            || ctx.cfg.mesh.args_template == crate::config::DEFAULT_MESH_ARGS)
    {
        for argument in &mut spec.args {
            if argument == "-3" {
                *argument = "-2".into();
            }
        }
    }
    let stage=crate::workflow_config::start(ctx.wf,outcome)?;
    let mut rep = run_and_report(
        ctx,
        &spec,
        "网格划分",
        stage,
        ctx.cfg.command_timeout_mins,
        Some(outcome),
    )?;
    if rep.ok {
        let fresh = crate::validation::changed(&output, &before).unwrap_or(false);
        if output.is_file() {
            outcome.artifact(&root, &output, "mesh", Some(Stage::Mesh), fresh, None);
        }
        if !fresh {
            return artifact_failure(
                ctx,
                &rep,
                "本次没有生成/更新非空网格文件，不能使用旧网格标记完成。",
            );
        }
        match check_artifact(ctx, &root, &output, "mesh", dimension, outcome) {
            Ok(report) => rep.content.push_str(&format!(
                "\n网格独立回读：{} 维，节点={}，单元={}，类型={}，最小 SICN={}，尺寸={}，命名={}",
                report["dimension"],
                report["nodes"],
                report["cells"],
                report.get("element_types").map(Value::to_string)
                    .unwrap_or_else(|| "校验器未提供".into()),
                report["min_sicn"],
                report["bbox"],
                report["physical_groups"]
            )),
            Err(error) => {
                return artifact_failure(ctx, &rep, &format!("网格产物校验未通过：{error:#}"))
            }
        }
        rep.content.push_str(&format!(
            "\n网格输出：{}",
            output
                .strip_prefix(&root)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| output.display().to_string())
        ));
    }
    rep.into_result()
}
