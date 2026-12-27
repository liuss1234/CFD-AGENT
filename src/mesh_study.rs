//! Area and sensitivity are different questions. Only compare independently
//! reread single circular pipes and audited steady, laminar GUI runs.
use crate::{precheck, tools::common::paths::resolve_case_path, validation::sha256};
use anyhow::{ensure, Context, Result};
use serde::Serialize;
use serde_json::{json, Value};
use std::{f64::consts::PI, path::Path};

const AREA_PCT: f64 = 0.5;
const CHANGE_PCT: f64 = 1.;

#[derive(Debug, Serialize)]
pub(crate) struct Section {
    axis: u64,
    length_mm: f64,
    radius_mm: f64,
    edges: u64,
    cad_area_mm2: f64,
    mesh_area_mm2: f64,
    pub error_pct: f64,
    recommended_edges: u64,
}
impl Section {
    pub fn exceeds_screen(&self) -> bool {
        self.error_pct.abs() > AREA_PCT
    }
    pub fn finding(&self) -> (String, String) {
        let detail = format!(
            "STEP 圆截面 {:.5} mm²，实际 {} 边网格 {:.5} mm²，面积偏差 {:+.4}%（筛查线 {}%）。",
            self.cad_area_mm2, self.edges, self.mesh_area_mm2, self.error_pct, AREA_PCT
        );
        let next = if self.error_pct.abs() > AREA_PCT {
            format!("等角 O 网格建议周向至少 {} 段（四块时 nc ≥ {}），径向、轴向同比加密并独立回读，旧案不覆盖。",self.recommended_edges,self.recommended_edges/4)
        } else {
            "几何偏差低于筛查线；仍需同工况比较至少三档网格的流量与压差。".into()
        };
        (detail, next)
    }
}
fn positive(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite() && *x > 0.)
}
fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1e-9)
}
fn section(cad: &Value, grid: &Value) -> Option<Section> {
    if cad["units"] != "mm" || cad["closed"] != true || cad["solids"] != 1 || grid["dimension"] != 3
    {
        return None;
    }
    let c = &cad["cylinder"];
    let axis = c["axis"].as_u64().filter(|i| *i < 3)?;
    let radius_mm = positive(&c["radius_mm"])?;
    let length_mm = positive(&c["length_mm"])?;
    let cad_area_mm2 = positive(&c["area_mm2"])?;
    if !near(PI * radius_mm.powi(2), cad_area_mm2) {
        return None;
    }
    let e = &grid["circular_sections"];
    let inn = &e["inlet"];
    let out = &e["outlet"];
    let edges = inn["edges"].as_u64().filter(|n| *n >= 8)?;
    let area = positive(&inn["area"])?;
    for cap in [inn, out] {
        if cap["edges"] != edges
            || cap["axis"] != axis
            || !near(positive(&cap["area"])?, area)
            || !near(positive(&cap["radius"])? * 1000., radius_mm)
        {
            return None;
        }
    }
    for i in 0..3 {
        let a = inn["center"][i].as_f64()?;
        let b = out["center"][i].as_f64()?;
        let extent = if i == axis as usize { length_mm } else { 0. };
        if ((a - b).abs() * 1000. - extent).abs() > 1e-6 * length_mm {
            return None;
        }
    }
    let mesh_area_mm2 = area * 1e6;
    let error_pct = 100. * (mesh_area_mm2 / cad_area_mm2 - 1.);
    if !error_pct.is_finite() {
        return None;
    }
    let recommended_edges = (8..=4096).step_by(4).find(|n| {
        let a = 2. * PI / (*n as f64);
        (1. - a.sin() / a) * 100. <= AREA_PCT
    })?;
    Some(Section {
        axis,
        length_mm,
        radius_mm,
        edges,
        cad_area_mm2,
        mesh_area_mm2,
        error_pct,
        recommended_edges,
    })
}

fn report(root: &Path, kind: &str, extensions: &[&str]) -> Option<Value> {
    let (_, items) = precheck::latest_reports(root, kind)?;
    let mut files = items.iter().filter(|item| {
        item["input"]
            .as_str()
            .and_then(|n| Path::new(n).extension())
            .and_then(|s| s.to_str())
            .is_some_and(|s| extensions.iter().any(|e| e.eq_ignore_ascii_case(s)))
    });
    let item = files.next()?;
    let r = &item["report"];
    if files.next().is_some()
        || r["valid"] != true
        || (kind == "geometry" && r["cylinder"].is_null())
        || (kind == "mesh" && r["circular_sections"].is_null())
    {
        return None;
    }
    let path = resolve_case_path(root, item["input"].as_str()?).ok()?;
    if r["input_sha256"] != sha256(&path).ok()? {
        return None;
    }
    Some(r.clone())
}

pub(crate) fn review(root: &Path) -> Option<Section> {
    let cad = report(root, "geometry", &["step", "stp"])?;
    let grid = report(root, "mesh", &["msh"])?;
    section(&cad, &grid)
}

#[derive(Serialize)]
struct Level {
    cells: u64,
    mesh_sha256: String,
    section: Section,
    pressure_drop_pa: f64,
    inlet_m3_s: f64,
    imbalance_pct: f64,
    step: u64,
    #[serde(skip)]
    conditions: Value,
}
fn level(root: &Path) -> Result<Level> {
    let ev = crate::pipeline::qflux::audit(root)?.context("无可复核的求解签收记录")?;
    let run = &ev["run"];
    let src = &run["sources"];
    let cad = report(root, "geometry", &["step", "stp"]).context("缺少新鲜的单圆管 STEP 回读")?;
    let grid = report(root, "mesh", &["msh"]).context("缺少两端截面实测，需重做独立网格回读")?;
    ensure!(
        cad["input_sha256"] == src["geometry_sha256"] && grid["input_sha256"] == src["msh_sha256"],
        "上游与本次求解不对应"
    );
    let section = section(&cad, &grid).context("非同轴双圆端口或 CAD 与网格尺度不一致")?;
    let (_, setup) = precheck::latest_setup(root).context("缺少工况")?;
    let cfg = resolve_case_path(root, run["qfx"].as_str().context("缺工程名")?)?
        .with_extension("setup.json");
    ensure!(
        sha256(&cfg)? == run["setup_sha256"]
            && serde_json::from_slice::<Value>(&std::fs::read(cfg)?)? == setup
            && setup["model"] == "steady_laminar"
            && setup["physics"]["turbulence"] == "Laminar",
        "工况不是当前签收的定常层流"
    );
    let cells = grid["cells"]
        .as_u64()
        .filter(|n| *n > 0)
        .context("网格数缺失")?;
    ensure!(
        setup["mesh"]["cells"] == cells && setup["mesh"]["sha256"] == run["mesh_sha256"],
        "网格与设置不匹配"
    );
    let m = &ev["monitors"];
    let density = positive(&setup["physics"]["density_kg_m3"]).context("密度无效")?;
    let inlet_m3_s = -m["mass_in"].as_f64().context("无入口质量流量")? / density;
    let imbalance_pct = m["imbalance_pct"].as_f64().context("缺守恒数据")?;
    let pressure_drop_pa = positive(&m["pressure_drop"]).context("压差非正或缺失")?;
    ensure!(
        (0.0..=0.01).contains(&imbalance_pct) && inlet_m3_s.is_finite() && inlet_m3_s > 0.,
        "质量守恒或流量不合格"
    );
    let speed = positive(&setup["physics"]["inlet_velocity"]).context("缺入口速度")?;
    ensure!(
        (inlet_m3_s / (section.mesh_area_mm2 * 1e-6 * speed) - 1.).abs() <= 0.001,
        "流量与实测截面及入口速度不符"
    );
    let conditions = json!([
        setup["physics"],
        setup["solver"],
        setup["roles"],
        setup["boundary_monitors"],
        cad["bbox"]
    ]);
    Ok(Level {
        cells,
        mesh_sha256: run["mesh_sha256"]
            .as_str()
            .context("缺网格摘要")?
            .to_owned(),
        section,
        pressure_drop_pa,
        inlet_m3_s,
        imbalance_pct,
        step: m["iteration"].as_u64().context("无迭代步")?,
        conditions,
    })
}
fn compare(mut levels: Vec<Level>) -> Result<Value> {
    ensure!(levels.len() == 3, "必须提供粗、中、细三个不同案例");
    levels.sort_by_key(|l| l.cells);
    let mut changes = vec![];
    let mut below = true;
    for pair in levels.windows(2) {
        let (a, b) = (&pair[0], &pair[1]);
        ensure!(
            a.conditions == b.conditions
                && a.section.axis == b.section.axis
                && near(a.section.radius_mm, b.section.radius_mm)
                && near(a.section.length_mm, b.section.length_mm),
            "几何、物性、边界或求解设置不同，不能按网格加密比较"
        );
        let ratio = (b.cells as f64 / a.cells as f64).cbrt();
        ensure!(
            ratio >= 1.2
                && b.section.edges > a.section.edges
                && a.mesh_sha256 != b.mesh_sha256
                && b.section.error_pct.abs() < a.section.error_pct.abs(),
            "非独立或无效加密：需增加周向分段、减小面积偏差，等效网格比至少 1.2"
        );
        let dp = (a.pressure_drop_pa / b.pressure_drop_pa - 1.) * 100.;
        let q = (a.inlet_m3_s / b.inlet_m3_s - 1.) * 100.;
        ensure!(dp.is_finite() && q.is_finite(), "压差或流量相对变化无效");
        below = dp.abs() <= CHANGE_PCT && q.abs() <= CHANGE_PCT;
        changes.push(json!({"effective_ratio":ratio,"pressure_change_pct":dp,"flow_change_pct":q}));
    }
    let converging = |f: fn(&Level) -> f64| {
        let d1 = f(&levels[1]) - f(&levels[0]);
        let d2 = f(&levels[2]) - f(&levels[1]);
        d1 * d2 >= 0. && d2.abs() <= d1.abs()
    };
    let decreasing = converging(|v| v.pressure_drop_pa) && converging(|v| v.inlet_m3_s);
    let ok = below && decreasing && levels[2].section.error_pct.abs() <= AREA_PCT;
    let action = if ok {
        "压差与流量通过该三档筛查；非 GCI 或物理精度证明，不外推到风机。"
    } else if !decreasing {
        "变化未单调缩小；先检查收敛和离散格式，再加一档，不能直接外推。"
    } else {
        "中细档压差、流量或细档面积仍超线；按相同工况再加密一档，不自动提交。"
    };
    Ok(
        json!({"status":if ok{"screen_passed"}else{"refine"},"levels":levels,"changes_coarse_minus_fine_over_fine":changes,"area_limit_pct":AREA_PCT,"change_limit_pct":CHANGE_PCT,"monotone_decreasing_changes":decreasing,"action":action,"read_only":true,"auto_resubmit":false,"physical_acceptance":false}),
    )
}

pub(crate) fn cli(args: &[std::ffi::OsString]) -> i32 {
    let study = || -> Result<Value> {
        ensure!(
            args.len() == 3,
            "用法：--mesh-study <案例1> <案例2> <案例3>"
        );
        let levels = args
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let root = Path::new(path);
                ensure!(root.is_absolute() && root.is_dir(), "要求绝对案例目录");
                level(root).with_context(|| format!("第 {} 档证据不足", i + 1))
            })
            .collect::<Result<Vec<_>>>()?;
        compare(levels)
    };
    match study() {
        Ok(v) => {
            println!("{v}");
            0
        }
        Err(e) => {
            println!(
                "{}",
                json!({"status":"not_comparable","read_only":true,"auto_resubmit":false,"action":format!("{e:#}")})
            );
            2
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn disk(n: u64) -> Section {
        let a = 2. * PI / n as f64;
        let cad = json!({"closed":true,"solids":1,"units":"mm","cylinder":{"axis":0,"length_mm":120.,"radius_mm":5.,"area_mm2":PI*25.}});
        let cap = |x: f64| json!({"center":[x,0.,0.],"axis":0,"radius":0.005,"edges":n,"area":PI*25e-6*a.sin()/a});
        section(
            &cad,
            &json!({"dimension":3,"circular_sections":{"inlet":cap(0.),"outlet":cap(0.12)}}),
        )
        .unwrap()
    }
    fn levels() -> Vec<Level> {
        [(24, 5280, 0.414), (36, 17820, 0.41), (48, 42240, 0.408)]
            .into_iter()
            .map(|(n, c, p)| Level {
                cells: c,
                mesh_sha256: c.to_string(),
                section: disk(n),
                pressure_drop_pa: p,
                inlet_m3_s: disk(n).mesh_area_mm2 * 1e-8,
                imbalance_pct: 0.,
                step: 80,
                conditions: json!({"flow":1}),
            })
            .collect()
    }
    #[test]
    fn observed_area_not_bounding_box() {
        let d = disk(24);
        assert!((d.error_pct + 1.138407).abs() < 1e-5);
        assert_eq!(d.recommended_edges, 40);
        assert!(disk(40).error_pct.abs() < AREA_PCT);
    }
    #[test]
    fn three_levels_not_proof() {
        let mut l = levels();
        l.reverse();
        let s = compare(l).unwrap();
        assert_eq!(s["status"], "screen_passed");
        assert_eq!(s["physical_acceptance"], false);
    }
    #[test]
    fn rejects_other_conditions_and_spurious_refinement() {
        let mut l = levels();
        l[0].conditions = json!({});
        assert!(compare(l).is_err());
        let mut l = levels();
        l[2].cells = 18000;
        assert!(compare(l).is_err());
        assert!(compare(vec![]).is_err());
    }
    #[test]
    fn oscillation_not_convergence() {
        let mut l = levels();
        l[2].pressure_drop_pa = 0.411;
        assert_eq!(compare(l).unwrap()["status"], "refine");
    }
}
