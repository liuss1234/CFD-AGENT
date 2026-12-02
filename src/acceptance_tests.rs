//! 全链路验收驱动：调用生产工具入口，记录观察结果，不把驱动运行成功当成业务验收通过。
//! 所有案例、外部程序和可调参数均由 QFLUX_AUDIT_PLAN 指定，不修改用户持久配置。
use super::*;
use crate::config::Config;
use crate::process::CmdSpec;
use crate::workflow::Workflow;
use std::path::PathBuf;
use std::sync::{atomic::{AtomicBool, Ordering}, Arc};
use super::solver::{archive_qflux_results};
use super::solver::validation::verify_solve;
use std::io::Write;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// 合并测试配置；只影响本测试的内存副本。
fn patch_config(cfg: &mut Config, patch: &Value) {
    fn merge(dst: &mut Value, src: &Value) {
        if let (Some(a), Some(b)) = (dst.as_object_mut(), src.as_object()) {
            for (key, value) in b {
                if value.is_object() {
                    merge(a.entry(key).or_insert(json!({})), value);
                } else {
                    a.insert(key.clone(), value.clone());
                }
            }
        }
    }
    let mut value = serde_json::to_value(&*cfg).unwrap();
    merge(&mut value, patch);
    *cfg = serde_json::from_value(value).unwrap();
}

/// 明确忽略的真实外部工具验收；没有测试计划时拒绝运行，避免意外启动软件。
#[test]
#[ignore = "需要 QFLUX_AUDIT_PLAN；真实运行外部工具并保存隔离证据"]
fn acceptance_full_chain() {
    let plan_path = std::env::var("QFLUX_AUDIT_PLAN").expect("必须显式配置测试计划");
    let plan: Value = serde_json::from_str(&std::fs::read_to_string(plan_path).unwrap()).unwrap();
    let root = PathBuf::from(plan["root"].as_str().unwrap());
    assert!(root.is_dir(), "由准备脚本创建独立案例目录后才能运行");
    let mut cfg = Config::default();
    patch_config(&mut cfg, &plan["config"]);
    let cancel = Arc::new(AtomicBool::new(false));
    let mut workflows: HashMap<String, Workflow> = HashMap::new();
    let mut report = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join(plan["output"].as_str().unwrap()))
        .unwrap();
    for item in plan["steps"].as_array().unwrap() {
        patch_config(&mut cfg, &item["config"]);
        let case = item["case"].as_str().unwrap_or("baseline");
        let case_dir = root.join("cases").join(case);
        let wf = workflows.entry(case.into()).or_insert_with(|| Workflow {
            case_dir: case_dir.to_string_lossy().into(),
            ..Default::default()
        });
        // 真实外部工具中断验收：每一步独立取消标志，结束后撤销未触发的定时器。
        cancel.store(false, Ordering::SeqCst);
        let timer_active = Arc::new(AtomicBool::new(true));
        let timer = if item["kind"] != "process" {
            item["cancel_after_ms"].as_u64().map(|delay| {
                let active = timer_active.clone();
                let signal = cancel.clone();
                std::thread::spawn(move || {
                    let start = Instant::now();
                    while active.load(Ordering::SeqCst)
                        && start.elapsed() < Duration::from_millis(delay)
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    if active.load(Ordering::SeqCst) {
                        signal.store(true, Ordering::SeqCst);
                    }
                })
            })
        } else {
            None
        };
        let start = Instant::now();
        let id = item["id"].as_str().unwrap();
        println!("AUDIT_START {id}");
        let mut logs = Vec::new();
        let mut record =
            json!({"id":id,"case":case,"request":item,"timestamp":crate::store::now_text()});
        match item["kind"].as_str().unwrap_or("tool") {
            "artifact" => {
                let path = PathBuf::from(item["input"].as_str().unwrap());
                let kind = item["artifact_kind"].as_str().unwrap();
                let mut emit = |event| {
                    if let ToolEv::Log(line) = event {
                        logs.push(line)
                    }
                };
                let result =
                    crate::validation::run(&cfg, &case_dir, &path, kind, 3, &cancel, &mut emit);
                match result {
                    Ok(value) => record["validation"] = value,
                    Err(error) => record["error"] = json!(format!("{error:#}")),
                };
            }
            "archive" => {
                // 合成文件只验证归档替换行为，不将文本伪装成真实 DAT 求解结果。
                let project = case_dir.join(DIR_PROJECT);
                let data = project.join("core/data");
                let output = case_dir.join(DIR_RESULTS);
                std::fs::create_dir_all(&data).unwrap();
                std::fs::create_dir_all(&output).unwrap();
                std::fs::write(data.join("same.dat"), "SYNTHETIC_NEW_RUN").unwrap();
                std::fs::write(output.join("same.dat"), "SYNTHETIC_OLD_RUN").unwrap();
                let archived =
                    archive_qflux_results(QStage::Solve, true, &case_dir, &project).unwrap();
                record["copied"] = json!(archived);
                record["source"] = json!(std::fs::read_to_string(data.join("same.dat")).unwrap());
                record["destination"] =
                    json!(std::fs::read_to_string(output.join("same.dat")).unwrap());
                let latest: Value =
                    serde_json::from_slice(&std::fs::read(output.join("latest.json")).unwrap())
                        .unwrap();
                let directory = output.join(latest["directory"].as_str().unwrap());
                record["current_destination"] =
                    json!(std::fs::read_to_string(directory.join("same.dat")).unwrap());
            }
            "verify" => {
                let check = verify_solve(
                    &case_dir.join(DIR_PROJECT),
                    item["tolerance"].as_f64().unwrap_or(1e-4),
                );
                record["accepted"] = json!(check.ok);
                record["detail"] = json!(check.detail);
            }
            "process" => {
                cancel.store(false, Ordering::SeqCst);
                if let Some(delay) = item["cancel_after_ms"].as_u64() {
                    let signal = Arc::clone(&cancel);
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(delay));
                        signal.store(true, Ordering::SeqCst);
                    });
                }
                let mut spec = CmdSpec::new(item["program"].as_str().unwrap());
                spec.args = serde_json::from_value(item["args"].clone()).unwrap();
                spec.cwd = Some(case_dir.clone());
                let mut limits = crate::process::Limits::new();
                limits.timeout = Some(Duration::from_millis(
                    item["timeout_ms"].as_u64().unwrap_or(1000),
                ));
                let result = crate::process::run(&spec, &cancel, limits, |_, line| {
                    logs.push(line.to_string())
                });
                match result {
                    Ok(out) => {
                        record["outcome"] = json!({"success":out.success,"code":out.code,
                        "timed_out":out.timed_out,"cancelled":out.cancelled,"total_lines":out.total_lines})
                    }
                    Err(error) => record["error"] = json!(format!("{error:#}")),
                }
            }
            "llm" => {
                // 只发送合成验收提示；不执行模型返回的工具，防止测试修改用户配置或旧案例。
                let (live, warning) = Config::load_or_default();
                if warning.is_some()
                    || (live.llm.api_key.is_empty()
                        && live.llm.provider == crate::config::Provider::OpenAi)
                {
                    record["unavailable"] = json!("模型配置不可用；未发请求");
                } else {
                    let msgs = [
                        crate::llm::Msg::system(crate::prompt::build(&cfg, wf)),
                        crate::llm::Msg::user(item["prompt"].as_str().unwrap()),
                    ];
                    match crate::llm::chat(&live.llm, &msgs, &defs(), &mut |_| {}) {
                        Ok(out) => {
                            record["response"] = json!({"content":out.content,"calls":out.tool_calls,
                            "usage":{"input":out.usage.input,"output":out.usage.output}})
                        }
                        Err(error) => record["error"] = json!(format!("{error:#}")),
                    }
                }
            }
            _ => {
                let name = item["name"].as_str().unwrap();
                let args = item
                    .get("raw_args")
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .unwrap_or_else(|| item["args"].to_string());
                let before = crate::progress::snapshot(&wf.case_dir);
                let mut emit = |event| match event {
                    ToolEv::Log(line) => logs.push(line),
                    ToolEv::Stage(stage) => logs.push(format!("STAGE: {stage}")),
                };
                let mut ctx = ToolCtx {
                    cfg: &mut cfg,
                    wf,
                    cancel: &cancel,
                    emit: &mut emit,
                };
                let out = execute(name, &args, &mut ctx);
                crate::progress::finish(ctx.wf, name, &args, out.ok, &before, &[]);
                record["tool_ok"] = json!(out.ok);
                record["content"] = json!(out.content);
                record["workflow"] = json!({"stage":format!("{:?}",ctx.wf.stage),"geometry_done":ctx.wf.geometry_done,
                    "mesh_done":ctx.wf.mesh_done,"solve_done":ctx.wf.solve_done,"post_done":ctx.wf.post_done,
                    "last_step":ctx.wf.steps.last().map(|step|json!({"status":format!("{:?}",step.status),"note":step.note}))});
            }
        }
        timer_active.store(false, Ordering::SeqCst);
        if let Some(timer) = timer {
            timer.join().unwrap();
        }
        record["elapsed_s"] = json!(start.elapsed().as_secs_f64());
        let log_path = root.join("evidence").join(format!("{id}.log"));
        std::fs::write(&log_path, logs.join("\n")).unwrap();
        record["log"] = json!(log_path);
        writeln!(report, "{}", record).unwrap();
        report.flush().unwrap();
        println!("AUDIT_END {id} {:.3}s", start.elapsed().as_secs_f64());
    }
}
