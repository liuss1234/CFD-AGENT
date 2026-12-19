//! 网格工具调度与原有产物核验。

use crate::workflow::{Stage};
use anyhow::Result;
use std::path::Path;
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
    // 保留原始 Gmsh 失败，不把换格式建议当作产物或自动改写输出路径。
    if !rep.ok && rep.content.contains("compiled without CGNS support") {
        rep.content.push_str("\n当前 Gmsh 没有 CGNS 写入能力。先输出 .msh 并回读；单区 HEX8 圆管可用 freecad-gmsh-qflux 技能中的 scripts/export_hex_cgns.py 保留命名边界。");
    }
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
            Ok(report) => {
                if let (Some(volume), Some(det)) = (report["min_volume"].as_f64(), report["min_det_jac"].as_f64()) {
                    rep.content.push_str(&format!(
                        "\n已独立核实全部 HEX8 为正体积：最小体积={volume:.8e}，最小雅可比行列式={det:.8e}（原坐标单位³），无需另写检查脚本。"
                    ));
                }
                // MSH 本身不声明单位，不能把与 STEP 数值相等直接判为错误。
                if report["dimension"] == 3 && report["units"].as_str().is_none_or(|u| u == "m") {
                    let bbox = &report["bbox"];
                    let size = std::array::from_fn(|i| match (bbox[0][i].as_f64(), bbox[1][i].as_f64()) {
                        (Some(lo), Some(hi)) => hi - lo,
                        _ => f64::NAN,
                    });
                    if let Some(issue) = crate::precheck::step_scale_issue(&root, size) {
                        rep.content.push_str(&format!("\n单位提示（仅当原坐标为 m 时）：{issue}"));
                    }
                }
                // 仅提示与实际回读相符的交接路径，是否导出、采用什么单位由调用方决定。
                if ctx.cfg.enabled_skills.iter().any(|name| name == "freecad-gmsh-qflux")
                    && output.extension().is_some_and(|s| s.eq_ignore_ascii_case("msh"))
                    && is_named_hex_pipe(&report)
                {
                    let script = crate::skill::skills_root()
                        .join("freecad-gmsh-qflux/scripts/export_hex_cgns.py");
                    if let Some(next) = Path::new(ctx.cfg.geometry.exe.trim()).parent()
                        .and_then(|bin| crate::handoff::exporter(&root, &output, &script, bin, report["units"].as_str()))
                    {
                        rep.content.push_str(&format!("\n{next}"));
                    } else if script.is_file() {
                        rep.content.push_str(&format!("\n米制 CGNS：先确认含 vtkcgns-9.3.dll 的 FreeCAD bin 和实际坐标单位；用 Python 执行 {}，参数 MSH、--units m 或 mm、--freecad-bin 目录。", script.display()));
                    }
                }
                rep.content.push_str(&format!(
                    "\n网格独立回读：{} 维，节点={}，单元={}，类型={}，最小 SICN={}，尺寸={}，命名={}",
                    report["dimension"],
                    report["nodes"],
                    report["cells"],
                    report.get("element_types").map(Value::to_string)
                        .unwrap_or_else(|| "校验器未提供".into()),
                    report["min_sicn"],
                    report["bbox"],
                    report["physical_groups"]
                ));
            }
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

/// 不向混合单元、多区或未知命名的网格推荐单区导出器。
pub(crate) fn is_named_hex_pipe(report: &Value) -> bool {
    let Some(groups) = report["physical_groups"].as_array() else {
        return false;
    };
    let cells = report["cells"].as_u64().unwrap_or(0);
    report["dimension"] == 3
        && cells > 0
        && report["element_types"]["Hexahedron 8"] == cells
        && groups.len() == 4
        && groups.iter().any(|g| g["dimension"] == 3 && g["name"].as_str().is_some_and(|s| !s.is_empty()))
        && ["inlet", "outlet", "Wall"].iter().all(|name| {
            groups.iter().any(|g| g["dimension"] == 2 && g["name"] == *name)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hex_export_hint_requires_single_named_zone_and_all_hexes() {
        let mesh = json!({
            "dimension": 3, "cells": 12, "element_types": {"Hexahedron 8": 12},
            "physical_groups": [
                {"dimension": 3, "name": "fluid"}, {"dimension": 2, "name": "inlet"},
                {"dimension": 2, "name": "Wall"}, {"dimension": 2, "name": "outlet"}
            ]
        });
        assert!(is_named_hex_pipe(&mesh));
        let mut mixed = mesh.clone();
        mixed["cells"] = json!(13);
        mixed["element_types"]["Tetrahedron 4"] = json!(1);
        assert!(!is_named_hex_pipe(&mixed));
        let mut other = mesh.clone();
        other["physical_groups"][2]["name"] = json!("symmetry");
        assert!(!is_named_hex_pipe(&other));
        other["physical_groups"] = Value::Null;
        assert!(!is_named_hex_pipe(&other));
    }
}
