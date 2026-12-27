//! 监测表按 QFLUX 实际区域名匹配，不能假定区域总叫 region-00。
//! 只读表头和末段；绝不把三维场当监测表扫描。
use super::*;
use crate::task_view::{public_label, MonitorWindow};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Seek, SeekFrom};

#[derive(Copy, Clone, PartialEq)]
pub(super) enum Tables {
    Progress,
    Final,
    All,
}

fn normalize_metric_key(key: &str) -> String {
    if key.eq_ignore_ascii_case("minsicn") || key.eq_ignore_ascii_case("min_sicn") {
        "minSICN".into()
    } else {
        key.to_string()
    }
}

fn timing(key: &str) -> bool {
    ["walltime", "lefttime", "time"]
        .iter()
        .any(|t| key.eq_ignore_ascii_case(t))
}

pub(super) fn peak(rows: &[Value]) -> Option<f64> {
    rows.iter()
        .filter_map(|r| r["values"].as_object())
        .flatten()
        .filter(|(k, _)| !timing(k))
        .filter_map(|(_, v)| v.as_f64())
        .reduce(f64::max)
}

struct Tail {
    keys: Vec<String>,
    // 最新行在前，保留无效行的位置；不能跨缺口计算波动。
    rows: Vec<Option<(u64, Vec<f64>)>>,
}

fn tail(path: &Path) -> Result<Tail> {
    let mut f = File::open(path)?;
    let size = f.metadata()?.len();
    let mut head = vec![0; size.min(8192) as usize];
    f.read_exact(&mut head)?;
    let text = String::from_utf8_lossy(&head);
    let header = text
        .split_terminator('\n')
        .find(|l| l.split_whitespace().next() == Some("#iter"))
        .context("缺少迭代表头")?;
    let keys: Vec<_> = header
        .split_whitespace()
        .skip(1)
        .map(normalize_metric_key)
        .collect();
    ensure!(
        !keys.is_empty() && keys.iter().collect::<BTreeSet<_>>().len() == keys.len(),
        "表头为空或列名重复"
    );
    let offset = size.saturating_sub(32768);
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::new();
    f.take(size - offset).read_to_end(&mut buf)?;
    let content = String::from_utf8_lossy(&buf);
    let content = if offset > 0 {
        content.split_once('\n').map_or("", |(_, s)| s)
    } else {
        &content
    };
    let parse = |line: &str| {
        let mut words = line.split_whitespace();
        let step = words.next()?.parse::<u64>().ok()?;
        let values = words
            .map(str::parse::<f64>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        (values.len() == keys.len() && values.iter().all(|v| v.is_finite()))
            .then_some((step, values))
    };
    // 未换行的尾段不构成一步。已换行但非法的末行必须保留空位，不能向前回退签收。
    let complete = content.rsplit_once('\n').map_or("", |(s, _)| s);
    let rows = complete
        .lines()
        .rev()
        .filter(|line| !line.trim().is_empty())
        .take(10)
        .map(parse)
        .collect();
    Ok(Tail { keys, rows })
}

fn monitor(path: &Path, mode: Tables) -> Result<Value> {
    let t = tail(path)?;
    let (iter, values) = if mode == Tables::Final {
        t.rows.first().and_then(Option::as_ref)
    } else {
        t.rows.iter().flatten().next()
    }
    .context("无完整有效行")?;
    let fields: BTreeMap<_, _> = t.keys.iter().zip(values).collect();
    if mode != Tables::All {
        ensure!(
            fields.keys().any(|k| !timing(k)) && fields.iter().all(|(k, v)| timing(k) || **v >= 0.),
            "残差缺失或为负"
        );
    }
    Ok(json!({"file":path.file_name().and_then(|v|v.to_str()),"iteration":iter,"values":fields}))
}

/// 同区域的其他监测量只按已发现的残差前缀识别。旧 region-* 仍可单独查询。
fn files(dir: &Path, mode: Tables) -> Result<Vec<(String, bool)>> {
    const SUFFIX: &str = "-residual.dat";
    let mut names = Vec::new();
    let mut prefixes = BTreeSet::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let lower = name.to_ascii_lowercase();
        let Some(stem) = lower.strip_suffix(".dat") else {
            continue;
        };
        let Some((_, suffix)) = stem.rsplit_once('-') else {
            continue;
        };
        // 同时排除重组场和各 MPI 分片（如 case-00087_0.dat）。
        if suffix.is_empty() || suffix.bytes().all(|b| b.is_ascii_digit() || b == b'_') {
            continue;
        }
        let residual = lower.strip_suffix(SUFFIX).filter(|s| !s.is_empty());
        if let Some(zone) = residual {
            prefixes.insert(zone.to_string());
        }
        if residual.is_some() || mode == Tables::All {
            names.push((name, residual.is_some()));
        }
    }
    names.retain(|(name, residual)| {
        if *residual {
            return true;
        }
        let lower = name.to_ascii_lowercase();
        lower.starts_with("region-")
            || lower
                .match_indices('-')
                .any(|(i, _)| prefixes.contains(&lower[..i]))
    });
    names.sort();
    Ok(names)
}

/// Unlike the live dashboard, a signed analysis must never skip a bad last row.
pub(crate) fn final_tables(dir: &Path) -> Result<Value> {
    let mut rows = Vec::new();
    for (name, residual) in files(dir, Tables::All)? {
        if residual {
            continue;
        }
        let path = dir.join(&name);
        ensure!(path.symlink_metadata()?.is_file(), "非本机监测表");
        let t = tail(&path)?;
        let (step, values) = t
            .rows
            .first()
            .and_then(Option::as_ref)
            .context("末行监测损坏")?;
        let fields: BTreeMap<_, _> = t.keys.iter().zip(values).collect();
        rows.push(json!({"file":name,"iteration":step,"values":fields}));
    }
    Ok(Value::Array(rows))
}

pub(super) fn monitors(dir: &Path, mode: Tables) -> Result<Value> {
    let mut rows = vec![];
    for (name, residual) in files(dir, mode)? {
        let p = dir.join(&name);
        let r = p
            .symlink_metadata()
            .ok()
            .filter(|m| m.is_file())
            .and_then(|_| monitor(&p, mode).ok());
        if let Some(row) = r {
            rows.push(row);
        } else if residual && mode != Tables::All {
            // 即使其余区域都有有效数据，也不能跳过坏表来签收末场。
            rows.push(json!({"file":name,"iteration":null,"values":{},"incomplete":true}));
        }
    }
    Ok(Value::Array(rows))
}

/// 仅作观察：同末步、连续十行、无缺值且均值不接近零。绝不从波动值推定精度。
pub(super) fn windows(dir: &Path, step: u64) -> Vec<MonitorWindow> {
    let Ok(files) = files(dir, Tables::All) else {
        return vec![];
    };
    files
        .into_iter()
        .filter(|(name, residual)| !residual && public_label(name))
        .take(64)
        .filter_map(|(file, _)| {
            let p = dir.join(&file);
            if !p.symlink_metadata().ok()?.is_file() {
                return None;
            }
            let t = tail(&p).ok()?;
            let column = ["total_p", "p", "Total.z", "massFlowRate"]
                .into_iter()
                .find(|&s| t.keys.iter().any(|k| k == s))?;
            let index = t.keys.iter().position(|k| k == column)?;
            let mut values = [0.; 10];
            for (i, x) in values.iter_mut().enumerate() {
                let (n, v) = t.rows.get(i)?.as_ref()?;
                if *n != step.checked_sub(i as u64)? {
                    return None;
                }
                *x = v[index];
            }
            let mean = values.iter().sum::<f64>() / 10.;
            let lo = values.into_iter().reduce(f64::min)?;
            let hi = values.into_iter().reduce(f64::max)?;
            if !mean.is_finite() || mean.abs() <= 1e-12 * lo.abs().max(hi.abs()).max(1.) {
                return None;
            }
            let span_pct = 100. * (hi - lo) / mean.abs();
            span_pct.is_finite().then_some(MonitorWindow {
                file,
                column,
                last: values[0],
                span_pct,
            })
        })
        .take(8)
        .collect()
}
