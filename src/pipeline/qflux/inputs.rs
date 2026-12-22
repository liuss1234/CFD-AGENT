//! 交接清单只是声明。必须与实际 STEP、MSH 和厂商独立回读的 CGNS 交叉核对。
use super::*;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Sources {
    geometry: String,
    geometry_sha256: String,
    msh: String,
    msh_sha256: String,
}

impl Sources {
    pub(super) fn check_files(&self, root: &Path) -> Result<()> {
        for (name, digest) in [
            (&self.geometry, &self.geometry_sha256),
            (&self.msh, &self.msh_sha256),
        ] {
            ensure!(
                sha256(&path(root, name)?)? == *digest,
                "提交前后上游文件已变化：{name}"
            );
        }
        Ok(())
    }
}

fn accepted(root: &Path, kind: &str, extensions: &[&str]) -> Result<(String, Value)> {
    let (_, items) = crate::precheck::latest_reports(root, kind)
        .with_context(|| format!("缺少 {kind} 独立回读"))?;
    let mut selected = items.iter().filter(|v| {
        v["input"]
            .as_str()
            .and_then(|p| Path::new(p).extension())
            .is_some_and(|e| extensions.iter().any(|ext| e.eq_ignore_ascii_case(ext)))
    });
    let one = selected.next().context("回读数据没有对应所需文件")?;
    ensure!(
        selected.next().is_none() && one["report"]["valid"] == true,
        "输入不唯一或未通过独立回读"
    );
    let file = resolve_case_path(root, one["input"].as_str().context("无输入文件名")?)?;
    let name = file
        .strip_prefix(resolve_case_path(root, ".")?)?
        .to_str()
        .context("文件名编码错误")?
        .replace('\\', "/");
    Ok((name, one["report"].clone()))
}

pub(super) fn capture(root: &Path, hash: &str) -> Result<Sources> {
    let (receipt, _) = mesh_info(root, hash)?;
    let manifest = read(&resolve_case_path(
        root,
        receipt["expected"].as_str().context("无网格清单")?,
    )?)?;
    let (geometry, cad) = accepted(root, "geometry", &["step", "stp"])?;
    let (msh, grid) = accepted(root, "mesh", &["msh"])?;
    ensure!(
        geometry.starts_with("01_geometry/") && msh.starts_with("02_mesh/"),
        "输入不在案例的几何或网格目录"
    );
    let zone = &receipt["zone"];
    ensure!(
        manifest["source_sha256"] == grid["input_sha256"]
            && manifest["sha256"] == hash
            && manifest["artifact_type"] == MESH
            && manifest["units"] == "m",
        "原始 MSH 与转换及验收清单不符"
    );
    check_shape(&cad, &grid, zone)?;
    let sources = Sources {
        geometry,
        msh,
        geometry_sha256: cad["input_sha256"]
            .as_str()
            .context("缺少 STEP 摘要")?
            .to_owned(),
        msh_sha256: grid["input_sha256"]
            .as_str()
            .context("缺少 MSH 摘要")?
            .to_owned(),
    };
    sources.check_files(root)?;
    let cgns = resolve_case_path(root, receipt["input"].as_str().context("缺少 CGNS 输入")?)?;
    ensure!(sha256(&cgns)? == hash, "米制 CGNS 内容已变化，请独立回读");
    Ok(sources)
}

fn check_shape(cad: &Value, grid: &Value, zone: &Value) -> Result<()> {
    ensure!(
        cad["solids"] == 1 && cad["closed"] == true && cad["units"] == "mm",
        "要求单个封闭 STEP 实体（mm）"
    );
    ensure!(
        grid["dimension"] == 3
            && grid["cells"].as_u64().is_some_and(|n| n > 0)
            && grid["cells"] == zone["cells"]
            && grid["nodes"] == zone["nodes"]
            && grid["element_types"] == json!({"Hexahedron 8":grid["cells"]})
            && ["min_volume", "min_det_jac"]
                .iter()
                .all(|k| grid[k].as_f64().is_some_and(|v| v > 0.0)),
        "必须是全 HEX8 正体积网格，且单元、节点数与 CGNS 一致"
    );
    let groups = grid["physical_groups"].as_array().context("缺少物理分组")?;
    let named = |dim: i64, name: &Value| {
        name.as_str().is_some_and(|n| !n.is_empty())
            && groups
                .iter()
                .filter(|g| g["dimension"] == dim && g["name"] == *name)
                .count()
                == 1
    };
    ensure!(
        named(3, &zone["name"])
            && groups.iter().filter(|g| g["dimension"] == 3).count() == 1
            && zone["surfaces"].as_array().is_some_and(|v| v.len() == 3
                && v.iter()
                    .all(|s| named(2, &s["name"]) && s["faces"].as_u64().is_some_and(|n| n > 0))),
        "单区或边界分组与回读不符"
    );
    for i in 0..3 {
        let length = cad["bbox"][i + 3].as_f64().context("缺少几何包围盒")?
            - cad["bbox"][i].as_f64().context("无几何下界")?;
        let metres = zone["bbox"][2 * i + 1].as_f64().context("缺少网格包围盒")?
            - zone["bbox"][2 * i].as_f64().context("无网格下界")?;
        ensure!(
            length > 0. && (metres * 1000. / length - 1.).abs() <= 0.02,
            "STEP 与米制 CGNS 尺寸不一致（轴 {i}）"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_wrong_units_topology_zone_and_flipped_cells() {
        let cad = json!({"units":"mm","solids":1,"closed":true,"bbox":[0,-5,-5,120,5,5]});
        let zone = json!({"cells":5280,"nodes":5945,"name":"fluid_main","bbox":[0,0.12,-0.005,0.005,-0.005,0.005],
            "surfaces":[{"name":"inlet","faces":132},{"name":"outlet","faces":132},{"name":"Wall","faces":960}]});
        let grid = json!({"cells":5280,"nodes":5945,"dimension":3,"element_types":{"Hexahedron 8":5280},
            "min_volume":1e-10,"min_det_jac":1e-11,"physical_groups":[{"dimension":3,"name":"fluid_main"},
                {"dimension":2,"name":"inlet"},{"dimension":2,"name":"outlet"},{"dimension":2,"name":"Wall"}]});
        check_shape(&cad, &grid, &zone).unwrap();
        for (key, bad) in [
            ("element_types", json!({"Tetrahedron 4":5280})),
            ("min_volume", json!(-1)),
            ("min_det_jac", json!(0)),
            ("physical_groups", json!([])),
        ] {
            let mut value = grid.clone();
            value[key] = bad;
            assert!(check_shape(&cad, &value, &zone).is_err(), "{key}");
        }
        for (key, bad) in [
            ("units", json!("m")),
            ("closed", json!(false)),
            ("bbox", json!([0, -5, -5, 200, 5, 5])),
        ] {
            let mut value = cad.clone();
            value[key] = bad;
            assert!(check_shape(&value, &grid, &zone).is_err(), "{key}");
        }
        let mut bad = zone.clone();
        bad["surfaces"][1]["name"] = json!("other");
        assert!(check_shape(&cad, &grid, &bad).is_err());
    }
}
