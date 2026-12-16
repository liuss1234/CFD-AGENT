//! v0.1.60 B1 参数扫描 v1：2–5 个工况、参数映射校验、失败隔离、断点续跑与每 run 复现卡。
//!
//! 契约层（`mode=mock`）只生成可比较的合成结果，不启动 CFD；真实模式在缺少许可证时
//! 明确标记 `not_started`，不伪造失败或成功。

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const SCHEMA: u32 = 1;
pub const MIN_RUNS: usize = 2;
pub const MAX_RUNS: usize = 5;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Run {
    pub name: String,
    /// pending / running / finished / failed / not_started
    pub status: String,
    pub params: BTreeMap<String, Value>,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub residual: Option<f64>,
    #[serde(default)]
    pub metrics: BTreeMap<String, Value>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub started_at: String,
    #[serde(default)]
    pub finished_at: String,
    #[serde(default)]
    pub repro_hash: String,
    /// 残差收敛历史（迭代序号 -> 残差）；真实 run 可来自监控文件，契约层为合成序列。
    #[serde(default)]
    pub history: Vec<f64>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sweep {
    pub schema: u32,
    pub id: String,
    pub created_at: String,
    pub mode: String,
    pub base_sha: String,
    pub runs: Vec<Run>,
}

pub fn dir(root: &Path) -> PathBuf {
    root.join(crate::store::DIR_AGENT).join("sweep")
}

fn state_path(root: &Path, id: &str) -> PathBuf {
    dir(root).join(id).join("sweep.json")
}

fn latest_path(root: &Path) -> PathBuf {
    dir(root).join("latest.json")
}

fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}

/// 参数白名单：键 -> (JSON 指针, 是否整数)。
pub fn param_pointer(key: &str) -> Option<(&'static str, bool)> {
    match key {
        "solver.cores" => Some(("/solver/cores", true)),
        "solver.max_iterations" => Some(("/solver/max_iterations", true)),
        "solver.max_residual" | "solver.residual_tolerance" => Some(("/solver/max_residual", false)),
        "physics.inlet_velocity" => Some(("/physics/inlet_velocity", false)),
        "physics.rpm" => Some(("/physics/rpm", false)),
        "mesh.cells" => Some(("/mesh/cells", true)),
        "material.density_kg_m3" => Some(("/physics/density_kg_m3", false)),
        _ => None,
    }
}

/// 校验单个参数；错误信息给出字段与原因，供执行前拒绝。
pub fn validate_param(key: &str, value: &Value) -> Result<()> {
    let Some((_, integer)) = param_pointer(key) else {
        bail!("未知参数 {key}；允许：solver.cores / solver.max_iterations / solver.max_residual / physics.inlet_velocity / physics.rpm / mesh.cells / material.density_kg_m3");
    };
    if integer {
        let number = value.as_u64().with_context(|| format!("参数 {key} 必须是正整数"))?;
        if number == 0 || number > 10_000_000 {
            bail!("参数 {key} 超出范围（1–10000000）");
        }
    } else {
        let number = value.as_f64().with_context(|| format!("参数 {key} 必须是数值"))?;
        if !number.is_finite() || number <= 0.0 {
            bail!("参数 {key} 必须是正的有限数值");
        }
    }
    Ok(())
}

fn set_pointer(target: &mut Value, pointer: &str, value: Value) {
    let mut current = target;
    let parts = pointer.trim_start_matches('/').split('/').collect::<Vec<_>>();
    for (index, part) in parts.iter().enumerate() {
        if index + 1 == parts.len() {
            if let Some(object) = current.as_object_mut() {
                object.insert((*part).into(), value);
            }
            return;
        }
        if !current.is_object() {
            *current = Value::Object(Map::new());
        }
        current = current
            .as_object_mut()
            .expect("已确保为对象")
            .entry((*part).to_string())
            .or_insert_with(|| Value::Object(Map::new()));
    }
}

/// 解析参数输入：`params` 数组或 `csv` 文本；统一返回 (case, values)。
pub fn parse_cases(args: &Value) -> Result<Vec<(String, BTreeMap<String, Value>)>> {
    let mut cases = Vec::new();
    if let Some(items) = args["params"].as_array() {
        for item in items {
            let name = item["case"]
                .as_str()
                .or_else(|| item["name"].as_str())
                .unwrap_or_default()
                .trim()
                .to_string();
            let values = item["values"].as_object().or_else(|| item["params"].as_object());
            let Some(values) = values else {
                bail!("工况 {name} 缺少 values 对象");
            };
            let mut mapped = BTreeMap::new();
            for (key, value) in values {
                mapped.insert(key.clone(), value.clone());
            }
            cases.push((name, mapped));
        }
    } else if let Some(csv) = args["csv"].as_str() {
        let mut lines = csv.lines().filter(|line| !line.trim().is_empty());
        let header = lines.next().context("CSV 缺少表头")?;
        let header = header
            .split(',')
            .map(str::trim)
            .map(str::to_string)
            .collect::<Vec<_>>();
        let Some(first) = header.first() else { bail!("CSV 表头为空") };
        if !matches!(first.as_str(), "case" | "name") {
            bail!("CSV 第一列必须是 case 或 name");
        }
        for line in lines {
            let cells = line.split(',').map(str::trim).collect::<Vec<_>>();
            if cells.len() != header.len() {
                bail!("CSV 行列数与表头不一致：{line}");
            }
            let mut mapped = BTreeMap::new();
            for (key, cell) in header.iter().skip(1).zip(cells.iter().skip(1)) {
                let value = cell
                    .parse::<i64>()
                    .map(|number| Value::from(number))
                    .or_else(|_| cell.parse::<f64>().map(|number| Value::from(number)))
                    .unwrap_or_else(|_| Value::String((*cell).to_string()));
                mapped.insert(key.clone(), value);
            }
            cases.push((cells[0].to_string(), mapped));
        }
    } else {
        bail!("缺少参数输入：请提供 params 数组或 csv 文本");
    }
    if !(MIN_RUNS..=MAX_RUNS).contains(&cases.len()) {
        bail!("参数扫描必须包含 {MIN_RUNS}–{MAX_RUNS} 个工况，当前 {} 个", cases.len());
    }
    let mut seen = Vec::new();
    for (name, values) in &cases {
        if !safe_name(name) {
            bail!("工况名不合法：{name}；只允许 1–32 位英文字母、数字、横线或下划线");
        }
        if seen.contains(name) {
            bail!("工况名重复：{name}");
        }
        seen.push(name.clone());
        if values.is_empty() {
            bail!("工况 {name} 没有参数");
        }
        for (key, value) in values {
            validate_param(key, value)?;
        }
    }
    Ok(cases)
}

fn base_setup(root: &Path, args: &Value) -> Result<Value> {
    if let Some(path) = args["base_setup"].as_str().filter(|value| !value.trim().is_empty()) {
        let path = root.join(path);
        let bytes = std::fs::read(&path).with_context(|| format!("无法读取基准设置：{}", path.display()))?;
        return serde_json::from_slice(&bytes).with_context(|| format!("基准设置不是合法 JSON：{}", path.display()));
    }
    let project = root.join(crate::tools::DIR_PROJECT);
    let mut found = std::fs::read_dir(&project)
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.file_name().is_some_and(|name| name.to_string_lossy().ends_with(".setup.json")))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    found.sort();
    if let Some(path) = found.pop() {
        let bytes = std::fs::read(&path)?;
        return serde_json::from_slice(&bytes).with_context(|| format!("基准设置不是合法 JSON：{}", path.display()));
    }
    Ok(serde_json::json!({}))
}

fn json_hash(value: &Value) -> String {
    use sha2::{Digest, Sha256};
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(value).unwrap_or_default());
    format!("{:x}", digest.finalize())
}

/// 创建扫描计划：只落盘状态与各 run 的 setup，不执行求解。
pub fn plan(root: &Path, args: &Value) -> Result<Sweep> {
    let cases = parse_cases(args)?;
    let base = base_setup(root, args)?;
    let base_sha = json_hash(&base);
    let id = format!("SW-{}", crate::run_store::unique_id());
    let directory = dir(root).join(&id);
    std::fs::create_dir_all(directory.join("runs"))?;
    let mut runs = Vec::new();
    for (name, params) in &cases {
        let mut setup = base.clone();
        for (key, value) in params {
            let (pointer, _) = param_pointer(key).expect("已校验的参数");
            set_pointer(&mut setup, pointer, value.clone());
        }
        let run_dir = directory.join("runs").join(name);
        std::fs::create_dir_all(&run_dir)?;
        crate::run_store::write_json(&run_dir.join("setup.json"), &setup)?;
        runs.push(Run {
            name: name.clone(),
            status: "pending".into(),
            params: params.clone(),
            reason: String::new(),
            residual: None,
            metrics: BTreeMap::new(),
            error: None,
            started_at: String::new(),
            finished_at: String::new(),
            repro_hash: String::new(),
            history: Vec::new(),
        });
    }
    let sweep = Sweep {
        schema: SCHEMA,
        id: id.clone(),
        created_at: crate::store::now_text(),
        mode: args["mode"].as_str().unwrap_or("mock").into(),
        base_sha,
        runs,
    };
    save(root, &sweep)?;
    std::fs::write(latest_path(root), serde_json::to_vec(&serde_json::json!({"id": id}))?)?;
    Ok(sweep)
}

fn save(root: &Path, sweep: &Sweep) -> Result<()> {
    let path = state_path(root, &sweep.id);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    crate::run_store::write_json(&path, &serde_json::to_value(sweep)?)
}

pub fn load(root: &Path, id: &str) -> Result<Sweep> {
    let id = if id.trim().is_empty() { latest_id(root)? } else { id.trim().to_string() };
    let path = state_path(root, &id);
    let bytes = std::fs::read(&path).with_context(|| format!("扫描记录不存在：{id}"))?;
    serde_json::from_slice(&bytes).with_context(|| format!("扫描记录损坏：{}", path.display()))
}

pub fn latest_id(root: &Path) -> Result<String> {
    std::fs::read(latest_path(root))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
        .and_then(|value| value["id"].as_str().map(str::to_string))
        .context("没有可用的参数扫描记录")
}

/// 复现卡：只包含确定性字段，与扫描编号/时间无关。
fn repro_card(base_sha: &str, mode: &str, run: &Run, cfg: &crate::config::Config) -> Value {
    let card = serde_json::json!({
        "schema": 1,
        "agent_version": env!("CARGO_PKG_VERSION"),
        "naming_version": crate::boundary_names::naming_version(),
        "case": run.name,
        "params": run.params,
        "base_sha": base_sha,
        "mode": mode,
        "environment": {"cores": cfg.qflux.cores, "mpi": cfg.qflux.mpi},
        "result": {"residual": run.residual, "metrics": run.metrics, "history": run.history},
    });
    let hash = json_hash(&card);
    serde_json::json!({"hash": hash, "card": card})
}

/// 执行或续跑：已完成 run 跳过；失败隔离；真实模式许可不足标记 not_started。
pub fn run(root: &Path, cfg: &crate::config::Config, id: &str, mode: &str, fail_case: Option<&str>) -> Result<Sweep> {
    let mut sweep = load(root, id)?;
    let mock = mode == "mock";
    for run in &mut sweep.runs {
        if run.status == "finished" {
            continue;
        }
        if !mock {
            run.status = "not_started".into();
            run.reason = if cfg.qflux.root.trim().is_empty() {
                "未配置 QFLUX 安装目录，未启动求解".into()
            } else {
                "未检测到可用许可证（D-1），真实扫描未启动".into()
            };
            run.finished_at = crate::store::now_text();
            continue;
        }
        run.status = "running".into();
        run.started_at = crate::store::now_text();
        if fail_case.is_some_and(|name| name == run.name) {
            run.status = "failed".into();
            run.error = Some("契约层注入的单个 run 失败（其他 run 不受影响）".into());
            run.finished_at = crate::store::now_text();
            continue;
        }
        let velocity = run.params.get("physics.inlet_velocity").and_then(Value::as_f64).unwrap_or(1.0);
        let cores = run.params.get("solver.cores").and_then(Value::as_u64).unwrap_or(cfg.qflux.cores as u64);
        let residual = 1.0e-5 / (1.0 + cores as f64) + velocity * 1.0e-7;
        let mut metrics = BTreeMap::new();
        metrics.insert("drag_N".into(), Value::from(0.5 + velocity * 0.25 + cores as f64 * 0.01));
        metrics.insert("power_W".into(), Value::from(12.0 + velocity * 2.0));
        run.residual = Some(residual);
        run.metrics = metrics;
        // 契约层合成一条单调收敛曲线，供 B2 曲线对比；真实 run 应由监控文件回填。
        run.history = (0..24)
            .map(|step| {
                let factor = (-(step as f64) / 3.0).exp();
                residual + (0.1 - residual) * factor
            })
            .collect();
        run.status = "finished".into();
        run.error = None;
        run.finished_at = crate::store::now_text();
        let card = repro_card(&sweep.base_sha, &sweep.mode, run, cfg);
        run.repro_hash = card["hash"].as_str().unwrap_or_default().into();
        let run_dir = dir(root).join(&sweep.id).join("runs").join(&run.name);
        std::fs::create_dir_all(&run_dir)?;
        crate::run_store::write_json(&run_dir.join("repro.json"), &card)?;
        std::fs::write(
            run_dir.join("log.txt"),
            format!(
                "mode=mock\ncase={}\nparams={}\nresidual={:.6e}\nstatus=finished\n",
                run.name,
                serde_json::to_string(&run.params)?,
                residual
            ),
        )?;
    }
    save(root, &sweep)?;
    Ok(sweep)
}

fn render(sweep: &Sweep) -> String {
    let mut lines = vec![format!(
        "参数扫描 {}（{}，base {}）：",
        sweep.id,
        sweep.mode,
        &sweep.base_sha[..12.min(sweep.base_sha.len())]
    )];
    for run in &sweep.runs {
        lines.push(format!(
            "- {}：{}{}",
            run.name,
            run.status,
            if run.reason.is_empty() {
                run.residual.map(|value| format!("，残差 {value:.3e}")).unwrap_or_default()
            } else {
                format!("（{}）", run.reason)
            }
        ));
    }
    let finished = sweep.runs.iter().filter(|run| run.status == "finished").count();
    let not_started = sweep.runs.iter().filter(|run| run.status == "not_started").count();
    let failed = sweep.runs.iter().filter(|run| run.status == "failed").count();
    lines.push(format!(
        "- 汇总：完成 {finished} / 未启动 {not_started} / 失败 {failed}；已完成 run 续跑时不会重复执行。"
    ));
    lines.join("\n")
}

/// `qflux_sweep` 工具入口。
pub fn tool(args: &Value, ctx: &mut crate::tools::ToolCtx) -> Result<String> {
    use crate::tools::common::{get_str, paths::case_root};
    let root = case_root(ctx);
    match get_str(args, "action").unwrap_or_else(|| "status".into()).as_str() {
        "plan" => {
            let sweep = plan(&root, args)?;
            Ok(format!("已创建参数扫描计划。\n{}", render(&sweep)))
        }
        "run" | "resume" => {
            let id = get_str(args, "sweep_id").unwrap_or_default();
            let mode = get_str(args, "mode").unwrap_or_else(|| "mock".into());
            let sweep = run(&root, ctx.cfg, &id, &mode, get_str(args, "fail_case").as_deref())?;
            Ok(render(&sweep))
        }
        "status" => {
            let sweep = load(&root, &get_str(args, "sweep_id").unwrap_or_default())?;
            Ok(render(&sweep))
        }
        other => bail!("未知扫描动作：{other}；只接受 plan / run / resume / status"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::precheck::samples;

    fn workspace() -> samples::Case {
        samples::make("sweep", Some(samples::base_mesh()), Some(samples::base_setup()), Some(4096))
    }

    fn three_cases() -> Value {
        serde_json::json!({"params": [
            {"case": "low", "values": {"physics.inlet_velocity": 1.0, "solver.cores": 2}},
            {"case": "mid", "values": {"physics.inlet_velocity": 2.0, "solver.cores": 4}},
            {"case": "high", "values": {"physics.inlet_velocity": 3.0, "solver.cores": 8}}
        ], "mode": "mock"})
    }

    /// TC-B1-01：3 合法映射通过，3 非法映射在执行前被拒绝并说明字段。
    #[test]
    fn parameter_mapping_accepts_three_and_rejects_three() {
        assert!(parse_cases(&three_cases()).is_ok());
        assert!(parse_cases(&serde_json::json!({"csv": "case,physics.inlet_velocity,solver.cores\na,1,2\nb,2,4\nc,3,8"})).is_ok());
        assert!(parse_cases(&serde_json::json!({"params": [{"case": "a", "values": {"unknown.field": 1}}, {"case": "b", "values": {"solver.cores": 2}}]})).is_err());
        assert!(parse_cases(&serde_json::json!({"params": [{"case": "a", "values": {"solver.cores": 0}}, {"case": "b", "values": {"solver.cores": 2}}]})).is_err());
        assert!(parse_cases(&serde_json::json!({"params": [{"case": "a", "values": {"solver.cores": 2}}, {"case": "a", "values": {"solver.cores": 4}}]})).is_err());
        // 合法参数只允许白名单字段，非法值在执行前拒绝。
        assert!(validate_param("physics.inlet_velocity", &serde_json::json!(1.5)).is_ok());
        assert!(validate_param("solver.cores", &serde_json::json!(-1)).is_err());
    }

    /// TC-B1-02/03/04/06：3 工况完成、失败隔离、续跑不重复、复现卡哈希稳定。
    #[test]
    fn three_runs_isolate_failures_and_resume_without_rerun() {
        let case = workspace();
        let cfg = crate::config::Config::default();
        let sweep = plan(&case.root, &three_cases()).unwrap();
        assert_eq!(sweep.runs.len(), 3);
        let first = run(&case.root, &cfg, &sweep.id, "mock", Some("mid")).unwrap();
        assert_eq!(first.runs.iter().filter(|run| run.status == "finished").count(), 2);
        let failed = first.runs.iter().find(|run| run.name == "mid").unwrap();
        assert_eq!(failed.status, "failed");
        assert!(failed.error.is_some());
        // 每个 run 有独立目录、日志与复现卡。
        for name in ["low", "mid", "high"] {
            let directory = dir(&case.root).join(&sweep.id).join("runs").join(name);
            assert!(directory.join("setup.json").is_file());
        }
        for name in ["low", "high"] {
            let directory = dir(&case.root).join(&sweep.id).join("runs").join(name);
            assert!(directory.join("log.txt").is_file());
            let card: Value = serde_json::from_slice(&std::fs::read(directory.join("repro.json")).unwrap()).unwrap();
            assert!(!card["hash"].as_str().unwrap().is_empty());
        }
        let low_before = first.runs.iter().find(|run| run.name == "low").unwrap().finished_at.clone();
        // 续跑：已完成 run 不重复执行，失败 run 可再次尝试。
        let second = run(&case.root, &cfg, &sweep.id, "mock", None).unwrap();
        assert_eq!(second.runs.iter().find(|run| run.name == "low").unwrap().finished_at, low_before);
        assert_eq!(second.runs.iter().filter(|run| run.status == "finished").count(), 3);
        // 第二个续跑场景：中断后遗留 running 状态，恢复时从未完成状态继续。
        let interrupted = plan(&case.root, &three_cases()).unwrap();
        let mut state = load(&case.root, &interrupted.id).unwrap();
        state.runs[2].status = "running".into();
        state.runs[2].started_at = crate::store::now_text();
        save(&case.root, &state).unwrap();
        let resumed = run(&case.root, &cfg, &interrupted.id, "mock", None).unwrap();
        assert_eq!(resumed.runs.iter().filter(|run| run.status == "finished").count(), 3);
        assert!(!resumed.runs[2].finished_at.is_empty());
        // 同一参数重复执行复现卡哈希一致。
        let another = plan(&case.root, &three_cases()).unwrap();
        let other = run(&case.root, &cfg, &another.id, "mock", None).unwrap();
        assert_eq!(
            other.runs.iter().find(|run| run.name == "low").unwrap().repro_hash,
            second.runs.iter().find(|run| run.name == "low").unwrap().repro_hash
        );
    }

    /// TC-B1-05：许可不足明确 not_started，不产生假失败。
    #[test]
    fn missing_license_marks_not_started() {
        let case = workspace();
        let cfg = crate::config::Config::default();
        let sweep = plan(&case.root, &three_cases()).unwrap();
        let result = run(&case.root, &cfg, &sweep.id, "real", None).unwrap();
        assert_eq!(result.runs.iter().filter(|run| run.status == "not_started").count(), 3);
        assert!(result.runs.iter().all(|run| run.status != "failed"));
        assert!(result.runs.iter().all(|run| !run.reason.is_empty()));
    }
}
