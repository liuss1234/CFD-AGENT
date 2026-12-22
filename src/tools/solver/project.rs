//! 新建工程固定动作：只接收当前案例独立验收后的米制单区 CGNS。
use super::super::common::paths::resolve_case_path;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::path::Path;

pub(super) const SOURCE: &str = include_str!("gui_project.py");

pub(crate) fn fields(action: &str) -> Option<&'static [&'static str]> {
    Some(match action {
        "init_project" => &[
            "input",
            "inlet",
            "outlet",
            "wall",
            "cores",
            "max_iterations",
            "residual_limit",
            "density_kg_m3",
            "viscosity_pa_s",
            "speed_m_s",
            "gauge_pa",
        ],
        "set_material" => &["density_kg_m3", "viscosity_pa_s"],
        "convert_boundary" => &["speed_m_s", "gauge_pa"],
        "save_project" => &[],
        _ => return None,
    })
}

fn receipt(root: &Path, hash: &str) -> Result<std::path::PathBuf> {
    resolve_case_path(root, &format!("00_agent/checks/cgns-{hash}.json"))
}

/// 在 qflux_validate 独立进程成功、输入前后摘要相等之后才登记。不代替求解预检。
pub(super) fn register(root: &Path, input: &Path, hash: &str, report: &Value) -> Result<bool> {
    let zone = &report["zones"][0];
    if input.canonicalize()?.parent() != Some(root.canonicalize()?.join("02_mesh").as_path())
        || !input.extension().is_some_and(|s| s.eq_ignore_ascii_case("cgns"))
        || report["zones"].as_array().map(Vec::len) != Some(1)
        || zone["cells"].as_u64().unwrap_or(0) == 0
        || zone["nodes"].as_u64().unwrap_or(0) == 0
        || zone["cells"] != report["validation"]["cells"]
        || zone["surfaces"].as_array().map(Vec::len) != Some(3)
        || report["validation"]["units"] != "m"
        || report["validation"]["passed"] != true
        || report["validation"]["zone_count"] != 1
        || report["validation"]["boundary_count"] != 3
        || report["motion_count"] != 0
        || report["explicit_interface_group_count"] != 0
    {
        return Ok(false);
    }
    // 旧案例没有清单指纹仍可读取；新回执在恢复时能识别只改了边界或尺寸的清单。
    let expected_sha256 = report["expected"].as_str()
        .and_then(|raw| resolve_case_path(root, raw).ok())
        .filter(|p| p.is_file())
        .and_then(|p| crate::validation::sha256(&p).ok());
    let manifest = report["expected"].as_str()
        .and_then(|name| resolve_case_path(root, name).ok())
        .filter(|path| path.metadata().is_ok_and(|m|m.len()<=1024*1024))
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|data| serde_json::from_slice::<Value>(&data).ok());
    let artifact_type = manifest.as_ref().and_then(|doc|doc["artifact_type"].as_str());
    if let Some(kind)=artifact_type {
        ensure!(kind==crate::pipeline::qflux::MESH && manifest.as_ref().is_some_and(|doc|
            doc["sha256"]==hash && doc["source_sha256"].as_str().is_some_and(|s|s.len()==64)),
            "网格交接类型或摘要与当前 CGNS 不一致，请从原 MSH 重新导出");
    }
    crate::run_store::write_json(
        &receipt(root, hash)?,
        &json!({
            "input":input,"sha256":hash,"zone":report["zones"][0],
            "validation":report["validation"],"expected":report["expected"],
            "artifact_type":artifact_type, "expected_sha256":expected_sha256, "motion":report["motion_count"],"interfaces":report["explicit_interface_group_count"]
        }),
    )?;
    Ok(true)
}

/// QFLUX 与 FreeCAD 包围盒轴顺序不同；这里只使用已验证为米制的单区。
pub(crate) fn scale_issue(root: &Path, zone: &Value) -> Option<String> {
    let b = zone["bbox"].as_array()?;
    let mut lengths = [0.0; 3];
    for (i, d) in lengths.iter_mut().enumerate() {
        *d = b.get(2 * i + 1)?.as_f64()? - b.get(2 * i)?.as_f64()?;
    }
    crate::precheck::step_scale_issue(root, lengths)
}

pub(crate) fn bind(root: &Path, args: &Value, data: &mut Value) -> Result<()> {
    let action = args["action"].as_str().context("缺少动作")?;
    let draft = resolve_case_path(root, "00_agent/gui-project.json")?;
    let base = resolve_case_path(root, ".")?;
    let project = resolve_case_path(root, "03_project")?;
    ensure!(
        project == base.join("03_project")
            && project.is_dir()
            && draft == base.join("00_agent/gui-project.json"),
        "需要当前案例真实 03_project 和 00_agent 目录"
    );
    let state: Value = if action == "init_project" {
        args.clone()
    } else {
        ensure!(
            std::fs::metadata(&draft).is_ok_and(|m| m.len() < 65536),
            "请先 init_project 初始化空白工程"
        );
        serde_json::from_slice(&std::fs::read(&draft)?)?
    };
    let input = state["input"]
        .as_str()
        .context("init_project 需要 input（已验收的 CGNS 路径）")?;
    let mesh = resolve_case_path(root, input)?;
    ensure!(
        mesh.parent() == Some(base.join("02_mesh").as_path())
            && mesh.is_file()
            && mesh
                .extension()
                .is_some_and(|s| s.eq_ignore_ascii_case("cgns")),
        "只接受本案例 02_mesh 下的 CGNS"
    );
    let stem = mesh
        .file_stem()
        .and_then(|s| s.to_str())
        .context("网格名称无效")?;
    ensure!(
        !stem.is_empty()
            && !stem.starts_with('.')
            && stem
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.')),
        "网格文件名仅支持字母、数字、中文、点、横线和下划线"
    );
    let hash = crate::validation::sha256(&mesh)?;
    ensure!(
        action == "init_project" || state["digest"] == hash,
        "CGNS 已变化，不复用旧初始化草稿"
    );
    let record: Value = serde_json::from_slice(
        &std::fs::read(receipt(root, &hash)?)
            .context("缺少当前 CGNS 对应的验收记录，请先 qflux_validate(input,expected)")?,
    )?;
    let v = &record["validation"];
    let z = &record["zone"];
    ensure!(
        record["sha256"] == hash
            && record["input"]
                .as_str()
                .is_some_and(|p| Path::new(p) == mesh)
            && v["passed"] == true
            && v["units"] == "m"
            && v["zone_count"] == 1
            && v["boundary_count"] == 3
            && record["motion"] == 0
            && record["interfaces"] == 0
            && v["cells"] == z["cells"]
            && z["name"].as_str().is_some_and(|n| !n.is_empty())
            && z["bbox"]
                .as_array()
                .is_some_and(|b| b.len() == 6 && b.iter().all(Value::is_number))
            && z["cells"].as_u64().unwrap_or(0) > 0
            && z["nodes"].as_u64().unwrap_or(0) > 0,
        "只支持已验收、无运动和接口的单区三边界米制 CGNS"
    );
    // 不在 GUI 已有草稿上中途拦截保存；只在新工程导入前检查，包括旧版本的回执。
    if action == "init_project" {
        if let Some(issue) = scale_issue(root, z) {
            anyhow::bail!("尚未导入 GUI：{issue}");
        }
    }
    let surfaces = z["surfaces"].as_array().context("缺少边界回读")?;
    let mut roles = json!({});
    let mut seen = std::collections::HashSet::new();
    for (role, default) in [("inlet", "inlet"), ("outlet", "outlet"), ("wall", "Wall")] {
        let name = if action == "init_project" {
            args[role].as_str().unwrap_or(default)
        } else {
            state["roles"][role]
                .as_str()
                .context("工程草稿缺少边界名")?
        };
        ensure!(
            !name.is_empty()
                && surfaces.len() == 3
                && seen.insert(name)
                && surfaces
                    .iter()
                    .any(|s| s["name"] == name && s["faces"].as_u64().unwrap_or(0) > 0),
            "请指定验收网格上互不重复的 inlet、outlet、wall 名称；缺失或重复：{name}"
        );
        roles[role] = json!(name);
    }
    // 与 GUI 作业层的操作编号配合：同一请求重试仍渲染完全相同的代码。
    if action == "set_material" {
        ensure!(
            args["density_kg_m3"].is_number() && args["viscosity_pa_s"].is_number(),
            "set_material 需要正密度与动力黏度"
        );
    }
    if action == "convert_boundary" {
        ensure!(
            args["speed_m_s"].is_number() && args["gauge_pa"].is_number(),
            "convert_boundary 同时需要法向速度 speed_m_s 和出口表压 gauge_pa"
        );
    }
    data["input"] = json!(mesh);
    data["digest"] = json!(hash);
    data["roles"] = roles;
    data["zone"] = z.clone();
    data["draft"] = json!(draft);
    data["naming_version"] = json!(crate::boundary_names::naming_version());
    data["qfx"] = json!(project.join(format!("{stem}.qfx")));
    data["mesh_type"] = record["artifact_type"].clone();
    data["expected"] = record["expected"].clone();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{context::ctx_setup, qflux_script_source, ToolCtx};

    #[test]
    fn checked_mesh_bootstraps_without_setup_but_rejects_changes_and_invalid_arguments() {
        let (mut cfg, mut wf, cancel) = ctx_setup();
        let dir = std::env::temp_dir().join(crate::run_store::unique_id());
        wf.case_dir = dir.to_string_lossy().into_owned();
        cfg.qflux.live_gui = true;
        std::fs::create_dir_all(dir.join("03_project")).unwrap();
        std::fs::create_dir_all(dir.join("02_mesh")).unwrap();
        let mesh = dir.join("02_mesh/pipe.cgns");
        std::fs::write(&mesh, b"grid").unwrap();
        let hash = crate::validation::sha256(&mesh).unwrap();
        let mut emit = |_| {};
        let ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let call = |a: Value| qflux_script_source(&a.to_string(), &ctx);
        let init = json!({"action":"init_project","input":"02_mesh/pipe.cgns","operation_id":"a"});
        assert!(call(init.clone()).is_err());
        let mut check = json!({
            "validation":{"passed":true,"units":"m","cells":8,"zone_count":1,"boundary_count":3},
            "zones":[{"name":"fluid","cells":8,"nodes":27,"bbox":[0,1,0,1,0,1],
            "surfaces":[{"name":"inlet","faces":4},{"name":"outlet","faces":4},{"name":"Wall","faces":16}]}],
            "explicit_interface_group_count":0,"motion_count":0
        });
        check["validation"]["units"] = json!("mm");
        assert!(!register(&dir, &mesh, &hash, &check).unwrap());
        check["validation"]["units"] = json!("m");
        check["validation"]["zone_count"] = json!(2);
        assert!(!register(&dir, &mesh, &hash, &check).unwrap());
        check["validation"]["zone_count"] = json!(1);
        assert!(register(&dir, &mesh, &hash, &check).unwrap());
        let code = call(init.clone()).unwrap();
        assert!(code.contains("_qfa_project(_qfa_args)") && !code.contains("ICmdStartSolver"));
        assert!(crate::precheck::latest_setup(&dir).is_none());
        for (key, val) in [
            ("cores", json!(0)),
            ("max_iterations", json!(0)),
            ("residual_limit", json!(-1)),
            ("inlet", json!("Wall")),
            ("wall", json!("missing")),
            ("input", json!("../pipe.cgns")),
            ("operation_id", json!("bad/id")),
            ("code", json!("print(1)")),
        ] {
            let mut bad = init.clone();
            bad[key] = val;
            assert!(call(bad).is_err(), "{key}");
        }
        let save = json!({"action":"save_project","operation_id":"finish"});
        assert!(call(save.clone()).is_err());
        let draft = json!({"input":mesh,"digest":hash,"roles":{"inlet":"inlet","outlet":"outlet","wall":"Wall"}});
        crate::run_store::write_json(&dir.join("00_agent/gui-project.json"), &draft).unwrap();
        assert!(call(save.clone()).is_ok());
        let props = json!({"action":"set_material","operation_id":"mat","density_kg_m3":997.0,"viscosity_pa_s":0.00089});
        let bc =
            json!({"action":"convert_boundary","operation_id":"bc","speed_m_s":0.01,"gauge_pa":0});
        for (args, field) in [
            (props.clone(), "density_kg_m3"),
            (props, "viscosity_pa_s"),
            (bc.clone(), "speed_m_s"),
            (bc, "gauge_pa"),
        ] {
            assert!(call(args.clone()).is_ok());
            let mut bad = args.clone();
            bad.as_object_mut().unwrap().remove(field);
            assert!(call(bad).is_err());
            if field != "gauge_pa" {
                let mut negative = args;
                negative[field] = json!(-1.0);
                assert!(call(negative).is_err());
            }
        }
        std::fs::write(&mesh, b"changed").unwrap();
        assert!(call(init).is_err());
        assert!(call(save).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
