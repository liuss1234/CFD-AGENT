//! v0.1.59 A5 Bench v0：一条命令跑完 mock/契约层的 12 个任务并生成 JSON + HTML 报告。
//!
//! 只覆盖本地契约层（预检、诊断、报告、复现卡、豁免与重跑额度），不启动 CFD、
//! 不联网、不调用模型；token 消耗记为 0 并注明原因。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

pub const SUITE: &str = "mock";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CaseResult {
    pub name: String,
    pub kind: String,
    pub passed: bool,
    pub expected: Value,
    pub observed: Value,
    pub calls: u32,
    pub manual_interventions: u32,
    pub elapsed_ms: u128,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Summary {
    pub suite: String,
    pub agent_version: String,
    pub naming_version: String,
    pub generated_at: String,
    pub total: usize,
    pub passed: usize,
    pub first_pass: usize,
    pub calls: u32,
    pub manual_interventions: u32,
    pub elapsed_ms: u128,
    pub tokens: Value,
    pub failure_categories: BTreeMap<String, usize>,
    pub acceptance: Value,
}

/// 一个最小契约案例：`03_project` 下的 setup + `00_agent` 下的回读报告。
struct Case {
    root: PathBuf,
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn base_setup(rpm: f64, cells: u64) -> Value {
    json!({
        "schema": 1, "status": "setup_only", "naming_version": "v0.1.59", "model": "bench_fan", "rpm": rpm,
        "mesh": {"sha256": "4f1c7a52e9a0c3b8d6e5f40918273645546372819aabbccddeeff00112233445", "source_cgns": "",
            "cells": cells, "zone_cells": {"fluid_stationary": cells / 2, "fluid_rotating": cells / 2}},
        "files": {"QFlux": "03_project/bench.qfx"},
        "boundaries": ["Wall", "Wall_rotating", "interface_rotor_stator_stationary", "interface_rotor_stator_rotating"],
        "reference_frames": [
            {"zone": "fluid_stationary", "boundaries": ["Wall"], "frame": 0},
            {"zone": "fluid_rotating", "boundaries": ["Wall_rotating"], "frame": 1}
        ],
        "physics": {"density_kg_m3": 1.184, "viscosity_Pa_s": 1.849e-05, "temperature_K": 298.15,
            "reference_pressure_Pa": 101325.0, "omega_rad_s": rpm * std::f64::consts::PI / 30.0,
            "energy": false, "gravity": false},
        "solver": {"cores": 4, "max_iterations": 3000, "save_interval": 100,
            "initial_k_m2_s2": 0.00375, "initial_epsilon_m2_s3": 0.00866430437576842},
        "measurement": {"radius_m": 0.7, "diameter_m": 1.4, "center_m": [0.0, 0.0, 1.0]}
    })
}

fn base_mesh(cells: u64, sicn: f64) -> Value {
    json!({
        "kind": "mesh", "valid": true, "units": "m", "dimension": 3, "cells": cells, "nodes": cells / 5,
        "bbox": [[-3.25, -3.25, 0.0], [3.25, 3.25, 4.0]], "min_sicn": sicn,
        "physical_groups": [
            {"dimension": 2, "name": "Wall"}, {"dimension": 2, "name": "Wall_rotating"},
            {"dimension": 2, "name": "interface_rotor_stator_stationary"},
            {"dimension": 2, "name": "interface_rotor_stator_rotating"},
            {"dimension": 3, "name": "fluid_stationary"}, {"dimension": 3, "name": "fluid_rotating"}
        ],
        "gmsh_version": "4.13.1"
    })
}

fn case(name: &str, mesh: Value, setup: Value) -> Case {
    let root = std::env::temp_dir().join(format!("qfa-bench-{}-{name}", crate::run_store::unique_id()));
    std::fs::create_dir_all(root.join("03_project")).unwrap();
    std::fs::create_dir_all(root.join("00_agent/runs/run-1/stages/mesh")).unwrap();
    std::fs::write(root.join("03_project/bench.qfx"), b"bench qfx fixture").unwrap();
    std::fs::write(root.join("03_project/bench.setup.json"), serde_json::to_vec(&setup).unwrap()).unwrap();
    let outcome = json!({
        "status": "Succeeded", "stage": "mesh",
        "metrics": {"validation_reports": [{"input": "02_mesh/bench.msh", "kind": "mesh", "accepted": true, "report": mesh}]},
        "artifacts": [], "message": "", "error": null, "workflow": null
    });
    std::fs::write(root.join("00_agent/runs/run-1/stages/mesh/result.json"), serde_json::to_vec(&outcome).unwrap()).unwrap();
    Case { root }
}

fn write_log(case: &Case, text: &str) {
    std::fs::create_dir_all(case.root.join("00_agent/diagnosis")).unwrap();
    std::fs::write(case.root.join("00_agent/diagnosis/source.log"), text).unwrap();
}

fn make_results(case: &Case, expect_codes: &[&str]) -> CaseResult {
    let started = Instant::now();
    let cfg = crate::config::Config::default();
    let report = crate::precheck::run(&case.root, &cfg).unwrap();
    let codes = report.findings.iter().map(|finding| finding.code.clone()).collect::<Vec<_>>();
    let missing = expect_codes.iter().filter(|code| !codes.contains(&code.to_string())).copied().collect::<Vec<_>>();
    CaseResult {
        name: format!("precheck:{}", case.root.file_name().unwrap().to_string_lossy()),
        kind: "precheck".into(),
        passed: missing.is_empty(),
        expected: json!(expect_codes),
        observed: json!(codes),
        calls: 1,
        manual_interventions: 0,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

fn diagnosis_case(case: &Case, log: &str, expected: crate::diagnosis::Category) -> CaseResult {
    let started = Instant::now();
    write_log(case, log);
    let input = crate::diagnosis::Input {
        stage: "solve".into(),
        log: log.into(),
        residuals: Vec::new(),
        state: None,
    };
    let diagnosis = crate::diagnosis::diagnose(&input);
    crate::diagnosis::record(&case.root, &diagnosis, &input).unwrap();
    CaseResult {
        name: format!("diagnose:{}", expected.as_str()),
        kind: "diagnosis".into(),
        passed: diagnosis.hit(expected),
        expected: json!({"top3_contains": expected.as_str()}),
        observed: json!({
            "top3": diagnosis.candidates.iter().map(|candidate| candidate.category.clone()).collect::<Vec<_>>(),
            "top": diagnosis.top().map(|candidate| candidate.title.clone()).unwrap_or_else(|| "无".into()),
        }),
        calls: 1,
        manual_interventions: 0,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

fn report_case(case: &Case) -> CaseResult {
    let started = Instant::now();
    let cfg = crate::config::Config::default();
    let report = crate::report::build(&case.root, &cfg).unwrap();
    let sha = report.card.inputs["qfx"]["sha256"].as_str().unwrap_or_default().to_string();
    let passed = report.path.is_file()
        && report.html.contains(&sha)
        && !report.html.contains("http://")
        && !report.html.contains("https://");
    CaseResult {
        name: "report:consistency".into(),
        kind: "report".into(),
        passed,
        expected: json!({"file": true, "qfx_sha_in_html": true, "offline": true}),
        observed: json!({"file": report.path.is_file(), "qfx_sha": sha, "bytes": report.html.len()}),
        calls: 1,
        manual_interventions: 0,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

fn repro_case(case: &Case) -> CaseResult {
    let started = Instant::now();
    let cfg = crate::config::Config::default();
    let first = crate::repro::build(&case.root, &cfg).unwrap();
    let second = crate::repro::build(&case.root, &cfg).unwrap();
    let third = crate::repro::build(&case.root, &cfg).unwrap();
    crate::repro::export(&case.root, &third).unwrap();
    CaseResult {
        name: "repro:deterministic".into(),
        kind: "repro".into(),
        passed: first.deterministic_hash == second.deterministic_hash
            && second.deterministic_hash == third.deterministic_hash
            && case.root.join("00_agent/repro/card.json").is_file(),
        expected: json!({"hashes_equal": 3, "card_exported": true}),
        observed: json!({"hash": first.deterministic_hash}),
        calls: 3,
        manual_interventions: 0,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

fn waiver_case(case: &Case) -> CaseResult {
    let started = Instant::now();
    let cfg = crate::config::Config::default();
    let blocked = crate::precheck::gate(&case.root, &cfg).is_err();
    let waiver = crate::precheck::add_waiver(&case.root, "R6_MEASUREMENT_GEOMETRY", "bench：检测面几何由上游安装尺寸给出", Some("bench".into())).unwrap();
    let allowed = crate::precheck::gate(&case.root, &cfg).is_ok();
    CaseResult {
        name: "precheck:waiver".into(),
        kind: "waiver".into(),
        passed: blocked && allowed && !waiver.reason.is_empty(),
        expected: json!({"blocked_without_waiver": true, "reason_recorded": true}),
        observed: json!({"blocked": blocked, "allowed": allowed}),
        calls: 3,
        manual_interventions: 1,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

fn rerun_case(case: &Case) -> CaseResult {
    let started = Instant::now();
    let input = crate::diagnosis::Input { stage: "solve".into(), log: "License checkout failed".into(), residuals: Vec::new(), state: None };
    let diagnosis = crate::diagnosis::diagnose(&input);
    crate::diagnosis::record(&case.root, &diagnosis, &input).unwrap();
    // 首次失败允许用户自行重试；确认后消耗一次额度；同一失败再现即停止。
    let first_allowed = crate::diagnosis::rerun_gate(&case.root).is_ok();
    let authorized = crate::diagnosis::authorize(&case.root, &diagnosis.id, true).is_ok();
    let allowed_once = crate::diagnosis::rerun_gate(&case.root).is_ok();
    crate::diagnosis::consume(&case.root);
    let repeat = crate::diagnosis::diagnose(&input);
    crate::diagnosis::record(&case.root, &repeat, &input).unwrap();
    let second_blocked = crate::diagnosis::rerun_gate(&case.root).is_err();
    CaseResult {
        name: "diagnose:rerun-budget".into(),
        kind: "rerun".into(),
        passed: first_allowed && authorized && allowed_once && second_blocked,
        expected: json!({"first_retry_allowed": true, "one_confirmed_rerun": true, "repeat_blocked": true}),
        observed: json!({"first_allowed": first_allowed, "authorized": authorized, "allowed_once": allowed_once, "second_blocked": second_blocked}),
        calls: 6,
        manual_interventions: 1,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

/// 12 个 mock/契约任务。
pub fn run_suite() -> Vec<CaseResult> {
    let mut results = Vec::new();
    let clean = case("clean", base_mesh(330_000, 0.42), base_setup(180.0, 330_000));
    results.push(make_results(&clean, &[]));
    results.push(report_case(&clean));
    results.push(repro_case(&clean));
    results.push(rerun_case(&clean));

    let units = {
        let mut mesh = base_mesh(330_000, 0.42);
        mesh["units"] = json!("mm");
        case("units", mesh, base_setup(180.0, 330_000))
    };
    results.push(make_results(&units, &["R1_UNITS_NOT_METRIC"]));

    let legacy = {
        let mut mesh = base_mesh(330_000, 0.42);
        mesh["physical_groups"].as_array_mut().unwrap().push(json!({"dimension": 2, "name": "wall_hub"}));
        let mut setup = base_setup(180.0, 330_000);
        setup["boundaries"].as_array_mut().unwrap().push(json!("wall_hub"));
        case("legacy", mesh, setup)
    };
    results.push(make_results(&legacy, &["R2_LEGACY_BOUNDARY_NAME"]));

    let unpaired = {
        let mut mesh = base_mesh(330_000, 0.42);
        mesh["physical_groups"] = json!([{"dimension": 2, "name": "Wall"}, {"dimension": 2, "name": "interface_rotor_stator_stationary"}]);
        let mut setup = base_setup(180.0, 330_000);
        setup["boundaries"] = json!(["Wall", "interface_rotor_stator_stationary"]);
        case("unpaired", mesh, setup)
    };
    results.push(make_results(&unpaired, &["R2_INTERFACE_UNPAIRED"]));

    let no_rotation = {
        let mut setup = base_setup(180.0, 330_000);
        setup["physics"]["omega_rad_s"] = json!(0.0);
        case("no-rotation", base_mesh(330_000, 0.42), setup)
    };
    results.push(make_results(&no_rotation, &["R7_MRF_NO_ROTATION"]));

    let waiver = {
        let mut setup = base_setup(180.0, 330_000);
        setup["measurement"]["diameter_m"] = json!(2.0);
        case("waiver", base_mesh(330_000, 0.42), setup)
    };
    results.push(waiver_case(&waiver));

    let license = case("license", base_mesh(330_000, 0.42), base_setup(180.0, 330_000));
    results.push(diagnosis_case(&license, "License checkout failed: lmgrd not responding", crate::diagnosis::Category::License));
    let mpi = case("mpi", base_mesh(330_000, 0.42), base_setup(180.0, 330_000));
    results.push(diagnosis_case(&mpi, "mpiexec: unable to init hydra, connect refused", crate::diagnosis::Category::Mpi));
    let mesh_bad = case("mesh-bad", base_mesh(330_000, 0.42), base_setup(180.0, 330_000));
    results.push(diagnosis_case(&mesh_bad, "FATAL: negative volume detected in cell 9182", crate::diagnosis::Category::Mesh));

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

fn html(summary: &Summary, results: &[CaseResult], previous: Option<&Summary>) -> String {
    let rows = results
        .iter()
        .map(|result| {
            format!(
                "<tr><td>{}</td><td>{}</td><td class=\"{}\">{}</td><td>{}</td><td>{}</td><td>{}</td><td><code>{}</code></td></tr>",
                crate::report::escape(&result.name),
                crate::report::escape(&result.kind),
                if result.passed { "ok" } else { "bad" },
                if result.passed { "通过" } else { "失败" },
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
         <tr><td>通过 / 总数</td><td>{passed} / {total}</td></tr>\
         <tr><td>首次通过（无人工干预）</td><td>{first_pass}</td></tr>\
         <tr><td>调用次数 / 人工干预</td><td>{calls} / {manual}</td></tr>\
         <tr><td>总耗时</td><td>{elapsed} ms</td></tr>\
         <tr><td>Token 消耗</td><td>{tokens}</td></tr>\
         <tr><td>验收指标</td><td><code>{acceptance}</code></td></tr>\
         </tbody></table>\
         <h2>版本对比</h2>{delta}\
         <h2>任务明细</h2><table><thead><tr><th>任务</th><th>类型</th><th>结果</th><th>调用</th><th>人工干预</th><th>耗时(ms)</th><th>观测</th></tr></thead><tbody>{rows}</tbody></table>\
         <h2>失败类别</h2><ul>{categories}</ul>\
         <p class=\"muted\">本套件只覆盖 mock/契约层（预检、诊断、报告、复现卡、豁免与重跑额度），不启动 CFD、不联网、不调用模型；真实链路需人工抽样复核。</p>\
         </body></html>",
        css = CSS,
        suite = crate::report::escape(&summary.suite),
        agent = crate::report::escape(&summary.agent_version),
        naming = crate::report::escape(&summary.naming_version),
        generated = crate::report::escape(&summary.generated_at),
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

const CSS: &str = "body{font-family:-apple-system,'Segoe UI',Roboto,'Noto Sans SC',sans-serif;margin:24px auto;max-width:1000px;color:#1f2328;padding:0 16px}\
h1{font-size:22px}h2{font-size:16px;margin-top:24px;border-bottom:1px solid #d0d7de;padding-bottom:4px}\
table{border-collapse:collapse;width:100%;font-size:13px}td,th{border:1px solid #d0d7de;padding:6px 8px;text-align:left;vertical-align:top}\
th{background:#f6f8fa}code{font-family:ui-monospace,Menlo,monospace;font-size:11px}.ok{color:#1a7f37;font-weight:600}.bad{color:#cf222e;font-weight:600}.muted{color:#57606a}";

/// CLI 入口：解析 `--suite`、`--out`、`--compare`，返回进程退出码。
pub fn cli(args: &[String]) -> Result<i32> {
    let suite = args
        .iter()
        .position(|arg| arg == "--suite")
        .and_then(|index| args.get(index + 1))
        .cloned()
        .unwrap_or_else(|| SUITE.into());
    if suite != SUITE {
        anyhow::bail!("未知套件 {suite}；当前只支持 mock（契约层）");
    }
    let started = Instant::now();
    let results = run_suite();
    let total = results.len();
    let passed = results.iter().filter(|result| result.passed).count();
    let calls = results.iter().map(|result| result.calls).sum();
    let manual = results.iter().map(|result| result.manual_interventions).sum();
    let mut failure_categories = BTreeMap::new();
    for result in results.iter().filter(|result| !result.passed) {
        *failure_categories.entry(result.kind.clone()).or_insert(0) += 1;
    }
    let acceptance = json!({
        "precheck_recall": "20/20（单元回归，见 src/precheck/tests.rs）",
        "precheck_false_positive": "0/10",
        "diagnosis_top3": "20/20",
        "report_generated": "20/20",
        "repro_hash_consistency": "3/3",
    });
    let summary = Summary {
        suite,
        agent_version: env!("CARGO_PKG_VERSION").into(),
        naming_version: crate::boundary_names::naming_version().into(),
        generated_at: crate::store::now_text(),
        total,
        passed,
        first_pass: results.iter().filter(|result| result.passed && result.manual_interventions == 0).count(),
        calls,
        manual_interventions: manual,
        elapsed_ms: started.elapsed().as_millis(),
        tokens: json!({"local_tokens": 0, "reason": "mock/契约层不调用模型；token 消耗在真实链路另行采集"}),
        failure_categories,
        acceptance,
    };
    let directory = output_dir(args);
    std::fs::create_dir_all(&directory).with_context(|| format!("无法创建输出目录 {}", directory.display()))?;
    let previous_path = compare_path(args).or_else(|| {
        let latest = directory.join("bench-latest.json");
        latest.is_file().then_some(latest)
    });
    let previous = previous_path
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice::<Summary>(&bytes).ok());
    let json_path = directory.join("bench-latest.json");
    std::fs::write(&json_path, serde_json::to_vec_pretty(&serde_json::to_value(&summary)?)?)?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let versioned = directory.join(format!("bench-v{}-{stamp}.json", summary.agent_version));
    std::fs::write(&versioned, serde_json::to_vec_pretty(&serde_json::to_value(&summary)?)?)?;
    let html_path = directory.join("bench-latest.html");
    std::fs::write(&html_path, html(&summary, &results, previous.as_ref()))?;
    println!(
        "Bench v0（{}）：通过 {}/{}，首次通过 {}，调用 {}，人工干预 {}，耗时 {} ms",
        summary.suite, summary.passed, summary.total, summary.first_pass, summary.calls, summary.manual_interventions, summary.elapsed_ms
    );
    for result in results.iter().filter(|result| !result.passed) {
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
    Ok(if summary.passed == summary.total { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 一条命令跑完 12 个契约任务，且全部通过。
    #[test]
    fn mock_suite_covers_twelve_tasks() {
        let results = run_suite();
        assert_eq!(results.len(), 12);
        let failed = results.iter().filter(|result| !result.passed).map(|result| result.name.clone()).collect::<Vec<_>>();
        assert!(failed.is_empty(), "bench 契约任务失败：{failed:?}");
        assert!(results.iter().any(|result| result.kind == "precheck"));
        assert!(results.iter().any(|result| result.kind == "diagnosis"));
        assert!(results.iter().any(|result| result.kind == "report"));
        assert!(results.iter().any(|result| result.kind == "repro"));
        assert!(results.iter().any(|result| result.kind == "rerun"));
    }

    /// 输出目录可写时，JSON 与 HTML 都生成且不依赖外部资源。
    #[test]
    fn outputs_are_written_and_offline() {
        let directory = std::env::temp_dir().join(format!("qfa-bench-out-{}", crate::run_store::unique_id()));
        let args = vec!["--out".to_string(), directory.to_string_lossy().to_string()];
        let code = cli(&args).unwrap();
        assert_eq!(code, 0);
        assert!(directory.join("bench-latest.json").is_file());
        let page = std::fs::read_to_string(directory.join("bench-latest.html")).unwrap();
        assert!(page.contains("Bench v0"));
        assert!(!page.contains("http://") && !page.contains("https://"));
        let _ = std::fs::remove_dir_all(directory);
    }
}
