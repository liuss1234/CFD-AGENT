//! 使用随仓库发布的契约示例；所有节点均为声明，不访问网络或商业软件。
use super::{check::check, Catalog, BUILTIN};
use serde_json::{json, Value};

const LOCAL: &str = include_str!("../../validation/pipeline/local.json");
const BRANCHES: &str = include_str!("../../validation/pipeline/branches.json");
const EXTENSION: &str = include_str!("../../validation/pipeline/example-lab.json");

fn data(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn rejects(route: &Value, expected: &str) {
    let err = check(&route.to_string(), None).unwrap_err();
    assert!(format!("{err:#}").contains(expected), "{err:#}");
}

#[test]
fn topology_is_derived_from_dependencies_not_array_order() {
    let mut r = data(LOCAL);
    r["steps"].as_array_mut().unwrap().reverse();
    let result = check(&r.to_string(), None).unwrap();
    assert_eq!(result.order, ["cad", "grid", "cgns", "solve", "figures"]);
    assert!(result.required_transfers.is_empty());
}

#[test]
fn extension_adds_two_actions_and_a_branch_without_mutating_the_builtin_catalog() {
    assert!(check(BRANCHES, None).is_err());
    let plan = check(BRANCHES, Some(EXTENSION)).unwrap();
    assert_eq!(plan.order.len(), 9);
    assert_eq!(plan.order.first().unwrap(), "cad");
    assert_eq!(plan.order.last().unwrap(), "compare");
    assert_eq!(plan.required_transfers.len(), 4);
    let links = plan
        .required_transfers
        .iter()
        .map(|t| (t.producer.as_str(), t.from.as_str(), t.to.as_str()))
        .collect::<Vec<_>>();
    assert_eq!(
        links,
        [
            ("cad", "control", "compute-a"),
            ("cad", "control", "compute-b"),
            ("post-a", "compute-a", "control"),
            ("post-b", "compute-b", "control")
        ]
    );
    assert!(check(BRANCHES, None).is_err());
}

#[test]
fn transfer_deduplicates_one_artifact_used_twice_on_another_node() {
    let mut r = data(LOCAL);
    r["workers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"second","offers":["Gmsh/mesh.hex8"]}));
    for id in ["copy1", "copy2"] {
        r["steps"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":id,"worker":"second","uses":"Gmsh/mesh.hex8","inputs":["cad"]}));
    }
    let plan = check(&r.to_string(), None).unwrap();
    assert_eq!(plan.required_transfers.len(), 1);
    assert_eq!(plan.required_transfers[0].to, "second");
}

#[test]
fn even_capable_workers_cannot_move_live_gui_sessions() {
    let mut r = data(LOCAL);
    r["workers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"another","offers":["TF-QFLUX/post.native"]}));
    r["steps"][4]["worker"] = json!("another");
    rejects(&r, "不能跨节点传递原生会话");
}

#[test]
fn identical_session_type_does_not_grant_another_provider_access() {
    let mut r = data(LOCAL);
    let mut extra = data(EXTENSION);
    extra["providers"][0]["actions"][0] = json!({
        "id":"export", "inputs":["session:qflux.verified.v1"], "output":"file:plot.v1"
    });
    r["workers"][0]["offers"][4] = json!("ExampleLab/export");
    r["steps"][4]["uses"] = json!("ExampleLab/export");
    let err = check(&r.to_string(), Some(&extra.to_string())).unwrap_err();
    assert!(err.to_string().contains("不能跨软件传递原生会话"));
}

#[test]
fn no_implicit_conversion_and_no_fallback_to_another_backend() {
    let mut r = data(LOCAL);
    r["steps"][3]["inputs"] = json!(["grid"]);
    rejects(&r, "类型不匹配");
    let mut r = data(LOCAL);
    r["steps"][3]["uses"] = json!("Fluent/solve.gui");
    rejects(&r, "未声明");
    let mut r = data(LOCAL);
    r["workers"][0]["offers"].as_array_mut().unwrap().pop();
    rejects(&r, "不提供");
    r["steps"][4]["worker"] = json!("missing");
    rejects(&r, "节点不存在");
}

#[test]
fn cycles_ambiguity_and_missing_inputs_fail_closed() {
    let mut r = data(LOCAL);
    r["steps"][1]["inputs"] = json!([]);
    rejects(&r, "需要 1 个输入");
    r["steps"][1]["inputs"] = json!(["missing"]);
    rejects(&r, "上游不存在");
    r["steps"][1]["id"] = json!("cad");
    rejects(&r, "重复");
    let mut r = data(LOCAL);
    r["workers"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"local","offers":[]}));
    rejects(&r, "重复");
    // 用类型匹配的循环，验证报错来自图校验而非端口校验。
    let same = json!({"schema":1,"providers":[{"id":"Lab","actions":[{"id":"refine","inputs":["file:grid.v1"],"output":"file:grid.v1"}]}]});
    let cycle = json!({"schema":1,"workers":[{"id":"local","offers":["Lab/refine"]}],"steps":[
        {"id":"a","uses":"Lab/refine","worker":"local","inputs":["b"]},
        {"id":"b","uses":"Lab/refine","worker":"local","inputs":["a"]}
    ]});
    let err = check(&cycle.to_string(), Some(&same.to_string())).unwrap_err();
    assert!(err.to_string().contains("循环依赖"));
}

#[test]
fn reject_invalid_schemas_commands_and_shadowed_providers() {
    let mut r = data(LOCAL);
    r["schema"] = json!(2);
    rejects(&r, "版本");
    let mut r = data(LOCAL);
    r["steps"][0]["command"] = json!("unexpected");
    rejects(&r, "unknown field");
    for (key, bad) in [("id", json!("tf-qflux")), ("command", json!("unexpected"))] {
        let mut extra = data(EXTENSION);
        extra["providers"][0][key] = bad;
        assert!(check(LOCAL, Some(&extra.to_string())).is_err());
    }
    let mut extra = data(EXTENSION);
    extra["schema"] = json!(42);
    assert!(check(LOCAL, Some(&extra.to_string())).is_err());
    let mut extra = data(EXTENSION);
    extra["providers"][0]["actions"][0]["output"] = json!("file:mesh");
    assert!(check(LOCAL, Some(&extra.to_string())).is_err());
}

#[test]
fn ui_forms_are_data_driven_and_cannot_have_missing_defaults() {
    let mut c = data(BUILTIN);
    let mut item = c["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["id"] == "TF-QFLUX")
        .unwrap()
        .clone();
    item["id"] = json!("ExampleSolver");
    item["solver_form"]["key"] = json!("Example");
    item["actions"] = json!([]);
    c["providers"].as_array_mut().unwrap().push(item);
    let catalog = Catalog::parse(&c.to_string()).unwrap();
    catalog.validate().unwrap();
    assert!(catalog
        .forms()
        .any(|(k, f)| k == "ExampleSolver" && f.key == "Example"));
    let new_form = c["providers"].as_array_mut().unwrap().last_mut().unwrap();
    new_form["solver_form"]["modes"] = json!([]);
    assert!(Catalog::parse(&c.to_string()).unwrap().validate().is_err());
}
