//! v0.1.59 A4 运行清单 / 复现卡：版本、输入哈希、环境、阶段状态与导出 JSON。
//!
//! 只读案例内已有记录与配置；缺字段写“未记录”，不猜测、不写入密钥。

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;
/// 明确不写入复现卡、也不参与确定性哈希的敏感或易变字段。
const VOLATILE: [&str; 3] = ["generated_at", "operator", "host"];

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Card {
    pub schema: u32,
    pub generated_at: String,
    pub agent_version: String,
    pub naming_version: String,
    pub case_id: String,
    pub run_id: String,
    pub operator: String,
    pub host: String,
    pub inputs: Value,
    pub environment: Value,
    pub stages: Value,
    /// 预检闸门与最近诊断编号；与报告、案例记录互相可追溯。
    pub checks: Value,
    pub naming: Value,
    /// 确定性字段的规范化哈希；同一案例重复生成必须一致。
    pub deterministic_hash: String,
    /// 缺字段说明，评审时可直接看到哪些项未记录。
    pub missing: Vec<String>,
}

impl Card {
    /// 参与哈希的稳定字段；时间、操作者、主机名不参与。
    pub fn deterministic(&self) -> Value {
        let mut map = Map::new();
        map.insert("schema".into(), json!(self.schema));
        map.insert("agent_version".into(), json!(self.agent_version));
        map.insert("naming_version".into(), json!(self.naming_version));
        map.insert("case_id".into(), json!(self.case_id));
        map.insert("run_id".into(), json!(self.run_id));
        map.insert("inputs".into(), scrub(self.inputs.clone()));
        map.insert("environment".into(), scrub(self.environment.clone()));
        map.insert("stages".into(), purge(self.stages.clone()));
        map.insert("checks".into(), purge(self.checks.clone()));
        map.insert("naming".into(), json!(self.naming));
        Value::Object(map)
    }
}

/// 递归剔除易变字段。
fn purge(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(key, _)| !VOLATILE.contains(&key.as_str()))
                .map(|(key, value)| (key, purge(value)))
                .collect(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(purge).collect()),
        other => other,
    }
}

/// 输入/环境里不应出现密钥；哈希化只是兜底，真正的保证是这里只挑选已知字段。
fn scrub(value: Value) -> Value {
    purge(value)
}

fn hash(value: &Value) -> String {
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(value).unwrap_or_default());
    format!("{:x}", digest.finalize())
}

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

fn file_entry(root: &Path, path: &Path) -> Value {
    match std::fs::metadata(path) {
        Ok(meta) => json!({
            "path": rel(root, path),
            "bytes": meta.len(),
            "sha256": crate::validation::sha256(path).unwrap_or_else(|_| "未记录".into()),
        }),
        Err(_) => json!({"path": rel(root, path), "bytes": null, "sha256": "未记录"}),
    }
}

/// 交付目录内按扩展名找唯一文件；多于一个时返回 None（不猜）。
fn find_one(root: &Path, dir: &str, extensions: &[&str]) -> Option<PathBuf> {
    let mut found = Vec::new();
    collect(root.join(dir).as_path(), extensions, 0, &mut found);
    found.sort();
    if found.len() == 1 {
        found.pop()
    } else {
        None
    }
}

fn collect(dir: &Path, extensions: &[&str], depth: usize, output: &mut Vec<PathBuf>) {
    if depth > 4 || output.len() > 64 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == crate::store::DIR_AGENT) {
                continue;
            }
            collect(&path, extensions, depth + 1, output);
        } else if path.extension().is_some_and(|ext| {
            extensions.iter().any(|want| ext.to_string_lossy().eq_ignore_ascii_case(want))
        }) {
            output.push(path);
        }
    }
}

/// 名称与哈希无关的案例标识：去掉时间前缀。
fn case_id(root: &Path) -> String {
    root.file_name()
        .map(|name| name.to_string_lossy().to_string())
        .map(|name| crate::store::display_name(&name))
        .unwrap_or_else(|| "未记录".into())
}

fn active_run(root: &Path) -> String {
    let file = root.join(crate::tools::DIR_PROJECT).join("active_run.json");
    let Ok(bytes) = std::fs::read(file) else { return "未记录".into() };
    let Ok(value) = serde_json::from_slice::<Value>(&bytes) else { return "未记录".into() };
    value["directory"]
        .as_str()
        .and_then(|text| Path::new(text).file_name().map(|name| name.to_string_lossy().to_string()))
        .unwrap_or_else(|| "未记录".into())
}

fn host() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .unwrap_or_else(|_| "未记录".into())
}

/// 阶段记录来自工作流尝试历史；只保留每个阶段最近一次。
fn stages(root: &Path) -> (Value, Vec<String>) {
    let directory = root.join(crate::store::DIR_AGENT).join("workflow/attempts");
    let mut latest = std::collections::BTreeMap::<String, Value>::new();
    let mut missing = Vec::new();
    let Ok(entries) = std::fs::read_dir(&directory) else {
        return (json!({}), vec!["阶段记录：未记录（没有工作流尝试历史）".into()]);
    };
    for entry in entries.flatten() {
        let Ok(bytes) = std::fs::read(entry.path()) else { continue };
        let Ok(record) = serde_json::from_slice::<Value>(&bytes) else { continue };
        let Some(name) = record["run"]["stage_name"].as_str() else { continue };
        let attempt = record["run"]["attempt"].as_u64().unwrap_or(0);
        let better = latest.get(name).and_then(|old| old["attempt"].as_u64()).is_none_or(|old| attempt >= old);
        if !better {
            continue;
        }
        let artifacts = record["artifacts"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .map(|item| json!({
                        "path": item["path"], "kind": item["kind"], "sha256": item["sha256"],
                        "verified": item["verified"], "created_or_updated": item["created_or_updated"],
                    }))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        latest.insert(
            name.to_string(),
            json!({
                "attempt": attempt,
                "tool": record["run"]["tool"],
                "status": record["status"],
                "artifacts": artifacts,
            }),
        );
    }
    if latest.is_empty() {
        missing.push("阶段记录：未记录（尝试历史为空）".into());
    }
    (json!(latest), missing)
}

/// 采集复现卡；`root` 为案例目录。
pub fn build(root: &Path, cfg: &crate::config::Config) -> Result<Card> {
    if !root.is_dir() {
        anyhow::bail!("案例目录不存在：{}", root.display());
    }
    let mut missing = Vec::new();
    let qfx = find_one(root, crate::tools::DIR_PROJECT, &["qfx"]);
    let inputs = json!({
        "qfx": qfx.as_ref().map(|path| file_entry(root, path)).unwrap_or_else(|| {
            missing.push("输入 qfx：未记录".into());
            json!({"path": "未记录", "bytes": null, "sha256": "未记录"})
        }),
        "geometry": find_one(root, crate::tools::DIR_GEOMETRY, &["step", "stp", "brep", "iges", "igs", "fcstd"])
            .map(|path| file_entry(root, &path)),
        "mesh": find_one(root, crate::tools::DIR_MESH, &["msh", "cgns"]).map(|path| file_entry(root, &path)),
    });
    let env_script = Path::new(cfg.qflux.env_script.trim());
    let environment = json!({
        "qflux_root": if cfg.qflux.root.trim().is_empty() { json!("未记录") } else { json!(cfg.qflux.root.trim()) },
        "qflux_version": qflux_version(&cfg.qflux.root).unwrap_or_else(|| "未记录".into()),
        "cores": cfg.qflux.cores,
        "mpi": if cfg.qflux.mpi.trim().is_empty() { json!("未记录") } else { json!(cfg.qflux.mpi.trim()) },
        "env_script": if cfg.qflux.env_script.trim().is_empty() {
            json!("未记录")
        } else {
            json!({"path": cfg.qflux.env_script.trim(), "sha256": if env_script.is_file() { crate::validation::sha256(env_script).unwrap_or_else(|_| "未记录".into()) } else { "未记录".into() }})
        },
        "freecad": tool_entry(&cfg.geometry.exe, &["FreeCADCmd.exe", "FreeCADCmd", "freecadcmd"]),
        "gmsh": tool_entry(&cfg.mesh.exe, &["gmsh.exe", "gmsh"]),
        "python": tool_entry(&cfg.mesh.gui_python, &["python.exe", "python3", "python"]),
    });
    let mesh_report = crate::precheck::latest_report(root, "mesh").map(|(_, report)| report);
    if mesh_report.is_none() {
        missing.push("网格回读版本：未记录（没有已接受的 mesh 回读报告）".into());
    }
    let mut environment = environment;
    environment["gmsh_version_from_report"] = json!(mesh_report
        .as_ref()
        .and_then(|report| report["gmsh_version"].as_str())
        .unwrap_or("未记录"));
    let (stages, stage_missing) = stages(root);
    missing.extend(stage_missing);
    let checks = json!({
        "precheck": read_json(root, "precheck/latest.json").map(|record| json!({
            "passed": record["gate"]["passed"], "blockers": record["gate"]["blockers"],
            "waived": record["gate"]["waived"], "generated_at": record["generated_at"],
        })),
        "diagnosis_id": read_json(root, "diagnosis/latest.json").map(|record| record["id"].clone()),
    });
    let naming = json!({
        "version": crate::boundary_names::naming_version(),
        "canonical": crate::boundary_names::specs().iter().map(|spec| spec.name.clone()).collect::<Vec<_>>(),
        "walls": crate::boundary_names::wall_names(),
    });
    let mut card = Card {
        schema: SCHEMA,
        generated_at: crate::store::now_text(),
        agent_version: env!("CARGO_PKG_VERSION").into(),
        naming_version: crate::boundary_names::naming_version().into(),
        case_id: case_id(root),
        run_id: active_run(root),
        operator: std::env::var("USERNAME").or_else(|_| std::env::var("USER")).unwrap_or_else(|_| "未记录".into()),
        host: host(),
        inputs,
        environment,
        stages,
        checks,
        naming,
        deterministic_hash: String::new(),
        missing,
    };
    card.deterministic_hash = hash(&card.deterministic());
    Ok(card)
}

fn read_json(root: &Path, relative: &str) -> Option<Value> {
    std::fs::read(root.join(crate::store::DIR_AGENT).join(relative))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
}

/// QFLUX 版本：优先读安装目录内的版本文件，不启动商业程序。
fn qflux_version(root: &str) -> Option<String> {
    let root = Path::new(root.trim());
    if !root.is_dir() {
        return None;
    }
    for name in ["version.txt", "VERSION", "version.json", "ReleaseNotes.txt"] {
        let path = root.join(name);
        if let Ok(text) = std::fs::read_to_string(&path) {
            let line = text.lines().find(|line| !line.trim().is_empty())?;
            return Some(line.trim().chars().take(80).collect());
        }
    }
    None
}

/// 工具版本不在此处探测（避免复现卡生成触发外部进程），只记录配置与可执行性。
fn tool_entry(value: &str, defaults: &[&str]) -> Value {
    if value.trim().is_empty() {
        return json!({"configured": "未记录", "version": "未记录", "note": "未配置，未探测"});
    }
    match crate::adapters::detect_exe(value, defaults) {
        Some(path) => json!({"configured": value.trim(), "resolved": path.display().to_string(), "version": "未记录（生成复现卡不启动外部进程）"}),
        None => json!({"configured": value.trim(), "version": "未记录", "note": "未定位到可执行文件"}),
    }
}

/// 落盘到 `00_agent/repro/card.json`，返回路径。
pub fn export(root: &Path, card: &Card) -> Result<PathBuf> {
    let directory = root.join(crate::store::DIR_AGENT).join("repro");
    std::fs::create_dir_all(&directory)?;
    let path = directory.join("card.json");
    crate::run_store::write_json(&path, &serde_json::to_value(card)?)?;
    Ok(path)
}

/// 复现卡字段摘要（嵌入证据报告与工具返回）。
pub fn summary(card: &Card) -> Vec<(String, String)> {
    vec![
        ("Agent 版本".into(), card.agent_version.clone()),
        ("命名口径".into(), format!("{}（{}）", card.naming_version, crate::boundary_names::NAMING_VERSION)),
        ("案例".into(), card.case_id.clone()),
        ("run".into(), card.run_id.clone()),
        ("qfx 哈希".into(), card.inputs["qfx"]["sha256"].as_str().unwrap_or("未记录").into()),
        ("网格路径".into(), card.inputs["mesh"]["path"].as_str().unwrap_or("未记录").into()),
        ("核数".into(), card.environment["cores"].to_string()),
        ("QFLUX 版本".into(), card.environment["qflux_version"].as_str().unwrap_or("未记录").into()),
        ("确定性哈希".into(), card.deterministic_hash.clone()),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("qfa-repro-{}-{name}", crate::run_store::unique_id()));
        std::fs::create_dir_all(root.join("03_project")).unwrap();
        std::fs::write(root.join("03_project/fan.qfx"), b"qfx fixture").unwrap();
        root
    }

    /// 同一案例重复生成，确定性字段哈希必须一致；时间与主机名不参与。
    #[test]
    fn repeated_cards_are_deterministic() {
        let root = root("stable");
        let cfg = crate::config::Config::default();
        let first = build(&root, &cfg).unwrap();
        let mut second = build(&root, &cfg).unwrap();
        assert_eq!(first.deterministic_hash, second.deterministic_hash);
        second.generated_at = "another time".into();
        second.operator = "another user".into();
        second.host = "another host".into();
        assert_eq!(first.deterministic_hash, hash(&second.deterministic()));
        let _ = std::fs::remove_dir_all(root);
    }

    /// 输入变化必须改变哈希；缺字段写明“未记录”，且不含密钥。
    #[test]
    fn hash_tracks_inputs_and_missing_fields_are_explicit() {
        let root = root("inputs");
        let cfg = crate::config::Config::default();
        let before = build(&root, &cfg).unwrap();
        std::fs::write(root.join("03_project/fan.qfx"), b"changed qfx fixture").unwrap();
        let after = build(&root, &cfg).unwrap();
        assert_ne!(before.deterministic_hash, after.deterministic_hash);
        assert!(after.missing.iter().any(|item| item.contains("未记录")));
        let text = serde_json::to_string(&after).unwrap();
        for banned in ["api_key", "API Key", "password", "许可证"] {
            assert!(!text.to_lowercase().contains(&banned.to_lowercase()), "复现卡不应包含 {banned}");
        }
        export(&root, &after).unwrap();
        assert!(root.join("00_agent/repro/card.json").is_file());
        let _ = std::fs::remove_dir_all(root);
    }
}
