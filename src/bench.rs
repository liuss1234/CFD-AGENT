//! v0.1.59 A5 Bench v0：一条命令跑完 mock/契约层，并给出 12 个真实层占位。
//!
//! 只覆盖本地契约层（预检、诊断、报告、复现卡、豁免与重跑额度），不启动 CFD、
//! 不联网、不调用模型；token 消耗记为 0 并注明原因。真实层只记录 `not_run`，
//! 不伪造成功率。所有验收指标都由本次运行结果计算，不写死常量。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

pub const SUITE: &str = "mock";
/// v0.1.60 扩展集：B1/B2/B3 契约用例，不替换发布门禁的 12 条基线。
pub const EXTENSION: &str = "extension";
/// 规格规划 24 个案例：12 个 mock/契约 + 12 个真实可选。真实层无许可证时记 not_run。
pub const PLANNED: usize = 24;
pub const REAL_LAYER: usize = 12;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaseResult {
    pub name: String,
    pub kind: String,
    pub layer: String,
    /// `passed` / `failed` / `not_run`；not_run 不计入失败类别。
    pub status: String,
    pub passed: bool,
    pub expected: Value,
    pub observed: Value,
    pub calls: u32,
    pub manual_interventions: u32,
    pub elapsed_ms: u128,
}

impl CaseResult {
    fn mock(name: &str, kind: &str, passed: bool, expected: Value, observed: Value, calls: u32, manual: u32, elapsed_ms: u128) -> Self {
        Self {
            name: name.into(),
            kind: kind.into(),
            layer: "mock".into(),
            status: if passed { "passed" } else { "failed" }.into(),
            passed,
            expected,
            observed,
            calls,
            manual_interventions: manual,
            elapsed_ms,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    pub suite: String,
    pub agent_version: String,
    pub naming_version: String,
    pub generated_at: String,
    pub planned: usize,
    pub implemented: usize,
    pub not_run: usize,
    pub total: usize,
    pub passed: usize,
    pub first_pass: usize,
    pub calls: u32,
    pub manual_interventions: u32,
    pub elapsed_ms: u128,
    pub tokens: Value,
    pub failure_categories: BTreeMap<String, usize>,
    pub acceptance: Value,
    pub cases: Vec<CaseResult>,
}

fn hit_metric(results: &[CaseResult], name: &str) -> Value {
    let Some(result) = results.iter().find(|result| result.name == name) else {
        return json!({"status": "not_run"});
    };
    let hits = result.observed["hits"].as_u64().unwrap_or(0);
    let total = result.observed["total"].as_u64().unwrap_or(0);
    json!({"status": "measured", "value": format!("{hits}/{total}"), "rate": if total == 0 { 0.0 } else { hits as f64 / total as f64 }})
}

/// 12 个真实层案例：无许可证时不执行，只记录 not_run 与原因。
fn real_layer_cases() -> Vec<CaseResult> {
    let reasons = [
        "真实几何：需要 FreeCAD 与用户模型",
        "真实网格：需要 Gmsh 与验收网格",
        "真实前处理：需要 QFLUX 与 qfxPyApi",
        "真实分区：需要 mpiexec 与许可证",
        "真实求解：需要 QFLUX 许可证",
        "真实合并：需要分区产物",
        "真实后处理：需要监测与场文件",
        "真实诊断：需要真实失败日志",
        "真实预检：需要真实回读报告",
        "真实报告：需要真实结果",
        "真实复现卡：需要真实输入哈希",
        "真实 Bench：需要 CI 许可证，当前人工抽样",
    ];
    reasons
        .iter()
        .enumerate()
        .map(|(index, reason)| CaseResult {
            name: format!("real:{:02}", index + 1),
            kind: "real".into(),
            layer: "real".into(),
            status: "not_run".into(),
            passed: false,
            expected: json!({"layer": "real"}),
            observed: json!({"status": "not_run", "reason": reason}),
            calls: 0,
            manual_interventions: 0,
            elapsed_ms: 0,
        })
        .collect()
}

fn precheck_recall_case() -> CaseResult {
    use crate::precheck::samples;
    let started = Instant::now();
    let cfg = crate::config::Config::default();
    let samples = samples::defect_samples();
    let mut hits = 0usize;
    let mut total = 0usize;
    for (name, mutate, expected) in &samples {
        let (mut mesh, mut setup) = (samples::base_mesh(), samples::base_setup());
        mutate(&mut mesh, &mut setup);
        let case = samples::make(name, Some(mesh), Some(setup), Some(4096));
        let report = crate::precheck::run(&case.root, &cfg).unwrap();
        total += 1;
        if report.findings.iter().any(|finding| finding.code == *expected) {
            hits += 1;
        }
    }
    let rate = hits as f64 / total as f64;
    CaseResult::mock(
        "precheck:defect-recall",
        "precheck",
        rate >= 0.8,
        json!({"recall": ">=80%", "samples": 20}),
        json!({"hits": hits, "total": total, "rate": rate}),
        1,
        0,
        started.elapsed().as_millis(),
    )
}

fn precheck_fp_case() -> CaseResult {
    use crate::precheck::samples;
    let started = Instant::now();
    let cfg = crate::config::Config::default();
    let samples = samples::normal_samples();
    let mut noisy = 0usize;
    for (name, mesh, setup, qfx) in samples.iter() {
        let case = samples::make(name, mesh.clone(), setup.clone(), *qfx);
        let report = crate::precheck::run(&case.root, &cfg).unwrap();
        if report.findings.iter().any(|finding| {
            finding.severity != crate::precheck::Severity::Info
        }) {
            noisy += 1;
        }
    }
    let total = samples.len();
    let rate = noisy as f64 / total as f64;
    CaseResult::mock(
        "precheck:normal-false-positive",
        "precheck",
        rate <= 0.1,
        json!({"false_positive": "<=10%", "samples": 10}),
        json!({"hits": noisy, "total": total, "rate": rate}),
        1,
        0,
        started.elapsed().as_millis(),
    )
}

fn precheck_empty_case() -> CaseResult {
    use crate::precheck::samples;
    let started = Instant::now();
    let case = samples::make("bench-empty", None, None, None);
    let cfg = crate::config::Config::default();
    let blocked = crate::precheck::gate(&case.root, &cfg).is_err();
    let has_code = crate::precheck::run(&case.root, &cfg)
        .map(|report| report.findings.iter().any(|finding| finding.code == "R0_NO_EVIDENCE"))
        .unwrap_or(false);
    CaseResult::mock(
        "precheck:empty-evidence",
        "precheck",
        blocked && has_code,
        json!({"blocked": true, "code": "R0_NO_EVIDENCE"}),
        json!({"blocked": blocked, "code_found": has_code}),
        2,
        0,
        started.elapsed().as_millis(),
    )
}

fn precheck_waiver_case() -> CaseResult {
    use crate::precheck::samples;
    let started = Instant::now();
    let cfg = crate::config::Config::default();
    let mut setup = samples::base_setup();
    setup["measurement"]["diameter_m"] = json!(2.0);
    let case = samples::make("bench-waiver", Some(samples::base_mesh()), Some(setup), Some(4096));
    let blocked = crate::precheck::gate(&case.root, &cfg).is_err();
    let waiver = crate::precheck::add_waiver(
        &case.root,
        "R6_MEASUREMENT_GEOMETRY",
        "bench：检测面几何由上游安装尺寸给出",
        Some("bench".into()),
        Some("solve".into()),
        Some(7),
    )
    .unwrap();
    let allowed = crate::precheck::gate(&case.root, &cfg).is_ok();
    let revoked = crate::precheck::revoke_waiver(&case.root, &waiver.id, Some("bench".into())).unwrap();
    let blocked_again = crate::precheck::gate(&case.root, &cfg).is_err();
    CaseResult::mock(
        "precheck:waiver",
        "waiver",
        blocked && allowed && blocked_again && revoked.revoked_at.is_some() && !waiver.reason.is_empty(),
        json!({"blocked_without_waiver": true, "allowed_with_waiver": true, "blocked_after_revoke": true}),
        json!({"blocked": blocked, "allowed": allowed, "blocked_again": blocked_again, "revoked": revoked.revoked_at.is_some()}),
        4,
        1,
        started.elapsed().as_millis(),
    )
}

fn diagnosis_top3_case() -> CaseResult {
    use crate::precheck::samples;
    let started = Instant::now();
    let samples = samples::diagnosis_samples();
    let mut hits = 0usize;
    let mut total = 0usize;
    for (name, log, expected) in samples {
        let input = crate::diagnosis::Input {
            stage: "solve".into(),
            log: log.into(),
            residuals: Vec::new(),
            state: None,
        };
        let diagnosis = crate::diagnosis::diagnose(&input);
        total += 1;
        if diagnosis.hit(expected) {
            hits += 1;
        } else {
            eprintln!("诊断未命中 {name}：期望 {}，实际 {:?}", expected.as_str(),
                diagnosis.candidates.iter().map(|candidate| candidate.category.clone()).collect::<Vec<_>>());
        }
    }
    let rate = hits as f64 / total as f64;
    CaseResult::mock(
        "diagnosis:top3",
        "diagnosis",
        rate >= 0.7,
        json!({"top3": ">=70%", "samples": 20}),
        json!({"hits": hits, "total": total, "rate": rate}),
        total as u32,
        0,
        started.elapsed().as_millis(),
    )
}

fn rerun_case() -> CaseResult {
    use crate::precheck::samples;
    let started = Instant::now();
    let case = samples::make("bench-rerun", Some(samples::base_mesh()), Some(samples::base_setup()), Some(4096));
    let input = crate::diagnosis::Input { stage: "solve".into(), log: "License checkout failed".into(), residuals: Vec::new(), state: None };
    let diagnosis = crate::diagnosis::diagnose(&input);
    crate::diagnosis::record(&case.root, &diagnosis, &input).unwrap();
    // 人工确认前必须阻断；模型自签（无申请文件）也必须失败。
    let blocked_before = crate::diagnosis::rerun_gate(&case.root, "solve").is_err();
    let self_signed = crate::diagnosis::authorize(&case.root, &diagnosis.id, true).is_err();
    let request = crate::diagnosis::request_rerun(&case.root, &diagnosis.id, Some("bench".into())).unwrap();
    let authorized = crate::diagnosis::authorize(&case.root, &diagnosis.id, true).is_ok();
    let allowed_once = crate::diagnosis::rerun_gate(&case.root, "solve").is_ok();
    crate::diagnosis::consume(&case.root);
    let repeat = crate::diagnosis::diagnose(&input);
    crate::diagnosis::record(&case.root, &repeat, &input).unwrap();
    let second_blocked = crate::diagnosis::rerun_gate(&case.root, "solve").is_err();
    CaseResult::mock(
        "diagnosis:rerun-budget",
        "rerun",
        blocked_before && self_signed && authorized && allowed_once && second_blocked && !request.operator.is_empty(),
        json!({"blocked_before_confirmation": true, "model_cannot_self_sign": true, "one_confirmed_rerun": true, "repeat_blocked": true}),
        json!({"blocked_before": blocked_before, "self_signed_rejected": self_signed, "authorized": authorized, "allowed_once": allowed_once, "second_blocked": second_blocked}),
        7,
        1,
        started.elapsed().as_millis(),
    )
}

fn report_case() -> CaseResult {
    use crate::precheck::samples;
    let started = Instant::now();
    let cfg = crate::config::Config::default();
    let samples = samples::defect_samples();
    let mut generated = 0usize;
    let mut consistent = 0usize;
    for (name, mutate, _) in &samples {
        let (mut mesh, mut setup) = (samples::base_mesh(), samples::base_setup());
        mutate(&mut mesh, &mut setup);
        let case = samples::make(name, Some(mesh), Some(setup), Some(4096));
        let report = crate::report::build(&case.root, &cfg).unwrap();
        generated += 1;
        let sha = report.card.inputs["qfx"]["sha256"].as_str().unwrap_or_default();
        if report.path.is_file()
            && report.html.contains(sha)
            && !report.html.contains("http://")
            && !report.html.contains("https://")
        {
            consistent += 1;
        }
    }
    CaseResult::mock(
        "report:20-cases",
        "report",
        generated == 20 && consistent == 20,
        json!({"generated": "20/20", "numbers_consistent": "20/20", "offline": true}),
        json!({"generated": generated, "consistent": consistent, "hits": consistent, "total": generated}),
        20,
        0,
        started.elapsed().as_millis(),
    )
}

fn repro_case() -> CaseResult {
    use crate::precheck::samples;
    let started = Instant::now();
    let cfg = crate::config::Config::default();
    let case = samples::make("bench-repro", Some(samples::base_mesh()), Some(samples::base_setup()), Some(4096));
    let first = crate::repro::build(&case.root, &cfg).unwrap();
    let second = crate::repro::build(&case.root, &cfg).unwrap();
    let third = crate::repro::build(&case.root, &cfg).unwrap();
    crate::repro::export(&case.root, &third).unwrap();
    let equal = first.deterministic_hash == second.deterministic_hash
        && second.deterministic_hash == third.deterministic_hash;
    CaseResult::mock(
        "repro:deterministic",
        "repro",
        equal && case.root.join("00_agent/repro/card.json").is_file(),
        json!({"hashes_equal": "3/3", "card_exported": true}),
        json!({"equal": equal, "hash": first.deterministic_hash}),
        3,
        0,
        started.elapsed().as_millis(),
    )
}

fn single_case(name: &str, expect_codes: &[&str], mesh: Value, setup: Value) -> CaseResult {
    use crate::precheck::samples;
    let started = Instant::now();
    let case = samples::make(name, Some(mesh), Some(setup), Some(4096));
    let cfg = crate::config::Config::default();
    let report = crate::precheck::run(&case.root, &cfg).unwrap();
    let codes = report.findings.iter().map(|finding| finding.code.clone()).collect::<Vec<_>>();
    let missing = expect_codes.iter().filter(|code| !codes.iter().any(|found| found == *code)).cloned().collect::<Vec<_>>();
    CaseResult::mock(
        name,
        "precheck",
        missing.is_empty(),
        json!({"codes": expect_codes}),
        json!({"codes": codes, "missing": missing}),
        1,
        0,
        started.elapsed().as_millis(),
    )
}

/// 12 个 mock/契约任务。
pub fn run_suite() -> Vec<CaseResult> {
    use crate::precheck::samples;
    let mut results = vec![
        precheck_recall_case(),
        precheck_fp_case(),
        precheck_empty_case(),
        precheck_waiver_case(),
        diagnosis_top3_case(),
        rerun_case(),
        report_case(),
        repro_case(),
    ];
    let mut units_mesh = samples::base_mesh();
    units_mesh["units"] = json!("mm");
    results.push(single_case("precheck:units", &["R1_UNITS_NOT_METRIC"], units_mesh, samples::base_setup()));

    let mut legacy_mesh = samples::base_mesh();
    legacy_mesh["physical_groups"].as_array_mut().unwrap().push(json!({"dimension": 2, "name": "wall_hub"}));
    let mut legacy_setup = samples::base_setup();
    legacy_setup["boundaries"].as_array_mut().unwrap().push(json!("wall_hub"));
    results.push(single_case("precheck:legacy-name", &["R2_LEGACY_BOUNDARY_NAME"], legacy_mesh, legacy_setup));

    let mut unpaired_mesh = samples::base_mesh();
    unpaired_mesh["physical_groups"] = json!([{"dimension": 2, "name": "Wall"}, {"dimension": 2, "name": "interface_rotor_stator_stationary"}]);
    let mut unpaired_setup = samples::base_setup();
    unpaired_setup["boundaries"] = json!(["Wall", "interface_rotor_stator_stationary"]);
    results.push(single_case("precheck:unpaired-interface", &["R2_INTERFACE_UNPAIRED"], unpaired_mesh, unpaired_setup));

    let mut rotation_setup = samples::base_setup();
    rotation_setup["physics"]["omega_rad_s"] = json!(0.0);
    results.push(single_case("precheck:mrf-rotation", &["R7_MRF_NO_ROTATION"], samples::base_mesh(), rotation_setup));
    debug_assert_eq!(results.len(), 12);
    results.extend(real_layer_cases());
    results
}

/// v0.1.60 扩展集：B1 扫描、B2 对比、B3 模板；只跑契约层。
pub fn run_extension() -> Vec<CaseResult> {
    use crate::precheck::samples;
    let mut results = Vec::new();

    // B1 参数映射 6/6（3 合法 + 3 非法）。
    let started = Instant::now();
    let legal = [
        serde_json::json!({"params": [{"case": "a", "values": {"solver.cores": 2}}, {"case": "b", "values": {"solver.cores": 4}}]}),
        serde_json::json!({"csv": "case,physics.inlet_velocity\na,1\nb,2"}),
        serde_json::json!({"params": [{"case": "a", "values": {"mesh.cells": 1000}}, {"case": "b", "values": {"mesh.cells": 2000}}]}),
    ];
    let illegal = [
        serde_json::json!({"params": [{"case": "a", "values": {"unknown.field": 1}}, {"case": "b", "values": {"solver.cores": 2}}]}),
        serde_json::json!({"params": [{"case": "a", "values": {"solver.cores": 0}}, {"case": "b", "values": {"solver.cores": 2}}]}),
        serde_json::json!({"params": [{"case": "a", "values": {"solver.cores": 2}}, {"case": "a", "values": {"solver.cores": 4}}]}),
    ];
    let legal_ok = legal.iter().filter(|value| crate::sweep::parse_cases(value).is_ok()).count();
    let illegal_ok = illegal.iter().filter(|value| crate::sweep::parse_cases(value).is_err()).count();
    results.push(CaseResult::mock(
        "sweep:mapping",
        "sweep",
        legal_ok == 3 && illegal_ok == 3,
        json!({"legal": 3, "illegal": 3}),
        json!({"legal_ok": legal_ok, "illegal_rejected": illegal_ok}),
        6,
        0,
        started.elapsed().as_millis(),
    ));

    // B1 三工况完成 + 失败隔离 + 续跑 + 许可 not_started。
    let started = Instant::now();
    let case = samples::make("bench-sweep", Some(samples::base_mesh()), Some(samples::base_setup()), Some(4096));
    let cfg = crate::config::Config::default();
    let params = json!({"params": [
        {"case": "low", "values": {"physics.inlet_velocity": 1.0, "solver.cores": 2}},
        {"case": "mid", "values": {"physics.inlet_velocity": 2.0, "solver.cores": 4}},
        {"case": "high", "values": {"physics.inlet_velocity": 3.0, "solver.cores": 8}}
    ], "mode": "mock"});
    let sweep = crate::sweep::plan(&case.root, &params).unwrap();
    let first = crate::sweep::run(&case.root, &cfg, &sweep.id, "mock", Some("mid")).unwrap();
    let isolated = first.runs.iter().filter(|run| run.status == "finished").count() == 2
        && first.runs.iter().filter(|run| run.status == "failed").count() == 1;
    let low_before = first.runs.iter().find(|run| run.name == "low").unwrap().finished_at.clone();
    let second = crate::sweep::run(&case.root, &cfg, &sweep.id, "mock", None).unwrap();
    let resumed = second.runs.iter().filter(|run| run.status == "finished").count() == 3
        && second.runs.iter().find(|run| run.name == "low").unwrap().finished_at == low_before;
    results.push(CaseResult::mock(
        "sweep:runs",
        "sweep",
        isolated && resumed,
        json!({"completed": 3, "isolated": true, "resumed": true}),
        json!({"isolated": isolated, "resumed": resumed, "runs": second.runs.len()}),
        4,
        0,
        started.elapsed().as_millis(),
    ));
    let started = Instant::now();
    let real_plan = crate::sweep::plan(&case.root, &params).unwrap();
    let real = crate::sweep::run(&case.root, &cfg, &real_plan.id, "real", None).unwrap();
    let not_started = real.runs.iter().filter(|run| run.status == "not_started").count();
    results.push(CaseResult::mock(
        "sweep:license",
        "sweep",
        not_started == 3 && real.runs.iter().all(|run| run.status != "failed"),
        json!({"not_started": 3, "failed": 0}),
        json!({"not_started": not_started}),
        3,
        0,
        started.elapsed().as_millis(),
    ));

    // B2 对比表 + 10 个差异定位。
    let started = Instant::now();
    let compare_params = json!({"params": [
        {"case": "base", "values": {"solver.cores": 2, "physics.inlet_velocity": 1.0, "physics.rpm": 100.0, "solver.max_iterations": 100}},
        {"case": "variant", "values": {"solver.cores": 8, "physics.inlet_velocity": 3.0, "physics.rpm": 300.0, "solver.max_iterations": 900, "mesh.cells": 500000, "solver.max_residual": 0.00001, "material.density_kg_m3": 1.2}}
    ], "mode": "mock"});
    let compare_sweep = crate::sweep::plan(&case.root, &compare_params).unwrap();
    crate::sweep::run(&case.root, &cfg, &compare_sweep.id, "mock", None).unwrap();
    let compare = crate::compare::build(&case.root, &compare_sweep.id, "base").unwrap();
    let categories = ["setting", "input", "result"]
        .iter()
        .all(|category| compare.diffs.iter().any(|diff| diff.category == *category));
    results.push(CaseResult::mock(
        "compare:diffs",
        "compare",
        compare.rows.len() == 2 && compare.diffs.len() >= 10 && categories,
        json!({"rows": 2, "diffs": 10, "categories": ["setting", "input", "result"]}),
        json!({"rows": compare.rows.len(), "diffs": compare.diffs.len(), "categories": categories}),
        3,
        0,
        started.elapsed().as_millis(),
    ));

    // B3 五类模板 + 导入导出。
    let started = Instant::now();
    let builtin = crate::templates::builtin();
    let kinds = crate::templates::KINDS
        .iter()
        .all(|kind| builtin.iter().any(|template| template.kind == *kind));
    let mut imported = 0;
    for (index, kind) in ["solver", "material", "repair"].iter().enumerate() {
        let mut template = builtin.iter().find(|item| item.kind == *kind).unwrap().clone();
        template.id = format!("bench-{kind}");
        template.version = format!("v0.1.60.{}", index + 1);
        let file = crate::templates::dir(&case.root).join(format!("bench-{kind}.json"));
        std::fs::create_dir_all(crate::templates::dir(&case.root)).unwrap();
        std::fs::write(&file, serde_json::to_vec(&template).unwrap()).unwrap();
        if crate::templates::import(&case.root, &file, None).is_ok()
            && crate::templates::export(&case.root, &template).is_ok()
        {
            imported += 1;
        }
    }
    results.push(CaseResult::mock(
        "template:kinds",
        "template",
        kinds && imported == 3,
        json!({"kinds": 5, "import_export": 3}),
        json!({"kinds": kinds, "import_export": imported}),
        5,
        0,
        started.elapsed().as_millis(),
    ));
    results
}

fn output_dir(args: &[String]) -> PathBuf {
    args.iter()
        .position(|arg| arg == "--out")
        .and_then(|index| args.get(index + 1))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("validation/bench/out"))
}

fn compare_path(args: &[String]) -> Option<PathBuf> {
    args.iter()
        .position(|arg| arg == "--compare")
        .and_then(|index| args.get(index + 1))
        .map(PathBuf::from)
}

fn html(summary: &Summary, previous: Option<&Summary>) -> String {
    let rows = summary
        .cases
        .iter()
        .map(|result| {
            format!(
                "<tr><td>{}</td><td>{}</td><td>{}</td><td class=\"{}\">{}</td><td>{}</td><td>{}</td><td>{}</td><td><code>{}</code></td></tr>",
                crate::report::escape(&result.name),
                crate::report::escape(&result.kind),
                crate::report::escape(&result.layer),
                if result.passed { "ok" } else if result.status == "not_run" { "skip" } else { "bad" },
                match result.status.as_str() { "passed" => "通过", "not_run" => "未运行", _ => "失败" },
                result.calls,
                result.manual_interventions,
                result.elapsed_ms,
                crate::report::escape(&result.observed.to_string())
            )
        })
        .collect::<Vec<_>>()
        .join("");
    let delta = previous
        .map(|old| {
            format!(
                "<p>对比上一版本（{}）：通过 {}/{} → {}/{}，耗时 {} ms → {} ms，人工干预 {} → {}。</p>",
                crate::report::escape(&old.agent_version),
                old.passed,
                old.total,
                summary.passed,
                summary.total,
                old.elapsed_ms,
                summary.elapsed_ms,
                old.manual_interventions,
                summary.manual_interventions
            )
        })
        .unwrap_or_else(|| "<p class=\"muted\">没有可对比的历史结果（首次运行）。</p>".into());
    let categories = summary
        .failure_categories
        .iter()
        .map(|(key, value)| format!("<li>{key}: {value}</li>"))
        .collect::<Vec<_>>()
        .join("");
    format!(
        "<!DOCTYPE html><html lang=\"zh-CN\"><head><meta charset=\"utf-8\"><title>Bench v0 · {suite}</title>\
         <style>{css}</style></head><body>\
         <h1>Bench v0 报告</h1>\
         <p class=\"muted\">套件 {suite} · Agent {agent} · 命名表 {naming} · 生成 {generated}</p>\
         <table><tbody>\
         <tr><td>规划 / 已实现 / 未运行</td><td>{planned} / {implemented} / {not_run}</td></tr>\
         <tr><td>通过 / 总数（mock）</td><td>{passed} / {total}</td></tr>\
         <tr><td>首次通过（无人工干预）</td><td>{first_pass}</td></tr>\
         <tr><td>调用次数 / 人工干预</td><td>{calls} / {manual}</td></tr>\
         <tr><td>总耗时</td><td>{elapsed} ms</td></tr>\
         <tr><td>Token 消耗</td><td>{tokens}</td></tr>\
         <tr><td>验收指标</td><td><code>{acceptance}</code></td></tr>\
         </tbody></table>\
         <h2>版本对比</h2>{delta}\
         <h2>任务明细</h2><table><thead><tr><th>任务</th><th>类型</th><th>层</th><th>结果</th><th>调用</th><th>人工干预</th><th>耗时(ms)</th><th>观测</th></tr></thead><tbody>{rows}</tbody></table>\
         <h2>失败类别</h2><ul>{categories}</ul>\
         <p class=\"muted\">mock/契约层覆盖预检、诊断、报告、复现卡、豁免与重跑额度；真实层因无 CI 许可证记为 not_run，需人工抽样，不宣称真实成功率。</p>\
         </body></html>",
        css = CSS,
        suite = crate::report::escape(&summary.suite),
        agent = crate::report::escape(&summary.agent_version),
        naming = crate::report::escape(&summary.naming_version),
        generated = crate::report::escape(&summary.generated_at),
        planned = summary.planned,
        implemented = summary.implemented,
        not_run = summary.not_run,
        passed = summary.passed,
        total = summary.total,
        first_pass = summary.first_pass,
        calls = summary.calls,
        manual = summary.manual_interventions,
        elapsed = summary.elapsed_ms,
        tokens = crate::report::escape(&summary.tokens.to_string()),
        acceptance = crate::report::escape(&summary.acceptance.to_string()),
        delta = delta,
        rows = rows,
        categories = categories,
    )
}

const CSS: &str = "body{font-family:-apple-system,'Segoe UI',Roboto,'Noto Sans SC',sans-serif;margin:24px auto;max-width:1100px;color:#1f2328;padding:0 16px}\
h1{font-size:22px}h2{font-size:16px;margin-top:24px;border-bottom:1px solid #d0d7de;padding-bottom:4px}\
table{border-collapse:collapse;width:100%;font-size:13px}td,th{border:1px solid #d0d7de;padding:6px 8px;text-align:left;vertical-align:top}\
th{background:#f6f8fa}code{font-family:ui-monospace,Menlo,monospace;font-size:11px}.ok{color:#1a7f37;font-weight:600}.bad{color:#cf222e;font-weight:600}.skip{color:#9a6700;font-weight:600}.muted{color:#57606a}";

/// CLI 入口：解析 `--suite`、`--out`、`--compare`，返回进程退出码。
pub fn cli(args: &[String]) -> Result<i32> {
    let suite = args
        .iter()
        .position(|arg| arg == "--suite")
        .and_then(|index| args.get(index + 1))
        .cloned()
        .or_else(|| args.first().filter(|arg| !arg.starts_with('-')).cloned())
        .unwrap_or_else(|| SUITE.into());
    if suite != SUITE && suite != EXTENSION {
        anyhow::bail!("未知套件 {suite}；支持 mock（发布门禁）与 extension（B1/B2/B3 扩展）");
    }
    let started = Instant::now();
    let results = if suite == EXTENSION { run_extension() } else { run_suite() };
    let mock = results.iter().filter(|result| result.layer == "mock").collect::<Vec<_>>();
    let total = mock.len();
    let passed = mock.iter().filter(|result| result.passed).count();
    let calls = results.iter().map(|result| result.calls).sum();
    let manual = results.iter().map(|result| result.manual_interventions).sum();
    let not_run = results.iter().filter(|result| result.status == "not_run").count();
    let mut failure_categories = BTreeMap::new();
    for result in results.iter().filter(|result| result.status == "failed") {
        *failure_categories.entry(result.kind.clone()).or_insert(0) += 1;
    }
    let acceptance = json!({
        "precheck_recall": hit_metric(&results, "precheck:defect-recall"),
        "precheck_false_positive": hit_metric(&results, "precheck:normal-false-positive"),
        "diagnosis_top3": hit_metric(&results, "diagnosis:top3"),
        "report_generated": hit_metric(&results, "report:20-cases"),
        "repro_hash_consistency": {
            "status": "measured",
            "value": results.iter().find(|result| result.name == "repro:deterministic")
                .map(|result| if result.passed { "3/3" } else { "未通过" }).unwrap_or("not_run")
        },
        "real_chain": if suite == EXTENSION {
            json!({"status": "not_applicable", "reason": "扩展集只覆盖 B1/B2/B3 契约层，不含真实层"})
        } else {
            json!({
                "status": "not_run",
                "cases": REAL_LAYER,
                "reason": "无 CI 许可证；真实层只记录、不伪造，需人工抽样"
            })
        },
        "gate": {
            "passed": mock.iter().all(|result| result.passed),
            "mock_passed": format!("{passed}/{total}"),
        }
    });
    let summary = Summary {
        suite: suite.clone(),
        agent_version: env!("CARGO_PKG_VERSION").into(),
        naming_version: crate::boundary_names::naming_version().into(),
        generated_at: crate::store::now_text(),
        planned: if suite == EXTENSION { results.len() } else { PLANNED },
        implemented: total,
        not_run,
        total,
        passed,
        first_pass: mock.iter().filter(|result| result.passed && result.manual_interventions == 0).count(),
        calls,
        manual_interventions: manual,
        elapsed_ms: started.elapsed().as_millis(),
        tokens: json!({"local_tokens": 0, "reason": "mock/契约层不调用模型；token 消耗在真实链路另行采集"}),
        failure_categories,
        acceptance,
        cases: results.clone(),
    };
    let directory = output_dir(args);
    std::fs::create_dir_all(&directory).with_context(|| format!("无法创建输出目录 {}", directory.display()))?;
    let previous_path = compare_path(args).or_else(|| {
        let latest = directory.join(if suite == EXTENSION { "bench-extension.json" } else { "bench-latest.json" });
        latest.is_file().then_some(latest)
    });
    let previous = previous_path
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<Summary>(&bytes).ok());
    let json_path = directory.join(if suite == EXTENSION { "bench-extension.json".to_string() } else { "bench-latest.json".to_string() });
    std::fs::write(&json_path, serde_json::to_vec_pretty(&serde_json::to_value(&summary)?)?)?;
    // 版本产物文件名稳定，便于跨次对比；扩展集单独命名，不覆盖发布门禁产物。
    let versioned = directory.join(format!(
        "{}-v{}.json",
        if suite == EXTENSION { "bench-extension" } else { "bench" },
        summary.agent_version
    ));
    std::fs::write(&versioned, serde_json::to_vec_pretty(&serde_json::to_value(&summary)?)?)?;
    let html_path = directory.join(if suite == EXTENSION { "bench-extension.html".to_string() } else { "bench-latest.html".to_string() });
    std::fs::write(&html_path, html(&summary, previous.as_ref()))?;
    println!(
        "Bench v0（{}）：规划 {} / 已实现 {} / 未运行 {}，通过 {}/{}，首次通过 {}，调用 {}，人工干预 {}，耗时 {} ms",
        summary.suite, summary.planned, summary.implemented, summary.not_run,
        summary.passed, summary.total, summary.first_pass, summary.calls, summary.manual_interventions, summary.elapsed_ms
    );
    for result in results.iter().filter(|result| result.status == "failed") {
        println!("- 失败：{} 期望 {} 实际 {}", result.name, result.expected, result.observed);
    }
    println!("- JSON：{}", json_path.display());
    println!("- HTML：{}", html_path.display());
    if let Some(old) = previous {
        println!(
            "- 对比 {}：通过 {} → {}，人工干预 {} → {}",
            old.agent_version, old.passed, summary.passed, old.manual_interventions, summary.manual_interventions
        );
    }
    Ok(if passed == total { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一条命令跑完 12 个契约任务，且全部通过；12 个真实层明确记为 not_run。
    #[test]
    fn mock_suite_covers_twelve_tasks_and_marks_real_layer() {
        let results = run_suite();
        let mock = results.iter().filter(|result| result.layer == "mock").collect::<Vec<_>>();
        assert_eq!(mock.len(), 12);
        let failed = mock.iter().filter(|result| !result.passed).map(|result| result.name.clone()).collect::<Vec<_>>();
        assert!(failed.is_empty(), "bench 契约任务失败：{failed:?}");
        assert_eq!(results.iter().filter(|result| result.status == "not_run").count(), REAL_LAYER);
        let acceptance = crate::bench::cli(&["--out".into(), std::env::temp_dir().join(format!("qfa-bench-a-{}", crate::run_store::unique_id())).to_string_lossy().to_string()]).unwrap();
        assert_eq!(acceptance, 0);
    }

    /// v0.1.60 扩展集：B1/B2/B3 全部通过，且不覆盖发布门禁的 mock 产物。
    #[test]
    fn extension_suite_covers_b1_b2_b3_without_replacing_baseline() {
        let results = run_extension();
        assert!(results.iter().all(|result| result.passed), "扩展集失败：{:?}", results.iter().filter(|r| !r.passed).map(|r| &r.name).collect::<Vec<_>>());
        let directory = std::env::temp_dir().join(format!("qfa-bench-ext-{}", crate::run_store::unique_id()));
        let args = vec!["--suite".to_string(), "extension".to_string(), "--out".to_string(), directory.to_string_lossy().to_string()];
        assert_eq!(cli(&args).unwrap(), 0);
        let value: Value = serde_json::from_slice(&std::fs::read(directory.join("bench-extension.json")).unwrap()).unwrap();
        assert_eq!(value["suite"], "extension");
        assert!(value["cases"].as_array().unwrap().len() >= 4);
        assert!(!directory.join("bench-latest.json").exists(), "扩展集不得覆盖 mock 基线产物");
        let _ = std::fs::remove_dir_all(directory);
    }

    /// S2-05/06 环境缺失时只允许 BLOCKED，记录必须含责任人、原因、下一步与证据。
    #[test]
    fn blocked_records_are_complete_and_never_pass() {
        for id in ["S2-05", "S2-06"] {
            let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("validation/release")
                .join(format!("{id}-blocked.json"));
            let value: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(value["status"], "BLOCKED", "{id} 不得写成 PASS");
            for field in ["owner", "reason", "next_step", "review_condition"] {
                assert!(value[field].as_str().is_some_and(|text| !text.trim().is_empty()), "{id} 缺 {field}");
            }
            assert!(value["evidence"].as_array().is_some_and(|items| !items.is_empty()), "{id} 缺证据");
        }
    }

    /// 输出目录可写时，JSON 含 cases[] 与实测指标，HTML 不依赖外部资源。
    #[test]
    fn outputs_are_written_and_offline() {
        let directory = std::env::temp_dir().join(format!("qfa-bench-out-{}", crate::run_store::unique_id()));
        let args = vec!["--out".to_string(), directory.to_string_lossy().to_string()];
        let code = cli(&args).unwrap();
        assert_eq!(code, 0);
        let value: Value = serde_json::from_slice(&std::fs::read(directory.join("bench-latest.json")).unwrap()).unwrap();
        assert_eq!(value["cases"].as_array().unwrap().len(), 24);
        assert_eq!(value["acceptance"]["precheck_recall"]["status"], "measured");
        assert_eq!(value["acceptance"]["real_chain"]["status"], "not_run");
        assert!(value["acceptance"]["precheck_recall"]["value"].as_str().unwrap().ends_with("/20"));
        let page = std::fs::read_to_string(directory.join("bench-latest.html")).unwrap();
        assert!(page.contains("Bench v0"));
        assert!(!page.contains("http://") && !page.contains("https://"));
        let versioned = directory.join(format!("bench-v{}.json", env!("CARGO_PKG_VERSION")));
        assert!(versioned.is_file(), "版本产物文件名必须稳定");
        let _ = std::fs::remove_dir_all(directory);
    }
}
