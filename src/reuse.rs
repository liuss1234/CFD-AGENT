//! 案例复用判定：打开历史案例时，对比输入、工具版本与产物指纹，
//! 给出「可复用 / 需要重验 / 必须重算」结论。
//!
//! 只把哈希与结论写入 `00_agent/case_state.json` 的 `reuse` 段，
//! 不写绝对路径、凭据或提示词全文；判定结果同时注入提示词与 get_state。

use crate::config::Config;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

/// 判定级别
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// 输入、工具、产物均未变化，可直接沿用既有产物
    Reusable,
    /// 输入未变但工具版本/产物指纹变化，需先做校验再沿用
    Reverify,
    /// 输入已变化，下游产物失效，必须重算
    Recompute,
}

impl Level {
    pub fn label(self) -> &'static str {
        match self {
            Level::Reusable => "可复用",
            Level::Reverify => "需要重验",
            Level::Recompute => "必须重算",
        }
    }
}

/// 判定结果：级别、给用户/模型的说明、以及应失效的环节（几何/网格/求解/后处理）
pub struct Decision {
    pub level: Level,
    pub text: String,
    pub invalidate: [bool; 4],
}

impl Decision {
    pub fn any_invalidated(&self) -> bool {
        self.invalidate.iter().any(|v| *v)
    }
}

/// 几何输入扩展名（脚本与交换格式）
const GEOMETRY_EXTS: &[&str] = &[
    ".py", ".fcmacro", ".fcstd", ".step", ".stp", ".iges", ".igs", ".brep", ".stl",
];
/// 网格输入扩展名
const MESH_EXTS: &[&str] = &[".geo", ".msh"];
/// 工程输入扩展名
const PROJECT_EXTS: &[&str] = &[".qfx", ".case", ".memory"];

fn short_hash(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    let hex = format!("{:x}", hasher.finalize());
    hex.chars().take(16).collect()
}

/// 产物指纹的内容哈希上限：超过此大小的文件（网格/求解大文件）改用「大小+修改时间」，
/// 避免每轮结束都完整读取数百 MB 产物而拖慢对话。
const ARTIFACT_HASH_LIMIT: u64 = 4 * 1024 * 1024;

fn meta_fingerprint(meta: &std::fs::Metadata) -> String {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("m:{}:{mtime}", meta.len())
}

/// 递归收集匹配扩展名的文件，返回（相对路径, 指纹），按路径排序保证稳定。
/// `hash_limit` 以内的文件按内容哈希，超过者只记录元数据。
fn collect(
    dir: &Path,
    base: &Path,
    exts: &[&str],
    depth: usize,
    hash_limit: u64,
    out: &mut Vec<(String, String)>,
) {
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries = entries.flatten().collect::<Vec<_>>();
    entries.sort_by_key(|entry| entry.path());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            collect(&path, base, exts, depth - 1, hash_limit, out);
            continue;
        }
        let Ok(rel) = path.strip_prefix(base) else {
            continue;
        };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let lower = rel.to_ascii_lowercase();
        if !exts.iter().any(|ext| lower.ends_with(ext)) {
            continue;
        }
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        let fingerprint = if meta.len() > hash_limit {
            meta_fingerprint(&meta)
        } else {
            match crate::validation::sha256(&path) {
                Ok(digest) => digest,
                Err(_) => continue,
            }
        };
        out.push((rel, fingerprint));
    }
}

/// 目录指纹：匹配文件按「相对路径 + 指纹」聚合；空目录返回固定标记。
fn dir_digest(root: &Path, sub: &str, exts: &[&str], depth: usize, hash_limit: u64) -> String {
    let dir = root.join(sub);
    let mut items = Vec::new();
    collect(&dir, &dir, exts, depth, hash_limit, &mut items);
    if items.is_empty() {
        return "empty".into();
    }
    items.sort();
    let mut hasher = Sha256::new();
    for (name, digest) in items {
        hasher.update(name.as_bytes());
        hasher.update(b"\0");
        hasher.update(digest.as_bytes());
        hasher.update(b"\n");
    }
    format!("{:x}", hasher.finalize())
        .chars()
        .take(16)
        .collect()
}

/// 工具版本指纹：路径、参数模板与可执行文件元数据（大小/修改时间）。
/// 只保存聚合哈希，避免把本机绝对路径写入案例目录。
fn tool_fingerprint(cfg: &Config) -> String {
    let mut parts = vec![
        cfg.geometry.exe.clone(),
        cfg.geometry.args_template.clone(),
        cfg.geometry.check_exe.clone(),
        cfg.mesh.exe.clone(),
        cfg.mesh.args_template.clone(),
        cfg.mesh.check_exe.clone(),
        cfg.qflux.root.clone(),
        cfg.qflux.ui_to_core.clone(),
        cfg.qflux.partition.clone(),
        cfg.qflux.qcore.clone(),
        cfg.qflux.recombine.clone(),
        cfg.qflux.mpi.clone(),
        cfg.qflux.extra_solve_args.clone(),
        cfg.qflux.check_exe.clone(),
        cfg.qflux.check_args_template.clone(),
    ];
    for path in [
        &cfg.geometry.exe,
        &cfg.mesh.exe,
        &cfg.qflux.qcore,
        &cfg.qflux.check_exe,
        &cfg.qflux.ui_to_core,
    ] {
        if let Ok(meta) = std::fs::metadata(path) {
            let mtime = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            parts.push(format!("{path}:{}:{mtime}", meta.len()));
        }
    }
    short_hash(&parts.join("\n"))
}

/// 当前案例的输入/工具/产物指纹。
/// 输入与产物共用同一阈值：超大的 .qfx/.case/.memory 只比对大小与 mtime，
/// 否则每轮对话结束都要重读数百 MB～GB 级工程文件并整段卡住 Agent 线程。
pub fn snapshot(cfg: &Config, root: &Path) -> Value {
    let limit = ARTIFACT_HASH_LIMIT;
    json!({
        "inputs": {
            "geometry": dir_digest(root, "01_geometry", GEOMETRY_EXTS, 2, limit),
            "mesh": dir_digest(root, "02_mesh", MESH_EXTS, 2, limit),
            // depth 6 覆盖 03_project/qflux_runs/<id>/ui_case/core/{case,data}；
            // depth 4 会在 core 层截断，最关键的求解产物完全不进指纹。
            "project": dir_digest(root, "03_project", PROJECT_EXTS, 6, limit),
        },
        "tools": tool_fingerprint(cfg),
        "artifacts": {
            "geometry": dir_digest(root, "01_geometry", &[""], 2, limit),
            "mesh": dir_digest(root, "02_mesh", &[""], 2, limit),
            "solve": dir_digest(root, "03_project", &[""], 6, limit),
            "post": dir_digest(root, "04_results", &[""], 4, limit),
        },
    })
}

/// 把本轮指纹合并进 case_state.json 的 `reuse` 段（不改动其它字段）。
pub fn save(root: &Path, snapshot: &Value) {
    let path = root
        .join(crate::store::DIR_AGENT)
        .join(crate::store::STATE_FILE);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let Ok(mut state) = serde_json::from_str::<Value>(&text) else {
        return;
    };
    state["reuse"] = snapshot.clone();
    if let Ok(text) = serde_json::to_string_pretty(&state) {
        let _ = std::fs::write(path, text);
    }
}

/// 对比当前指纹与上次记录，生成复用决策。
/// `done` 为恢复后的四环节完成标志（几何/网格/求解/后处理）。
pub fn decide(cfg: &Config, root: &Path, done: [bool; 4]) -> Decision {
    let path = root
        .join(crate::store::DIR_AGENT)
        .join(crate::store::STATE_FILE);
    let state = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    let Some(old) = state.as_ref().and_then(|state| state.get("reuse")) else {
        return Decision {
            level: Level::Reverify,
            text: "案例没有历史输入/工具/产物指纹：现有完成标志只作参考，须先按对应校验工具复核产物，再决定是否沿用。".into(),
            invalidate: [false; 4],
        };
    };
    let now = snapshot(cfg, root);
    let changed = |group: &str| {
        old["inputs"][group].as_str() != now["inputs"][group].as_str()
    };
    let mut invalidate = [false; 4];
    let mut reasons = Vec::new();
    if changed("geometry") {
        invalidate = [true; 4];
        reasons.push("几何输入已变化");
    }
    if changed("mesh") {
        invalidate[1] = true;
        invalidate[2] = true;
        invalidate[3] = true;
        reasons.push("网格输入已变化");
    }
    if changed("project") {
        invalidate[2] = true;
        invalidate[3] = true;
        reasons.push("工程/求解设置已变化");
    }
    let fp = |group: &str| {
        now["inputs"][group]
            .as_str()
            .map(|v| v.chars().take(8).collect::<String>())
            .unwrap_or_default()
    };
    if invalidate.iter().any(|v| *v) {
        return Decision {
            level: Level::Recompute,
            text: format!(
                "必须重算：{}；已失效环节={}。输入指纹 几何={} 网格={} 工程={}。请从失效环节重新执行，不沿用旧产物。",
                reasons.join("、"),
                invalidated_names(&invalidate),
                fp("geometry"),
                fp("mesh"),
                fp("project"),
            ),
            invalidate,
        };
    }
    if old["tools"].as_str() != now["tools"].as_str() {
        return Decision {
            level: Level::Reverify,
            text: "需要重验：输入未变，但工具路径/版本或参数模板已变化；沿用产物前先运行对应校验（求解用 qflux_verify），未通过则重算。".into(),
            invalidate: [false; 4],
        };
    }
    for (idx, name) in ["geometry", "mesh", "solve", "post"].iter().enumerate() {
        if done[idx] && old["artifacts"][name].as_str() != now["artifacts"][name].as_str() {
            return Decision {
                level: Level::Reverify,
                text: format!(
                    "需要重验：{name} 环节的产物指纹与记录不一致（可能被外部修改或清理）；先复核产物完整性，再决定是否沿用。"
                ),
                invalidate: [false; 4],
            };
        }
    }
    if !done.iter().any(|v| *v) {
        return Decision {
            level: Level::Reusable,
            text: "可复用：输入与工具未变化，但尚无已完成产物；可从上次进度继续。".into(),
            invalidate: [false; 4],
        };
    }
    Decision {
        level: Level::Reusable,
        text: "可复用：输入、工具版本与已完成产物指纹均一致，可直接从上次进度继续；需要时再抽样校验。".into(),
        invalidate: [false; 4],
    }
}

fn invalidated_names(invalidate: &[bool; 4]) -> String {
    let names = ["几何", "网格", "求解", "后处理"];
    let list = names
        .iter()
        .enumerate()
        .filter(|(idx, _)| invalidate[*idx])
        .map(|(_, name)| *name)
        .collect::<Vec<_>>();
    if list.is_empty() {
        "无".into()
    } else {
        list.join("/")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(tag: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("qfa-reuse-{}-{}", std::process::id(), tag));
        let _ = std::fs::remove_dir_all(&root);
        for sub in ["00_agent", "01_geometry", "02_mesh", "03_project", "04_results"] {
            std::fs::create_dir_all(root.join(sub)).unwrap();
        }
        std::fs::write(root.join("01_geometry/geo.py"), b"box").unwrap();
        std::fs::write(root.join("02_mesh/mesh.geo"), b"mesh").unwrap();
        std::fs::write(root.join("03_project/case.qfx"), b"qfx").unwrap();
        std::fs::write(
            root.join("00_agent/case_state.json"),
            json!({"done":{"geometry":true,"mesh":true,"solve":false,"post":false}}).to_string(),
        )
        .unwrap();
        root
    }

    /// 输入未变时判定可复用；几何脚本变化后判定必须重算并使下游失效。
    #[test]
    fn reuse_decision_tracks_input_changes() {
        let root = fixture("input");
        let cfg = Config::default();
        let snap = snapshot(&cfg, &root);
        save(&root, &snap);
        let ok = decide(&cfg, &root, [true, true, false, false]);
        assert_eq!(ok.level, Level::Reusable, "{}", ok.text);
        assert!(!ok.any_invalidated());

        std::fs::write(root.join("01_geometry/geo.py"), b"box-v2").unwrap();
        let redo = decide(&cfg, &root, [true, true, false, false]);
        assert_eq!(redo.level, Level::Recompute, "{}", redo.text);
        assert_eq!(redo.invalidate, [true, true, true, true]);
        assert!(redo.text.contains("几何输入已变化"), "{}", redo.text);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 无指纹记录时不得直接宣称可复用，应降级为需要重验。
    #[test]
    fn missing_snapshot_requires_reverify() {
        let root = fixture("legacy");
        let cfg = Config::default();
        let decision = decide(&cfg, &root, [true, true, false, false]);
        assert_eq!(decision.level, Level::Reverify, "{}", decision.text);
        assert!(!decision.any_invalidated());
        let _ = std::fs::remove_dir_all(&root);
    }
}
