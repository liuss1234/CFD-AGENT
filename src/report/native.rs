//! 只内嵌当前末场的原生窗口 PNG。报告只读回执，不启动 GUI、不绘制图表。
use crate::tools::common::paths::resolve_case_path;
use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

const MAX_PNG: u64 = 32 * 1024 * 1024;
const POST: &str = "ICmdExportPostImage";
const CHART: &str = "ICmdExportChartWindowImage";

/// 同一操作的图组成一组；最新导出失败时也不向前翻找旧图。
fn latest(root: &Path) -> Option<(String, Value)> {
    let folder = resolve_case_path(root, "00_agent/gui_operations").ok()?;
    let mut last: Option<Value> = None;
    for entry in fs::read_dir(folder).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_str()?;
        if !name.starts_with("op-") || !name.ends_with(".json") {
            continue;
        }
        if !entry.file_type().ok()?.is_file() || entry.metadata().ok()?.len() > 512 * 1024 {
            return None;
        }
        let r: Value = serde_json::from_slice(&fs::read(entry.path()).ok()?).ok()?;
        if r["action"] != "export_slice" {
            continue;
        }
        let id = r["id"].as_str()?;
        if id.is_empty()
            || id.len() > 96
            || name != format!("op-{id}.json")
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return None;
        }
        let token = r["token"].as_str()?;
        if last
            .as_ref()
            .is_none_or(|old| old["token"].as_str().is_some_and(|s| s < token))
        {
            last = Some(r);
        }
    }
    let r = last?;
    if r["state"] != "done" || !r["host"].as_str()?.starts_with("gui-") {
        return None;
    }
    let line = r["output"].as_str()?.trim_end().lines().last()?;
    let batch: Value = serde_json::from_str(line).ok()?;
    if batch["source"] != "qflux_ui_v1" {
        return None;
    }
    let project = resolve_case_path(root, "03_project").ok()?;
    let dir = crate::run_store::active(&project).ok()?;
    let qfx = resolve_case_path(root, batch["qfx"].as_str()?).ok()?;
    let dat = resolve_case_path(root, batch["dat"].as_str()?).ok()?;
    // 复用求解验收的当前工程、末步和日志检查；同路径被覆盖也不能沿用回执。
    if qfx.parent()? != dir
        || !crate::tools::solver::completed_gui_field(&qfx, &dat)
        || batch["dat_sha256"] != crate::validation::sha256(&dat).ok()?
        || batch["qfx_sha256"] != crate::validation::sha256(&qfx).ok()?
    {
        return None;
    }
    Some((r["id"].as_str()?.to_owned(), batch))
}

/// 固定文件名与操作目录双向核对，防止把散落的旧图或链接目标当成原图。
fn figure(
    root: &Path,
    id: &str,
    item: &Value,
    source: &str,
    file: &str,
    title: &str,
) -> Option<String> {
    if item["source"] != source {
        return None;
    }
    let path = resolve_case_path(root, item["path"].as_str()?).ok()?;
    let expect = resolve_case_path(root, ".")
        .ok()?
        .join("04_results/slices")
        .join(id)
        .join(file);
    if path != expect || !path.is_file() || fs::metadata(&path).ok()?.len() > MAX_PNG {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    let hash = format!("{:x}", Sha256::digest(&bytes));
    if item["sha256"] != hash
        || !bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR")
        || !bytes.ends_with(b"\0\0\0\0IEND\xaeB\x60\x82")
    {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    if width == 0 || height == 0 || item["width"] != width || item["height"] != height {
        return None;
    }
    let raw = STANDARD.encode(bytes);
    Some(format!(
        "<figure><img alt=\"{title}\" src=\"data:image/png;base64,{raw}\">\
        <figcaption>{title} · TF-QFLUX {source} · {width} × {height}<br>\
        <code>SHA-256 {hash}</code></figcaption></figure>"
    ))
}

#[derive(Default)]
pub(super) struct Images {
    chart: Option<String>,
    fields: Vec<String>,
}

impl Images {
    pub(super) fn read(root: &Path) -> Self {
        let Some((id, batch)) = latest(root) else {
            return Self::default();
        };
        let chart = &batch["chart"];
        let window = chart["window"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        let chart = match window.as_str() {
            "residual" | "residuals" | "残差" | "残差曲线" => {
                figure(root, &id, chart, CHART, "residual.png", "残差收敛曲线")
            }
            _ => None,
        };
        let mut fields = Vec::new();
        if let (Some(items), Some(axis @ ("x" | "y" | "z")), Some(pos)) = (
            batch["images"].as_array(),
            batch["axis"].as_str(),
            batch["position_m"].as_f64(),
        ) {
            for (key, file, title) in [
                ("U.mag", "speed.png", "速度模值"),
                ("p", "pressure.png", "静压"),
            ] {
                if let Some(item) = items
                    .iter()
                    .find(|v| v["field"] == key && v["window"].is_i64())
                {
                    let caption = format!("{title} · {axis} = {pos} m");
                    if let Some(html) = figure(root, &id, item, POST, file, &caption) {
                        fields.push(html);
                    }
                }
            }
        }
        Self { chart, fields }
    }

    pub(super) fn summary(&self) -> String {
        let chart = if self.chart.is_some() {
            "已导出"
        } else {
            "缺图"
        };
        format!(
            "TF-QFLUX 原生窗口：云图 {} 张，残差曲线{chart}。缺图或来源不符时不重绘。",
            self.fields.len()
        )
    }

    pub(super) fn html(&self) -> String {
        format!(
            "<p class=\"muted\">{}</p>{}{}",
            self.summary(),
            self.chart.as_deref().unwrap_or(""),
            self.fields.join("")
        )
    }
}
