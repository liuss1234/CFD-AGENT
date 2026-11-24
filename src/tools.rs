//! 工具定义与执行
//!
//! 模型通过 Function Calling 调用这里注册的工具，完成几何、网格、QFLUX 全流程操作。
//! 所有文件读写限制在工作目录 / 案例目录 / 软件安装目录内。

use crate::adapters::{self, QStage};
use crate::config::{Config, ExecScope};
use crate::llm::ToolDef;
use crate::process::CmdSpec;
use crate::workflow::{Stage, StepStatus, Workflow};
use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

// 显式启用的验收驱动仅在测试构建中加载，不进入桌面软件。
#[cfg(test)]
#[path = "acceptance_tests.rs"]
mod acceptance_tests;

#[cfg(test)]
#[path = "repair_tests.rs"]
mod repair_tests;

/// 执行过程中回传给界面的信息
pub enum ToolEv {
    /// 子进程输出行
    Log(String),
    /// 阶段变化（用于顶部进度条）
    Stage(String),
}

// ---------------------------------------------------------------------------
// 交付目录结构（案例目录下固定四个子目录）
// ---------------------------------------------------------------------------
/// 几何：脚本与 STEP/IGES/BREP/STL 等
pub const DIR_GEOMETRY: &str = "01_geometry";
/// 网格：.geo 源文件与 .msh 网格
pub const DIR_MESH: &str = "02_mesh";
/// 工程文件：.qfx、.case 与求解工作目录
pub const DIR_PROJECT: &str = "03_project";
/// 求解结果：dat / plt / vtk / 残差曲线等
pub const DIR_RESULTS: &str = "04_results";

/// 所有交付子目录
pub const CASE_SUBDIRS: [&str; 4] = [DIR_GEOMETRY, DIR_MESH, DIR_PROJECT, DIR_RESULTS];

/// 案例目录内建四个交付子目录
fn ensure_case_dirs(root: &Path) -> Result<()> {
    for sub in CASE_SUBDIRS {
        std::fs::create_dir_all(root.join(sub))
            .with_context(|| format!("创建交付目录失败：{}", root.join(sub).display()))?;
    }
    Ok(())
}

/// 按后缀决定附件应放入的交付子目录
pub fn dir_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "step" | "stp" | "iges" | "igs" | "brep" | "stl" | "x_t" | "x_b" | "sldprt" | "catpart"
        | "3dm" | "fcmacro" | "py" | "bas" | "swp" | "scr" | "dxf" | "dwg" | "obj" => DIR_GEOMETRY,
        "geo" | "msh" | "cgns" | "nas" | "unv" | "neu" => DIR_MESH,
        "dat" | "res" | "plt" | "vtk" | "csv" | "tec" | "out" | "ens" | "chk" => DIR_RESULTS,
        _ => DIR_PROJECT,
    }
}

/// 把用户附件复制到案例目录对应子目录，返回目标路径
pub fn import_attachment(root: &Path, src: &Path) -> Result<PathBuf> {
    if !src.is_file() {
        bail!("附件不存在：{}", src.display());
    }
    let ext = src
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let dir = root.join(dir_for_ext(&ext));
    std::fs::create_dir_all(&dir)?;
    let file_name = src
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "attachment".into());
    let mut dest = dir.join(&file_name);
    // 同名文件已存在时自动加序号，避免覆盖历史产物
    if dest.exists() {
        let stem = Path::new(&file_name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "attachment".into());
        let suffix = Path::new(&file_name)
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .unwrap_or_default();
        for i in 2..1000 {
            let cand = dir.join(format!("{stem}-{i}{suffix}"));
            if !cand.exists() {
                dest = cand;
                break;
            }
        }
    }
    std::fs::copy(src, &dest).with_context(|| format!("复制附件失败：{}", src.display()))?;
    Ok(dest)
}

/// 把案例根目录下的散落产物归集到指定子目录（仅处理给定后缀、不递归）
fn collect_into(root: &Path, target: &Path, exts: &[&str]) -> Vec<String> {
    let mut moved = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return moved;
    };
    if std::fs::create_dir_all(target).is_err() {
        return moved;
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
        if !exts.iter().any(|x| x.eq_ignore_ascii_case(&ext)) {
            continue;
        }
        let Some(name) = p.file_name().map(|s| s.to_string_lossy().to_string()) else {
            continue;
        };
        let dest = target.join(&name);
        if dest.exists() {
            continue;
        }
        // 优先重命名，跨盘等失败时回退为复制
        if std::fs::rename(&p, &dest).is_err() {
            if std::fs::copy(&p, &dest).is_err() {
                continue;
            }
            let _ = std::fs::remove_file(&p);
        }
        moved.push(name);
    }
    moved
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
fn archive_qflux_results(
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

/// 工具执行上下文
pub struct ToolCtx<'a> {
    pub cfg: &'a mut Config,
    pub wf: &'a mut Workflow,
    pub cancel: &'a Arc<AtomicBool>,
    pub emit: &'a mut dyn FnMut(ToolEv),
}

/// 工具结果
pub struct ToolOut {
    pub ok: bool,
    pub content: String,
}

struct RunReport {
    ok: bool,
    content: String,
}

impl RunReport {
    /// 保留完整失败日志，同时让统一工具入口正确传播失败标志。
    fn into_result(self) -> Result<String> {
        if self.ok {
            Ok(self.content)
        } else {
            Err(anyhow::anyhow!(self.content))
        }
    }
}

// ---------------------------------------------------------------------------
// 工具 Schema
// ---------------------------------------------------------------------------
pub fn defs() -> Vec<ToolDef> {
    let mut definitions = vec![
        ToolDef {
            name: "configure".into(),
            description: "修改智能体配置。只传需要修改的字段。用于设置几何工具、网格软件、QFLUX 路径/可执行文件名、核数、数据时刻、残差收敛阈值、工作目录、LLM 提供商与模型。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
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
            name: "qflux_run".into(),
            description: "执行 QFLUX 阶段。stage 取值：preprocess（qfx→case）、partition（网格分区）、solve（求解）、recombine（合并结果）。并行模式按顺序执行；MPI 留空或核数为 1 时自动跳过 partition/recombine，串行求解后仍核验残差。solve 可能长时间运行。".into(),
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
            description: "执行任意命令（仅在专用工具不适用时使用，如检查许可证、调用其他前后处理工具）。执行前请确认命令安全。".into(),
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

/// 对已注册的简单工具 Schema 做执行前校验；校验通过前绝不改配置或启动程序。
fn validate_tool_args(name: &str, args: &Value) -> Result<()> {
    fn check(value: &Value, schema: &Value, path: &str) -> Result<()> {
        let valid = match schema["type"].as_str().unwrap_or("") {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.as_f64().is_some_and(f64::is_finite),
            "boolean" => value.is_boolean(),
            _ => true,
        };
        if !valid {
            bail!("参数 {path} 类型不正确，要求 {}", schema["type"]);
        }
        if let Some(options) = schema["enum"].as_array() {
            if !options.contains(value) {
                bail!("参数 {path} 不在允许取值中");
            }
        }
        if let Some(number) = value.as_f64() {
            if schema["minimum"].as_f64().is_some_and(|min| number < min)
                || schema["maximum"].as_f64().is_some_and(|max| number > max)
                || schema["exclusiveMinimum"]
                    .as_f64()
                    .is_some_and(|min| number <= min)
            {
                bail!("参数 {path} 超出允许范围");
            }
        }
        if let Some(object) = value.as_object() {
            if let Some(required) = schema["required"].as_array() {
                for key in required.iter().filter_map(Value::as_str) {
                    if !object.contains_key(key) {
                        bail!("缺少参数 {path}.{key}");
                    }
                }
            }
            let properties = schema["properties"].as_object();
            for (key, value) in object {
                match properties.and_then(|p| p.get(key)) {
                    Some(property) => check(value, property, &format!("{path}.{key}"))?,
                    None => bail!("未知参数 {path}.{key}；请使用该工具已声明的字段"),
                }
            }
        }
        if let Some(array) = value.as_array() {
            for (index, value) in array.iter().enumerate() {
                check(value, &schema["items"], &format!("{path}[{index}]"))?;
            }
        }
        Ok(())
    }
    let definition = defs()
        .into_iter()
        .find(|definition| definition.name == name)
        .ok_or_else(|| anyhow::anyhow!("未知工具：{name}"))?;
    check(args, &definition.parameters, name)
}

// ---------------------------------------------------------------------------
// 执行入口
// ---------------------------------------------------------------------------
pub fn execute(name: &str, raw_args: &str, ctx: &mut ToolCtx) -> ToolOut {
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

    let step_count = ctx.wf.steps.len();
    let res = match name {
        "configure" => tool_configure(&args, ctx),
        "get_state" => tool_get_state(ctx),
        "create_case" => tool_create_case(&args, ctx),
        "write_file" => tool_write_file(&args, ctx),
        "read_file" => tool_read_file(&args, ctx),
        "list_files" => tool_list_files(&args, ctx),
        "run_geometry" => tool_run_geometry(&args, ctx),
        "run_mesh" => tool_run_mesh(&args, ctx),
        "qflux_run" => tool_qflux_run(&args, ctx),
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

// ---------------------------------------------------------------------------
// 各工具实现
// ---------------------------------------------------------------------------
fn tool_configure(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let cfg = &mut *ctx.cfg;
    let data_time = args.get("qflux_data_time").and_then(Value::as_f64);
    let residual_tolerance = args.get("qflux_residual_tolerance").and_then(Value::as_f64);
    if data_time.is_some_and(|v| !v.is_finite()) {
        bail!("qflux_data_time 必须是有限数值");
    }
    if residual_tolerance.is_some_and(|v| !v.is_finite() || v <= 0.0) {
        bail!("qflux_residual_tolerance 必须是大于 0 的有限数值");
    }
    if let Some(v) = get_str(args, "geometry_tool") {
        cfg.geometry.name = v;
    }
    if let Some(v) = get_str(args, "geometry_exe") {
        cfg.geometry.exe = v;
    }
    if let Some(v) = get_str(args, "geometry_args") {
        cfg.geometry.args_template = v;
    }
    if let Some(v) = args.get("geometry_check_exe").and_then(Value::as_str) {
        cfg.geometry.check_exe = v.trim().into();
    }
    if let Some(v) = args.get("geometry_check_args").and_then(Value::as_str) {
        cfg.geometry.check_args_template = v.into();
    }
    if let Some(v) = get_str(args, "mesh_tool") {
        cfg.mesh.name = v;
    }
    if let Some(v) = get_str(args, "mesh_exe") {
        cfg.mesh.exe = v;
    }
    if let Some(v) = get_str(args, "mesh_args") {
        cfg.mesh.args_template = v;
    }
    if let Some(v) = args.get("mesh_check_exe").and_then(Value::as_str) {
        cfg.mesh.check_exe = v.trim().into();
    }
    if let Some(v) = args.get("mesh_check_args").and_then(Value::as_str) {
        cfg.mesh.check_args_template = v.into();
    }
    if let Some(v) = get_str(args, "qflux_path") {
        cfg.qflux.root = v;
    }
    if let Some(v) = get_str(args, "qflux_ui_to_core") {
        cfg.qflux.ui_to_core = v;
    }
    if let Some(v) = get_str(args, "qflux_partition") {
        cfg.qflux.partition = v;
    }
    if let Some(v) = get_str(args, "qflux_qcore") {
        cfg.qflux.qcore = v;
    }
    if let Some(v) = get_str(args, "qflux_recombine") {
        cfg.qflux.recombine = v;
    }
    if let Some(v) = args.get("qflux_mpi").and_then(Value::as_str) {
        cfg.qflux.mpi = v.trim().into();
    }
    if let Some(v) = get_str(args, "qflux_env_script") {
        cfg.qflux.env_script = v;
    }
    if let Some(v) = args.get("qflux_check_exe").and_then(Value::as_str) {
        cfg.qflux.check_exe = v.trim().into();
    }
    if let Some(v) = args.get("qflux_check_args").and_then(Value::as_str) {
        cfg.qflux.check_args_template = v.into();
    }
    if let Some(v) = data_time {
        cfg.qflux.data_time = v;
    }
    if let Some(v) = residual_tolerance {
        cfg.qflux.residual_tolerance = v;
    }
    if let Some(n) = args.get("cores").and_then(|v| v.as_u64()) {
        cfg.qflux.cores = (n as u32).clamp(1, 4096);
    }
    if let Some(v) = get_str(args, "workspace") {
        cfg.workspace = v;
    }
    if let Some(v) = get_str(args, "case_dir") {
        ctx.wf.case_dir = v;
    }
    if let Some(v) = get_str(args, "llm_provider") {
        cfg.llm.provider = match v.to_ascii_lowercase().as_str() {
            "ollama" => crate::config::Provider::Ollama,
            _ => crate::config::Provider::OpenAi,
        };
    }
    if let Some(v) = get_str(args, "llm_base_url") {
        match cfg.llm.provider {
            crate::config::Provider::Ollama => cfg.llm.ollama_base_url = v,
            crate::config::Provider::OpenAi => {
                if cfg.llm.base_url != v {
                    cfg.llm.api_key.clear();
                }
                cfg.llm.base_url = v;
            }
        }
    }
    if let Some(v) = get_str(args, "llm_api_key") {
        cfg.llm.api_key = v;
    }
    if let Some(v) = get_str(args, "llm_model") {
        match cfg.llm.provider {
            crate::config::Provider::Ollama => cfg.llm.ollama_model = v,
            crate::config::Provider::OpenAi => cfg.llm.model = v,
        }
    }

    Ok(format!("配置已更新：\n{}", cfg.summary()))
}

fn tool_get_state(ctx: &mut ToolCtx) -> Result<String> {
    let case_root = case_root(ctx);
    let mut out = String::new();
    out.push_str("# 当前配置\n");
    out.push_str(&ctx.cfg.summary());
    out.push_str("\n\n# 工作流状态\n");
    out.push_str(&ctx.wf.status_text());
    out.push_str("\n\n# 最近步骤\n");
    out.push_str(&ctx.wf.steps_text());
    out.push_str("\n\n# 案例目录文件\n");
    if case_root.is_dir() {
        out.push_str(&format!("{}\n", case_root.display()));
        out.push_str(&list_dir_text(&case_root, 60));
    } else {
        out.push_str(&format!("目录不存在：{}\n", case_root.display()));
    }
    let tail = ctx.wf.tail(30);
    if !tail.trim().is_empty() {
        out.push_str("\n# 最近输出\n");
        out.push_str(&tail);
        out.push('\n');
    }
    Ok(cap(out, 6000))
}

fn tool_create_case(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let name = get_str(args, "name").ok_or_else(|| anyhow::anyhow!("缺少参数 name"))?;
    if name.contains('/') || name.contains('\\') || name.contains("..") {
        bail!("案例名不能包含路径分隔符：{name}");
    }
    let base = PathBuf::from(ctx.cfg.workspace.trim());
    if ctx.cfg.workspace.trim().is_empty() {
        bail!("未配置工作目录");
    }
    // 新案例目录自动加时间前缀（YYYYMMDD-HHMM_），同名已有案例则复用原目录
    let (dir, created) = crate::store::prepare_case(&base, &name);
    std::fs::create_dir_all(&dir)?;
    ensure_case_dirs(&dir)?;
    crate::store::ensure_agent_dir(&dir)?;
    ctx.wf.reset(dir.to_string_lossy().to_string());
    let _ = (ctx.emit)(ToolEv::Stage(Stage::Idle.label().to_string()));
    let head = if created {
        "案例已创建"
    } else {
        "复用已有案例目录（续做）"
    };
    Ok(format!(
        "{head}：{}\n交付目录已就绪：\n{}\n智能体记录目录：{}/（session.jsonl / case_state.json / summary.md）\n工作流已切换到该案例。",
        dir.display(),
        CASE_SUBDIRS
            .iter()
            .map(|s| format!("- {s}/"))
            .collect::<Vec<_>>()
            .join("\n"),
        crate::store::DIR_AGENT
    ))
}

fn tool_write_file(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let path = get_str(args, "path").ok_or_else(|| anyhow::anyhow!("缺少参数 path"))?;
    let content = args
        .get("content")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("缺少参数 content"))?;
    let full = resolve_path(ctx, &path)?;
    if let Some(parent) = full.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&full, content)?;
    Ok(format!(
        "已写入 {}（{} 字节）",
        full.display(),
        content.as_bytes().len()
    ))
}

fn tool_read_file(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let path = get_str(args, "path").ok_or_else(|| anyhow::anyhow!("缺少参数 path"))?;
    let max = args
        .get("max_bytes")
        .and_then(|v| v.as_u64())
        .unwrap_or(50_000)
        .min(500_000) as usize;
    let full = resolve_path(ctx, &path)?;
    let bytes = std::fs::read(&full)?;
    let slice = &bytes[..bytes.len().min(max)];
    let text = String::from_utf8_lossy(slice).to_string();
    let suffix = if bytes.len() > max {
        "\n…（已截断）"
    } else {
        ""
    };
    Ok(format!("文件：{}\n{}\n{}", full.display(), text, suffix))
}

fn tool_list_files(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let root = case_root(ctx);
    let dir = match get_str(args, "path") {
        Some(p) => resolve_path(ctx, &p)?,
        None => root,
    };
    if !dir.is_dir() {
        bail!("目录不存在：{}", dir.display());
    }
    Ok(format!("{}\n{}", dir.display(), list_dir_text(&dir, 100)))
}

/// 查找非空的几何产物（0 字节文件视为无效）
///
/// 几何环节的完成判据：`01_geometry/` 中至少存在一个可被网格器读取的实体文件。
/// 脚本退出码为 0 但没有产物，说明只做了内存中的建模或未导出，不能算完成。
#[cfg(test)]
fn geometry_artifact(dir: &Path) -> Option<(String, u64)> {
    const EXTS: &[&str] = &["step", "stp", "brep", "iges", "igs", "stl", "x_t", "x_b"];
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(String, u64)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if !EXTS.iter().any(|e| e.eq_ignore_ascii_case(&ext)) {
            continue;
        }
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
        if size == 0 {
            continue;
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        match &best {
            Some((current, _)) if current <= &name => {}
            _ => best = Some((name, size)),
        }
    }
    best
}

fn tool_run_geometry(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let root = case_root(ctx);
    let script = match get_str(args, "script") {
        Some(p) => resolve_path(ctx, &p)?,
        None => find_first_in_dirs(
            &root,
            &[DIR_GEOMETRY],
            &["py", "fcmacro", "bas", "swp", "scr"],
        )
        .ok_or_else(|| {
            anyhow::anyhow!(
                "案例目录中没有可运行的几何脚本，请先用 write_file 写入 {DIR_GEOMETRY}/"
            )
        })?,
    };
    if !script.is_file() {
        bail!("脚本不存在：{}", script.display());
    }
    let spec = crate::preview::geometry(ctx.cfg, &root, &script)?;
    let before = crate::validation::snapshot(
        &[root.clone(), root.join(DIR_GEOMETRY)],
        &["step", "stp", "iges", "igs", "brep", "stl", "x_t", "x_b"],
    );
    ctx.wf.geometry_done = false;
    ctx.wf.mesh_done = false;
    ctx.wf.solve_done = false;
    ctx.wf.post_done = false;
    let mut rep = run_and_report(
        ctx,
        &spec,
        "几何建模",
        Stage::Geometry,
        ctx.cfg.command_timeout_mins,
    )?;
    if rep.ok {
        // 几何工具可能把 STEP 导出到案例根目录，统一归集到 01_geometry
        let moved = collect_into(
            &root,
            &root.join(DIR_GEOMETRY),
            &["step", "stp", "iges", "igs", "brep", "stl", "x_t", "x_b"],
        );
        if !moved.is_empty() {
            rep.content.push_str(&format!(
                "\n已归集几何产物到 {DIR_GEOMETRY}/：{}",
                moved.join("、")
            ));
        }
        let after = crate::validation::snapshot(
            &[root.join(DIR_GEOMETRY)],
            &["step", "stp", "iges", "igs", "brep", "stl", "x_t", "x_b"],
        );
        let changed = after
            .keys()
            .filter(|path| crate::validation::changed(path, &before).unwrap_or(false))
            .cloned()
            .collect::<Vec<_>>();
        if changed.is_empty() {
            return artifact_failure(
                ctx,
                &rep,
                "本次未生成/更新有效的几何文件；已有旧产物不能证明本次建模成功。",
            );
        }
        for path in changed {
            match check_artifact(ctx, &root, &path, "geometry", 3) {
                Ok(report) => rep.content.push_str(&format!(
                    "\n几何独立回读：{}；面数={}，实体数={}，闭合={}；尺寸={}",
                    path.display(),
                    report["faces"],
                    report["solids"],
                    report["closed"],
                    report["bbox"]
                )),
                Err(error) => {
                    return artifact_failure(ctx, &rep, &format!("几何文件有效性未通过：{error:#}"))
                }
            }
        }
        ctx.wf.geometry_done = true;
    }
    rep.into_result()
}

fn tool_run_mesh(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let root = case_root(ctx);
    let input = match get_str(args, "input") {
        Some(p) => resolve_path(ctx, &p)?,
        None => find_first_in_dirs(
            &root,
            &[DIR_GEOMETRY, DIR_MESH],
            &["geo", "step", "stp", "brep", "iges", "igs", "msh"],
        )
        .ok_or_else(|| {
            anyhow::anyhow!(
                "未找到网格输入文件（{DIR_GEOMETRY}/ 下无 .step/.iges，且无 .geo），请先完成几何或指定 input"
            )
        })?,
    };
    if !input.is_file() {
        bail!("网格输入文件不存在：{}", input.display());
    }
    let output = match get_str(args, "output") {
        Some(p) => resolve_path(ctx, &p)?,
        None => root.join(DIR_MESH).join("mesh.msh"),
    };
    if let Some(parent) = output.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let dimension = args["dimension"].as_u64().unwrap_or(3) as u8;
    let mut before = crate::validation::Snapshot::new();
    if let Ok(stamp) = crate::validation::stamp(&output) {
        before.insert(output.clone(), stamp);
    }
    let mut spec = crate::preview::mesh(ctx.cfg, &root, &input, &output, dimension)?;
    // 默认 Gmsh 模板与请求维度保持一致，自定义模板仍由用户显式控制。
    if dimension == 2
        && (ctx.cfg.mesh.args_template.is_empty()
            || ctx.cfg.mesh.args_template == crate::config::DEFAULT_MESH_ARGS)
    {
        for argument in &mut spec.args {
            if argument == "-3" {
                *argument = "-2".into();
            }
        }
    }
    ctx.wf.mesh_done = false;
    ctx.wf.solve_done = false;
    ctx.wf.post_done = false;
    let mut rep = run_and_report(
        ctx,
        &spec,
        "网格划分",
        Stage::Mesh,
        ctx.cfg.command_timeout_mins,
    )?;
    if rep.ok {
        if !crate::validation::changed(&output, &before).unwrap_or(false) {
            return artifact_failure(
                ctx,
                &rep,
                "本次没有生成/更新非空网格文件，不能使用旧网格标记完成。",
            );
        }
        match check_artifact(ctx, &root, &output, "mesh", dimension) {
            Ok(report) => rep.content.push_str(&format!(
                "\n网格独立回读：{} 维，节点={}，单元={}，最小 SICN={}，尺寸={}，命名={}",
                report["dimension"],
                report["nodes"],
                report["cells"],
                report["min_sicn"],
                report["bbox"],
                report["physical_groups"]
            )),
            Err(error) => {
                return artifact_failure(ctx, &rep, &format!("网格产物校验未通过：{error:#}"))
            }
        }
        ctx.wf.mesh_done = true;
        if ctx.wf.stage == Stage::Failed {
            ctx.wf.stage = Stage::Mesh;
        }
        rep.content.push_str(&format!(
            "\n网格输出：{}",
            output
                .strip_prefix(&root)
                .map(|p| p.display().to_string())
                .unwrap_or_else(|_| output.display().to_string())
        ));
    }
    rep.into_result()
}

/// 将外部读取器的日志汇入原步骤，失败时保持所有界面/工具状态一致。
fn check_artifact(
    ctx: &mut ToolCtx,
    root: &Path,
    path: &Path,
    kind: &str,
    dimension: u8,
) -> Result<Value> {
    let cfg = &*ctx.cfg;
    let wf = &mut *ctx.wf;
    let emit = &mut *ctx.emit;
    crate::validation::run(cfg, root, path, kind, dimension, ctx.cancel, |event| {
        if let ToolEv::Log(line) = &event {
            wf.push_log(line);
        }
        emit(event);
    })
}

fn artifact_failure(ctx: &mut ToolCtx, rep: &RunReport, reason: &str) -> Result<String> {
    ctx.wf.stage = Stage::Failed;
    if let Some(step) = ctx.wf.steps.last_mut() {
        step.status = StepStatus::Err;
        step.note.push_str(&format!("；{reason}"));
    }
    (ctx.emit)(ToolEv::Stage(Stage::Failed.label().into()));
    bail!("{}\n产物核验失败：{}", rep.content, reason)
}

fn tool_qflux_run(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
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
        ctx.wf.solve_done = false;
        ctx.wf.post_done = false;
        crate::run_store::prepare(&project, qfx)?
    } else {
        crate::run_store::active(&project)?
    };
    let qfx = if stage == QStage::Preprocess {
        Some(cwd.join("input.qfx"))
    } else {
        qfx
    };
    if adapters::qflux_is_serial(ctx.cfg) {
        match stage {
            QStage::Partition => {
                let memory =
                    adapters::resolve_core_memory(&cwd.join(adapters::CORE_SUBDIR).join("case"))?;
                let idx = ctx.wf.begin_step(Stage::Partition, "QFLUX 分区");
                ctx.wf.stage = Stage::Partition;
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
                let idx = ctx.wf.begin_step(Stage::Solve, "QFLUX 结果核验（串行）");
                let mut check = verify_solve(&cwd, ctx.cfg.qflux.residual_tolerance);
                validate_final_field(ctx, &cwd, &mut check);
                ctx.wf.solve_done = check.ok;
                ctx.wf.post_done = false;
                ctx.wf.stage = if check.ok {
                    Stage::Solve
                } else {
                    Stage::Failed
                };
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
    let (title, ui_stage) = match stage {
        QStage::Preprocess => ("前处理（uiToCore）", Stage::Preprocess),
        QStage::Partition => ("网格分区", Stage::Partition),
        QStage::Solve => ("QFLUX 求解", Stage::Solve),
        QStage::Recombine => ("结果合并", Stage::Solve),
    };
    // 求解默认不限时（长时运算），其余阶段沿用通用命令超时
    let timeout_mins = if stage == QStage::Solve {
        ctx.cfg.qflux.solve_timeout_mins
    } else {
        ctx.cfg.command_timeout_mins
    };
    let outputs_before = crate::validation::snapshot(
        &[cwd.join(adapters::CORE_SUBDIR).join("data"), cwd.clone()],
        &["dat"],
    );
    if stage == QStage::Solve {
        ctx.wf.solve_done = false;
        ctx.wf.post_done = false;
    }
    let mut rep = run_and_report(ctx, &spec, title, ui_stage, timeout_mins)?;
    let mut verified = true;
    if rep.ok {
        match stage {
            QStage::Preprocess => {
                let memory =
                    adapters::resolve_core_memory(&cwd.join(adapters::CORE_SUBDIR).join("case"))?;
                crate::run_store::ready(&project, &cwd, &memory)?;
                ctx.wf.stage = Stage::Preprocess;
            }
            QStage::Partition => {
                ctx.wf.stage = Stage::Partition;
            }
            QStage::Solve => {
                // 退出码只说明进程结束；必须用残差与数据产物核验后才算完成
                let mut check = verify_solve(&cwd, ctx.cfg.qflux.residual_tolerance);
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
                validate_final_field(ctx, &cwd, &mut check);
                rep.content
                    .push_str(&format!("\n求解核验：{}", check.detail));
                verified = apply_solve_check(&mut ctx.wf, &check);
            }
            QStage::Recombine => {
                // 防止未收敛案例在单独执行 recombine 后绕过 solve 阶段的归档门禁。
                let mut check = verify_solve(&cwd, ctx.cfg.qflux.residual_tolerance);
                validate_final_field(ctx, &cwd, &mut check);
                rep.content
                    .push_str(&format!("\n合并后求解核验：{}", check.detail));
                verified = check.ok;
                if check.ok {
                    ctx.wf.solve_done = true;
                    // 合并仍属求解环节；云图、统计与报告产出后再完成后处理。
                    ctx.wf.post_done = false;
                    ctx.wf.stage = Stage::Solve;
                } else {
                    ctx.wf.solve_done = false;
                    ctx.wf.post_done = false;
                    ctx.wf.stage = Stage::Failed;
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
        ctx.wf.solve_done = false;
        ctx.wf.stage = Stage::Failed;
        let _ = (ctx.emit)(ToolEv::Stage(ctx.wf.stage.label().to_string()));
    }
    rep.ok &= verified;
    rep.into_result()
}

fn tool_run_command(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let program = get_str(args, "program").ok_or_else(|| anyhow::anyhow!("缺少参数 program"))?;
    if is_dangerous(&program, args) {
        bail!("命令被安全策略拦截：{program}");
    }
    // 白名单：默认只放行配置中的几何/网格/QFLUX/MCP 程序与常见解释器
    if !is_allowed_program(&program, ctx.cfg) {
        bail!(
            "程序 `{program}` 不在允许清单内。可在设置页或配置文件的 extra_programs 中添加后再试；\
             列目录请改用 list_files，读取文件请改用 read_file。"
        );
    }
    // 旧字符串形式已由入口标准化；这里再次严格解析，不能静默丢弃错误类型。
    let parts: Vec<String> = args
        .get("args")
        .map(|value| serde_json::from_value(value.clone()))
        .transpose()
        .context("args 必须是字符串数组")?
        .unwrap_or_default();
    let cwd = match get_str(args, "cwd") {
        Some(p) => Some(resolve_path(ctx, &p)?),
        None => {
            let r = exec_root(ctx);
            if r.is_dir() {
                Some(r)
            } else {
                None
            }
        }
    };
    let spec = CmdSpec {
        program,
        args: parts,
        cwd,
        env: Vec::new(),
        windows_raw_args: None,
    };
    // 通用命令（如直接跑 python 脚本）也要推进进度条：按程序/参数特征推断环节
    if let Some(st) = infer_stage(&spec.program, &spec.args) {
        if stage_rank(ctx.wf.stage) < stage_rank(st) {
            ctx.wf.stage = st;
        }
    }
    let cur_stage = ctx.wf.stage;
    let rep = run_and_report(
        ctx,
        &spec,
        "执行命令",
        cur_stage,
        ctx.cfg.command_timeout_mins,
    )?;
    rep.into_result()
}

/// 按命令特征推断所处环节（用于 run_command，避免进度条长期停在「待开始」）
fn infer_stage(program: &str, args: &[String]) -> Option<Stage> {
    let joined = format!("{} {}", program, args.join(" ")).to_lowercase();
    let stage = if joined.contains("gmsh") {
        Stage::Mesh
    } else if joined.contains("freecad") || joined.contains(".fcmacro") {
        Stage::Geometry
    } else if joined.contains("qsolver") || joined.contains("qcore") {
        Stage::Solve
    } else if joined.contains("uitocore") {
        Stage::Preprocess
    } else if joined.contains("partition") {
        Stage::Partition
    } else if joined.contains("recombine") {
        Stage::Solve
    } else if joined.contains("mesh.py") || joined.contains("mesh.geo") {
        Stage::Mesh
    } else if joined.contains("solve.py") || joined.contains("qsolver") {
        Stage::Solve
    } else if joined.contains("geometry.py") || joined.contains("geo.py") {
        Stage::Geometry
    } else {
        return None;
    };
    Some(stage)
}

/// 环节序号（用于「只前进不后退」的推进判断）
///
/// 前处理、分区、求解同属第 3 环节「求解计算」，共用序号 3；
/// 后处理为第 4 环节。这样 qfx 转换→分区→求解不会造成阶段跳变。
fn stage_rank(s: Stage) -> u8 {
    match s {
        Stage::Idle => 0,
        Stage::Geometry => 1,
        Stage::Mesh => 2,
        Stage::Preprocess | Stage::Partition | Stage::Solve => 3,
        Stage::Post => 4,
        Stage::Done => 5,
        Stage::Failed => 0,
    }
}

fn tool_stop(ctx: &mut ToolCtx) -> Result<String> {
    ctx.cancel.store(true, Ordering::SeqCst);
    Ok("已发送停止信号，当前外部进程将被结束。".into())
}

fn tool_get_output(args: &Value, ctx: &mut ToolCtx) -> Result<String> {
    let n = args
        .get("lines")
        .and_then(|v| v.as_u64())
        .unwrap_or(60)
        .clamp(1, 300) as usize;
    let tail = ctx.wf.tail(n);
    if tail.trim().is_empty() {
        Ok("（暂无输出）".into())
    } else {
        Ok(cap(tail, 8000))
    }
}

// ---------------------------------------------------------------------------
// 命令执行与日志
// ---------------------------------------------------------------------------
fn run_and_report(
    ctx: &mut ToolCtx,
    spec: &CmdSpec,
    title: &str,
    stage: Stage,
    timeout_mins: u64,
) -> Result<RunReport> {
    let idx = ctx.wf.begin_step(stage, title.to_string());
    let _ = (ctx.emit)(ToolEv::Stage(stage.label().to_string()));
    ctx.cancel.store(false, Ordering::SeqCst);

    ctx.wf.push_log(&format!("$ {}", spec.display()));
    let log_path = match log_file_path(ctx) {
        Some(p) => p,
        None => PathBuf::new(),
    };
    let mut log_file = if log_path.as_os_str().is_empty() {
        None
    } else {
        // 日志超过 20 MB 轮转一次，避免单案例无限增长
        const LOG_ROTATE_BYTES: u64 = 20 * 1024 * 1024;
        if let Ok(meta) = std::fs::metadata(&log_path) {
            if meta.len() > LOG_ROTATE_BYTES {
                let bak = log_path.with_extension("1.log");
                let _ = std::fs::remove_file(&bak);
                let _ = std::fs::rename(&log_path, &bak);
            }
        }
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .ok()
    };
    if let Some(f) = &mut log_file {
        let _ = writeln!(f, "\n===== {} | {} =====", title, spec.display());
    }

    let cancel = Arc::clone(ctx.cancel);
    let wf = &mut *ctx.wf;
    let emit = &mut *ctx.emit;
    let outcome = crate::process::run(
        spec,
        &cancel,
        crate::process::Limits::with_timeout(timeout_mins),
        |is_err, line| {
            wf.push_log(line);
            emit(ToolEv::Log(line.to_string()));
            if let Some(f) = &mut log_file {
                let prefix = if is_err { "!" } else { "" };
                let _ = writeln!(f, "{prefix}{line}");
            }
        },
    );
    let outcome = match outcome {
        Ok(outcome) => outcome,
        Err(error) => {
            let message = format!("启动/执行失败：{error:#}");
            wf.end_step(idx, false, message.clone());
            wf.stage = Stage::Failed;
            emit(ToolEv::Stage(Stage::Failed.label().into()));
            return Err(error.context(message));
        }
    };

    let ok = outcome.success;
    let code_text = if outcome.timed_out {
        format!("超时（{timeout_mins} 分钟）已结束进程树")
    } else if outcome.cancelled {
        "已取消".to_string()
    } else {
        match outcome.code {
            Some(c) => format!("退出码 {c}"),
            None => "无退出码".to_string(),
        }
    };
    if outcome.timed_out {
        if let Some(step) = ctx.wf.steps.get_mut(idx) {
            step.status = StepStatus::Err;
            step.note
                .push_str(&format!("；超时（{timeout_mins} 分钟）"));
        }
    }

    // 汇总输出末尾，供模型判读
    let tail_start = outcome.tail.len().saturating_sub(40);
    let tail = outcome.tail[tail_start..].join("\n");
    let mut content = format!(
        "命令：{}\n结果：{}\n输出行数：{}\n--- 输出末尾 ---\n{}",
        spec.display(),
        code_text,
        outcome.total_lines,
        if tail.trim().is_empty() {
            "（无输出）".to_string()
        } else {
            tail
        }
    );
    if !ok && !outcome.cancelled {
        content.push_str("\n提示：请检查路径、许可证/环境脚本，或改用配置项修正后重试。");
    }
    content = cap(content, 5000);

    let note = format!(
        "{}，{}",
        code_text,
        format!("共 {} 行", outcome.total_lines)
    );
    ctx.wf.end_step(idx, ok, note);
    if !ok {
        ctx.wf.stage = Stage::Failed;
        (ctx.emit)(ToolEv::Stage(Stage::Failed.label().into()));
    }
    Ok(RunReport { ok, content })
}

// ---------------------------------------------------------------------------
// 求解产物核验
// ---------------------------------------------------------------------------
struct SolveCheck {
    ok: bool,
    detail: String,
}

/// 把残差核验结果映射到工作流；失败时纠正进程退出码曾标记的成功步骤。
fn apply_solve_check(wf: &mut Workflow, check: &SolveCheck) -> bool {
    wf.solve_done = check.ok;
    if !check.ok {
        wf.post_done = false;
    }
    wf.stage = if check.ok {
        Stage::Solve
    } else {
        Stage::Failed
    };
    if !check.ok {
        if let Some(step) = wf.steps.last_mut() {
            step.status = StepStatus::Err;
            step.note.push_str(&format!("；{}", check.detail));
        }
    }
    check.ok
}

#[derive(Debug)]
struct ResidualSeries {
    file: String,
    iter: Option<u64>,
    values: Vec<(String, f64)>,
}

/// 读取一个 QFLUX `*-Residual.dat` 文件的末行；不完整或非法残差保留为 NaN，
/// 让验收明确失败，而不是因为解析失败被静默丢弃。
fn read_residual_file(path: &Path) -> ResidualSeries {
    let file = path
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| path.display().to_string());
    let empty_file = file.clone();
    let empty = move || ResidualSeries {
        file: empty_file.clone(),
        iter: None,
        values: Vec::new(),
    };
    let Ok(text) = std::fs::read_to_string(path) else {
        return empty();
    };
    let mut columns: Vec<(usize, String)> = Vec::new();
    let mut last: Option<(u64, Vec<(String, f64)>)> = None;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(header) = line.strip_prefix('#') {
            columns = header
                .split_whitespace()
                .enumerate()
                .filter(|(_, name)| {
                    !matches!(
                        name.to_ascii_lowercase().as_str(),
                        "iter" | "iteration" | "walltime" | "lefttime"
                    )
                })
                .map(|(index, name)| (index, name.to_string()))
                .collect();
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        let Some(iter) = fields.first().and_then(|value| value.parse::<u64>().ok()) else {
            continue;
        };
        let residual_columns = if columns.is_empty() {
            fields
                .iter()
                .enumerate()
                .skip(1)
                .map(|(index, _)| (index, format!("res{index}")))
                .collect::<Vec<_>>()
        } else {
            columns.clone()
        };
        let row = residual_columns
            .iter()
            .map(|(index, name)| {
                let value = fields
                    .get(*index)
                    .and_then(|value| value.parse::<f64>().ok())
                    .unwrap_or(f64::NAN);
                (name.clone(), value)
            })
            .collect::<Vec<_>>();
        if !row.is_empty() {
            last = Some((iter, row));
        }
    }
    match last {
        Some((iter, values)) => ResidualSeries {
            file,
            iter: Some(iter),
            values,
        },
        None => empty(),
    }
}

/// 读取目录中所有区域的 `*-Residual.dat`，并按文件名排序以保证报告稳定。
fn read_residuals(dir: &Path) -> Vec<ResidualSeries> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path.file_name().is_some_and(|name| {
                    name.to_string_lossy()
                        .to_ascii_lowercase()
                        .ends_with("-residual.dat")
                })
        })
        .collect::<Vec<_>>();
    paths.sort_by_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    });
    paths.iter().map(|path| read_residual_file(path)).collect()
}

/// 求解完成核验：残差文件、数值有效性、收敛阈值与数据产物
///
/// 退出码 0 只代表进程正常结束，不能等同于「求解完成」。
fn verify_solve(dir: &Path, tolerance: f64) -> SolveCheck {
    if !tolerance.is_finite() || tolerance <= 0.0 {
        return SolveCheck {
            ok: false,
            detail: format!("残差阈值无效：{tolerance}；必须是大于 0 的有限数值。"),
        };
    }
    // 当前安装版把残差与数据写入 core/data；旧案例仍兼容工程根目录。
    let dirs = [result_data_dir(dir)];
    let records = dirs
        .iter()
        .map(|candidate| read_residuals(candidate))
        .find(|records| !records.is_empty())
        .unwrap_or_default();
    if records.is_empty() {
        let has_data = dirs.iter().any(|d| {
            std::fs::read_dir(d)
                .map(|entries| {
                    entries.flatten().any(|e| {
                        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                        name.ends_with(".dat") && !name.ends_with("-residual.dat")
                    })
                })
                .unwrap_or(false)
        });
        return SolveCheck {
            ok: false,
            detail: format!(
                "退出码为 0，但未在案例目录或 core/data 找到残差文件 *-Residual.dat{}；\
                 无法确认收敛，本次不记为求解完成。",
                if has_data {
                    "（存在数据文件，但缺少残差记录）"
                } else {
                    ""
                }
            ),
        };
    };
    if records.iter().any(|record| record.values.is_empty()) {
        let files = records
            .iter()
            .filter(|record| record.values.is_empty())
            .map(|record| record.file.as_str())
            .collect::<Vec<_>>()
            .join("、");
        return SolveCheck {
            ok: false,
            detail: format!(
                "残差文件 {files} 只有表头、无法读取或没有可解析的迭代记录，本次不记为求解完成。"
            ),
        };
    }
    let bad = records
        .iter()
        .flat_map(|record| record.values.iter())
        .any(|(_, value)| !value.is_finite() || *value < 0.0);
    let max = records
        .iter()
        .flat_map(|record| record.values.iter())
        .filter(|(_, value)| value.is_finite())
        .map(|(_, value)| *value)
        .fold(0.0_f64, f64::max);
    let summary = records
        .iter()
        .flat_map(|record| {
            record.values.iter().map(move |(name, value)| {
                format!(
                    "{}@{} {}={:.2e}",
                    record.file,
                    record.iter.unwrap_or(0),
                    name,
                    value
                )
            })
        })
        .collect::<Vec<_>>()
        .join(" ");
    if bad {
        return SolveCheck {
            ok: false,
            detail: format!("残差出现 NaN/Inf、负值或非法数值：{summary}，本次不记为求解完成。"),
        };
    }
    let mut ok = max <= tolerance;
    let mut field_detail = String::new();
    if ok {
        match final_field(dir) {
            Ok((iteration, path))
                if records.iter().all(|record| record.iter == Some(iteration)) =>
            {
                field_detail = format!("；非初始化末场：{}（迭代 {}）", path.display(), iteration);
            }
            Ok((iteration, _)) => {
                ok = false;
                field_detail = format!("；残差与末场迭代 {iteration} 不一致，不能确认本轮结果");
            }
            Err(error) => {
                ok = false;
                field_detail = format!("；末场核验失败：{error:#}");
            }
        }
    }
    SolveCheck {
        ok,
        detail: format!(
            "检查 {} 个残差文件；最大残差 {max:.2e}（阈值 {tolerance:.1e}）：{summary}{field_detail} → {}",
            records.len(),
            if ok {
                "残差及末场文件检查通过（守恒与物理精度另行验收）"
            } else {
                "未达到收敛阈值"
            }
        ),
    }
}

fn result_data_dir(dir: &Path) -> PathBuf {
    let data = dir.join(adapters::CORE_SUBDIR).join("data");
    if data.is_dir() {
        data
    } else {
        dir.to_path_buf()
    }
}

/// 只有残差、末场迭代和官方独立回读均通过，才允许归档与完成标记。
fn validate_final_field(ctx: &mut ToolCtx, dir: &Path, check: &mut SolveCheck) {
    if !check.ok {
        return;
    }
    let result = final_field(dir).and_then(|(_, path)| check_artifact(ctx, dir, &path, "field", 3));
    match result {
        Ok(report) => {
            check.detail.push_str(&format!(
                "；官方 API 场回读通过：{} 个网格区",
                report["zones"].as_array().map_or(0, Vec::len)
            ));
            let limits = &report["native_residual_limits"];
            for series in read_residuals(&result_data_dir(dir)) {
                let region = series.file.strip_suffix("-Residual.dat").unwrap_or("");
                for (name, value) in series.values {
                    if let Some(limit) = limits
                        .get(region)
                        .and_then(|r| r.get(&name))
                        .and_then(Value::as_f64)
                    {
                        if value > limit {
                            check.ok = false;
                            check.detail.push_str(&format!(
                                "；工程实际门槛未满足：{region}/{name}={value:.3e} > {limit:.3e}"
                            ));
                        }
                    }
                }
            }
            check
                .detail
                .push_str(&format!("；工程实际逐方程门槛：{limits}"));
        }
        Err(error) => {
            check.ok = false;
            check
                .detail
                .push_str(&format!("；末场独立回读未通过：{error:#}"));
        }
    }
}

/// 仅接受同一数据目录下唯一的最新非初始化 DAT；禁止用残差表或初始场代替结果。
fn final_field(dir: &Path) -> Result<(u64, PathBuf)> {
    let data = result_data_dir(dir);
    let mut fields = std::fs::read_dir(&data)?
        .flatten()
        .map(|entry| entry.path())
        .filter_map(|path| {
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dat"))
            {
                return None;
            }
            let iteration = path
                .file_stem()?
                .to_str()?
                .rsplit('-')
                .next()?
                .parse::<u64>()
                .ok()?;
            if iteration == 0 || path.metadata().ok()?.len() == 0 {
                return None;
            }
            Some((iteration, path))
        })
        .collect::<Vec<_>>();
    fields.sort_by_key(|field| field.0);
    let field = fields
        .pop()
        .context("缺少非初始化、非空的最终流场 <case>-<迭代>.dat")?;
    if fields.last().is_some_and(|other| other.0 == field.0) {
        bail!("存在同迭代的多个流场，来源不明确，请在隔离运行目录中重算");
    }
    Ok(field)
}

fn log_file_path(ctx: &ToolCtx) -> Option<PathBuf> {
    let root = case_root(ctx);
    if root.as_os_str().is_empty() {
        return None;
    }
    let dir = root.join("logs");
    std::fs::create_dir_all(&dir).ok()?;
    let name = format!("agent-{}.log", chrono::Local::now().format("%Y%m%d-%H%M%S"));
    Some(dir.join(name))
}

// ---------------------------------------------------------------------------
// 路径与文本工具
// ---------------------------------------------------------------------------
fn case_root(ctx: &ToolCtx) -> PathBuf {
    if !ctx.wf.case_dir.trim().is_empty() {
        PathBuf::from(ctx.wf.case_dir.trim())
    } else if !ctx.cfg.workspace.trim().is_empty() {
        PathBuf::from(ctx.cfg.workspace.trim())
    } else {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }
}

/// run_command 未指定 cwd 时的默认执行目录
///
/// 界面工具栏可切换「全局 / 工作目录」：全局固定用案例根目录，
/// 工作目录则跟随当前案例（未创建案例时与全局一致）。
fn exec_root(ctx: &ToolCtx) -> PathBuf {
    match ctx.cfg.exec_scope {
        ExecScope::Global if !ctx.cfg.workspace.trim().is_empty() => {
            PathBuf::from(ctx.cfg.workspace.trim())
        }
        _ => case_root(ctx),
    }
}

/// 按子目录优先级查找指定后缀的文件（先查子目录，再查案例根目录）
fn find_first_in_dirs(root: &Path, dirs: &[&str], exts: &[&str]) -> Option<PathBuf> {
    for d in dirs {
        if let Some(p) = adapters::find_first(&root.join(d), exts) {
            return Some(p);
        }
    }
    adapters::find_first(root, exts)
}

/// 解析并校验路径，只允许工作目录/案例目录/软件安装目录内。
/// 校验前先解析真实路径，覆盖符号链接与 Windows junction 造成的越界。
fn resolve_path(ctx: &ToolCtx, p: &str) -> Result<PathBuf> {
    let raw = PathBuf::from(p);
    let base = case_root(ctx);
    let joined = if raw.is_absolute() {
        raw
    } else {
        base.join(raw)
    };
    let norm = real_path(&joined);
    let mut allowed: Vec<PathBuf> = Vec::new();
    if !ctx.cfg.workspace.trim().is_empty() {
        allowed.push(real_path(Path::new(ctx.cfg.workspace.trim())));
    }
    if !ctx.wf.case_dir.trim().is_empty() {
        allowed.push(real_path(Path::new(ctx.wf.case_dir.trim())));
    }
    // 软件安装目录：允许读取 QFLUX、几何/网格工具与技能目录
    allowed.extend(installed_dirs(ctx.cfg));
    if allowed.is_empty() || allowed.iter().any(|r| norm.starts_with(r)) {
        Ok(norm)
    } else {
        bail!(
            "路径超出允许范围（仅限案例目录与软件安装目录）：{}",
            norm.display()
        )
    }
}

/// 解析真实路径：存在的路径直接规范化（解开符号链接/junction），
/// 不存在的路径则规范化最近的已存在父目录后再拼接剩余部分。
fn real_path(p: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(p) {
        return strip_verbatim(real);
    }
    let mut cur = p.to_path_buf();
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    loop {
        let Some(parent) = cur.parent() else {
            return normalize(p);
        };
        if let Some(name) = cur.file_name() {
            rest.push(name.to_os_string());
        }
        if let Ok(real) = std::fs::canonicalize(parent) {
            let mut out = strip_verbatim(real);
            for n in rest.iter().rev() {
                out.push(n);
            }
            return normalize(&out);
        }
        if parent.as_os_str().is_empty() {
            return normalize(p);
        }
        cur = parent.to_path_buf();
    }
}

/// Windows canonicalize 会返回 `\\?\C:\...` 形式的 UNC 前缀，比较前需要去掉
fn strip_verbatim(p: PathBuf) -> PathBuf {
    let s = p.to_string_lossy();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        p
    }
}

/// 软件安装目录清单（QFLUX 根目录、几何/网格程序所在目录、技能目录）
fn installed_dirs(cfg: &Config) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push_dir = |p: &str| {
        let t = p.trim();
        if t.is_empty() {
            return;
        }
        let pb = PathBuf::from(t);
        // 只填了程序名（走 PATH 查找）时没有安装目录可放行
        if !pb.is_absolute() {
            return;
        }
        let dir = if pb.is_dir() {
            pb
        } else {
            match pb.parent() {
                Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
                _ => return,
            }
        };
        out.push(real_path(&dir));
    };
    push_dir(&cfg.qflux.root);
    push_dir(&cfg.geometry.exe);
    push_dir(&cfg.mesh.exe);
    push_dir(&crate::skill::skills_root().to_string_lossy());
    out
}

/// 词法归一化：处理 . 与 ..，不要求路径已存在
fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn list_dir_text(dir: &Path, limit: usize) -> String {
    let mut entries: Vec<(String, bool, u64)> = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            let is_dir = p.is_dir();
            let size = e.metadata().map(|m| m.len()).unwrap_or(0);
            entries.push((e.file_name().to_string_lossy().to_string(), is_dir, size));
        }
    }
    entries.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut lines = Vec::new();
    for (name, is_dir, size) in entries.into_iter().take(limit) {
        if is_dir {
            lines.push(format!("[DIR]  {name}/"));
        } else {
            lines.push(format!("{:<10} {name}", human_size(size)));
        }
    }
    if lines.is_empty() {
        "（空目录）".to_string()
    } else {
        lines.join("\n")
    }
}

fn human_size(n: u64) -> String {
    if n >= 1 << 30 {
        format!("{:.1}G", n as f64 / (1u64 << 30) as f64)
    } else if n >= 1 << 20 {
        format!("{:.1}M", n as f64 / (1u64 << 20) as f64)
    } else if n >= 1 << 10 {
        format!("{:.1}K", n as f64 / (1u64 << 10) as f64)
    } else {
        format!("{n}B")
    }
}

fn get_str(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 危险命令黑名单（防误触破坏系统）
fn is_dangerous(program: &str, args: &Value) -> bool {
    let p = program.to_ascii_lowercase();
    let bad_programs = ["format", "diskpart", "shutdown", "reboot", "mkfs"];
    if bad_programs.contains(&p.as_str()) {
        return true;
    }
    let text = args.to_string().to_ascii_lowercase();
    let bad_patterns = [
        "format c:",
        "del /s",
        "rd /s",
        "rm -rf /",
        "rm -rf c:",
        "shutdown /",
        "mkfs.",
    ];
    bad_patterns.iter().any(|b| text.contains(b))
}

/// 取程序名的最后一段并去掉 .exe，用于白名单比较
fn program_basename(p: &str) -> String {
    let name = p.rsplit(['/', '\\']).next().unwrap_or(p);
    let name = name.trim().trim_matches('"').to_ascii_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

/// run_command 程序白名单。
/// 规则：显式拒绝 shell/系统工具；放行配置声明的几何、网格、QFLUX、MCP 程序与常用解释器；
/// 绝对路径还要求落在受信任的安装目录内，避免同名可执行文件被冒用。
fn is_allowed_program(program: &str, cfg: &Config) -> bool {
    let raw = program.trim().trim_matches('"');
    if raw.is_empty() {
        return false;
    }
    let base = program_basename(raw);

    // 一律拒绝：命令解释器与系统级工具（容易绕过其他防护）
    const DENY: &[&str] = &[
        "cmd",
        "powershell",
        "pwsh",
        "wscript",
        "cscript",
        "bash",
        "sh",
        "zsh",
        "reg",
        "regedit",
        "schtasks",
        "sc",
        "net",
        "netsh",
        "attrib",
        "icacls",
        "format",
        "diskpart",
        "shutdown",
        "taskkill",
        "del",
        "erase",
        "rd",
        "rmdir",
        "curl",
        "wget",
        "bitsadmin",
        "certutil",
    ];
    if DENY.contains(&base.as_str()) {
        return false;
    }

    // 内置允许的通用解释器（脚本自检、网格与并行启动）
    const BASE_ALLOW: &[&str] = &["python", "python3", "py", "gmsh", "freecadcmd", "mpiexec"];
    let builtin_ok = BASE_ALLOW.contains(&base.as_str());

    // 配置声明的程序
    let mut declared: Vec<String> = vec![
        cfg.geometry.exe.clone(),
        cfg.mesh.exe.clone(),
        cfg.qflux.ui_to_core.clone(),
        cfg.qflux.partition.clone(),
        cfg.qflux.qcore.clone(),
        cfg.qflux.recombine.clone(),
        cfg.qflux.mpi.clone(),
    ];
    declared.extend(cfg.extra_programs.iter().cloned());
    for s in &cfg.mcp_servers {
        if s.enabled && !s.command.trim().is_empty() {
            declared.push(s.command.clone());
        }
    }
    let declared_ok = declared.iter().any(|d| {
        let d = d.trim().trim_matches('"');
        !d.is_empty() && (d.eq_ignore_ascii_case(raw) || program_basename(d) == base)
    });

    // 绝对路径：解释器可位于任意虚拟环境/便携安装；其他程序必须位于受信任的安装目录内
    if Path::new(raw).is_absolute() {
        if matches!(base.as_str(), "python" | "python3" | "py") {
            return true;
        }
        let real = real_path(Path::new(raw));
        let trusted = installed_dirs(cfg);
        let in_trusted = trusted.iter().any(|t| real.starts_with(t));
        let exact = declared.iter().any(|d| {
            let d = d.trim().trim_matches('"');
            !d.is_empty() && Path::new(d).is_absolute() && real == real_path(Path::new(d))
        });
        return in_trusted || exact;
    }

    builtin_ok || declared_ok
}

fn cap(mut s: String, max: usize) -> String {
    if s.chars().count() <= max {
        return s;
    }
    s = s.chars().take(max).collect();
    s.push_str("\n…（已截断）");
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    fn ctx_setup() -> (Config, Workflow, Arc<AtomicBool>) {
        let dir = std::env::temp_dir().join(format!("qfa-tools-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Config::default();
        cfg.workspace = dir.to_string_lossy().to_string();
        let mut wf = Workflow::default();
        wf.reset(dir.to_string_lossy().to_string());
        (cfg, wf, Arc::new(AtomicBool::new(false)))
    }

    /// 执行目录范围：全局固定在案例根目录，工作目录跟随当前案例
    #[test]
    fn exec_scope_switches_between_workspace_and_case() {
        let root = std::env::temp_dir().join(format!("qfa-exec-{}", std::process::id()));
        let case = root.join("case-a");
        std::fs::create_dir_all(&case).unwrap();
        let mut cfg = Config::default();
        cfg.workspace = root.to_string_lossy().to_string();
        let mut wf = Workflow::default();
        wf.reset(case.to_string_lossy().to_string());
        let cancel = Arc::new(AtomicBool::new(false));
        let mut emit = |_event: ToolEv| {};
        let ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };

        ctx.cfg.exec_scope = ExecScope::Case;
        assert_eq!(exec_root(&ctx), case);
        ctx.cfg.exec_scope = ExecScope::Global;
        assert_eq!(exec_root(&ctx), root);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn unconverged_qflux_result_is_not_archived() {
        let root = std::env::temp_dir().join(format!("qfa-archive-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join(DIR_PROJECT);
        let data = project.join(adapters::CORE_SUBDIR).join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(data.join("demo-00005.dat"), b"flow field").unwrap();

        for stage in [QStage::Solve, QStage::Recombine] {
            let copied = archive_qflux_results(stage, false, &root, &project).unwrap();
            assert!(copied.is_empty());
            assert!(!root.join(DIR_RESULTS).exists());
        }

        std::fs::write(
            data.join("fluid-Residual.dat"),
            "#iter continuity\n5 1e-7\n",
        )
        .unwrap();
        let copied = archive_qflux_results(QStage::Solve, true, &root, &project).unwrap();
        assert!(copied.iter().any(|path| path.ends_with("demo-00005.dat")));
        assert!(copied
            .iter()
            .all(|path| root.join(DIR_RESULTS).join(path).is_file()));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 单核无需外部 partition/recombine；没有官方读取器时不能放行合成场。
    #[test]
    fn serial_qflux_skips_partition_and_recombine_commands() {
        let root = std::env::temp_dir().join(format!("qfa-serial-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join(DIR_PROJECT);
        let case = project.join(adapters::CORE_SUBDIR).join("case");
        let data = project.join(adapters::CORE_SUBDIR).join("data");
        std::fs::create_dir_all(&case).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(case.join("SaveData.memory"), b"case").unwrap();

        let mut cfg = Config::default();
        cfg.workspace = root.to_string_lossy().to_string();
        cfg.qflux.mpi.clear();
        cfg.qflux.cores = 4; // MPI 留空仍明确采用串行模式。
        let mut wf = Workflow::default();
        wf.reset(root.to_string_lossy().to_string());
        let cancel = Arc::new(AtomicBool::new(false));
        let mut emit = |_event: ToolEv| {};
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };

        let partition = execute("qflux_run", r#"{"stage":"partition"}"#, &mut ctx);
        assert!(partition.ok, "{}", partition.content);
        assert!(partition.content.contains("跳过"));
        // 分区不再有独立里程碑，只影响当前阶段显示
        assert_eq!(ctx.wf.stage, Stage::Partition);

        std::fs::write(
            data.join("fluid-Residual.dat"),
            "#iter continuity U.x walltime lefttime\n1 1e-5 2e-5 0.1 0\n",
        )
        .unwrap();
        std::fs::write(data.join("SaveData-00001.dat"), b"field").unwrap();
        let recombine = execute("qflux_run", r#"{"stage":"recombine"}"#, &mut ctx);
        assert!(!recombine.ok, "未配置独立读取器，不得将合成场判为已验收");
        assert!(recombine.content.contains("无需 recombine.exe"));
        assert!(!ctx.wf.solve_done);
        assert!(!ctx.wf.post_done, "合并与残差核验不能代替出图/统计后处理");
        assert_eq!(ctx.wf.stage, Stage::Failed);
        assert!(!root.join(DIR_RESULTS).join("latest.json").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn write_and_read_within_workspace() {
        let (mut cfg, mut wf, cancel) = ctx_setup();
        let mut emit = |_e: ToolEv| {};
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let out = execute(
            "write_file",
            r#"{"path":"geo.py","content":"print(1)"}"#,
            &mut ctx,
        );
        assert!(out.ok, "{}", out.content);
        let out = execute("read_file", r#"{"path":"geo.py"}"#, &mut ctx);
        assert!(out.ok);
        assert!(out.content.contains("print(1)"));
    }

    #[test]
    fn rejects_escape_paths() {
        let (mut cfg, mut wf, cancel) = ctx_setup();
        let mut emit = |_e: ToolEv| {};
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let out = execute(
            "write_file",
            r#"{"path":"../../evil.txt","content":"x"}"#,
            &mut ctx,
        );
        assert!(!out.ok);
    }

    #[test]
    fn configure_updates_fields() {
        let (mut cfg, mut wf, cancel) = ctx_setup();
        let mut emit = |_e: ToolEv| {};
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let out = execute(
            "configure",
            r#"{"qflux_path":"D:/QFLUX","cores":128,"mesh_exe":"gmsh","qflux_data_time":2.5,"qflux_residual_tolerance":0.0002}"#,
            &mut ctx,
        );
        assert!(out.ok, "{}", out.content);
        assert_eq!(ctx.cfg.qflux.root, "D:/QFLUX");
        assert_eq!(ctx.cfg.qflux.cores, 128);
        assert_eq!(ctx.cfg.qflux.data_time, 2.5);
        assert_eq!(ctx.cfg.qflux.residual_tolerance, 2e-4);
    }

    #[test]
    fn configure_new_endpoint_does_not_inherit_the_previous_key() {
        let (mut cfg, mut wf, cancel) = ctx_setup();
        cfg.llm.api_key = "synthetic-old-endpoint-value".into();
        let mut emit = |_e: ToolEv| {};
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let out = execute(
            "configure",
            r#"{"llm_base_url":"https://another.invalid/v1"}"#,
            &mut ctx,
        );
        assert!(out.ok && ctx.cfg.llm.api_key.is_empty());
        let out = execute(
            "configure",
            r#"{"llm_api_key":"synthetic-explicit-new-value"}"#,
            &mut ctx,
        );
        assert!(out.ok && ctx.cfg.llm.api_key == "synthetic-explicit-new-value");
    }

    #[test]
    fn configure_rejects_invalid_residual_tolerance() {
        let (mut cfg, mut wf, cancel) = ctx_setup();
        let mut emit = |_e: ToolEv| {};
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let out = execute("configure", r#"{"qflux_residual_tolerance":0}"#, &mut ctx);
        assert!(!out.ok, "阈值为 0 时应拒绝配置");
        assert_eq!(ctx.cfg.qflux.residual_tolerance, 1e-4);
    }

    /// 程序名归一化：取最后一段、去引号、去 .exe、转小写
    #[test]
    fn program_basename_normalizes_paths() {
        assert_eq!(
            program_basename(r"D:\Program Files\FreeCAD 1.1\bin\gmsh.exe"),
            "gmsh"
        );
        assert_eq!(program_basename("GMSH.EXE"), "gmsh");
        assert_eq!(program_basename("\"C:\\tools\\freecadcmd\""), "freecadcmd");
        assert_eq!(program_basename("python3"), "python3");
    }

    /// 白名单：放行配置工具与解释器，拒绝 shell 与未声明程序
    #[test]
    fn whitelist_allows_configured_tools_and_denies_shell() {
        let (cfg, _wf, _cancel) = ctx_setup();
        assert!(is_allowed_program("gmsh", &cfg));
        assert!(is_allowed_program("FreeCADCmd", &cfg));
        assert!(is_allowed_program("python", &cfg));
        assert!(!is_allowed_program("cmd", &cfg));
        assert!(!is_allowed_program("powershell", &cfg));
        assert!(!is_allowed_program("regedit", &cfg));
        assert!(!is_allowed_program("notepad", &cfg));
    }

    /// extra_programs 可显式放行第三方工具
    #[test]
    fn whitelist_honors_extra_programs() {
        let (mut cfg, _wf, _cancel) = ctx_setup();
        cfg.extra_programs.push("my_tool".into());
        assert!(is_allowed_program("my_tool", &cfg));
        assert!(is_allowed_program("MY_TOOL.exe", &cfg));
    }

    /// 0 字节文件与空目录都不算有效几何产物
    #[test]
    fn geometry_artifact_ignores_empty_files() {
        let dir = std::env::temp_dir().join(format!("qfa-geo-art-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(geometry_artifact(&dir).is_none());
        std::fs::write(dir.join("part.step"), b"").unwrap();
        assert!(geometry_artifact(&dir).is_none(), "0 字节不能算产物");
        std::fs::write(dir.join("part.step"), b"ISO-10303-21;").unwrap();
        let got = geometry_artifact(&dir).unwrap();
        assert_eq!(got.0, "part.step");
        assert!(got.1 > 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 脚本退出码 0 但没有几何产物：不能标记几何完成
    #[test]
    fn run_geometry_without_artifact_is_failure() {
        // 独立工作区，避免与其他用例共享 qfa-tools-<pid> 目录
        let dir = std::env::temp_dir().join(format!("qfa-geo-none-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Config::default();
        cfg.workspace = dir.to_string_lossy().to_string();
        let mut wf = Workflow::default();
        wf.reset(dir.to_string_lossy().to_string());
        let cancel = Arc::new(AtomicBool::new(false));
        let exe =
            std::env::var("COMSPEC").unwrap_or_else(|_| "C:\\Windows\\System32\\cmd.exe".into());
        if !Path::new(&exe).exists() {
            return; // 非 Windows 环境跳过
        }
        cfg.geometry.exe = exe;
        cfg.geometry.args_template = "\"{exe}\" /c exit 0".into();
        let root = if wf.case_dir.trim().is_empty() {
            PathBuf::from(cfg.workspace.trim())
        } else {
            PathBuf::from(wf.case_dir.trim())
        };
        std::fs::create_dir_all(root.join(DIR_GEOMETRY)).unwrap();
        std::fs::write(root.join(DIR_GEOMETRY).join("geo.py"), b"# mock").unwrap();
        let mut emit = |_e: ToolEv| {};
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let out = execute(
            "run_geometry",
            r#"{"script":"01_geometry/geo.py"}"#,
            &mut ctx,
        );
        assert!(!out.ok);
        assert!(
            out.content.contains("本次未生成"),
            "应说明缺少产物，实际：{}",
            out.content
        );
        assert!(!ctx.wf.geometry_done, "无产物时不能标记几何完成");
    }

    /// 仅有旧 STEP，脚本不生成新文件时不能完成几何。
    #[test]
    fn run_geometry_rejects_stale_step() {
        let dir = std::env::temp_dir().join(format!("qfa-geo-step-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut cfg = Config::default();
        cfg.workspace = dir.to_string_lossy().to_string();
        let mut wf = Workflow::default();
        wf.reset(dir.to_string_lossy().to_string());
        let cancel = Arc::new(AtomicBool::new(false));
        let exe =
            std::env::var("COMSPEC").unwrap_or_else(|_| "C:\\Windows\\System32\\cmd.exe".into());
        if !Path::new(&exe).exists() {
            return;
        }
        cfg.geometry.exe = exe;
        cfg.geometry.args_template = "\"{exe}\" /c exit 0".into();
        let root = if wf.case_dir.trim().is_empty() {
            PathBuf::from(cfg.workspace.trim())
        } else {
            PathBuf::from(wf.case_dir.trim())
        };
        std::fs::create_dir_all(root.join(DIR_GEOMETRY)).unwrap();
        std::fs::write(root.join(DIR_GEOMETRY).join("geo.py"), b"# mock").unwrap();
        std::fs::write(root.join(DIR_GEOMETRY).join("part.step"), b"ISO-10303-21;").unwrap();
        let mut emit = |_e: ToolEv| {};
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let out = execute(
            "run_geometry",
            r#"{"script":"01_geometry/geo.py"}"#,
            &mut ctx,
        );
        assert!(!out.ok, "实际：{}", out.content);
        assert!(out.content.contains("本次未生成"), "实际：{}", out.content);
        assert!(!ctx.wf.geometry_done);
    }

    /// run_command 对未列入白名单的程序返回可读拒绝，而不是执行
    #[test]
    fn run_command_blocks_unlisted_program() {
        let (mut cfg, mut wf, cancel) = ctx_setup();
        let mut emit = |_e: ToolEv| {};
        let mut ctx = ToolCtx {
            cfg: &mut cfg,
            wf: &mut wf,
            cancel: &cancel,
            emit: &mut emit,
        };
        let out = execute(
            "run_command",
            r#"{"program":"cmd","args":["/c","dir /s /b C:\\"]}"#,
            &mut ctx,
        );
        assert!(!out.ok);
        assert!(
            out.content.contains("不在允许清单"),
            "拒绝信息应说明原因，实际：{}",
            out.content
        );
    }

    /// 不存在的路径也要做归一化，不能保留 ..
    #[test]
    fn real_path_normalizes_missing_tail() {
        let base = std::env::temp_dir();
        let p = real_path(&base.join("qfa-nonexistent").join("..").join("x.txt"));
        assert!(!p.to_string_lossy().contains(".."), "{}", p.display());
    }

    /// 附件按后缀归入对应交付子目录（STEP→01_geometry、msh→02_mesh、qfx→03_project、dat→04_results）
    #[test]
    fn attachment_lands_in_delivery_subdir() {
        let src_dir = std::env::temp_dir().join(format!("qfa-attach-src-{}", std::process::id()));
        std::fs::create_dir_all(&src_dir).unwrap();
        let root = std::env::temp_dir().join(format!("qfa-attach-case-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();

        let cases = [
            ("wing.step", DIR_GEOMETRY),
            ("fluid.msh", DIR_MESH),
            ("case.qfx", DIR_PROJECT),
            ("residual.dat", DIR_RESULTS),
        ];
        for (name, want) in cases {
            let src = src_dir.join(name);
            std::fs::write(&src, b"demo").unwrap();
            let dest = import_attachment(&root, &src).unwrap();
            assert!(
                dest.starts_with(root.join(want)),
                "{name} 应归入 {want}，实际 {}",
                dest.display()
            );
            assert!(dest.is_file());
        }

        // 同名文件重复导入时自动加序号，不覆盖
        let src = src_dir.join("wing.step");
        let first = import_attachment(&root, &src).unwrap();
        let second = import_attachment(&root, &src).unwrap();
        assert_ne!(first, second);
        assert!(first
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains("wing-2"));
        assert!(second
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains("wing-3"));

        let _ = std::fs::remove_dir_all(&src_dir);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 残差文件解析：跳过 iter/walltime/lefttime，只保留物理量残差
    #[test]
    fn parses_residual_table() {
        let dir = std::env::temp_dir().join(format!("qfa-res-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text = " #iter   continuity          U.x          U.y          U.z    walltime    lefttime\n\
                     1   1.0000e+00   1.0000e+00   1.0000e+00   1.0000e+00  3.4671e-01  1.0398e+03\n\
                     2   4.3467e-07   5.4335e-06   9.9858e-06   5.5918e-06  1.2209e+02  3.2842e+02\n";
        std::fs::write(dir.join("fluid-Residual.dat"), text).unwrap();
        let records = read_residuals(&dir);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].iter, Some(2));
        assert_eq!(records[0].file, "fluid-Residual.dat");
        assert_eq!(records[0].values.len(), 4);
        assert_eq!(records[0].values[0].0, "continuity");
        assert!((records[0].values[0].1 - 4.3467e-07).abs() < 1e-12);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 退出码为 0 但残差不达标时不得记为求解完成
    #[test]
    fn solve_check_requires_converged_residual() {
        let dir = std::env::temp_dir().join(format!("qfa-solve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let summary = verify_solve(&dir, 1e-4);
        assert!(!summary.ok, "{}", summary.detail);

        let text = "#iter continuity U.x\n1 1.0 1.0\n2 3.0e-3 2.0e-3\n";
        std::fs::write(dir.join("fluid-Residual.dat"), text).unwrap();
        let summary = verify_solve(&dir, 1e-4);
        assert!(!summary.ok, "未收敛不应通过：{}", summary.detail);

        let text = "#iter continuity U.x\n1 1.0 1.0\n2 3.0e-6 2.0e-6\n";
        std::fs::write(dir.join("fluid-Residual.dat"), text).unwrap();
        std::fs::write(
            dir.join("case-00002.dat"),
            b"synthetic field for file/iteration gate",
        )
        .unwrap();
        let summary = verify_solve(&dir, 1e-4);
        assert!(summary.ok, "{}", summary.detail);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 退出码成功但收敛核验失败时，工作流与步骤都必须置为失败。
    #[test]
    fn failed_solve_check_marks_workflow_failed() {
        let mut wf = Workflow::default();
        let idx = wf.begin_step(Stage::Solve, "QFLUX 求解");
        wf.end_step(idx, true, "退出码 0");
        let check = SolveCheck {
            ok: false,
            detail: "最大残差 1.0e+00 超过阈值".into(),
        };
        let verified = apply_solve_check(&mut wf, &check);
        assert!(!verified);
        assert!(!wf.solve_done);
        assert_eq!(wf.stage, Stage::Failed);
        assert_eq!(wf.steps[idx].status, StepStatus::Err);
        assert!(wf.steps[idx].note.contains("超过阈值"));
    }

    /// 真实 CLI 把残差写到 core/data，核验需要能找到该位置
    #[test]
    fn solve_check_reads_core_data_dir() {
        let dir = std::env::temp_dir().join(format!("qfa-solve-data-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data = dir.join("core").join("data");
        std::fs::create_dir_all(&data).unwrap();
        let text = "#iter continuity U.x U.y U.z epsilon k walltime lefttime\n\
                     1 0.0 1.0 1.0 1.0 7.5e-1 1.0 5.3e-2 5.3e1\n\
                     2 0.0 2.0e-6 3.0e-6 1.0e-6 4.0e-6 5.0e-6 6.5e-2 3.2e1\n";
        std::fs::write(data.join("fluid-Residual.dat"), text).unwrap();
        std::fs::write(
            data.join("case-00002.dat"),
            b"synthetic field for file/iteration gate",
        )
        .unwrap();
        let summary = verify_solve(&dir, 1e-4);
        assert!(summary.ok, "{}", summary.detail);
        assert!(
            summary.detail.contains("fluid-Residual.dat@2"),
            "{}",
            summary.detail
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 多区域结果逐个验收；不能只挑 fluid 残差而漏掉其他区域。
    #[test]
    fn solve_check_checks_every_region_residual() {
        let dir = std::env::temp_dir().join(format!("qfa-solve-regions-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let data = dir.join("core").join("data");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(
            data.join("fluid-Residual.dat"),
            "#iter continuity U.x walltime lefttime\n1 1.0 1.0 5e5 1e5\n2 2e-5 3e-5 6e5 0\n",
        )
        .unwrap();
        std::fs::write(
            data.join("solid-Residual.dat"),
            "#iter energy walltime lefttime\n1 1.0 7e5 1e5\n2 4e-4 8e5 0\n",
        )
        .unwrap();
        let summary = verify_solve(&dir, 1e-4);
        assert!(!summary.ok, "solid 残差超过阈值：{}", summary.detail);
        assert!(summary.detail.contains("solid-Residual.dat"));
        assert!(summary.detail.contains("4.00e-4"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// NaN/Inf 不能被解析器忽略或当作小残差。
    #[test]
    fn solve_check_rejects_non_finite_residuals() {
        let dir = std::env::temp_dir().join(format!("qfa-solve-nan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("fluid-Residual.dat"),
            "#iter continuity U.x walltime lefttime\n1 NaN Inf 1e9 0\n",
        )
        .unwrap();
        let summary = verify_solve(&dir, 1e-4);
        assert!(!summary.ok, "{}", summary.detail);
        assert!(summary.detail.contains("NaN/Inf"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
