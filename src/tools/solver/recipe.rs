//! 将受支持的 GUI 动作转换为内置配方。外部参数只作为 JSON 数据，不拼接用户 Python。
use super::project;
use crate::tools::common::paths::{case_root, resolve_case_path};
use crate::tools::ToolCtx;
use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};

const RECIPES: &str = include_str!("gui_actions.py");
pub(crate) const ACTIONS: &[&str] = &[
    "inspect",
    "init_project",
    "set_material",
    "convert_boundary",
    "save_project",
    "import_mesh",
    "open_project",
    "set_boundary",
    "start_solver",
    "solver_status",
    "cancel_solver",
    "export_slice",
];

pub(crate) fn schema() -> Value {
    json!({"type":"object","properties":{
        "action":{"type":"string","enum":ACTIONS,"description":"优先使用固定动作；不用另写 Python。与 code、script 互斥。"},
        "operation_id":{"type":"string","description":"写操作必填的唯一编号，1–96 位英文、数字、- 或 _。重试沿用相同编号。inspect、solver_status 不填。"},
        "input":{"type":"string","description":"init_project：刚通过 qflux_validate 的 02_mesh/*.cgns，沿用文件名。"},
        "inlet":{"type":"string","description":"init_project 入口名，默认 inlet"},
        "outlet":{"type":"string","description":"init_project 出口名，默认 outlet"},
        "wall":{"type":"string","description":"init_project 壁面名，默认 Wall"},
        "cores":{"type":"integer","minimum":1,"maximum":1024,"description":"init_project 并行核数，默认 1"},
        "max_iterations":{"type":"integer","minimum":1,"maximum":10000000,"description":"init_project 最大步数，默认 300"},
        "residual_limit":{"type":"number","exclusiveMinimum":0,"maximum":1,"description":"init_project 连续性及动量残差阈值，默认 1e-6"},
        "density_kg_m3":{"type":"number","exclusiveMinimum":0,"description":"set_material 恒定液体密度 kg/m³，必填"},
        "viscosity_pa_s":{"type":"number","exclusiveMinimum":0,"description":"set_material 动力黏度 Pa·s，必填"},
        "boundary":{"type":"string","description":"set_boundary：当前工程中已有的速度入口或压力出口名称。"},
        "speed_m_s":{"type":"number","minimum":0,"description":"法向入口速度 m/s，convert_boundary 两项都填；set_boundary 二选一。"},
        "gauge_pa":{"type":"number","description":"出口表压 Pa，convert_boundary 两项都填；set_boundary 二选一。"},
        "task_id":{"type":"integer","minimum":1,"description":"仅 cancel_solver：用户明确要求取消时，填写当前在算的原生任务号；取消请求不等于已停止。"},
        "axis":{"type":"string","enum":["x","y","z"],"description":"export_slice：法向轴。"},
        "position_m":{"type":"number","description":"切片在指定轴的坐标，单位 m；省略取全域中点。"},
        "field":{"type":"string","enum":["speed","pressure","both"],"description":"切片变量，默认 both。"},
        "code":{"type":"string","description":"固定动作不支持时使用的宿主代码，不得混用 action 或 script。"},
        "script":{"type":"string","description":"固定动作不支持时使用的 GUI Python 脚本路径。"}
    }})
}

pub(super) fn source(args: &Value, ctx: &ToolCtx) -> Result<String> {
    ensure!(ctx.cfg.qflux.live_gui, "固定动作只在实时 GUI 模式执行");
    ensure!(
        !ctx.wf.case_dir.trim().is_empty(),
        "先创建或恢复案例，再操作 GUI"
    );
    let root = case_root(ctx);
    let action = args["action"].as_str().context("缺少 action")?;
    let read_only = matches!(action, "inspect" | "solver_status");
    let fields: &[&str] = match action {
        "set_boundary" => &["boundary", "speed_m_s", "gauge_pa"],
        "export_slice" => &["axis", "position_m", "field"],
        "cancel_solver" => &["task_id"],
        _ => project::fields(action).unwrap_or_default(),
    };
    for k in args.as_object().context("参数必须为对象")?.keys() {
        ensure!(
            matches!(k.as_str(), "action" | "purpose")
                || (k == "operation_id" && !read_only)
                || fields.contains(&k.as_str()),
            "动作 {action} 不接受参数 {k}"
        );
    }
    let mut data = args.clone();
    data.as_object_mut().unwrap().remove("purpose");
    let key = args["operation_id"].as_str().unwrap_or_default();
    if !read_only {
        ensure!(
            !key.is_empty()
                && key.len() <= 96
                && key
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-'),
            "operation_id 限 1 至 96 位英文字母、数字、横线或下划线"
        );
    }
    let building = project::fields(action).is_some();
    if building {
        project::bind(&root, args, &mut data)?;
    } else if !read_only {
        let (_, setup) = crate::precheck::latest_setup(&root)
            .context("需先按工况生成 *.setup.json，明确工程及网格来源")?;
        if action == "import_mesh" {
            let input = setup
                .pointer("/mesh/source_cgns")
                .and_then(Value::as_str)
                .context("缺少 mesh.source_cgns")?;
            let path = resolve_case_path(&root, input)?;
            let hash = crate::validation::sha256(&path)?;
            ensure!(
                super::validated_setup_mesh(&root, &path, &hash),
                "网格路径或 SHA256 与本案例不符"
            );
            data["mesh"] = json!(path);
            data["digest"] = json!(hash);
            data["cells"] = json!(setup
                .pointer("/mesh/cells")
                .and_then(Value::as_u64)
                .filter(|n| *n > 0)
                .context("缺少正数 mesh.cells")?);
        } else {
            let raw = setup
                .pointer("/files/QFlux")
                .and_then(Value::as_str)
                .context("缺少 files.QFlux")?;
            let project = resolve_case_path(&root, crate::tools::DIR_PROJECT)?;
            let qfx = resolve_case_path(&root, raw)?;
            ensure!(
                qfx.is_file()
                    && qfx.parent() == Some(project.as_path())
                    && qfx
                        .extension()
                        .is_some_and(|s| s.eq_ignore_ascii_case("qfx")),
                "请选择 03_project 下已保存的源 QFX"
            );
            data["qfx"] = json!(qfx);
            if action == "start_solver" {
                ensure!(
                    ctx.wf.mesh_done,
                    "请先用 qflux_validate 核实 setup 绑定的 CGNS 网格"
                );
            }
            if action == "cancel_solver" {
                ensure!(args["task_id"].as_u64().is_some_and(|n| n > 0), "取消必须明确指定原生任务号");
            }
            if action == "set_boundary" {
                ensure!(
                    args["boundary"]
                        .as_str()
                        .is_some_and(|n| !n.trim().is_empty() && n.len() <= 256),
                    "需要非空 boundary，请先 inspect"
                );
                ensure!(
                    args["speed_m_s"].is_number() ^ args["gauge_pa"].is_number(),
                    "入口速度和出口表压必须二选一"
                );
            }
            if action == "export_slice" {
                ensure!(ctx.wf.solve_done, "请先通过 qflux_verify，再导出末场");
                ensure!(args["axis"].is_string(), "需要 axis：x、y 或 z");
                let dir = crate::run_store::active(&project)?;
                let (_, dat) = super::validation::final_field(&dir)?;
                ensure!(
                    crate::run_store::input_for_run(&dir)?.canonicalize()? == qfx.canonicalize()?,
                    "末场来源不是当前 QFX，请重新核验"
                );
                let result = resolve_case_path(&root, &format!("04_results/slices/{key}"))?;
                ensure!(
                    result.starts_with(resolve_case_path(&root, "04_results")?),
                    "切片输出目录不属于结果目录"
                );
                data["dest"] = json!(result);
                data["dat"] = json!(resolve_case_path(&root, &dat.to_string_lossy())?);
                data["digest"] = json!(crate::validation::sha256(&dat)?);
            }
        }
    }
    // 操作编号由 GUI 作业层管理；启动动作的路由固定在下方，不把名称误识别为第二次启动。
    if action != "export_slice" {
        data.as_object_mut().unwrap().remove("operation_id");
    }
    if action == "start_solver" {
        data.as_object_mut().unwrap().remove("action");
    }
    // 用双重序列化保持路径、引号和 Unicode 的值；脚本在独立函数作用域内运行。
    let payload = serde_json::to_string(&serde_json::to_string(&data)?)?;
    let mut code = format!("{RECIPES}\n_qfa_args = json.loads({payload})\n");
    // 显式启动语句经过与手写脚本完全相同的预检和当前工程检查，不放在共享脚本正文中。
    if building {
        code.push_str(project::SOURCE);
        code.push_str(
            "\nprint(json.dumps(_qfa_project(_qfa_args),ensure_ascii=False,allow_nan=False))\n",
        );
    } else if action == "start_solver" {
        code.push_str("_qfa_previous = _qfa_prepare_start(_qfa_args)\n_qfa_cmd.ICmdStartSolver(True, 1)\nprint(json.dumps({'submitted':True,'next':'solver_status','previous_task':_qfa_previous,'native':_qfa_status()},ensure_ascii=False))\n");
    } else if ACTIONS.contains(&action) {
        code.push_str(
            "print(json.dumps(_qfa_action(_qfa_args),ensure_ascii=False,allow_nan=False))\n",
        );
    } else {
        bail!("未知固定动作");
    }
    super::validate_qflux_gui_code(&code)?;
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::{context::ctx_setup, ToolEv};

    #[test]
    fn actions_are_typed_and_distinct_from_freeform_scripts() {
        let (mut cfg, mut wf, cancel) = ctx_setup();
        cfg.qflux.live_gui = true;
        let mut emit = |_: ToolEv| {};
        let ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        for invalid in [
            json!({"action":"inspect","code":"print(1)"}),
            json!({"action":"inspect","operation_id":"stale"}),
            json!({"action":"export_slice","axis":"bad","operation_id":"1"}),
            json!({"action":"start_solver"}),
            json!({"action":"open_project","operation_id":"../bad"}),
            json!({"action":"set_boundary","operation_id":"we","speed_m_s":-1}),
            json!({"action":"not_known"}),
            json!({"script":"a.py","axis":"x"}),
        ] {
            assert!(
                super::super::qflux_script_source(&invalid.to_string(), &ctx).is_err(),
                "{invalid}"
            );
        }
        for a in ["inspect", "solver_status"] {
            let script =
                super::super::qflux_script_source(&json!({"action":a}).to_string(), &ctx).unwrap();
            assert!(script.contains("_qfa_action(_qfa_args)"));
            assert!(!script.contains("ICmdStartSolver"));
        }
    }

    #[test]
    fn fixed_writes_require_a_bound_project_and_checked_result() {
        let (mut cfg, mut wf, cancel) = ctx_setup();
        cfg.qflux.live_gui = true;
        let dir = std::env::temp_dir().join(crate::run_store::unique_id());
        wf.case_dir = dir.to_string_lossy().into_owned();
        std::fs::create_dir_all(dir.join("03_project")).unwrap();
        let mut emit = |_: ToolEv| {};
        let ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let start = json!({"action":"start_solver","operation_id":"one"});
        assert!(source(&start, &ctx).is_err());
        std::fs::write(dir.join("03_project/model.qfx"), b"input").unwrap();
        std::fs::write(
            dir.join("03_project/test.setup.json"),
            r#"{"files":{"QFlux":"03_project/model.qfx"}}"#,
        )
        .unwrap();
        assert!(source(&start, &ctx).is_err(), "没有网格验收不得启动");
        ctx.wf.mesh_done = true;
        let code = source(&start, &ctx).unwrap();
        assert_eq!(code.matches("ICmdStartSolver(").count(), 1);
        assert!(source(
            &json!({"action":"export_slice","axis":"z","operation_id":"two"}),
            &ctx
        )
        .is_err());
        assert!(source(&json!({"action":"set_boundary","boundary":"test","operation_id":"bc","speed_m_s":0.5,"gauge_pa":0.0}),&ctx).is_err());
        std::fs::write(
            dir.join("03_project/test.setup.json"),
            r#"{"files":{"QFlux":"../model.qfx"}}"#,
        )
        .unwrap();
        assert!(source(&start, &ctx).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
