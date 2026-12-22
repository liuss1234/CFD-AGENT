//! v0.1.59 A3 证据报告：自包含离线 HTML，数值全部来自案例落盘文件。
//!
//! 生成过程只读案例与配置，不启动求解、不写求解目录；不联网，样式与已核验的窗口原图内联。

pub(crate) mod native;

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

/// 监测数据只做数值摘要。缺少 GUI 图时也不从数列重绘曲线。
fn residual_summary(residuals: &[(u64, f64)]) -> String {
    match (residuals.first(), residuals.last()) {
        (Some((start, _)), Some((end, value))) => format!(
            "<p>监测记录：迭代 {start} → {end}，末步最大残差 {value:.6e}。</p>"
        ),
        _ => "<p class=\"muted\">未记录残差数值。</p>".into(),
    }
}

/// 收集报告数据快照；同一份快照同时用于 HTML 与一致性核对。
pub fn facts(root: &Path, card: &Card) -> Value {
    let setup = crate::precheck::latest_setup(root).map(|(_, value)| value).unwrap_or(Value::Null);
    let mesh = crate::precheck::latest_report(root, "mesh").map(|(_, value)| value).unwrap_or(Value::Null);
    let precheck = read_latest(root, "precheck/latest.json");
    let diagnosis = read_latest(root, "diagnosis/latest.json");
    let monitors = crate::tools::solver::monitors::for_report(root, &setup);
    // 有固定工程时只使用绑定的末步，不能从其他目录的旧 Residual.dat 拼接数字。
    let residuals = if setup["model"] == "steady_laminar" {
        Vec::new()
    } else {
        residual_history(root)
    };
    json!({
        "case": {"id": card.case_id, "run_id": card.run_id, "agent_version": card.agent_version},
        "naming": card.naming,
        "setup": setup,
        "mesh": mesh,
        "precheck": precheck,
        "diagnosis": diagnosis,
        "monitors": monitors,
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

/// 按实际设置展示单区层流工况；不适用的转速项目不显示。
fn conditions(setup: &Value) -> String {
    let p = &setup["physics"];
    if setup["model"] != "steady_laminar" {
        return format!("<tr><td>转速</td><td>{} RPM</td></tr><tr><td>角速度</td><td>{} rad/s</td></tr>",
            number(&setup["rpm"], 1), number(&p["omega_rad_s"], 6));
    }
    let v = |key:&str| escape(&text(&p[key]));
    format!("<tr><td>模型 / 动量离散</td><td>稳态层流 / {}</td></tr>\
        <tr><td>密度 / 动力黏度</td><td>{} kg/m³ / {} Pa·s</td></tr>\
        <tr><td>入口速度 / 出口表压 / 壁面</td><td>{} m/s / {} Pa / {}</td></tr>\
        <tr><td>残差目标</td><td>{}</td></tr>",
        v("momentum_scheme"), v("density_kg_m3"), v("viscosity_Pa_s"), v("inlet_velocity"),
        v("outlet_gauge_pressure_Pa"), v("wall"), escape(&text(&setup["solver"]["residual_limit"])))
}

fn monitor_rows(data: &Value, history: &[(u64, f64)]) -> String {
    let m = &data["monitors"];
    if m.is_null() {
        return if data["setup"]["model"] == "steady_laminar" {
            "<p>未取得与当前工程和末场一致的完整监测记录，未推算质量守恒、压差或收敛结论。</p>".into()
        } else {
            residual_summary(history)
        };
    }
    let scalar = |key: &str| m[key].as_f64().map(|x|format!("{x:.10e}")).unwrap_or_else(||"未记录".into());
    let res = &m["residuals"];
    let residual = |k: &str| res[k].as_f64().map(|x|format!("{x:.5e}")).unwrap_or_else(||"未记录".into());
    let meets = data["setup"]["solver"]["residual_limit"].as_f64().is_some_and(|limit|
        ["continuity","U.x","U.y","U.z"].iter().all(|key|res[*key].as_f64().is_some_and(|v|v <= limit)));
    let conclusion = if meets {"四项末步残差均达到设置目标"} else {"未确认四项末步残差均达到设置目标"};
    format!("<h3>第 {} 步 · 同步监测值</h3><table><tbody>\
        <tr><td>入口 / 出口质量流量（外法向为正）</td><td>{} / {} kg/s</td></tr>\
        <tr><td>绝对质量流量差 |入口 + 出口|</td><td>{} kg/s</td></tr>\
        <tr><td>相对质量不平衡（除以入口绝对值）</td><td>{} %</td></tr>\
        <tr><td>入口 / 出口静压</td><td>{} / {} Pa</td></tr>\
        <tr><td>静压差（入口 − 出口）</td><td>{} Pa</td></tr>\
        <tr><td>连续性残差</td><td>{}</td></tr><tr><td>U.x / U.y / U.z 残差</td><td>{} / {} / {}</td></tr>\
        </tbody></table><p>{conclusion}；仅描述该末步，不代表网格无关。来源：<code>monitor/{}-*.dat</code>。</p>",
        text(&m["iteration"]), scalar("mass_in"),scalar("mass_out"),scalar("mass_error"),
        scalar("imbalance_pct"),scalar("pressure_in"),scalar("pressure_out"),scalar("pressure_drop"),
        residual("continuity"),residual("U.x"),residual("U.y"),residual("U.z"),escape(&text(&m["region"])))
}

fn html(card: &Card, data: &Value, generated_at: &str, images: &native::Images) -> String {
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
         {conditions}\
         <tr><td>能量方程 / 重力</td><td>{energy} / {gravity}</td></tr>\
         <tr><td>并行核数</td><td>{cores}</td></tr>\
         <tr><td>迭代 / 保存间隔</td><td>{iterations} / {save_interval}</td></tr>\
         <tr><td>边界名</td><td>{boundaries}</td></tr>\
         </tbody></table></section>\
         <section><h2>3 网格质量</h2><table><tbody>\
         <tr><td>单位</td><td>{units}</td></tr>\
         <tr><td>维度 / 单元 / 节点</td><td>{dimension} / {cells} / {nodes}</td></tr>\
         <tr><td>单元类型</td><td>{cell_types}</td></tr>\
         <tr><td>最小 minSICN</td><td>{sicn}</td></tr>\
         <tr><td>包围盒（m）</td><td><code>{bbox}</code></td></tr>\
         <tr><td>分区单元数</td><td><code>{zones}</code></td></tr>\
         </tbody></table></section>\
         <section><h2>4 残差与原生窗口图</h2>{summary}{pictures}</section>\
         <section><h2>5 验收证据</h2>{artifacts}</section>\
         <section><h2>6 复现卡</h2>{card}</section>\
         <section><h2>7 预检与诊断</h2><h3>预检结论</h3>{precheck_rows}<h3>失败诊断</h3>{diagnosis_rows}</section>\
         <section><h2>8 命名口径</h2><p>{naming_list}</p>\
         <p class=\"muted\">旧名只读兼容并提示迁移；interface_rotor_stator_* 是命名表唯一例外且默认关闭，需真机回读后显式启用。</p></section>\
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
        conditions = conditions(setup),
        energy = text(&setup["physics"]["energy"]),
        gravity = text(&setup["physics"]["gravity"]),
        cores = text(&setup["solver"]["cores"]),
        iterations = text(&setup["solver"]["max_iterations"]),
        save_interval = text(&setup["solver"]["save_interval"]),
        boundaries = escape(&text(&setup["boundaries"])),
        units = if mesh["units"].is_null() && mesh["bbox"].is_array() && mesh["bbox"] == setup["bbox_m"]
            && !data["monitors"].is_null() { "m（与工程包围盒一致）".into() } else { escape(&text(&mesh["units"])) },
        dimension = text(&mesh["dimension"]),
        cells = text(&mesh["cells"]),
        nodes = text(&mesh["nodes"]),
        cell_types = escape(&text(&mesh["element_types"])),
        sicn = number(&mesh["min_sicn"], 6),
        bbox = escape(&text(&mesh["bbox"])),
        zones = escape(&text(&setup["mesh"]["zone_cells"])),
        summary = monitor_rows(data, &residuals),
        pictures = images.html(),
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
figure{margin:12px 0;break-inside:avoid}img{max-width:100%;height:auto}figcaption{font-size:12px;color:#57606a}\
section{margin-bottom:8px}footer{margin-top:24px;border-top:1px solid #d0d7de;padding-top:8px;font-size:12px}";

/// 生成报告并写入 `04_results/reports/`；返回路径与快照。
pub fn build(root: &Path, cfg: &crate::config::Config) -> Result<Report> {
    if !root.is_dir() {
        bail!("案例目录不存在：{}", root.display());
    }
    let card = repro::build(root, cfg)?;
    let mut data = facts(root, &card);
    let images = native::Images::read(root);
    if let Some(session) = card.checks.get("execution") {
        anyhow::ensure!(data["monitors"] == session["monitors"], "当前监测量与验收结果不一致");
        anyhow::ensure!(card.checks["native"].is_object() && images.chart.is_some() && images.fields.len()==2,
            "本次原生速度、压力或残差曲线未完整验收；请用 export_slice 的 both 导出后再生成报告，不重算");
        data["execution"] = session.clone();
    }
    data["native_summary"] = json!(images.summary());
    let generated_at = crate::store::now_text();
    let html = html(&card, &data, &generated_at, &images);
    let directory = root.join(crate::tools::DIR_RESULTS).join("reports");
    std::fs::create_dir_all(&directory)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S-%3f").to_string();
    let path = directory.join(format!("evidence-{stamp}.html"));
    // HTML 与 JSON 使用同一张卡；与报告同名，避免覆盖案例已有的独立卡。
    crate::run_store::write_json(&path.with_extension("card.json"), &serde_json::to_value(&card)?)?;
    crate::atomic_file::atomic_write(&path, html.as_bytes())?;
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
    let attachment = Path::new(&relative).with_extension("card.json");
    let metrics = if report.data["monitors"].is_object() { "已包含同末步的质量流量、不平衡率、静压差及四项残差。" } else { "无同末步完整监测表。" };
    Ok(format!(
        "证据报告已生成：{relative}\n- 配套复现卡：{}\n- {metrics}\n- 复现卡哈希：{}\n- 预检闸门：{}\n- {}\n- 离线自包含（无外部资源）；数值来自案例落盘文件，生成未启动求解。",
        attachment.display(),
        report.card.deterministic_hash,
        match precheck {
            Some(true) => "通过",
            Some(false) => "未通过",
            None => "未运行",
        },
        text(&report.data["native_summary"])
    ))
}

#[cfg(test)]
mod tests;
