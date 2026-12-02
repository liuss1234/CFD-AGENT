//! 工作流配置校验与前置条件测试；全部使用临时目录，不依赖外部软件。

use super::*;
use serde_json::json;
use std::path::PathBuf;

fn temp_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "agent-wf-{}-{}-{}",
        tag,
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    root
}

#[test]
fn builtin_config_is_valid() {
    let config = builtin();
    validate(&config).unwrap();
    assert!(load().is_ok());
    // 三个阶段各自只能声明既有工具，不能出现重复阶段名。
    assert_eq!(config.len(), 3);
}

#[test]
fn unknown_tool_is_rejected() {
    let mut config = builtin();
    config[1].tools.push("not_a_real_tool".into());
    let error = validate(&config).unwrap_err().to_string();
    assert!(error.contains("not_a_real_tool"), "{error}");
}

#[test]
fn escaping_or_complex_glob_is_rejected() {
    for spec in [
        "../outside/*.step",
        "/abs/*.step",
        "01_geometry/*/x.step",
        "01_geometry/part.step",
    ] {
        let mut config = builtin();
        config[0].outputs.push(output(spec, "geometry"));
        let error = validate(&config).unwrap_err().to_string();
        assert!(error.contains("glob"), "{spec} 应被拒绝：{error}");
    }
}

#[test]
fn duplicate_stage_name_is_rejected() {
    let mut config = builtin();
    let mut duplicated = config[0].clone();
    duplicated.tools = vec!["run_geometry".into()];
    config.push(duplicated);
    let error = validate(&config).unwrap_err().to_string();
    assert!(error.contains("重复"), "{error}");
}

#[test]
fn empty_any_of_is_rejected() {
    let mut config = builtin();
    config[1].prerequisites = vec![Prerequisite::AnyOf { options: vec![] }];
    let error = validate(&config).unwrap_err().to_string();
    assert!(error.contains("AnyOf"), "{error}");
}

#[test]
fn mesh_prerequisite_requires_an_existing_input() {
    let root = temp_root("empty");
    let error = check_tool("run_mesh", &json!({}), &root).unwrap_err().to_string();
    assert!(error.contains("缺少必要输入"), "{error}");

    std::fs::create_dir_all(root.join("01_geometry")).unwrap();
    std::fs::write(root.join("01_geometry/part.geo"), "// geo").unwrap();
    check_tool("run_mesh", &json!({}), &root).unwrap();

    std::fs::remove_file(root.join("01_geometry/part.geo")).unwrap();
    std::fs::create_dir_all(root.join("02_mesh")).unwrap();
    std::fs::write(root.join("02_mesh/mesh.msh"), "$MeshFormat").unwrap();
    check_tool("run_mesh", &json!({}), &root).unwrap();

    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn explicit_input_skips_prerequisite() {
    let root = temp_root("explicit");
    // 指定 input 时由工具内部校验路径，配置级检查不重复拦截。
    check_tool(
        "run_mesh",
        &json!({"input":"01_geometry/part.step"}),
        &root,
    )
    .unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn tools_without_prerequisites_are_not_blocked() {
    let root = temp_root("no-pre");
    check_tool("run_geometry", &json!({}), &root).unwrap();
    check_tool("qflux_run", &json!({"stage":"solve"}), &root).unwrap();
    check_tool("write_file", &json!({}), &root).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn stage_output_globs_point_into_case_directories() {
    let config = builtin();
    let names: Vec<&str> = config.iter().map(|stage| stage.name.as_str()).collect();
    assert_eq!(names, ["geometry", "mesh", "solve"]);
    let mesh = config.into_iter().find(|stage| stage.name == "mesh").unwrap();
    assert!(mesh
        .outputs
        .iter()
        .all(|spec| spec.path_glob.starts_with("02_mesh/")));
}
