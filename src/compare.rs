//! v0.1.60 B2 多方案对比 v1：对比表、baseline delta、设置/输入/结果差异与离线导出。
//!
//! 所有数值直接来自扫描状态文件，不重新计算或猜测；导出报告不联网。

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Row {
    pub case: String,
    pub status: String,
    pub acceptance: String,
    pub settings: BTreeMap<String, Value>,
    pub residual: Option<f64>,
    pub metrics: BTreeMap<String, Value>,
    /// 残差收敛历史，未记录时为空。
    #[serde(default)]
    pub history: Vec<f64>,
    /// 相对 baseline 的数值 delta；无 baseline 时为空。
    pub delta: BTreeMap<String, f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Diff {
    pub case: String,
    /// setting / input / result
    pub category: String,
    pub field: String,
    pub baseline: Value,
    pub value: Value,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Compare {
    pub schema: u32,
    pub sweep_id: String,
    pub baseline: Option<String>,
    pub rows: Vec<Row>,
    pub diffs: Vec<Diff>,
    pub note: String,
}

/// 从扫描状态生成对比表与差异；不启动求解、不修改案例。
pub fn build(root: &Path, sweep_id: &str, baseline: &str) -> Result<Compare> {
    let sweep = crate::sweep::load(root, sweep_id)?;
    if sweep.runs.is_empty() {
        bail!("扫描 {} 没有 run，无法对比", sweep.id);
    }
    let baseline = if baseline.trim().is_empty() { None } else { Some(baseline.trim().to_string()) };
    if let Some(name) = &baseline {
        if !sweep.runs.iter().any(|run| &run.name == name) {
            bail!("baseline 工况不存在：{name}");
        }
    }
    let base_run = baseline
        .as_ref()
        .and_then(|name| sweep.runs.iter().find(|run| &run.name == name));
    let mut rows = Vec::new();
    for run in &sweep.runs {
        let mut settings = BTreeMap::new();
        for (key, value) in &run.params {
            settings.insert(key.clone(), value.clone());
        }
        let mut delta = BTreeMap::new();
        if let Some(base) = base_run {
            if let (Some(current), Some(reference)) = (run.residual, base.residual) {
                delta.insert("residual".into(), current - reference);
            }
            for (key, value) in &run.metrics {
                if let (Some(current), Some(reference)) = (value.as_f64(), base.metrics.get(key).and_then(Value::as_f64)) {
                    delta.insert(format!("metrics.{key}"), current - reference);
                }
            }
        }
        rows.push(Row {
            case: run.name.clone(),
            status: run.status.clone(),
            // 契约层只证明流程可比较，不得写成人/机验收通过。
            acceptance: if run.status != "finished" {
                run.status.clone()
            } else if sweep.mode == "mock" {
                "mock_only".into()
            } else {
                "passed".into()
            },
            settings,
            residual: run.residual,
            metrics: run.metrics.clone(),
            history: run.history.clone(),
            delta,
        });
    }
    let mut diffs = Vec::new();
    if let Some(base) = base_run {
        for run in sweep.runs.iter().filter(|run| run.name != base.name) {
            // 设置差异：逐字段定位，不用整段 JSON 比较掩盖具体字段。
            let mut keys = base.params.keys().chain(run.params.keys()).cloned().collect::<Vec<_>>();
            keys.sort();
            keys.dedup();
            for key in keys {
                let before = base.params.get(&key).cloned().unwrap_or(Value::Null);
                let after = run.params.get(&key).cloned().unwrap_or(Value::Null);
                if before != after {
                    diffs.push(Diff { case: run.name.clone(), category: "setting".into(), field: key, baseline: before, value: after });
                }
            }
            // 输入差异：只比较不含结果的输入快照哈希，避免结果变化被误报为输入变化。
            if base.input_sha != run.input_sha {
                diffs.push(Diff {
                    case: run.name.clone(),
                    category: "input".into(),
                    field: "input_sha".into(),
                    baseline: json!(base.input_sha),
                    value: json!(run.input_sha),
                });
            }
            // 结果差异：残差与监控指标逐项比较，浮点使用相对容差。
            if let (Some(after), Some(before)) = (run.residual, base.residual) {
                if differs(after, before) {
                    diffs.push(Diff { case: run.name.clone(), category: "result".into(), field: "residual".into(), baseline: json!(before), value: json!(after) });
                }
            }
            for (key, value) in &run.metrics {
                if let (Some(after), Some(before)) = (value.as_f64(), base.metrics.get(key).and_then(Value::as_f64)) {
                    if differs(after, before) {
                        diffs.push(Diff {
                            case: run.name.clone(),
                            category: "result".into(),
                            field: format!("metrics.{key}"),
                            baseline: json!(before),
                            value: json!(after),
                        });
                    }
                }
            }
        }
    }
    let note = match &baseline {
        Some(name) => format!("以 {name} 为 baseline；delta = 当前值 - baseline。"),
        None => "未选择 baseline：仅展示各 run 数值，不计算 delta。".into(),
    };
    Ok(Compare { schema: SCHEMA, sweep_id: sweep.id, baseline, rows, diffs, note })
}

/// 浮点差异判定：相对容差，避免 1e-12 级噪声被当成真实变化。
fn differs(after: f64, before: f64) -> bool {
    (after - before).abs() > 1e-9 * after.abs().max(before.abs()).max(1.0)
}

fn csv_value(value: &Value) -> String {
    let text = match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    };
    csv_cell(&text)
}

fn csv_cell(text: &str) -> String {
    if text.contains([',', '"', '\n', '\r']) || text.trim() != text {
        format!("\"{}\"", text.replace('"', "\"\""))
    } else {
        text.to_string()
    }
}

fn to_csv(compare: &Compare) -> String {
    let mut settings = compare.rows.iter().flat_map(|row| row.settings.keys().cloned()).collect::<Vec<_>>();
    settings.sort();
    settings.dedup();
    let mut metrics = compare.rows.iter().flat_map(|row| row.metrics.keys().cloned()).collect::<Vec<_>>();
    metrics.sort();
    metrics.dedup();
    let mut header = vec!["case".to_string(), "status".into(), "acceptance".into(), "residual".into()];
    header.extend(settings.iter().map(|key| format!("setting.{key}")));
    header.extend(metrics.iter().map(|key| format!("metric.{key}")));
    header.push("delta.residual".into());
    let mut lines = vec![header.join(",")];
    for row in &compare.rows {
        let mut cells = vec![
            csv_cell(&row.case),
            csv_cell(&row.status),
            csv_cell(&row.acceptance),
            row.residual.map(|value| format!("{value:.6e}")).unwrap_or_default(),
        ];
        for key in &settings {
            cells.push(row.settings.get(key).map(csv_value).unwrap_or_default());
        }
        for key in &metrics {
            cells.push(row.metrics.get(key).map(csv_value).unwrap_or_default());
        }
        cells.push(row.delta.get("residual").map(|value| format!("{value:.6e}")).unwrap_or_default());
        lines.push(cells.join(","));
    }
    lines.join("\n") + "\n"
}

/// 残差收敛曲线（内联 SVG，离线可打开）；无历史时给出明确说明。
fn curve_svg(compare: &Compare) -> String {
    let series = compare
        .rows
        .iter()
        .filter(|row| row.history.len() >= 2 && row.history.iter().all(|value| *value > 0.0))
        .collect::<Vec<_>>();
    if series.is_empty() {
        return "<p class=\"muted\">未记录残差历史：无法绘制曲线，请先运行带监控输出的求解。</p>".into();
    }
    let max_len = series.iter().map(|row| row.history.len()).max().unwrap_or(2);
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for row in &series {
        for value in &row.history {
            let log = value.log10();
            low = low.min(log);
            high = high.max(log);
        }
    }
    if !(low.is_finite() && high.is_finite()) || (high - low).abs() < 1e-9 {
        low -= 0.5;
        high += 0.5;
    }
    let width = 960.0;
    let height = 260.0;
    let pad = 48.0;
    let colors = ["#0969da", "#cf222e", "#1a7f37", "#8250df", "#bf3989"];
    let mut paths = String::new();
    let mut legend = String::new();
    for (index, row) in series.iter().enumerate() {
        let color = colors[index % colors.len()];
        let points = row
            .history
            .iter()
            .enumerate()
            .map(|(step, value)| {
                let x = pad + (width - pad * 1.5) * step as f64 / (max_len.max(2) - 1) as f64;
                let y = pad + (height - pad * 1.6) * (high - value.log10()) / (high - low);
                format!("{x:.1},{y:.1}")
            })
            .collect::<Vec<_>>()
            .join(" ");
        paths.push_str(&format!(
            "<polyline fill=\"none\" stroke=\"{color}\" stroke-width=\"2\" points=\"{points}\"/>"
        ));
        legend.push_str(&format!(
            "<span style=\"display:inline-block;margin-right:16px\"><i style=\"display:inline-block;width:18px;height:3px;background:{color};vertical-align:middle;margin-right:6px\"></i>{}</span>",
            crate::report::escape(&row.case)
        ));
    }
    let axis_bottom = height - pad * 0.6;
    let axis_right = width - pad * 0.5;
    format!(
        "<svg viewBox=\"0 0 {width:.0} {height:.0}\" width=\"100%\" height=\"260\" role=\"img\" aria-label=\"残差收敛曲线\">\
         <rect x=\"0\" y=\"0\" width=\"{width:.0}\" height=\"{height:.0}\" fill=\"#ffffff\"/>\
         <text x=\"{pad:.0}\" y=\"20\" font-size=\"12\" fill=\"#57606a\">log10(残差)：上={high:.2}，下={low:.2}</text>\
         <line x1=\"{pad:.0}\" y1=\"{axis_bottom:.0}\" x2=\"{axis_right:.0}\" y2=\"{axis_bottom:.0}\" stroke=\"#d0d7de\"/>\
         <line x1=\"{pad:.0}\" y1=\"{pad:.0}\" x2=\"{pad:.0}\" y2=\"{axis_bottom:.0}\" stroke=\"#d0d7de\"/>\
         {paths}</svg><p>{legend}</p>"
    )
}

fn html(compare: &Compare, generated_at: &str) -> String {
    let settings = compare.rows.iter().flat_map(|row| row.settings.keys().cloned()).collect::<Vec<_>>();
    let metrics = compare.rows.iter().flat_map(|row| row.metrics.keys().cloned()).collect::<Vec<_>>();
    let mut columns = settings.clone();
    columns.extend(metrics.iter().map(|key| format!("metric.{key}")));
    let header = columns
        .iter()
        .map(|column| format!("<th>{}</th>", crate::report::escape(column)))
        .collect::<String>();
    let rows = compare
        .rows
        .iter()
        .map(|row| {
            let mut cells = vec![
                crate::report::escape(&row.case),
                crate::report::escape(&row.status),
                crate::report::escape(&row.acceptance),
                row.residual.map(|value| format!("{value:.6e}")).unwrap_or_default(),
            ];
            for key in &settings {
                cells.push(row.settings.get(key).map(csv_value).unwrap_or_default());
            }
            for key in &metrics {
                cells.push(row.metrics.get(key).map(csv_value).unwrap_or_default());
            }
            cells.push(row.delta.get("residual").map(|value| format!("{value:.6e}")).unwrap_or_default());
            format!("<tr>{}</tr>", cells.iter().map(|cell| format!("<td>{}</td>", crate::report::escape(cell))).collect::<String>())
        })
        .collect::<String>();
    let diffs = compare
        .diffs
        .iter()
        .map(|diff| {
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                crate::report::escape(&diff.case),
                crate::report::escape(&diff.category),
                crate::report::escape(&diff.field),
                crate::report::escape(&diff.baseline.to_string()),
                crate::report::escape(&diff.value.to_string())
            )
        })
        .collect::<String>();
    format!(
        "<!DOCTYPE html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>方案对比</title>\
         <style>body{{font-family:-apple-system,'Segoe UI',Roboto,'Noto Sans SC',sans-serif;margin:24px auto;max-width:1200px;color:#1f2328;padding:0 16px}}\
         table{{border-collapse:collapse;width:100%;font-size:13px}}td,th{{border:1px solid #d0d7de;padding:6px 8px;text-align:left}}th{{background:#f6f8fa}}\
         .muted{{color:#57606a}}</style></head><body>\
         <h1>多方案对比</h1><p class=\"muted\">扫描 {} · 生成 {} · {}</p>\
         <h2>对比表</h2><table><thead><tr><th>case</th><th>status</th><th>acceptance</th><th>residual</th>{}<th>delta.residual</th></tr></thead><tbody>{}</tbody></table>\
         <h2>残差曲线</h2>{}\
         <h2>差异定位</h2><table><thead><tr><th>case</th><th>类别</th><th>字段</th><th>baseline</th><th>当前</th></tr></thead><tbody>{}</tbody></table>\
         <p class=\"muted\">离线自包含；数值来自扫描状态文件，生成过程未启动求解。</p></body></html>",
        crate::report::escape(&compare.sweep_id),
        crate::report::escape(generated_at),
        crate::report::escape(&compare.note),
        header,
        rows,
        curve_svg(compare),
        diffs
    )
}

/// 导出 HTML + CSV 到 `04_results/reports/`。
pub fn export(root: &Path, compare: &Compare) -> Result<(PathBuf, PathBuf)> {
    let directory = root.join(crate::tools::DIR_RESULTS).join("reports");
    std::fs::create_dir_all(&directory)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    let html_path = directory.join(format!("compare-{stamp}.html"));
    let csv_path = directory.join(format!("compare-{stamp}.csv"));
    std::fs::write(&html_path, html(compare, &crate::store::now_text()))?;
    std::fs::write(&csv_path, to_csv(compare))?;
    Ok((html_path, csv_path))
}

/// `qflux_compare` 工具入口。
pub fn tool(args: &Value, ctx: &mut crate::tools::ToolCtx) -> Result<String> {
    use crate::tools::common::{get_str, paths::case_root};
    let root = case_root(ctx);
    let sweep_id = get_str(args, "sweep_id").unwrap_or_default();
    let baseline = get_str(args, "baseline").unwrap_or_default();
    let compare = build(&root, &sweep_id, &baseline)?;
    if get_str(args, "action").unwrap_or_else(|| "table".into()) == "export" {
        let (html_path, csv_path) = export(&root, &compare)?;
        return Ok(format!(
            "对比报告已导出：\n- HTML：{}\n- CSV：{}\n- {}\n数值来自扫描状态文件；离线可打开。",
            html_path.strip_prefix(&root).unwrap_or(&html_path).display(),
            csv_path.strip_prefix(&root).unwrap_or(&csv_path).display(),
            compare.note
        ));
    }
    let mut lines = vec![format!("方案对比（扫描 {}）：{}", compare.sweep_id, compare.note)];
    for row in &compare.rows {
        lines.push(format!(
            "- {}：{} / {}，残差 {}{}",
            row.case,
            row.status,
            row.acceptance,
            row.residual.map(|value| format!("{value:.3e}")).unwrap_or_else(|| "未记录".into()),
            row.delta.get("residual").map(|value| format!("，Δ 残差 {value:+.3e}")).unwrap_or_default()
        ));
    }
    lines.push(format!("- 差异 {} 条（设置/输入/结果可定位到字段）。", compare.diffs.len()));
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::precheck::samples;

    fn workspace() -> samples::Case {
        samples::make("compare", Some(samples::base_mesh()), Some(samples::base_setup()), Some(4096))
    }

    fn plan(root: &Path, params: Value) -> crate::sweep::Sweep {
        crate::sweep::plan(root, &json!({"params": params, "mode": "mock"})).unwrap()
    }

    /// TC-B2-01/02：3 个 run 的字段完整，20 个抽样数值与扫描状态一致。
    #[test]
    fn table_fields_are_complete_and_match_single_source() {
        let case = workspace();
        let sweep = plan(&case.root, json!([
            {"case": "a", "values": {"physics.inlet_velocity": 1.0, "solver.cores": 2}},
            {"case": "b", "values": {"physics.inlet_velocity": 2.0, "solver.cores": 4}},
            {"case": "c", "values": {"physics.inlet_velocity": 3.0, "solver.cores": 8}}
        ]));
        crate::sweep::run(&case.root, &crate::config::Config::default(), &sweep.id, "mock", None).unwrap();
        let compare = build(&case.root, &sweep.id, "a").unwrap();
        assert_eq!(compare.rows.len(), 3);
        let state = crate::sweep::load(&case.root, &sweep.id).unwrap();
        let mut checked = 0;
        for row in &compare.rows {
            let run = state.runs.iter().find(|run| run.name == row.case).unwrap();
            assert_eq!(row.status, run.status);
            assert_eq!(row.residual, run.residual);
            assert_eq!(row.settings.get("solver.cores"), run.params.get("solver.cores"));
            assert_eq!(row.metrics.get("drag_N"), run.metrics.get("drag_N"));
            assert_eq!(row.history, run.history);
            // 与 run 复现卡一致：设置、残差、指标来自同一快照。
            let card: Value = serde_json::from_slice(
                &std::fs::read(crate::sweep::dir(&case.root).join(&sweep.id).join("runs").join(&row.case).join("repro.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(card["card"]["result"]["residual"], json!(row.residual));
            assert_eq!(card["card"]["result"]["metrics"]["drag_N"], row.metrics["drag_N"]);
            assert_eq!(card["card"]["params"]["solver.cores"], row.settings["solver.cores"]);
            assert_eq!(row.metrics.get("power_W"), run.metrics.get("power_W"));
            assert_eq!(row.settings.get("physics.inlet_velocity"), run.params.get("physics.inlet_velocity"));
            checked += 6;
        }
        checked += compare.rows.iter().filter(|row| row.case != "a").count();
        assert!(checked >= 20, "数值抽样不足：{checked}");
        for row in compare.rows.iter().filter(|row| row.case != "a") {
            assert!(!row.delta.is_empty(), "baseline 之外的 run 应有 delta");
        }
    }

    /// TC-B2-03/04：baseline delta 正确，10 个设置/结果差异都能定位到字段。
    #[test]
    fn baseline_delta_and_ten_diffs_are_located() {
        let case = workspace();
        let sweep = plan(&case.root, json!([
            {"case": "base", "values": {"solver.cores": 2, "physics.inlet_velocity": 1.0, "physics.rpm": 100.0, "solver.max_iterations": 100}},
            {"case": "variant", "values": {"solver.cores": 8, "physics.inlet_velocity": 3.0, "physics.rpm": 300.0, "solver.max_iterations": 900, "mesh.cells": 500000, "solver.max_residual": 0.00001, "material.density_kg_m3": 1.2}}
        ]));
        crate::sweep::run(&case.root, &crate::config::Config::default(), &sweep.id, "mock", None).unwrap();
        let compare = build(&case.root, &sweep.id, "base").unwrap();
        let variant = compare.rows.iter().find(|row| row.case == "variant").unwrap();
        assert!(variant.delta.contains_key("residual"));
        let result_diffs = compare.diffs.iter().filter(|diff| diff.category == "result").count();
        let setting_diffs = compare.diffs.iter().filter(|diff| diff.category == "setting").count();
        let input_diffs = compare.diffs.iter().filter(|diff| diff.category == "input").count();
        assert!(setting_diffs >= 7, "{setting_diffs}");
        assert!(result_diffs >= 2, "{result_diffs}");
        assert_eq!(input_diffs, 1);
        assert!(compare.diffs.iter().all(|diff| !diff.field.is_empty()));
        // 无 baseline 时给出明确提示且不计算 delta。
        let plain = build(&case.root, &sweep.id, "").unwrap();
        assert!(plain.note.contains("未选择 baseline"));
        assert!(plain.rows.iter().all(|row| row.delta.is_empty()));
    }

    /// TC-B2-05：HTML/CSV 离线可打开，数值可核对。
    #[test]
    fn export_is_offline_and_csv_matches_table() {
        let case = workspace();
        let sweep = plan(&case.root, json!([
            {"case": "a", "values": {"solver.cores": 2}},
            {"case": "b", "values": {"solver.cores": 4}}
        ]));
        crate::sweep::run(&case.root, &crate::config::Config::default(), &sweep.id, "mock", None).unwrap();
        let compare = build(&case.root, &sweep.id, "a").unwrap();
        let (html_path, csv_path) = export(&case.root, &compare).unwrap();
        let page = std::fs::read_to_string(html_path).unwrap();
        assert!(page.contains("多方案对比"));
        assert!(page.contains("残差曲线") && page.contains("<svg") && page.contains("<polyline"));
        assert!(!page.contains("http://") && !page.contains("https://"));
        let csv = std::fs::read_to_string(csv_path).unwrap();
        assert!(csv.starts_with("case,status,acceptance,residual"));
        assert!(csv.contains("residual"));
        assert_eq!(csv.lines().count(), compare.rows.len() + 1);
        // mock 结果只标 mock_only，不得冒充验收通过。
        assert!(compare.rows.iter().all(|row| row.acceptance == "mock_only"));
    }

    /// S0：compare 的 sweep_id 参与路径拼接，越界编号必须拒绝。
    #[test]
    fn sweep_id_cannot_escape_case() {
        let case = workspace();
        assert!(build(&case.root, "../../etc", "").is_err());
        assert!(build(&case.root, "..", "").is_err());
    }

    /// S2：CSV 含逗号、引号、换行或首尾空格时必须转义。
    #[test]
    fn csv_cells_are_quoted_and_escaped() {
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("a\"b"), "\"a\"\"b\"");
        assert_eq!(csv_cell("a\nb"), "\"a\nb\"");
        assert_eq!(csv_cell(" a "), "\" a \"");
        assert_eq!(csv_cell("plain"), "plain");
    }

    /// S2：浮点相对容差，1e-12 级差异不得误报。
    #[test]
    fn float_differences_use_tolerance() {
        assert!(!differs(1.0, 1.0 + 1e-12));
        assert!(!differs(1.0e-6, 1.0e-6 + 1e-18));
        assert!(differs(1.0, 1.0 + 1e-6));
    }
}
