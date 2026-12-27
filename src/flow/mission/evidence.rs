//! Sealed outcomes. A lesson is a projection of a re-verifiable repair, not free-form
//! model text or a cached set of dimensions. A missing projection never restarts CFD.
use super::*;
const HTML: &str = "report.html";
const SUMMARY: &str = "summary.json";
const LESSON: &str = "lesson.json";

pub(super) fn recall(root: &Path, issue: &str, hash: &str, global: bool) -> Option<Value> {
    // A parent is a local study. Look only at direct siblings; no arbitrary path from JSON.
    let mut candidates = Vec::new();
    for item in fs::read_dir(root.parent()?).ok()?.take(256).flatten() {
        let p = item.path();
        if p == root || !item.file_type().is_ok_and(|m| m.is_dir()) || local(&p).is_err() {
            continue;
        }
        let Ok(lesson) = read(&p.join(LESSON)) else {
            continue;
        };
        let action = lesson["action"].as_str().unwrap_or_default();
        if lesson["schema"] == SCHEMA
            && lesson["issue"] == issue
            && lesson["from_input"] != hash
            && intent::allowed(issue, action, global)
        {
            candidates.push((p, lesson));
        }
    }
    candidates.sort_by(|a, b| a.0.cmp(&b.0));
    for (dir, hint) in candidates.into_iter().take(4) {
        if let Ok(verified) = verify(&dir, false) {
            if verified["workflow_state"] == "completed" && verified["lesson"] == hint {
                return Some(
                    json!({"source":"verified_memory","issue":issue,"action":hint["action"],"from_input":hint["from_input"],"from_plan":hint["from_plan"]}),
                );
            }
        }
    }
    None
}

fn scalar(
    rows: &[Value],
    dir: &Path,
    suffix: &str,
    col: &str,
    step: u64,
    seals: &mut BTreeMap<String, String>,
) -> Result<f64> {
    let mut matching = rows
        .iter()
        .filter(|v| v["file"].as_str().is_some_and(|s| s.ends_with(suffix)));
    let row = matching.next().context("缺少分析所需的本次监测表")?;
    ensure!(
        matching.next().is_none() && row["iteration"] == step,
        "监测表不唯一或末步不一致"
    );
    let name = row["file"].as_str().context("监测文件名")?;
    let path = dir.join(name);
    let value = row["values"][col]
        .as_f64()
        .context("监测量列名或数值不符")?;
    seals.insert(name.into(), digest(&path)?);
    Ok(value)
}
fn analyze(case: &Path, p: &Value, v: &Value) -> Result<Value> {
    let mut result = json!({});
    let step = v["iteration"].as_u64().context("末步缺失")?;
    let mut seals = BTreeMap::new();
    let dir = case.join(adapters::QJOB);
    let surface = if p["kind"] == "step" && p["solver"] == "star" {
        let dir = case.join(adapters::SJOB);
        let name = "reopen/readback.tsv";
        seals.insert(name.into(), digest(&dir.join(name))?);
        Some(crate::star::mission_reports(&dir)?)
    } else {
        None
    };
    let tables = if p["kind"] == "step" && surface.is_none() {
        crate::solver_job::final_tables(&dir)?
    } else {
        json!([])
    };
    let mut last = |suffix: &str, name: &str| {
        scalar(
            tables.as_array().context("监测表结构错误")?,
            &dir,
            suffix,
            name,
            step,
            &mut seals,
        )
    };
    for op in p["intent"]["tasks"].as_array().context("缺少分析任务")? {
        match op.as_str() {
            Some("pressure_drop") => {
                let (a, b) = match surface {
                    Some([a, b, _, _]) => (a, b),
                    None => (
                        last("-pressure_inlet.dat", "p")?,
                        last("-pressure_outlet.dat", "p")?,
                    ),
                };
                ensure!((a - b).is_finite(), "压差无效");
                result["pressure_drop"] = json!({"inlet_pa":a,"outlet_pa":b,"delta_pa":a-b});
            }
            Some("balance") => {
                let (a, b) = match surface {
                    Some([_, _, a, b]) => (a, b),
                    None => (
                        last("-mass_inlet.dat", "massFlowRate")?,
                        last("-mass_outlet.dat", "massFlowRate")?,
                    ),
                };
                let error = (a + b).abs() / a.abs();
                ensure!(
                    a < 0. && error.is_finite(),
                    "入口无有效流入量，无法计算平衡"
                );
                result["balance"] = json!({"inlet_kg_s":a,"outlet_kg_s":b,"relative_error":error,"review_required":error>0.01 || b<=0.});
            }
            Some("field_range") => result["field_range"] = v["sample"].clone(),
            _ => {}
        }
    }
    if p["adaptive"].is_object()
        && result["balance"].is_object()
        && (v["native_precheck_warning"] == true || result["balance"]["review_required"] == true)
    {
        // Is the inlet itself inconsistent? Use the independent triangulated area,
        // never the outlet or the same native monitor as the reference.
        let expected = 1.2
            * p["mesh"]["inlet_area_m2"]
                .as_f64()
                .context("入口面积缺失")?
            * p["intent"]["speed"].as_f64().context("入口速度缺失")?;
        let error = (result["balance"]["inlet_kg_s"]
            .as_f64()
            .context("入口流量缺失")?
            / expected
            + 1.)
            .abs();
        ensure!(expected > 0. && error.is_finite(), "入口量纲不符");
        result["inlet_reference"] =
            json!({"expected_kg_s":-expected,"relative_error":error,"review_required":error>0.01});
    }
    Ok(json!({"metrics":result,"monitor_sha256":seals}))
}

// Only categorical observations leave the process. Even an outage during review
// cannot erase a verified run, drop a warning or authorize a solver retry.
fn diagnosis(
    root: &Path,
    v: &Value,
    analysis: &Value,
    focus: &Value,
    online: bool,
) -> Result<Value> {
    let warn = v["native_precheck_warning"] == true;
    let balance = &analysis["metrics"]["balance"];
    let mut checks = Vec::new();
    if warn {
        checks.push("vendor_evidence");
    }
    if balance.is_object() {
        checks.push("flux_signs");
    }
    if analysis["metrics"]["inlet_reference"].is_object() {
        checks.push("inlet_reference");
    }
    checks.push("stop_reason");
    let observations = json!({"focus":focus,"precheck_warning":warn,"finish_reason":v["finish_reason"],"mass_review":balance["review_required"]});
    let path = root.join("triage.json");
    if online {
        let triage = intent::prioritize(&observations, &checks)
            .unwrap_or_else(|_| json!({"source":"offline_after_model_error","order":checks}));
        publish(&path, &triage)?;
    }
    let triage = read(&path)?;
    let order = triage["order"].as_array().context("缺少复核清单")?;
    ensure!(
        order.len() == checks.len() && checks.iter().all(|k| order.contains(&json!(k))),
        "复核项目冲突"
    );
    let mut notes = Vec::new();
    let mut stderr_sha = None;
    for action in order {
        let note = match action.as_str() {
            Some("vendor_evidence") => {
                let stderr = root.join(CASE).join(adapters::QJOB).join("stderr.log");
                if present(&stderr)? && stderr.metadata()?.len() > 0 {
                    stderr_sha = Some(digest(&stderr)?);
                    let mut buf = Vec::new();
                    File::open(&stderr)?.take(65536).read_to_end(&mut buf)?;
                    if String::from_utf8_lossy(&buf).contains("object 'case-02.json' doesn't exist")
                    {
                        "厂商预检异常；标准错误另有找不到 case-02.json 的记录。本工程只含一套设置，二者因果未证实。未补造第二套设置，须核对厂商日志。"
                    } else {
                        "厂商预检报异常。原生重开成功不能替代预检，请复查两份日志。"
                    }
                } else {
                    "厂商预检报异常，缺少进一步诊断信息，须人工复查。"
                }
            }
            Some("inlet_reference") => {
                if analysis["metrics"]["inlet_reference"]["review_required"] == true {
                    "三角网格入口面积 × 设定速度 × 密度与实测流入量偏差超过 1%，需先核对单位、入口面和速度。"
                } else {
                    "追加独立检查：实测入口与 ρUA 的差异不超过 1%，未发现明显入口尺度错误。该检查不能消除其他警告。"
                }
            }
            Some("flux_signs") => {
                if balance["review_required"] == true {
                    "出口方向或末步质量不平衡超过 1% 观察阈值，先查边界和历史监测。"
                } else {
                    "末步流入、流出方向相反，当前不平衡未超过 1% 观察阈值；不能替代稳定性评估。"
                }
            }
            Some("stop_reason") => match v["finish_reason"].as_str() {
                Some("iteration_limit") => "已用完本轮步数，未证实收敛，不自动续算。",
                Some("requested_steps") => "只完成指定新增步数，不据此判断收敛。",
                Some("solver_reported_residual") => "有求解器残差达标回执，尚需核验独立工程指标。",
                _ => "停步原因未确定，需人工复核。",
            },
            _ => bail!("未知复核动作"),
        };
        notes.push(json!({"check":action,"finding":note}));
    }
    Ok(json!({"triage":triage,"findings":notes,"stderr_sha256":stderr_sha}))
}

fn replay(root: &Path, online: bool) -> Result<Value> {
    local(root)?;
    let auth = read(&root.join(EXECUTE))?;
    let token = auth["plan_sha256"].as_str().context("无计划指纹")?;
    let plan = checked_plan(root, token)?;
    let case = root.join(CASE);
    let v = inspect(&case);
    ensure!(
        v["workflow_state"] == "completed" && v["field_verified"] == true,
        "末场或原始求解回执未通过独立核验，请核查 case 子目录，禁止重投"
    );
    let req = read(&case.join(REQUEST))?;
    ensure!(
        auth["schema"] == SCHEMA
            && auth["solver"] == plan["solver"]
            && auth["solver"] == v["solver"]
            && auth["limit"] == req["limit"],
        "授权及作业身份冲突"
    );
    if plan["kind"] == "step" && plan["solver"] == "star" {
        star_setup::confirm(
            root,
            &plan,
            v["input_sha256"].as_str().context("缺少 SIM 指纹")?,
        )?;
        ensure!(
            auth["limit"] == plan["intent"]["steps"]
                && v["iteration"] == auth["limit"]
                && v["cells"] == plan["mesh"]["cells"],
            "STAR 步数或网格与计划不同"
        );
    } else if plan["kind"] == "step" {
        ensure!(
            v["input_sha256"] == digest(&root.join("prepared.qfx"))?,
            "新建原生工程已变化"
        );
        match_setup(&plan, &read(&case.join(adapters::PRE))?["setup"])?;
    } else {
        ensure!(
            plan["input_sha256"] == v["input_sha256"],
            "原生工程与计划不一致"
        );
    }
    let analysis = analyze(&case, &plan, &v)?;
    let diagnosis = diagnosis(root, &v, &analysis, &plan["intent"]["focus"], online)?;
    let fix = &plan["remedy"];
    let lesson = if fix.is_object() {
        json!({"schema":SCHEMA,"issue":fix["issue"],"action":fix["action"],"from_input":plan["input_sha256"],"from_plan":token,"scope":"mesh_only"})
    } else {
        Value::Null
    };
    Ok(
        json!({"schema":SCHEMA,"plan_sha256":token,"authorization_sha256":digest(&root.join(EXECUTE))?,"case_seal_sha256":digest(&case.join(SEAL))?,
        "workflow_state":"completed","solver":v["solver"],"field_verified":true,"auto_resubmit":false,"convergence_verified":false,"limit":auth["limit"],"cells":v["cells"],"iteration":v["iteration"],"finish_reason":v["finish_reason"],"native_precheck_warning":v["native_precheck_warning"],"next":v["next"],"max_residual":v["max_residual"],"diagnosis":diagnosis,"lesson":lesson,"analysis":analysis,"plan":plan}),
    )
}
fn escape(x: &str) -> String {
    x.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
fn label(v: &Value) -> String {
    escape(v.as_str().unwrap_or("—"))
}
fn html(v: &Value) -> Result<String> {
    let p = &v["plan"];
    let m = &p["mesh"];
    let f = &p["remedy"];
    let t = &p["intent"];
    let mut rows = String::new();
    let mut add = |name: &str, value: String| {
        rows.push_str(&format!("<tr><th>{name}</th><td>{value}</td></tr>"))
    };
    add(
        "推理接口",
        format!(
            "{} · 输入 / 输出 token：{} / {}（规划）",
            label(&p["model"]["model"]),
            p["model"]["input_tokens"],
            p["model"]["output_tokens"]
        ),
    );
    add(
        "计划顺序",
        t["tasks"]
            .as_array()
            .context("无任务")?
            .iter()
            .map(label)
            .collect::<Vec<_>>()
            .join(" → "),
    );
    if p["kind"] == "step" {
        if p["adaptive"].is_object() {
            let a = &p["adaptive"];
            let why = if a["selected_by"] == "model" {
                "两套后端都可用，由模型根据首要分析项选择"
            } else {
                "按安装、边界、显式约束和指标筛选后只剩一个候选"
            };
            let how = if p["solver"] == "star" {
                "STAR-CCM+ · 求解前重开 SIM 核查设置，求解后独立重开末场并读取原生面报告"
            } else {
                "QFlux · 原生建案、重读末场，按计划读取监测表或场范围"
            };
            add(
                "求解器选择",
                format!(
                    "{why}：{how}。首要指标 {}。<br>QFlux：{}；STAR：{}",
                    label(&t["focus"]),
                    label(&a["assessments"]["qflux"]),
                    label(&a["assessments"]["star"])
                ),
            );
            add(
                "实际网格路径",
                a["mesh_trace"]
                    .as_array()
                    .context("缺少决策记录")?
                    .iter()
                    .map(label)
                    .collect::<Vec<_>>()
                    .join(" → "),
            );
        }
        let boundary = match t["domain"].as_str() {
            Some("external") => "外流 · 低 Z 地面及障碍物无滑移，侧顶对称",
            Some("planar") => "内流 · Z 两端对称，其余无滑移",
            _ => "内流 · 其余无滑移",
        };
        add("计算条件",format!("{boundary}；稳态等温层流空气，ρ 1.2 kg/m³，μ 1.8×10⁻⁵ Pa·s。沿 {} 法向入口 {} m/s，出口表压 0 Pa。上限 {} 步。",label(&t["direction"]),t["speed"],t["steps"]));
        add(
            "网格回读",
            format!(
                "STEP → TET4 / TRI3 → CGNS（m）。最小 SICN {:.4}；与 CAD 体积相差 {:.4}%。",
                m["min_sicn"].as_f64().context("SICN")?,
                100. * m["volume_relative_error"].as_f64().context("体积")?
            ),
        );
        if f.is_object() {
            let how = if f["source"] == "cross_project" {
                format!("跨项目重新验证了 {} 的原始记录，证据评分 {}/100，仅沿用网格动作，按本案重算尺寸。来源计划：{}",label(&f["from_solver"]), f["score"],label(&f["from_plan"]))
            } else if f["source"] == "verified_memory" {
                format!(
                    "复核了另一任务的原始证据，沿用动作，重新计算尺寸。来源计划：{}",
                    label(&f["from_plan"])
                )
            } else {
                format!(
                    "由 {} 诊断，执行前已核对动作白名单与预算。",
                    label(&f["decision"]["model"])
                )
            };
            let cause = if f["issue"] == "narrow_gap" {
                format!("原目标 {} mm 未充分覆盖 {} mm 流隙。复查关键面实际中位边长 {:.4} mm（不等于跨隙层数）。",p["facts"]["coarse_mm"],p["facts"]["clearance_mm"],m["feature_median_edge_mm"].as_f64().context("边长")?)
            } else {
                format!(
                    "首网格体积偏差 {:.3}% 超过 2.5%，拒收后缩短曲面弦长，仅重建网格。",
                    100. * f["rejected"]["volume_relative_error"]
                        .as_f64()
                        .context("初始网格")?
                )
            };
            add(
                "问题与处置",
                format!("{cause} {} · {how}", label(&f["action"])),
            );
        }
    } else {
        add(
            "计算条件",
            "沿用已配置原生工程。未重新建模或重划网格。".into(),
        );
    }
    add(
        "结束依据",
        format!("{} · {}", label(&v["finish_reason"]), label(&v["next"])),
    );
    let findings = v["diagnosis"]["findings"]
        .as_array()
        .context("无复核项")?
        .iter()
        .map(|i| label(&i["finding"]))
        .collect::<Vec<_>>()
        .join("<br>");
    add(
        if v["diagnosis"]["triage"]["source"] == "model" {
            "模型排序 · 本机复核"
        } else {
            "模型复核不可用 · 本机全检"
        },
        findings,
    );
    let metrics = &v["analysis"]["metrics"];
    if let Some(dp) = metrics["pressure_drop"]["delta_pa"].as_f64() {
        add("面平均静压差", format!("入口 − 出口 = {dp:.6e} Pa（末步）"));
    }
    if let Some(e) = metrics["balance"]["relative_error"].as_f64() {
        add(
            "质量流量",
            format!(
                "入口 {} / 出口 {} kg/s。净流量绝对值 ÷ 入口绝对值 = {:.5}% · {}",
                metrics["balance"]["inlet_kg_s"],
                metrics["balance"]["outlet_kg_s"],
                100. * e,
                if metrics["balance"]["review_required"] == true {
                    "需复查，不能据此签收守恒"
                } else {
                    "仅为末步检查"
                }
            ),
        );
    }
    if let Some(e) = metrics["inlet_reference"]["relative_error"].as_f64() {
        add(
            "追加检查",
            format!(
                "由异常触发：入口独立估计 {} kg/s，和监测值相差 {:.5}%。",
                metrics["inlet_reference"]["expected_kg_s"],
                100. * e
            ),
        );
    }
    if !metrics["field_range"].is_null() {
        add(
            "末场回读",
            format!(
                "<pre>{}</pre>",
                escape(&serde_json::to_string_pretty(&metrics["field_range"])?)
            ),
        );
    }
    add("输入 SHA-256", label(&p["input_sha256"]));
    add("计划 SHA-256", label(&v["plan_sha256"]));
    Ok(format!(
        r#"<!doctype html><html lang="zh-CN"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>CFD Agent · 任务报告</title><style>body{{font:16px/1.7 'Microsoft YaHei',sans-serif;color:#132f42;max-width:960px;margin:4% auto;padding:0 5%;overflow-wrap:anywhere}}small,a{{color:#086e68}}h1{{font-size:30px}}p{{background:#edf7f5;padding:16px}}table{{border-collapse:collapse;width:100%}}th,td{{border-bottom:1px solid #d8e3e2;text-align:left;vertical-align:top;padding:12px}}th{{width:22%;color:#256960}}pre{{white-space:pre-wrap;font-size:14px}}footer{{margin:2em 0;color:#744d18}}</style><small>CFD AGENT / LOCAL {} · {}</small><h1>末场已复核 · {} 单元 · 第 {} 步</h1><p>{}</p><table>{rows}</table><footer>流程验收不等于数值收敛、网格无关或物理精度。仅限本次需求与计算范围。<br><a href="summary.json">结构化报告</a> · <a href="case/04_results/report.json">求解回执</a> · <a href="plan.json">计划与诊断</a></footer></html>"#,
        if p["adaptive"].is_object() {
            "07"
        } else {
            "06"
        },
        label(&v["solver"]),
        v["cells"],
        v["iteration"],
        label(&p["request"])
    ))
}
fn projections(root: &Path, v: &Value, write: bool) -> Result<Value> {
    let mut outputs = vec![
        (HTML, html(v)?.into_bytes()),
        (SUMMARY, serde_json::to_vec_pretty(v)?),
    ];
    if v["lesson"].is_object() {
        outputs.push((LESSON, serde_json::to_vec_pretty(&v["lesson"])?));
    }
    let mut missing = vec![];
    for (name, bytes) in &outputs {
        let path = root.join(name);
        if present(&path)? {
            file(&path)?;
            ensure!(
                path.metadata()?.len() == bytes.len() as u64 && fs::read(&path)? == *bytes,
                "派生物有冲突，拒绝覆盖"
            );
        } else {
            missing.push(*name);
        }
    }
    let mut result = v.clone();
    if write && !missing.is_empty() {
        for (name, bytes) in outputs {
            if missing.contains(&name) {
                publish_bytes(&root.join(name), &bytes)?;
            }
        }
        result = projections(root, v, false)?;
        ensure!(result["workflow_state"] == "completed", "报告补建未验证");
        result["written"] = json!(missing);
    } else if !missing.is_empty() {
        result["workflow_state"] = json!("repairable");
        result["action"] = json!("heal_mission");
        result["missing"] = json!(missing);
        result["next"] = json!("原件有效，仅补建缺失的任务报告或经验，不再次求解。");
    }
    result["report"] = json!(root.join(HTML));
    Ok(result)
}
pub(super) fn finish(root: &Path) -> Result<Value> {
    let proof = replay(root, true)?;
    publish(&root.join(PROOF), &proof)?;
    verify(root, true)
}
pub(crate) fn verify(root: &Path, write: bool) -> Result<Value> {
    let v = replay(root, false)?;
    ensure!(identical(&root.join(PROOF), &v)?, "任务证据与封存记录冲突");
    projections(root, &v, write)
}
