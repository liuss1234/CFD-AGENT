//! 工具 Schema、参数兼容与统一路由。

mod commands;
pub(crate) mod common;
mod context;
mod files;
mod geometry;
mod knowledge;
pub(crate) mod mesh;
pub(crate) mod solver;
pub(crate) mod outcome;

use outcome::{ToolOutcome, RECORDED_TOOLS};

pub use context::{ToolCtx, ToolEv, ToolOut, CASE_SUBDIRS, DIR_GEOMETRY, DIR_MESH, DIR_PROJECT, DIR_RESULTS};
// 保留原 tools::dir_for_ext 公共入口；本二进制中的调用已随附件实现迁移。
#[allow(unused_imports)]
pub use files::dir_for_ext;
pub use files::import_attachment;
pub(crate) use solver::{qflux_script_source, validate_qflux_gui_code};
pub(crate) use solver::recipe::ACTIONS as GUI_ACTIONS;

use crate::adapters::{self, QStage};
use crate::llm::ToolDef;
use crate::workflow::{Stage, StepStatus};
use serde_json::{json, Value};
use crate::tools::common::validate_tool_args;
use crate::tools::files::{tool_configure, tool_get_state, tool_create_case, tool_write_file, tool_write_files, tool_read_file, tool_list_files, tool_get_output};
use crate::tools::geometry::tool_run_geometry;
use crate::tools::knowledge::{tool_read_kb, tool_search_kb};
use crate::tools::mesh::tool_run_mesh;
use crate::tools::solver::{tool_qflux_run, tool_qflux_validate, tool_qflux_verify};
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
            description: "修改仿真助手配置。只传需要修改的字段。用于设置几何工具、网格软件、QFLUX 路径/可执行文件名、核数、数据时刻、残差收敛阈值、工作目录、LLM 提供商与模型。".into(),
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
            name: "write_files".into(),
            description: "一次写入多个文件（批量落盘）。用于把标准案例模板的脚本、网格配置、参数文件一次性写入案例目录，减少多轮往返；路径与内容规则同 write_file。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "files": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 20,
                        "items": {
                            "type": "object",
                            "properties": {
                                "path": {"type": "string", "description": "文件路径，相对案例目录"},
                                "content": {"type": "string", "description": "完整文件内容"}
                            },
                            "required": ["path", "content"]
                        }
                    }
                },
                "required": ["files"]
            }),
        },
        ToolDef {
            name: "read_file".into(),
            description: "读取案例目录内的文本文件（脚本、日志、参数文件）。默认返回开头 400 行；长日志用 tail=true 看末尾，或用 offset_lines/max_lines 分段续读，避免一次读满上下文。".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "文件路径"},
                    "offset_bytes": {"type":"integer","minimum":0,"description":"按上一页提示的绝对字节偏移续读，优先于 offset_lines，需关闭 tail"},
                    "offset_lines": {"type": "integer", "minimum": 0, "description": "起始行偏移（0 为第一行），用于分段续读"},
                    "max_lines": {"type": "integer", "minimum": 1, "maximum": 5000, "description": "本次返回的最大行数，默认 400"},
                    "tail": {"type": "boolean", "description": "为 true 时返回文件末尾 max_lines 行，适合查看最新日志"},
                    "max_bytes": {"type": "integer", "description": "单次输出字节上限，默认和最大 7168，至少 4"}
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
            description: "运行几何建模脚本（FreeCAD 用 .py/.fcmacro，SolidWorks 用宏，自定义工具按其参数模板）。仅用于建模，不用于网格检查或探测 Python 环境。脚本需先写入 01_geometry。脚本应一次完成建模、几何清理、流体域抽取，并用 FreeCAD 的 isValid()/checkGeometry 做简单闭合检查并打印结果；运行后必须导出非空的 STEP/BREP/IGES/STL 到 01_geometry，否则视为失败。".into(),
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
                "expected":{"type":"string","description":"期望清单路径：顶层 units=m；regions 对象按实际区名索引，值含 nodes、cells、bbox_m=[[xmin,ymin,zmin],[xmax,ymax,zmax]]、boundaries={边界名:面数}。"}
            },"required":["input","expected"]}),
        },
        ToolDef {
            name: "qflux_execute".into(),
            description: "实时 GUI 首选固定 action。单区等温层流新工程：qflux_validate 后 init_project（空窗口、input=米制 CGNS，自带导入）→ set_material → convert_boundary → save_project（自动生成 QFX 和 setup），不要另写脚本。init_project 可附带已知物性和速度/表压供下一步使用，不代为设置。inspect 查询工程/网格/边界/状态；import_mesh 按 setup 向空白窗口导入 CGNS；open_project 打开已保存 QFX（已打开则复用）；set_boundary 改已有常量入口或压力出口，仅内存；start_solver 首次求解；solver_status 查询状态；export_slice 按轴和位置导出压力、速度图，激活 Residual 窗口导出曲线，并检查 PNG 内容。缺图不重绘。变更须 operation_id，省略参数的查询不要带编号。只有未覆盖操作才用 code 或 script。".into(),
            parameters: solver::recipe::schema(),
        },
        ToolDef {
            name: "case_flow".into(),
            description: "只读判断当前案例：发现 QFX/SIM、检查 Local05 任务现场与原生末场证据、返回下一步。多候选须用户选择；不接受路径或提交参数，不授权计算。".into(),
            parameters: json!({"type":"object","properties":{},"additionalProperties":false}),
        },
        ToolDef {
            name: "star_fan_review".into(),
            description: "只读复核 Local04 已配置的 AxialFan 基准与 STAR 对照结果。仅限当前案例与预设目录相符，不接受路径或计算指令。按现有证据返回预检、进度、阻断原因或比较结果；workflow_state=completed 不等于数值达标。".into(),
            parameters: json!({"type":"object","properties":{},"additionalProperties":false}),
        },
        ToolDef {
            name: "star_status".into(),
            description: "只读核验当前案例的一条本机 STAR-CCM+ 任务：输入与末场指纹、两次原生测量、步号和残差。失败按 next 提示排查。不启动、不重投，不把回读当作收敛。".into(),
            parameters: json!({"type":"object","properties":{"job_id":{"type":"string","pattern":"^[A-Za-z0-9_-]{1,64}$"}},"required":["job_id"],"additionalProperties":false}),
        },
        ToolDef {
            name: "qflux_job".into(),
            description: "管理本地离线 QSolver 任务。仅用户明确要求计算且工程已经回读确认后 start。必须指定唯一 job_id 和当前案例内的 qfx，核数由设置决定。同一编号只查询。切换会话后用 status 或 wait 恢复跟踪，省略编号查询最近一次。monitors 只读监控文件，不加载三维场。verify 校验工程、末场哈希和步数匹配。stop 中止排队中或求解中的任务：只结束该任务记录里的进程，保留任务目录、日志与末场，不自动重投；省略 job_id 作用于最近任务，已是终态时幂等返回。resolve_failed 仅对 unknown/untracked 生效，必须填写 reason（1-200 字），把异常记录标记为失败以便收口；不得在用户未明确要求时自动调用。中断等待不停止求解，取消等待不等于中止。完成记录仅证明进程和末场，仍需核验收敛与物理量。同名 .fan.json 绑定的定常风机任务会给出 fan_diagnosis；按 action 提出最小下一步，固定出口不能当性能预测；诊断不得触发重投。".into(),
            parameters: json!({"type":"object","properties":{
                "action":{"type":"string","enum":["start","status","wait","monitors","verify","stop","resolve_failed"]},
                "job_id":{"type":"string","description":"1 至 64 个英文字母、数字、横线或下划线；stop/resolve_failed 省略时作用于最近任务"},
                "qfx":{"type":"string","description":"start 时提供案例内已复核的 .qfx 路径"},
                "reason":{"type":"string","description":"resolve_failed 必填：标记失败的原因，1-200 字"},
                "seconds":{"type":"integer","minimum":1,"maximum":3600,"description":"wait 单次最长等待秒数，默认 30"}
            },"required":["action"]}),
        },
        ToolDef {
            name: "qflux_diagnose".into(),
            description: "失败诊断（v0.1.59 A2，beta）：按日志、残差与 qflux_job 状态给出最多 3 条根因候选、证据片段、最小修复建议与置信度。只读、不自动改工程、不宣称已修复。证据片段与返回文本会脱敏（用户目录、邮箱、IP、长令牌），原始日志仅留在本地。重跑必须由用户在界面确认重跑申请后才可用 confirm_rerun=true 授权一次；模型不能自签，同一失败最多重跑一次，仍失败需人工复核。留空 log 时使用本次失败日志或最近输出。".into(),
            parameters: json!({"type":"object","properties":{
                "stage":{"type":"string","description":"失败发生的阶段，如 solve / partition / preprocess / validate"},
                "log":{"type":"string","description":"案例内失败日志相对路径；留空使用 00_agent/diagnosis/source.log 或最近输出"},
                "confirm_rerun":{"type":"boolean","description":"用户确认授权一次重跑；必须由用户明确要求，不能自动调用"},
                "audit_export":{"type":"boolean","description":"导出重跑审计 JSONL（理由、证据、预检编号、操作者、时间，已脱敏）"},
                "diagnosis_id":{"type":"string","description":"confirm_rerun 时对应的诊断编号，留空表示最近一次"}
            }}),
        },

        ToolDef {
            name: "qflux_report".into(),
            description: "证据报告与复现卡（v0.1.59 A3/A4）：只读案例落盘证据，一次生成自包含离线 HTML 与同名 .card.json 到 04_results/reports/，内含概览、工况设置、网格质量、单区工况同末步质量不平衡与静压差、四项残差、经核验的 export_slice 原生窗口图（无图不重绘）、验收证据哈希、复现卡、预检与诊断结论、限制声明；card_only=true 时只导出 00_agent/repro/card.json（确定性哈希，同案例重复生成一致）。不启动求解、不联网、不改写工程。".into(),
            parameters: json!({"type":"object","properties":{
                "card_only":{"type":"boolean","description":"只导出复现卡 JSON，不生成 HTML 报告"}
            }}),
        },
        ToolDef {
            name: "qflux_sweep".into(),
            description: "参数扫描 v1（v0.1.60 B1）：一次规划 2–5 个工况并串行执行。参数只接受白名单字段（solver.cores、solver.max_iterations、solver.max_residual/residual_tolerance、physics.inlet_velocity、physics.rpm、mesh.cells、material.density_kg_m3），非法映射在执行前拒绝。mode=mock 用于契约层；真实模式尚未接入许可证/并发探测，统一标记 not_started 并提示人工确认，不伪造失败。已完成 run 续跑时跳过；单个 run 失败不影响其他 run；每个 run 有独立目录、日志、状态与复现卡。".into(),
            parameters: json!({"type":"object","properties":{
                "action":{"type":"string","enum":["plan","run","resume","status"],"description":"plan 创建计划；run 执行；resume 续跑；status 查看状态"},
                "params":{"type":"array","description":"工况数组，2–5 项；每项 {case, values}","items":{"type":"object","properties":{
                    "case":{"type":"string","description":"工况名，1–32 位英文字母/数字/横线/下划线"},
                    "values":{"type":"object","description":"参数名到数值的映射，至少一个白名单字段"}
                },"required":["case","values"]}},
                "csv":{"type":"string","description":"或使用 CSV 文本：首行 case,参数1,参数2；2–5 行数据"},
                "mode":{"type":"string","enum":["mock","real"],"description":"mock 契约层；real 尚未接入许可探测，统一标记 not_started 等待人工确认，默认 mock"},
                "sweep_id":{"type":"string","description":"已有扫描编号；留空使用最近一次"},
                "fail_case":{"type":"string","description":"仅契约层测试：注入指定 run 失败，用于验证失败隔离"},
                "base_setup":{"type":"string","description":"基准 setup 相对路径；留空取 03_project/*.setup.json"}
            },"required":["action"]}),
        },
        ToolDef {
            name: "qflux_compare".into(),
            description: "多方案对比 v1（v0.1.60 B2）：把同一扫描的多个 run 汇总成对比表，选择 baseline 后给出残差与监控指标的 delta，并把差异定位到设置/输入/结果具体字段。action=export 时导出离线 HTML 与 CSV 到 04_results/reports/；不启动求解、不联网、数值直接来自扫描状态文件。".into(),
            parameters: json!({"type":"object","properties":{
                "action":{"type":"string","enum":["table","export"],"description":"table 返回对比摘要；export 导出 HTML+CSV"},
                "sweep_id":{"type":"string","description":"扫描编号；留空使用最近一次"},
                "baseline":{"type":"string","description":"baseline 工况名；留空只展示数值、不计算 delta"}
            },"required":["action"]}),
        },
        ToolDef {
            name: "qflux_template".into(),
            description: "模板库与标准检查 v1（v0.1.60 B3）：内置求解器、边界、材料、网格、修复 5 类模板，均带版本、来源与适用范围。apply 会把案例固定引用到指定版本（历史引用不会被新版本静默改写）；import/export 用于企业标准交换；check 调用预检输出 R9 模板偏差（warning/blocker + 证据）。不自动改写工程。".into(),
            parameters: json!({"type":"object","properties":{
                "action":{"type":"string","enum":["list","show","apply","import","export","check"],"description":"模板操作"},
                "kind":{"type":"string","enum":["solver","boundary","material","mesh","repair"],"description":"模板类型"},
                "id":{"type":"string","description":"模板编号"},
                "version":{"type":"string","description":"模板版本，必须精确匹配"},
                "path":{"type":"string","description":"import 时的模板 JSON 路径（案例或允许目录内）"},
                "source":{"type":"string","description":"导入时可覆盖来源标注，如企业标准名称"}
            },"required":["action"]}),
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
            name: "qflux_verify".into(),
            description: "核验当前运行的 CASE、残差和非初始化末场。启动独立回读进程验证 QFX、DAT 与场变量，不启动求解；只有通过才回填完成状态，失败则撤销求解与后处理完成标志。".into(),
            parameters: json!({"type": "object", "properties": {}}),
        },
        ToolDef {
            name: "qflux_precheck".into(),
            description: "求解前预检（v0.1.59 A1）：按 8 类规则（单位、边界命名与交界面配对、材料物性、初始场、网格-物理匹配含 y+/边界层、流量/能量守恒与检测面、求解器与MRF参考系、文件与命名口径版本）只读检查案例证据，给出 blocker/warning/info 三级结论、证据路径与建议。存在未豁免 blocker 时阶段闸门禁止进入 Solve，所有求解入口共用同一闸门。需要豁免时传 waive_code 与 waive_reason（理由必填）、operator（操作者必填，缺省取系统登录名），有效期默认 7 天、最多 30 天；豁免追加留痕、不覆盖旧记录，可用 revoke_code 撤销；不修改工程。".into(),
            parameters: json!({"type":"object","properties":{
                "waive_code":{"type":"string","description":"要豁免的结论 code，必须出现在预检支持清单中，如 R7_CORES_INVALID"},
                "waive_reason":{"type":"string","description":"豁免理由，必填；写入案例记录，可追溯"},
                "waive_scope":{"type":"string","enum":["solve","case","preprocess","partition","recombine"],"description":"作用域，默认 solve；case 覆盖全部阶段"},
                "waive_days":{"type":"integer","minimum":1,"maximum":30,"description":"有效期天数，默认 7、最多 30"},
                "revoke_code":{"type":"string","description":"撤销某个生效豁免（按 id 或 code）"},
                "operator":{"type":"string","description":"登记/撤销操作者；缺省取系统登录名"},
                "stage":{"type":"string","description":"本次预检作用的阶段，默认 solve"},
                "include_info":{"type":"boolean","description":"是否在返回文本中列出 info 级结论，默认 false"}
            }}),
        },
        ToolDef {
            name: "read_pdf".into(),
            description: "读取文本层 PDF 的文字内容（本版不做 OCR、解密、版面还原）。按页读取：page_start 从 1 起，page_count 默认 5、最多 20；返回正文含 [[page:N]] 页标记、总页数、抽取状态与下一次续读游标。长文档请按返回的 offset_bytes 连续续读，不要一次读满上下文。加密、扫描件、字体缺少 ToUnicode、损坏、空文档、超限会返回对应状态与结论，不会把空文本或乱码当作成功。".into(),
            parameters: json!({"type":"object","properties":{
                "path":{"type":"string","description":"案例目录或工作目录内的 .pdf 路径"},
                "page_start":{"type":"integer","minimum":1,"description":"起始页，从 1 开始，默认 1"},
                "page_count":{"type":"integer","minimum":1,"maximum":20,"description":"本次读取页数，默认 5，最多 20"},
                "offset_bytes":{"type":"integer","minimum":0,"description":"按上次返回的游标续读，优先于 page_start"},
                "max_bytes":{"type":"integer","minimum":512,"maximum":7168,"description":"单次输出字节上限，默认和最大 7168"}
            },"required":["path"]}),
        },
        ToolDef {
            name: "run_command".into(),
            description: "执行外部命令（专用工具不适用时，如检查网格的 Python 脚本）。受限模式先把脚本写到案例目录，再传 Python 解释器和脚本文件路径，不传 -c 或 -m。实时模式禁止直接运行独立 QFLUX API，请用 qflux_execute。外部进程输出不表示当前 GUI 已更新。".into(),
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
        ToolDef {
            name: "update_plan".into(),
            description: "更新给用户看的执行计划（只刷新界面，不执行实际操作）。开始任务时先调用一次，列出 3-6 个步骤；每完成或失败一步再调用一次，提交最新完整计划。用户据此判断进展是否偏航，并可在界面上停止。".into(),
            parameters: json!({"type":"object","properties":{
                "steps":{"type":"array","description":"最新完整计划（覆盖旧计划）","items":{"type":"object","properties":{
                    "title":{"type":"string","description":"一句话步骤名，包含对象与预期产出"},
                    "status":{"type":"string","enum":["pending","active","done","failed"],"description":"该步骤当前状态"}
                },"required":["title","status"]}},
                "note":{"type":"string","description":"当前步骤的补充说明，可选"}
            },"required":["steps"]}),
        },
        ToolDef {
            name: "search_kb".into(),
            description: "检索本地知识库（仅用户开启知识库后下发）。仅在软件操作（QFLUX/FreeCAD/Gmsh）、CFD 参数术语、报错处置、内部作业规范、手册标准查询时调用；常识、推理、代码与本地文件不要检索。返回命中的文档片段、来源文件与行号。".into(),
            parameters: json!({"type":"object","properties":{
                "query":{"type":"string","description":"检索关键词或问题描述"},
                "limit":{"type":"integer","minimum":1,"maximum":8,"description":"返回条数，默认 5"}
            },"required":["query"]}),
        },
        ToolDef {
            name: "read_kb".into(),
            description: "读取知识库文档原文（仅用户开启知识库后下发）。先用 search_kb 找到来源，仅在片段不足时按需分段读取；单次默认 120 行且受字符预算约束。".into(),
            parameters: json!({"type":"object","properties":{
                "doc":{"type":"string","description":"文档名，即 search_kb 返回的来源，如 手册/参数说明.md"},
                "offset_lines":{"type":"integer","minimum":0,"description":"起始行偏移，默认 0"},
                "max_lines":{"type":"integer","minimum":1,"maximum":400,"description":"本次最多返回行数，默认 120；单次输出另有字符预算"}
            },"required":["doc"]}),
        },
    ];
    for definition in &mut definitions {
        definition.parameters["additionalProperties"] = json!(false);
        // 所有执行类工具都接受可选的 purpose：一句话说明本次调用目的，直接显示给用户。
        if definition.name != "update_plan" {
            definition.parameters["properties"]["purpose"] = json!({
                "type": "string",
                "description": "必填（仅用于界面展示）：一句话说明这次调用要达成什么，用户看到后判断是否需要干预"
            });
        }
    }
    definitions
}

/// 按知识库总开关裁剪工具清单：关闭时不下发 search_kb / read_kb，避免模型误调用。
pub fn retain_enabled_kb(tools: &mut Vec<ToolDef>, cfg: &crate::config::Config) {
    if !cfg.kb_enabled {
        tools.retain(|tool| !matches!(tool.name.as_str(), "search_kb" | "read_kb"));
    }
}

pub fn execute(name: &str, raw_args: &str, ctx: &mut ToolCtx) -> ToolOut {
    match crate::workflow_config::builtin() {
        Ok(config) => execute_configured(config,name,raw_args,ctx),
        Err(error) => ToolOut {ok:false,content:format!("执行失败：{error:#}")},
    }
}

/// 只拦截明确位于当前案例网格目录内的非建模脚本。不能先把 CAD 标成运行中
/// 再拒绝，否则误用一次 run_geometry 会清除先前已验证的 STEP 和下游状态。
pub(crate) fn mesh_script_as_geometry(name: &str, raw_args: &str, wf: &crate::workflow::Workflow) -> bool {
    if name != "run_geometry" || wf.case_dir.trim().is_empty() {
        return false;
    }
    let Ok(args) = serde_json::from_str::<Value>(raw_args) else { return false; };
    let Some(script) = args["script"].as_str() else { return false; };
    let case = std::path::Path::new(&wf.case_dir);
    let path = case.join(script.replace('\\', "/"));
    if !path.extension().is_some_and(|s| s.eq_ignore_ascii_case("py")) {
        return false;
    }
    let (Ok(mesh), Ok(file)) = (case.join(DIR_MESH).canonicalize(), path.canonicalize()) else {
        return false;
    };
    file.starts_with(mesh)
}

/// 内部声明式阶段入口，不增加模型工具或异步执行路径。
pub(crate) fn execute_configured(config: &crate::workflow_config::WorkflowConfig, name: &str, raw_args: &str, ctx: &mut ToolCtx) -> ToolOut {
    if mesh_script_as_geometry(name, raw_args, ctx.wf) {
        return ToolOut {
            ok: false,
            content: "未执行：02_mesh 的 Python 检查脚本不应交给 FreeCAD。用 run_command 调用已配置的 Python 和脚本文件；生成网格用 run_mesh。已保留原几何验收。".into(),
        };
    }
    let stage = match name {
        "run_geometry" => Some(Stage::Geometry),
        "run_mesh" => Some(Stage::Mesh),
        _ => None,
    };
    let mut outcome = ToolOutcome::new(stage);
    let output = dispatch(config,name, raw_args, ctx, &mut outcome);
    if !RECORDED_TOOLS.contains(&name) && outcome.workflow.is_none() {
        return output;
    }
    outcome.finish(output);
    if let Err(error)=crate::workflow_config::finish(ctx,&mut outcome) {
        let reason=format!("工作流结果记录失败：{error:#}");
        outcome.status=outcome::ToolStatus::Failed;
        outcome.error=Some(reason.clone()); outcome.message.push_str(&format!("\n{reason}"));
        crate::workflow_config::invalidate(ctx.wf,&outcome);
    }
    let root = common::paths::case_root(ctx);
    let run_id=outcome.workflow.as_ref().map(|run|run.run_id.clone()).unwrap_or_else(crate::run_store::unique_id);
    if let Err(error) = outcome.persist(&root, &run_id) {
        // 存储故障明确显示；已完成的外部操作不会因此被重放或改写工作流。
        let warning = format!("结构化结果保存失败：{error:#}");
        ctx.wf.push_log(&warning);
        (ctx.emit)(ToolEv::Log(warning.clone()));
        outcome.message.push_str(&format!("\n{warning}"));
    }
    outcome.render()
}

/// 旧模型边界与失败阶段传播保持原样；结构化数据沿同步调用显式传入。
fn dispatch(config: &crate::workflow_config::WorkflowConfig, name: &str, raw_args: &str, ctx: &mut ToolCtx, outcome: &mut ToolOutcome) -> ToolOut {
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

    // 「实时操作 QFLUX 窗口」开启时只允许 GUI 求解；必须在阶段预检前拦截
    if name == "qflux_run" && ctx.cfg.qflux.live_gui {
        return ToolOut {
            ok: false,
            content: "「实时操作 QFLUX 窗口」已开启，已禁止 qflux_run 后台计算；请在 QFLUX GUI 中通过 qflux_execute 完成求解，或由用户在设置页关闭该选项后重试".into(),
        };
    }

    let step_count = ctx.wf.steps.len();
    let prepared=crate::workflow_config::prepare(config,name,&args,ctx,outcome);
    let res = match prepared { Err(error)=>Err(error), Ok(())=>match name {
        "configure" => tool_configure(&args, ctx),
        "get_state" => tool_get_state(ctx),
        "create_case" => tool_create_case(&args, ctx),
        "write_file" => tool_write_file(&args, ctx),
        "write_files" => tool_write_files(&args, ctx),
        "read_file" => tool_read_file(&args, ctx),
        "list_files" => tool_list_files(&args, ctx),
        "run_geometry" => tool_run_geometry(&args, ctx, outcome),
        "run_mesh" => tool_run_mesh(&args, ctx, outcome),
        "case_flow" => crate::flow::assistant(&ctx.wf.case_dir, &args),
        "star_fan_review" if args.as_object().is_some_and(|o| o.is_empty()) => crate::star::fan::assistant_review(&ctx.wf.case_dir),
        "star_fan_review" => Err(anyhow::anyhow!("只读专项工具不接受参数")),
        "star_status" => crate::star::status(&ctx.wf.case_dir, args["job_id"].as_str().unwrap_or_default()),
        "qflux_job" => crate::solver_job::tool(&args,ctx),
        "qflux_run" => tool_qflux_run(&args, ctx, outcome),
        "qflux_validate" => tool_qflux_validate(&args, ctx, outcome),
        "qflux_verify" => tool_qflux_verify(ctx, outcome),
        "qflux_precheck" => crate::precheck::tool(&args, ctx),
        "qflux_diagnose" => crate::diagnosis::tool(&args, ctx),
        "qflux_report" => crate::report::tool(&args, ctx),
        "qflux_sweep" => crate::sweep::tool(&args, ctx),
        "qflux_compare" => crate::compare::tool(&args, ctx),
        "qflux_template" => crate::templates::tool(&args, ctx),
        "run_command" => tool_run_command(&args, ctx),
        "stop_process" => tool_stop(ctx),
        "get_output" => tool_get_output(&args, ctx),
        "search_kb" => tool_search_kb(&args, ctx),
        "read_kb" => tool_read_kb(&args, ctx),
        "read_pdf" => crate::pdf::tool(&args, ctx),
        _ => Err(anyhow::anyhow!("未知工具：{name}")),
    }};

    match res {
        Ok(s) => ToolOut {
            ok: true,
            content: s,
        },
        Err(e) => {
            // 策略拒绝（实时模式路由 / 白名单 / 危险命令）说明这次调用按设计不允许执行，
            // 并非外部程序真的跑失败了：失败结果照常返回给模型，但不把工作流阶段置为
            // 「已失败」，避免一次被拒绝的尝试污染阶段标签与「最近失败」记录。
            let policy = commands::is_policy_reject(&e);
            if !policy
                && matches!(
                    name,
                    "run_command" | "run_geometry" | "run_mesh" | "qflux_run"
                )
            {
                ctx.wf.stage = Stage::Failed;
                if ctx.wf.steps.len() > step_count {
                    if let Some(step) = ctx.wf.steps.last_mut() {
                        step.status = StepStatus::Err;
                    }
                }
                (ctx.emit)(ToolEv::Stage(Stage::Failed.label().into()));
            }
            let mut content = format!("执行失败：{e:#}");
            // A2：求解/回读失败附上诊断候选与证据；只读、不自动重跑。
            if !policy
                && matches!(name, "qflux_run" | "qflux_validate")
                && crate::diagnosis::looks_runtime(&content)
            {
                let root = common::paths::case_root(ctx);
                // 以真实操作阶段落盘（solve/partition/validate 等），不能一律记成工具名。
                let stage = crate::diagnosis::stage_key(
                    args["stage"].as_str().filter(|value| !value.is_empty()).unwrap_or(name),
                );
                if let Some((_, text)) = crate::diagnosis::from_failure(&root, &stage, &ctx.wf.tail(120)) {
                    content.push_str("\n\n");
                    content.push_str(&text);
                }
            }
            ToolOut { ok: false, content }
        }
    }
}
