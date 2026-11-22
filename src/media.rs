//! 附件与多模态素材处理
//!
//! 提供免依赖的 Base64 编码、图片 Data URI 生成、按后缀判断文件类型，
//! 以及内置透明应用图标的解码与纹理上传。

use anyhow::{bail, Context, Result};
use std::path::Path;

/// 内置应用图标（编译期嵌入，不依赖外部文件）
const LOGO_PNG: &[u8] = include_bytes!("../assets/QFlux-AI-transparent.png");

/// 内置用户头像（人形剪影，透明底，编译期嵌入）
const USER_PNG: &[u8] = include_bytes!("../assets/user.png");

/// 解码内置图标为 RGBA 像素（失败返回 None，调用方可回退到绘制图标）
pub fn icon_rgba() -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory_with_format(LOGO_PNG, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

/// 窗口/任务栏图标
pub fn app_icon() -> Option<eframe::egui::IconData> {
    let (rgba, width, height) = icon_rgba()?;
    Some(eframe::egui::IconData {
        rgba,
        width,
        height,
    })
}

/// 用户头像纹理（透明底人形剪影，建议只在启动时调用一次）
pub fn user_texture(ctx: &eframe::egui::Context) -> Option<eframe::egui::TextureHandle> {
    let img = image::load_from_memory_with_format(USER_PNG, image::ImageFormat::Png)
        .ok()?
        .to_rgba8();
    let (w, h) = img.dimensions();
    let image =
        eframe::egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], img.as_raw());
    Some(ctx.load_texture("qflux-user", image, eframe::egui::TextureOptions::LINEAR))
}

/// 标题栏 Logo 纹理（每次调用都会重新上传，建议只在启动时调用一次）
pub fn logo_texture(ctx: &eframe::egui::Context) -> Option<eframe::egui::TextureHandle> {
    let (rgba, w, h) = icon_rgba()?;
    let image = eframe::egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
    Some(ctx.load_texture("qflux-logo", image, eframe::egui::TextureOptions::LINEAR))
}

/// 单张图片最大读取字节数（约 20MB），避免撑爆请求
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;

/// 是否为图片文件（可送入多模态模型）
pub fn is_image(path: &Path) -> bool {
    matches!(mime_of(path), Some(m) if m.starts_with("image/"))
}

/// 根据后缀推断 MIME
pub fn mime_of(path: &Path) -> Option<&'static str> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

/// 读取图片并生成 `data:image/xxx;base64,...` 形式的 Data URI
pub fn data_uri(path: &Path) -> Result<String> {
    let meta =
        std::fs::metadata(path).with_context(|| format!("无法读取图片：{}", path.display()))?;
    if meta.len() > MAX_IMAGE_BYTES {
        bail!(
            "图片过大（{:.1}MB），请压缩后重试：{}",
            meta.len() as f64 / (1024.0 * 1024.0),
            path.display()
        );
    }
    let mime = mime_of(path).unwrap_or("image/png");
    let bytes = std::fs::read(path).with_context(|| format!("读取图片失败：{}", path.display()))?;
    Ok(format!("data:{mime};base64,{}", base64_encode(&bytes)))
}

/// 去掉 Data URI 前缀，返回纯 base64（Ollama 使用）
pub fn strip_data_uri(uri: &str) -> &str {
    match uri.split_once("base64,") {
        Some((_, b64)) => b64,
        None => uri,
    }
}

/// 标准 Base64 编码（RFC 4648，含填充）
pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 0x3f) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 0x3f) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// 是否为可内联给模型的文本类文件（STEP/IGES 等文本几何也在此列）
pub fn is_text_like(path: &Path) -> bool {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "txt"
            | "md"
            | "json"
            | "csv"
            | "py"
            | "fcmacro"
            | "geo"
            | "msh"
            | "qfx"
            | "case"
            | "dat"
            | "cas"
            | "step"
            | "stp"
            | "iges"
            | "igs"
            | "brep"
            | "stl"
            | "yaml"
            | "yml"
            | "toml"
            | "log"
            | "m"
            | "bas"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_icon_has_real_transparency_and_opaque_nodes() {
        let (rgba, width, height) = icon_rgba().unwrap();
        assert_eq!(rgba[3], 0);
        assert_eq!(rgba[((width * height - 1) * 4 + 3) as usize], 0);
        let transparent = rgba.chunks_exact(4).filter(|pixel| pixel[3] == 0).count();
        assert!(transparent > (width * height) as usize / 2);
        assert!(rgba
            .chunks_exact(4)
            .any(|pixel| pixel[0] > 245 && pixel[1] > 245 && pixel[2] > 245 && pixel[3] > 240));
    }

    #[test]
    fn base64_basic() {
        assert_eq!(base64_encode(b"Man"), "TWFu");
        assert_eq!(base64_encode(b"Ma"), "TWE=");
        assert_eq!(base64_encode(b"M"), "TQ==");
        assert_eq!(base64_encode(b""), "");
    }

    /// 截图链路的数据格式：png → data:image/png;base64,...，Ollama 再去前缀
    #[test]
    fn data_uri_and_strip() {
        let p = std::env::temp_dir().join(format!("qfa-shot-{}.png", std::process::id()));
        std::fs::write(&p, b"x").unwrap();
        let uri = data_uri(&p).unwrap();
        assert!(uri.starts_with("data:image/png;base64,"));
        assert_eq!(strip_data_uri(&uri), "eA==");
        assert!(is_image(&p));
        assert_eq!(mime_of(&p), Some("image/png"));
        let _ = std::fs::remove_file(&p);
    }
}
