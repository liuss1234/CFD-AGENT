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

/// 只在本案例指定目录下选用仍存在、非空、哈希匹配的输入。历史副本不能参与猜测。
fn bound_input(root: &Path, dir: &str, path: &Path, extensions: &[&str], digest: &str) -> Option<Value> {
    let base = root.join(dir).canonicalize().ok()?;
    let resolved = path.canonicalize().ok()?;
    if !base.starts_with(root.canonicalize().ok()?) || !resolved.starts_with(base) || !resolved.is_file()
        || !extensions.iter().any(|ext| resolved.extension().is_some_and(|v| v.eq_ignore_ascii_case(ext)))
    {
        return None;
    }
    let item = file_entry(root, path);
    (item["bytes"].as_u64()? > 0 && item["sha256"] == digest && digest.len() == 64).then_some(item)
}

/// 对不同路径、内容相同的副本去重；有多种不同内容且无权威来源时拒绝猜测。
fn unique_input(root: &Path, dir: &str, extensions: &[&str]) -> Option<Value> {
    let base = root.join(dir);
    if !base.canonicalize().ok()?.starts_with(root.canonicalize().ok()?) {
        return None;
    }
    let mut paths = Vec::new();
    collect(&base, extensions, 0, &mut paths);
    if paths.is_empty() || paths.len() > 64 {
        return None;
    }
    paths.sort();
    let first = file_entry(root, &paths[0]);
    let digest = first["sha256"].as_str()?;
    if first["bytes"].as_u64()? == 0 || digest.len() != 64 {
        return None;
    }
    for path in paths.iter().skip(1) {
        if crate::validation::sha256(path).ok()? != digest {
            return None;
        }
    }
    Some(first)
}

/// STEP/FCStd 或 MSH/CGNS 共存时，以最后一次成功的验证记录为准，不按文件时间选取。
fn stage_input(root: &Path, dir: &str, extensions: &[&str], stage: &Value, kind: &str) -> Option<Value> {
    if stage.is_null() {
        return unique_input(root, dir, extensions);
    }
    if stage["status"] != "Succeeded" {
        return None;
    }
    let mut selected: Option<Value> = None;
    for artifact in stage["artifacts"].as_array()? {
        if artifact["verified"] != true || artifact["kind"] != kind {
            continue;
        }
        let relative = Path::new(artifact["path"].as_str()?);
        if !relative.components().all(|c| matches!(c, std::path::Component::Normal(_))) {
            return None;
        }
        let input = bound_input(root, dir, &root.join(relative), extensions, artifact["sha256"].as_str()?)?;
        if let Some(old) = &selected {
            if old["sha256"] != input["sha256"] {
                return None;
            }
        } else {
            selected = Some(input);
        }
    }
    selected
}

/// 活动记录存在时只认本轮源工程，记录损坏、前处理未完成或源文件变化时不回退到旧工程。
fn qfx_input(root: &Path) -> Option<Value> {
    let dir = crate::tools::DIR_PROJECT;
    let project = root.join(dir);
    let file = project.join("active_run.json");
    if !file.exists() {
        return unique_input(root, dir, &["qfx"]);
    }
    let state: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let run = crate::run_store::active(&project).ok()?;
    let digest = state["source_sha256"].as_str()?;
    if Path::new(state["directory"].as_str()?) != run
        || run.join("input.qfx") != Path::new(state["input"].as_str()?)
    {
        return None;
    }
    let source = Path::new(state["source"].as_str()?);
    // 外部导入的源工程不披露外部路径，使用本次校验过的运行副本。
    let path = if source.starts_with(&project) { source.to_owned() } else { run.join("input.qfx") };
    bound_input(root, dir, &path, &["qfx"], digest)
}

fn collect(dir: &Path, extensions: &[&str], depth: usize, output: &mut Vec<PathBuf>) {
    if depth > 4 || output.len() > 64 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        if output.len() > 64 { break; }
        if !entry.file_type().is_ok_and(|kind| kind.is_file() || kind.is_dir()) { continue; }
        if path.is_dir() {
            if path.file_name().is_some_and(|name| name == crate::store::DIR_AGENT || name == "qflux_runs") {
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
    let (stages, stage_missing) = stages(root);
    missing.extend(stage_missing);
    let geometry = stage_input(root, crate::tools::DIR_GEOMETRY,
        &["step", "stp", "brep", "iges", "igs", "fcstd"], &stages["geometry"], "geometry");
    let mesh = stage_input(root, crate::tools::DIR_MESH,
        &["msh", "cgns"], &stages["mesh"], "mesh");
    if geometry.is_none() { missing.push("输入 geometry：未记录（缺失、已变化或不唯一）".into()); }
    if mesh.is_none() { missing.push("输入 mesh：未记录（缺失、已变化或不唯一）".into()); }
    let inputs = json!({
        "qfx": qfx_input(root).unwrap_or_else(|| {
            missing.push("输入 qfx：未记录（来源缺失、已变化或不唯一）".into());
            json!({"path":"未记录", "bytes":null, "sha256":"未记录"})
        }),
        "geometry": geometry,
        "mesh": mesh,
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
    if let Some((_, cad)) = crate::precheck::latest_report(root, "geometry") {
        if cad["freecad_version"].is_string() {
            environment["freecad"]["version"] = cad["freecad_version"].clone();
        }
    }
    let mut checks = json!({
        "precheck": read_json(root, "precheck/latest.json").map(|record| json!({
            "passed": record["gate"]["passed"], "blockers": record["gate"]["blockers"],
            "waived": record["gate"]["waived"], "generated_at": record["generated_at"],
        })),
        "diagnosis_id": read_json(root, "diagnosis/latest.json").map(|record| record["id"].clone()),
    });
    // 复现卡直接收录同一次官方读场的结构化数值和来源，不从报告文字解析。
    let mut run_id = active_run(root);
    if let Some(execution) = crate::pipeline::qflux::audit(root)? {
        run_id = execution["run"]["run_id"].as_str().unwrap_or(&run_id).to_owned();
        checks["execution"] = execution;
        checks["setup"] = crate::precheck::latest_setup(root).map(|(_, doc)| doc).unwrap_or_default();
        checks["mesh"] = mesh_report.unwrap_or_default();
        if let Some(native) = crate::pipeline::qflux::native_receipt(root, &checks["execution"])? {
            checks["native"] = native;
        } else {
            missing.push("尚无本次原生窗口导出签收记录".into());
        }
    }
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
        run_id,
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
    // 批次号是核心组件版本，不冒充 GUI 产品版本。
    let core = std::fs::read_to_string(root.join("Core/info")).ok()?;
    let version = core.lines().find_map(|l|l.trim().strip_prefix("version:"))?.trim();
    (!version.is_empty() && version.len() <= 48 && version.bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        .then(||format!("TF-QFLUX Core {version}"))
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
        ("FreeCAD 版本".into(), card.environment["freecad"]["version"].as_str().unwrap_or("未记录").into()),
        ("Gmsh 读回版本".into(), card.environment["gmsh_version_from_report"].as_str().unwrap_or("未记录").into()),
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

    #[test]
    fn card_uses_active_source_and_hash_bound_stage_artifacts() {
        let root = root("active-inputs");
        let project = root.join(crate::tools::DIR_PROJECT);
        let source = project.join("fan.qfx");
        std::fs::write(project.join("other.qfx"), b"unrelated").unwrap();
        let run = crate::run_store::prepare(&project, &source).unwrap();
        let memory = run.join("model.memory");
        std::fs::write(&memory, b"native").unwrap();
        crate::run_store::ready(&project, &run, &memory).unwrap();
        let attempts = root.join("00_agent/workflow/attempts");
        std::fs::create_dir_all(&attempts).unwrap();
        for (dir, kind, selected, other) in [
            ("01_geometry", "geometry", "model.step", "model.FCStd"),
            ("02_mesh", "mesh", "mesh.msh", "mesh.cgns"),
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            let path = root.join(dir).join(selected);
            std::fs::write(&path, b"verified input").unwrap();
            std::fs::write(root.join(dir).join(other), b"another representation").unwrap();
            let artifact = json!({"kind":kind,"path":rel(&root,&path),"verified":true,
                "sha256":crate::validation::sha256(&path).unwrap()});
            crate::run_store::write_json(&attempts.join(format!("{kind}.json")), &json!({
                "status":"Succeeded", "run":{"stage_name":kind,"attempt":1},"artifacts":[artifact]
            })).unwrap();
        }
        let cfg = crate::config::Config::default();
        let card = build(&root, &cfg).unwrap();
        assert_eq!(card.inputs["qfx"]["path"], "03_project/fan.qfx");
        assert_eq!(card.inputs["geometry"]["path"], "01_geometry/model.step");
        assert_eq!(card.inputs["mesh"]["path"], "02_mesh/mesh.msh");
        std::fs::write(&source, b"modified").unwrap();
        std::fs::write(root.join("02_mesh/mesh.msh"), b"modified").unwrap();
        let stale = build(&root, &cfg).unwrap();
        assert_eq!(stale.inputs["qfx"]["path"], "未记录");
        assert!(stale.inputs["mesh"].is_null());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn same_content_deduplicates_but_distinct_unbound_inputs_are_ambiguous() {
        let root = root("copies");
        let sibling = root.join("03_project/fan2.qfx");
        std::fs::write(&sibling, b"qfx fixture").unwrap();
        assert_eq!(qfx_input(&root).unwrap()["path"], "03_project/fan.qfx");
        std::fs::write(&sibling, b"another project").unwrap();
        assert!(qfx_input(&root).is_none());
        let _ = std::fs::remove_dir_all(root);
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
