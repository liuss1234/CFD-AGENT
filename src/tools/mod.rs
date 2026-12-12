//! 工具 Schema、参数兼容与统一路由。

mod commands;
mod common;
mod context;
mod files;
mod geometry;
mod mesh;
mod solver;
pub(crate) mod outcome;

use outcome::{ToolOutcome, RECORDED_TOOLS};

pub use context::{ToolCtx, ToolEv, ToolOut, CASE_SUBDIRS, DIR_GEOMETRY, DIR_MESH, DIR_PROJECT, DIR_RESULTS};
// 保留原 tools::dir_for_ext 公共入口；本二进制中的调用已随附件实现迁移。
#[allow(unused_imports)]
pub use files::dir_for_ext;
pub use files::import_attachment;
pub(crate) use solver::{qflux_script_source, validate_qflux_gui_code};

use crate::adapters::{self, QStage};
use crate::llm::ToolDef;
use crate::workflow::{Stage, StepStatus};
use serde_json::{json, Value};
use crate::tools::common::validate_tool_args;
use crate::tools::files::{tool_configure, tool_get_state, tool_create_case, tool_write_file, tool_read_file, tool_list_files, tool_get_output};
use crate::tools::geometry::tool_run_geometry;
use crate::tools::mesh::tool_run_mesh;
use crate::tools::solver::{tool_qflux_run, tool_qflux_validate};
use crate::tools::commands::{tool_run_command, tool_stop};

#[cfg(test)]
#[path = "../acceptance_tests.rs"]
mod acceptance_tests;

#[cfg(test)]
#[path = "../repair_tests.rs"]
mod repair_tests;

pub fn defs() -> Vec<ToolDef> {
    let mut definitions = vec![
        ToolDef {
            name: "configure".into(),
            description: "修改智能体配置。只传需要修改的字段。用于设置几何工具、网格软件、QFLUX 路径/可执行文件名、核数、数据时刻、残差收敛阈值、工作目录、LLM 提供商与模型。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "enabled_skills": {"type":"array", "items":{"type":"string"}, "description":"启用的技能名称列表，替换当前启用清单；必须已安装，传空数组关闭全部技能"},
                    "geometry_tool": {"type": "string", "description": "几何工具名称，如 FreeCAD、SolidWorks、SpaceClaim"},
                    "geometry_exe": {"type": "string", "description": "几何工具可执行文件完整路径或命令名"},
                    "geometry_args": {"type": "string", "description": "几何脚本运行参数模板，占位符 {exe} {script} {case_dir}"},
                    "geometry_check_exe": {"type":"string","description":"独立几何校验器，留空使用 FreeCAD"},
                    "geometry_check_args": {"type":"string","description":"校验参数模板：{exe} {script} {input} {report} {case_dir}"},
                    "mesh_tool": {"type": "string", "description": "网格软件名称，如 Gmsh、ICEM CFD、Pointwise"},
                    "mesh_exe": {"type": "string", "description": "网格软件可执行文件完整路径或命令名"},
                    "mesh_args": {"type": "string", "description": "网格参数模板，占位符 {exe} {input} {output} {case_dir}"},
                    "mesh_check_exe": {"type":"string","description":"网格校验 Python/程序，留空使用 python+gmsh"},
                    "mesh_check_args": {"type":"string","description":"校验参数模板：{exe} {script} {input} {report} {case_dir}"},
                    "qflux_path": {"type": "string", "description": "QFLUX 安装根目录"},
                    "qflux_ui_to_core": {"type": "string", "description": "qfx 转 case 的可执行文件名"},
                    "qflux_partition": {"type": "string", "description": "分区可执行文件名"},
                    "qflux_qcore": {"type": "string", "description": "求解器可执行文件名"},
                    "qflux_recombine": {"type": "string", "description": "结果合并可执行文件名"},
                    "qflux_mpi": {"type": "string", "description": "MPI 启动器，如 mpiexec；留空表示串行"},
                    "qflux_env_script": {"type": "string", "description": "加载许可证/环境变量的脚本路径（.bat/.sh）"},
                    "qflux_check_exe":{"type":"string","description":"与 qfxPyApi ABI 匹配的 Python，用于独立读取结果场"},
                    "qflux_check_args":{"type":"string","description":"可选自定义结果校验参数模板"},
                    "qflux_data_time": {"type": "number", "description": "QFLUX 分区/合并使用的数据时刻，定常默认 0"},
                    "qflux_residual_tolerance": {"type": "number", "exclusiveMinimum": 0, "description": "最大残差收敛阈值，默认 1e-4"},
                    "cores": {"type": "integer", "minimum": 1, "maximum": 4096, "description": "并行核数"},
                    "case_dir": {"type": "string", "description": "当前案例目录"},
                    "workspace": {"type": "string", "description": "工作目录（案例根目录）"},
                    "llm_provider": {"type": "string", "enum": ["openai", "ollama"], "description": "模型后端"},
                    "llm_base_url": {"type": "string", "description": "OpenAI 兼容接口 Base URL"},
                    "llm_api_key": {"type": "string", "description": "API Key"},
                    "llm_model": {"type": "string", "description": "当前后端的模型名"}
                }
            }),
        },
        ToolDef {
            name: "get_state".into(),
            description: "查看当前配置、CFD 工作流进度、案例目录文件列表和最近命令输出。执行任何操作前可先调用以确认路径。".into(),
            parameters: json!({"type": "object", "properties": {}}),
        },
        ToolDef {
            name: "create_case".into(),
            description: "在工作目录下创建 CFD 案例目录（自动加时间前缀 YYYYMMDD-HHMM_），并切换工作流到该案例；同名案例已存在时复用原目录（续做），不会重复新建。".into(),
            parameters: json!({
                "type": "object",
                "properties": {"name": {"type": "string", "description": "案例名，如 airfoil-01，不能包含路径分隔符"}},
                "required": ["name"]
            }),
        },
        ToolDef {
            name: "write_file".into(),
            description: "向案例目录写入文件（脚本、几何参数、网格配置等），自动创建父目录。路径相对于案例目录，或使用工作目录内的绝对路径。交付目录约定：01_geometry/ 放几何脚本与 STEP，02_mesh/ 放 .geo/.msh，03_project/ 放 .qfx/.case，04_results/ 放结果。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "文件路径，如 geometry.py 或 mesh.geo"},
                    "content": {"type": "string", "description": "完整文件内容"}
                },
                "required": ["path", "content"]
            }),
        },
        ToolDef {
            name: "read_file".into(),
            description: "读取案例目录内的文本文件（脚本、日志、参数文件）。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "文件路径"},
                    "max_bytes": {"type": "integer", "description": "最大读取字节数，默认 50000"}
                },
                "required": ["path"]
            }),
        },
        ToolDef {
            name: "list_files".into(),
            description: "列出案例目录（或指定子目录）中的文件与子目录，包含大小。".into(),
            parameters: json!({
                "type": "object",
                "properties": {"path": {"type": "string", "description": "相对案例目录的路径，缺省为案例根目录"}}
            }),
        },
        ToolDef {
            name: "run_geometry".into(),
            description: "运行几何建模脚本（FreeCAD 用 .py/.fcmacro，SolidWorks 用宏，自定义工具按其参数模板）。脚本需先用 write_file 写入案例目录。脚本应一次完成建模、几何清理、流体域抽取，并用 FreeCAD 的 isValid()/checkGeometry 做简单闭合检查并打印结果；运行后必须导出非空的 STEP/BREP/IGES/STL 到 01_geometry，否则视为失败。".into(),
            parameters: json!({
                "type": "object",
                "properties": {"script": {"type": "string", "description": "脚本相对路径；留空则自动查找案例目录中的 .py/.fcmacro/.bas 文件"}}
            }),
        },
        ToolDef {
            name: "run_mesh".into(),
            description: "运行网格划分。Gmsh 典型用法：输入 01_geometry/ 下的 .step 或 02_mesh/ 下的 .geo，输出默认 02_mesh/mesh.msh。参数由网格适配器的参数模板决定。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "input": {"type": "string", "description": "输入文件相对路径；留空自动查找 .geo/.step/.stp/.brep/.iges"},
                    "output": {"type": "string", "description": "输出文件相对路径，默认 mesh.msh"}
                    ,"dimension":{"type":"integer","enum":[2,3],"description":"网格维度，默认3；2D 案例显式传2"}
                }
            }),
        },
        ToolDef {
            name: "qflux_validate".into(),
            description: "独立后台回读 QFX/CGNS/MSH，按期望清单核验区域、边界、单元数和尺寸。只运行随程序内嵌的验收脚本，不改当前 GUI、不保存输入工程。实时模式也可使用此独立验收；需预先配置匹配 qfxPyApi 的 qflux_check_exe。".into(),
            parameters: json!({"type":"object","properties":{
                "input":{"type":"string","description":"要独立回读的 .qfx/.cgns/.msh 路径"},
                "expected":{"type":"string","description":"期望区域/边界/尺寸 JSON 清单路径，参见技能 qflux-handoff.md"}
            },"required":["input","expected"]}),
        },
        ToolDef {
            name: "qflux_execute".into(),
            description: "在绑定的 QFLUX GUI 宿主中实时执行 Python，适用于网格导入、工程设置和后处理。code 与 script 必须二选一。宿主未连接时失败，不回退独立进程；不要初始化/关闭宿主或直接套用带 argparse 的离线脚本。较长操作拆成多个短调用，GUI 可能在每次调用结束后刷新，不保证逐条命令动画。".into(),
            parameters: json!({"type":"object","properties":{
                "code":{"type":"string","description":"使用当前 GUI 上下文的 Python 代码"},
                "script":{"type":"string","description":"案例或允许目录中的 UTF-8 Python 脚本路径"}
            }}),
        },
        ToolDef {
            name: "qflux_run".into(),
            description: "执行 QFLUX 后台命令行计算，不同步当前 GUI 工程。stage 取值：preprocess（qfx→case）、partition（网格分区）、solve（求解）、recombine（合并结果）。MPI 留空或核数为 1 时自动跳过 partition/recombine，串行求解后仍核验残差。solve 可能长时间运行。GUI 导入与设置请用 qflux_execute。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "stage": {"type": "string", "enum": ["preprocess", "partition", "solve", "recombine"]},
                    "case": {"type": "string", "description": "QFLUX case 名称（不含 .case 后缀），默认取案例目录名"},
                    "qfx": {"type": "string", "description": "前处理用的 .qfx 文件相对路径；留空则自动查找"}
                },
                "required": ["stage"]
            }),
        },
        ToolDef {
            name: "run_command".into(),
            description: "执行外部命令（仅在专用工具不适用时使用，如检查许可证、调用其他前后处理工具）。实时模式禁止直接运行独立 QFLUX API，请用 qflux_execute。外部进程输出不表示当前 GUI 已更新。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "program": {"type": "string", "description": "可执行文件或命令"},
                    "args": {"type": "array", "items": {"type": "string"}, "description": "参数列表"},
                    "cwd": {"type": "string", "description": "工作目录，默认案例目录"}
                },
                "required": ["program"]
            }),
        },
        ToolDef {
            name: "stop_process".into(),
            description: "停止当前正在运行的外部进程（几何、网格或求解）。".into(),
            parameters: json!({"type": "object", "properties": {}}),
        },
        ToolDef {
            name: "get_output".into(),
            description: "查看最近命令的输出末尾若干行，用于检查残差、报错或网格统计。".into(),
            parameters: json!({
                "type": "object",
                "properties": {"lines": {"type": "integer", "description": "行数，默认 60，最多 300"}}
            }),
        },
    ];
    for definition in &mut definitions {
        definition.parameters["additionalProperties"] = json!(false);
    }
    definitions
}

pub fn execute(name: &str, raw_args: &str, ctx: &mut ToolCtx) -> ToolOut {
    // 专家走 execute_traced，整个批次持有同一把锁，不在内部重复加锁。
    let _guard = if !ctx.wf.case_dir.trim().is_empty()
        && matches!(name, "write_file" | "run_geometry" | "run_mesh" | "qflux_validate" | "qflux_run" | "run_command") {
        match crate::team::case_lock(&ctx.wf.case_dir) {
            Ok(lock) => Some(lock),
            Err(e) => return ToolOut {ok:false, content:e.to_string()},
        }
    } else { None };
    execute_traced(name, raw_args, ctx).0
}

/// 一次执行同时返回传统文本和本次调用的结构化证据。禁止为获取证据重跑工具。
pub(crate) fn execute_traced(name: &str, raw_args: &str, ctx: &mut ToolCtx)
    -> (ToolOut, Option<(ToolOutcome, Option<std::path::PathBuf>)>) {
    let stage = match name {
        "run_geometry" => Some(Stage::Geometry),
        "run_mesh" => Some(Stage::Mesh),
        _ => None,
    };
    let mut outcome = ToolOutcome::new(stage);
    let output = dispatch(name, raw_args, ctx, &mut outcome);
    if !RECORDED_TOOLS.contains(&name) {
        return (output, None);
    }
    outcome.finish(output);
    let root = common::paths::case_root(ctx);
    let record = outcome.persist(&root, &crate::run_store::unique_id());
    if let Err(error) = &record {
        // 存储故障明确显示；已完成的外部操作不会因此被重放或改写工作流。
        let warning = format!("结构化结果保存失败：{error:#}");
        ctx.wf.push_log(&warning);
        (ctx.emit)(ToolEv::Log(warning.clone()));
        outcome.message.push_str(&format!("\n{warning}"));
    }
    if let Ok(path) = &record {
        if let Err(e) = crate::review::remember(&root, ctx.cfg, &outcome, path) {
            let warning = format!("审核索引未保存，不可复用：{e}");
            (ctx.emit)(ToolEv::Log(warning.clone()));
            outcome.message.push_str(&format!("\n{warning}"));
        }
    }
    let output = outcome.render();
    (output, Some((outcome, record.ok())))
}

/// 旧模型边界与失败阶段传播保持原样；结构化数据沿同步调用显式传入。
fn dispatch(name: &str, raw_args: &str, ctx: &mut ToolCtx, outcome: &mut ToolOutcome) -> ToolOut {
    let mut args: Value = if raw_args.trim().is_empty() {
        json!({})
    } else {
        match serde_json::from_str(raw_args) {
            Ok(v) => v,
            Err(e) => {
                return ToolOut {
                    ok: false,
                    content: format!("工具参数不是合法 JSON：{e}"),
                }
            }
        }
    };

    // 保留旧版字符串参数与中文阶段别名兼容，但不再丢弃类型错误的数组元素。
    if name == "run_command" {
        if let Some(text) = args.get("args").and_then(Value::as_str) {
            let parts = adapters::split_args(text);
            args["args"] = json!(parts);
        }
    }
    if name == "qflux_run" {
        if let Some(stage) = args
            .get("stage")
            .and_then(Value::as_str)
            .and_then(QStage::parse)
        {
            args["stage"] = json!(match stage {
                QStage::Preprocess => "preprocess",
                QStage::Partition => "partition",
                QStage::Solve => "solve",
                QStage::Recombine => "recombine",
            });
        }
    }
    if let Err(error) = validate_tool_args(name, &args) {
        return ToolOut {
            ok: false,
            content: format!("工具参数无效：{error:#}"),
        };
    }

    // 配置级产物前置：只拦截配置声明的必需输入，不替代工具内部的路径与快照校验。
    if let Err(error) =
        crate::workflow_config::check_tool(name, &args, &common::paths::case_root(ctx))
    {
        ctx.wf.stage = Stage::Failed;
        (ctx.emit)(ToolEv::Stage(Stage::Failed.label().into()));
        return ToolOut {
            ok: false,
            content: format!("前置条件未满足：{error:#}"),
        };
    }

    let step_count = ctx.wf.steps.len();
    let res = match name {
        "configure" => tool_configure(&args, ctx),
        "get_state" => tool_get_state(ctx),
        "create_case" => tool_create_case(&args, ctx),
        "write_file" => tool_write_file(&args, ctx),
        "read_file" => tool_read_file(&args, ctx),
        "list_files" => tool_list_files(&args, ctx),
        "run_geometry" => tool_run_geometry(&args, ctx, outcome),
        "run_mesh" => tool_run_mesh(&args, ctx, outcome),
        "qflux_run" => tool_qflux_run(&args, ctx, outcome),
        "qflux_validate" => tool_qflux_validate(&args, ctx, outcome),
        "run_command" => tool_run_command(&args, ctx),
        "stop_process" => tool_stop(ctx),
        "get_output" => tool_get_output(&args, ctx),
        _ => Err(anyhow::anyhow!("未知工具：{name}")),
    };

    match res {
        Ok(s) => ToolOut {
            ok: true,
            content: s,
        },
        Err(e) => {
            if matches!(
                name,
                "run_command" | "run_geometry" | "run_mesh" | "qflux_run"
            ) {
                ctx.wf.stage = Stage::Failed;
                if ctx.wf.steps.len() > step_count {
                    if let Some(step) = ctx.wf.steps.last_mut() {
                        step.status = StepStatus::Err;
                    }
                }
                (ctx.emit)(ToolEv::Stage(Stage::Failed.label().into()));
            }
            ToolOut {
                ok: false,
                content: format!("执行失败：{e:#}"),
            }
        }
    }
}
