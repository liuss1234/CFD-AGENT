//! 案例会话与状态落盘
//!
//! 每个案例目录下新增 `00_agent/`（不污染四个交付目录）：
//! - `session.jsonl`：逐条追加的对话与工具时间线，一行一个 JSON 对象
//! - `case_state.json`：规则提取的工作流状态（不调用模型）
//! - `summary.md`：按环节完成 / 每轮结束写的进展摘要
//!
//! 历史内容直接扫描案例目录；工作目录索引仅记录归档与删除未完成状态。

use crate::workflow::{Stage, StepStatus, Workflow};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

/// 案例内的智能体记录目录
pub const DIR_AGENT: &str = "00_agent";
/// 会话文件名
pub const SESSION_FILE: &str = "session.jsonl";
/// 状态文件名
pub const STATE_FILE: &str = "case_state.json";
/// 摘要文件名
pub const SUMMARY_FILE: &str = "summary.md";
/// 新建案例目录的时间前缀格式（如 20261116-1530_）
pub const STAMP_FMT: &str = "%Y%m%d-%H%M";

/// 当前时间前缀，例如 `20261116-1530`
pub fn stamp() -> String {
    chrono::Local::now().format(STAMP_FMT).to_string()
}

/// 当前可读时间，例如 `2026-11-16 15:30:12`
pub fn now_text() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// 判断名字是否已带时间前缀（8 位日期 + `-` + 4 位时分 + `_`）
pub fn is_stamped(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() < 15 {
        return false;
    }
    let digits = bytes[0..8].iter().all(|b| b.is_ascii_digit())
        && bytes[8] == b'-'
        && bytes[9..13].iter().all(|b| b.is_ascii_digit())
        && bytes[13] == b'_';
    digits
}

/// 从目录名解析时间前缀（`20261116-1530_x` → `2026-11-16 15:30`）
pub fn stamp_of(name: &str) -> Option<String> {
    if !is_stamped(name) {
        return None;
    }
    chrono::NaiveDateTime::parse_from_str(&name[0..13], "%Y%m%d-%H%M")
        .ok()
        .map(|d| d.format("%Y-%m-%d %H:%M").to_string())
}

/// 去掉时间前缀，得到案例显示名
pub fn display_name(name: &str) -> String {
    if is_stamped(name) {
        name[14..].to_string()
    } else {
        name.to_string()
    }
}

/// 准备新案例目录
///
/// - 名字已带前缀：直接使用；
/// - 工作目录下已有同名案例（旧的无前缀目录，或带前缀的同名目录）：复用最近修改的那个；
/// - 否则新建 `工作目录/YYYYMMDD-HHMM_案例名`。
///
/// 返回 `(目录, 是否新建)`。
pub fn prepare_case(base: &Path, name: &str) -> (PathBuf, bool) {
    let name = name.trim();
    if is_stamped(name) {
        let dir = base.join(name);
        let created = !dir.exists();
        return (dir, created);
    }

    // 复用已有案例：优先完全同名（旧目录），其次带前缀同名目录中最新的一个
    let mut reuse: Option<(PathBuf, std::time::SystemTime)> = None;
    if let Ok(entries) = std::fs::read_dir(base) {
        for e in entries.flatten() {
            let path = e.path();
            if !path.is_dir() {
                continue;
            }
            let Some(dir_name) = path.file_name().map(|s| s.to_string_lossy().to_string()) else {
                continue;
            };
            let matched =
                dir_name == name || (is_stamped(&dir_name) && display_name(&dir_name) == name);
            if !matched {
                continue;
            }
            let modified = e
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            match &reuse {
                Some((_, t)) if *t >= modified => {}
                _ => reuse = Some((path, modified)),
            }
        }
    }
    if let Some((dir, _)) = reuse {
        return (dir, false);
    }

    (base.join(format!("{}_{name}", stamp())), true)
}

/// 创建案例的智能体记录目录
pub fn ensure_agent_dir(root: &Path) -> std::io::Result<PathBuf> {
    let dir = root.join(DIR_AGENT);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// 追加一条会话记录
pub fn append_session(root: &Path, entry: &Value) {
    let dir = match ensure_agent_dir(root) {
        Ok(d) => d,
        Err(_) => return,
    };
    let path = dir.join(SESSION_FILE);
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    else {
        return;
    };
    let line = serde_json::to_string(entry).unwrap_or_default();
    let _ = writeln!(file, "{line}");
}

/// 读取会话记录
pub fn load_session(path: &Path) -> Vec<SessionMsg> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let v: Value = serde_json::from_str(line).ok()?;
            Some(SessionMsg {
                ts: v.get("ts").and_then(|x| x.as_str()).unwrap_or("").into(),
                role: v.get("role").and_then(|x| x.as_str()).unwrap_or("").into(),
                text: v.get("text").and_then(|x| x.as_str()).unwrap_or("").into(),
                name: v.get("name").and_then(|x| x.as_str()).unwrap_or("").into(),
                ok: v.get("ok").and_then(|x| x.as_bool()).unwrap_or(true),
                summary: v
                    .get("summary")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .into(),
            })
        })
        .collect()
}

/// 会话中的一条记录
#[derive(Clone)]
pub struct SessionMsg {
    pub ts: String,
    pub role: String,
    pub text: String,
    pub name: String,
    pub ok: bool,
    pub summary: String,
}

/// 历史案例（工作目录下带 `00_agent` 的案例）
#[derive(Clone, Serialize, Deserialize)]
pub struct HistoryItem {
    pub dir: PathBuf,
    pub name: String,
    pub stamp: String,
    pub stage: String,
    pub updated: String,
    pub first_user: String,
    pub turns: usize,
}

/// 扫描工作目录，按更新时间倒序列出所有可回看的案例
pub fn scan_cases(workspace: &str) -> Vec<HistoryItem> {
    scan_cases_with_archived(workspace, false)
}

/// 已归档案例单独列出；默认扫描和启动恢复始终排除已归档条目。
pub fn scan_cases_with_archived(workspace: &str, archived: bool) -> Vec<HistoryItem> {
    let base = Path::new(workspace.trim());
    let mut items: Vec<HistoryItem> = Vec::new();
    let Ok(entries) = std::fs::read_dir(base) else {
        return items;
    };
    let Ok(catalog) = crate::case_history::load(base) else {
        return items;
    };
    for e in entries.flatten() {
        let dir = e.path();
        if !crate::case_history::plain_directory(&dir) || catalog.is_archived(&dir) != archived {
            continue;
        }
        if let Some(item) = catalog.pending_item(&dir) {
            items.push(item);
            continue;
        }
        if !crate::case_history::plain_directory(&dir.join(DIR_AGENT)) {
            continue;
        }
        let state = read_state(&dir).unwrap_or_default();
        let name = dir
            .file_name()
            .map(|s| display_name(&s.to_string_lossy()))
            .unwrap_or_default();
        let stamp = stamp_of(
            &dir.file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
        )
        .or_else(|| {
            state
                .get("created_at")
                .and_then(|v| v.as_str())
                .map(|s| s.chars().take(16).collect())
        })
        .unwrap_or_default();
        let stage = state
            .get("stage_label")
            .and_then(|v| v.as_str())
            .unwrap_or("待开始")
            .to_string();
        let updated = state
            .get("updated_at")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                e.metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .map(|t| {
                        let d: chrono::DateTime<chrono::Local> = t.into();
                        d.format("%Y-%m-%d %H:%M:%S").to_string()
                    })
                    .unwrap_or_default()
            });
        let msgs = load_session(&dir.join(DIR_AGENT).join(SESSION_FILE));
        let first_user = msgs
            .iter()
            .find(|m| m.role == "user")
            .map(|m| {
                m.text
                    .lines()
                    .next()
                    .unwrap_or("")
                    .chars()
                    .take(60)
                    .collect()
            })
            .unwrap_or_default();
        let turns = msgs.iter().filter(|m| m.role == "user").count();
        items.push(HistoryItem {
            dir,
            name,
            stamp,
            stage,
            updated,
            first_user,
            turns,
        });
    }
    items.sort_by(|a, b| b.updated.cmp(&a.updated));
    items
}

/// 读取 case_state.json
fn read_state(root: &Path) -> Option<Value> {
    [STATE_FILE, "case_state.json.bak"].iter().find_map(|name| {
        let bytes = std::fs::read(root.join(DIR_AGENT).join(name)).ok()?;
        serde_json::from_slice::<Value>(&bytes).ok().filter(|v| v.is_object())
    })
}

/// 把 case_state.json 恢复进工作流（继续历史对话时使用）
pub fn load_state_into(wf: &mut Workflow, root: &Path) {
    let Some(state) = read_state(root) else {
        return;
    };
    if let Some(s) = state.get("stage").and_then(|v| v.as_str()) {
        if let Ok(stage) = serde_json::from_value::<Stage>(Value::String(s.to_string())) {
            wf.stage = stage;
        }
    }
    // 失败阶段与错误摘要：旧版 state 没有这两个键，按空值兼容。
    wf.failed_stage = state
        .get("failed_stage")
        .and_then(|v| serde_json::from_value::<Stage>(v.clone()).ok());
    wf.last_error = state
        .get("last_error")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    if let Some(done) = state.get("done") {
        let get = |k: &str| done.get(k).and_then(|v| v.as_bool()).unwrap_or(false);
        // 旧版四段之外的状态（preprocess / partition）读取时忽略，只恢复四环节里程碑
        wf.geometry_done = get("geometry");
        wf.mesh_done = get("mesh");
        wf.solve_done = get("solve");
        wf.post_done = get("post");
    }
    if let Some(steps) = state.get("steps").and_then(|v| v.as_array()) {
        wf.steps = steps
            .iter()
            .map(|s| crate::workflow::StepRecord {
                title: s.get("title").and_then(|v| v.as_str()).unwrap_or("").into(),
                status: match s.get("status").and_then(|v| v.as_str()).unwrap_or("ok") {
                    "running" => StepStatus::Running,
                    "err" => StepStatus::Err,
                    _ => StepStatus::Ok,
                },
                note: s.get("note").and_then(|v| v.as_str()).unwrap_or("").into(),
            })
            .collect();
    }
    if let Ok(stages) = serde_json::from_value(state["reuse"]["stages"].clone()) {
        wf.acceptance = stages;
    }
    if matches!(wf.acceptance[3], crate::reuse::Acceptance::Pending) {
        crate::progress::repair_saved(wf, root);
    }
}

/// 写入 case_state.json（规则提取，不调用模型）
///
/// `last_user` / `last_assistant` 传 `None` 时保留文件中的旧值。
pub fn write_state(
    root: &Path,
    wf: &Workflow,
    last_user: Option<&str>,
    last_assistant: Option<&str>,
) -> std::io::Result<()> {
    if !root.is_dir() {
        return Ok(());
    }
    ensure_agent_dir(root)?;
    let old = read_state(root).unwrap_or(Value::Null);
    let created_at = old
        .get("created_at")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| {
            stamp_of(
                &root
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default(),
            )
            .unwrap_or_else(now_text)
        });
    let keep = |key: &str| {
        old.get(key)
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_default()
    };
    let last_user = last_user
        .map(|s| s.to_string())
        .unwrap_or_else(|| keep("last_user"));
    let last_assistant = last_assistant
        .map(|s| s.to_string())
        .unwrap_or_else(|| keep("last_assistant"));
    let stage_str = serde_json::to_value(wf.stage)
        .ok()
        .and_then(|v| v.as_str().map(|s| s.to_string()))
        .unwrap_or_else(|| "idle".into());

    let state = json!({
        "case_dir": root.display().to_string(),
        "name": root.file_name().map(|s| display_name(&s.to_string_lossy())).unwrap_or_default(),
        "created_at": created_at,
        "updated_at": now_text(),
        "stage": stage_str,
        "stage_label": wf.stage.label(),
        // 失败证据：失败发生的有效阶段 + 一行错误摘要；无失败时写 null。
        "failed_stage": wf.failed_stage.and_then(|stage| serde_json::to_value(stage).ok()),
        "last_error": wf.last_error.as_deref(),
        "done": {
            "geometry": wf.geometry_done,
            "mesh": wf.mesh_done,
            "solve": wf.solve_done,
            "post": wf.post_done,
        },
        "steps": wf.steps.iter().map(|s| json!({
            "title": s.title,
            "status": match s.status {
                StepStatus::Running => "running",
                StepStatus::Ok => "ok",
                StepStatus::Err => "err",
            },
            "note": s.note,
        })).collect::<Vec<_>>(),
        "files": inventory(root),
        "reuse": {"version": 2, "stages": wf.acceptance},
        "last_user": last_user,
        "last_assistant": last_assistant,
    });
    let text = serde_json::to_string_pretty(&state)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e))?;
    let dir = root.join(DIR_AGENT);
    if old.is_object() {
        crate::atomic_file::atomic_write(&dir.join("case_state.json.bak"), &serde_json::to_vec(&old)?)
            .map_err(std::io::Error::other)?;
    }
    crate::atomic_file::atomic_write(&dir.join(STATE_FILE), text.as_bytes())
        .map_err(std::io::Error::other)
}

/// 四个交付目录的产物清单（只列文件名，避免状态文件过大）
fn inventory(root: &Path) -> Value {
    let mut map = serde_json::Map::new();
    for sub in crate::tools::CASE_SUBDIRS {
        let mut names = Vec::new();
        if let Ok(entries) = std::fs::read_dir(root.join(sub)) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_file() {
                    if let Some(n) = p.file_name() {
                        names.push(n.to_string_lossy().to_string());
                    }
                }
            }
        }
        names.sort();
        names.truncate(40);
        map.insert(sub.to_string(), json!(names));
    }
    Value::Object(map)
}

/// 写入 summary.md（按环节完成 / 每轮结束）
pub fn write_summary(root: &Path, wf: &Workflow) -> std::io::Result<()> {
    if !root.is_dir() {
        return Ok(());
    }
    ensure_agent_dir(root)?;
    let name = root
        .file_name()
        .map(|s| display_name(&s.to_string_lossy()))
        .unwrap_or_default();
    let mut md = String::new();
    md.push_str(&format!("# 案例：{name}\n\n"));
    md.push_str(&format!("- 目录：`{}`\n", root.display()));
    md.push_str(&format!("- 更新时间：{}\n", now_text()));
    md.push_str(&format!("- 当前阶段：{}\n\n", wf.stage.label()));
    md.push_str("## 完成情况\n\n");
    for (label, done) in [
        ("几何建模", wf.geometry_done),
        ("网格划分", wf.mesh_done),
        ("求解计算", wf.solve_done),
        ("后处理", wf.post_done),
    ] {
        md.push_str(&format!(
            "- {label}：{}\n",
            if done { "已完成" } else { "未完成" }
        ));
    }
    md.push_str("\n## 关键步骤\n\n");
    if wf.steps.is_empty() {
        md.push_str("（暂无执行记录）\n");
    } else {
        for step in wf.steps.iter().rev().take(10).rev() {
            let mark = match step.status {
                StepStatus::Running => "进行中",
                StepStatus::Ok => "成功",
                StepStatus::Err => "失败",
            };
            if step.note.is_empty() {
                md.push_str(&format!("- {} [{}]\n", step.title, mark));
            } else {
                md.push_str(&format!("- {} [{}] {}\n", step.title, mark, step.note));
            }
        }
    }
    md.push_str("\n## 产物\n\n");
    for sub in crate::tools::CASE_SUBDIRS {
        let mut names = Vec::new();
        if let Ok(entries) = std::fs::read_dir(root.join(sub)) {
            for e in entries.flatten() {
                if e.path().is_file() {
                    if let Some(n) = e.file_name().to_str() {
                        names.push(n.to_string());
                    }
                }
            }
        }
        md.push_str(&format!("### {sub}\n\n"));
        if names.is_empty() {
            md.push_str("（空）\n\n");
        } else {
            for n in names {
                md.push_str(&format!("- {n}\n"));
            }
            md.push('\n');
        }
    }
    std::fs::write(root.join(DIR_AGENT).join(SUMMARY_FILE), md)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_helpers() {
        assert!(is_stamped("20261116-1530_cylinder"));
        assert!(!is_stamped("cylinder-2d"));
        assert_eq!(display_name("20261116-1530_cylinder"), "cylinder");
        assert_eq!(
            stamp_of("20261116-1530_cylinder").as_deref(),
            Some("2026-11-16 15:30")
        );
    }

    #[test]
    fn prepare_case_prefix_and_reuse() {
        let base = std::env::temp_dir().join(format!("qfa-prepare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let (d1, created1) = prepare_case(&base, "demo");
        assert!(created1);
        assert!(d1.file_name().unwrap().to_string_lossy().contains("_demo"));
        std::fs::create_dir_all(&d1).unwrap();
        // 同名再次创建：复用原目录，不新建
        let (d2, created2) = prepare_case(&base, "demo");
        assert!(!created2);
        assert_eq!(d1, d2);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn state_and_history_scan() {
        let base = std::env::temp_dir().join(format!("qfa-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let case = base.join("20261116-1530_demo");
        std::fs::create_dir_all(&case).unwrap();
        for sub in crate::tools::CASE_SUBDIRS {
            std::fs::create_dir_all(case.join(sub)).unwrap();
        }
        let mut wf = Workflow::default();
        wf.reset(case.to_string_lossy().to_string());
        wf.stage = Stage::Geometry;
        wf.geometry_done = true;
        let _ = write_state(&case, &wf, Some("建圆柱"), Some("几何完成"));
        let _ = write_summary(&case, &wf);
        append_session(
            &case,
            &json!({"ts":"2026-11-16 15:30:05","role":"user","text":"建圆柱"}),
        );
        let items = scan_cases(&base.to_string_lossy());
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "demo");
        assert_eq!(items[0].first_user, "建圆柱");
        assert_eq!(items[0].stage, "几何建模");
        assert!(case.join(DIR_AGENT).join(SUMMARY_FILE).is_file());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// P1-D1：失败阶段与错误摘要必须随 case_state.json 往返；成功清除后不再保留。
    #[test]
    fn failure_evidence_roundtrip() {
        let dir = std::env::temp_dir().join(format!("qfa-fail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(DIR_AGENT)).unwrap();
        let mut wf = Workflow::default();
        wf.reset(dir.to_string_lossy().to_string());
        wf.stage = Stage::Failed;
        wf.record_failure(Stage::Solve, "残差未收敛");
        write_state(&dir, &wf, None, None).unwrap();
        let text = std::fs::read_to_string(dir.join(DIR_AGENT).join(STATE_FILE)).unwrap();
        let state: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(state["failed_stage"], json!("solve"));
        assert_eq!(state["last_error"], json!("残差未收敛"));

        let mut restored = Workflow::default();
        load_state_into(&mut restored, &dir);
        assert_eq!(restored.failed_stage, Some(Stage::Solve));
        assert_eq!(restored.last_error.as_deref(), Some("残差未收敛"));
        restored.clear_failure();
        assert!(restored.failed_stage.is_none());
        assert!(restored.last_error.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_preprocess_flag_is_ignored() {
        let dir = std::env::temp_dir().join(format!("qfa-legacy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(DIR_AGENT)).unwrap();
        // 旧五段状态：preprocess / partition 两个键应被忽略，不伪造完成状态
        std::fs::write(
            dir.join(DIR_AGENT).join(STATE_FILE),
            json!({
                "stage": "solve",
                "done": {
                    "geometry": true,
                    "mesh": true,
                    "preprocess": true,
                    "partition": true,
                    "solve": false,
                    "post": false
                }
            })
            .to_string(),
        )
        .unwrap();
        let mut wf = Workflow::default();
        load_state_into(&mut wf, &dir);
        assert!(wf.geometry_done);
        assert!(wf.mesh_done);
        assert!(!wf.solve_done, "旧 preprocess 不能当作求解完成");
        assert!(!wf.post_done);
        assert_eq!(wf.stage, Stage::Solve);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_roundtrip() {
        let dir = std::env::temp_dir().join(format!("qfa-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        append_session(
            &dir,
            &json!({"ts":"2026-11-16 15:30:00","role":"user","text":"你好"}),
        );
        append_session(
            &dir,
            &json!({"ts":"2026-11-16 15:31:00","role":"assistant","text":"开始建模"}),
        );
        let msgs = load_session(&dir.join(DIR_AGENT).join(SESSION_FILE));
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[1].text, "开始建模");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
