//! 文档按路径、长度、纳秒修改时间增量分块。正文和词组仅在进程内缓存。
use super::*;
use std::collections::HashMap;
use std::sync::Arc;

type Blocks = Vec<(usize, String, HashSet<u64>)>;

// 持久层只存块范围和词项散列，不保存原文、标题和文件路径。
type Rows = Vec<(usize, usize, Vec<u64>)>;
pub(super) fn token(term: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    term.hash(&mut hash);
    hash.finish()
}

fn indexed(root: &Path, meta: &DocMeta, text: &str) -> Blocks {
    use sha2::{Digest, Sha256};
    let cache = root
        .join(".qagent-index")
        .join(format!("{:x}.json", Sha256::digest(meta.name.as_bytes())));
    let key = format!(
        "1-{}-{:x}",
        token("QFlux索引"),
        Sha256::digest(text.as_bytes())
    );
    const MAX_BYTES: u64 = 8 * 1024 * 1024;
    if let Some(dir) = cache.parent() {
        if dir.exists() && !crate::case_history::plain_directory(dir) {
            return build(text, None);
        }
    }
    if cache.metadata().is_ok_and(|m| m.len() <= MAX_BYTES) {
        if let Ok(bytes) = std::fs::read(&cache) {
            if let Ok((saved, rows)) = serde_json::from_slice::<(String, Rows)>(&bytes) {
                if saved == key {
                    let lines: Vec<_> = text.lines().collect();
                    let mut result = Vec::new();
                    let mut end = 0;
                    for (line, n, terms) in rows {
                        if line <= end || n == 0 {
                            return build(text, None);
                        }
                        end = line.saturating_add(n - 1);
                        let Some(range) = line
                            .checked_sub(1)
                            .and_then(|i| lines.get(i..i.checked_add(n)?))
                        else {
                            return build(text, None);
                        };
                        result.push((
                            line,
                            truncate(&range.join("\n"), MAX_SNIPPET_CHARS),
                            terms.into_iter().collect(),
                        ));
                    }
                    return result;
                }
            }
        }
    }
    build(text, Some((cache, key, MAX_BYTES)))
}

fn build(text: &str, persist: Option<(PathBuf, String, u64)>) -> Blocks {
    let mut rows = Rows::new();
    let chunks = blocks(text)
        .into_iter()
        .map(|(line, body)| {
            let tokens: HashSet<_> = ngrams(&normalize(&body)).iter().map(|t| token(t)).collect();
            rows.push((line, body.lines().count(), tokens.iter().copied().collect()));
            (line, truncate(&body, MAX_SNIPPET_CHARS), tokens)
        })
        .collect();
    if let Some((path, key, limit)) = persist {
        if let Ok(bytes) = serde_json::to_vec(&(key, rows)) {
            if bytes.len() as u64 <= limit {
                // 只读知识目录仍可在内存中正常检索。
                let _ = crate::atomic_file::atomic_write(&path, &bytes);
            }
        }
    }
    chunks
}
#[derive(Default)]
struct Entry {
    size: u64,
    modified: u128,
    title: Option<String>,
    blocks: Option<Arc<Blocks>>,
    cost: usize,
}
static INDEX: OnceLock<Mutex<HashMap<PathBuf, Entry>>> = OnceLock::new();
fn index() -> std::sync::MutexGuard<'static, HashMap<PathBuf, Entry>> {
    INDEX
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}
pub(super) fn clear() {
    index().clear();
}
pub(super) fn title(path: &Path, size: u64, modified: u128) -> Option<String> {
    if let Some(e) = index()
        .get(path)
        .filter(|e| e.size == size && e.modified == modified && modified != 0)
    {
        return e.title.clone();
    }
    let title = title_of(path);
    let mut cache = index();
    if cache.len() >= 4096 {
        cache.clear();
    }
    cache.insert(
        path.to_owned(),
        Entry {
            size,
            modified,
            title: title.clone(),
            ..Default::default()
        },
    );
    title
}

pub(super) fn get(root: &Path, meta: &DocMeta) -> Option<Arc<Blocks>> {
    let matches = |entry: &Entry| entry.size == meta.size && entry.modified == meta.modified;
    if let Some(hit) = index()
        .get(&meta.path)
        .filter(|e| matches(e))
        .and_then(|e| e.blocks.clone())
    {
        return Some(hit);
    }
    let text = std::fs::read_to_string(&meta.path).ok()?;
    let chunks = Arc::new(indexed(root, meta, &text));
    let cost = chunks
        .iter()
        .map(|(_, snippet, tokens)| tokens.capacity() * 16 + snippet.len() + 128)
        .sum::<usize>();
    const LIMIT: usize = 32 * 1024 * 1024;
    let mut cache = index();
    if cost <= LIMIT {
        let mut total = cache.values().map(|e| e.cost).sum::<usize>();
        for entry in cache.values_mut() {
            if total + cost <= LIMIT {
                break;
            }
            total -= entry.cost;
            entry.blocks = None;
            entry.cost = 0;
        }
        if let Some(e) = cache.get_mut(&meta.path).filter(|e| matches(e)) {
            e.blocks = Some(chunks.clone());
            e.cost = cost;
        }
    }
    Some(chunks)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn persisted_index_roundtrips_and_rebuilds_on_changed_content() {
        let root = std::env::temp_dir().join(crate::run_store::unique_id());
        std::fs::create_dir(&root).unwrap();
        let body = "# 标题\n网格划分\n\n# 复核\n残差检查\n";
        std::fs::write(root.join("a.md"), body).unwrap();
        let meta = list_docs_in(&root).remove(0);
        let found = indexed(&root, &meta, body);
        let path = std::fs::read_dir(root.join(".qagent-index"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("网格划分"));
        assert_eq!(found, indexed(&root, &meta, body));
        assert_ne!(found, indexed(&root, &meta, "# 更改\n"));
        std::fs::write(path, "broken").unwrap();
        assert_eq!(found, indexed(&root, &meta, body));
        std::fs::remove_dir_all(root).unwrap();
    }
}
