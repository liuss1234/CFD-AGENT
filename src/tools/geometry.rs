//! 几何脚本调度及几何产物归集。

use crate::workflow::{Stage};
use anyhow::{bail, Result};
use serde_json::{Value};
use std::path::{Path};
use crate::tools::{DIR_GEOMETRY, ToolCtx};
use crate::tools::common::{check_artifact, artifact_failure, run_and_report_with_outcome as run_and_report, find_first_in_dirs, get_str};
use crate::tools::common::paths::{case_root, resolve_path};

/// 把案例根目录下的散落产物归集到指定子目录（仅处理给定后缀、不递归）
fn collect_into(root: &Path, target: &Path, exts: &[&str]) -> Vec<String> {
    let mut moved = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return moved;
    };
    if std::fs::create_dir_all(target).is_err() {
        return moved;
    }
    for e in entries.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let ext = p
            .extension()
            .map(|x| x.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if !exts.iter().any(|x| x.eq_ignore_ascii_case(&ext)) {
            continue;
        }
        let Some(name) = p.file_name().map(|s| s.to_string_lossy().to_string()) else {
            continue;
        };
        let dest = target.join(&name);
        if dest.exists() {
            continue;
        }
        // 优先重命名，跨盘等失败时回退为复制
        if std::fs::rename(&p, &dest).is_err() {
            if std::fs::copy(&p, &dest).is_err() {
                continue;
            }
            let _ = std::fs::remove_file(&p);
        }
        moved.push(name);
    }
    moved
}

/// 查找非空的几何产物（0 字节文件视为无效）
///
/// 几何环节的完成判据：`01_geometry/` 中至少存在一个可被网格器读取的实体文件。
/// 脚本退出码为 0 但没有产物，说明只做了内存中的建模或未导出，不能算完成。
#[cfg(test)]
fn geometry_artifact(dir: &Path) -> Option<(String, u64)> {
    const EXTS: &[&str] = &["step", "stp", "brep", "iges", "igs", "stl", "x_t", "x_b"];
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(String, u64)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if !EXTS.iter().any(|e| e.eq_ignore_ascii_case(&ext)) {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if size == 0 {
            continue;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match &best {
            Some((current, _)) if current <= &name => {}
            _ => best = Some((name, size)),
        }
    }
    best
}

pub(super) fn tool_run_geometry(args: &Value, ctx: &mut ToolCtx, outcome: &mut super::outcome::ToolOutcome) -> Result<String> {
    let root = case_root(ctx);
    let script = match get_str(args, "script") {
        Some(p) => resolve_path(ctx, &p)?,
        None => find_first_in_dirs(
            &root,
            &[DIR_GEOMETRY],
            &["py", "fcmacro", "bas", "swp", "scr"],
        )
        .ok_or_else(|| {
            anyhow::anyhow!(
                "案例目录中没有可运行的几何脚本，请先用 write_file 写入 {DIR_GEOMETRY}/"
            )
        })?,
    };
    if !script.is_file() {
        bail!("脚本不存在：{}", script.display());
    }
    let spec = crate::preview::geometry(ctx.cfg, &root, &script)?;
    let before = crate::validation::snapshot(
        &[root.clone(), root.join(DIR_GEOMETRY)],
        &["step", "stp", "iges", "igs", "brep", "stl", "x_t", "x_b"],
    );
    crate::review::begin(&root, 0, &script, outcome)?;
    ctx.wf.geometry_done = false;
    ctx.wf.mesh_done = false;
    ctx.wf.solve_done = false;
    ctx.wf.post_done = false;
    let mut rep = run_and_report(
        ctx,
        &spec,
        "几何建模",
        Stage::Geometry,
        ctx.cfg.command_timeout_mins,
        Some(outcome),
    )?;
    if rep.ok {
        // 几何工具可能把 STEP 导出到案例根目录，统一归集到 01_geometry
        let moved = collect_into(
            &root,
            &root.join(DIR_GEOMETRY),
            &["step", "stp", "iges", "igs", "brep", "stl", "x_t", "x_b"],
        );
        if !moved.is_empty() {
            rep.content.push_str(&format!(
                "\n已归集几何产物到 {DIR_GEOMETRY}/：{}",
                moved.join("、")
            ));
        }
        let after = crate::validation::snapshot(
            &[root.join(DIR_GEOMETRY)],
            &["step", "stp", "iges", "igs", "brep", "stl", "x_t", "x_b"],
        );
        let changed = after
            .keys()
            .filter(|path| crate::validation::changed(path, &before).unwrap_or(false))
            .cloned()
            .collect::<Vec<_>>();
        for path in after.keys() {
            outcome.artifact(&root, path, "geometry", Some(Stage::Geometry), changed.contains(path), None);
        }
        if changed.is_empty() {
            return artifact_failure(
                ctx,
                &rep,
                "本次未生成/更新有效的几何文件；已有旧产物不能证明本次建模成功。",
            );
        }
        for path in changed {
            match check_artifact(ctx, &root, &path, "geometry", 3, outcome) {
                Ok(report) => rep.content.push_str(&format!(
                    "\n几何独立回读：{}；面数={}，实体数={}，闭合={}；尺寸={}",
                    path.display(),
                    report["faces"],
                    report["solids"],
                    report["closed"],
                    report["bbox"]
                )),
                Err(error) => {
                    return artifact_failure(ctx, &rep, &format!("几何文件有效性未通过：{error:#}"))
                }
            }
        }
        ctx.wf.geometry_done = true;
    }
    rep.into_result()
}

#[cfg(test)]
mod tests;
