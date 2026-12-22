//! 取自生成产物或独立回读时的记录。历史案例没有记录时不能用当前机器的配置填补。
use super::*;
use crate::tools::common::paths::resolve_case_path;

fn matching(root: &Path, kind: &str, hash: &Value) -> Option<Value> {
    let (_, reports) = crate::precheck::latest_reports(root, kind)?;
    let mut matching = reports
        .into_iter()
        .filter(|v| hash.is_string() && v["report"]["input_sha256"] == *hash);
    let v = matching.next()?;
    matching.next().is_none().then(|| v["report"].clone())
}

/// 读回时保留的 Core 和解释器必须与本轮 QFX、DAT 同时匹配；多个相异来源不猜选。
fn field(root: &Path, exec: &Value) -> Option<Value> {
    let dir = resolve_case_path(root, "03_project/00_agent/validation").ok()?;
    let mut result = None;
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let file = entry.path().join("check.result.json");
        if !file
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() <= 2 * 1024 * 1024)
        {
            continue;
        }
        let Ok(raw) = std::fs::read(file) else {
            continue;
        };
        let Ok(v) = serde_json::from_slice::<Value>(&raw) else {
            continue;
        };
        if v["kind"] == "field"
            && v["valid"] == true
            && v["qfx_sha256"] == exec["qfx_sha256"]
            && exec["dat_sha256"].is_string()
            && v["input_sha256"] == exec["dat_sha256"]
        {
            let source = json!({"python":v["python"],"qflux_core":v["qflux_core"],"agent_version":v["agent_version"]});
            if result.as_ref().is_some_and(|r| *r != source) {
                return None;
            }
            result = Some(source);
        }
    }
    result
}

fn exporter(root: &Path, exec: &Value) -> Option<Value> {
    let hash = exec["run"]["mesh_sha256"].as_str()?;
    if hash.len() != 64 || !hash.bytes().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let stamp = read_json(root, &format!("checks/cgns-{hash}.json"))?;
    let file = resolve_case_path(root, stamp["expected"].as_str()?).ok()?;
    if crate::validation::sha256(&file).ok()? != exec["run"]["expected_sha256"] {
        return None;
    }
    let v: Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    Some(v["exporter"].clone())
}

fn known(v: &Value) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() <= 128
            && s.bytes().any(|b| b.is_ascii_digit())
            && !s.contains("未记录")
            && !s.contains("未知")
            && !s.to_ascii_lowercase().contains("unknown")
    })
}

fn describe(
    cad: &Value,
    mesh: &Value,
    readback: &Value,
    export: &Value,
    cores: &Value,
    missing: &mut Vec<String>,
) -> Value {
    let mut env = json!({
        "cores":cores,"agent_build":env!("CARGO_PKG_VERSION"),"report_agent":crate::VERSION,
        "freecad":{"version":cad["freecad_version"],"source":"geometry validation"},
        "gmsh":mesh["gmsh_cli"],"gmsh_version_from_report":mesh["gmsh_version"],
        "python":mesh["python"],"python_stages":{"geometry":cad["python"],"mesh":mesh["python"],
            "export":export["python"],"field":readback["python"]},
        "stage_agents":{"geometry":cad["agent_version"],"mesh":mesh["agent_version"],"field":readback["agent_version"]},
        "qflux_core":readback["qflux_core"],"qflux_version":"未记录","source":"artifact_validation"
    });
    if known(&env["qflux_core"]) {
        env["qflux_version"] = json!(format!(
            "TF-QFLUX Core {}",
            env["qflux_core"].as_str().unwrap()
        ));
    }
    for (label, version) in [
        ("几何回读 FreeCAD", &env["freecad"]["version"]),
        ("建网 Gmsh CLI 启动横幅", &env["gmsh"]["version"]),
        ("网格回读 Gmsh API", &env["gmsh_version_from_report"]),
        ("回读 Python", &env["python"]["version"]),
        (
            "CGNS 导出 Python",
            &env["python_stages"]["export"]["version"],
        ),
        ("末场回读 Python", &env["python_stages"]["field"]["version"]),
        ("末场回读 QFLUX Core", &env["qflux_core"]),
        ("几何阶段 Agent", &env["stage_agents"]["geometry"]),
        ("网格阶段 Agent", &env["stage_agents"]["mesh"]),
        ("回读阶段 Agent", &env["stage_agents"]["field"]),
    ] {
        if !known(version) {
            missing.push(format!(
                "{label} 版本未记录：缺少与本次产物匹配的有效阶段记录"
            ));
        }
    }
    if !env["python"]["executable"]
        .as_str()
        .is_some_and(|s| !s.trim().is_empty())
    {
        missing.push("网格回读 Python 解释器路径未记录：无有效 sys.executable".into());
    }
    env
}

pub(super) fn capture(
    root: &Path,
    inputs: &Value,
    checks: &Value,
    missing: &mut Vec<String>,
) -> Value {
    let cad = matching(root, "geometry", &inputs["geometry"]["sha256"]).unwrap_or_default();
    let mesh = matching(root, "mesh", &inputs["mesh"]["sha256"]).unwrap_or_default();
    let exec = &checks["execution"];
    describe(
        &cad,
        &mesh,
        &field(root, exec).unwrap_or_default(),
        &exporter(root, exec).unwrap_or_default(),
        &checks["setup"]["solver"]["cores"],
        missing,
    )
}

#[test]
fn separate_stage_versions_and_do_not_backfill_legacy() {
    let cad = json!({"freecad_version":"1.1.1","agent_version":crate::VERSION});
    let mut mesh = json!({"gmsh_cli":{"version":"5.0.0-git-9294c5a"},"gmsh_version":"4.15.2","agent_version":crate::VERSION,
        "python":{"version":"3.11.4","executable":"test/python"}});
    let field =
        json!({"qflux_core":"5707","agent_version":crate::VERSION,"python":{"version":"3.10.0"}});
    let export = json!({"python":{"version":"3.12.0"}});
    let mut missing = vec![];
    let v = describe(&cad, &mesh, &field, &export, &json!(2), &mut missing);
    assert!(missing.is_empty());
    assert_ne!(v["gmsh"]["version"], v["gmsh_version_from_report"]);
    assert_ne!(v["python_stages"]["export"], v["python"]);
    assert_eq!(v["qflux_version"], "TF-QFLUX Core 5707");
    mesh["gmsh_cli"]["version"] = json!("unknown");
    let old = describe(
        &cad,
        &mesh,
        &Value::Null,
        &Value::Null,
        &json!(2),
        &mut missing,
    );
    assert_eq!(old["qflux_version"], "未记录");
    assert!(missing.iter().any(|m| m.contains("CLI")));
    assert!(missing.iter().any(|m| m.contains("Core")));
}
