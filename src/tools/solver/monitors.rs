//! 只为固定动作创建的单区工程汇总同一末步的四个边界监测值，不参与求解验收。
//! 监测量缺失、来源不明或时间步错位时不输出数字，避免用旧文件补齐新工况。
use serde_json::Value;
use std::path::Path;

/// 监控表可能很大。只读表头和末行，列名、步号和数值必须逐项匹配。
fn last_value(path: &Path, column: &str, iteration: u64) -> Option<f64> {
    use std::io::Read;
    let mut head = [0u8; 256];
    let n = std::fs::File::open(path).ok()?.read(&mut head).ok()?;
    let header = std::str::from_utf8(&head[..n]).ok()?.split_once('\n')?.0;
    if !header.split_whitespace().eq(["#iter", column]) {
        return None;
    }
    let tail = super::validation::read_log_tail(path, 4096).ok()?;
    let mut row = tail.trim_end().lines().next_back()?.split_whitespace();
    if row.next()?.parse::<u64>().ok()? != iteration {
        return None;
    }
    let value = row.next()?.parse::<f64>().ok()?;
    (value.is_finite() && row.next().is_none()).then_some(value)
}

pub(crate) fn summary(dir: &Path, memory: &Path, iteration: u64) -> Option<String> {
    use crate::tools::common::paths::resolve_case_path;
    let qfx = crate::run_store::input_for_run(dir).ok()?;
    let setup = qfx.with_extension("setup.json");
    if !setup.symlink_metadata().ok()?.is_file() || setup.metadata().ok()?.len() > 512 * 1024 {
        return None;
    }
    let cfg: Value = serde_json::from_slice(&std::fs::read(setup).ok()?).ok()?;
    let bound = resolve_case_path(dir.parent()?, cfg["files"]["QFlux"].as_str()?).ok()?;
    if bound.canonicalize().ok()? != qfx.canonicalize().ok()?
        || cfg["model"] != "steady_laminar"
        || iteration == 0
    {
        return None;
    }
    let folder = dir.join(format!("{}_data/monitor", qfx.file_stem()?.to_str()?));
    if !crate::case_history::plain_directory(&folder)
        || !folder
            .canonicalize()
            .ok()?
            .starts_with(dir.canonicalize().ok()?)
    {
        return None;
    }
    let base_time = memory.metadata().ok()?.modified().ok()?;
    let mut regions = std::fs::read_dir(&folder).ok()?.filter_map(|item| {
        let entry = item.ok()?;
        entry
            .file_name()
            .to_str()?
            .strip_suffix("-Residual.dat")
            .map(str::to_owned)
    });
    let region = regions.next()?;
    if regions.next().is_some() || region.is_empty() {
        return None;
    }
    let monitor = |name: &str| -> Option<std::path::PathBuf> {
        let p = folder.join(format!("{region}-{name}.dat"));
        let m = p.symlink_metadata().ok()?;
        (m.is_file() && m.modified().ok()? >= base_time).then_some(p)
    };
    // 固定动作只有这四个方程，按表头列名解释。只取首部和末行，不重新解析全部迭代。
    use std::io::Read;
    let residual = monitor("Residual")?;
    let mut head = [0u8; 512];
    let n = std::fs::File::open(&residual).ok()?.read(&mut head).ok()?;
    let columns: Vec<_> = std::str::from_utf8(&head[..n])
        .ok()?
        .split_once('\n')?
        .0
        .split_whitespace()
        .collect();
    let tail = super::validation::read_log_tail(&residual, 4096).ok()?;
    let row: Vec<_> = tail
        .trim_end()
        .lines()
        .next_back()?
        .split_whitespace()
        .collect();
    if columns.len() != row.len()
        || columns.first() != Some(&"#iter")
        || row.first()?.parse::<u64>().ok()? != iteration
    {
        return None;
    }
    let mut res = Vec::new();
    for key in ["continuity", "U.x", "U.y", "U.z"] {
        let mut indexes = columns.iter().enumerate().filter(|(_, k)| **k == key);
        let value = row[indexes.next()?.0].parse::<f64>().ok()?;
        if indexes.next().is_some() || !value.is_finite() || value < 0.0 {
            return None;
        }
        res.push(format!("{key}={value:.5e}"));
    }
    let res = res.join("，");
    let value = |name: &str, role: &str, variable: &str, method: u64, column: &str| {
        let m = &cfg["boundary_monitors"][name];
        if cfg["roles"][role].as_str()?.is_empty()
            || m["boundary"] != cfg["roles"][role]
            || m["variable"] != variable
            || m["method"] != method
        {
            return None;
        }
        last_value(&monitor(name)?, column, iteration)
    };
    let mi = value("mass_inlet", "inlet", "rho", 6, "massFlowRate")?;
    let mo = value("mass_outlet", "outlet", "rho", 6, "massFlowRate")?;
    let pi = value("pressure_inlet", "inlet", "p", 0, "p")?;
    let po = value("pressure_outlet", "outlet", "p", 0, "p")?;
    let dp = pi - po;
    let imbalance = (mi + mo).abs() / mi.abs() * 100.0;
    if mi >= 0.0 || mo <= 0.0 || !dp.is_finite() || !imbalance.is_finite() {
        return None;
    }
    Some(format!("monitor/{region}-*.dat 同步末步 {iteration}：质量流量入口 {mi:.10e}、出口 {mo:.10e} kg/s；|入口+出口|/|入口|={imbalance:.6e}%；静压入口 {pi:.10e}、出口 {po:.10e} Pa，入口减出口 {dp:.10e} Pa；残差 {res}。仅末步数据，不代表网格无关。"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn monitor_rejects_wrong_header_nonfinite_and_stale_step() {
        let path = std::env::temp_dir().join(crate::run_store::unique_id());
        let rows = "1 2.0\n".repeat(1000);
        std::fs::write(&path, format!("#iter p\r\n{rows}89 0.41\r\n")).unwrap();
        assert_eq!(last_value(&path, "p", 89), Some(0.41));
        assert!(last_value(&path, "p", 90).is_none());
        assert!(last_value(&path, "massFlowRate", 89).is_none());
        for row in ["89 NaN", "89 inf", "89 0.2 trailing", "89"] {
            std::fs::write(&path, format!("#iter p\n{row}")).unwrap();
            assert!(last_value(&path, "p", 89).is_none());
        }
        std::fs::remove_file(path).unwrap();
    }
}
