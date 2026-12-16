//! v0.1.59 A3 证据报告：自包含离线 HTML，数值全部来自案例落盘文件。
//!
//! 生成过程只读案例与配置，不启动求解、不写求解目录；不联网，样式与曲线内联。

use crate::repro::{self, Card};
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;

pub struct Report {
    pub path: PathBuf,
    pub html: String,
    pub data: Value,
    pub card: Card,
}

pub(crate) fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn text(value: &Value) -> String {
    match value {
        Value::Null => "未记录".into(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn number(value: &Value, digits: usize) -> String {
    match value.as_f64() {
        Some(value) if value.is_finite() => format!("{value:.*}", digits),
        _ => "未记录".into(),
    }
}

/// 残差曲线：内联 SVG，X 为迭代号，Y 为对数残差；无数据时不画曲线也不编造。
fn residual_svg(residuals: &[(u64, f64)]) -> String {
    let finite = residuals.iter().filter(|(_, value)| value.is_finite() && *value > 0.0).copied().collect::<Vec<_>>();
    if finite.len() < 2 {
        return "<p class=\"muted\">未记录可绘制的残差序列（不绘制曲线，也不推测收敛）。</p>".into();
    }
    let min_y = finite.iter().map(|(_, value)| *value).fold(f64::INFINITY, f64::min).log10();
    let max_y = finite.iter().map(|(_, value)| *value).fold(f64::NEG_INFINITY, f64::max).log10();
    let span_y = (max_y - min_y).max(1.0e-6);
    let first_x = finite.first().map(|(iter, _)| *iter as f64).unwrap_or(0.0);
    let last_x = finite.last().map(|(iter, _)| *iter as f64).unwrap_or(1.0);
    let span_x = (last_x - first_x).max(1.0);
    let points = finite
        .iter()
        .map(|(iter, value)| {
            let x = 40.0 + (*iter as f64 - first_x) / span_x * 560.0;
            let y = 20.0 + (max_y - value.log10()) / span_y * 160.0;
            format!("{x:.1},{y:.1}")
        })
        .collect::<Vec<_>>()
        .join(" ");
    format!(
        "<svg viewBox=\"0 0 640 200\" width=\"100%\" height=\"200\" role=\"img\" aria-label=\"残差曲线\">\
         <rect x=\"0\" y=\"0\" width=\"640\" height=\"200\" fill=\"#fff\"/>\
         <polyline fill=\"none\" stroke=\"#1f6feb\" stroke-width=\"1.6\" points=\"{points}\"/>\
         <text x=\"40\" y=\"196\" font-size=\"10\" fill=\"#666\">迭代 {first_x:.0} → {last_x:.0}</text>\
         <text x=\"40\" y=\"14\" font-size=\"10\" fill=\"#666\">最大残差 log10: {min_y:.2} … {max_y:.2}</text>\
         </svg>"
    )
}

/// 收集报告数据快照；同一份快照同时用于 HTML 与一致性核对。
pub fn facts(root: &Path, card: &Card) -> Value {
    let setup = crate::precheck::latest_setup(root).map(|(_, value)| value).unwrap_or(Value::Null);
    let mesh = crate::precheck::latest_report(root, "mesh").map(|(_, value)| value).unwrap_or(Value::Null);
    let precheck = read_latest(root, "precheck/latest.json");
    let diagnosis = read_latest(root, "diagnosis/latest.json");
    let residuals = residual_history(root);
    json!({
        "case": {"id": card.case_id, "run_id": card.run_id, "agent_version": card.agent_version},
        "naming": card.naming,
        "setup": setup,
        "mesh": mesh,
        "precheck": precheck,
        "diagnosis": diagnosis,
        "residuals": residuals.iter().map(|(iter, value)| json!([iter, value])).collect::<Vec<_>>(),
        "stages": card.stages,
        "missing": card.missing,
    })
}

fn read_latest(root: &Path, relative: &str) -> Value {
    std::fs::read(root.join(crate::store::DIR_AGENT).join(relative))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or(Value::Null)
}

fn residual_history(root: &Path) -> Vec<(u64, f64)> {
    let mut files = Vec::new();
    find_residual(root, 0, &mut files);
    files.sort();
    let Some(path) = files.pop() else { return Vec::new() };
    path.parent().map(crate::tools::solver::residual_history).unwrap_or_default()
}

fn find_residual(dir: &Path, depth: usize, output: &mut Vec<PathBuf>) {
    if depth > 6 || output.len() > 16 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            find_residual(&path, depth + 1, output);
        } else if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().to_ascii_lowercase().ends_with("-residual.dat"))
        {
            output.push(path);
        }
    }
}

fn findings_rows(precheck: &Value) -> String {
    let Some(findings) = precheck["findings"].as_array() else {
        return "<p class=\"muted\">未运行预检（未记录）。</p>".into();
    };
    if findings.is_empty() {
        return "<p class=\"muted\">预检没有产生结论。</p>".into();
    }
    let rows = findings
        .iter()
        .map(|finding| {
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td><code>{}</code></td></tr>",
                escape(&text(&finding["severity"])),
                escape(&text(&finding["code"])),
                escape(&text(&finding["title"])),
                escape(&text(&finding["evidence"]))
            )
        })
        .collect::<Vec<_>>()
        .join("");
    format!("<table><thead><tr><th>级别</th><th>code</th><th>结论</th><th>证据</th></tr></thead><tbody>{rows}</tbody></table>")
}

fn diagnosis_rows(diagnosis: &Value) -> String {
    let Some(candidates) = diagnosis["candidates"].as_array() else {
        return "<p class=\"muted\">未记录失败诊断。</p>".into();
    };
    let rows = candidates
        .iter()
        .map(|candidate| {
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                escape(&text(&candidate["category"])),
                escape(&text(&candidate["title"])),
                escape(&number(&candidate["confidence"], 2)),
                escape(&text(&candidate["rule"]))
            )
        })
        .collect::<Vec<_>>()
        .join("");
    format!("<table><thead><tr><th>类别</th><th>候选</th><th>置信度</th><th>规则</th></tr></thead><tbody>{rows}</tbody></table>")
}

fn artifact_rows(stages: &Value) -> String {
    let Some(stages) = stages.as_object() else {
        return "<p class=\"muted\">未记录阶段与产物。</p>".into();
    };
    let mut rows = String::new();
    for (name, stage) in stages {
        if let Some(artifacts) = stage["artifacts"].as_array() {
            for artifact in artifacts {
                rows.push_str(&format!(
                    "<tr><td>{}</td><td><code>{}</code></td><td>{}</td><td><code>{}</code></td><td>{}</td></tr>",
                    escape(name),
                    escape(&text(&artifact["path"])),
                    escape(&text(&artifact["kind"])),
                    escape(&text(&artifact["sha256"])),
                    if artifact["verified"] == true { "已独立回读" } else { "未回读" }
                ));
            }
        }
    }
    if rows.is_empty() {
        return "<p class=\"muted\">未记录产物证据（没有工作流产物记录）。</p>".into();
    }
    format!("<table><thead><tr><th>阶段</th><th>产物</th><th>类型</th><th>SHA256</th><th>回读</th></tr></thead><tbody>{rows}</tbody></table>")
}

fn card_rows(card: &Card) -> String {
    let rows = repro::summary(card)
        .iter()
        .map(|(key, value)| format!("<tr><td>{}</td><td><code>{}</code></td></tr>", escape(key), escape(value)))
        .collect::<Vec<_>>()
        .join("");
    let missing = if card.missing.is_empty() {
        "<p class=\"muted\">所有必填字段均有记录。</p>".to_string()
    } else {
        format!(
            "<ul>{}</ul>",
            card.missing.iter().map(|item| format!("<li>{}</li>", escape(item))).collect::<Vec<_>>().join("")
        )
    };
    format!("<table><thead><tr><th>字段</th><th>值</th></tr></thead><tbody>{rows}</tbody></table><h3>未记录项</h3>{missing}")
}

fn html(card: &Card, data: &Value, generated_at: &str) -> String {
    let setup = &data["setup"];
    let mesh = &data["mesh"];
    let residuals = data["residuals"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let iter = item.get(0)?.as_u64()?;
                    let value = item.get(1)?.as_f64()?;
                    Some((iter, value))
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let precheck = &data["precheck"];
    let diagnosis = &data["diagnosis"];
    let gate = if precheck["gate"]["passed"] == true {
        "<span class=\"ok\">预检通过</span>"
    } else if precheck["gate"]["passed"] == false {
        "<span class=\"bad\">预检未通过</span>"
    } else {
        "<span class=\"muted\">预检未运行</span>"
    };
    let precheck_counts = format!(
        "blocker {} / warning {} / info {}",
        precheck["findings"]
            .as_array()
            .map(|items| items.iter().filter(|item| item["severity"] == "blocker").count())
            .unwrap_or(0),
        precheck["findings"]
            .as_array()
            .map(|items| items.iter().filter(|item| item["severity"] == "warning").count())
            .unwrap_or(0),
        precheck["findings"]
            .as_array()
            .map(|items| items.iter().filter(|item| item["severity"] == "info").count())
            .unwrap_or(0),
    );
    let naming_list = card.naming["canonical"]
        .as_array()
        .map(|items| items.iter().map(|item| format!("<code>{}</code>", escape(&text(item)))).collect::<Vec<_>>().join("、"))
        .unwrap_or_else(|| "未记录".into());
    format!(
        "<!DOCTYPE html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>证据报告 · {case}</title>\
         <style>{style}</style></head><body>\
         <header><h1>CFD 证据报告</h1><p class=\"muted\">案例 {case} · run {run} · 生成 {generated}</p></header>\
         <section><h2>1 概览</h2><table><tbody>\
         <tr><td>Agent 版本</td><td><code>{agent}</code></td></tr>\
         <tr><td>命名口径</td><td><code>{naming}</code></td></tr>\
         <tr><td>预检闸门</td><td>{gate}（{precheck_counts}）</td></tr>\
         <tr><td>复现卡确定性哈希</td><td><code>{hash}</code></td></tr>\
         </tbody></table></section>\
         <section><h2>2 工况与设置</h2><table><tbody>\
         <tr><td>转速</td><td>{rpm} RPM</td></tr>\
         <tr><td>角速度</td><td>{omega} rad/s</td></tr>\
         <tr><td>能量方程 / 重力</td><td>{energy} / {gravity}</td></tr>\
         <tr><td>并行核数</td><td>{cores}</td></tr>\
         <tr><td>迭代 / 保存间隔</td><td>{iterations} / {save_interval}</td></tr>\
         <tr><td>边界名</td><td>{boundaries}</td></tr>\
         </tbody></table></section>\
         <section><h2>3 网格质量</h2><table><tbody>\
         <tr><td>单位</td><td>{units}</td></tr>\
         <tr><td>维度 / 单元 / 节点</td><td>{dimension} / {cells} / {nodes}</td></tr>\
         <tr><td>最小 minSICN</td><td>{sicn}</td></tr>\
         <tr><td>包围盒（m）</td><td><code>{bbox}</code></td></tr>\
         <tr><td>分区单元数</td><td><code>{zones}</code></td></tr>\
         </tbody></table></section>\
         <section><h2>4 残差与监控</h2>{svg}</section>\
         <section><h2>5 验收证据</h2>{artifacts}</section>\
         <section><h2>6 复现卡</h2>{card}</section>\
         <section><h2>7 预检与诊断</h2><h3>预检结论</h3>{precheck_rows}<h3>失败诊断</h3>{diagnosis_rows}</section>\
         <section><h2>8 命名口径</h2><p>{naming_list}</p>\
         <p class=\"muted\">旧名只读兼容并提示迁移；Wall_rotating 与 interface_rotor_stator_* 是命名表仅有的例外，需真机回读确认。</p></section>\
         <section><h2>9 限制与声明</h2><ul>\
         <li>本报告为工程复核材料，不构成网格无关性、实验精度或工程验收结论。</li>\
         <li>所有数值来自案例内落盘文件（回读报告、设置、残差），生成过程不启动求解、不改写工程。</li>\
         <li>报告离线可打开，不含外部资源；AI 摘要默认关闭，本报告未调用模型编造结论。</li>\
         </ul></section>\
         <footer class=\"muted\">QFlux Agent v{agent} · 报告 schema {schema} · 命名表 {naming}</footer>\
         </body></html>",
        case = escape(&card.case_id),
        run = escape(&card.run_id),
        generated = escape(generated_at),
        agent = escape(&card.agent_version),
        naming = escape(&card.naming_version),
        gate = gate,
        precheck_counts = escape(&precheck_counts),
        hash = escape(&card.deterministic_hash),
        rpm = number(&setup["rpm"], 1),
        omega = number(&setup["physics"]["omega_rad_s"], 6),
        energy = text(&setup["physics"]["energy"]),
        gravity = text(&setup["physics"]["gravity"]),
        cores = text(&setup["solver"]["cores"]),
        iterations = text(&setup["solver"]["max_iterations"]),
        save_interval = text(&setup["solver"]["save_interval"]),
        boundaries = escape(&text(&setup["boundaries"])),
        units = escape(&text(&mesh["units"])),
        dimension = text(&mesh["dimension"]),
        cells = text(&mesh["cells"]),
        nodes = text(&mesh["nodes"]),
        sicn = number(&mesh["min_sicn"], 6),
        bbox = escape(&text(&mesh["bbox"])),
        zones = escape(&text(&setup["mesh"]["zone_cells"])),
        svg = residual_svg(&residuals),
        artifacts = artifact_rows(&data["stages"]),
        card = card_rows(card),
        precheck_rows = findings_rows(precheck),
        diagnosis_rows = diagnosis_rows(diagnosis),
        naming_list = naming_list,
        style = CSS,
        schema = SCHEMA,
    )
}

const CSS: &str = "body{font-family:-apple-system,'Segoe UI',Roboto,'Noto Sans SC',sans-serif;margin:24px auto;max-width:960px;color:#1f2328;padding:0 16px}\
h1{font-size:22px;margin:0 0 4px}h2{font-size:16px;margin:24px 0 8px;border-bottom:1px solid #d0d7de;padding-bottom:4px}h3{font-size:14px;margin:16px 0 6px}\
table{border-collapse:collapse;width:100%;font-size:13px}td,th{border:1px solid #d0d7de;padding:6px 8px;text-align:left;vertical-align:top}\
th{background:#f6f8fa}code{font-family:ui-monospace,SFMono-Regular,Menlo,monospace;font-size:12px;word-break:break-all}\
.muted{color:#57606a}.ok{color:#1a7f37;font-weight:600}.bad{color:#cf222e;font-weight:600}\
section{margin-bottom:8px}footer{margin-top:24px;border-top:1px solid #d0d7de;padding-top:8px;font-size:12px}";

/// 生成报告并写入 `04_results/reports/`；返回路径与快照。
pub fn build(root: &Path, cfg: &crate::config::Config) -> Result<Report> {
    if !root.is_dir() {
        bail!("案例目录不存在：{}", root.display());
    }
    let card = repro::build(root, cfg)?;
    let data = facts(root, &card);
    let generated_at = crate::store::now_text();
    let html = html(&card, &data, &generated_at);
    let directory = root.join(crate::tools::DIR_RESULTS).join("reports");
    std::fs::create_dir_all(&directory)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    let path = directory.join(format!("evidence-{stamp}.html"));
    std::fs::write(&path, &html)?;
    Ok(Report { path, html, data, card })
}

/// `qflux_report` 工具入口：`card_only` 只导出复现卡。
pub fn tool(args: &Value, ctx: &mut crate::tools::ToolCtx) -> Result<String> {
    use crate::tools::common::paths::case_root;
    let root = case_root(ctx);
    if args["card_only"].as_bool() == Some(true) {
        let card = repro::build(&root, ctx.cfg)?;
        let path = repro::export(&root, &card)?;
        return Ok(format!(
            "复现卡已导出：{}\n确定性哈希 {}（同案例重复生成应一致；缺失项 {} 条已标注“未记录”）",
            path.strip_prefix(&root).unwrap_or(&path).display(),
            card.deterministic_hash,
            card.missing.len()
        ));
    }
    let report = build(&root, ctx.cfg)?;
    let relative = report.path.strip_prefix(&root).unwrap_or(&report.path).to_string_lossy().replace('\\', "/");
    let precheck = report.data["precheck"]["gate"]["passed"].as_bool();
    Ok(format!(
        "证据报告已生成：{relative}\n- 复现卡哈希：{}\n- 预检闸门：{}\n- 离线自包含（无外部资源）；数值来自案例落盘文件，生成未启动求解。",
        report.card.deterministic_hash,
        match precheck {
            Some(true) => "通过",
            Some(false) => "未通过",
            None => "未运行",
        }
    ))
}

#[cfg(test)]
mod tests;
