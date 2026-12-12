//! 网格工具调度与原有产物核验。

use crate::workflow::{Stage};
use anyhow::{bail, Result};
use serde_json::{Value};
use crate::tools::{DIR_GEOMETRY, DIR_MESH, ToolCtx};
use crate::tools::common::{check_artifact, artifact_failure, run_and_report_with_outcome as run_and_report, find_first_in_dirs, get_str};
use crate::tools::common::paths::{case_root, resolve_path};

pub(super) fn tool_run_mesh(args: &Value, ctx: &mut ToolCtx, outcome: &mut super::outcome::ToolOutcome) -> Result<String> {
    let root = case_root(ctx);
    let input = match get_str(args, "input") {
        Some(p) => resolve_path(ctx, &p)?,
        None => find_first_in_dirs(
            &root,
            &[DIR_GEOMETRY, DIR_MESH],
            &["geo", "step", "stp", "brep", "iges", "igs", "msh"],
        )
        .ok_or_else(|| {
            anyhow::anyhow!(
                "未找到网格输入文件（{DIR_GEOMETRY}/ 下无 .step/.iges，且无 .geo），请先完成几何或指定 input"
            )
        })?,
    };
    if !input.is_file() {
        bail!("网格输入文件不存在：{}", input.display());
    }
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
    if let Some(home) = &ctx.cfg.mesh.gmsh_home {
        spec.env.push(("GMSH_HOME".into(), home.clone()));
    }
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
    crate::review::begin(&root, 1, &input, outcome)?;
    ctx.wf.mesh_done = false;
    ctx.wf.solve_done = false;
    ctx.wf.post_done = false;
    let mut rep = run_and_report(
        ctx,
        &spec,
        "网格划分",
        Stage::Mesh,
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
                "\n网格独立回读：{} 维，节点={}，单元={}，最小 SICN={}，尺寸={}，命名={}",
                report["dimension"],
                report["nodes"],
                report["cells"],
                report["min_sicn"],
                report["bbox"],
                report["physical_groups"]
            )),
            Err(error) => {
                return artifact_failure(ctx, &rep, &format!("网格产物校验未通过：{error:#}"))
            }
        }
        ctx.wf.mesh_done = true;
        if ctx.wf.stage == Stage::Failed {
            ctx.wf.stage = Stage::Mesh;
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
