//! 文本层 PDF 抽取：`read_pdf` 工具、附件预览与知识库共用。
//!
//! 能力边界（v0.1.58 定稿）：只做文本层抽取，不做 OCR、密码解密、版面/表格还原与
//! 图片抽取；PDF 视为不可信输入，不执行内嵌脚本、动作或外链，路径必须位于案例或
//! 工作目录内。失败一律返回分级状态与可执行结论，不把空文本或乱码当作成功。

use crate::tools::common::paths::resolve_path;
use crate::tools::ToolCtx;
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::io::Read;
use std::path::{Path, PathBuf};

/// 抽取器版本：算法或文本格式变化时必须递增，旧缓存随之失效。
pub(crate) const EXTRACTOR_VERSION: &str = "pdf-text-1";
/// 单个 PDF 文件大小上限，超过直接判定为 too_large，不尝试解析。
pub(crate) const MAX_FILE_BYTES: u64 = 64 * 1024 * 1024;
/// 页数上限。
pub(crate) const MAX_PAGES: u32 = 2000;
/// 单篇抽取文本上限，超出后截断并标记。
pub(crate) const MAX_TEXT_BYTES: usize = 32 * 1024 * 1024;
/// 单页解压内容上限，防止压缩炸弹。
const PAGE_DECOMPRESS_LIMIT: usize = 4 * 1024 * 1024;
/// 默认与最大的单次输出字节数（工具结果上限 8 KiB）。
const DEFAULT_MAX_BYTES: usize = 7168;
const MAX_OUTPUT_BYTES: usize = 7168;
/// 默认页数。
const DEFAULT_PAGE_COUNT: u32 = 5;
/// 单次最多读取页数。
const MAX_PAGE_COUNT: u32 = 20;
/// 附件预览页数与字节上限。
pub(crate) const PREVIEW_PAGES: u32 = 3;
pub(crate) const PREVIEW_BYTES: usize = 2000;
/// 乱码判定阈值：替换符与控制字符占比超过该值即判为字体缺少映射。
const GARBLE_RATIO: f64 = 0.05;

/// 抽取状态（与工具返回的英文状态值一致）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    Ok,
    Encrypted,
    NoTextLayer,
    FontMissing,
    Corrupt,
    Empty,
    TooLarge,
    Unsupported,
}

impl Status {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Encrypted => "encrypted",
            Status::NoTextLayer => "no_text_layer",
            Status::FontMissing => "font_missing",
            Status::Corrupt => "corrupt",
            Status::Empty => "empty",
            Status::TooLarge => "too_large",
            Status::Unsupported => "unsupported",
        }
    }

    fn parse(text: &str) -> Status {
        match text {
            "encrypted" => Status::Encrypted,
            "no_text_layer" => Status::NoTextLayer,
            "font_missing" => Status::FontMissing,
            "corrupt" => Status::Corrupt,
            "empty" => Status::Empty,
            "too_large" => Status::TooLarge,
            "unsupported" => Status::Unsupported,
            _ => Status::Ok,
        }
    }

    /// 用户可执行的结论：每类失败都要能据此决定下一步。
    pub(crate) fn conclusion(self) -> &'static str {
        match self {
            Status::Ok => "文本层读取成功。",
            Status::Encrypted => "文件已加密，本版不支持解密；请提供无密码版本后再读取。",
            Status::NoTextLayer => {
                "疑似扫描件或无文本层，本版不支持 OCR；请先 OCR 生成文本层 PDF 后再读取。"
            }
            Status::FontMissing => {
                "字体缺少 ToUnicode 映射，抽取文本可能乱码；本版不还原字形，请提供带文本层的可复制 PDF。"
            }
            Status::Corrupt => "文件结构损坏，无法解析；请重新导出或修复 PDF 后再读取。",
            Status::Empty => "文件没有可读文本（内容为空）；本版不做 OCR，请确认文件是否完整。",
            Status::TooLarge => "文件超过大小或页数上限，已拒绝解析；请拆分后分别读取。",
            Status::Unsupported => "该 PDF 结构本版不支持；请另存为常规 PDF 1.4-1.7 后再试。",
        }
    }
}

/// 缓存元数据：只有源 SHA256 与抽取器版本一致时才命中。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Meta {
    pub source: String,
    pub size: u64,
    pub modified: u128,
    pub sha256: String,
    pub extractor: String,
    pub pages: u32,
    pub status: String,
    pub warnings: Vec<String>,
    pub bytes: usize,
    pub truncated: bool,
    #[serde(default)]
    pub title: Option<String>,
}

/// 一次抽取结果（或缓存命中结果）。
#[derive(Clone, Debug)]
pub(crate) struct Extract {
    pub text: String,
    pub pages: u32,
    pub status: Status,
    pub warnings: Vec<String>,
    pub truncated: bool,
    pub cached: bool,
}

impl Extract {
    fn failed(status: Status, conclusion: &str) -> Self {
        Self {
            text: String::new(),
            pages: 0,
            status,
            warnings: vec![conclusion.to_string()],
            truncated: false,
            cached: false,
        }
    }
}

/// 有案例时写 `00_agent/pdf_text/`，无案例时写工作目录 `_previews/pdf_text/`。
pub(crate) fn case_cache_root(ctx: &ToolCtx) -> PathBuf {
    preview_cache_root(ctx.wf.case_dir.trim(), ctx.cfg.workspace.trim())
}

/// 附件与工具共用的缓存目录推导（不依赖 ToolCtx）。
pub(crate) fn preview_cache_root(case_dir: &str, workspace: &str) -> PathBuf {
    if !case_dir.is_empty() {
        return Path::new(case_dir).join("00_agent").join("pdf_text");
    }
    if !workspace.is_empty() {
        return Path::new(workspace).join("_previews").join("pdf_text");
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("_previews")
        .join("pdf_text")
}

/// 流式计算 SHA256，同时扫描 `/Encrypt` 标记（分块携带前一块尾部，避免跨越边界漏检）。
fn digest_and_encrypt(path: &Path) -> Result<(String, bool)> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut encrypted = false;
    let mut carry: Vec<u8> = Vec::new();
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        if !encrypted {
            let mut window = std::mem::take(&mut carry);
            window.extend_from_slice(&buffer[..read]);
            if window.windows(8).any(|bytes| bytes == b"/Encrypt") {
                encrypted = true;
            }
            let keep = window.len().saturating_sub(7);
            carry = window[keep..].to_vec();
        }
    }
    Ok((format!("{:x}", hasher.finalize()), encrypted))
}

fn modified_nanos(path: &Path) -> u128 {
    path.metadata()
        .ok()
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|value| value.as_nanos())
        .unwrap_or(0)
}

fn load_meta(path: &Path) -> Option<Meta> {
    let bytes = std::fs::read(path).ok()?;
    if bytes.len() > 64 * 1024 {
        return None;
    }
    serde_json::from_slice(&bytes).ok()
}

fn persist(cache_root: &Path, hash: &str, meta: &Meta, text: &str) -> Result<()> {
    crate::atomic_file::atomic_write(&cache_root.join(format!("{hash}.txt")), text.as_bytes())?;
    crate::atomic_file::atomic_write(
        &cache_root.join(format!("{hash}.json")),
        &serde_json::to_vec_pretty(meta)?,
    )
}

/// 抽取（带磁盘缓存）：命中条件为源 SHA256 与抽取器版本一致。
pub(crate) fn extract(source: &Path, cache_root: &Path) -> Extract {
    let size = match source.metadata() {
        Ok(meta) if meta.is_file() => meta.len(),
        Ok(_) => return Extract::failed(Status::Corrupt, "路径不是普通文件，无法读取。"),
        Err(error) => {
            return Extract::failed(Status::Corrupt, &format!("无法读取文件：{error}"))
        }
    };
    if size == 0 {
        return Extract::failed(Status::Empty, Status::Empty.conclusion());
    }
    if size > MAX_FILE_BYTES {
        return Extract::failed(
            Status::TooLarge,
            &format!(
                "文件 {:.1} MiB 超过 {} MiB 上限；请拆分后分别读取。",
                size as f64 / 1048576.0,
                MAX_FILE_BYTES / 1048576
            ),
        );
    }
    let (hash, encrypted) = match digest_and_encrypt(source) {
        Ok(value) => value,
        Err(error) => {
            return Extract::failed(Status::Corrupt, &format!("读取文件失败：{error}"))
        }
    };
    if let Some(meta) = load_meta(&cache_root.join(format!("{hash}.json"))) {
        if meta.sha256 == hash && meta.extractor == EXTRACTOR_VERSION {
            if let Ok(text) = std::fs::read_to_string(cache_root.join(format!("{hash}.txt"))) {
                return Extract {
                    text,
                    pages: meta.pages,
                    status: Status::parse(&meta.status),
                    warnings: meta.warnings,
                    truncated: meta.truncated,
                    cached: true,
                };
            }
        }
    }
    let result = if encrypted {
        Extract::failed(Status::Encrypted, Status::Encrypted.conclusion())
    } else {
        parse(source)
    };
    let meta = Meta {
        source: source.display().to_string(),
        size,
        modified: modified_nanos(source),
        sha256: hash.clone(),
        extractor: EXTRACTOR_VERSION.to_string(),
        pages: result.pages,
        status: result.status.as_str().to_string(),
        warnings: result.warnings.clone(),
        bytes: result.text.len(),
        truncated: result.truncated,
        title: pdf_title(source).or_else(|| first_text_line(&result.text)),
    };
    // 缓存写入失败不影响本次结果，只是下次需要重新抽取。
    let _ = persist(cache_root, &hash, &meta, &result.text);
    result
}

/// 尝试读取 PDF 元数据标题（失败返回 None）。
fn pdf_title(source: &Path) -> Option<String> {
    let doc = lopdf::Document::load(source).ok()?;
    let info = doc.trailer.get(b"Info").ok()?.as_reference().ok()?;
    let dict = doc.get_object(info).ok()?.as_dict().ok()?;
    let title = dict.get(b"Title").ok()?.as_str().ok()?;
    let text = decode_text(title);
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.chars().take(120).collect())
    }
}

/// PDF 文本串可能是 UTF-16BE（带 BOM）或 PDFDocEncoding，这里只做安全解码。
fn decode_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFE && bytes[1] == 0xFF {
        let mut out = String::new();
        for pair in bytes[2..].chunks(2) {
            if pair.len() == 2 {
                let code = u16::from_be_bytes([pair[0], pair[1]]);
                out.push(char::from_u32(code as u32).unwrap_or('\u{FFFD}'));
            }
        }
        return out;
    }
    bytes
        .iter()
        .map(|byte| char::from_u32(*byte as u32).unwrap_or('\u{FFFD}'))
        .collect()
}

/// 文本实际覆盖到第几页：按页标记最大值，没有标记时为 0。
fn covered_pages(text: &str) -> u32 {
    text.lines()
        .filter_map(|line| {
            let trimmed = line.trim();
            trimmed
                .strip_prefix("[[page:")?
                .strip_suffix("]]")?
                .trim()
                .parse()
                .ok()
        })
        .max()
        .unwrap_or(0)
}

/// 抽取文本首个非空行（跳过页标记），用作没有元数据标题时的文档名。
fn first_text_line(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || (trimmed.starts_with("[[page:") && trimmed.ends_with("]]")) {
            continue;
        }
        return Some(trimmed.chars().take(120).collect());
    }
    None
}

/// 实际解析：逐页抽取，拼接 `[[page:N]]` 页标记。
fn parse(source: &Path) -> Extract {
    let doc = match lopdf::Document::load(source) {
        Ok(doc) => doc,
        Err(error) => {
            let text = error.to_string().to_lowercase();
            let status = if text.contains("encrypt") || text.contains("password") {
                Status::Encrypted
            } else {
                Status::Corrupt
            };
            return Extract::failed(status, status.conclusion());
        }
    };
    if doc.is_encrypted() {
        return Extract::failed(Status::Encrypted, Status::Encrypted.conclusion());
    }
    let pages = doc.get_pages();
    if pages.is_empty() {
        return Extract::failed(Status::Unsupported, Status::Unsupported.conclusion());
    }
    if pages.len() > MAX_PAGES as usize {
        return Extract::failed(
            Status::TooLarge,
            &format!(
                "共 {} 页，超过 {} 页上限；请拆分后分别读取。",
                pages.len(),
                MAX_PAGES
            ),
        );
    }
    let mut warnings = Vec::new();
    let mut page_texts = Vec::new();
    let mut images = 0usize;
    let mut failed_pages = 0usize;
    let mut text_ops = false;
    let mut missing_map = 0usize;
    for (number, page_id) in &pages {
        let text = match doc.extract_text_with_limit(&[*number], PAGE_DECOMPRESS_LIMIT) {
            Ok(text) => text,
            Err(error) => {
                failed_pages += 1;
                if warnings.len() < 5 {
                    warnings.push(format!("第 {number} 页抽取失败：{error}"));
                }
                String::new()
            }
        };
        page_texts.push((*number, text));
        images += doc
            .get_page_images(*page_id)
            .map(|list| list.len())
            .unwrap_or(0);
        // 有文本绘制指令却抽不出文字，通常就是字体缺少 ToUnicode 映射。
        let content = doc.get_page_content(*page_id);
        text_ops |= content
            .windows(2)
            .any(|pair| pair == b"Tj" || pair == b"TJ");
        missing_map += doc
            .get_page_fonts(*page_id)
            .map(|fonts| {
                fonts
                    .values()
                    .filter(|font| font.get(b"ToUnicode").is_err())
                    .count()
            })
            .unwrap_or(0);
    }
    if failed_pages == pages.len() {
        let mut result = Extract::failed(Status::Corrupt, Status::Corrupt.conclusion());
        result.warnings.extend(warnings);
        return result;
    }
    let mut text = String::new();
    let mut visible = 0usize;
    let mut garbled = 0usize;
    for (number, page) in &page_texts {
        text.push_str(&format!("[[page:{number}]]\n"));
        text.push_str(page.trim_end());
        text.push('\n');
        for ch in page.chars() {
            if ch.is_whitespace() {
                continue;
            }
            visible += 1;
            if ch == '\u{FFFD}' || (ch.is_control() && !matches!(ch, '\n' | '\t' | '\r')) {
                garbled += 1;
            }
        }
    }
    let mut truncated = false;
    if text.len() > MAX_TEXT_BYTES {
        let mut end = MAX_TEXT_BYTES;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        truncated = true;
        warnings.push(format!(
            "抽取文本超过 {} MiB，已截断；只能读到截断位置。",
            MAX_TEXT_BYTES / 1048576
        ));
    }
    let status = if visible == 0 {
        if images > 0 {
            Status::NoTextLayer
        } else if text_ops {
            // 页面确有文字绘制指令，但没有任何字符能映射成 Unicode。
            Status::FontMissing
        } else {
            Status::Empty
        }
    } else if visible >= 20 && garbled as f64 / visible as f64 > GARBLE_RATIO {
        Status::FontMissing
    } else {
        if missing_map > 0 && warnings.len() < 5 {
            warnings.push(format!(
                "有 {missing_map} 个字体缺少 ToUnicode 映射，个别字符可能缺字。"
            ));
        } else if garbled > 0 && warnings.len() < 5 {
            warnings.push(format!(
                "有 {garbled} 个字符无法映射，个别位置可能缺字或乱码。"
            ));
        }
        Status::Ok
    };
    if status != Status::Ok {
        warnings.insert(0, status.conclusion().to_string());
    }
    Extract {
        text,
        pages: pages.len() as u32,
        status,
        warnings: warnings.into_iter().take(6).collect(),
        truncated,
        cached: false,
    }
}

/// 返回页标记所在的字节偏移（页标记独占一行）。
fn page_offset(text: &str, page: u32) -> Option<usize> {
    let marker = format!("[[page:{page}]]");
    let mut offset = 0usize;
    for line in text.split_inclusive('\n') {
        if line.trim_end() == marker {
            return Some(offset);
        }
        offset += line.len();
    }
    None
}

/// 把字节偏移调整到合法 UTF-8 字符边界（向下取整）。
fn floor_boundary(text: &str, offset: usize) -> usize {
    let mut index = offset.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

/// 渲染单次输出：头部 + 正文片段 + 续读游标，总长度受 `max_bytes` 约束。
fn render(
    extract: &Extract,
    name: &str,
    from: usize,
    limit: usize,
    max_bytes: usize,
    pages: Option<(u32, u32)>,
) -> String {
    let budget = max_bytes.clamp(512, MAX_OUTPUT_BYTES);
    let mut head = format!("PDF：{name}\n");
    if extract.pages > 0 {
        head.push_str(&format!("总页数：{}\n", extract.pages));
    } else {
        head.push_str("总页数：未知\n");
    }
    if let Some((from, to)) = pages {
        head.push_str(&format!("页范围：第 {from}-{to} 页\n"));
    }
    head.push_str(&format!(
        "抽取状态：{}\n缓存：{}\n",
        extract.status.as_str(),
        if extract.cached { "命中" } else { "本次抽取" }
    ));
    if extract.status != Status::Ok {
        head.push_str(&format!("结论：{}\n", extract.status.conclusion()));
        for warning in &extract.warnings {
            head.push_str(&format!("说明：{warning}\n"));
        }
        head.push_str("正文：（没有返回可读正文，本次不当作读取成功）");
        return head;
    }
    if !extract.warnings.is_empty() {
        head.push_str(&format!("告警：{}\n", extract.warnings.join("；")));
    }
    if extract.truncated {
        head.push_str("注意：抽取文本已截断，只能读到截断位置。\n");
    }
    let total = extract.text.len();
    let limit = limit.min(total);
    let start = floor_boundary(&extract.text, from.min(limit));
    if start >= limit {
        head.push_str(&format!(
            "位置：已到末尾（共 {total} 字节）\n---\n（没有更多内容）"
        ));
        return head;
    }
    // 预留位置行与续读提示的最大长度，保证总长不超过单次预算。
    const RESERVE: usize = 170;
    let body_budget = budget.saturating_sub(head.len() + RESERVE).max(1);
    let mut end = floor_boundary(&extract.text, (start + body_budget).min(limit));
    // 优先在完整行处分段；单行超长时退回字符边界，绝不切半个字符。
    if end < limit {
        if let Some(position) = extract.text[start..end].rfind('\n') {
            if position > 0 {
                end = start + position + 1;
            }
        }
    }
    let mut out = head;
    out.push_str(&format!(
        "位置：第 {start}-{end} 字节（共 {total} 字节）\n---\n"
    ));
    out.push_str(&extract.text[start..end]);
    out.push_str("\n---\n");
    if end < limit {
        out.push_str(&format!(
            "续读：offset_bytes={end} 可继续读取剩余 {} 字节。",
            limit - end
        ));
    } else if limit < total {
        // 页范围限制先到：游标仍是全文绝对偏移，可直接续读到后面各页。
        out.push_str(&format!(
            "续读：offset_bytes={end} 可越过本页范围继续读取剩余 {} 字节。",
            total - end
        ));
    } else {
        out.push_str("续读：已到末尾。");
    }
    out
}

/// `read_pdf` 工具入口：只读，不改变工作流阶段，也不触发宿主预检。
pub(crate) fn tool(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let raw = args["path"].as_str().context("缺少 path")?;
    let page_start = args
        .get("page_start")
        .and_then(Value::as_u64)
        .unwrap_or(1) as u32;
    let page_count = args
        .get("page_count")
        .and_then(Value::as_u64)
        .unwrap_or(DEFAULT_PAGE_COUNT as u64) as u32;
    let offset = args
        .get("offset_bytes")
        .and_then(Value::as_u64)
        .map(|value| value as usize);
    let max_bytes = args
        .get("max_bytes")
        .and_then(Value::as_u64)
        .map(|value| value as usize)
        .unwrap_or(DEFAULT_MAX_BYTES)
        .clamp(512, MAX_OUTPUT_BYTES);
    ensure!(page_start >= 1, "page_start 从 1 开始");
    ensure!(
        (1..=MAX_PAGE_COUNT).contains(&page_count),
        "page_count 取值范围 1-{MAX_PAGE_COUNT}"
    );
    let path = resolve_path(ctx, raw)?;
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")),
        "只支持 .pdf 文件：{}",
        path.display()
    );
    ensure!(path.is_file(), "PDF 不存在：{}", path.display());
    ensure!(!path.is_symlink(), "不接受符号链接路径：{}", path.display());
    let extract = extract(&path, &case_cache_root_checked(ctx));
    let name = path
        .file_name()
        .map(|value| value.to_string_lossy().to_string())
        .unwrap_or_else(|| "document.pdf".into());
    let start = match offset {
        Some(offset) => {
            ensure!(
                extract.status == Status::Ok,
                "{}",
                extract.status.conclusion()
            );
            ensure!(
                offset <= extract.text.len(),
                "offset_bytes 超出抽取文本长度（共 {} 字节）",
                extract.text.len()
            );
            offset
        }
        None => {
            if extract.status != Status::Ok {
                return Ok(render(&extract, &name, 0, extract.text.len(), max_bytes, None));
            }
            let covered = covered_pages(&extract.text).max(1);
            ensure!(
                page_start <= covered,
                if extract.truncated {
                    format!(
                        "page_start={page_start} 超出已抽取范围（文档共 {} 页，但文本在 {} MiB 处截断，只覆盖到第 {covered} 页；可用 offset_bytes 续读到文本末尾）",
                        extract.pages,
                        MAX_TEXT_BYTES / 1048576
                    )
                } else {
                    format!("page_start={page_start} 超出总页数（共 {} 页）", extract.pages)
                }
            );
            let end_page = page_start.saturating_add(page_count);
            let start = page_offset(&extract.text, page_start).unwrap_or(0);
            match page_offset(&extract.text, end_page) {
                Some(end) => {
                    // 只渲染 [start, end) 范围内的内容：临时裁剪后再渲染。
                    // 页范围只限制本次渲染窗口；游标仍按全文绝对偏移返回。
                    let last = (page_start + page_count - 1).min(covered);
                    return Ok(render(
                        &extract,
                        &name,
                        start,
                        end,
                        max_bytes,
                        Some((page_start, last)),
                    ));
                }
                None => {
                    return Ok(render(
                        &extract,
                        &name,
                        start,
                        extract.text.len(),
                        max_bytes,
                        Some((page_start, extract.pages.max(page_start))),
                    ))
                }
            }
        }
    };
    Ok(render(&extract, &name, start, extract.text.len(), max_bytes, None))
}

/// 工具/界面共用的缓存目录（带案例校验）。
fn case_cache_root_checked(ctx: &ToolCtx) -> PathBuf {
    let root = case_cache_root(ctx);
    // 缓存目录必须在案例或工作目录内，避免越界写入。
    let case = ctx.wf.case_dir.trim();
    let workspace = ctx.cfg.workspace.trim();
    let mut allowed: Vec<PathBuf> = Vec::new();
    if !case.is_empty() {
        allowed.push(crate::tools::common::paths::real_path(Path::new(case)));
    }
    if !workspace.is_empty() {
        allowed.push(crate::tools::common::paths::real_path(Path::new(workspace)));
    }
    if allowed.is_empty() {
        return root;
    }
    let resolved = crate::tools::common::paths::real_path(&root);
    if allowed.iter().any(|base| resolved.starts_with(base)) {
        resolved
    } else {
        allowed
            .first()
            .cloned()
            .unwrap_or(root)
            .join("pdf_text")
    }
}

/// 附件预览：前 3 页或 2000 字节，先到先得；失败只给结论，不阻断发送。
pub(crate) fn preview(path: &Path, cache_root: &Path, pages: u32, bytes: usize) -> String {
    let extract = extract(path, cache_root);
    if extract.status != Status::Ok {
        return format!(
            "  PDF 抽取失败（{}）：{}",
            extract.status.as_str(),
            extract.status.conclusion()
        );
    }
    let pages = pages.clamp(1, PREVIEW_PAGES);
    let end_page = pages.saturating_add(1);
    let start = page_offset(&extract.text, 1).unwrap_or(0);
    let end = page_offset(&extract.text, end_page).unwrap_or(extract.text.len());
    let slice = &extract.text[start..end.min(extract.text.len())];
    let mut end_byte = slice.len().min(bytes);
    end_byte = floor_boundary(slice, end_byte);
    let mut out = format!(
        "  内容预览（截断）：总页数 {}，抽取状态 {}\n```\n{}",
        extract.pages,
        extract.status.as_str(),
        &slice[..end_byte]
    );
    if end_byte < slice.len() || end < extract.text.len() {
        out.push_str("\n…（预览已截断）");
    }
    out.push_str("\n```\n  完整内容或指定页请用 read_pdf 读取（先分页，避免一次读满上下文）。\n");
    out
}

/// 知识库抽取：缓存写知识库根目录 `.qagent-pdf/`，返回抽取文本供索引与 read_kb 使用。
pub(crate) fn kb_extract(root: &Path, path: &Path) -> Extract {
    extract(path, &root.join(".qagent-pdf"))
}

/// 按「源路径 + 源文件 SHA256 + 抽取器版本」查知识库缓存元数据。
///
/// 不用大小/修改时间做有效期判定：同尺寸替换或时间戳精度不足都会读到旧文本。
/// 只读取元数据文件，不解析 PDF。
pub(crate) fn kb_cached(root: &Path, path: &Path) -> Option<Meta> {
    kb_cached_with(&KbCache::load(root), path)
}

fn kb_cached_with(cache: &KbCache, path: &Path) -> Option<Meta> {
    let (digest, _) = digest_and_encrypt(path).ok()?;
    cache.find(path, &digest).cloned()
}

/// 知识库 PDF 缓存索引：一次读取 `.qagent-pdf/` 下全部元数据。
pub(crate) struct KbCache {
    metas: Vec<Meta>,
}

impl KbCache {
    pub(crate) fn load(root: &Path) -> Self {
        let mut metas = Vec::new();
        if let Ok(entries) = std::fs::read_dir(root.join(".qagent-pdf")) {
            for entry in entries.flatten() {
                let path = entry.path();
                if !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
                {
                    continue;
                }
                if let Some(meta) = load_meta(&path) {
                    metas.push(meta);
                }
            }
        }
        Self { metas }
    }

    fn find(&self, path: &Path, digest: &str) -> Option<&Meta> {
        self.metas.iter().find(|meta| {
            meta.extractor == EXTRACTOR_VERSION
                && meta.sha256 == digest
                && Path::new(&meta.source) == path
        })
    }
}

/// 知识库状态：只用缓存与文件大小判定，供列表展示；未抽取过的不做解析。
/// 返回（状态、缓存标题、失败原因、是否已有抽取缓存）。
pub(crate) fn kb_status(
    root: &Path,
    path: &Path,
) -> (Status, Option<String>, Option<String>, bool, bool) {
    kb_status_with(&KbCache::load(root), path)
}

/// 带缓存索引的版本：列表场景只扫描一次 `.qagent-pdf/`，避免逐篇重复读目录。
pub(crate) fn kb_status_with(
    cache: &KbCache,
    path: &Path,
) -> (Status, Option<String>, Option<String>, bool, bool) {
    let size = path.metadata().map(|meta| meta.len()).unwrap_or(0);
    if size > MAX_FILE_BYTES {
        return (
            Status::TooLarge,
            None,
            Some(format!(
                "文件 {:.1} MiB 超过 {} MiB 上限，未索引。",
                size as f64 / 1048576.0,
                MAX_FILE_BYTES / 1048576
            )),
            true,
            false,
        );
    }
    if let Some(meta) = kb_cached_with(cache, path) {
        let status = Status::parse(&meta.status);
        let reason = if status == Status::Ok {
            None
        } else {
            Some(
                meta.warnings
                    .first()
                    .cloned()
                    .unwrap_or_else(|| status.conclusion().to_string()),
            )
        };
        let truncated = meta.truncated || meta.bytes > crate::kb::MAX_PDF_TEXT_BYTES;
        return (status, meta.title, reason, true, truncated);
    }
    if size == 0 {
        return (
            Status::Empty,
            None,
            Some(Status::Empty.conclusion().to_string()),
            true,
            false,
        );
    }
    (Status::Ok, None, None, false, false)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use serde_json::json;

    /// 构造最小可用 PDF：对象按顺序编号，xref 偏移按实际字节计算。
    fn build(objects: &[String], trailer_extra: &str) -> Vec<u8> {
        let mut out = String::from("%PDF-1.4\n");
        let mut offsets = Vec::new();
        for (index, body) in objects.iter().enumerate() {
            offsets.push(out.len());
            out.push_str(&format!("{} 0 obj\n{body}\nendobj\n", index + 1));
        }
        let xref = out.len();
        out.push_str(&format!("xref\n0 {}\n", objects.len() + 1));
        out.push_str("0000000000 65535 f \n");
        for offset in &offsets {
            out.push_str(&format!("{offset:010} 00000 n \n"));
        }
        out.push_str(&format!(
            "trailer\n<< /Size {} /Root 1 0 R {trailer_extra} >>\nstartxref\n{xref}\n%%EOF\n",
            objects.len() + 1
        ));
        out.into_bytes()
    }

    fn escape(text: &str) -> String {
        text.replace('\\', "\\\\")
            .replace('(', "\\(")
            .replace(')', "\\)")
    }

    fn stream(content: &str) -> String {
        format!(
            "<< /Length {} >>\nstream\n{}\nendstream",
            content.len(),
            content
        )
    }

    /// 文本层 PDF：每页一段文字，Helvetica 标准字体。
    pub(crate) fn text_pdf(pages: &[&str]) -> Vec<u8> {
        let count = pages.len();
        let mut objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            format!(
                "<< /Type /Pages /Kids [{}] /Count {count} >>",
                (0..count)
                    .map(|index| format!("{} 0 R", 3 + index * 2))
                    .collect::<Vec<_>>()
                    .join(" ")
            ),
        ];
        for (index, text) in pages.iter().enumerate() {
            let page_id = 3 + index * 2;
            objects.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 {} 0 R >> >> /Contents {} 0 R >>",
               3 + count * 2,
                page_id + 1
            ));
            objects.push(stream(&format!(
                "BT /F1 12 Tf 72 720 Td ({}) Tj ET",
                escape(text)
            )));
        }
        objects.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into());
        build(&objects, "")
    }

    /// 只有图像、没有文字的 PDF（模拟扫描件）。
    pub(crate) fn scanned_pdf() -> Vec<u8> {
        let objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /XObject << /Im1 5 0 R >> >> /Contents 4 0 R >>".into(),
            stream("q 100 0 0 100 72 600 cm /Im1 Do Q"),
            "<< /Type /XObject /Subtype /Image /Width 2 /Height 2 /ColorSpace /DeviceGray /BitsPerComponent 8 /Length 4 >>\nstream\n\x01\x02\x03\x04\nendstream".into(),
        ];
        build(&objects, "")
    }

    /// 字体缺少 ToUnicode 的 PDF：Type0 + Identity-H，抽取结果是控制字符。
    pub(crate) fn font_missing_pdf() -> Vec<u8> {
        let objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>".into(),
            stream("BT /F1 12 Tf 72 720 Td <00010002000300040005000600070008> Tj ET"),
            "<< /Type /Font /Subtype /Type0 /BaseFont /ABCDEF+SimSun /Encoding /Identity-H /DescendantFonts [6 0 R] >>".into(),
            "<< /Type /Font /Subtype /CIDFontType2 /BaseFont /ABCDEF+SimSun /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> >>".into(),
        ];
        build(&objects, "")
    }

    pub(crate) fn encrypted_pdf() -> Vec<u8> {
        let objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>".into(),
            stream("BT /F1 12 Tf 72 720 Td (secret) Tj ET"),
            "<< /Filter /Standard /V 1 /R 2 /O (owner) /U (user) /P -1 >>".into(),
        ];
        build(&objects, "/Encrypt 5 0 R ")
    }

    pub(crate) fn empty_pdf() -> Vec<u8> {
        let objects = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".into(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".into(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R >>".into(),
            stream(""),
        ];
        build(&objects, "")
    }

    fn temp() -> PathBuf {
        let root = std::env::temp_dir().join(format!("qfa-pdf-{}", crate::run_store::unique_id()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn write(root: &Path, name: &str, bytes: &[u8]) -> PathBuf {
        let path = root.join(name);
        std::fs::write(&path, bytes).unwrap();
        path
    }

    fn cache(root: &Path) -> PathBuf {
        root.join("cache")
    }

    #[test]
    fn extracts_pages_with_markers_and_reports_count() {
        let root = temp();
        let pdf = write(&root, "manual.pdf", &text_pdf(&["page one alpha", "page two beta"]));
        let result = extract(&pdf, &cache(&root));
        assert_eq!(result.status, Status::Ok);
        assert_eq!(result.pages, 2);
        assert!(result.text.contains("[[page:1]]"), "{}", result.text);
        assert!(result.text.contains("[[page:2]]"));
        assert!(result.text.contains("page one alpha"));
        assert!(result.text.contains("page two beta"));
        assert!(result.text.find("[[page:1]]") < result.text.find("[[page:2]]"));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 页范围标注以「文本实际覆盖到的页」为准，截断后不会把范围标到未抽取的页。
    #[test]
    fn covered_pages_uses_the_last_page_marker() {
        assert_eq!(covered_pages("[[page:1]]\na\n[[page:3]]\nc\n"), 3);
        assert_eq!(covered_pages("没有页标记的纯文本"), 0);
        assert_eq!(covered_pages("[[page:7]]\n"), 7);
    }

    #[test]
    fn cursor_continuation_reassembles_without_gaps_or_repeats() {
        let root = temp();
        let body: String = (0..80)
            .map(|index| format!("line-{index} 边界条件与残差说明\n"))
            .collect();
        let pdf = write(&root, "long.pdf", &text_pdf(&[body.as_str()]));
        let result = extract(&pdf, &cache(&root));
        assert_eq!(result.status, Status::Ok);
        // 用小步长模拟多次续读，拼回后必须与原文一致。
        let mut offset = 0usize;
        let mut joined = String::new();
        for _ in 0..200 {
            let scoped = Extract {
                text: result.text.clone(),
                ..result.clone()
            };
            let html = render(&scoped, "long.pdf", offset, scoped.text.len(), 600, None);
            let start = offset;
            let next = html
                .split("续读：offset_bytes=")
                .nth(1)
                .and_then(|rest| rest.split_whitespace().next())
                .and_then(|value| value.parse::<usize>().ok());
            let end = next.unwrap_or(result.text.len());
            if end <= start {
                break;
            }
            joined.push_str(&result.text[start..end]);
            offset = end;
            if end >= result.text.len() {
                break;
            }
        }
        assert_eq!(joined, result.text, "续读拼接不得重复或遗漏");
        assert!(render(&result, "long.pdf", result.text.len(), result.text.len(), 600, None).contains("已到末尾"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cache_hits_by_hash_and_invalidates_on_change_or_version() {
        let root = temp();
        let cache_root = cache(&root);
        let pdf = write(&root, "doc.pdf", &text_pdf(&["cache probe"]));
        let first = extract(&pdf, &cache_root);
        assert!(!first.cached);
        let files: Vec<PathBuf> = std::fs::read_dir(&cache_root)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        assert_eq!(files.len(), 2, "缓存应同时写 .txt 与 .json");
        assert!(files.iter().any(|path| path.extension().is_some_and(|ext| ext == "txt")));
        let second = extract(&pdf, &cache_root);
        assert!(second.cached, "源未改动时必须命中缓存");
        assert_eq!(second.text, first.text);
        // 抽取器版本变化后旧缓存失效。
        let meta_path = files
            .iter()
            .find(|path| path.extension().is_some_and(|ext| ext == "json"))
            .unwrap();
        let mut meta: Meta = serde_json::from_slice(&std::fs::read(meta_path).unwrap()).unwrap();
        meta.extractor = "pdf-text-0".into();
        std::fs::write(meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();
        assert!(!extract(&pdf, &cache_root).cached, "抽取器版本变化必须失效");
        // 源文件修改后重新抽取。
        std::fs::write(&pdf, text_pdf(&["changed body text"])).unwrap();
        let changed = extract(&pdf, &cache_root);
        assert!(!changed.cached);
        assert!(changed.text.contains("changed body text"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn classifies_encrypted_scanned_font_missing_corrupt_and_empty() {
        let root = temp();
        let cache_root = cache(&root);
        let encrypted = write(&root, "locked.pdf", &encrypted_pdf());
        let result = extract(&encrypted, &cache_root);
        assert_eq!(result.status, Status::Encrypted);
        assert!(result.warnings[0].contains("不支持解密"));
        assert!(result.text.is_empty(), "加密文件不得返回空白成功");

        let scanned = write(&root, "scan.pdf", &scanned_pdf());
        let result = extract(&scanned, &cache_root);
        assert_eq!(result.status, Status::NoTextLayer);
        assert!(result.warnings[0].contains("OCR"));

        let garbled = write(&root, "garbled.pdf", &font_missing_pdf());
        let result = extract(&garbled, &cache_root);
        assert_eq!(result.status, Status::FontMissing, "{:?}", result);
        assert!(result.warnings[0].contains("乱码"));

        let corrupt = write(&root, "broken.pdf", b"%PDF-1.4\n not really a pdf");
        assert_eq!(extract(&corrupt, &cache_root).status, Status::Corrupt);

        let empty = write(&root, "empty.pdf", &empty_pdf());
        assert_eq!(extract(&empty, &cache_root).status, Status::Empty);

        // 每次失败都必须有可执行结论，不能只返回空串。
        for path in [&encrypted, &scanned, &garbled, &corrupt, &empty] {
            let result = extract(path, &cache_root);
            assert_ne!(result.status, Status::Ok);
            assert!(!result.status.conclusion().is_empty());
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejects_oversized_files_and_reports_too_large() {
        let root = temp();
        let path = root.join("huge.pdf");
        let file = std::fs::File::create(&path).unwrap();
        file.set_len(MAX_FILE_BYTES + 1).unwrap();
        drop(file);
        let result = extract(&path, &cache(&root));
        assert_eq!(result.status, Status::TooLarge);
        assert!(result.text.is_empty());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn render_never_exceeds_byte_budget_or_splits_characters() {
        let root = temp();
        let line = "很长的中文句子用于检查字节预算与字符边界。\n";
        let body: String = line.repeat(400);
        let mut extract = Extract {
            text: format!("[[page:1]]\n{body}"),
            pages: 1,
            status: Status::Ok,
            warnings: vec![],
            truncated: false,
            cached: false,
        };
        for budget in [512usize, 600, 1024, 7168] {
            let out = render(&extract, "x.pdf", 0, extract.text.len(), budget, None);
            assert!(out.len() <= budget, "输出 {} 超过预算 {budget}", out.len());
            assert!(out.is_char_boundary(out.len()), "不得切在半个字符上");
            assert!(out.contains("[[page:1]]"));
        }
        // 失败状态只给结论，不返回正文。
        extract.status = Status::Encrypted;
        extract.text.clear();
        let out = render(&extract, "x.pdf", 0, extract.text.len(), 1024, None);
        assert!(out.contains("encrypted"));
        assert!(out.contains("不支持解密"));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 页范围读取返回的游标是全文绝对偏移：用它续读可无重叠拼回后续页。
    #[test]
    fn page_window_cursor_is_absolute_and_reassembles_pages() {
        let root = temp();
        let cache_root = cache(&root);
        let pdf = write(
            &root,
            "window.pdf",
            &text_pdf(&["window page one", "window page two", "window page three"]),
        );
        let mut cfg = crate::config::Config::default();
        cfg.workspace = root.to_string_lossy().to_string();
        let mut wf = crate::workflow::Workflow::default();
        wf.reset(root.to_string_lossy().to_string());
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let name = pdf.file_name().unwrap().to_string_lossy().to_string();
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut |_| {},
        };
        let first = tool(&json!({"path": name, "page_start": 1, "page_count": 1}), &mut ctx).unwrap();
        assert!(first.contains("页范围：第 1-1 页"), "{first}");
        assert!(!first.contains("window page two"), "只应返回第一页：{first}");
        let cursor = first
            .split("offset_bytes=")
            .nth(1)
            .and_then(|rest| {
                let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
                digits.parse::<usize>().ok()
            })
            .expect("页范围读取必须给出续读游标");
        let full = extract(&pdf, &cache_root);
        assert!(cursor > 0 && cursor <= full.text.len());
        let rest = tool(&json!({"path": name, "offset_bytes": cursor}), &mut ctx).unwrap();
        assert!(rest.contains("window page two"), "{rest}");
        assert!(rest.contains("window page three"), "{rest}");
        assert!(!rest.contains("window page one"), "续读不得重复第一页：{rest}");
        // 绝对偏移语义：游标处就是全文该位置的字节。
        assert_eq!(&full.text[cursor..cursor + "[[page:2]]".len()], "[[page:2]]");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn preview_reports_status_and_limits_pages() {
        let root = temp();
        let cache_root = cache(&root);
        let pdf = write(
            &root,
            "preview.pdf",
            &text_pdf(&["preview one", "preview two", "preview three", "preview four"]),
        );
        let text = preview(&pdf, &cache_root, PREVIEW_PAGES, PREVIEW_BYTES);
        assert!(text.contains("内容预览"), "{text}");
        assert!(text.contains("总页数 4"));
        assert!(text.contains("preview one"));
        assert!(!text.contains("preview four"));
        assert!(text.contains("read_pdf"));
        let locked = write(&root, "locked.pdf", &encrypted_pdf());
        let failed = preview(&locked, &cache_root, PREVIEW_PAGES, PREVIEW_BYTES);
        assert!(failed.contains("encrypted"));
        assert!(!failed.contains("内容预览（截断）"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn tool_rejects_non_pdf_and_out_of_bound_paths() {
        let root = temp();
        let outside = std::env::temp_dir().join(format!("qfa-pdf-out-{}", crate::run_store::unique_id()));
        std::fs::create_dir_all(&outside).unwrap();
        let file = write(&root, "doc.pdf", &text_pdf(&["tool body"]));
        std::fs::write(outside.join("secret.pdf"), text_pdf(&["outside"])).unwrap();
        let mut cfg = crate::config::Config::default();
        cfg.workspace = root.to_string_lossy().to_string();
        let mut wf = crate::workflow::Workflow::default();
        wf.reset(root.to_string_lossy().to_string());
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let name = file.file_name().unwrap().to_string_lossy().to_string();
        let escape_path = outside.join("secret.pdf").to_string_lossy().to_string();
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut |_| {},
        };
        let ok = tool(&json!({"path": name}), &mut ctx).unwrap();
        assert!(ok.contains("[[page:1]]"), "{ok}");
        let escaped = tool(&json!({"path": "../secret.pdf"}), &mut ctx);
        assert!(escaped.is_err(), "跨目录 .. 必须拒绝：{escaped:?}");
        assert!(tool(&json!({"path": escape_path}), &mut ctx).is_err());
        assert!(tool(&json!({"path": "doc.txt"}), &mut ctx).is_err());
        assert!(tool(&json!({"path": name, "page_start": 0}), &mut ctx).is_err());
        assert!(tool(&json!({"path": name, "page_count": 21}), &mut ctx).is_err());
        assert!(tool(&json!({"path": name, "page_start": 9}), &mut ctx).is_err());
        assert!(root.join("00_agent/pdf_text").is_dir(), "有案例时缓存写入 00_agent/pdf_text");
        std::fs::remove_dir_all(root).unwrap();
        std::fs::remove_dir_all(outside).unwrap();
    }
}
