//! Opt-in, input-bound acceptance *diagnostics*. Never change the solver stop rule.
use super::{real_path, sha256};
use anyhow::{ensure, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, fs, path::Path};

const POLICY: &str = "fan-policy.json";
const MAX_TABLE: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    kind: String,
    source_sha256: String,
    region: String,
    inlet_total: String,
    outlet_total: String,
    inlet_mass: String,
    outlet_mass: String,
    moment: String,
    axis: String,
    density_kg_m3: f64,
    fixed_outlet_m3_s: f64,
    max_iterations: u64,
    residual_limit: f64,
    window: usize,
    pressure_span_pct: f64,
    torque_span_pct: f64,
    flow_span_pct: f64,
    mass_error_pct: f64,
}

impl Policy {
    fn names(&self) -> [&str; 6] {
        [
            &self.inlet_total,
            &self.outlet_total,
            &self.inlet_mass,
            &self.outlet_mass,
            &self.moment,
            "Residual",
        ]
    }
    fn parse(bytes: &[u8], hash: &str) -> Result<Self> {
        let p: Self = serde_json::from_slice(bytes).context("风机诊断配置格式错误")?;
        ensure!(
            p.kind == "steady_fan_v1" && p.source_sha256 == hash && hash.len() == 64,
            "风机配置与 QFX 不匹配，重新独立回读后再绑定"
        );
        let mut seen = HashSet::new();
        for name in p.names().into_iter().chain([p.region.as_str()]) {
            ensure!(
                !name.is_empty()
                    && name.len() <= 72
                    && name
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                    && seen.insert(name.to_ascii_lowercase()),
                "监测名称无效或重复"
            );
        }
        ensure!(
            p.region.starts_with("region-")
                && matches!(p.axis.as_str(), "x" | "y" | "z")
                && (5..=100).contains(&p.window)
                && p.max_iterations >= 2 * p.window as u64
                && [
                    p.density_kg_m3,
                    p.fixed_outlet_m3_s,
                    p.fixed_outlet_m3_s * p.density_kg_m3,
                    p.residual_limit,
                    p.pressure_span_pct,
                    p.torque_span_pct,
                    p.flow_span_pct,
                    p.mass_error_pct
                ]
                .iter()
                .all(|v| v.is_finite() && *v > 0.0),
            "风机工况、窗口或诊断阈值无效"
        );
        Ok(p)
    }
    fn file(&self, name: &str) -> String {
        format!("{}-{name}.dat", self.region)
    }
}

fn regular(path: &Path, limit: u64) -> Result<()> {
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_file()
            && !meta.is_symlink()
            && (1..=limit).contains(&meta.len())
            && real_path(path)
                == real_path(path.parent().context("目录为空")?)
                    .join(path.file_name().context("文件名为空")?),
        "诊断文件不是有效的本地普通文件"
    );
    Ok(())
}

pub(super) fn prepare(path: &Path, hash: &str) -> Result<Option<Vec<u8>>> {
    let policy = path.with_extension("fan.json");
    match fs::symlink_metadata(&policy) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        other => {
            other?;
        }
    }
    regular(&policy, 16 * 1024)?;
    let bytes = fs::read(policy)?;
    Policy::parse(&bytes, hash)?;
    Ok(Some(bytes))
}

pub(super) fn freeze(dir: &Path, bytes: &[u8]) -> Result<String> {
    fs::write(dir.join(POLICY), bytes)?;
    Ok(format!("{:x}", Sha256::digest(bytes)))
}

fn policy(dir: &Path, state: &Value) -> Result<Policy> {
    let path = dir.join(POLICY);
    regular(&path, 16 * 1024)?;
    let bytes = fs::read(path)?;
    ensure!(
        state["fan_policy_sha256"] == format!("{:x}", Sha256::digest(&bytes)),
        "诊断配置指纹变化"
    );
    Policy::parse(&bytes, state["source_sha"].as_str().unwrap_or_default())
}

// Preserve a successful process/field even if an optional monitor is missing.
pub(super) fn seal(dir: &Path, state: &mut Value) {
    if !state["fan_policy_sha256"].is_string() {
        return;
    }
    let Ok(p) = policy(dir, state) else { return };
    let mut hashes = json!({});
    for name in p.names() {
        let path = dir.join(p.file(name));
        if let Ok(digest) = regular(&path, MAX_TABLE).and_then(|_| sha256(&path)) {
            hashes[name] = json!(digest);
        }
    }
    state["fan_monitor_sha256"] = hashes;
}

/// Read the exact bytes we fingerprint. The final newline is significant: a partial
/// write must not make the previous good step look like the end of the run.
fn series(dir: &Path, p: &Policy, s: &Value, name: &str, key: &str, step: u64) -> Result<Vec<f64>> {
    let path = dir.join(p.file(name));
    regular(&path, MAX_TABLE)?;
    let bytes = fs::read(path)?;
    if s["state"] == "finished" {
        ensure!(
            s["fan_monitor_sha256"][name] == format!("{:x}", Sha256::digest(&bytes)),
            "监测指纹不符"
        );
    }
    ensure!(bytes.ends_with(b"\n"), "监测表末行未写完");
    let text = std::str::from_utf8(&bytes)?;
    let fields: Vec<_> = text
        .lines()
        .take(12)
        .map(|l| l.split_whitespace())
        .find(|r| r.clone().next() == Some("#iter"))
        .context("缺少表头")?
        .skip(1)
        .collect();
    ensure!(
        !fields.is_empty() && fields.iter().collect::<HashSet<_>>().len() == fields.len(),
        "监测列重复"
    );
    let index = fields
        .iter()
        .position(|v| *v == key)
        .context("监测列不符")?;
    let mut result = Vec::with_capacity(2 * p.window);
    for (i, line) in text
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(2 * p.window)
        .enumerate()
    {
        let mut row = line.split_whitespace();
        ensure!(
            row.next().and_then(|v| v.parse::<u64>().ok()) == step.checked_sub(i as u64),
            "监测缺步或与末场不同步"
        );
        let v: Vec<f64> = row.map(str::parse).collect::<Result<_, _>>()?;
        ensure!(
            v.len() == fields.len() && v.iter().all(|x| x.is_finite()),
            "监测行无效"
        );
        if name == "Residual" {
            ensure!(
                ["continuity", "U.x", "U.y", "U.z", "k", "epsilon"]
                    .iter()
                    .all(|k| fields.contains(k)),
                "缺少三维 k-ε 残差列"
            );
            let mut max: f64 = 0.;
            for (k, x) in fields.iter().zip(v) {
                if !matches!(*k, "walltime" | "lefttime" | "time") {
                    ensure!(x >= 0., "残差为负");
                    max = max.max(x);
                }
            }
            result.push(max);
        } else {
            result.push(v[index]);
        }
    }
    ensure!(result.len() == 2 * p.window, "窗口不足");
    Ok(result)
}

#[derive(serde::Serialize)]
struct Metric {
    last: f64,
    mean: f64,
    prior_mean: f64,
    span_pct: f64,
    prior_span_pct: f64,
    drift_pct: f64,
    limit_pct: f64,
}
impl Metric {
    fn measure(values: &[f64], limit_pct: f64) -> Option<Self> {
        let stats = |v: &[f64]| {
            let avg = v.iter().sum::<f64>() / v.len() as f64;
            let lo = v.iter().copied().reduce(f64::min)?;
            let hi = v.iter().copied().reduce(f64::max)?;
            if !avg.is_finite() || avg.abs() <= 1e-12 * lo.abs().max(hi.abs()).max(1.) {
                return None;
            }
            let pct = (hi - lo) / avg.abs() * 100.;
            pct.is_finite().then_some((avg, pct))
        };
        let (now, prior) = values.split_at(values.len() / 2);
        let (mean, span_pct) = stats(now)?;
        let (prior_mean, prior_span_pct) = stats(prior)?;
        let drift_pct = (mean - prior_mean).abs() / mean.abs() * 100.;
        drift_pct.is_finite().then_some(Self {
            last: values[0],
            mean,
            prior_mean,
            span_pct,
            prior_span_pct,
            drift_pct,
            limit_pct,
        })
    }
    fn peak(&self) -> f64 {
        self.span_pct.max(self.prior_span_pct).max(self.drift_pct)
    }
    fn ok(&self) -> bool {
        self.peak() <= self.limit_pct
    }
}

fn note(status: &str, summary: &str, action: &str) -> Value {
    json!({"status":status,"summary":summary,"action":action,"auto_resubmit":false,"physical_acceptance":false})
}

fn evaluate(dir: &Path, s: &Value, p: &Policy, step: u64, verified: bool) -> Result<Value, String> {
    let read = |name: &str, key: &str, label: &str| {
        series(dir, p, s, name, key, step)
            .map_err(|_| format!("{label}：缺表、列名/指纹异常或末步不连续"))
    };
    let residual = read("Residual", "continuity", "残差")?;
    let pt1 = read(&p.inlet_total, "total_p", "入口总压")?;
    let pt2 = read(&p.outlet_total, "total_p", "出口总压")?;
    let tm = read(&p.moment, &format!("Total.{}", p.axis), "轴向扭矩")?;
    let mi = read(&p.inlet_mass, "massFlowRate", "入口质量流量")?;
    let mo = read(&p.outlet_mass, "massFlowRate", "出口质量流量")?;
    let rise = pt2.iter().zip(pt1).map(|(b, a)| b - a).collect::<Vec<_>>();
    let flow = mi.iter().map(|m| -m / p.density_kg_m3).collect::<Vec<_>>();
    let target = p.density_kg_m3 * p.fixed_outlet_m3_s;
    let mut mass: f64 = 0.;
    let mut imposed: f64 = 0.;
    for (&i, &o) in mi.iter().zip(&mo) {
        if i >= 0. || o <= 0. {
            return Err("流量方向不符：核对入口负、出口正及边界法向".into());
        }
        mass = mass.max((i + o).abs() / i.abs().max(o) * 100.);
        imposed = imposed.max((o - target).abs() / target * 100.);
    }
    if !mass.is_finite() || !imposed.is_finite() {
        return Err("质量误差无效".into());
    }
    let (Some(dp), Some(torque), Some(q)) = (
        Metric::measure(&rise, p.pressure_span_pct),
        Metric::measure(&tm, p.torque_span_pct),
        Metric::measure(&flow, p.flow_span_pct),
    ) else {
        return Ok(note(
            "indeterminate",
            "压升、流量或扭矩均值过小，不能按相对波动判稳",
            "核查单位和正负方向；按工程量级指定绝对容差后复核，不自动续算。",
        ));
    };
    let mut issues = Vec::new();
    if imposed > p.mass_error_pct {
        issues.push("指定出口偏差");
    }
    if mass > p.mass_error_pct {
        issues.push("质量不平衡");
    }
    if !q.ok() {
        issues.push("入口流量波动");
    }
    if !dp.ok() {
        issues.push("总压升波动");
    }
    if !torque.ok() {
        issues.push("扭矩波动");
    }
    let res_ok = residual[0] <= p.residual_limit;
    let flat = issues.is_empty();
    if !res_ok {
        issues.push("残差未达标");
    }
    let cap = step >= p.max_iterations;
    let (status, label, action) = if s["state"] != "finished" {
        (
            "monitoring",
            "求解中，仅观察",
            "等待原作业写入下一窗口，不停止、不重投。",
        )
    } else if !flat {
        let action = if imposed > p.mass_error_pct {
            "先核对 QFX 出口体积流量、密度与单位，检查监测面是否选错。"
        } else if mass > p.mass_error_pct || !q.ok() {
            "核查边界法向、接口配对与通量；先独立积分末场，不应仅放宽守恒门槛。"
        } else if !torque.ok() {
            "核对扭矩受力面、轴心和旋转参考系；持续振荡时评估瞬态方案。"
        } else {
            "核对两侧总压加权方式和出口回流；残差提前停止时，保留原案，在新副本只收紧停止条件。"
        };
        ("unstable", "监测未稳", action)
    } else if !res_ok {
        (
            "residual_not_met",
            "监测平稳，残差未达标",
            if cap {
                "已达步数上限。先查残差趋势与局部网格；若持续下降，经确认后在副本只增加步数。"
            } else {
                "未到步数上限，核查停止原因和各方程判据；不自动重投。"
            },
        )
    } else if !verified {
        (
            "needs_verification",
            "监测满足阈值，待核验工程与末场",
            "执行 qflux_job verify；核验前不签收。",
        )
    } else {
        (
            "stable",
            "监测与末步残差满足本次阈值",
            "独立回读末场，再比较网格加密结果。固定出口不是自由送风量，不能据此认定性能精度。",
        )
    };
    let summary=format!("{label} · 第 {step} 步 · 相邻两窗各 {} 步，窗内极差和均值漂移取最大：总压升 {:.4} Pa / {:.3}%（限 {}%），入口 {:.6} m³/s / {:.3}%（限 {}%），扭矩 {:.5e} N·m / {:.3}%（限 {}%），最大质量不平衡 {:.4}%（限 {}%）。末步残差 {:.3e} / {:.1e}。{}{}",p.window,dp.last,dp.peak(),dp.limit_pct,q.last,q.peak(),q.limit_pct,torque.last,torque.peak(),torque.limit_pct,mass,p.mass_error_pct,residual[0],p.residual_limit,if cap{"已达步数上限。"}else{""},issues.join("、"));
    let mut out = note(status, &summary, action);
    out["issues"] = json!(issues);
    out["metrics"] = json!({"step":step,"window":p.window,"pressure_rise_pa":dp,"torque_nm":torque,"inlet_m3_s":q,"mass_error_max_pct":mass,"mass_error_limit_pct":p.mass_error_pct,"outlet_setpoint_error_max_pct":imposed,"fixed_outlet_m3_s":p.fixed_outlet_m3_s,"max_residual":residual[0],"residual_limit":p.residual_limit,"iteration_cap_reached":cap});
    Ok(out)
}

pub(super) fn diagnose(dir: &Path, s: &Value, verified: bool) -> Option<Value> {
    if s.get("fan_policy_sha256").is_none() {
        // Never invent bindings from old monitor names. A moment table is only a hint.
        return (s["state"]=="finished" && monitors_have_moment(dir,s)).then(|| note("unbound","检测到力矩监测，缺少与原工程绑定的风机判据，不能判稳。","如为定常风机，请在副本中核对进出口总压、两端质量流量和转矩轴，提交前冻结诊断配置；不要用静压顶替总压。"));
    }
    let invalid = |why: &str| {
        Some(note(
            "invalid_evidence",
            why,
            "先核查原配置、监测列、连续步号、工程与末场指纹；保留原任务，不自动重投。",
        ))
    };
    let Ok(p) = policy(dir, s) else {
        return invalid("风机配置缺失、已改变或不匹配原始输入");
    };
    let active =
        matches!(s["state"].as_str(), Some("queued" | "running")) && s["warning"].is_null();
    if !active && s["state"] != "finished" {
        return invalid("原任务未成功结束或身份待核查");
    }
    if s["state"] == "finished" && s["exit"] != 0 {
        return invalid("缺少成功退出记录");
    }
    let wait = || {
        Some(note(
            "monitoring",
            "监测表尚未同步写完",
            "等待原作业写完同一步；若持续不同步，检查监测设置，不重复提交。",
        ))
    };
    let progress = s["progress"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let Some(step) = super::tasks::common_step(progress)
        .ok()
        .filter(|_| progress.len() == 1 && progress[0]["file"] == p.file("Residual"))
    else {
        return if active {
            wait()
        } else {
            invalid("区域或残差步号不匹配")
        };
    };
    if step > p.max_iterations || (!active && s["iteration"] != step) {
        return invalid("步数与工况或末场不符");
    }
    if step < 2 * p.window as u64 {
        return Some(note(
            "insufficient_history",
            &format!("仅 {step} 步，判稳至少需 {} 步", 2 * p.window),
            if active {
                "继续等待原作业。"
            } else {
                "保留原任务，检查过早退出原因，不能用单点代替两窗。"
            },
        ));
    }
    match evaluate(dir, s, &p, step, verified) {
        Ok(x) => Some(x),
        Err(_) if active => wait(),
        Err(e) => invalid(&e),
    }
}

fn monitors_have_moment(dir: &Path, s: &Value) -> bool {
    s["iteration"].as_u64().is_some_and(|n| {
        super::monitors::windows(dir, n)
            .iter()
            .any(|v| v.column.starts_with("Total."))
    })
}

pub(super) fn conflict() -> Value {
    note(
        "invalid_evidence",
        "工程、残差或末场未通过同作业核验，不能判稳",
        "核查原文件及步号，不自动重投。",
    )
}
