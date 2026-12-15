//! 本地知识库（轻量 RAG）
//!
//! - 目录：%APPDATA%\QFluxAgent\knowledge（其他平台回退到 XDG 配置目录）
//! - 支持 .md / .markdown / .txt，递归扫描，跳过隐藏文件与超大文件
//! - 检索采用字符二元组打分（与技能经验检索一致），不引入向量库与额外依赖
//! - 仅当 Config::kb_enabled 打开时才注入提示词并下发 search_kb / read_kb

use crate::config::{home_dir, Config};
use anyhow::{Context, Result};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

mod index;

/// 可检索的文本扩展名（小写）；PDF 只取文本层，不做 OCR。
const SUPPORTED_EXTS: [&str; 4] = ["md", "markdown", "txt", "pdf"];
/// 单篇文本文档最大字节数，避免把超大日志纳入检索
const MAX_DOC_BYTES: u64 = 2 * 1024 * 1024;
/// 单篇 PDF 参与索引的抽取文本上限
pub(crate) const MAX_PDF_TEXT_BYTES: usize = 2 * 1024 * 1024;
/// 设置页预热 PDF 抽取的时间与数量预算，避免界面长时间无响应
const WARM_BUDGET: Duration = Duration::from_secs(2);
const WARM_MAX_DOCS: usize = 8;
/// 单条命中片段最大字符数
const MAX_SNIPPET_CHARS: usize = 600;
/// 一次检索结果的总字符预算
const MAX_RESULT_CHARS: usize = 4000;
/// 注入系统提示词的知识库说明上限（只放固定说明，不列文档清单）
const MAX_HINT_CHARS: usize = 400;
/// read_kb 单次返回的字符预算
const MAX_READ_CHARS: usize = 6000;
/// 检索命中要求：至少命中的二元组数量
const MIN_OVERLAP: usize = 2;
/// 检索命中要求：查询二元组覆盖率下限
const MIN_COVERAGE: f64 = 0.2;
/// 片段去重阈值：与已保留片段的二元组 Jaccard 相似度达到该值即视为重复
const DEDUP_THRESHOLD: f64 = 0.6;
/// 结果缓存有效期
const CACHE_TTL_SECS: u64 = 600;
/// 结果缓存条数上限
const CACHE_MAX_ENTRIES: usize = 32;
/// 递归扫描深度上限
const MAX_SCAN_DEPTH: usize = 4;

/// PDF 文档在知识库中的抽取状态。
#[derive(Clone, Debug)]
pub struct PdfInfo {
    pub status: crate::pdf::Status,
    /// 失败或超限原因；可检索时为 None
    pub note: Option<String>,
    /// 是否已有抽取缓存（未缓存时列表不做解析）
    pub indexed: bool,
    /// 抽取文本超过单篇 2 MiB 上限：只索引前 2 MiB
    pub truncated: bool,
}

/// 知识库文档元信息
#[derive(Clone, Debug)]
pub struct DocMeta {
    /// 相对知识库根目录的路径，统一使用正斜杠，作为文档标识
    pub name: String,
    /// 展示用标题（取首个一级标题，PDF 取元数据标题，否则取文件名）
    pub title: String,
    /// 绝对路径
    pub path: PathBuf,
    /// 文件大小（字节）
    pub size: u64,
    /// 修改时间（Unix 纳秒），用于检索缓存失效判定
    pub modified: u128,
    /// PDF 专有状态；文本类文档为 None
    pub pdf: Option<PdfInfo>,
}

impl DocMeta {
    pub fn is_pdf(&self) -> bool {
        self.pdf.is_some()
    }

    /// 是否参与检索与 read_kb；失败/超限的 PDF 仍出现在列表，但不参与检索。
    pub fn searchable(&self) -> bool {
        self.pdf
            .as_ref()
            .is_none_or(|info| info.status == crate::pdf::Status::Ok)
    }
}

/// 检索结果缓存条目
struct CacheEntry {
    key: String,
    at: Instant,
    value: String,
}

static SEARCH_CACHE: OnceLock<Mutex<Vec<CacheEntry>>> = OnceLock::new();

/// 知识库根目录
pub fn knowledge_root() -> PathBuf {
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("QFluxAgent").join("knowledge");
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"));
    base.join("qflux-agent").join("knowledge")
}

/// 列出知识库中的全部文档（按相对路径排序）
pub fn list_docs() -> Vec<DocMeta> {
    list_docs_in_with_status(&knowledge_root())
}

/// 轻量列表：不计算 PDF 抽取状态（不读缓存、不哈希源文件），
/// 供启动、检索与提示词路径使用；PDF 状态按「可检索」处理，实际失败在抽取时给出。
pub fn list_docs_light() -> Vec<DocMeta> {
    list_docs_in(&knowledge_root())
}

fn list_docs_in(root: &Path) -> Vec<DocMeta> {
    list_docs_meta(root, false)
}

/// 带 PDF 状态的列表：按源文件 SHA256 匹配缓存，供设置页展示。
fn list_docs_in_with_status(root: &Path) -> Vec<DocMeta> {
    list_docs_meta(root, true)
}

fn list_docs_meta(root: &Path, with_status: bool) -> Vec<DocMeta> {
    let mut out = Vec::new();
    // 每帧只建一次缓存索引：避免对每篇 PDF 重复扫描 `.qagent-pdf/`。
    let cache = with_status.then(|| crate::pdf::KbCache::load(root));
    collect(root, root, 0, &mut out, with_status, cache.as_ref());
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn collect(
    root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<DocMeta>,
    with_status: bool,
    cache: Option<&crate::pdf::KbCache>,
) {
    if depth > MAX_SCAN_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let file_name = entry.file_name().to_string_lossy().to_string();
        if file_name.starts_with('.') {
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_dir() {
            collect(root, &path, depth + 1, out, with_status, cache);
            continue;
        }
        // 符号链接不索引：避免把知识库外的文件带进检索。
        if !file_type.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .unwrap_or_default();
        if !SUPPORTED_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        let size = meta.len();
        if ext != "pdf" && (size == 0 || size > MAX_DOC_BYTES) {
            continue;
        }
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let name = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let (title, pdf) = if ext == "pdf" {
            let (status, cached_title, note, indexed, truncated) = if let Some(cache) = cache {
                crate::pdf::kb_status_with(cache, &path)
            } else {
                (crate::pdf::Status::Ok, None, None, false, false)
            };
            let title = cached_title
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| file_name.clone());
            (
                title,
                Some(PdfInfo {
                    status,
                    note,
                    indexed,
                    truncated,
                }),
            )
        } else {
            (
                index::title(&path, size, modified).unwrap_or_else(|| name.clone()),
                None,
            )
        };
        out.push(DocMeta {
            name,
            title,
            path,
            size,
            modified,
            pdf,
        });
    }
}

/// 取文档首个一级标题作为展示名；没有标题时用文件名
fn title_of(path: &Path) -> Option<String> {
    use std::io::Read;
    // 只读前 4 KB，避免每轮刷新提示词时把大文档整体载入
    let file = std::fs::File::open(path).ok()?;
    let mut buf = Vec::new();
    file.take(4096).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    for line in text.lines().take(20) {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("# ") {
            let title = rest.trim();
            if !title.is_empty() {
                return Some(title.to_string());
            }
        }
    }
    None
}

/// PDF 在设置页的状态文案：失败与超限必须可见，不能静默消失。
pub fn pdf_status_text(info: &PdfInfo) -> String {
    use crate::pdf::Status;
    let label = match info.status {
        Status::Ok if info.truncated => "可检索（已截断至前 2 MiB）",
        Status::Ok if info.indexed => "可检索",
        Status::Ok => "待索引（首次检索时抽取）",
        Status::Encrypted => "已加密，未索引",
        Status::NoTextLayer => "疑似扫描件，未索引",
        Status::FontMissing => "字体缺少映射，未索引",
        Status::Corrupt => "文件损坏，未索引",
        Status::Empty => "空文档，未索引",
        Status::TooLarge => "超限未索引",
        Status::Unsupported => "结构不支持，未索引",
    };
    match &info.note {
        Some(note) if !note.trim().is_empty() => format!("{label}：{note}"),
        _ => label.to_string(),
    }
}

/// 设置页预热：对尚未抽取的 PDF 做一次有预算的抽取，让状态与标题可见。
///
/// 只在用户进入设置页时调用；提示词刷新与检索路径都不得触发批量解析。
pub fn list_docs_warm() -> Vec<DocMeta> {
    let root = knowledge_root();
    let docs = list_docs_in_with_status(&root);
    let start = Instant::now();
    let mut done = 0usize;
    for meta in docs
        .iter()
        .filter(|meta| meta.is_pdf() && meta.searchable())
    {
        if done >= WARM_MAX_DOCS || start.elapsed() > WARM_BUDGET {
            break;
        }
        if meta.pdf.as_ref().is_some_and(|info| info.indexed) {
            continue;
        }
        let _ = crate::pdf::kb_extract(&root, &meta.path);
        done += 1;
    }
    if done == 0 {
        docs
    } else {
        list_docs_in_with_status(&root)
    }
}

/// 文档正文：文本类直接读文件，PDF 读抽取缓存（必要时抽取），统一限制 2 MiB。
pub(super) fn doc_text(root: &Path, meta: &DocMeta) -> Result<String> {
    let mut text = if meta.is_pdf() {
        let extract = crate::pdf::kb_extract(root, &meta.path);
        if extract.status != crate::pdf::Status::Ok {
            return Err(anyhow::anyhow!(
                "PDF 未索引：{}",
                extract
                    .warnings
                    .first()
                    .cloned()
                    .unwrap_or_else(|| extract.status.conclusion().to_string())
            ));
        }
        extract.text
    } else {
        std::fs::read_to_string(&meta.path)
            .with_context(|| format!("读取文档失败：{}", meta.path.display()))?
    };
    if meta.is_pdf() {
        cap_pdf_text(&mut text);
    }
    Ok(text)
}

/// 单篇 PDF 参与索引与读取的文本上限（2 MiB），按字符边界截断。
fn cap_pdf_text(text: &mut String) {
    if text.len() <= MAX_PDF_TEXT_BYTES {
        return;
    }
    let mut end = MAX_PDF_TEXT_BYTES;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    text.push_str("\n…（PDF 抽取文本超过 2 MiB，已截断用于索引）\n");
}

/// PDF 文本中 `[[page:N]]` 标记所在的行号（1 起），用于检索命中标注页码。
fn page_map(text: &str) -> Vec<(usize, u32)> {
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("[[page:") else {
            continue;
        };
        let Some(number) = rest.strip_suffix("]]").and_then(|v| v.parse::<u32>().ok()) else {
            continue;
        };
        out.push((index + 1, number));
    }
    out
}

fn page_at(map: &[(usize, u32)], line: usize) -> Option<u32> {
    map.iter()
        .rev()
        .find(|(start, _)| *start <= line)
        .map(|(_, page)| *page)
}

/// 当前配置下参与检索的文档；kb_docs 为空表示全部文档
fn enabled_docs(root: &Path, cfg: &Config) -> Vec<DocMeta> {
    list_docs_in(root)
        .into_iter()
        .filter(|meta| doc_enabled(cfg, &meta.name))
        .collect()
}

/// 判断某篇文档是否参与检索（空清单 = 全部）
pub fn doc_enabled(cfg: &Config, name: &str) -> bool {
    !cfg.kb_none && (cfg.kb_docs.is_empty() || cfg.kb_docs.iter().any(|item| item == name))
}

pub fn toggle_doc(cfg: &mut Config, docs: &[DocMeta], name: String, on: bool) {
    if !cfg.kb_none && cfg.kb_docs.is_empty() {
        cfg.kb_docs = docs.iter().map(|d| d.name.clone()).collect();
    }
    cfg.kb_docs.retain(|item| item != &name);
    if on {
        cfg.kb_docs.push(name);
    }
    cfg.kb_none = cfg.kb_docs.is_empty();
}

/// 检索知识库并返回带来源与行号的片段（进程内缓存，命中时零磁盘扫描）
pub fn search(cfg: &Config, query: &str, limit: usize) -> String {
    let root = knowledge_root();
    let query = query.trim();
    if query.is_empty() {
        return "检索内容为空：请提供关键词或问题描述。".to_string();
    }
    let docs = enabled_docs(&root, cfg);
    // 文档指纹：任一文档增删或改动都会改变 key，避免返回过期结果
    let mut fingerprint = String::new();
    for meta in &docs {
        fingerprint.push_str(&format!("{}:{}:{};", meta.name, meta.size, meta.modified));
    }
    let key = format!(
        "{}|{}|{}|{}",
        root.display(),
        limit,
        normalize(query),
        fingerprint
    );
    if let Some(cached) = cache_get(&key) {
        return cached;
    }
    let value = search_docs(&root, &docs, query, limit);
    cache_put(&key, value.clone());
    value
}

/// 清理过期缓存并读取命中项
fn cache_get(key: &str) -> Option<String> {
    let cache = SEARCH_CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let mut guard = cache.lock().ok()?;
    let ttl = Duration::from_secs(CACHE_TTL_SECS);
    guard.retain(|entry| entry.at.elapsed() < ttl);
    guard
        .iter()
        .find(|entry| entry.key == key)
        .map(|entry| entry.value.clone())
}

/// 写入缓存；超过条数上限时淘汰最早写入的条目
fn cache_put(key: &str, value: String) {
    let cache = SEARCH_CACHE.get_or_init(|| Mutex::new(Vec::new()));
    let Ok(mut guard) = cache.lock() else {
        return;
    };
    let ttl = Duration::from_secs(CACHE_TTL_SECS);
    guard.retain(|entry| entry.at.elapsed() < ttl && entry.key != key);
    guard.push(CacheEntry {
        key: key.to_string(),
        at: Instant::now(),
        value,
    });
    if guard.len() > CACHE_MAX_ENTRIES {
        let drop_count = guard.len() - CACHE_MAX_ENTRIES;
        guard.drain(0..drop_count);
    }
}

/// 清空检索缓存：文档变动、重新扫描或开关切换后调用
pub fn invalidate_cache() {
    index::clear();
    if let Some(cache) = SEARCH_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            guard.clear();
        }
    }
}

/// 实际检索：覆盖率与最小命中数过滤 → 排序 → 片段去重 → 预算截断
fn search_docs(root: &Path, docs: &[DocMeta], query: &str, limit: usize) -> String {
    if docs.is_empty() {
        return format!(
            "知识库中没有可用文档：请把 .md/.txt/.pdf 资料放入 {}，并在设置页开启知识库。",
            root.display()
        );
    }
    let query_tokens: HashSet<_> = ngrams(&normalize(query))
        .iter()
        .map(|term| index::token(term))
        .collect();
    if query_tokens.len() < MIN_OVERLAP {
        return "检索内容过短：请提供 2 个以上有效字符的关键词。".to_string();
    }
    // (覆盖率, 命中数, 文档, 行号, 页码, 片段)
    let mut hits: Vec<(f64, usize, String, usize, Option<u32>, String)> = Vec::new();
    for meta in docs.iter().filter(|meta| meta.searchable()) {
        let Some(index) = index::get(root, meta) else {
            continue;
        };
        // PDF 命中需要标注页码；只在出现命中时才读一次抽取文本建映射。
        let mut pages: Option<Vec<(usize, u32)>> = None;
        for (line_no, block, block_tokens) in index.iter() {
            let score = query_tokens.intersection(block_tokens).count();
            if score < MIN_OVERLAP {
                continue;
            }
            let coverage = score as f64 / query_tokens.len() as f64;
            if coverage < MIN_COVERAGE {
                continue;
            }
            let page = if meta.is_pdf() {
                let map = pages
                    .get_or_insert_with(|| doc_text(root, meta).map(|t| page_map(&t)).unwrap_or_default());
                page_at(map, *line_no)
            } else {
                None
            };
            hits.push((
                coverage,
                score,
                meta.name.clone(),
                *line_no,
                page,
                block.clone(),
            ));
        }
    }
    hits.sort_by(|a, b| {
        b.0.partial_cmp(&a.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.1.cmp(&a.1))
            .then_with(|| a.2.cmp(&b.2))
    });

    let mut per_doc: HashSet<String> = HashSet::new();
    let mut kept: Vec<HashSet<String>> = Vec::new();
    let mut out = String::new();
    let mut used = 0usize;
    for (_, _, doc, line_no, page, snippet) in hits {
        // 每篇文档只保留最佳片段，避免同一文件占满结果
        if per_doc.contains(&doc) {
            continue;
        }
        // 片段去重：高相似片段不再重复下发
        let signature = ngrams(&normalize(&snippet));
        if kept
            .iter()
            .any(|other| jaccard(&signature, other) >= DEDUP_THRESHOLD)
        {
            continue;
        }
        let entry = match page {
            Some(page) => format!("\n[{doc}，第 {line_no} 行，第 {page} 页]\n{snippet}\n"),
            None => format!("\n[{doc}，第 {line_no} 行]\n{snippet}\n"),
        };
        if used + entry.chars().count() > MAX_RESULT_CHARS {
            break;
        }
        used += entry.chars().count();
        out.push_str(&entry);
        per_doc.insert(doc);
        kept.push(signature);
        if per_doc.len() >= limit {
            break;
        }
    }
    if out.trim().is_empty() {
        format!("未在知识库中检索到与「{query}」相关的内容。可换用更短的关键词，或用 read_kb 直接读取文档。")
    } else {
        format!("知识库检索结果（{query}）：\n{out}")
    }
}

/// 读取知识库文档原文，按行分段
pub fn read_doc(cfg: &Config, doc: &str, offset: usize, max_lines: usize) -> Result<String> {
    read_doc_in(&knowledge_root(), cfg, doc, offset, max_lines)
}

fn read_doc_in(
    root: &Path,
    cfg: &Config,
    doc: &str,
    offset: usize,
    max_lines: usize,
) -> Result<String> {
    let doc = doc.trim();
    let meta = enabled_docs(root, cfg)
        .into_iter()
        .find(|meta| meta.name == doc || meta.title == doc || stem_eq(&meta.name, doc))
        .with_context(|| format!("知识库中未找到文档：{doc}（可用 search_kb 查看来源）"))?;
    let text = doc_text(root, &meta)?;
    // 超过单篇上限时明确告知只提供前 2 MiB，避免把截断当成全文。
    let truncated_note = (meta.is_pdf() && text.len() >= MAX_PDF_TEXT_BYTES)
        .then_some("（抽取文本超过 2 MiB，本版只索引与返回前 2 MiB）\n");
    let pages = if meta.is_pdf() {
        page_map(&text)
    } else {
        Vec::new()
    };
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return Ok(format!("文档：{}\n（空文件）", meta.name));
    }
    let prefix = truncated_note.unwrap_or("");
    let max_lines = max_lines.clamp(1, 400);
    let start = offset.min(lines.len());
    if start >= lines.len() {
        return Ok(format!(
            "文档：{}（共 {} 行，已到末尾）\n{prefix}",
            meta.name,
            lines.len()
        ));
    }
    // 字符预算：即使行数未超限，累计字符达到上限也停止，避免一次拉入大段原文
    let mut body = String::new();
    let mut used = 0usize;
    let mut emitted = 0usize;
    for (index, line) in lines[start..].iter().enumerate() {
        if emitted >= max_lines {
            break;
        }
        let mut text = line.to_string();
        // "1234| " 前缀约 6 字符，再加换行，预留 8 字符
        let cost = text.chars().count() + 8;
        if used + cost > MAX_READ_CHARS {
            let remain = MAX_READ_CHARS.saturating_sub(used + 8);
            if remain < 16 {
                break;
            }
            text = truncate(&text, remain);
        }
        let rendered = format!("{:>4}| {}\n", start + index + 1, text);
        used += rendered.chars().count();
        body.push_str(&rendered);
        emitted += 1;
    }
    let next = start + emitted;
    let mut out = if pages.is_empty() {
        format!(
            "文档：{}（共 {} 行，返回第 {}-{} 行）\n",
            meta.name,
            lines.len(),
            start + 1,
            next
        )
    } else {
        let from = page_at(&pages, start + 1);
        let to = page_at(&pages, next.max(start + 1));
        let page_note = match (from, to) {
            (Some(from), Some(to)) if from == to => format!("，第 {from} 页"),
            (Some(from), Some(to)) => format!("，第 {from}-{to} 页"),
            _ => String::new(),
        };
        format!(
            "文档：{}（共 {} 行{page_note}，返回第 {}-{} 行；PDF 仅文本层）\n",
            meta.name,
            lines.len(),
            start + 1,
            next
        )
    };
    out.push_str(prefix);
    out.push_str(&body);
    if next < lines.len() {
        out.push_str(&format!(
            "…（还有 {} 行，可指定 offset_lines={} 继续读取）\n",
            lines.len() - next,
            next
        ));
    }
    Ok(out)
}

/// 注入系统提示词的知识库说明；关闭时返回空串
///
/// 只放固定说明，不列文档清单：说明文本保持字节稳定以命中前缀缓存，
/// 且不会随知识库文档数量增长而持续占用输入 token。
pub fn prompt_hint(cfg: &Config) -> String {
    hint_in(&knowledge_root(), cfg)
}

fn hint_in(root: &Path, cfg: &Config) -> String {
    if !cfg.kb_enabled {
        return String::new();
    }
    let mut out = String::from(
        "可用工具：search_kb、read_kb。\n\
         仅在：软件操作（QFLUX/FreeCAD/Gmsh）、CFD 参数术语、报错处置、内部作业规范、手册标准查询时调用。\n\
         常识、推理、代码、本地文件使用 read_file / list_files。\n\
         search_kb 获取相关片段，不足才调用 read_kb；检索无结果直接说明证据不足，禁止编造。",
    );
    if enabled_docs(root, cfg).is_empty() {
        out.push_str("\n当前知识库中没有可检索文档。");
    }
    out.chars().take(MAX_HINT_CHARS).collect()
}

/// 字符二元组，用于无分词依赖的相似度计算
fn ngrams(text: &str) -> HashSet<String> {
    let chars: Vec<char> = text.chars().collect();
    chars.windows(2).map(|pair| pair.iter().collect()).collect()
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn overlap(a: &HashSet<String>, b: &HashSet<String>) -> usize {
    a.intersection(b).count()
}

/// 二元组集合的 Jaccard 相似度，用于片段去重
fn jaccard(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = overlap(a, b) as f64;
    let union = a.union(b).count() as f64;
    if union == 0.0 {
        0.0
    } else {
        inter / union
    }
}

/// 按空行或标题切分文本块，返回（起始行号，块内容）
fn blocks(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut start = 0usize;
    let mut line_no = 0usize;
    let mut count = 0;
    for line in text.lines() {
        line_no += 1;
        let is_heading = line.trim_start().starts_with('#');
        let is_blank = line.trim().is_empty();
        if !current.is_empty() && (is_heading || (is_blank && count > 300)) {
            out.push((start, std::mem::take(&mut current)));
            count = 0;
        }
        if current.is_empty() {
            if is_blank {
                continue;
            }
            start = line_no;
        }
        count += line.chars().count() + 1;
        current.push_str(line);
        current.push('\n');
        if count >= 2000 {
            out.push((start, std::mem::take(&mut current)));
            count = 0;
        }
    }
    if !current.trim().is_empty() {
        out.push((start, current));
    }
    out
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.trim().to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push_str("…（片段已截断）");
    out
}

/// 允许用户用文件名（不含扩展名）读取
fn stem_eq(name: &str, doc: &str) -> bool {
    Path::new(name)
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|stem| stem == doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "qfa-kb-{}-{name}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default()
        ));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn last_unchecked_document_stays_disabled_after_reload() {
        let root = setup("selection");
        std::fs::write(root.join("a.md"), "abc").unwrap();
        let docs = list_docs_in(&root);
        let mut cfg = Config::default();
        assert!(doc_enabled(&cfg, "a.md"));
        toggle_doc(&mut cfg, &docs, "a.md".into(), false);
        let mut cfg: Config = serde_json::from_value(serde_json::to_value(cfg).unwrap()).unwrap();
        assert!(enabled_docs(&root, &cfg).is_empty());
        toggle_doc(&mut cfg, &docs, "a.md".into(), true);
        assert!(doc_enabled(&cfg, "a.md") && !doc_enabled(&cfg, "new.md"));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lists_supported_documents_only() {
        let root = setup("list");
        std::fs::write(root.join("a.md"), "# 边界条件\n入口速度 5 m/s\n").unwrap();
        std::fs::write(root.join("b.txt"), "网格质量检查\n").unwrap();
        std::fs::write(root.join("c.log"), "ignored\n").unwrap();
        let docs = list_docs_in(&root);
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].title, "边界条件");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn search_hits_relevant_document() {
        let root = setup("search");
        std::fs::write(
            root.join("solver.md"),
            "# 求解设置\n残差收敛阈值默认 1e-4，发散时先减小时间步长。\n",
        )
        .unwrap();
        std::fs::write(
            root.join("mesh.md"),
            "# 网格划分\n边界层首层高度影响 y+。\n",
        )
        .unwrap();
        let cfg = Config::default();
        let docs = enabled_docs(&root, &cfg);
        let result = search_docs(&root, &docs, "残差收敛阈值", 5);
        assert!(result.contains("solver.md"));
        assert!(!result.contains("mesh.md"));
        assert!(result.contains("第 2 行") || result.contains("第 1 行"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn prompt_hint_is_static_and_never_lists_documents() {
        let root = setup("hint");
        std::fs::write(root.join("secret-manual.md"), "# 手册\n内容\n").unwrap();
        std::fs::write(root.join("other-notes.txt"), "备注\n").unwrap();
        let mut cfg = Config::default();
        assert!(hint_in(&root, &cfg).is_empty(), "关闭时不得注入任何提示词");
        cfg.kb_enabled = true;
        let hint = hint_in(&root, &cfg);
        assert!(hint.contains("search_kb") && hint.contains("禁止编造"));
        assert!(!hint.contains("secret-manual.md") && !hint.contains("other-notes.txt"));
        assert!(
            hint.chars().count() <= MAX_HINT_CHARS,
            "固定说明必须受字符预算约束"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn read_doc_respects_line_and_character_budgets() {
        let root = setup("budget");
        let long_line = "边界条件 ".repeat(50);
        let mut text = String::new();
        for index in 1..=300 {
            text.push_str(&format!("第 {index} 行 {long_line}\n"));
        }
        std::fs::write(root.join("big.md"), text).unwrap();
        let cfg = Config::default();
        let result = read_doc_in(&root, &cfg, "big.md", 0, 100_000).unwrap();
        let returned = result.lines().filter(|line| line.contains('|')).count();
        assert!(returned <= 400, "单次返回行数需受 400 行上限约束");
        assert!(
            result.chars().count() <= MAX_READ_CHARS + 200,
            "单次返回字符数需受预算约束，实际 {}",
            result.chars().count()
        );
        assert!(
            result.contains("offset_lines="),
            "截断时应提示继续读取的偏移"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn search_cache_hits_and_can_be_invalidated() {
        let key = format!("cache-test-{}", crate::run_store::unique_id());
        cache_put(&key, "cached-value".into());
        assert_eq!(cache_get(&key).as_deref(), Some("cached-value"));
        invalidate_cache();
        assert!(cache_get(&key).is_none());
    }

    #[test]
    fn read_doc_rejects_unknown_path() {
        let root = setup("read");
        std::fs::write(root.join("manual.md"), "# 手册\n内容\n").unwrap();
        let cfg = Config::default();
        assert!(read_doc_in(&root, &cfg, "manual.md", 0, 10).is_ok());
        // 不允许通过相对路径越界读取
        assert!(read_doc_in(&root, &cfg, "../manual.md", 0, 10).is_err());
        std::fs::remove_dir_all(&root).unwrap();
    }
    #[test]
    fn pdf_documents_are_listed_indexed_searched_with_pages_and_readable() {
        let root = setup("pdf-search");
        std::fs::write(
            root.join("manual.pdf"),
            crate::pdf::tests::text_pdf(&[
                "PDF manual residual tolerance defaults to 1e-4",
                "second page boundary layer height notes",
            ]),
        )
        .unwrap();
        let docs = list_docs_in_with_status(&root);
        assert_eq!(docs.len(), 1);
        assert!(docs[0].is_pdf() && docs[0].searchable());
        assert!(!docs[0].pdf.as_ref().unwrap().indexed, "列表不做解析");
        let result = search_docs(&root, &docs, "residual tolerance", 5);
        assert!(result.contains("manual.pdf"), "{result}");
        assert!(result.contains("第 1 页"), "PDF 命中要标注页码：{result}");
        // 抽取缓存写知识库根目录 .qagent-pdf/
        assert!(root.join(".qagent-pdf").is_dir());
        assert!(std::fs::read_dir(root.join(".qagent-pdf"))
            .unwrap()
            .flatten()
            .any(|entry| entry.path().extension().is_some_and(|ext| ext == "txt")));
        // 再次列表：已缓存、标题来自抽取文本首行
        let docs = list_docs_in_with_status(&root);
        assert!(docs[0].pdf.as_ref().unwrap().indexed);
        assert!(docs[0].title.contains("PDF manual"), "{}", docs[0].title);
        let cfg = Config::default();
        let read = read_doc_in(&root, &cfg, "manual.pdf", 0, 40).unwrap();
        assert!(read.contains("PDF 仅文本层"), "{read}");
        assert!(read.contains("第 1-2 页"), "{read}");
        // 续读：读取后半部分仍有内容
        let tail = read_doc_in(&root, &cfg, "manual.pdf", 2, 40).unwrap();
        assert!(tail.contains("boundary layer"), "{tail}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_and_oversized_pdfs_are_visible_but_not_searchable() {
        let root = setup("pdf-fail");
        std::fs::write(root.join("plain.md"), "# 正常文档\n残差收敛阈值 1e-4\n").unwrap();
        std::fs::write(root.join("locked.pdf"), crate::pdf::tests::encrypted_pdf()).unwrap();
        std::fs::write(root.join("garbled.pdf"), crate::pdf::tests::font_missing_pdf()).unwrap();
        let huge = root.join("huge.pdf");
        let file = std::fs::File::create(&huge).unwrap();
        file.set_len(crate::pdf::MAX_FILE_BYTES + 1).unwrap();
        drop(file);
        // 预热（设置页行为）：对未缓存的 PDF 做一次有预算抽取。
        for name in ["locked.pdf", "garbled.pdf"] {
            let _ = crate::pdf::kb_extract(&root, &root.join(name));
        }
        let docs = list_docs_in_with_status(&root);
        assert_eq!(docs.len(), 4, "失败与超限 PDF 仍要出现在列表");
        let failed: Vec<_> = docs.iter().filter(|meta| meta.is_pdf()).collect();
        assert_eq!(failed.len(), 3);
        for meta in &failed {
            assert!(!meta.searchable(), "{} 不应参与检索", meta.name);
            assert!(
                meta.pdf.as_ref().unwrap().note.is_some(),
                "{} 必须有可见原因",
                meta.name
            );
        }
        let cfg = Config::default();
        let enabled = enabled_docs(&root, &cfg);
        let result = search_docs(&root, &enabled, "残差收敛阈值", 5);
        assert!(result.contains("plain.md"), "单篇 PDF 失败不影响其他文档：{result}");
        assert!(!result.contains("locked.pdf"));
        let error = read_doc_in(&root, &cfg, "locked.pdf", 0, 10).unwrap_err();
        assert!(error.to_string().contains("未索引"), "{error}");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 缓存有效期按源文件 SHA256：同尺寸、同修改时间的内容替换也必须失效。
    #[test]
    fn pdf_cache_invalidates_by_sha256_not_size_or_mtime() {
        let root = setup("pdf-sha");
        let path = root.join("same-size.pdf");
        let first = crate::pdf::tests::text_pdf(&["alpha unique body one"]);
        let second = crate::pdf::tests::text_pdf(&["bravo unique body two"]);
        assert_eq!(first.len(), second.len(), "样本必须同尺寸才能验证哈希失效");
        std::fs::write(&path, &first).unwrap();
        let stamp = std::fs::File::open(&path)
            .unwrap()
            .metadata()
            .unwrap()
            .modified()
            .unwrap();
        let _ = crate::pdf::kb_extract(&root, &path);
        let docs = list_docs_in_with_status(&root);
        assert!(docs[0].pdf.as_ref().unwrap().indexed, "首次抽取后应有缓存");
        // 写入同尺寸的新内容，并把修改时间恢复成原值。
        std::fs::write(&path, &second).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_times(std::fs::FileTimes::new().set_modified(stamp))
            .unwrap();
        drop(file);
        let docs = list_docs_in_with_status(&root);
        assert!(
            !docs[0].pdf.as_ref().unwrap().indexed,
            "内容变化后必须按 SHA256 判定缓存失效"
        );
        let cfg = Config::default();
        let enabled = enabled_docs(&root, &cfg);
        let result = search_docs(&root, &enabled, "bravo unique", 5);
        assert!(result.contains("same-size.pdf"), "{result}");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 抽取文本超过 2 MiB 时列表必须标明已截断，而不是笼统显示「可检索」。
    #[test]
    fn oversized_index_text_is_marked_truncated_in_settings_list() {
        let info = PdfInfo {
            status: crate::pdf::Status::Ok,
            note: None,
            indexed: true,
            truncated: true,
        };
        let label = pdf_status_text(&info);
        assert!(label.contains("已截断"), "{label}");
        let normal = PdfInfo {
            status: crate::pdf::Status::Ok,
            note: None,
            indexed: true,
            truncated: false,
        };
        assert!(!pdf_status_text(&normal).contains("已截断"));
    }

    #[test]
    fn pdf_reindexes_after_source_change_and_skips_symlinks() {
        let root = setup("pdf-reindex");
        let path = root.join("case.pdf");
        std::fs::write(&path, crate::pdf::tests::text_pdf(&["alphaunique geometry note"])).unwrap();
        let cfg = Config::default();
        let first = search_docs(&root, &enabled_docs(&root, &cfg), "alphaunique geometry", 5);
        assert!(first.contains("case.pdf"), "{first}");
        // 内容未变时重复检索必须命中缓存，不重写抽取文件。
        let cache_dir = root.join(".qagent-pdf");
        let mut cached: Vec<(PathBuf, std::time::SystemTime)> = std::fs::read_dir(&cache_dir)
            .unwrap()
            .flatten()
            .map(|entry| {
                let path = entry.path();
                let time = path.metadata().unwrap().modified().unwrap();
                (path, time)
            })
            .collect();
        cached.sort();
        assert!(!cached.is_empty());
        let again = search_docs(&root, &enabled_docs(&root, &cfg), "alphaunique geometry", 5);
        assert!(again.contains("case.pdf"), "{again}");
        let mut after: Vec<(PathBuf, std::time::SystemTime)> = std::fs::read_dir(&cache_dir)
            .unwrap()
            .flatten()
            .map(|entry| {
                let path = entry.path();
                let time = path.metadata().unwrap().modified().unwrap();
                (path, time)
            })
            .collect();
        after.sort();
        assert_eq!(cached, after, "同一内容重复检索不得重新抽取或重写缓存");
        std::fs::write(&path, crate::pdf::tests::text_pdf(&["betadifferent mesh note"])).unwrap();
        let docs = list_docs_in(&root);
        let second = search_docs(&root, &docs, "betadifferent", 5);
        assert!(second.contains("case.pdf"), "源变化后应重新抽取并命中：{second}");
        let stale = search_docs(&root, &docs, "alphaunique", 5);
        assert!(!stale.contains("case.pdf"), "旧内容不应继续命中：{stale}");
        // 符号链接不参与索引（平台不支持时跳过）。
        #[cfg(unix)]
        {
            let link = root.join("linked.pdf");
            if std::os::unix::fs::symlink(&path, &link).is_ok() {
                let names: Vec<String> = list_docs_in(&root)
                    .into_iter()
                    .map(|meta| meta.name)
                    .collect();
                assert!(!names.iter().any(|name| name == "linked.pdf"), "{names:?}");
                std::fs::remove_file(link).unwrap();
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn pdf_index_text_is_capped_at_two_mib() {
        let mut text = "边界层参数说明\n".repeat(400_000);
        assert!(text.len() > MAX_PDF_TEXT_BYTES);
        cap_pdf_text(&mut text);
        assert!(text.len() <= MAX_PDF_TEXT_BYTES + 128);
        assert!(text.ends_with("已截断用于索引）\n"));
        assert!(text.is_char_boundary(text.len()));
        let mut small = "短文本".to_string();
        cap_pdf_text(&mut small);
        assert_eq!(small, "短文本");
    }
}
