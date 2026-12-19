# QFLUX MCP 与 Python 脚本说明书

适用于 QFLUX Agent v0.1.68。以下名称以本次 Windows 安装的服务工具表和 Python 声明为准，其他版本先查本机。示例中的调用名是 MCP 工具名，不是 PowerShell 命令；在 Agent 内部，工具名带 `mcp__qflux-mcp__` 前缀。

## 1. 先区分三个入口

| 入口 | 负责什么 | 不代表什么 |
|---|---|---|
| `qflux-mcp/qflux-mcp.exe` | stdio 服务，提供文档查询、脚本校验、宿主选择和执行 | MCP 握手成功不表示 GUI 已启动或已选中 |
| `qflux-skill/SKILL.md` 与 `references/` | 厂商的脚本说明书、操作顺序和常见问题 | 文档中的对象名称和编号不能直接套用到新工程 |
| `qfxPyApi/qxcmd.pyi` 与 `qfxPyApi/qxmod/*.pyi` | 当前安装版本的命令、参数类型、属性声明 | 声明存在不等于运行时属性已经初始化 |

在 Agent 设置中选择包含这三个目录的 **安装根目录**。自动关联逻辑见 [mcp.rs](../../src/mcp.rs)。不要把 MCP 可执行文件当作 GUI 宿主，也不要把 `pyQFlux.exe` 当作一般 Python 解释器。

本机安装目录示例（只列出文件）：

```powershell
$root = 'C:\Program Files\TenFong\TenFong\TF-QFLUX'
Get-ChildItem -LiteralPath "$root\qflux-skill\references" -Filter *.md
Select-String -LiteralPath "$root\qfxPyApi\qxcmd.pyi" -Pattern 'def ICmdOpenCase|def ICmdStartSolver'
```

## 2. 根据目的选路径

- **只查文档或准备脚本**：无需打开工程，也不需要启动 GUI。
- **操作正在打开的工程**：用实时模式。先检查宿主，再选定窗口，回读工程路径和区域；如果与目标不符就停下。不要在另一个进程里修改当前工程的副本后，把它当作窗口中的操作。
- **独立计算**：关闭实时模式，使用 `qflux_run`。QFX 建立和回读可以在独立 Python 进程中完成。脚本生成设置与实际启动求解是两件事。
- **检查结果**：`qflux_verify` 不启动求解。它会启动独立回读进程，核对当前 QFX、DAT、残差和场变量。截图或残差单独达标不能替代读场。

### 阶段衔接

- Agent 自带 `freecad-gmsh-qflux/references/qflux-handoff.md` 用 `read_file` 加本地技能实际路径读取；MCP 的 `get_qflux_skill` 查的是 TF-QFLUX 安装目录的另一套文档。
- GUI 求解后可能更新原 QFX。只有原工程路径、网格、setup、成功日志和当前末场相符时，才依据写回证据引导核验，不重复提交。单区固定动作的四个边界监测量和四个残差齐备、步号与末场一致时，`qflux_verify` 附带摘要；缺证据不补零。切片图已导出时，按需求调用 `qflux_report`，独立复现卡用 `card_only=true`。

实时 GUI 模式下，优先读取工具回执末尾由 Agent 生成的 **下一步**，无需先查目录、读手册或重复调用 `get_state`。示例：

```json
{"tool":"qflux_validate","args":{"input":"02_mesh/pipe.cgns","expected":"02_mesh/pipe.expected.json"},"when":"独立验收，不用自编回读脚本"}
```

- `tool` 是工具名，`args` 是它的参数；不要把整个建议包当作参数。`need` 列出缺项，例如 MSH 没有坐标单位时要按实际输入补 `--units m` 或 `--units mm`。`when` 须与用户目标、当前窗口和工况相符；`hold` 表示停止并核对原因。无可靠唯一候选时可不返回建议。
- 只把已知的 `density_kg_m3`、`viscosity_pa_s`、`speed_m_s`、`gauge_pa` 随 `init_project` 传入。草稿保留它们供下一步使用，表压 0 不会被当成空值。以用户最新要求为准，暂存不代表已经写入求解器。
- 保存后独立回读 QFX，核对目标窗口并打开或复用，再做预检。仅用户明确要求首次求解且当前已验收工程空闲才提交。遇到旧任务先查状态；提交、成功码和收敛验收是三件不同的事。重试原操作沿用原 `operation_id`，不要拿新建议的编号重投。
- 本轮中断后按磁盘证据重新推导，不保存待执行队列。网格变化、清单变化、重复候选、尺寸相差千倍、原窗口与草稿不符等情况先复验或核对，不凭进度条推断完成。

### 固定动作

### 新建单区层流工程（v0.1.67）

以下是四个 **Agent 的 qflux_execute 动作**，不是新增的厂商 MCP 方法。适用于新建、单区、单入口/单出口/单壁面、稳态不可压、等温恒物性液体层流，无运动、重力和耦合接口。不能用于已加载网格、已有结果、多区、传热或湍流工程。旧工程仍可使用下表中的原有动作。

在实时模式下，先按正常流程完成几何及网格阶段。将 CGNS 放在案例的 `02_mesh` 中，用本版 `qflux_validate` 验收（例如 `{"input":"02_mesh/pipe.cgns","expected":"02_mesh/pipe.expected.json"}`）。确认为新案例及空白 GUI 后，以下每行是一次独立的 `qflux_execute` 调用，收到成功回执后再继续：

```jsonl
{"action":"init_project","input":"02_mesh/pipe.cgns","cores":2,"max_iterations":300,"residual_limit":1e-6,"operation_id":"pipe_init"}
{"action":"set_material","density_kg_m3":997,"viscosity_pa_s":0.00089,"operation_id":"pipe_water"}
{"action":"convert_boundary","speed_m_s":0.01,"gauge_pa":0,"operation_id":"pipe_bc"}
{"action":"save_project","operation_id":"pipe_save"}
```

- 对于几何已通过、没有 setup 的新工程，独立验收当前 `02_mesh` 内单区、三边界、无运动与接口的米制 CGNS 后才恢复网格标志。更新几何或网格输入使验收失效时，先确认物理域一致，再用当前网格和配套清单重新验收。已存在 setup 时仍按其绑定校验。
- FreeCAD 的 STEP 包围盒按 mm 回读，QFLUX 的单区包围盒按 m 回读。最新一轮有效 STEP 的三轴尺寸全部相差约 1,000 倍（相对容差 2%）时，阻止初始化并提示复核。仅凭无单位 MSH 不判错；这项检查不能替代完整几何匹配。
- `init_project` 校验来源路径、SHA-256、尺寸、体单元数、节点数、边界及分区。内含导入，不再先调用 `import_mesh`。默认边界名为 `inlet`、`outlet`、`Wall`；其他命名用 `inlet`、`outlet`、`wall` 三个参数显式对应。默认 1 核、300 步、连续性和动量阈值 1e-6。
- `set_material` 要求正的密度和动力黏度（不是运动黏度）。仅设置等温液体；温度和参考压力从实际工程回读，热物性不用于传热计算。
- `convert_boundary` 同时设置法向速度入口、表压出口和无滑移壁面，允许将网格导入后的总压入口转为速度入口；回读验证类型、值和单位。不同于仅修改已有常量值的 `set_boundary`。
- `save_project` 配置残差、质量流量与面积平均静压监测、并行核数、最大步数和输出路径，写入与网格同名的 `03_project/pipe.qfx`、`03_project/pipe.setup.json`。边界监测器记录在 `boundary_monitors`，不冒充单独圆形检测面或已取得的测量值。
- 前三步在 `00_agent/gui-project.json` 留下草稿并返回 `next` 和 `required`，不代表工程已保存。切换宿主、网格变化、已有目标或求解器忙时不继续写入。相同请求重试沿用原 `operation_id`；若已失败，先检查回执和 GUI 中的实际状态，不要换编号盲目重试。
- 保存后在独立进程用 `qflux_validate` 的 `input=03_project/pipe.qfx` 和原始 `expected` 验证，再运行 `qflux_precheck`。上述四个动作均不启动求解。工具遇到已选中且状态核验通过的 GUI 时，直接返回 host_id，不向侧车重复发送 ensure 或 select。

### 已有工程与其他固定动作

使用 `qflux_execute`，而非把动作名交给厂商 MCP。仅限实时 GUI 和当前案例。以下是各自独立的参数示例，不是可以盲目顺序执行的脚本。先确认工程与用户要求，已有检查结果时不重复查询。

| 目的 | 参数 | 条件与回执 |
|---|---|---|
| 检查窗口 | `{"action":"inspect"}` | 返回 PID、当前 QFX/DAT、网格和边界数量、边界类型、标量与任务状态；大工程仅预览前 24 个区、48 个边界及 32 个标量 |
| 导入网格 | `{"action":"import_mesh","operation_id":"mesh_01"}` | 空白窗口；读取最新 setup 的 `mesh.source_cgns`、`sha256`、`cells`，校验来源和导入后单元数。不会创建物理设置 |
| 打开工程 | `{"action":"open_project","operation_id":"open_01"}` | 按 setup 的 `files.QFlux` 打开 `03_project` 中已保存的 QFX；已有相同工程则复用，不覆盖其他工程或未保存网格 |
| 修改边界 | `{"action":"set_boundary","boundary":"inlet","speed_m_s":0.01,"operation_id":"in_01"}` | 仅修改已有的常量法向速度入口。出口用 `"boundary":"outlet","gauge_pa":0`，二选一。回读不一致时尝试恢复。**仅改内存**，按用户要求另存工程、同步 setup、重新验证和预检 |
| 首次求解 | `{"action":"start_solver","operation_id":"solve_01"}` | 验证 CGNS、保存并核对工程、通过预检后，确认需要计算再提交一次。不覆盖旧任务、不续算；提交不等于完成 |
| 查进度 | `{"action":"solver_status"}` | 最近任务状态可能来自之前的工程。检查 `project`、`current_result` 和本次日志，等待完成后用 `qflux_verify` 独立读场 |
| 导出截面 | `{"action":"export_slice","operation_id":"mid_z_01","axis":"z"}` | 当前窗口已载入核验通过的末场。`axis` 可选 x/y/z，`position_m` 默认为该轴包围盒中点，`field` 为 speed、pressure 或 both（默认）。仅从已打开的后处理窗口直接导出 PNG，激活唯一的 Residual 窗口、导出曲线再切回后处理窗口。原图内容须通过像素验收，缺图不重画 |

- `inspect`、`solver_status` 不带编号。其余动作要求 1–96 位字母、数字、下划线或短横线组成的 `operation_id`。状态不明先查看 `00_agent/gui_operations/op-编号.json`；同一操作不要换编号重复发送。新操作使用新编号。
- 默认双图输出位置为 `04_results/slices/mid_z_01/speed.png`、`pressure.png`，分辨率 1600 × 850。单次返回两张图的变量、范围、采样点数、文件摘要与同一 DAT 摘要。
- 固定动作尚未覆盖新建材料、改变边界类型或另存工程。确需补充时先查本机声明，再用 `code` 或 `script`，不得与 `action` 混传。

## 3. 工具速查

本次服务握手名称为 QFlux Local Control，工具表共 18 项。不同版本以 `tools/list` 的参数声明为准。

| 类别 | 工具及用途 |
|---|---|
| 探测 | `inspect_qflux_hosts` 检查可控宿主、不可控进程和是否能启动；`list_qflux_hosts` 列出宿主 |
| 绑定 | `select_qflux_host` 接收明确的 host_id；`get_qflux_host_info` 核对当前宿主 |
| 生命周期 | `ensure_qflux_host` 申请启动；`stop_qflux_host` 停止本侧车拥有的宿主。不可代替用户关闭有未保存内容的窗口 |
| 文档 | `get_qfx_automation_guide`、`list_qflux_skill_files`、`get_qflux_skill` |
| 声明 | `list_qfx_api_modules`、`search_qfx_api`、`get_qfx_api_symbol`、`read_qfx_api_declaration`、`read_qfx_api_stub` |
| 离线脚本 | `validate_qfx_script` 静态校验；`save_qfx_script` 保存脚本，不等于执行 |
| 已选宿主 | `run_qfx_python` 执行单段代码；`reset_qfx_python_context` 清理脚本上下文，不撤销工程修改 |

### 索引核对

在 Agent 内通过本地 `qflux-mcp` 请求 `get_qflux_skill`，参数为 `{"path":"references/04-api-index.md","max_bytes":32768}`。Agent 读取实时 `list_qfx_api_modules`，与该侧车同一安装目录的 `qfxPyApi/*.pyi` 逐项核对（去除 UTF-8 BOM，换行统一为 LF，比较行数与完整 SHA-256）。

- `source=bundled_verified`：随包模块快照匹配。`source=live_verified`：随包快照已旧或缺失，已用核验通过的声明重建。`stale_bundled_modules` 记录原始差异，不是重建后仍有错误。`verified_modules` 是实际核验数。
- `cache_updated=true` 表示完整用户副本可用，默认位置为 `%APPDATA%\QFluxAgent\qflux-api\04-api-index.md`。每次查索引都重验；不更改 Program Files，也不改变其他 MCP 客户端直接读取的原文件。
- 模型收到的是模块表和按前缀分组的命令导航，避免长文被对话截断。`truncated` 针对该导航；`size` 是完整索引字节数。查参数仍需读实时声明。若 MCP 与本机声明不一致，核对 Agent 设置中的安装目录和侧车路径，重连后再查，不能退回过期摘要。

### 正确读取声明

Agent 会为常用短名补齐前缀。直接调用原生 MCP 时，本次实测短模块名 `qxcmd` 会报“未找到指定的 QFlux Python API 模块”。先调用 `list_qfx_api_modules`，使用返回的完整模块名。以下是两个独立的 MCP 工具请求示例：

```json
{"name":"read_qfx_api_declaration","arguments":{"module":"qfxPyApi.qxcmd","symbol":"ICmdStartSolver"}}
```

```json
{"name":"get_qflux_skill","arguments":{"path":"references/03-solver-recipes.md","max_bytes":32768}}
```

若返回 `truncated=true`，增大读取上限或按模块查声明。判断脚本通过时，既检查 MCP 层是否报错，也检查实际结果 `ok` 和 `errors`。本次无效命令反例的协议请求成功，但业务字段为 `ok=false`。

### 只读脚本

将以下代码作为 `validate_qfx_script` 的 `code` 参数。确认宿主后才交给 `run_qfx_python`。这是宿主内脚本，不会主动建模或启动求解。

```python
import json
from qfxPyApi.qxmod import runtime

# 只读取当前工程的网格区与边界数量，不保存模型。
m = runtime.getActiveModel()
print(json.dumps({"zones": len(m.qxZoneMng), "boundaries": len(m.boundaryMng)}, ensure_ascii=False))
```

## 4. 官方文档阅读顺序

| 安装目录下的相对路径 | 重点 |
|---|---|
| `qflux-skill/references/00-quickstart.md` | 高频命令、如何定位类型和参数 |
| `qflux-skill/references/01-workflow.md` | 宿主选择、执行、回读和异常状态 |
| `qflux-skill/references/02-post-recipes.md` | R2 创建切片；R3 切换变量；R11 曲线窗口导出；R12 后处理窗口导出 |
| `qflux-skill/references/03-solver-recipes.md` | R1–R4 边界、材料和区域；R5 打开 QFX/DAT；R6 监控；R7 导网格；R8 启动求解 |
| `qflux-skill/references/04-api-index.md` | 索引和类型名。最终签名以本机 .pyi 为准 |
| `qflux-skill/references/05-pitfalls.md` | 自动命名、单位、空字段、模态错误与渲染更新 |

## 5. 方管案例：可复用的检查顺序

1. **几何与网格**：核对 STEP 的毫米尺寸和网格的米制包围盒。核对入口、出口、壁面的名称、面数与归属。方管为 `inlet`、`outlet`、`Wall`。
2. **物理设置**：导入 CGNS 后设置材料、层流、速度入口、压力出口、壁面和进出口监测。用命令提交；物性对象不允许整体替换时按声明设置子属性。
3. **保存并独立读回**：本次安装创建的边界字段可能为 None。可导出本案例设置 JSON，在副本中按边界名定位实际结构，核对单位和类型后修改常量，再导入、重新导出、逐项比较。不要把其他版本的字段名当作当前模型的结构。
4. **生成预检证据**：在 `03_project` 写入真实 `*.setup.json`，来源包括 CGNS 路径和 SHA256、单元统计、物性、边界、核数及模型。层流明确写 `physics.turbulence = "Laminar"`；不填虚构 k/ε。`qflux_precheck` 调用参数可为 `{"stage":"solve"}`；从 `00_agent/precheck/latest.json` 读取 `gate.passed`、`gate.blockers` 与 `gate.waived`。
5. **求解**：离线顺序为 preprocess → partition → solve → recombine。实时模式下，GUI 接收启动请求不代表求解完成。不要并行向同一工程重复提交。
6. **末场**：只读非零迭代 DAT，核对最新运行、QFX 来源、逐方程残差、质量守恒与监测稳定性。v0.1.61 内置检查支持单区 ASCII 及本机导出的 appended Base64 + zlib VTU；每个网格区单独导出。没有可用回读证据时，求解和后处理不得标记完成。
7. **后处理**：给切片显式命名，核对平面位置、标量编号和单位，切换变量后重建场。中截面云图保留界面色标；压差用原生监测值，不用色标极差。报告仅接受最新完成操作中与 QFX、末场、图片路径和 SHA-256 一致的原生 PNG，不使用离屏导出或从监测数据重绘。用 `qflux_report` 一次导出离线报告及同名 `.card.json`；仅需 `00_agent/repro/card.json` 时传 `{"card_only":true}`。图表采用 TF-QFLUX 默认多色残差线，验图会拒绝透明、纯背景或中部没有可识别彩色轨迹的图片，不适用于自定义黑白曲线。后处理检查脚本放入 `04_results/`，不要改动已验收输入。

## 6. 区分宿主缺失、权限与命令拦截

| 现象 | 首先检查 |
|---|---|
| `qflux_executable_missing` | 安装包可能仅有 `TF-QFLUX.exe`。在 Agent 设置中选择实际入口；[宿主解析](../../src/agent/host.rs)支持这一名称和 `--lc`，无需复制 EXE。以注册状态为准，不能仅看进程。 |
| GUI 运行但宿主列表为空 | 先检查是否开启本地控制、是否有许可证或模态对话框。不要重复启动，也不要关闭别人的窗口。 |
| `os error 232` | 先检查侧车管道与连接，区分进程退出和 GUI 正忙。 |
| 运行时找不到 `__file__` / `pyexpat` | 优先用当前版本内置校验器。它由 Agent 传入本次请求路径，并能在精简 Python 环境解析本机导出格式。 |
| `blocked by policy` | 启动请求可能在进入 Windows 前被执行环境拒绝。与软件报错、UAC 取消是不同层次。 |
| 需要手工执行管理员操作 | Windows 设置页 → 环境诊断 → 打开管理员 PowerShell。核对路径并由本人确认，系统按 UAC 策略处理。仅该独立窗口拥有管理员权限；不向模型开放、不自动输入命令。 |

## 7. v0.1.63 实时 GUI 验收顺序

1. 在新的案例下保存唯一 QFX，路径为 `03_project/model.qfx`，同时写入 setup 的 `files.QFlux`。求解输出目录设为 `03_project`，不与 CLI 的 active_run 或 core 混用。
2. 通过独立回读确认工程正确。实测直接从网格导入状态启动曾使宿主掉线；确认已保存且没有待保留的内存编辑时，用 `ICmdOpenCaseParameter.onlyLoadCase=True` 重开该工程，复核当前路径、网格和边界。
3. 预检通过后，用带唯一 operation_id 的 `qflux_execute` 单独提交 `qxcmd.ICmdStartSolver(True, 1)`。只在新工程或确定需要重算时选择 1。不要在轮询中重复提交。
4. 核对 `getSolverRunStatus()` 和活动结果路径。窗口消失时暂停，检查已有日志和 DAT，不能把新窗口当作原工程。结果只认当前工程的 `model_data/solver.log`、`model_data/tmp/model.memory`、`model_data/monitor` 和非零迭代 DAT。调用 `qflux_verify` 后再出图。
5. 原生界面导出走 R12：切片 → 切换标量 → buildField → 确认相机、显隐与色带 → ICmdExportPostImage。验证 PNG 非空，且载入的结果与独立验收 DAT 一致。[本次验证](../README.md#v0163)。
