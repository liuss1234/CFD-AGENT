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

/// 重跑必须有人工申请：模型自签拒绝，界面申请后放行一次，再次失败即停止。
#[test]
fn rerun_requires_human_request_and_allows_one_attempt() {
    let root = temp_root("rerun");
    let input = sample("solve", "License checkout failed: license server not responding");
    let diagnosis = diagnose(&input);
    record(&root, &diagnosis, &input).unwrap();

    // 出现失败诊断后，任何重跑都先阻断，首次失败也不再免确认。
    assert!(rerun_gate(&root, "solve").is_err());
    // 模型自签 confirm_rerun=true 但没有人工申请文件时必须拒绝。
    assert!(authorize(&root, &diagnosis.id, true).is_err());
    assert!(authorize(&root, &diagnosis.id, false).is_err());
    assert!(rerun_gate(&root, "solve").is_err());
    // 界面写入人工申请后才允许授权一次，并留下操作者与时间。
    let request = request_rerun(&root, &diagnosis.id, Some("现场工程师".into())).unwrap();
    assert_eq!(request.operator, "现场工程师");
    authorize(&root, &diagnosis.id, true).unwrap();
    let state = rerun_state(&root);
    assert_eq!(state.confirmed_by.as_deref(), Some("现场工程师"));
    assert!(state.confirmed_at.is_some());
    rerun_gate(&root, "solve").unwrap();
    consume(&root);
    let state = rerun_state(&root);
    assert_eq!(state.reruns, 1);
    assert!(!state.authorized);

    // 同一失败再次出现时停止自动重跑。
    let again = diagnose(&input);
    record(&root, &again, &input).unwrap();
    let state = rerun_state(&root);
    assert_eq!(state.reruns, 1);
    assert_eq!(state.streak, 2);
    let blocked = rerun_gate(&root, "solve").unwrap_err().to_string();
    assert!(blocked.contains("已按诊断重跑过一次"), "{blocked}");
    // 证据变化说明是新失败，额度重置。
    let changed = sample("solve", "License checkout failed: different server message");
    let redo = diagnose(&changed);
    record(&root, &redo, &changed).unwrap();
    assert_eq!(rerun_state(&root).reruns, 0);
    assert_eq!(rerun_state(&root).streak, 1);

    clear(&root);
    assert!(rerun_gate(&root, "solve").is_ok());
    let _ = std::fs::remove_dir_all(root);
}

/// 证据行按字符边界截断（中英混排不 panic），并脱敏用户目录/邮箱/IP/长令牌。
#[test]
fn evidence_lines_truncate_on_char_boundary_and_redact() {
    let long = "壁面边界条件".repeat(80);
    let log = format!(
        "license /home/alice/work/case failed for user@example.com at 192.168.1.9 token {} {long}",
        "a".repeat(32)
    );
    let input = sample("solve", &log);
    let diagnosis = diagnose(&input);
    let candidate = diagnosis
        .candidates
        .iter()
        .find(|candidate| candidate.category == Category::License.as_str())
        .expect("应命中许可类");
    let joined = candidate.evidence.join("\n");
    for marker in ["<user>", "<email>", "<ip>", "<token>"] {
        assert!(joined.contains(marker), "证据未脱敏 {marker}：{joined}");
    }
    for line in &candidate.evidence {
        assert!(line.chars().count() <= 260, "证据行未按字符截断：{}", line.chars().count());
    }
    // 契约拒绝与用户取消不进入诊断，避免占用重跑额度。
    assert!(!looks_runtime("拒绝沿用旧结果：尚未产生新的求解输出"));
    assert!(!looks_runtime("已取消等待"));
    assert!(looks_runtime("mpiexec: unable to init hydra"));
}

/// S2-09：12 类敏感样本都脱敏，正常日志不被误伤。
#[test]
fn redaction_covers_twelve_sensitive_categories() {
    let log = [
        "path /home/alice/case",
        "path C:\\Users\\bob\\case",
        "path /opt/qflux/license.lic",
        "email user@example.com",
        "ip 192.168.1.9",
        "ip6 fe80::1",
        "env QFLUX_LICENSE_FILE=27000@lic-server",
        "key sk-abcdefghijklmnop",
        "url https://user:pass@example.com/x",
        "host lic-server.local",
        "hostname build-pc",
        "token aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    ]
    .join("\n");
    let cleaned = redact(&log);
    for marker in ["<user>", "<path>", "<email>", "<ip>", "<ip6>", "<env>", "<key>", "<url>", "<host>", "<token>"] {
        assert!(cleaned.contains(marker), "缺少脱敏标记 {marker}：{cleaned}");
    }
    for secret in ["alice", "bob", "user@example.com", "192.168.1.9", "sk-abcdef", "user:pass", "aaaaaaaaaaaaaaaa"] {
        assert!(!cleaned.contains(secret), "敏感片段未脱敏 {secret}：{cleaned}");
    }
    let normal = "residual 1.2e-4 at iteration 300, mesh cells 330000";
    assert_eq!(redact(normal), normal, "正常日志不应被误伤");
}

/// S2-07：5 个重跑场景审批字段完整，审计导出 2+ 次可解析且无敏感信息。
#[test]
fn rerun_approval_details_and_audit_export_round_trip() {
    let samples = [
        "License checkout failed for user@example.com at 10.0.0.8",
        "mesh import failed: minSICN <= 0",
        "solver diverged: residual NaN",
        "worker crashed: exit code 1",
        "unknown failure without keyword",
    ];
    for (index, text) in samples.iter().enumerate() {
        let root = temp_root(&format!("audit-{index}"));
        let input = sample("solve", text);
        let diagnosis = diagnose(&input);
        record(&root, &diagnosis, &input).unwrap();
        std::fs::create_dir_all(root.join("00_agent/precheck")).unwrap();
        std::fs::write(root.join("00_agent/precheck/latest.json"), r#"{"id":"PC-TEST-0001","findings":[]}"#).unwrap();
        let request = request_rerun(&root, &diagnosis.id, Some("审批人".into())).unwrap();
        assert!(!request.reason.trim().is_empty(), "缺少理由");
        assert!(!request.evidence.is_empty(), "缺少证据");
        assert_eq!(request.precheck_id, "PC-TEST-0001", "缺少预检编号");
        assert!(!request.operator.trim().is_empty(), "缺少操作者");
        assert!(!request.requested_at.trim().is_empty(), "缺少时间");
        authorize(&root, &diagnosis.id, true).unwrap();
        for _ in 0..2 {
            let path = audit_export(&root).unwrap();
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(!text.contains("user@example.com") && !text.contains("10.0.0.8"), "审计泄漏敏感信息：{text}");
            for line in text.lines() {
                let value: Value = serde_json::from_str(line).expect("审计每行必须是合法 JSON");
                assert!(value["kind"].as_str().is_some());
            }
        }
        clear(&root);
    }
}

/// S2-08：minSICN 的 4 种大小写变体都能命中网格类，不能因关键词大小写永不命中。
#[test]
fn minsicn_case_variants_are_matched() {
    for variant in ["minSICN", "minsicn", "MinSICN", "MINSICN"] {
        let input = sample("solve", &format!("mesh check failed: {variant} <= 0"));
        let diagnosis = diagnose(&input);
        assert!(
            diagnosis
                .candidates
                .iter()
                .any(|candidate| candidate.category == Category::Mesh.as_str()),
            "{variant} 未命中网格类"
        );
    }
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

/// 真实失败路径：工具名 qflux_run 落盘为 solve 阶段，闸门必须拦截；申请文件在案例外。
#[test]
fn tool_failure_normalizes_stage_and_blocks_real_gate() {
    use crate::precheck::samples;
    let case = samples::make(
        "diag-stage",
        Some(samples::base_mesh()),
        Some(samples::base_setup()),
        Some(4096),
    );
    let (diagnosis, text) = from_failure(
        &case.root,
        "qflux_run",
        "License checkout failed: license server not responding",
    )
    .expect("运行期失败应生成诊断");
    assert_eq!(diagnosis.stage, "solve");
    assert_eq!(rerun_state(&case.root).stage, "solve");
    assert!(text.contains("重跑"), "诊断文本应提示人工确认：{text}");
    assert!(!request_path(&case.root).starts_with(&case.root), "申请文件必须移出案例目录");
    assert!(rerun_gate(&case.root, "solve").is_err());
    assert!(rerun_gate(&case.root, "mesh").is_ok());
    request_rerun(&case.root, &diagnosis.id, Some("集成测试".into())).unwrap();
    authorize(&case.root, &diagnosis.id, true).unwrap();
    rerun_gate(&case.root, "solve").unwrap();
    clear(&case.root);
    assert!(!request_path(&case.root).exists(), "成功后应清理申请文件");
}

/// S0-2：案例内 rerun.json / rerun-request.json 一律不认，模型换参数也不能清零额度。
#[test]
fn case_internal_rerun_files_and_manual_args_cannot_reset_quota() {
    use crate::precheck::samples;
    use std::sync::atomic::AtomicBool;
    use std::sync::Arc;
    let case = samples::make(
        "quota-forgery",
        Some(samples::base_mesh()),
        Some(samples::base_setup()),
        Some(4096),
    );
    let (diagnosis, _) = from_failure(&case.root, "qflux_run", "License checkout failed").unwrap();
    let before = rerun_state(&case.root);
    // 伪造案例内状态与申请：闸门只能读应用配置目录，必须继续阻断。
    let case_diag = dir(&case.root);
    std::fs::create_dir_all(&case_diag).unwrap();
    std::fs::write(
        case_diag.join("rerun.json"),
        serde_json::to_vec(&serde_json::json!({"signature": before.signature, "diagnosis_id": diagnosis.id, "stage": "solve", "reruns": 0, "streak": 1, "authorized": true, "updated_at": "x"})).unwrap(),
    )
    .unwrap();
    std::fs::write(
        case_diag.join("rerun-request.json"),
        serde_json::to_vec(&serde_json::json!({"diagnosis_id": diagnosis.id, "operator": "模型伪造", "requested_at": "x"})).unwrap(),
    )
    .unwrap();
    assert!(authorize(&case.root, &diagnosis.id, true).is_err(), "案例内申请不得被接受");
    assert!(rerun_gate(&case.root, "solve").is_err(), "案例内状态不得放行");

    // 手动 qflux_diagnose 换 stage/log 只出结论，不改额度。
    let mut cfg = crate::config::Config::default();
    let mut wf = crate::workflow::Workflow::default();
    wf.reset(case.root.to_string_lossy().to_string());
    let cancel = Arc::new(AtomicBool::new(false));
    let mut emit = |_event: crate::tools::ToolEv| {};
    let mut ctx = crate::tools::ToolCtx { cfg: &mut cfg, wf: &mut wf, cancel: &cancel, emit: &mut emit };
    let text = tool(
        &serde_json::json!({"stage": "mesh"}),
        &mut ctx,
    )
    .unwrap();
    assert!(text.contains("未改变重跑额度"), "{text}");
    assert_eq!(rerun_state(&case.root).signature, before.signature);
    assert_eq!(rerun_state(&case.root).reruns, before.reruns);
    clear(&case.root);
}

#[test]
fn finite_timing_logs_are_not_divergence_evidence() {
    let text = "EqnSolveInfo timer for 65 iterations on 2 nodes\nInfo: finite values\ninformation\nbanana\ninf_count=0";
    let clean = diagnose(&sample("solve", text));
    assert!(clean.candidates.iter().all(|c| c.rule != "D7_DIVERGENCE"));
    for value in ["NaN", "-Inf", "+INFINITY", "1.#INF"] {
        let msg = format!("{text}\ncontinuity = {value}");
        let d = diagnose(&sample("solve", &msg));
        let c = d.candidates.iter().find(|c| c.rule == "D7_DIVERGENCE").unwrap();
        assert_eq!(c.evidence.len(), 1);
        assert!(c.evidence[0].contains(value));
    }
}
