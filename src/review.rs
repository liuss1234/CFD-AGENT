//! 案例级人工审核。只引用本次工具的证据，绝不扫描目录猜测最新成果。
use crate::{
    config::Config,
    tools::outcome::{ToolOutcome, ToolStatus},
    validation::sha256,
    workflow::{Stage, Workflow},
};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

pub const ROLES: [&str; 3] = ["geometry", "mesh", "solver"];
pub const LABELS: [&str; 3] = ["几何建模", "网格划分", "求解末场"];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub enum State {
    Pending,
    Approved,
    Rework,
    Stale,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    pub index: usize,
    pub state: State,
    pub outputs: Vec<String>,
    pub metrics: Value,
    pub note: String,
    files: BTreeMap<String, String>,
    config: String,
}

#[derive(Default, Clone, Debug, Serialize, Deserialize)]
pub struct Book {
    pub entries: Vec<Entry>,
}

#[derive(Debug)]
pub struct Decision {
    pub id: String,
    pub approve: bool,
    pub note: String,
}

fn ledger(root: &Path) -> Result<PathBuf> {
    let dir = root.join(crate::store::DIR_AGENT);
    if dir.exists() {
        ensure!(
            dir.canonicalize()? == root.canonicalize()?.join(crate::store::DIR_AGENT),
            "审核目录不可重定向"
        );
    }
    let path = dir.join("engineering_review.json");
    if path.exists() {
        ensure!(
            path.canonicalize()?
                == root
                    .canonicalize()?
                    .join(crate::store::DIR_AGENT)
                    .join("engineering_review.json"),
            "审核记录不可重定向"
        );
    }
    Ok(path)
}

fn fingerprint(cfg: &Config, i: usize) -> String {
    use sha2::{Digest, Sha256};
    let value = match i {
        0 => json!([
            cfg.geometry.exe,
            cfg.geometry.args_template,
            cfg.geometry.check_exe,
            cfg.geometry.check_args_template
        ]),
        1 => json!([
            cfg.mesh.exe,
            cfg.mesh.args_template,
            cfg.mesh.check_exe,
            cfg.mesh.check_args_template
        ]),
        _ => json!(cfg.qflux),
    };
    format!("{:x}", Sha256::digest(value.to_string()))
}

fn inside(root: &Path, path: &Path) -> Result<String> {
    let canonical = path.canonicalize()?;
    ensure!(canonical.is_file(), "文件不存在");
    Ok(canonical
        .strip_prefix(root.canonicalize()?)?
        .to_string_lossy()
        .replace('\\', "/"))
}

fn check_file(root: &Path, name: &str, digest: &str) -> Result<()> {
    let p = root.join(name);
    if digest.is_empty() {
        ensure!(!p.try_exists()?, "新增输入 {name}");
        return Ok(());
    }
    ensure!(
        inside(root, &p)? == name && sha256(&p)? == digest,
        "文件变化 {name}"
    );
    Ok(())
}

impl Book {
    fn load(root: &Path) -> Result<Self> {
        let path = ledger(root)?;
        if !path.try_exists()? {
            return Ok(Self::default());
        }
        ensure!(path.metadata()?.len() < 4_000_000, "审核记录过大");
        let b: Self = serde_json::from_slice(&fs::read(path)?)?;
        ensure!(
            b.entries.iter().all(|e| e.index < 3
                && !e.outputs.is_empty()
                && e.outputs
                    .iter()
                    .all(|p| e.files.get(p).is_some_and(|s| !s.is_empty())))
                && b.entries.windows(2).all(|a| a[0].index < a[1].index),
            "审核记录无效"
        );
        Ok(b)
    }
    fn save(&self, root: &Path) -> Result<()> {
        let p = ledger(root)?;
        fs::create_dir_all(p.parent().unwrap())?;
        crate::run_store::write_json(&p, &serde_json::to_value(self)?)
    }
}

fn invalidate(wf: &mut Workflow, i: usize) {
    if i == 0 {
        wf.geometry_done = false
    }
    if i <= 1 {
        wf.mesh_done = false
    }
    wf.solve_done = false;
    wf.post_done = false;
    wf.stage = [Stage::Geometry, Stage::Mesh, Stage::Solve][i];
}

/// 在外部操作前撤销旧批准。失败或程序中止也不能让上一轮审批继续生效。
pub fn begin(root: &Path, index: usize, input: &Path, out: &mut ToolOutcome) -> Result<()> {
    let mut book = Book::load(root)?;
    if book.entries.iter().any(|e| e.index >= index) {
        book.entries.retain(|e| e.index < index);
        book.save(root)?;
    }
    // 外部输入可按旧流程运行，但不授予案例内复用资格。
    let Ok(name) = inside(root, input) else {
        return Ok(());
    };
    let mut files = BTreeMap::from([(name, sha256(input)?)]);
    if index == 2 && out.stage == Some(Stage::Solve) {
        let pointer = root.join("03_project/active_run.json");
        if pointer.is_file() {
            let path = inside(root, &pointer)?;
            files.insert(path, sha256(&pointer)?);
            let meta: Value = serde_json::from_slice(&fs::read(&pointer)?)?;
            if let (Some(source), Some(digest)) =
                (meta["source"].as_str(), meta["source_sha256"].as_str())
            {
                let Ok(relative) = inside(root, Path::new(source)) else {
                    return Ok(());
                };
                files.insert(relative, digest.into());
            }
        }
    }
    if index > 0 {
        for name in ["case.json", "regions.json"] {
            let path = root.join(name);
            let digest = if path.try_exists()? {
                ensure!(inside(root, &path)? == name, "清单越界");
                sha256(&path)?
            } else {
                String::new()
            };
            files.insert(name.into(), digest);
        }
    }
    out.metrics.insert("review_inputs".into(), json!(files));
    Ok(())
}

pub fn remember(root: &Path, cfg: &Config, out: &ToolOutcome, record: &Path) -> Result<()> {
    let (i, kind) = match out.stage {
        Some(Stage::Geometry) => (0, "geometry"),
        Some(Stage::Mesh) => (1, "mesh"),
        Some(Stage::Solve)
            if out
                .metrics
                .get("solve_check")
                .is_some_and(|v| v["passed"] == true) =>
        {
            (2, "field")
        }
        _ => return Ok(()),
    };
    let Some(inputs) = out.metrics.get("review_inputs") else {
        return Ok(());
    };
    if out.status != ToolStatus::Succeeded || out.metrics.contains_key("evidence_errors") {
        return Ok(());
    }
    let mut files: BTreeMap<String, String> = serde_json::from_value(inputs.clone())?;
    let mut outputs = vec![];
    for a in &out.artifacts {
        if a.kind == kind && a.verified && (a.created_or_updated || i == 2) {
            outputs.push(a.path.clone());
            files.insert(a.path.clone(), a.sha256.clone());
        } else if i == 2 && a.kind == "residual" {
            files.insert(a.path.clone(), a.sha256.clone());
        }
    }
    if outputs.is_empty() {
        return Ok(());
    }
    let mut metrics = json!({});
    for key in [
        "nodes",
        "cells",
        "min_sicn",
        "dimension",
        "bbox",
        "units",
        "faces",
        "solids",
        "closed",
        "field_iteration",
        "residual_tolerance",
    ] {
        if let Some(v) = out.metrics.get(key) {
            metrics[key] = v.clone();
        }
    }
    if let Some(points) = out
        .metrics
        .get("validation_reports")
        .and_then(Value::as_array)
        .and_then(|reports| reports.last())
        .and_then(|r| r["report"]["preview_points"].as_array())
    {
        metrics["preview_points"] = json!(points.iter().take(900).collect::<Vec<_>>());
    }
    let mut b = Book::load(root)?;
    b.entries.retain(|e| e.index < i);
    let id = inside(root, record)?;
    files.insert(id.clone(), sha256(record)?);
    b.entries.push(Entry {
        id,
        index: i,
        state: State::Pending,
        outputs,
        metrics,
        note: String::new(),
        files,
        config: fingerprint(cfg, i),
    });
    b.save(root)
}

fn inspect(
    wf: &mut Workflow,
    cfg: &Config,
    decision: Option<Decision>,
    through: usize,
) -> Result<Book> {
    let root = PathBuf::from(wf.case_dir.trim());
    let mut b = Book::load(&root)?;
    let mut dirty = false;
    let mut changed = None;
    for e in &mut b.entries {
        if e.index > through {
            break;
        }
        if matches!(e.state, State::Stale | State::Rework) {
            continue;
        }
        let invalid = if e.config != fingerprint(cfg, e.index) {
            Some("工具配置已变化".into())
        } else {
            e.files.iter().find_map(|(name, hash)| {
                check_file(&root, name, hash)
                    .err()
                    .map(|_| format!("文件变化或缺失 · {name}"))
            })
        };
        if let Some(reason) = invalid {
            changed = Some(e.index);
            e.state = State::Stale;
            e.note = reason;
            break;
        }
    }
    if let Some(i) = changed {
        b.entries.retain(|e| e.index <= i);
        invalidate(wf, i);
        dirty = true;
    } else if let Some(d) = decision {
        let e = b
            .entries
            .iter_mut()
            .find(|e| e.id == d.id)
            .context("成果已更新，请刷新后重新审核")?;
        ensure!(
            matches!(e.state, State::Approved | State::Pending),
            "已失效，请重新生成"
        );
        e.note = d.note.chars().take(240).collect();
        let i = e.index;
        if d.approve {
            ensure!(
                [wf.geometry_done, wf.mesh_done, wf.solve_done][i],
                "当前阶段没有有效的完成标记，不能批准"
            );
            e.state = State::Approved;
        } else {
            e.state = State::Rework;
            b.entries.retain(|e| e.index <= i);
            invalidate(wf, i);
        }
        dirty = true;
    }
    if dirty {
        b.save(&root)?;
        crate::store::write_state(&root, wf, None, None)?;
        crate::store::write_summary(&root, wf)?;
    }
    Ok(b)
}

pub fn review(wf: &mut Workflow, cfg: &Config, decision: Option<Decision>) -> Result<Book> {
    let _guard = crate::team::case_lock(&wf.case_dir)?;
    inspect(wf, cfg, decision, 2)
}

// 调用方持有案例锁。复用只传递路径，不执行脚本或修改任何验收结论。
pub fn reuse(wf: &mut Workflow, cfg: &Config, role: &str) -> Result<Value> {
    let i = ROLES
        .iter()
        .position(|r| *r == role)
        .context("不支持复用该角色")?;
    let b = inspect(wf, cfg, None, i)?;
    let e = b
        .entries
        .iter()
        .find(|e| e.index == i)
        .context("没有当前阶段可复用的成果")?;
    ensure!(
        e.state == State::Approved && [wf.geometry_done, wf.mesh_done, wf.solve_done][i],
        "当前成果未经批准或已失效"
    );
    let mut data = e.metrics.clone();
    data.as_object_mut()
        .context("指标无效")?
        .remove("preview_points");
    data["role"] = json!(role);
    data["record"] = json!(e.id);
    data["status"] = json!("reused");
    data["verified"] = json!(true);
    data["artifacts"] = json!(e.outputs.iter().take(4).collect::<Vec<_>>());
    Ok(data)
}

pub fn returned_solve(root: &Path) -> bool {
    Book::load(root).is_ok_and(|b| {
        b.entries
            .iter()
            .any(|e| e.index == 2 && matches!(e.state, State::Stale | State::Rework))
    })
}

pub fn hint(wf: &Workflow) -> String {
    if wf.case_dir.trim().is_empty() {
        return String::new();
    }
    let Ok(b) = Book::load(Path::new(wf.case_dir.trim())) else {
        return String::new();
    };
    b.entries
        .iter()
        .filter(|e| e.state != State::Pending)
        .map(|e| {
            let label = match e.state {
                State::Approved => "工程师允许复用，需调用 reuse 复核后使用，改变设计时重建",
                State::Rework => "工程师退回，请局部修改",
                _ => "已失效，不可复用",
            };
            format!("\n{}：{}。备注 {:?}", ROLES[e.index], label, e.note)
        })
        .collect()
}
