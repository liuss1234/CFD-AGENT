//! QFLUX 运行隔离与来源记录；不覆盖源工程或历史求解结果。
use crate::validation::sha256;
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

pub fn unique_id() -> String {
    // Windows 的实际时钟分辨率可能低于纳秒，并发调用需另加进程序列。
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    format!(
        "{}-{}-{}-{}",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos(),
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    )
}

/// 同目录临时文件再原子替换；只有完整内容写入后才改变当前运行指针。
pub fn write_json(path: &Path, value: &Value) -> Result<()> {
    crate::atomic_file::atomic_write(path, &serde_json::to_vec_pretty(value)?)
        .with_context(|| format!("无法更新状态文件：{}", path.display()))?;
    Ok(())
}

pub fn prepare(project: &Path, qfx: &Path) -> Result<PathBuf> {
    let source_hash = sha256(qfx).context("源 QFX 不存在或不可读")?;
    let dir = project.join("qflux_runs").join(unique_id());
    std::fs::create_dir_all(&dir)?;
    let input = dir.join("input.qfx");
    std::fs::copy(qfx, &input)?;
    if sha256(&input)? != source_hash {
        bail!("QFX 复制时发生变化，请重新前处理");
    }
    let state = json!({"directory":dir,"input":input,"source":qfx,"source_sha256":source_hash,"ready":false});
    write_json(&dir.join("run.json"), &state)?;
    write_json(&project.join("active_run.json"), &state)?;
    Ok(dir)
}

pub fn ready(project: &Path, dir: &Path, memory: &Path) -> Result<()> {
    let mut state: Value = serde_json::from_slice(&std::fs::read(dir.join("run.json"))?)?;
    state["ready"] = json!(true);
    state["memory"] = json!(memory);
    state["memory_sha256"] = json!(sha256(memory)?);
    write_json(&dir.join("run.json"), &state)?;
    write_json(&project.join("active_run.json"), &state)
}

/// 没有运行记录时仅兼容已有 core 目录；有记录却损坏时不回退到旧结果。
pub fn active(project: &Path) -> Result<PathBuf> {
    let file = project.join("active_run.json");
    if !file.exists() {
        return Ok(project.to_path_buf());
    }
    let state: Value = serde_json::from_slice(&std::fs::read(file)?)?;
    let dir = PathBuf::from(state["directory"].as_str().context("运行目录记录缺失")?);
    if !dir
        .canonicalize()?
        .starts_with(project.join("qflux_runs").canonicalize()?)
    {
        bail!("当前运行记录的目录不在工程内");
    }
    if state["ready"] != true {
        bail!("本次前处理尚未成功，请先重新执行 preprocess，不能沿用上一轮 CASE");
    }
    let input = PathBuf::from(state["input"].as_str().context("运行输入记录缺失")?);
    let source = PathBuf::from(state["source"].as_str().context("源 QFX 记录缺失")?);
    let memory = PathBuf::from(state["memory"].as_str().context("核心 CASE 记录缺失")?);
    if json!(sha256(&source)?) != state["source_sha256"]
        || json!(sha256(&input)?) != state["source_sha256"]
        || json!(sha256(&memory)?) != state["memory_sha256"]
    {
        bail!("本次 QFX/核心 CASE 已改变，与前处理来源不一致，请重新 preprocess");
    }
    Ok(dir)
}

pub fn input_for_run(dir: &Path) -> Result<PathBuf> {
    let input = dir.join("input.qfx");
    if input.is_file() {
        return Ok(input);
    }
    let mut candidates = std::fs::read_dir(dir)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("qfx"))
        })
        .collect::<Vec<_>>();
    candidates.sort();
    if candidates.len() != 1 {
        bail!("必须有唯一源 QFX，才能独立核对结果场与网格");
    }
    Ok(candidates.remove(0))
}

/// 返回经过范围检查的当前归档目录；损坏指针不会被当作任意目录入口。
pub fn latest_archive(results: &Path) -> Option<PathBuf> {
    let manifest: Value =
        serde_json::from_slice(&std::fs::read(results.join("latest.json")).ok()?).ok()?;
    let relative = PathBuf::from(manifest["directory"].as_str()?);
    if relative.as_os_str().is_empty() {
        return None;
    }
    if relative
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    let candidate = results.join(relative);
    let resolved = candidate.canonicalize().ok()?;
    if resolved.is_dir() && resolved.starts_with(results.canonicalize().ok()?) {
        Some(candidate)
    } else {
        None
    }
}

#[test]
fn concurrent_run_ids_are_unique() {
    let threads: Vec<_> = (0..8)
        .map(|_| std::thread::spawn(|| (0..100).map(|_| unique_id()).collect::<Vec<_>>()))
        .collect();
    let ids: std::collections::HashSet<_> = threads
        .into_iter()
        .flat_map(|t| t.join().unwrap())
        .collect();
    assert_eq!(ids.len(), 800);
}
