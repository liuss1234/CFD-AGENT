//! Compare measurements recomputed in a second STAR process, not console strings.
use super::*;
use std::collections::BTreeMap;

#[derive(Debug)]
pub(super) struct Sample {
    pub start: u64,
    pub end: u64,
    pub regions: u64,
    pub cells: u64,
    pub pressure: f64,
    pub speed: f64,
    pub reports: BTreeMap<(String, String, String), f64>,
    pub residuals: BTreeMap<String, f64>,
}
fn finite(s: &str) -> Result<f64> {
    let v = s.parse::<f64>()?;
    ensure!(v.is_finite(), "非有限场值");
    Ok(v)
}
pub(super) fn parse(raw: &str) -> Result<Sample> {
    let mut lines = raw.lines();
    let header = lines
        .next()
        .context("缺少场回执")?
        .split('\t')
        .collect::<Vec<_>>();
    let ["field", a, b, r, c, p, u] = header.as_slice() else {
        bail!("STAR 回执头无效")
    };
    let mut s = Sample {
        start: a.parse()?,
        end: b.parse()?,
        regions: r.parse()?,
        cells: c.parse()?,
        pressure: finite(p)?,
        speed: finite(u)?,
        reports: BTreeMap::new(),
        residuals: BTreeMap::new(),
    };
    ensure!(
        s.end > 0 && s.regions > 0 && s.cells >= s.regions && s.speed >= 0.,
        "无效网格或场"
    );
    ensure!(lines.next_back() == Some("complete"), "STAR 回执截断");
    for row in lines {
        let fields = row.split('\t').collect::<Vec<_>>();
        match fields.as_slice() {
            ["report", kind, name, units, value]
                if matches!(
                    *kind,
                    "AreaAverageReport" | "MassFlowReport" | "MomentReport"
                ) && !name.is_empty() =>
            {
                let key = (kind.to_string(), name.to_string(), units.to_string());
                ensure!(s.reports.insert(key, finite(value)?).is_none(), "重复报告");
            }
            ["residual", name, value] if !name.is_empty() => {
                let v = finite(value)?;
                ensure!(
                    v >= 0. && s.residuals.insert(name.to_string(), v).is_none(),
                    "残差无效"
                );
            }
            _ => bail!("STAR 回执行无效"),
        }
    }
    Ok(s)
}
fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-12 + 1e-9 * a.abs().max(b.abs())
}
fn agree<K: Ord>(a: &BTreeMap<K, f64>, b: &BTreeMap<K, f64>) -> bool {
    a.len() == b.len()
        && a.iter()
            .all(|(k, v)| b.get(k).is_some_and(|n| near(*v, *n)))
}
pub(super) fn compare(a: &Sample, b: &Sample, steps: u32) -> Result<()> {
    ensure!(
        (1..=MAX_STEPS).contains(&steps)
            && a.end.checked_sub(a.start) == Some(steps.into())
            && a.end == b.start
            && b.start == b.end,
        "迭代步不符"
    );
    ensure!(
        a.cells == b.cells
            && a.regions == b.regions
            && near(a.pressure, b.pressure)
            && near(a.speed, b.speed),
        "末场采样不符"
    );
    ensure!(
        agree(&a.reports, &b.reports) && agree(&a.residuals, &b.residuals),
        "报告或残差不符"
    );
    Ok(())
}
pub(super) fn check(dir: &Path, req: &Request, proof: &Proof) -> Result<Sample> {
    ensure!(
        digest(dir, "request.json")? == proof.request
            && digest(dir, "source.sim")? == req.input_sha256
            && proof.terminal != req.input_sha256
            && digest(dir, "terminal.sim")? == proof.terminal
            && digest(dir, "reopen/terminal.sim")? == proof.terminal
            && digest(dir, "solve.tsv")? == proof.solve
            && digest(dir, "reopen/readback.tsv")? == proof.readback,
        "指纹不符"
    );
    let a = parse(&text(dir, "solve.tsv")?)?;
    let b = parse(&text(dir, "reopen/readback.tsv")?)?;
    compare(&a, &b, req.steps)?;
    Ok(a)
}
