//! 求解残差与末场回读核验。

use crate::adapters::{self};
use crate::workflow::{Stage, StepStatus, Workflow};
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use crate::tools::ToolCtx;
use crate::tools::common::check_artifact;

pub(in crate::tools) struct SolveCheck {
    pub(in crate::tools) ok: bool,
    pub(in crate::tools) detail: String,
}

/// 把残差核验结果映射到工作流；失败时纠正进程退出码曾标记的成功步骤。
pub(in crate::tools) fn apply_solve_check(wf: &mut Workflow, check: &SolveCheck) -> bool {
    if let Err(error)=crate::workflow_config::solve_result(wf,check.ok) {
        wf.stage=Stage::Failed; wf.solve_done=false; wf.push_log(&format!("内置阶段映射失败：{error:#}")); return false;
    }
    if !check.ok {
        if let Some(step) = wf.steps.last_mut() {
            step.status = StepStatus::Err;
            step.note.push_str(&format!("；{}", check.detail));
        }
    }
    check.ok
}

#[derive(Debug)]
pub(super) struct ResidualSeries {
    pub(super) file: String,
    pub(super) iter: Option<u64>,
    pub(super) values: Vec<(String, f64)>,
    /// 末段迭代历史（迭代号, 该行最大残差），用于识别平台期/假收敛。
    pub(super) history: Vec<(u64, f64)>,
}

/// 解析残差表头；过滤迭代号、墙钟时间等非残差列。
fn header_columns(line: &str) -> Vec<(usize, String)> {
    let header = line.strip_prefix('#').unwrap_or(line);
    header
        .split_whitespace()
        .enumerate()
        .filter(|(_, name)| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "iter" | "iteration" | "walltime" | "lefttime"
            )
        })
        .map(|(index, name)| (index, name.to_string()))
        .collect()
}

/// 从文本中提取残差序列；同时适用于 `*-Residual.dat` 与求解器标准输出日志。
///
/// 日志中残差表会分段重复（各并行分区各打印一次表头），因此以「最后一次出现的表头」
/// 为准持续累积数据行，最终保留末行与末 120 步历史。
fn collect_series(label: String, text: &str) -> ResidualSeries {
    let empty = || ResidualSeries {
        file: label.clone(),
        iter: None,
        values: Vec::new(),
        history: Vec::new(),
    };
    let mut columns: Vec<(usize, String)> = Vec::new();
    let mut last: Option<(u64, Vec<(String, f64)>)> = None;
    let mut history: Vec<(u64, f64)> = Vec::new();
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if line.starts_with('#') {
            columns = header_columns(line);
            continue;
        }
        if columns.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(iter) = fields.first().and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        let mut parsed = 0usize;
        let row = columns
            .iter()
            .map(|(index, name)| {
                let value = fields
                    .get(*index)
                    .and_then(|value| value.parse::<f64>().ok());
                if value.is_some() {
                    parsed += 1;
                }
                (name.clone(), value.unwrap_or(f64::NAN))
            })
            .collect::<Vec<_>>();
        // 残差列必须全部可解析，避免把日志中的其他数字行误当残差；
        // 同时兼容只含单个方程（如 solid 的 energy）的残差文件
        if parsed < columns.len() {
            continue;
        }
        let row_max = row
            .iter()
            .filter(|(_, value)| value.is_finite())
            .map(|(_, value)| *value)
            .fold(0.0_f64, f64::max);
        history.push((iter, row_max));
        if history.len() > 120 {
            history.remove(0);
        }
        last = Some((iter, row));
    }
    match last {
        Some((iter, values)) => ResidualSeries {
            file: label,
            iter: Some(iter),
            values,
            history,
        },
        None => empty(),
    }
}

/// 读取一个 QFLUX `*-Residual.dat` 文件的末行；不完整或非法残差保留为 NaN，
/// 让验收明确失败，而不是因为解析失败被静默丢弃。
fn read_residual_file(path: &Path) -> ResidualSeries {
    let file = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    match std::fs::read_to_string(path) {
        Ok(text) => collect_series(file, &text),
        Err(_) => collect_series(file, ""),
    }
}

/// 读取目录中所有区域的 `*-Residual.dat`，并按文件名排序以保证报告稳定。
pub(super) fn read_residuals(dir: &Path) -> Vec<ResidualSeries> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path.file_name().is_some_and(|name| {
                    name.to_string_lossy()
                        .to_ascii_lowercase()
                        .ends_with("-residual.dat")
                })
        })
        .collect::<Vec<_>>();
    paths.sort_by_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    });
    paths.iter().map(|path| read_residual_file(path)).collect()
}

/// 残差文件缺失时，从求解器标准输出日志回退解析残差。
///
/// 当前 QFLUX 版本把残差直接打印到 stdout（由 Agent 写入 `<案例>/logs/agent-*.log`），
/// 不一定生成 `*-Residual.dat`；按修改时间从新到旧取第一个含残差表的日志。
pub(super) fn read_log_residuals(log_dirs: &[&Path]) -> Option<ResidualSeries> {
    let mut logs = Vec::new();
    for dir in log_dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file()
                || !path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("log"))
            {
                continue;
            }
            logs.push(path);
        }
    }
    logs.sort_by_key(|path| {
        std::fs::metadata(path)
            .and_then(|meta| meta.modified())
            .ok()
    });
    // 新日志优先；只尝试最近 8 个，避免扫描过多历史日志
    for path in logs.iter().rev().take(8) {
        // 求解日志可达数百 MB；残差表在末尾持续刷新，只读尾部即可。
        let Ok(text) = read_log_tail(path, 8 * 1024 * 1024) else {
            continue;
        };
        let label = path
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| path.display().to_string());
        let series = collect_series(label, &text);
        if series.iter.is_some() && !series.values.is_empty() {
            return Some(series);
        }
    }
    None
}

/// 只读文件末尾 `limit` 字节，并对齐到首个完整行。
///
/// `collect_series` 只保留「最后一次出现的表头」与其后的数据行，
/// 因此截掉更早的部分不影响结果。
pub(super) fn read_log_tail(path: &Path, limit: u64) -> Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    let start = len.saturating_sub(limit);
    file.seek(SeekFrom::Start(start))?;
    let mut buffer = Vec::with_capacity((len - start) as usize);
    file.read_to_end(&mut buffer)?;
    if start == 0 {
        return Ok(String::from_utf8_lossy(&buffer).into_owned());
    }
    // 丢掉被截断的首行，避免把半个数字当成残差值。
    let offset = buffer
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(0, |i| i + 1);
    Ok(String::from_utf8_lossy(&buffer[offset..]).into_owned())
}

/// 工程案例中按方程给出的残差门槛（来自 `case-*.json` 的 `monitor[].criterion`）。
#[derive(Debug, Clone)]
struct ResidualCriteria {
    /// 方程类别（continuity/momentum/turbulence/energy）→ 收敛门槛
    limits: BTreeMap<String, f64>,
    /// 来源文件名，写入核验说明便于追溯
    source: String,
}

impl ResidualCriteria {
    /// 把残差列名映射到工程门槛；无法识别时返回 None，交由配置阈值兜底。
    fn limit_for(&self, var: &str) -> Option<f64> {
        let key = var.trim().to_ascii_lowercase();
        let category = match key.as_str() {
            "continuity" => "continuity",
            "u" | "v" | "w" | "uu" | "vv" | "ww" => "momentum",
            _ if key.starts_with("u.") || key.starts_with("u_") => "momentum",
            "k" | "epsilon" | "omega" | "nutilda" | "nut" | "tke" => "turbulence",
            "t" | "h" | "energy" | "temperature" => "energy",
            _ => return None,
        };
        self.limits.get(category).copied()
    }

    fn describe(&self) -> String {
        self.limits
            .iter()
            .map(|(name, value)| format!("{name}≤{value:.1e}"))
            .collect::<Vec<_>>()
            .join("，")
    }
}

/// 解析 case JSON 中的 monitor 收敛判据。
fn criteria_from_json(text: &str) -> Option<BTreeMap<String, f64>> {
    let value: Value = serde_json::from_str(text).ok()?;
    let monitors = value.get("monitor")?.as_array()?;
    let mut limits = BTreeMap::new();
    for monitor in monitors {
        let Some(criterion) = monitor.get("criterion").and_then(Value::as_object) else {
            continue;
        };
        for (equation, config) in criterion {
            let delta = config
                .get("delta")
                .and_then(Value::as_f64)
                .or_else(|| config.get("criterion").and_then(Value::as_f64));
            let Some(delta) = delta else {
                continue;
            };
            let key = equation.to_ascii_lowercase();
            if !matches!(
                key.as_str(),
                "continuity" | "momentum" | "turbulence" | "energy"
            ) {
                continue;
            }
            if delta.is_finite() && delta > 0.0 {
                limits.insert(key, delta);
            }
        }
    }
    (!limits.is_empty()).then_some(limits)
}

/// 在运行目录（含解包后的 `ui_case`）中查找工程 case JSON 的收敛判据。
fn read_case_criteria(dir: &Path) -> Option<ResidualCriteria> {
    let mut stack = vec![(dir.to_path_buf(), 0usize)];
    while let Some((current, depth)) = stack.pop() {
        if depth > 3 {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                // 结果数据与日志目录体积大且不含 case JSON，直接跳过
                if matches!(name.as_str(), "core" | "data" | "logs" | "results" | "mesh") {
                    continue;
                }
                stack.push((path, depth + 1));
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !name.starts_with("case") || !name.ends_with(".json") {
                continue;
            }
            if std::fs::metadata(&path)
                .map(|meta| meta.len() > 4 * 1024 * 1024)
                .unwrap_or(true)
            {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(limits) = criteria_from_json(&text) {
                return Some(ResidualCriteria {
                    limits,
                    source: entry.file_name().to_string_lossy().to_string(),
                });
            }
        }
    }
    None
}

/// 末段残差变化率：返回（相对变化率, 窗口步数, 首值, 末值）。
/// 变化率接近 0 说明残差已进入平台期。
fn residual_drift(records: &[ResidualSeries]) -> Option<(f64, usize, f64, f64)> {
    let mut best: Option<(f64, usize, f64, f64)> = None;
    for record in records {
        if record.history.len() < 20 {
            continue;
        }
        let window = &record.history[record.history.len().saturating_sub(100)..];
        let first = window.first()?.1;
        let last = window.last()?.1;
        if !first.is_finite() || !last.is_finite() || first <= 0.0 {
            continue;
        }
        let change = (first - last) / first;
        let candidate = (change, window.len(), first, last);
        match best {
            Some(current) if candidate.0 >= current.0 => {}
            _ => best = Some(candidate),
        }
    }
    best
}

/// 求解完成核验：残差文件、数值有效性、收敛阈值与数据产物
///
/// 退出码 0 只代表进程正常结束，不能等同于「求解完成」。
#[cfg(test)]
pub(in crate::tools) fn verify_solve(dir: &Path, tolerance: f64) -> SolveCheck {
    verify_solve_with_logs(dir, tolerance, &[])
}

/// 带日志回退的求解核验：日志目录用于在缺失 `*-Residual.dat` 时补齐残差。
pub(in crate::tools) fn verify_solve_with_logs(
    dir: &Path,
    tolerance: f64,
    log_dirs: &[&Path],
) -> SolveCheck {
    if !tolerance.is_finite() || tolerance <= 0.0 {
        return SolveCheck {
            ok: false,
            detail: format!("残差阈值无效：{tolerance}；必须是大于 0 的有限数值。"),
        };
    }
    let dirs = [result_data_dir(dir)];
    let mut records = read_residuals(&monitor_dir(dir));
    let mut source_note = if gui_output(dir).is_some() {
        "（GUI 原生监测目录）".to_string()
    } else {
        String::new()
    };
    if records.is_empty() && gui_output(dir).is_none() {
        // P1：本机 QFLUX 只把残差打到 stdout，缺失 dat 文件时回退解析运行日志
        if let Some(series) = read_log_residuals(log_dirs) {
            source_note = format!("（无 *-Residual.dat，残差回退取自求解日志 {}）", series.file);
            records = vec![series];
        }
    }
    if records.is_empty() {
        let has_data = dirs.iter().any(|d| {
            std::fs::read_dir(d)
                .map(|entries| {
                    entries.flatten().any(|e| {
                        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                        name.ends_with(".dat") && !name.ends_with("-residual.dat")
                    })
                })
                .unwrap_or(false)
        });
        return SolveCheck {
            ok: false,
            detail: format!(
                "退出码为 0，但未在案例目录、core/data 或求解日志中找到残差记录{}；\
                 无法确认收敛，本次不记为求解完成。",
                if has_data {
                    "（存在数据文件，但缺少残差记录）"
                } else {
                    ""
                }
            ),
        };
    };
    if records.iter().any(|record| record.values.is_empty()) {
        let files = records
            .iter()
            .filter(|record| record.values.is_empty())
            .map(|record| record.file.as_str())
            .collect::<Vec<_>>()
            .join("、");
        return SolveCheck {
            ok: false,
            detail: format!(
                "残差文件 {files} 只有表头、无法读取或没有可解析的迭代记录，本次不记为求解完成。"
            ),
        };
    }
    let bad = records
        .iter()
        .flat_map(|record| record.values.iter())
        .any(|(_, value)| !value.is_finite() || *value < 0.0);
    let max = records
        .iter()
        .flat_map(|record| record.values.iter())
        .filter(|(_, value)| value.is_finite())
        .map(|(_, value)| *value)
        .fold(0.0_f64, f64::max);
    let summary = records
        .iter()
        .flat_map(|record| {
            record.values.iter().map(move |(name, value)| {
                format!(
                    "{}@{} {}={:.2e}",
                    record.file,
                    record.iter.unwrap_or(0),
                    name,
                    value
                )
            })
        })
        .collect::<Vec<_>>()
        .join(" ");
    if bad {
        return SolveCheck {
            ok: false,
            detail: format!("残差出现 NaN/Inf、负值或非法数值：{summary}，本次不记为求解完成。"),
        };
    }

    // P0：优先使用工程 case JSON 的逐方程门槛；配置阈值仅作兜底
    let criteria = read_case_criteria(dir);
    let mut violations = Vec::new();
    let threshold_note = match &criteria {
        Some(criteria) => {
            for record in &records {
                for (name, value) in &record.values {
                    let limit = criteria.limit_for(name).unwrap_or(tolerance);
                    if value > &limit {
                        violations.push(format!("{}/{name}={value:.2e}>{limit:.1e}", record.file));
                    }
                }
            }
            format!(
                "；收敛门槛来源：工程 {}（{}），配置阈值 {tolerance:.1e} 仅用于未覆盖的方程",
                criteria.source,
                criteria.describe()
            )
        }
        None => {
            if max > tolerance {
                violations.push(format!("最大残差 {max:.2e}>{tolerance:.1e}"));
            }
            format!("；收敛门槛来源：配置阈值 {tolerance:.1e}（未找到工程 criterion，属兜底判定）")
        }
    };
    let mut ok = violations.is_empty();
    let mut drift_note = String::new();
    if let Some((change, steps, first, last)) = residual_drift(&records) {
        if !ok && change < 0.2 {
            drift_note = format!(
                "；残差处于平台期：末 {steps} 步仅下降 {:.1}%（{first:.2e}→{last:.2e}），\
                 属假收敛/停滞，建议检查松弛因子、网格质量或继续迭代",
                change * 100.0
            );
        }
    }
    let mut field_detail = String::new();
    if ok {
        match final_field(dir) {
            Ok((iteration, path))
                if records.iter().all(|record| record.iter == Some(iteration)) =>
            {
                field_detail = format!("；非初始化末场：{}（迭代 {}）", path.display(), iteration);
            }
            Ok((iteration, _)) => {
                ok = false;
                field_detail = format!("；残差与末场迭代 {iteration} 不一致，不能确认本轮结果");
            }
            Err(error) => {
                ok = false;
                field_detail = format!("；末场核验失败：{error:#}");
            }
        }
    }
    SolveCheck {
        ok,
        detail: format!(
            "检查 {} 个残差来源{source_note}；最大残差 {max:.2e}：{summary}{threshold_note}{drift_note}{field_detail} → {}",
            records.len(),
            if ok {
                "残差及末场文件检查通过（守恒与物理精度另行验收）"
            } else {
                "未达到收敛门槛"
            }
        ),
    }
}

/// GUI 将末场放在 QFX 旁，监测量和核心 CASE 则写入同名前缀的 *_data。
/// 已有离线运行或旧 core 时不混用；同目录多个 QFX 时拒绝猜测。
fn gui_output(dir: &Path) -> Option<PathBuf> {
    if dir.join("active_run.json").exists() || dir.join("run.json").exists()
        || dir.join(adapters::CORE_SUBDIR).is_dir() {
        return None;
    }
    let qfx = crate::run_store::input_for_run(dir).ok()?;
    let stem = qfx.file_stem()?.to_str()?;
    let output = dir.join(format!("{stem}_data"));
    if !output.is_dir() { return None; }
    Some(output)
}

fn monitor_dir(dir: &Path) -> PathBuf {
    gui_output(dir).map(|path| path.join("monitor")).unwrap_or_else(|| result_data_dir(dir))
}

/// 检查 GUI 任务的完成证据。启动请求返回成功、旧日志或初始化 DAT 均不能作为验收。
pub(super) fn verification_memory(dir: &Path) -> Result<PathBuf> {
    let Some(output) = gui_output(dir) else {
        return adapters::resolve_core_memory(&dir.join(adapters::CORE_SUBDIR).join("case"))
            .context("运行目录内缺少核心 CASE 文件，请重新执行前处理");
    };
    let qfx = crate::run_store::input_for_run(dir)?;
    let stem = qfx.file_stem().and_then(|s| s.to_str()).context("GUI 工程名无效")?;
    let log = output.join("solver.log");
    let memory = output.join("tmp").join(format!("{stem}.memory"));
    let (_, dat) = final_field(dir)?;
    let base = dir.canonicalize()?;
    for p in [&memory, &dat, &qfx, &log, &output.join("monitor")] {
        if !p.canonicalize().is_ok_and(|resolved| resolved.starts_with(&base)) {
            bail!("GUI 证据缺失或不在当前运行目录：{}", p.display());
        }
    }
    let text = read_log_tail(&log, 1024 * 1024)?;
    let last = text.lines().rev().map(str::trim).find(|s| !s.is_empty());
    if last != Some("solver finished, code = 0") {
        bail!("GUI 求解尚未成功结束，未通过末场验收：{}", log.display());
    }
    let saved = text.lines().rev()
        .find_map(|s| s.trim().strip_prefix("Save data to:"))
        .context("GUI 日志缺少本次完整末场的保存记录")?;
    let target = dir.join(saved.trim());
    if !dat.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&format!("{stem}-")))
        || target.canonicalize()? != dat.canonicalize()?
        || !memory.is_file() || memory.metadata()?.len() == 0
        || dat.metadata()?.modified()? < memory.metadata()?.modified()?
    {
        bail!("GUI 末场文件与当前工程或本次求解记录不一致");
    }
    Ok(memory)
}

pub(in crate::tools) fn result_data_dir(dir: &Path) -> PathBuf {
    let data = dir.join(adapters::CORE_SUBDIR).join("data");
    if data.is_dir() {
        data
    } else {
        dir.to_path_buf()
    }
}

/// 只有残差、末场迭代和官方独立回读均通过，才允许归档与完成标记。
pub(in crate::tools) fn validate_final_field(ctx: &mut ToolCtx, dir: &Path, check: &mut SolveCheck, outcome: &mut super::super::outcome::ToolOutcome) {
    if !check.ok {
        return;
    }
    let result = final_field(dir).and_then(|(_, path)| check_artifact(ctx, dir, &path, "field", 3, outcome));
    match result {
        Ok(report) => {
            check.detail.push_str(&format!(
                "；官方 API 场回读通过：{} 个网格区",
                report["zones"].as_array().map_or(0, Vec::len)
            ));
            let limits = &report["native_residual_limits"];
            for series in read_residuals(&monitor_dir(dir)) {
                let region = series.file.strip_suffix("-Residual.dat").unwrap_or("");
                for (name, value) in series.values {
                    if let Some(limit) = limits
                        .get(region)
                        .and_then(|r| r.get(&name))
                        .and_then(Value::as_f64)
                    {
                        if value > limit {
                            check.ok = false;
                            check.detail.push_str(&format!(
                                "；工程实际门槛未满足：{region}/{name}={value:.3e} > {limit:.3e}"
                            ));
                        }
                    }
                }
            }
            check
                .detail
                .push_str(&format!("；工程实际逐方程门槛：{limits}"));
        }
        Err(error) => {
            check.ok = false;
            check
                .detail
                .push_str(&format!("；末场独立回读未通过：{error:#}"));
        }
    }
}

/// 仅接受同一数据目录下唯一的最新非初始化 DAT；禁止用残差表或初始场代替结果。
pub(in crate::tools) fn final_field(dir: &Path) -> Result<(u64, PathBuf)> {
    let data = result_data_dir(dir);
    let mut fields = std::fs::read_dir(&data)?
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| {
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dat"))
            {
                return None;
            }
            let iteration = path
                .file_stem()?
                .to_str()?
                .rsplit('-')
                .next()?
                .parse::<u64>()
                .ok()?;
            if iteration == 0 || path.metadata().ok()?.len() == 0 {
                return None;
            }
            Some((iteration, path))
        })
        .collect::<Vec<_>>();
    fields.sort_by_key(|field| field.0);
    let field = fields
        .pop()
        .context("缺少非初始化、非空的最终流场 <case>-<迭代>.dat")?;
    if fields.last().is_some_and(|other| other.0 == field.0) {
        bail!("存在同迭代的多个流场，来源不明确，请在隔离运行目录中重算");
    }
    Ok(field)
}

/// 回读已有解析结果用于结构化展示，不参与残差或阶段通过条件。
pub(super) fn record_solve_evidence(
    ctx: &ToolCtx, dir: &Path, before: &crate::validation::Snapshot,
    check: &SolveCheck, outcome: &mut super::super::outcome::ToolOutcome,
) {
    let root = crate::tools::common::paths::case_root(ctx);
    let data = result_data_dir(dir);
    let records = read_residuals(&data);
    if !records.is_empty() {
        let residuals = records.iter().map(|series| {
            let mut row = serde_json::Map::new();
            row.insert("file".into(), serde_json::json!(series.file));
            if let Some(iteration) = series.iter {
                row.insert("iteration".into(), serde_json::json!(iteration));
            }
            let values = series.values.iter().map(|(name, value)| {
                let value = if value.is_finite() { serde_json::json!(value) }
                    else if value.is_nan() { serde_json::json!("NaN/invalid") }
                    else if value.is_sign_positive() { serde_json::json!("Infinity") }
                    else { serde_json::json!("-Infinity") };
                (name.clone(), value)
            }).collect::<serde_json::Map<_, _>>();
            if !values.is_empty() { row.insert("values".into(), Value::Object(values)); }
            let path = data.join(&series.file);
            let fresh = crate::validation::changed(&path, before).unwrap_or(false);
            outcome.artifact(&root, &path, "residual", Some(Stage::Solve), fresh, None);
            Value::Object(row)
        }).collect::<Vec<_>>();
        outcome.metrics.insert("residuals".into(), Value::Array(residuals));
    }
    if let Ok((iteration, path)) = final_field(dir) {
        outcome.metrics.insert("field_iteration".into(), serde_json::json!(iteration));
        let fresh = crate::validation::changed(&path, before).unwrap_or(false);
        outcome.artifact(&root, &path, "field", Some(Stage::Solve), fresh, None);
    }
    let tolerance = ctx.cfg.qflux.residual_tolerance;
    let tolerance = if tolerance.is_finite() { serde_json::json!(tolerance) }
        else { serde_json::json!(format!("{tolerance:?}")) };
    outcome.metrics.insert("residual_tolerance".into(), tolerance);
    outcome.metrics.insert("solve_check".into(), serde_json::json!({"passed":check.ok,"detail":check.detail}));
}
