//! QFLUX 调度、独立回读、GUI 脚本检查及阶段归档。

use crate::adapters::{self, QStage};
use crate::workflow::{Stage, StepStatus};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{Ordering};
use crate::tools::{ToolEv, DIR_PROJECT, DIR_RESULTS, ToolCtx};
use crate::tools::common::{validate_tool_args, run_and_report_with_outcome as run_and_report, get_str};
use crate::tools::common::paths::{case_root, resolve_path};
use crate::tools::solver::validation::{apply_solve_check, read_residuals, verify_solve_with_logs, result_data_dir, validate_final_field, final_field, record_solve_evidence};

pub(crate) mod validation;
pub(super) mod recipe;
pub(crate) mod project;
pub(crate) mod monitors;

/// GUI 正常求解也会重写 QFX。只读确认末场路径与日志/核心工程一致，不能据此宣称已收敛。
pub(crate) fn completed_gui_field(project: &Path, result: &Path) -> bool {
    let Some(dir) = project.parent() else {
        return false;
    };
    let (Ok(qfx), Ok(dat)) = (project.canonicalize(), result.canonicalize()) else {
        return false;
    };
    crate::run_store::input_for_run(dir)
        .is_ok_and(|p| p.canonicalize().is_ok_and(|path| path == qfx))
        && validation::verification_memory(dir).is_ok()
        && final_field(dir)
            .is_ok_and(|(i, p)| i > 0 && p.canonicalize().is_ok_and(|path| path == dat))
}

/// 求解核验统一入口。
///
/// 本机 QFLUX 只把残差打印到标准输出，因此除 `core/data/*-Residual.dat` 外，
/// 同时把 `<案例>/logs` 交给核验逻辑做残差回退解析；收敛门槛优先取工程 case JSON。
pub(super) fn solve_check(ctx: &ToolCtx, dir: &Path) -> validation::SolveCheck {
    let logs = case_root(ctx).join("logs");
    verify_solve_with_logs(
        dir,
        ctx.cfg.qflux.residual_tolerance,
        &[logs.as_path()],
    )
}

/// A2 诊断用：目录内各残差文件的末段迭代历史（迭代号, 该步最大残差）。只读。
pub(crate) fn residual_history(dir: &Path) -> Vec<(u64, f64)> {
    let mut history = read_residuals(dir)
        .into_iter()
        .flat_map(|series| series.history)
        .collect::<Vec<_>>();
    history.sort_by_key(|(iter, _)| *iter);
    let start = history.len().saturating_sub(120);
    history[start..].to_vec()
}

/// 把求解结果（从工程目录 / 案例根）复制到 04_results
fn collect_results(src_dir: &Path, results: &Path) -> Result<Vec<String>> {
    let mut copied = Vec::new();
    let Ok(entries) = std::fs::read_dir(src_dir) else {
        return Ok(copied);
    };
    if std::fs::create_dir_all(results).is_err() {
        bail!("无法创建结果目录：{}", results.display());
    }
    for e in entries.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let ext = p
            .extension()
            .map(|x| x.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if !matches!(
            ext.as_str(),
            "dat" | "res" | "plt" | "vtk" | "csv" | "tec" | "out" | "ens" | "chk"
        ) {
            continue;
        }
        if p.file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.rsplit('-').next())
            .and_then(|part| part.parse::<u64>().ok())
            == Some(0)
        {
            continue;
        }
        let Some(name) = p.file_name().map(|s| s.to_string_lossy().to_string()) else {
            continue;
        };
        std::fs::copy(&p, results.join(&name))
            .with_context(|| format!("结果复制失败：{}", p.display()))?;
        if crate::validation::sha256(&p)? != crate::validation::sha256(&results.join(&name))? {
            bail!("归档期间源文件改变：{}", p.display());
        }
        copied.push(name);
    }
    Ok(copied)
}

/// 仅在求解或合并通过残差验收后归档结果；失败工况不创建 04_results。
pub(super) fn archive_qflux_results(
    stage: QStage,
    verified: bool,
    root: &Path,
    project: &Path,
) -> Result<Vec<String>> {
    if !verified || !matches!(stage, QStage::Solve | QStage::Recombine) {
        return Ok(Vec::new());
    }
    let results = root.join(DIR_RESULTS);
    let relative = PathBuf::from("runs").join(crate::run_store::unique_id());
    let destination = results.join(&relative);
    std::fs::create_dir_all(&destination)?;
    let source = result_data_dir(project);
    let copied = collect_results(&source, &destination)?;
    if copied.is_empty() {
        bail!("没有可归档的本次结果，未更新 latest.json");
    }
    let files=copied.iter().map(|name|Ok(json!({"name":name,"source":source.join(name),"sha256":crate::validation::sha256(&destination.join(name))?,"bytes":destination.join(name).metadata()?.len()}))).collect::<Result<Vec<_>>>()?;
    let source_record = project.join("run.json");
    let provenance = if source_record.exists() {
        serde_json::from_slice::<Value>(&std::fs::read(source_record)?)?
    } else {
        json!({"legacy":true})
    };
    let manifest = json!({"directory":relative.to_string_lossy().replace('\\',"/"),"source_directory":project,"files":files,"provenance":provenance});
    crate::run_store::write_json(&destination.join("manifest.json"), &manifest)?;
    crate::run_store::write_json(&results.join("latest.json"), &manifest)?;
    Ok(copied
        .iter()
        .map(|name| relative.join(name).to_string_lossy().into_owned())
        .collect())
}

pub(super) fn tool_qflux_run(args: &Value, ctx: &mut ToolCtx, outcome: &mut super::outcome::ToolOutcome) -> Result<String> {
    if !(1..=4096).contains(&ctx.cfg.qflux.cores) {
        bail!("QFLUX 核数必须是 1 到 4096 的整数");
    }
    let stage_s = get_str(args, "stage").ok_or_else(|| anyhow::anyhow!("缺少参数 stage"))?;
    let stage = QStage::parse(&stage_s).ok_or_else(|| {
        anyhow::anyhow!("stage 必须是 preprocess / partition / solve / recombine")
    })?;
    let root = case_root(ctx);
    if !root.is_dir() {
        bail!("案例目录不存在：{}", root.display());
    }
    // 分区/合并同样是求解入口：失败后重跑必须有人工申请，额度按阶段计数。
    // preprocess 只读网格，不进入求解额度；solve 由 workflow_config::prepare 的 solve_gate 统一处理。
    let quota_stage = match stage {
        QStage::Partition => Some("partition"),
        QStage::Recombine => Some("recombine"),
        _ => None,
    };
    if let Some(stage_key) = quota_stage {
        crate::diagnosis::rerun_gate(&root, stage_key)?;
        crate::diagnosis::consume(&root);
    }
    let case_name = match get_str(args, "case") {
        Some(c) => c.trim_end_matches(".case").to_string(),
        None => root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "case".into()),
    };
    let qfx = if stage == QStage::Preprocess {
        match get_str(args, "qfx") {
            Some(p) => Some(resolve_path(ctx, &p)?),
            None => adapters::find_first(&root.join(DIR_PROJECT), &["qfx"])
                .or_else(|| adapters::find_first(&root, &["qfx"])),
        }
    } else {
        None
    };
    if stage == QStage::Preprocess && qfx.is_none() {
        bail!("没有 .qfx 工程文件，请把工程文件放到 {DIR_PROJECT}/ 或指定 qfx 参数");
    }

    // 工程文件与 QFLUX case 统一在 03_project 目录中运行
    let project = root.join(DIR_PROJECT);
    std::fs::create_dir_all(&project)?;
    // 每次前处理使用新的完整运行目录，避免较新的旧残差/场混入本次验收。
    let cwd = if stage == QStage::Preprocess {
        let qfx = qfx.as_ref().context("前处理缺少 QFX")?;
        if !qfx.is_file() || qfx.metadata()?.len() == 0 {
            bail!("QFX 不存在或为空：{}", qfx.display());
        }
        crate::workflow_config::start(ctx.wf,outcome)?;
        crate::run_store::prepare(&project, qfx)?
    } else {
        crate::run_store::active(&project)?
    };
    let qfx = if stage == QStage::Preprocess {
        // 实测本机 .qfx 为未压缩 tar 归档；uiToCore 只接受解包后的工程目录，
        // 因此先解包到运行目录下的 ui_case，再交给前处理阶段。
        Some(adapters::unpack_qfx_if_archive(
            &cwd.join("input.qfx"),
            &cwd.join("ui_case"),
        )?)
    } else {
        qfx
    };
    if adapters::qflux_is_serial(ctx.cfg) {
        match stage {
            QStage::Partition => {
                let memory =
                    adapters::resolve_core_memory(&cwd.join(adapters::CORE_SUBDIR).join("case"))?;
                outcome.artifact(&root, &memory, "core_case", None, false, None);
                let (_, ui_stage)=crate::workflow_config::execution(outcome)?;
                let idx = ctx.wf.begin_step(ui_stage, "QFLUX 分区");
                ctx.wf.end_step(
                    idx,
                    true,
                    format!("串行模式跳过 partition；CASE={}", memory.display()),
                );
                let _ = (ctx.emit)(ToolEv::Stage(ctx.wf.stage.label().to_string()));
                return Ok(format!(
                    "串行模式：已确认 CASE {}，跳过不支持单核的 partition.exe。",
                    memory.display()
                ));
            }
            QStage::Recombine => {
                let (_, ui_stage)=crate::workflow_config::execution(outcome)?;
                let idx = ctx.wf.begin_step(ui_stage, "QFLUX 结果核验（串行）");
                let before = crate::validation::snapshot(&[result_data_dir(&cwd)], &["dat"]);
                let mut check = solve_check(ctx, &cwd);
                record_solve_evidence(ctx, &cwd, &before, &check, outcome);
                validate_final_field(ctx, &cwd, &mut check, outcome);
                outcome.metrics.insert("solve_check".into(), json!({"passed":check.ok,"detail":check.detail}));
                crate::workflow_config::verified_result(ctx.wf,outcome,check.ok)?;
                ctx.wf.end_step(idx, check.ok, check.detail.clone());
                let _ = (ctx.emit)(ToolEv::Stage(ctx.wf.stage.label().to_string()));
                let copied = archive_qflux_results(stage, check.ok, &root, &cwd)?;
                let archived = if copied.is_empty() {
                    String::new()
                } else {
                    format!("\n已归档到 {DIR_RESULTS}/：{}", copied.join("、"))
                };
                let message = format!(
                    "串行模式：qcore 已直接写出结果，无需 recombine.exe。求解核验：{}{}",
                    check.detail, archived
                );
                return if check.ok {
                    Ok(message)
                } else {
                    Err(anyhow::anyhow!(message))
                };
            }
            _ => {}
        }
    }
    let spec = adapters::qflux_cmd(ctx.cfg, stage, &cwd, &case_name, qfx.as_deref())?;
    let (title, ui_stage)=crate::workflow_config::execution(outcome)?;
    // 求解默认不限时（长时运算），其余阶段沿用通用命令超时
    let timeout_mins = if stage == QStage::Solve {
        ctx.cfg.qflux.solve_timeout_mins
    } else {
        ctx.cfg.command_timeout_mins
    };
    // 启动前预检（标准案例模板的一部分）：求解动辄数分钟，
    // 先把「白跑一整轮」的常见参数问题提前暴露给用户和模型。
    let mut preflight: Vec<String> = Vec::new();
    if stage == QStage::Solve {
        let cores = ctx.cfg.qflux.cores.max(1) as usize;
        let avail = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(cores);
        if cores > avail {
            preflight.push(format!(
                "核数 {cores} 超过本机逻辑核心数 {avail}，超订会明显拖慢求解"
            ));
        }
        let tol = ctx.cfg.qflux.residual_tolerance;
        if tol >= 1e-2 {
            preflight.push(format!(
                "残差阈值 {tol} 偏松，求解验收只能证明“数值稳定”，正式结论建议 ≤1e-3"
            ));
        }
        let core_case = cwd.join(adapters::CORE_SUBDIR).join("case");
        if !core_case.is_dir() {
            preflight.push(format!(
                "未找到 {}，请先完成前处理再求解",
                core_case.display()
            ));
        }
        for note in &preflight {
            let _ = (ctx.emit)(ToolEv::Log(format!("启动前预检：{note}")));
        }
    }
    let outputs_before = crate::validation::snapshot(
        &[cwd.join(adapters::CORE_SUBDIR).join("data"), cwd.clone()],
        &["dat"],
    );
    if stage == QStage::Solve {
        crate::workflow_config::start(ctx.wf,outcome)?;
    }
    let memory_before = crate::validation::snapshot(&[cwd.join(adapters::CORE_SUBDIR).join("case")], &["memory"]);
    let mut rep = run_and_report(ctx, &spec, &title, ui_stage, timeout_mins, Some(outcome))?;
    if !preflight.is_empty() {
        // 预检结论随工具结果返回，避免模型只看到“跑完了”而忽略参数风险
        rep.content = format!("预检：{}\n{}", preflight.join("；"), rep.content);
    }
    let mut verified = true;
    if rep.ok {
        match stage {
            QStage::Preprocess => {
                let memory =
                    adapters::resolve_core_memory(&cwd.join(adapters::CORE_SUBDIR).join("case"))?;
                crate::run_store::ready(&project, &cwd, &memory)?;
                let fresh = crate::validation::changed(&memory, &memory_before).unwrap_or(false);
                outcome.artifact(&root, &memory, "core_case", Some(Stage::Preprocess), fresh, None);
                crate::workflow_config::verified_result(ctx.wf,outcome,true)?;
            }
            QStage::Partition => {
                crate::workflow_config::verified_result(ctx.wf,outcome,true)?;
            }
            QStage::Solve => {
                // 退出码只说明进程结束；必须用残差与数据产物核验后才算完成
                let mut check = solve_check(ctx, &cwd);
                if check.ok {
                    let fresh = final_field(&cwd).is_ok_and(|(_, path)| {
                        crate::validation::changed(&path, &outputs_before).unwrap_or(false)
                    }) && read_residuals(&result_data_dir(&cwd)).iter().all(|series| {
                        crate::validation::changed(
                            &result_data_dir(&cwd).join(&series.file),
                            &outputs_before,
                        )
                        .unwrap_or(false)
                    });
                    if !fresh {
                        check.ok = false;
                        check
                            .detail
                            .push_str("；本次没有更新残差和完整末场，拒绝沿用旧结果");
                    }
                }
                record_solve_evidence(ctx, &cwd, &outputs_before, &check, outcome);
                validate_final_field(ctx, &cwd, &mut check, outcome);
                outcome.metrics.insert("solve_check".into(), json!({"passed":check.ok,"detail":check.detail}));
                rep.content
                    .push_str(&format!("\n求解核验：{}", check.detail));
                verified = apply_solve_check(&mut ctx.wf, &check);
            }
            QStage::Recombine => {
                // 防止未收敛案例在单独执行 recombine 后绕过 solve 阶段的归档门禁。
                let mut check = solve_check(ctx, &cwd);
                record_solve_evidence(ctx, &cwd, &outputs_before, &check, outcome);
                validate_final_field(ctx, &cwd, &mut check, outcome);
                outcome.metrics.insert("solve_check".into(), json!({"passed":check.ok,"detail":check.detail}));
                rep.content
                    .push_str(&format!("\n合并后求解核验：{}", check.detail));
                verified = check.ok;
                crate::workflow_config::verified_result(ctx.wf,outcome,check.ok)?;
                if !check.ok {
                    if let Some(step) = ctx.wf.steps.last_mut() {
                        step.status = StepStatus::Err;
                        step.note.push_str(&format!("；{}", check.detail));
                    }
                }
            }
        }
        let _ = (ctx.emit)(ToolEv::Stage(ctx.wf.stage.label().to_string()));
        // 求解 / 合并完成后，把结果文件复制到 04_results 作为交付物
        let copied = archive_qflux_results(stage, verified, &root, &cwd)?;
        if !copied.is_empty() {
            let mut shown = copied.clone();
            shown.truncate(8);
            rep.content.push_str(&format!(
                "\n已归档结果到 {DIR_RESULTS}/：{}{}",
                shown.join("、"),
                if copied.len() > shown.len() {
                    format!(" 等 {} 个文件", copied.len())
                } else {
                    String::new()
                }
            ));
        }
    } else if stage == QStage::Solve {
        // 进程本身失败时也明确落入失败阶段，避免状态停留在“求解中”。
        crate::workflow_config::verified_result(ctx.wf,outcome,false)?;
        let _ = (ctx.emit)(ToolEv::Stage(ctx.wf.stage.label().to_string()));
    }
    rep.ok &= verified;
    rep.into_result()
}

/// QFX/任意外部网格的只读检查不应改变本案例网格基线。只有独立验收通过且匹配
/// 当前 setup 的米制 CGNS 和源哈希，才能确认 MSH 转换后生成的这个新输入。
fn validated_setup_mesh(root: &Path, input: &Path, digest: &str) -> bool {
    let Some((_, setup)) = crate::precheck::latest_setup(root) else { return false };
    let Some(raw) = setup.pointer("/mesh/source_cgns").and_then(Value::as_str) else { return false };
    let (Ok(mesh), Ok(actual), Ok(source), Ok(base)) = (
        root.join(crate::tools::DIR_MESH).canonicalize(), input.canonicalize(),
        root.join(raw).canonicalize(), root.canonicalize()
    ) else { return false };
    mesh.starts_with(&base) && actual.starts_with(&mesh) && source == actual
        && actual.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("cgns"))
        && setup.pointer("/mesh/sha256").and_then(Value::as_str) == Some(digest)
}

/// 仅在独立回读通过、CGNS 读前读后摘要一致时调用；既有 setup 仍严格按路径与摘要绑定。
fn accept_checked_cgns(
    ctx: &mut ToolCtx, input: &Path, digest: &str, report: &Value, outcome: &mut super::outcome::ToolOutcome,
) -> Result<String> {
    let root = case_root(ctx);
    let can_init = project::register(&root, input, digest, report)?;
    let mut hint = String::new();
    let fresh = can_init && ctx.cfg.qflux.live_gui && crate::precheck::latest_setup(&root).is_none();
    // 写入网格检查脚本会撤销旧验收；独立回读后重建当前网格基线。
    // 新工程的 setup 由 save_project 生成，不能要求 init_project 之前已存在。
    if ctx.wf.geometry_done && (fresh || validated_setup_mesh(&root, input, digest)) {
        if can_init && ctx.wf.mesh_done {
            if let Some(manifest) = report["expected"].as_str() {
                crate::reuse::extend_export(ctx.cfg, ctx.wf, input, Path::new(manifest), digest)?;
            }
        }
        ctx.wf.mesh_done = true;
        let metric = if fresh { "validated_init_mesh" } else { "validated_setup_mesh" };
        outcome.metrics.insert(metric.into(), json!(true));
    }
    if can_init && ctx.cfg.qflux.live_gui && ctx.wf.mesh_done {
        if let Some(next) = crate::handoff::resume(ctx.wf) {
            hint = format!("\n{next}");
        }
    }
    Ok(hint)
}

/// 独立回读只能执行固定验收脚本，不能由模型借此提交任意后台 API 代码。
pub(super) fn tool_qflux_validate(args: &Value, ctx: &mut ToolCtx, outcome: &mut super::outcome::ToolOutcome) -> Result<String> {
    outcome.stage = Some(ctx.wf.stage);
    let exe = ctx.cfg.qflux.check_exe.trim();
    if exe.is_empty() { bail!("独立验收未启动：请先在设置页点「自动探测运行时」或手动配置与 qfxPyApi 匹配的解释器；不会根据 python38.dll 的存在猜测兼容性"); }
    let input = resolve_path(ctx, &get_str(args,"input").context("缺少 input")?)?;
    let expected = resolve_path(ctx, &get_str(args,"expected").context("缺少 expected")?)?;
    let extension = input.extension().map(|value| value.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    // .ccm 是厂商原生网格，独立验收脚本只读 QFX/CGNS/MSH，必须先用 ccm2qfx 转换。
    if extension == "ccm" {
        let converter = Path::new(ctx.cfg.qflux.root.trim())
            .join(if cfg!(windows) { "ccm2qfx.exe" } else { "ccm2qfx" });
        if converter.is_file() {
            bail!(
                "检测到 .ccm 网格「{}」：独立验收只接受 QFX/CGNS/MSH，不能直接回读 .ccm。请先用安装目录中的 {} 将其转换为 .qfx（参数以该工具 --help 为准），再把生成的 .qfx 作为 input 重新验收；不要用 write_file 伪造 .qfx，也不要声称网格已完成。",
                input.display(),
                converter.display()
            );
        }
        bail!(
            "检测到 .ccm 网格「{}」：独立验收只接受 QFX/CGNS/MSH。请先用 QFLUX 的 ccm2qfx 转换（安装根目录未找到 ccm2qfx.exe，请确认配置的 QFLUX 根目录），再用生成的 .qfx 重新验收；不要用 write_file 伪造 .qfx。",
            input.display()
        );
    }
    if !matches!(extension.as_str(), "qfx" | "cgns" | "msh") || !input.is_file() {
        bail!("验收输入必须为已有的 QFX/CGNS/MSH 文件");
    }
    if !expected.is_file() {
        bail!("expected 必须为已有 JSON 清单");
    }
    // 先校验清单结构，避免空壳 JSON 直接进入厂商验收脚本。
    validate_expected_manifest(&expected)?;
    let manifest_before = crate::validation::sha256(&expected)?;
    if !Path::new(ctx.cfg.qflux.root.trim()).is_dir() { bail!("请先配置有效的 QFLUX 安装根目录"); }
    if ctx.cancel.load(Ordering::SeqCst) {
        outcome.status = super::outcome::ToolStatus::Cancelled;
        bail!("已取消，未启动独立验收");
    }
    let before = crate::validation::sha256(&input)?;
    let directory = case_root(ctx).join(crate::store::DIR_AGENT).join("checks");
    std::fs::create_dir_all(&directory)?;
    let stamp = crate::run_store::unique_id();
    let script = directory.join(format!("qflux-handoff-{stamp}.py"));
    let output = directory.join(format!("qflux-handoff-{stamp}"));
    std::fs::write(&script, include_bytes!("../../assets/skills/freecad-gmsh-qflux/scripts/qflux_handoff.py"))?;
    // 解释器参数模板必须与 exe 配套：pyQFlux 需要 `file` 子命令，普通 python 直接执行脚本。
    let template = if ctx.cfg.qflux.check_args_template.trim().is_empty() {
        crate::adapters::default_check_args_template(exe)
    } else {
        ctx.cfg.qflux.check_args_template.trim()
    };
    let vars = vec![
        ("exe", exe.to_string()),
        ("script", script.to_string_lossy().to_string()),
    ];
    let mut spec = crate::adapters::spec_from_template(
        exe,
        template,
        &vars,
        Some(PathBuf::from(&ctx.cfg.qflux.root)),
    );
    spec.args.extend([input.to_string_lossy().into(),"--expected".into(),expected.to_string_lossy().into(),
        "--output-dir".into(),output.to_string_lossy().into(),"--qflux-directory".into(),ctx.cfg.qflux.root.clone()]);
    if extension=="qfx" { spec.args.push("--open-case".into()); }
    spec.cwd = Some(PathBuf::from(&ctx.cfg.qflux.root));
    let label = "执行方式：独立后台只读验收，不更新当前 GUI，也不保存输入工程";
    ctx.wf.push_log(label);
    (ctx.emit)(ToolEv::Log(label.into()));
    let process = crate::process::run(&spec,&ctx.cancel,crate::process::Limits::with_timeout(2),|_stderr,line| {
        ctx.wf.push_log(line);
        (ctx.emit)(ToolEv::Log(line.to_string()));
    })?;
    outcome.process("qflux_validation", &process);
    if crate::validation::sha256(&input)? != before { bail!("独立验收后源文件发生变化，拒绝判定通过，请检查输入文件及外部工具"); }
    if crate::validation::sha256(&expected)? != manifest_before {
        bail!("验收期间配套清单发生变化，请核对后重验");
    }
    let report_path = output.join("check.json");
    if !process.success { bail!("独立验收失败；这是后台回读结果，当前 GUI 未更新。诊断目录：{}",output.display()); }
    if std::fs::metadata(&report_path)?.len()>8*1024*1024 { bail!("验收报告异常过大"); }
    let report: Value = serde_json::from_slice(&std::fs::read(&report_path)?)?;
    outcome.report(&input, "qflux_input", &report, report["validation"]["passed"].as_bool()==Some(true));
    if report["validation"]["passed"].as_bool()!=Some(true) { bail!("验收脚本未提供通过证据：{}",report_path.display()); }
    outcome.artifact(&case_root(ctx), &input, "qflux_input", None, false, Some(&before));
    let hint = if extension == "cgns" {
        accept_checked_cgns(ctx, &input, &before, &report, outcome)?
    } else if extension == "qfx" && ctx.cfg.qflux.live_gui {
        crate::handoff::checked_project(ctx.wf, &input, &before)
            .map(|next| format!("\n{next}")).unwrap_or_default()
    } else { String::new() };
    Ok(format!("{label}\n独立验收通过：{}\n报告：{}\n本结果不证明接口耦合、收敛或当前 GUI 已更新。{hint}",report["validation"],report_path.display()))
}

/// 校验 expected 清单的必填结构，避免把空壳 JSON 当作验收依据。
///
/// 契约来自 `references/qflux-handoff.md`：units 为非空字符串；
/// regions 为非空对象，每项含正整数 cells / nodes 与非空 boundaries（名称 → 计数）。
fn validate_expected_manifest(path: &Path) -> Result<()> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("无法读取 expected 清单：{}", path.display()))?;
    let value: Value = serde_json::from_str(&text)
        .with_context(|| format!("expected 不是合法 JSON：{}", path.display()))?;
    let object = value.as_object().context("expected 顶层必须是 JSON 对象")?;
    match object.get("units") {
        Some(Value::String(units)) if !units.trim().is_empty() => {}
        Some(_) => bail!("expected.units 必须为非空字符串"),
        None => bail!("expected 缺少 units（长度单位，如 m / mm）"),
    }
    let regions = object
        .get("regions")
        .and_then(Value::as_object)
        .context("expected 缺少 regions 对象（形如 {\"fluid\": {...}}）")?;
    if regions.is_empty() {
        bail!("expected.regions 不能为空");
    }
    for (name, region) in regions {
        let region = region
            .as_object()
            .with_context(|| format!("expected.regions.{name} 必须是对象"))?;
        for key in ["cells", "nodes"] {
            match region.get(key).and_then(Value::as_u64) {
                Some(count) if count > 0 => {}
                _ => bail!("expected.regions.{name}.{key} 必须为正整数"),
            }
        }
        let boundaries = region
            .get("boundaries")
            .and_then(Value::as_object)
            .with_context(|| format!("expected.regions.{name} 缺少 boundaries 对象"))?;
        if boundaries.is_empty() {
            bail!("expected.regions.{name}.boundaries 不能为空");
        }
        for (boundary, count) in boundaries {
            if count.as_u64().unwrap_or(0) == 0 {
                bail!("expected.regions.{name}.boundaries.{boundary} 必须为正整数计数");
            }
        }
    }
    Ok(())
}

/// GUI 脚本必须使用当前宿主上下文，禁止把独立进程生命周期命令带进 GUI。
pub(crate) fn validate_qflux_gui_code(code: &str) -> Result<()> {
    if code.trim().is_empty() || code.len() > 2 * 1024 * 1024 {
        bail!("QFLUX GUI 代码为空或超过 2 MiB，请拆分为短步骤");
    }
    let compact: String = code.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    // 实时脚本与固定动作执行同一规则；缺少 UI 控件时不改走场景或外部绘图。
    if ["icmdexportpostimageoffscreen", "icmdgetpostscenejsonoffscreen", "offscreen_renderer",
        "matplotlib", "pyvista", "vtkrenderwindow", "paraview.simple"]
        .iter().any(|name| compact.contains(name)) {
        bail!("报告图片仅从 TF-QFLUX 后处理窗口和 Residual 窗口直接导出，请用 export_slice；没有窗口时标记缺图，不离屏绘制。");
    }
    if ["qxapp.initialize(", "qxapp.finalize(", "os._exit(", "sys.exit("].iter().any(|name| compact.contains(name)) {
        bail!("这是独立进程的初始化/退出代码，不能直接放进当前 GUI。请去掉生命周期命令，使用 qflux_execute 操作已初始化的当前工程；离线回读由独立验收入口执行。");
    }
    Ok(())
}

/// 读取实时脚本；只读取原有允许范围内文件，不把路径直接交给厂商 API 任意读盘。
pub(crate) fn qflux_script_source(raw: &str, ctx: &ToolCtx) -> Result<String> {
    let args: Value = serde_json::from_str(raw)?;
    validate_tool_args("qflux_execute", &args)?;
    if args.get("action").is_some() {
        return recipe::source(&args, ctx);
    }
    if args.as_object().is_some_and(|obj| obj.keys().any(|k| !matches!(k.as_str(), "code" | "script" | "operation_id" | "purpose"))) {
        bail!("固定参数需要指定 action，不能与 code 或 script 混用");
    }
    let code = get_str(&args, "code");
    let script = get_str(&args, "script");
    let text = match (code, script) {
        (Some(code), None) => code,
        (None, Some(script)) => {
            let path = resolve_path(ctx, &script)?;
            if path.extension().is_none_or(|extension| !extension.to_string_lossy().eq_ignore_ascii_case("py")) {
                bail!("实时脚本应为 .py 文件");
            }
            if std::fs::metadata(&path)?.len() > 2 * 1024 * 1024 { bail!("脚本超过 2 MiB，请拆分"); }
            // S2-01：UTF-16 脚本按 BOM/零字节特征解码后再校验，不能整份拒绝。
            crate::textdecode::decode(&std::fs::read(path)?)
        }
        _ => bail!("qflux_execute 的 code 与 script 必须二选一，且不得为空"),
    };
    let text = text.trim_start_matches('\u{feff}').to_string();
    validate_qflux_gui_code(&text)?;
    Ok(text)
}

/// 中止记录是否仍然阻止核验：只有中止时间之后没有更新的末场才阻止。
///
/// 时间不可判定（记录缺 `cancelled_at`、产物不可读）时保守阻止，避免把旧产物当成完成结果。
fn cancel_blocks_verify(state: &Value, field: Option<&std::path::Path>) -> bool {
    let cancelled = state["cancelled_at"]
        .as_str()
        .and_then(|text| chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").ok())
        .and_then(|naive| naive.and_local_timezone(chrono::Local).single())
        .map(|time| time.timestamp());
    let modified = field
        .and_then(|path| std::fs::metadata(path).ok())
        .and_then(|meta| meta.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|delta| delta.as_secs() as i64);
    match (cancelled, modified) {
        (Some(cancelled), Some(modified)) => modified <= cancelled + 2,
        _ => true,
    }
}

/// 和 qflux_run 共用独立场校验器。只启动回读，不启动求解或改写工程。
pub(super) fn tool_qflux_verify(ctx: &mut ToolCtx, outcome: &mut super::outcome::ToolOutcome) -> Result<String> {
    let result = verify_current_run(ctx, outcome);
    if result.is_err() {
        // 即使提前退出（旧指针、中止、损坏文件），也不能沿用上次完成状态。
        if ctx.wf.solve_done || ctx.wf.post_done {
            crate::workflow_config::solve_result(ctx.wf, false)?;
        }
        ctx.wf.solve_done = false;
        ctx.wf.post_done = false;
    }
    result
}

fn verify_current_run(ctx: &mut ToolCtx, outcome: &mut super::outcome::ToolOutcome) -> Result<String> {
    let root = case_root(ctx);
    if !root.is_dir() {
        bail!("案例目录不存在：{}", root.display());
    }
    let project = root.join(DIR_PROJECT);
    if !project.is_dir() {
        bail!("尚未创建 {DIR_PROJECT}，请先完成几何建模与前处理");
    }
    let dir = crate::run_store::active(&project)
        .context("当前没有通过前处理验收的运行目录，请先执行 qflux_run stage=preprocess")?;
    let memory = validation::verification_memory(&dir)?;
    let tolerance = ctx.cfg.qflux.residual_tolerance;
    let mut check = solve_check(ctx, &dir);
    let data = result_data_dir(&dir);
    // 数据产物统计：只数文件，不解析内容，保持只读语义
    let dat_count = std::fs::read_dir(&data)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                    entry.path().is_file() && name.ends_with(".dat")
                })
                .count()
        })
        .unwrap_or(0);
    let final_field_result = final_field(&dir);
    let field_iteration = final_field_result.as_ref().ok().map(|(n, _)| *n);
    let final_path = final_field_result
        .as_ref()
        .ok()
        .map(|(_, path)| path.clone());
    let field = match &final_field_result {
        Ok((iteration, path)) => format!("迭代 {iteration}，{}", path.display()),
        Err(error) => format!("未找到完整末场（{error}）"),
    };
    // 最近一次离线任务中止时默认不核验（避免把中止前的旧产物当成完成结果）；
    // 但中止之后若出现了更新的末场（例如改用 GUI 重算），按产物时间为准放行。
    if let Some(state) = crate::solver_job::latest_status(&root) {
        if state["state"] == json!("cancelled") && cancel_blocks_verify(&state, final_path.as_deref())
        {
            bail!(
                "最近一次离线任务 {} 已中止（cancelled），且中止后没有更新的求解产物，不能通过求解完成核验，也不会回填 solve_done；请重新提交并等待正常结束，或先用 qflux_job 核查产物。",
                state["job_id"].as_str().unwrap_or("unknown")
            );
        }
    }
    validate_final_field(ctx, &dir, &mut check, outcome);
    if check.ok {
        // 回读期间可能刚好切换了活动运行，或出现了更新的末场。
        if crate::run_store::active(&project)? != dir
            || final_field(&dir)? != final_field_result?
            || validation::verification_memory(&dir)? != memory
        {
            bail!("校验期间活动运行或末场已变化，请重新执行 qflux_verify");
        }
    }
    let report = format!(
        "求解核验（独立读场，不启动求解；通过后回填求解完成状态）\n\
         运行目录：{}\n\
         核心 CASE：{}\n\
         数据目录：{}（.dat 文件 {dat_count} 个）\n\
         末场：{field}\n\
         配置兜底阈值：{tolerance:.1e}（实际门槛见下方核验说明）\n\
         结论：{}",
        dir.display(),
        memory.display(),
        data.display(),
        check.detail
    );
    if check.ok {
        // 原生任务号、运行来源、末场和同末步监测量必须一并签收，才可推进。
        if let Some(receipt) = crate::pipeline::qflux::verify(&root)? {
            outcome.metrics.insert("execution".into(), receipt);
        }
        if !apply_solve_check(ctx.wf, &check) {
            bail!("求解核验后工作流状态回填失败");
        }
        let summary = field_iteration
            .filter(|_| dir == project && ctx.cfg.qflux.live_gui)
            .and_then(|n| monitors::summary(&dir, &memory, n))
            .map(|s| format!("\n{s}")).unwrap_or_default();
        Ok(format!("{report}{summary}\n已回填求解完成状态（solve_done=true），可进入后处理阶段"))
    } else {
        Err(anyhow::anyhow!(
            "{report}\n处理建议：核对运行目录、末场迭代与残差，检查结果校验运行时；修复后重新调用 qflux_verify，不要用自写脚本替代。"
        ))
    }
}

#[cfg(test)]
mod tests;
