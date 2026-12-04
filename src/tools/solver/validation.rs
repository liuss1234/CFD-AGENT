//! 求解残差与末场回读核验。

use crate::adapters::self;
use crate::workflow::{Stage, StepStatus, Workflow};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use crate::tools::ToolCtx;
use crate::tools::common::check_artifact;

pub(in crate::tools) struct SolveCheck {
    pub(in crate::tools) ok: bool,
    pub(in crate::tools) detail: String,
}

/// 把残差核验结果映射到工作流；失败时纠正进程退出码曾标记的成功步骤。
pub(in crate::tools) fn apply_solve_check(wf: &mut Workflow, check: &SolveCheck) -> bool {
    if let Err(error)=crate::workflow_config::solve_result(wf,check.ok) {
        wf.stage=Stage::Failed; wf.solve_done=false; wf.push_log(&format!("内置阶段映射失败：{error:#}")); return false;
    }
    if !check.ok {
        if let Some(step) = wf.steps.last_mut() {
            step.status = StepStatus::Err;
            step.note.push_str(&format!("；{}", check.detail));
        }
    }
    check.ok
}

#[derive(Debug)]
pub(super) struct ResidualSeries {
    pub(super) file: String,
    pub(super) iter: Option<u64>,
    pub(super) values: Vec<(String, f64)>,
}

/// 读取一个 QFLUX `*-Residual.dat` 文件的末行；不完整或非法残差保留为 NaN，
/// 让验收明确失败，而不是因为解析失败被静默丢弃。
fn read_residual_file(path: &Path) -> ResidualSeries {
    let file = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let empty_file = file.clone();
    let empty = move || ResidualSeries {
        file: empty_file.clone(),
        iter: None,
        values: Vec::new(),
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return empty();
    };
    let mut columns: Vec<(usize, String)> = Vec::new();
    let mut last: Option<(u64, Vec<(String, f64)>)> = None;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(header) = line.strip_prefix('#') {
            columns = header
                .split_whitespace()
                .enumerate()
                .filter(|(_, name)| {
                    !matches!(
                        name.to_ascii_lowercase().as_str(),
                        "iter" | "iteration" | "walltime" | "lefttime"
                    )
                })
                .map(|(index, name)| (index, name.to_string()))
                .collect();
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(iter) = fields.first().and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        let residual_columns = if columns.is_empty() {
            fields
                .iter()
                .enumerate()
                .skip(1)
                .map(|(index, _)| (index, format!("res{index}")))
                .collect::<Vec<_>>()
        } else {
            columns.clone()
        };
        let row = residual_columns
            .iter()
            .map(|(index, name)| {
                let value = fields
                    .get(*index)
                    .and_then(|value| value.parse::<f64>().ok())
                    .unwrap_or(f64::NAN);
                (name.clone(), value)
            })
            .collect::<Vec<_>>();
        if !row.is_empty() {
            last = Some((iter, row));
        }
    }
    match last {
        Some((iter, values)) => ResidualSeries {
            file,
            iter: Some(iter),
            values,
        },
        None => empty(),
    }
}

/// 读取目录中所有区域的 `*-Residual.dat`，并按文件名排序以保证报告稳定。
pub(super) fn read_residuals(dir: &Path) -> Vec<ResidualSeries> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path.file_name().is_some_and(|name| {
                    name.to_string_lossy()
                        .to_ascii_lowercase()
                        .ends_with("-residual.dat")
                })
        })
        .collect::<Vec<_>>();
    paths.sort_by_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    });
    paths.iter().map(|path| read_residual_file(path)).collect()
}

/// 求解完成核验：残差文件、数值有效性、收敛阈值与数据产物
///
/// 退出码 0 只代表进程正常结束，不能等同于「求解完成」。
pub(in crate::tools) fn verify_solve(dir: &Path, tolerance: f64) -> SolveCheck {
    if !tolerance.is_finite() || tolerance <= 0.0 {
        return SolveCheck {
            ok: false,
            detail: format!("残差阈值无效：{tolerance}；必须是大于 0 的有限数值。"),
        };
    }
    // 当前安装版把残差与数据写入 core/data；旧案例仍兼容工程根目录。
    let dirs = [result_data_dir(dir)];
    let records = dirs
        .iter()
        .map(|candidate| read_residuals(candidate))
        .find(|records| !records.is_empty())
        .unwrap_or_default();
    if records.is_empty() {
        let has_data = dirs.iter().any(|d| {
            std::fs::read_dir(d)
                .map(|entries| {
                    entries.flatten().any(|e| {
                        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                        name.ends_with(".dat") && !name.ends_with("-residual.dat")
                    })
                })
                .unwrap_or(false)
        });
        return SolveCheck {
            ok: false,
            detail: format!(
                "退出码为 0，但未在案例目录或 core/data 找到残差文件 *-Residual.dat{}；\
                 无法确认收敛，本次不记为求解完成。",
                if has_data {
                    "（存在数据文件，但缺少残差记录）"
                } else {
                    ""
                }
            ),
        };
    };
    if records.iter().any(|record| record.values.is_empty()) {
        let files = records
            .iter()
            .filter(|record| record.values.is_empty())
            .map(|record| record.file.as_str())
            .collect::<Vec<_>>()
            .join("、");
        return SolveCheck {
            ok: false,
            detail: format!(
                "残差文件 {files} 只有表头、无法读取或没有可解析的迭代记录，本次不记为求解完成。"
            ),
        };
    }
    let bad = records
        .iter()
        .flat_map(|record| record.values.iter())
        .any(|(_, value)| !value.is_finite() || *value < 0.0);
    let max = records
        .iter()
        .flat_map(|record| record.values.iter())
        .filter(|(_, value)| value.is_finite())
        .map(|(_, value)| *value)
        .fold(0.0_f64, f64::max);
    let summary = records
        .iter()
        .flat_map(|record| {
            record.values.iter().map(move |(name, value)| {
                format!(
                    "{}@{} {}={:.2e}",
                    record.file,
                    record.iter.unwrap_or(0),
                    name,
                    value
                )
            })
        })
        .collect::<Vec<_>>()
        .join(" ");
    if bad {
        return SolveCheck {
            ok: false,
            detail: format!("残差出现 NaN/Inf、负值或非法数值：{summary}，本次不记为求解完成。"),
        };
    }
    let mut ok = max <= tolerance;
    let mut field_detail = String::new();
    if ok {
        match final_field(dir) {
            Ok((iteration, path))
                if records.iter().all(|record| record.iter == Some(iteration)) =>
            {
                field_detail = format!("；非初始化末场：{}（迭代 {}）", path.display(), iteration);
            }
            Ok((iteration, _)) => {
                ok = false;
                field_detail = format!("；残差与末场迭代 {iteration} 不一致，不能确认本轮结果");
            }
            Err(error) => {
                ok = false;
                field_detail = format!("；末场核验失败：{error:#}");
            }
        }
    }
    SolveCheck {
        ok,
        detail: format!(
            "检查 {} 个残差文件；最大残差 {max:.2e}（阈值 {tolerance:.1e}）：{summary}{field_detail} → {}",
            records.len(),
            if ok {
                "残差及末场文件检查通过（守恒与物理精度另行验收）"
            } else {
                "未达到收敛阈值"
            }
        ),
    }
}

pub(in crate::tools) fn result_data_dir(dir: &Path) -> PathBuf {
    let data = dir.join(adapters::CORE_SUBDIR).join("data");
    if data.is_dir() {
        data
    } else {
        dir.to_path_buf()
    }
}

/// 只有残差、末场迭代和官方独立回读均通过，才允许归档与完成标记。
pub(in crate::tools) fn validate_final_field(ctx: &mut ToolCtx, dir: &Path, check: &mut SolveCheck, outcome: &mut super::super::outcome::ToolOutcome) {
    if !check.ok {
        return;
    }
    let result = final_field(dir).and_then(|(_, path)| check_artifact(ctx, dir, &path, "field", 3, outcome));
    match result {
        Ok(report) => {
            check.detail.push_str(&format!(
                "；官方 API 场回读通过：{} 个网格区",
                report["zones"].as_array().map_or(0, Vec::len)
            ));
            let limits = &report["native_residual_limits"];
            for series in read_residuals(&result_data_dir(dir)) {
                let region = series.file.strip_suffix("-Residual.dat").unwrap_or("");
                for (name, value) in series.values {
                    if let Some(limit) = limits
                        .get(region)
                        .and_then(|r| r.get(&name))
                        .and_then(Value::as_f64)
                    {
                        if value > limit {
                            check.ok = false;
                            check.detail.push_str(&format!(
                                "；工程实际门槛未满足：{region}/{name}={value:.3e} > {limit:.3e}"
                            ));
                        }
                    }
                }
            }
            check
                .detail
                .push_str(&format!("；工程实际逐方程门槛：{limits}"));
        }
        Err(error) => {
            check.ok = false;
            check
                .detail
                .push_str(&format!("；末场独立回读未通过：{error:#}"));
        }
    }
}

/// 仅接受同一数据目录下唯一的最新非初始化 DAT；禁止用残差表或初始场代替结果。
pub(in crate::tools) fn final_field(dir: &Path) -> Result<(u64, PathBuf)> {
    let data = result_data_dir(dir);
    let mut fields = std::fs::read_dir(&data)?
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| {
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dat"))
            {
                return None;
            }
            let iteration = path
                .file_stem()?
                .to_str()?
                .rsplit('-')
                .next()?
                .parse::<u64>()
                .ok()?;
            if iteration == 0 || path.metadata().ok()?.len() == 0 {
                return None;
            }
            Some((iteration, path))
        })
        .collect::<Vec<_>>();
    fields.sort_by_key(|field| field.0);
    let field = fields
        .pop()
        .context("缺少非初始化、非空的最终流场 <case>-<迭代>.dat")?;
    if fields.last().is_some_and(|other| other.0 == field.0) {
        bail!("存在同迭代的多个流场，来源不明确，请在隔离运行目录中重算");
    }
    Ok(field)
}

/// 回读已有解析结果用于结构化展示，不参与残差或阶段通过条件。
pub(super) fn record_solve_evidence(
    ctx: &ToolCtx, dir: &Path, before: &crate::validation::Snapshot,
    check: &SolveCheck, outcome: &mut super::super::outcome::ToolOutcome,
) {
    let root = crate::tools::common::paths::case_root(ctx);
    let data = result_data_dir(dir);
    let records = read_residuals(&data);
    if !records.is_empty() {
        let residuals = records.iter().map(|series| {
            let mut row = serde_json::Map::new();
            row.insert("file".into(), serde_json::json!(series.file));
            if let Some(iteration) = series.iter {
                row.insert("iteration".into(), serde_json::json!(iteration));
            }
            let values = series.values.iter().map(|(name, value)| {
                let value = if value.is_finite() { serde_json::json!(value) }
                    else if value.is_nan() { serde_json::json!("NaN/invalid") }
                    else if value.is_sign_positive() { serde_json::json!("Infinity") }
                    else { serde_json::json!("-Infinity") };
                (name.clone(), value)
            }).collect::<serde_json::Map<_, _>>();
            if !values.is_empty() { row.insert("values".into(), Value::Object(values)); }
            let path = data.join(&series.file);
            let fresh = crate::validation::changed(&path, before).unwrap_or(false);
            outcome.artifact(&root, &path, "residual", Some(Stage::Solve), fresh, None);
            Value::Object(row)
        }).collect::<Vec<_>>();
        outcome.metrics.insert("residuals".into(), Value::Array(residuals));
    }
    if let Ok((iteration, path)) = final_field(dir) {
        outcome.metrics.insert("field_iteration".into(), serde_json::json!(iteration));
        let fresh = crate::validation::changed(&path, before).unwrap_or(false);
        outcome.artifact(&root, &path, "field", Some(Stage::Solve), fresh, None);
    }
    let tolerance = ctx.cfg.qflux.residual_tolerance;
    let tolerance = if tolerance.is_finite() { serde_json::json!(tolerance) }
        else { serde_json::json!(format!("{tolerance:?}")) };
    outcome.metrics.insert("residual_tolerance".into(), tolerance);
    outcome.metrics.insert("solve_check".into(), serde_json::json!({"passed":check.ok,"detail":check.detail}));
}
