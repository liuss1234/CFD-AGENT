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
pub(crate) fn latest(root: &Path) -> Option<(String, Value)> {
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
fn verified_bytes(
    root: &Path,
    id: &str,
    item: &Value,
    source: &str,
    file: &str,
) -> Option<Vec<u8>> {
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
    // 必须解码实际像素；合法 PNG、尺寸和摘要均不能证明图表控件已完成绘制。
    if u64::from(width) * u64::from(height) > 24_000_000 {
        return None;
    }
    let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).ok()?;
    has_content(&image.to_rgba8(), source == CHART).then_some(bytes)
}

/// 排除全透明、纯背景、只有边缘图例的空控件。固定残差窗口采用多色曲线，
/// 检查中部跨列的彩色轨迹；只读像素，不修改导出文件，也不对收敛性作判断。
fn has_content(img: &image::RgbaImage, chart: bool) -> bool {
    let (w, h) = img.dimensions();
    let mut colors = 0;
    let mut low = [255u8; 3];
    let mut high = [0u8; 3];
    let mut visible = 0;
    for x in w / 6..w - w / 6 {
        let mut colored = false;
        for y in h / 8..h - h / 8 {
            let p = img.get_pixel(x, y).0;
            if p[3] < 128 {
                continue;
            }
            visible += 1;
            for k in 0..3 {
                low[k] = low[k].min(p[k]);
                high[k] = high[k].max(p[k]);
            }
            colored |= p[0].max(p[1]).max(p[2]) - p[0].min(p[1]).min(p[2]) >= 24;
        }
        colors += u32::from(colored);
    }
    visible > 64
        && (0..3).any(|k| high[k].saturating_sub(low[k]) >= 24)
        && (!chart || colors > w / 12)
}

/// 工具回执与报告入口使用同一套验图规则，避免向模型报告空图成功。
pub(crate) fn check_export(root: &Path, id: &str, output: &str) -> anyhow::Result<()> {
    let batch: Value = serde_json::from_str(output.trim_end().lines().last().unwrap_or(""))?;
    let fields = batch["images"].as_array().filter(|v| !v.is_empty());
    anyhow::ensure!(
        batch["source"] == "qflux_ui_v1" && fields.is_some(),
        "没有原生窗口图回执"
    );
    for item in fields.into_iter().flatten() {
        let file = match item["field"].as_str() {
            Some("p") => "pressure.png",
            Some("U.mag") => "speed.png",
            _ => anyhow::bail!("未识别的截面变量"),
        };
        anyhow::ensure!(
            verified_bytes(root, id, item, POST, file).is_some(),
            "后处理窗口图片为空或与回执不符，未通过验图"
        );
    }
    if !batch["chart"].is_null() {
        anyhow::ensure!(residual_window(&batch["chart"]) && verified_bytes(root, id, &batch["chart"], CHART, "residual.png").is_some(),
            "Residual 窗口没有可识别的彩色曲线或与回执不符。可用新编号重试一次 export_slice；仍缺图则说明，不重算、不重绘。");
    }
    Ok(())
}

/// 工作台和报告共用通过校验的同一批原始字节，禁止界面按文件名猜测结果。
pub(crate) struct Plot {
    pub file: &'static str,
    pub title: String,
    pub hash: String,
    pub bytes: Vec<u8>,
    width: u64,
    height: u64,
    source: &'static str,
}

fn figure(
    root: &Path,
    id: &str,
    item: &Value,
    source: &'static str,
    file: &'static str,
    title: &str,
) -> Option<Plot> {
    let bytes = verified_bytes(root, id, item, source, file)?;
    let hash = item["sha256"].as_str()?;
    let width = item["width"].as_u64()?;
    let height = item["height"].as_u64()?;
    Some(Plot {
        file,
        title: title.into(),
        hash: hash.into(),
        bytes,
        width,
        height,
        source,
    })
}

impl Plot {
    fn html(&self) -> String {
        let Self {
            title,
            width,
            height,
            source,
            hash,
            bytes,
            ..
        } = self;
        let raw = STANDARD.encode(bytes);
        format!(
            "<figure><img alt=\"{title}\" src=\"data:image/png;base64,{raw}\">\
        <figcaption>{title} · TF-QFLUX {source} · {width} × {height}<br>\
        <code>SHA-256 {hash}</code></figcaption></figure>"
        )
    }
}

/// 只返回可重新选择的切片参数。历史回执中的路径、编号和任意文本不能成为命令。
/// 无曲线窗口的情况只报告缺图，不建议反复重试；这里只处理曾导出过的空白图。
pub(crate) fn blank_chart_slice(root: &Path) -> Option<Value> {
    if !root.join("00_agent/gui_operations").is_dir() {
        return None;
    }
    let (id, batch) = latest(root)?;
    let chart = &batch["chart"];
    if chart["source"] != CHART
        || !residual_window(chart)
        || verified_bytes(root, &id, chart, CHART, "residual.png").is_some()
    {
        return None;
    }
    let axis = batch["axis"].as_str()?;
    let position = batch["position_m"].as_f64()?;
    if !matches!(axis, "x" | "y" | "z") {
        return None;
    }
    let fields = batch["images"].as_array()?;
    let speed = fields.iter().any(|i| i["field"] == "U.mag");
    let pressure = fields.iter().any(|i| i["field"] == "p");
    let field = match (speed, pressure) {
        (true, true) => "both",
        (true, false) => "speed",
        (false, true) => "pressure",
        _ => return None,
    };
    Some(serde_json::json!({"axis":axis,"position_m":position,"field":field}))
}

fn residual_window(item: &Value) -> bool {
    matches!(
        item["window"]
            .as_str()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .as_str(),
        "residual" | "residuals" | "残差" | "残差曲线"
    )
}

#[derive(Default)]
pub(crate) struct Images {
    pub chart: Option<Plot>,
    pub fields: Vec<Plot>,
}

impl Images {
    pub(crate) fn read(root: &Path) -> Self {
        let Some((id, batch)) = latest(root) else {
            return Self::default();
        };
        let chart = &batch["chart"];
        let chart = if residual_window(chart) {
            figure(root, &id, chart, CHART, "residual.png", "残差收敛曲线")
        } else {
            None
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
                    if let Some(plot) = figure(root, &id, item, POST, file, &caption) {
                        fields.push(plot);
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
            self.chart.as_ref().map(Plot::html).unwrap_or_default(),
            self.fields.iter().map(Plot::html).collect::<String>()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_chart_stub_and_plain_background_are_not_plots() {
        // 实测异常尺寸：只有左上角 100×30 是纯白，其他区域全透明。
        let mut img = image::RgbaImage::new(942, 385);
        for x in 0..100 {
            for y in 0..30 {
                img.put_pixel(x, y, image::Rgba([255; 4]));
            }
        }
        assert!(!has_content(&img, true) && !has_content(&img, false));
        let white = image::RgbaImage::from_pixel(600, 300, image::Rgba([255; 4]));
        assert!(!has_content(&white, true) && !has_content(&white, false));
    }
}
