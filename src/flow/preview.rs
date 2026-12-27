//! Optional visualization only. Never use a preview as evidence or as input for a solver.
use super::*;
use std::{
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub(crate) type Triangle = [i16; 10];
#[derive(Default)]
pub(crate) struct Preview {
    pub frames: [Vec<Triangle>; 3],
    pub samples: Vec<[f64; 5]>,
    pub axis: u8,
    pub mesh_note: String,
    pub plot_note: String,
}
impl Preview {
    // Called off the UI thread, only on the result of inspect, plan or execute.
    pub fn load(root: &Path, v: &Value) -> Self {
        let mut out = Self::default();
        let p = &v["plan"];
        out.axis = p["intent"]["direction"]
            .as_str()
            .and_then(|s| s.as_bytes().last())
            .copied()
            .unwrap_or(b'x');
        if p["kind"] == "step" {
            match mesh(root, p) {
                Ok(f) => out.frames = f,
                Err(e) => out.mesh_note = format!("无法显示网格 · {e}"),
            }
        } else {
            out.mesh_note = "沿用原生工程，未提供可独立显示的 CGNS。".into();
        }
        if v["field_verified"] == true {
            match monitors(root, v) {
                Ok(s) => out.samples = s,
                Err(e) => out.plot_note = format!("无可核对的残差序列 · {e}"),
            }
        }
        out
    }
}
fn decode(mut bytes: &[u8]) -> Result<[Vec<Triangle>; 3]> {
    let mut out = [vec![], vec![], vec![]];
    for frame in &mut out {
        let mut size = [0u8; 4];
        bytes.read_exact(&mut size)?;
        let count = u32::from_le_bytes(size) as usize;
        ensure!(
            count <= 240000 && bytes.len() >= 20 * count,
            "预览数据长度异常"
        );
        for tri in bytes[..20 * count].chunks_exact(20) {
            let row = std::array::from_fn(|i| i16::from_le_bytes([tri[2 * i], tri[2 * i + 1]]));
            ensure!((0..=4).contains(&row[0]), "边界类型异常");
            frame.push(row);
        }
        bytes = &bytes[20 * count..];
    }
    ensure!(!out[0].is_empty() && bytes.is_empty(), "缺少完整表面");
    Ok(out)
}
fn mesh(root: &Path, p: &Value) -> Result<[Vec<Triangle>; 3]> {
    local(root)?;
    let path = root.join("grid.cgns");
    let sha = p["artifacts"]["grid.cgns"].as_str().context("未封存网格")?;
    ensure!(digest(&path)? == sha, "网格已变更");
    let python = std::env::var_os("QAGENT_FLOW_PYTHON")
        .map(PathBuf::from)
        .or_else(|| crate::diagnostics::python(""))
        .context("未配置 Python")?;
    local(&python)?;
    file(&python)?;
    let mut c = Command::new(&python);
    c.current_dir(python.parent().context("Python 目录")?)
        .args(["-B", "-P", "-c", include_str!("preview.py")])
        .arg(&path)
        .arg(sha)
        .arg(
            p["intent"]["direction"]
                .as_str()
                .unwrap_or("x")
                .trim_start_matches(['+', '-']),
        )
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH")
        .env_remove("DEEPSEEK_API_KEY")
        .env_remove("HDF5_PLUGIN_PATH")
        .env("HDF5_PLUGIN_PRELOAD", "::")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    let mut child = c.spawn()?;
    let pipe = child.stdout.take().context("预览通道")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = vec![];
        pipe.take(15_000_001).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let start = Instant::now();
    loop {
        if let Some(s) = child.try_wait()? {
            ensure!(s.success(), "请检查 h5py、NumPy 和网格数据");
            break;
        }
        if start.elapsed() > Duration::from_secs(35) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("预览超时，计算状态不变");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let bytes = reader
        .join()
        .map_err(|_| anyhow::anyhow!("预览读取中断"))??;
    decode(&bytes)
}
fn monitors(root: &Path, v: &Value) -> Result<Vec<[f64; 5]>> {
    let case = root.join("case");
    local(&case)?;
    let star = v["solver"] == "star";
    let seal = read(&case.join(SEAL))?;
    let e = seal["evidence"].as_object().context("缺少监测清单")?;
    let mut entries = e.iter().filter(|(k, _)| {
        if star {
            k.ends_with("/solve.tsv")
        } else {
            k.to_ascii_lowercase().ends_with("-residual.dat")
        }
    });
    let (k, sha) = entries.next().context("缺少监测样本")?;
    ensure!(
        entries.next().is_none() && k.starts_with("03_project/") && !k.contains([':', '\\']),
        "监测来源不唯一"
    );
    let file = case.join(k);
    local(&file)?;
    ensure!(
        file.metadata()?.len() <= 8 * 1024 * 1024 && digest(&file)? == *sha,
        "监测记录变更或超限"
    );
    let text = fs::read_to_string(&file)?;
    ensure!(digest(&file)? == *sha, "监测记录已变化");
    let end = v["iteration"].as_u64().context("无末步")?;
    let samples = parse(&text, star, end)?;
    let last = samples.last().context("缺少样本")?[1..]
        .iter()
        .copied()
        .fold(0., f64::max);
    let expected = v["max_residual"].as_f64().context("无末步指标")?;
    ensure!(
        (last - expected).abs() <= 1e-7 * expected.abs().max(1e-12),
        "末步残差不一致"
    );
    Ok(samples)
}
fn parse(text: &str, star: bool, end: u64) -> Result<Vec<[f64; 5]>> {
    let mut out = Vec::new();
    if star {
        let mut row = [end as f64, -1., -1., -1., -1.];
        for line in text.lines().filter(|l| l.starts_with("residual\t")) {
            let mut a = line.split('\t').skip(1);
            let key = a.next().context("残差名")?;
            let i = ["Continuity", "X-momentum", "Y-momentum", "Z-momentum"]
                .iter()
                .position(|s| *s == key)
                .context("未识别方程")?
                + 1;
            ensure!(row[i] < 0., "重复方程");
            row[i] = a.next().context("缺少残差")?.parse()?;
        }
        out.push(row);
    } else {
        for line in text
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.starts_with('#'))
        {
            let mut a = line.split_whitespace();
            let mut row = [0.0_f64; 5];
            for n in &mut row {
                *n = a.next().context("监测列不完整")?.parse()?;
            }
            ensure!(
                out.len() < 20000
                    && row[0] >= 0.
                    && row[0].fract() == 0.
                    && out.last().is_none_or(|prev| prev[0] < row[0]),
                "步号异常"
            );
            out.push(row);
        }
    }
    ensure!(
        out.last().is_some_and(|r| r[0] == end as f64)
            && out
                .iter()
                .all(|r| r[1..].iter().all(|n| n.is_finite() && *n >= 0.)),
        "残差或末步无效"
    );
    Ok(out)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_truncated_or_forged_surfaces() {
        assert!(decode(&[1, 0, 0, 0, 1]).is_err());
        assert!(decode(&[255; 16]).is_err());
        assert!(decode(&[0; 12]).is_err());
    }
    #[test]
    fn qflux_requires_order_finite_values_and_exact_end() {
        for t in ["1 1 1 1 1", "2 1 1 NaN 1", "2 1 2", "2 1 1 1 1\n2 1 1 1 1"] {
            assert!(parse(t, false, 2).is_err());
        }
        assert_eq!(
            parse("#iter\n1 1 1 1 1\n2 0.5 0.5 0 0", false, 2)
                .unwrap()
                .len(),
            2
        );
    }
    #[test]
    fn star_maps_named_equations_not_file_order() {
        let t="residual\tZ-momentum\t3\nresidual\tX-momentum\t1\nresidual\tY-momentum\t2\nresidual\tContinuity\t0.01";
        assert_eq!(parse(t, true, 20).unwrap(), vec![[20., 0.01, 1., 2., 3.]]);
        assert!(parse(&format!("{t}\n{t}"), true, 20).is_err());
    }
}
