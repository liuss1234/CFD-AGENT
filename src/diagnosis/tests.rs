//! A2 诊断回归：20 个历史失败样本的 top-3 命中率与重跑额度控制。

use super::*;

fn sample(stage: &str, log: &str) -> Input {
    Input { stage: stage.into(), log: log.into(), residuals: Vec::new(), state: None }
}

fn temp_root(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("qfa-diagnosis-{}-{name}", crate::run_store::unique_id()));
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// 20 个历史失败样本：每个样本的人工标注根因必须出现在 top-3。
#[test]
fn top3_hit_rate_meets_acceptance() {
    let samples: Vec<(&str, &str, Category)> = vec![
        ("solve", "Error: cannot open case file 03_project/qflux_runs/x/input.qfx\nSolver exit", Category::InputPath),
        ("preprocess", "ICmdImportMesh failed: no such file or directory: 02_mesh/fan.cgns", Category::InputPath),
        ("solve", "License checkout failed for QFLUX_SOLVER, lmgrd 27000 not responding", Category::License),
        ("solve", "许可证不可用：license server timeout", Category::License),
        ("solve", "mpiexec: unable to init hydra, connect refused on port 8676", Category::Mpi),
        ("partition", "MPI rank 3 exited unexpectedly; hostfile not found", Category::Mpi),
        ("solve", "std::bad_alloc: out of memory while assembling matrix", Category::Memory),
        ("solve", "No space left on device while writing 04_results", Category::Memory),
        ("solve", "FATAL: negative volume detected in cell 9182", Category::Mesh),
        ("mesh-verify", "mesh check failed: minSICN <= 0, degenerate tetrahedra", Category::Mesh),
        ("solve", "target boundary condition is not a paired condition: interface_rotor_stator_rotating", Category::Boundary),
        ("solve", "boundary bc-3 not found in region air", Category::Boundary),
        ("solve", "Residual increased 12 times, solution diverged", Category::Divergence),
        ("solve", "NaN detected in momentum equation, floating point exception", Category::Divergence),
        ("validate", "AttributeError: 运行时反射对象参数类型不匹配 (qfxPyApi version mismatch)", Category::SolverVersion),
        ("preprocess", "pyQFlux dll load failed: symbol not found", Category::SolverVersion),
        ("solve", "GUI host not connected; ensure_qflux_host failed", Category::GuiHost),
        ("run-command", "session 已断开，宿主不可用", Category::GuiHost),
        ("solve", "Permission denied while writing 03_project/active_run.json", Category::InputPath),
        ("wait", "process timed out after 3600s", Category::Memory),
    ];
    let mut hits = 0;
    for (stage, log, expected) in &samples {
        let diagnosis = diagnose(&sample(stage, log));
        if diagnosis.hit(*expected) {
            hits += 1;
        } else {
            let found = diagnosis.candidates.iter().map(|candidate| candidate.category.clone()).collect::<Vec<_>>();
            panic!("样本未命中 {expected:?}：{found:?}\n日志：{log}");
        }
        assert!(diagnosis.candidates.len() <= MAX_CANDIDATES);
        assert!(diagnosis.candidates.iter().all(|candidate| !candidate.suggestions.is_empty()));
    }
    let rate = hits as f64 / samples.len() as f64;
    assert!(samples.len() == 20, "失败样本必须为 20 个");
    assert!(rate >= 0.7, "top-3 命中率 {rate:.2} 低于 70%");
}

/// 每条候选都要带证据与可执行建议；没有证据时明确落到 unknown。
#[test]
fn candidates_carry_evidence_and_unknown_is_explicit() {
    let diagnosis = diagnose(&sample("solve", "Error: solver stopped for an unknown reason"));
    assert_eq!(diagnosis.candidates.len(), 1);
    let candidate = diagnosis.top().unwrap();
    assert_eq!(candidate.category, "unknown");
    assert!(!candidate.evidence.is_empty());
    assert!(diagnosis.beta);
    assert!(diagnosis.disclaimer.contains("不是根因证明"));

    let diagnosis = diagnose(&sample("solve", "License checkout failed\nline 2\nlicense error again"));
    let candidate = diagnosis.top().unwrap();
    assert_eq!(candidate.category, "license");
    assert!(candidate.evidence.iter().any(|line| line.contains("第 1 行")));
    assert!(candidate.confidence > 0.0 && candidate.confidence <= 1.0);
}

/// 残差上升/NaN 由序列判定，不依赖日志关键词。
#[test]
fn residual_trend_produces_divergence_candidate() {
    let mut input = sample("solve", "solver finished with code 1");
    input.residuals = (1..=40).map(|iter| (iter, 1.0e-3 * (1.15_f64).powi(iter as i32))).collect();
    let diagnosis = diagnose(&input);
    assert!(diagnosis.hit(Category::Divergence), "{:?}", diagnosis.candidates);

    let mut input = sample("solve", "solver finished with code 1");
    input.residuals = vec![(1, 1.0), (2, f64::NAN)];
    let diagnosis = diagnose(&input);
    assert!(diagnosis.candidates.iter().any(|candidate| candidate.rule == "D12_RESIDUAL_NAN"));
}

/// 同一失败最多重跑一次：未确认禁止、确认后放行一次、再次失败即停止。
#[test]
fn rerun_budget_allows_one_confirmed_attempt() {
    let root = temp_root("rerun");
    let input = sample("solve", "License checkout failed: license server not responding");
    let diagnosis = diagnose(&input);
    record(&root, &diagnosis, &input).unwrap();

    // 首次失败允许用户自行重试，不立刻阻断。
    rerun_gate(&root).unwrap();
    assert!(authorize(&root, &diagnosis.id, false).is_err());
    assert!(authorize(&root, "another-id", true).is_err());

    authorize(&root, &diagnosis.id, true).unwrap();
    rerun_gate(&root).unwrap();
    consume(&root);
    let state = rerun_state(&root);
    assert_eq!(state.reruns, 1);
    assert!(!state.authorized);

    // 同一失败再次出现（streak≥2）时停止自动重跑。
    let again = diagnose(&input);
    record(&root, &again, &input).unwrap();
    let state = rerun_state(&root);
    assert_eq!(state.reruns, 1);
    assert_eq!(state.streak, 2);
    let blocked = rerun_gate(&root).unwrap_err().to_string();
    assert!(blocked.contains("已按诊断重跑过一次"), "{blocked}");
    // 证据变化说明是新失败，额度重置。
    let changed = sample("solve", "License checkout failed: different server message");
    let redo = diagnose(&changed);
    record(&root, &redo, &changed).unwrap();
    assert_eq!(rerun_state(&root).reruns, 0);
    assert_eq!(rerun_state(&root).streak, 1);

    clear(&root);
    assert!(rerun_gate(&root).is_ok());
    let _ = std::fs::remove_dir_all(root);
}

/// 诊断记录落盘，latest.json 与带编号副本同时存在，且失败日志留档。
#[test]
fn diagnosis_is_persisted_with_evidence() {
    let root = temp_root("persist");
    let input = sample("solve", "mpiexec: unable to init hydra");
    let diagnosis = diagnose(&input);
    let path = record(&root, &diagnosis, &input).unwrap();
    assert!(path.is_file());
    assert!(root.join("00_agent/diagnosis/latest.json").is_file());
    assert!(root.join("00_agent/diagnosis/source.log").is_file());
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored["candidates"][0]["category"], "mpi");
    let _ = std::fs::remove_dir_all(root);
}
