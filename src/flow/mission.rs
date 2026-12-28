//! A mission owns the planning inputs. Its case/ child is an ordinary Local05 job;
//! verification replays both chains, without an API call or a second solver submission.
use super::*;
use std::{collections::BTreeMap, process::Command};
mod evidence;
mod intent;
mod library;
mod planner;
mod star_setup;
pub(crate) use library::{inventory, project_inventory, reusable};
#[cfg(test)]
mod tests;
pub(crate) use evidence::verify;
pub(super) use intent::health;
const PLAN: &str = "plan.json";
const EXECUTE: &str = "authorization.json";
const CASE: &str = "case";
const PROOF: &str = "verified.json";
const SCHEMA: &str = "cfd-mission/1";
const GEOMETRY: &[u8] = include_bytes!("mission/geometry.py");
const SETUP_SCRIPT: &[u8] = include_bytes!("mission/setup.py");
const WRITER: &[u8] =
    include_bytes!("../../assets/skills/freecad-gmsh-qflux/scripts/export_hex_cgns.py");

fn source(kind: &str) -> Result<&'static str> {
    match kind {
        "qfx" => Ok("source.qfx"),
        "sim" => Ok("source.sim"),
        "step" => Ok("source.step"),
        _ => bail!("请选择一个可信 STEP / QFX / SIM 文件"),
    }
}
fn kind(path: &Path) -> Result<&'static str> {
    match Solver::recognize(path) {
        Some(Solver::Qflux) => Ok("qfx"),
        Some(Solver::Star) => Ok("sim"),
        None => {
            let ext = path
                .extension()
                .and_then(|p| p.to_str())
                .unwrap_or_default();
            ensure!(
                ext.eq_ignore_ascii_case("step") || ext.eq_ignore_ascii_case("stp"),
                "仅接收 STEP / QFX / SIM"
            );
            Ok("step")
        }
    }
}
fn run_geometry(root: &Path, phase: &str, attempt: &str) -> Result<()> {
    let python = std::env::var_os("QAGENT_FLOW_PYTHON")
        .map(PathBuf::from)
        .or_else(|| crate::diagnostics::python(""))
        .context("缺少 Gmsh Python")?;
    local(&python)?;
    file(&python)?;
    // Calls can be separated by a model round trip. Never run an edited script
    // from a partially prepared mission while waiting for the second decision.
    for (name, expected) in [("geometry.py", GEOMETRY), ("writer.py", WRITER)] {
        if name == "writer.py" && phase == "survey" {
            continue;
        }
        let script = root.join(name);
        file(&script)?;
        ensure!(
            script.metadata()?.len() == expected.len() as u64 && fs::read(script)? == expected,
            "内置脚本在规划时被更改，已停止"
        );
    }
    let mut c = Command::new(&python);
    c.current_dir(python.parent().context("Python 目录")?)
        .args(["-B", "-P"])
        .arg(root.join("geometry.py"))
        .arg(phase)
        .env_remove("PYTHONHOME")
        .env_remove("PYTHONPATH")
        .env_remove("HDF5_PLUGIN_PATH")
        .env_remove("DEEPSEEK_API_KEY");
    if phase == "mesh" {
        let lib = std::env::var_os("QAGENT_FREECAD_BIN")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:/Program Files/FreeCAD 1.1/bin"));
        local(&lib)?;
        file(&lib.join("vtkcgns-9.3.dll"))?;
        c.arg(lib).arg(attempt);
    }
    if adapters::wait_reader(c).is_err() {
        let fault = read(&root.join("geometry-issue.json")).unwrap_or_default();
        let (_, hint) = geometry_issue(&fault);
        bail!("{phase}：{hint} 未提交求解。");
    }
    Ok(())
}
fn geometry_issue(fault: &Value) -> (&'static str, &'static str) {
    match fault["issue"].as_str() {
        Some("single_fluid_only") => (
            "select_multiregion_workflow",
            "STEP 不是单一流体实体。请改用已设好接口的原生工程，不自动合并区域。",
        ),
        Some(
            "ports_or_shells" | "ambiguous_faces" | "coverage" | "external_envelope" | "domain",
        ) => (
            "review_faces",
            "未能唯一确认端口、外壳或边界归属。先复核流体域及端口。",
        ),
        Some("cell_budget" | "mesh_budget") => (
            "review_mesh_budget",
            "网格超出单机预算，未擅自放大网格或增加资源。",
        ),
        Some(
            "resolution_unverified"
            | "gap_unresolved"
            | "invalid_tetra"
            | "nonmanifold"
            | "boundary_coverage",
        ) => (
            "review_mesh_quality",
            "关键流隙、单元质量或表面覆盖未通过。保留现场，不跳过验收。",
        ),
        Some("check_units") => ("check_units", "核对 STEP 尺寸、单位和长宽比。"),
        _ => (
            "review_geometry",
            "请核查单流体域、端口、网格质量及 Python 依赖。",
        ),
    }
}

pub(super) fn status(root: &Path) -> Result<Option<Value>> {
    let stopped = root.join("stopped.json");
    if present(&stopped)? && read(&stopped)?["schema"] == SCHEMA {
        let stop = read(&stopped)?;
        let stage = stop["stage"].as_str().unwrap_or("planning");
        let (action, hint) = if stage == "route" {
            (
                "check_capabilities",
                "核对安装目录和所需分析能力，未提交求解。",
            )
        } else if stage == "model_plan" {
            (
                "clarify_request",
                "核对模型服务、介质、工况及需求；没有求解。",
            )
        } else {
            geometry_issue(&read(&root.join("geometry-issue.json")).unwrap_or_default())
        };
        return Ok(Some(decision("blocked", stage, action, hint)));
    }
    if !present(&root.join(PLAN))? || read(&root.join(PLAN))?["schema"] != SCHEMA {
        return Ok(None);
    }
    if !present(&root.join(EXECUTE))? {
        let mut v = decision(
            "ready",
            "plan",
            "review_plan",
            "已有计划，未求解。请复核 plan.json；使用 execute 显式确认。不要将副本作为新任务。",
        );
        let token = digest(&root.join(PLAN))?;
        let p = checked_plan(root, &token)?;
        v["plan_sha256"] = json!(token);
        v["solver"] = p["solver"].clone();
        v["plan"] = p;
        return Ok(Some(v));
    }
    if !present(&root.join(PROOF))? {
        let mut v = decision(
            "unconfirmed",
            "execution",
            "inspect_case",
            "已占用一次授权，尚无完整任务回执。请检查 case 子目录和进程，不重投。",
        );
        let case = root.join(CASE);
        if !present(&case)? && present(&root.join("execution-stop.json"))? {
            let stop = read(&root.join("execution-stop.json"))?;
            if stop["stage"] == "setup" && stop["authorization"] == digest(&root.join(EXECUTE))? {
                v["stage"] = json!("setup");
                v["next"]=json!("停在原生建模或复查阶段，未进入求解。核对建模阶段回执和本机进程，不重复使用授权。");
                for phase in ["import", "confirm"] {
                    let path = root.join(format!("star-{phase}.json"));
                    if present(&path)? {
                        let r = read(&path)?;
                        v["last_setup"] =
                            json!({"phase":phase,"state":r["state"],"seconds":r["seconds"]});
                    }
                }
            }
        }
        if present(&case.join(STORE))? {
            let child = review::inspect(&case, false)?;
            if child["workflow_state"] != "completed" {
                v["stage"] = child["stage"].clone();
                v["next"] = json!(format!(
                    "请检查 case 子目录：{}",
                    child["next"].as_str().unwrap_or_default()
                ));
            }
        }
        return Ok(Some(v));
    }
    Ok(Some(verify(root, false)?))
}
fn build(root: &Path, install: &Path, cores: u32) -> Result<()> {
    let script = root.join("setup.py");
    publish_bytes(&script, SETUP_SCRIPT)?;
    let mut cmd = Command::new(install.join("pyQFlux.exe"));
    let mut paths = vec![install.to_path_buf()];
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").unwrap_or_default(),
    ));
    cmd.current_dir(install)
        .arg("file")
        .arg(script)
        .env("PATH", std::env::join_paths(paths)?)
        .env("QAGENT_FLOW_DIR", root)
        .env("QAGENT_FLOW_CORES", cores.to_string());
    for k in [
        "PYTHONPATH",
        "PYTHONHOME",
        "PYTHONUSERBASE",
        "PYTHONUTF8",
        "DEEPSEEK_API_KEY",
    ] {
        cmd.env_remove(k);
    }
    adapters::wait_reader(cmd).context("工程构建失败；没有调用求解器，请检查原生配置")
}

pub(super) fn match_setup(p: &Value, s: &Value) -> Result<()> {
    let mesh = &p["mesh"];
    let phys = &s["physics"];
    let domain = &p["intent"]["domain"];
    let near = |a: &Value, n: f64| a.as_f64().is_some_and(|v| (v - n).abs() <= n.abs() * 1e-8);
    ensure!(
        s["model"] == "steady_laminar"
            && s["native_zone"]["faces"] == mesh["faces"]
            && s["native_zone"]["nodes"] == mesh["nodes"]
            && s["mesh"]["cells"] == mesh["cells"]
            && s["native_roles"]["inlet"] == json!(["inlet"])
            && s["native_roles"]["outlet"] == json!(["outlet"])
            && s["native_roles"]["Wall"]
                == if domain == "external" {
                    json!(["Wall", "ground"])
                } else {
                    json!(["Wall"])
                }
            && s["native_symmetry"]
                == if domain == "internal" {
                    json!([])
                } else {
                    json!(["symmetry"])
                }
            && s["solver"]["max_iterations"] == p["intent"]["steps"]
            && near(&phys["density_kg_m3"], 1.2)
            && near(&phys["viscosity_Pa_s"], 1.8e-5)
            && near(&phys["outlet_gauge_pressure_Pa"], 0.)
            && near(
                &phys["inlet_velocity"],
                p["intent"]["speed"].as_f64().context("速度缺失")?
            ),
        "原生回读与已确认网格、边界或工况不符"
    );
    Ok(())
}
fn artifact_hashes(root: &Path, kind: &str, recipe: &str) -> Result<BTreeMap<String, String>> {
    let mut names = vec![source(kind)?];
    if kind == "step" {
        names.extend([
            "survey.json",
            "geometry.py",
            "writer.py",
            "grid.cgns",
            "mesh.json",
            "trial.json",
        ]);
        if recipe == "curve_refine" {
            names.extend(["rejected-baseline.json", "refine.json"]);
        }
    }
    names
        .into_iter()
        .map(|n| Ok((n.to_owned(), digest(&root.join(n))?)))
        .collect()
}
fn checked_plan(root: &Path, token: &str) -> Result<Value> {
    local(root)?;
    let path = root.join(PLAN);
    ensure!(digest(&path)? == token, "计划指纹已变，禁止提交");
    let p = read(&path)?;
    let fmt = p["kind"].as_str().context("工程类型缺失")?;
    let recipe = p["recipe"].as_str().context("无网格策略")?;
    ensure!(
        p["root"] == json!(root)
            && p["schema"] == SCHEMA
            && p["artifacts"] == json!(artifact_hashes(root, fmt, recipe)?)
            && p["input_sha256"] == p["artifacts"][source(fmt)?]
            && digest(&path)? == token,
        "规划证据已变化"
    );
    let intent: intent::Intent = serde_json::from_value(p["intent"].clone())?;
    let demand = p["request"].as_str().context("需求缺失")?;
    intent::clean(demand)?;
    intent.validate(demand, fmt, &p["facts"])?;
    if fmt == "step" {
        // Compare across the same JSON wire roundtrip as the plan. Raw bytes
        // are separately sealed; decimal representations are not toleranced.
        let projection = |name: &str| -> Result<Value> {
            Ok(serde_json::from_slice(&serde_json::to_vec(&read(
                &root.join(name),
            )?)?)?)
        };
        ensure!(
            p["facts"] == projection("survey.json")?
                && p["mesh"] == projection("mesh.json")?
                && p["mesh"]["recipe"] == recipe,
            "网格不匹配"
        );
        check_mesh(&p["facts"], &p["mesh"], &p["remedy"])?;
    }
    planner::validate(root, &p, &intent)?;
    Ok(p)
}
fn check_mesh(f: &Value, m: &Value, r: &Value) -> Result<()> {
    ensure!(
        m["cells"]
            .as_u64()
            .is_some_and(|n| (1..=180000).contains(&n))
            && m["min_sicn"].as_f64().is_some_and(|n| n > 0.)
            && m["volume_relative_error"]
                .as_f64()
                .is_some_and(|n| (0.0..=0.025).contains(&n))
            && m["units"] == "m",
        "网格未通过质量门"
    );
    if f["gap_risk"] == true {
        let gap = f["clearance_mm"].as_f64().context("缺少间隙")?;
        ensure!(
            r["issue"] == "narrow_gap"
                && m["feature_median_edge_mm"]
                    .as_f64()
                    .is_some_and(|h| h > 0. && gap / h >= 2.),
            "流隙加密未验证"
        );
    }
    if m["recipe"] != "baseline" {
        ensure!(
            r["action"] == m["recipe"]
                && intent::allowed(
                    r["issue"].as_str().unwrap_or_default(),
                    r["action"].as_str().unwrap_or_default(),
                    within_budget(f)
                ),
            "修复策略不符"
        );
    }
    Ok(())
}
fn within_budget(f: &Value) -> bool {
    matches!((f["clearance_mm"].as_f64(), f["volume_mm3"].as_f64()),(Some(g),Some(v)) if g>0. && v>0. && 7.*v/(g/3.).powi(3)<180000.)
}
fn remedy(root: &Path, issue: &str, hash: &str, facts: &Value) -> Result<Value> {
    let global = within_budget(facts);
    if let Some(prior) = library::recall(root, issue, hash, global) {
        return Ok(prior);
    }
    if let Some(prior) = evidence::recall(root, issue, hash, global) {
        return Ok(prior);
    }
    let (action, model) = intent::repair(issue, global)?;
    Ok(json!({"issue":issue,"action":action,"source":"model","decision":model}))
}
pub(crate) fn plan(input: &Path, root: &Path, demand: &str) -> Result<Value> {
    plan_traced(input, root, demand, &|_| {})
}

// Observers only receive fixed milestones. They cannot influence limits or the signed plan.
pub(crate) fn plan_traced(
    input: &Path,
    root: &Path,
    demand: &str,
    notify: &dyn Fn(&'static str),
) -> Result<Value> {
    notify("检查输入与任务目录");
    local(input)?;
    local(root)?;
    file(input)?;
    intent::clean(demand)?;
    let fmt = kind(input)?;
    ensure!(
        fmt != "step" || input.metadata()?.len() <= 32 * 1024 * 1024,
        "STEP 超出本机规划预算"
    );
    let hash = digest(input)?;
    ensure!(
        root.parent().is_some_and(Path::is_dir),
        "上级目录不存在，请先创建上级目录，任务目录本身应留空由程序新建"
    );
    ensure!(
        !present(root)?,
        "任务目录已存在，请只读检查原目录，或选择新的任务路径"
    );
    fs::create_dir(root)?;
    copy(input, &root.join(source(fmt)?), &hash)?;
    let mut stage = "geometry";
    let result = (|| -> Result<Value> {
        let facts = if fmt == "step" {
            publish_bytes(&root.join("geometry.py"), GEOMETRY)?;
            notify("检查几何、单位和端口");
            run_geometry(root, "survey", "")?;
            read(&root.join("survey.json"))?
        } else {
            Value::Null
        };
        stage = "model_plan";
        notify("模型解析需求与分析指标");
        let (task, llm) = intent::plan(demand, fmt, &facts)?;
        stage = "mesh";
        let (mesh, fix, trace) = if fmt == "step" {
            planner::mesh(root, &task, &facts, &hash, notify)?
        } else {
            (Value::Null, Value::Null, Value::Null)
        };
        let recipe = mesh["recipe"].as_str().unwrap_or("native");
        stage = "route";
        notify("核对后端能力与求解器选择");
        let (solver, adaptive) = match fmt {
            "step" => planner::route(demand, &task, &mesh, trace)?,
            "sim" => (Solver::Star, Value::Null),
            _ => (Solver::Qflux, Value::Null),
        };
        let mut p = json!({"schema":SCHEMA,"request":demand,"root":root,"kind":fmt,"solver":solver,"input_sha256":hash,"model":llm,"intent":task,"recipe":recipe,"facts":facts,"mesh":mesh,"remedy":fix,"artifacts":artifact_hashes(root,fmt,recipe)?});
        if !adaptive.is_null() {
            p["adaptive"] = adaptive;
        }
        ensure!(digest(input)? == hash, "规划期间源文件已变");
        publish(&root.join(PLAN), &p)?;
        let token = digest(&root.join(PLAN))?;
        checked_plan(root, &token)?;
        let mut v = decision(
            "ready",
            "plan",
            "authorize_mission",
            "请确认需求、端口、求解设置与资源。规划阶段未启动求解器。",
        );
        v["read_only"] = json!(false);
        v["plan_sha256"] = json!(token);
        v["solver"] = json!(solver);
        v["cells"] = mesh["cells"].clone();
        v["plan"] = p;
        Ok(v)
    })();
    if result.is_err() {
        let _ = publish(
            &root.join("stopped.json"),
            &json!({"schema":SCHEMA,"stage":stage,"input_sha256":hash,"solver_submitted":false}),
        );
        let _ = library::record(root);
    }
    result
}

pub(crate) fn execute(root: &Path, install: &Path, limit: u32, token: &str) -> Result<Value> {
    execute_traced(root, install, limit, token, &|_| {})
}
pub(crate) fn execute_traced(
    root: &Path,
    install: &Path,
    limit: u32,
    token: &str,
    notify: &dyn Fn(&'static str),
) -> Result<Value> {
    notify("复核计划指纹和授权范围");
    local(install)?;
    let plan = checked_plan(root, token)?;
    let fmt = plan["kind"].as_str().context("格式缺失")?;
    let solver: Solver = serde_json::from_value(plan["solver"].clone())?;
    if fmt == "step" && solver == Solver::Star {
        ensure!(
            plan["intent"]["steps"] == limit,
            "STAR 步数必须与已确认计划完全一致"
        );
    }
    solver.validate_install(install)?;
    ensure!(
        (1..=solver.limit()).contains(&limit)
            && !root.starts_with(install)
            && !present(&root.join(EXECUTE))?
            && !present(&root.join(CASE))?
            && !present(&root.join("stopped.json"))?,
        "范围超限或已尝试过，禁止重投"
    );
    publish(
        &root.join(EXECUTE),
        &json!({"schema":SCHEMA,"plan_sha256":token,"limit":limit,"solver":solver}),
    )?;
    let mut stage = "setup";
    let result = (|| -> Result<Value> {
        notify(if fmt == "step" {
            "建立原生工程并核对工况"
        } else {
            "核对原生工程副本"
        });
        let (file, expect) = if fmt == "step" && solver == Solver::Star {
            (star_setup::build(root, install, &plan)?, None)
        } else if fmt == "step" {
            build(root, install, limit)?;
            (root.join("prepared.qfx"), Some(&plan))
        } else {
            (root.join(source(fmt)?), None)
        };
        let hash = digest(&file)?;
        checked_plan(root, token)?;
        ensure!(
            fmt == "step" || plan["input_sha256"] == hash,
            "原生输入已变"
        );
        if fmt == "step" && solver == Solver::Star {
            star_setup::confirm(root, &plan, &hash)?;
        }
        stage = "native";
        notify("本机求解与独立重开复核");
        let outcome = run_checked(&file, &root.join(CASE), install, limit, &hash, expect)?;
        if outcome["workflow_state"] != "completed" {
            return Ok(outcome);
        }
        stage = "report";
        notify("核算指标、排序诊断并生成报告");
        evidence::finish(root)
    })();
    if !matches!(&result,Ok(v) if v["workflow_state"]=="completed") {
        let _ = publish(
            &root.join("execution-stop.json"),
            &json!({"stage":stage,"authorization":digest(&root.join(EXECUTE))?,"auto_resubmit":false}),
        );
    }
    let indexed = library::record(root).is_ok();
    result.map(|mut v| {
        v["experience_indexed"] = json!(indexed);
        v
    })
}
