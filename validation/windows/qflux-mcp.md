# QFLUX MCP 与 Python 脚本说明书

适用于 QFLUX Agent v0.1.63。以下名称以本次 Windows 安装的服务工具表和 Python 声明为准，其他版本先查本机。示例中的调用名是 MCP 工具名，不是 PowerShell 命令；在 Agent 内部，工具名带 `mcp__qflux-mcp__` 前缀。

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

### 正确读取声明

本次实测短模块名 `qxcmd` 会报“未找到指定的 QFlux Python API 模块”。先调用 `list_qfx_api_modules`，使用返回的完整模块名。以下是两个独立的 MCP 工具请求示例：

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
| `qflux-skill/references/02-post-recipes.md` | R2 创建切片；R3 切换变量；R9 离屏输出；R10–R12 曲线及窗口导出 |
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
7. **后处理**：给切片显式命名，核对平面位置、标量编号和单位，切换变量后重建场。中截面云图使用切片范围；压差用原生监测值，不用色标极差。用 `qflux_report` 生成离线报告，`{"card_only":true}` 另存复现卡。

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
