# qflux-mcp 流程、调用链与数据流说明

> 分析日期：2026-12-07（Asia/Shanghai）  
> 分析基线：当前工作区源码及 `Bin/x64/Release/qfxPyApi` 声明快照  
> 验证边界：源码检查、声明统计、离线复现与部分单元测试；未启动、选择或连接 QFlux GUI 宿主

> **固化说明（2026-12-11）**
>
> - 本文原为本地知识库文档，现随技能与仓库分发；正文保持 2026-12-07 分析原貌。
> - 文内 `../mcp/...`、`../txEditor/...`、`../qfxPyApi/...`、`../qfxLocalControl/...` 等相对链接以 **QFLUX 源码树根目录** 为基准，在技能目录或仓库内不会解析为可点击文件，仅作源码定位线索。
> - 第 13 章引用的 `qflux-mcp-regression-test-guide.md`、`qflux-mcp-reflection-issues-analysis.md` 未随包分发。

## 1. 目的与核心结论

本文说明 AI agent 如何通过 qflux-mcp 发现接口、选择宿主、提交操作，以及请求如何进入 QFlux 模型、结果如何返回。

qflux-mcp 有两条主线：

1. **接口知识流**：Skill 与 `.pyi` 声明让 agent 知道接口用途、名称和参数。
2. **运行控制流**：sidecar 把脚本文本送到 QFlux，宿主执行后返回输出和错误。

两条主线主要依靠 agent 生成的 Python 脚本衔接。sidecar 不会把自然语言需求直接转换为模型操作，也不会把所有 `ICmd*` 声明分别注册成 MCP 工具。

关键边界：

- 标准 MCP 协议止于 `qflux-mcp.exe`；QFlux C++ 宿主接收另一套内部 JSON 协议。
- sidecar 的 Python 和 QFlux 内嵌 Python 是两个独立运行环境。
- `.pyi` 用于接口发现和静态校验，不参与真实命令执行。
- 模型对象留在 QFlux 进程中，agent 获取的是脚本明确输出的数据。
- 会话选择、Python 全局变量、模型和录制状态具有不同生命周期。

本文描述当前实现，不是改造 Spec。文末改进方向尚未实施。

## 2. 分层结构与职责

| 层次 | 主要模块 | 职责 | 主要数据 |
|---|---|---|---|
| 客户端 | AI agent、MCP 客户端 | 理解需求、发现工具、编写脚本、判断结果 | 工具参数、脚本、工具结果 |
| MCP 服务层 | `server.py`、`__main__.py` | stdio 接入、工具和资源注册、会话宿主选择 | MCP JSON-RPC、会话状态 |
| 本地知识层 | `api_catalog.py`、`skill_bundle.py` | 查询声明、读取 Skill | `.pyi`、Markdown、符号记录 |
| 离线脚本层 | `script_tools.py` | AST 校验、保存 Python 文件 | 脚本文本、诊断、文件路径 |
| 宿主管理层 | `launcher.py` | 发现、验证、启动和按所有权结束宿主 | 宿主描述、进程信息、启动记录 |
| 桥接客户端 | `bridge.py` | 本机 TCP 请求与响应处理 | 内部 JSON、鉴权 token |
| C++ 桥接层 | `qfxLocalControl::McpHost` | 监听、鉴权、分派、封装响应 | 内部 JSON、执行器结果 |
| GUI 执行层 | `QfxGuiMcpExecutor` | 把操作投递到 GUI 主线程 | 方法名、参数 JSON、执行结果 |
| Python 与绑定层 | `PythonEngine`、`qfxPyApi` | 执行脚本、Python/C++ 类型转换 | Python 对象、C++ 命令与模型引用 |
| 业务层 | `CMDMANAGER`、`qfxCmd`、模型管理器 | 执行业务、修改模型、发送界面消息 | 命令参数、模型、结果、业务文件 |

```mermaid
flowchart TD
    A["AI agent / MCP 客户端"] <-->|"stdio：MCP JSON-RPC"| B["qflux-mcp.exe / FastMCP"]
    B --> C["Skill 文档与配方"]
    B --> D["ApiCatalog"]
    D --> E["qfxPyApi/*.pyi"]
    B --> F["离线脚本校验与保存"]
    B --> G["launcher：发现、选择、启动"]
    G --> H["宿主描述文件 gui-PID.json"]
    B <-->|"127.0.0.1 TCP：内部 JSON"| I["qfxLocalControl::McpHost"]
    I --> J["QfxGuiMcpExecutor"]
    J -->|"BlockingQueuedConnection"| K["QFlux GUI 主线程"]
    K --> L["PythonEngine"]
    L --> M["qfxPyApi Python 绑定"]
    M --> N["qxcmd：命令"]
    M --> O["qxmod：模型查询"]
    N --> P["CMDMANAGER / CommandStack"]
    P --> Q["qfxCmd 具体命令"]
    Q --> R["模型、结果、文件与界面通知"]
    O --> R
    K --> S["命令脚本录制控制"]
    S --> P
```

## 3. MCP sidecar 启动与工具发现

### 3.1 启动调用链

```text
MCP 客户端启动 qflux-mcp.exe
  → __main__.main()
  → anyio.run(_run_stdio)
  → _stdio_server()
  → mcp._mcp_server.run(...)
  → MCP 初始化、工具枚举、工具调用与资源读取
```

`_stdio_server()` 按行读取 UTF-8 JSON-RPC，使用 MCP SDK 解析为 `SessionMessage`，再将响应序列化到 stdout。

`server.py` 在加载时创建 `FastMCP`，注册工具、资源和 instructions。Skill 目录存在时，instructions 额外提示 agent 读取随包 Skill。

源码入口：[stdio 服务入口](../mcp/qflux_mcp/__main__.py)、[工具与 instructions 注册](../mcp/qflux_mcp/server.py)。

### 3.2 当前工具分组

当前源码通过 `@mcp.tool()` 注册 21 个工具：

| 类别 | 工具 |
|---|---|
| 宿主管理 | `list_qflux_hosts`、`inspect_qflux_hosts`、`ensure_qflux_host`、`stop_qflux_host`、`select_qflux_host`、`get_qflux_host_info` |
| 使用指引 | `get_qfx_automation_guide` |
| Python 执行 | `run_qfx_python`、`reset_qfx_python_context` |
| 命令录制 | `start_qfx_script_recording`、`stop_qfx_script_recording`、`get_qfx_script_recording_state` |
| API 查询 | `list_qfx_api_modules`、`search_qfx_api`、`get_qfx_api_symbol`、`read_qfx_api_declaration`、`read_qfx_api_stub` |
| 离线脚本 | `validate_qfx_script`、`save_qfx_script` |
| Skill 查询 | `get_qflux_skill`、`list_qflux_skill_files` |

`get_qfx_api_symbol` 与 `read_qfx_api_declaration` 当前调用同一个内部声明读取函数。具体的 `ICmd*` 命令不是独立 MCP 工具，agent 需要查询后将调用写入 Python 脚本。

## 4. 宿主发现、选择与启动

### 4.1 宿主描述文件

QFlux 启用本机控制后发布 `gui-<pid>.json`。以下仅展示字段结构：

```json
{
  "host_id": "gui-<pid>",
  "host_type": "gui",
  "pid": 12345,
  "port": 50000,
  "token": "<鉴权令牌>"
}
```

描述文件用于发现端口和鉴权，不保存模型数据。sidecar 展示候选宿主时会遮盖 token。

目录规则需要区分：

- sidecar：`QFLUX_MCP_HOST_DIR` 覆盖，其次 `XDG_STATE_HOME`、Windows `LOCALAPPDATA`，最后用户状态目录。
- C++ 宿主：读取 `XDG_STATE_HOME`、`LOCALAPPDATA` 或 `HOME`，当前不读取 `QFLUX_MCP_HOST_DIR`。

因此，`QFLUX_MCP_HOST_DIR` 不能作为同时控制 sidecar 与 GUI 描述文件目录的配置。

源码入口：[描述文件读取](../mcp/qflux_mcp/bridge.py)、[描述文件发布](../qfxLocalControl/qfxMcpHost.cpp)。

### 4.2 发现与验证

```text
inspect_qflux_hosts()
  → _host_selection_state()
  → launcher.live_hosts(verify=True)
      → discover_hosts()
      → 检查 PID 存活
      → _port_reachable()
      → probe_host()
          → BridgeClient.request("get_host_info", {})
          → 宿主检查 token
  → 检查当前会话中的 QFlux.exe 进程
  → 返回候选宿主、不可用进程与可选操作
```

`live_hosts` 可以清理已退出进程的陈旧描述文件；进程存活但端口尚未就绪时，不等同于进程已退出。

使用流程要求先检查，再让用户选择已有宿主、启动新宿主或离线配置。“已连接 MCP”本身不意味着允许启动或选择 GUI 宿主。

### 4.3 选择已有宿主

```text
select_qflux_host(host_id)
  → 验证候选宿主
  → _selected_host_ids[context.session] = host_id
```

选择结果保存在 sidecar 的会话映射中，不是持久 TCP 连接，也不改变模型。后续在线工具通过 `_selected_client(context)` 查找所选宿主，再为具体请求创建 `BridgeClient`。

### 4.4 启动新宿主

```text
ensure_qflux_host()
  → server 层检查现有宿主和进程
  → 在线程池执行 launcher.ensure_host()
  → 获取启动锁并再次检查
  → _spawn_gui() 启动相邻的 QFlux.exe --lc
  → QFlux 初始化命令、许可证和界面
  → applicationStartup 的 StartLocalControl 阶段
      → 创建 QfxGuiMcpExecutor 与 McpHost
      → 监听 127.0.0.1 随机端口
      → 发布 gui-<pid>.json
  → sidecar 等待描述文件并进行鉴权探测
  → 记录宿主选择与启动所有权
```

需要区分 server 与 launcher 的职责：launcher 内部仍有返回已有宿主的路径；MCP 的 `ensure_qflux_host` 外层会拒绝自动复用，并在启动期间发生宿主状态变化时要求重新选择。

QFlux 是分离进程，不继承 MCP stdio。MCP 客户端断开不等于 QFlux 退出。停止和重启还受当前 sidecar 进程内的启动所有权校验约束。

源码入口：[宿主管理](../mcp/qflux_mcp/launcher.py)、[GUI 启动阶段](../txEditor/Startup/applicationStartup.cpp)。

## 5. 接口知识流

### 5.1 agent 获取接口的路径

```text
Skill 主文档
  → quickstart / 对应配方
  → 判断模块和接口名称
  → 模块列表或关键词搜索
  → 读取命令与参数类声明
  → 生成 Python 脚本
```

Skill 可以通过 `get_qflux_skill()` 或 MCP 资源读取；完整模块声明也可以通过 `qflux://api/{module}` 资源读取。

### 5.2 ApiCatalog 数据流

```text
发布目录中的 .pyi
  → _load_modules()：读取文本、记录模块、计算 SHA256
  → _load_symbols()：解析 class / def
  → ApiSymbol：模块、名称、签名、说明、类型、位置、是否顶层
  → 搜索结果或声明块
  → MCP 工具响应
  → agent 上下文
```

默认声明目录由 sidecar 可执行文件位置推导，`QFLUX_PYAPI_STUB_DIR` 可以覆盖。声明不是从当前所选宿主实时反射得到的。当前 `_api_catalog()` 每次创建新的 `ApiCatalog`，会重新读取并解析声明目录。

源码入口：[声明目录和查询工具](../mcp/qflux_mcp/server.py)、[符号解析和检索](../mcp/qflux_mcp/api_catalog.py)。

### 5.3 当前检索行为

- 在限定名、签名和说明中进行大小写不敏感的连续子串匹配。
- 可按模块过滤；唯一短模块名可以规范化为完整模块名。
- 默认返回 20 条，最多返回 100 条，排序优先考虑顶层符号及名称匹配程度。
- 搜索包含类成员，getter/setter、重载可能形成多条声明记录。
- 没有总匹配数、分页游标或独立的成员过滤参数。
- 声明块读取面向顶层符号；按行读取 stub 单次最多 400 行。

这不是自然语言或语义搜索。中文、多词能否命中，取决于完整查询串是否恰好出现在被检索文本中。

### 5.4 不同事实来源

| 事实 | 来源 | 不能据此证明的事情 |
|---|---|---|
| 流程、经验和示例 | Skill 文档 | 当前安装接口与示例完全一致 |
| 接口名称、签名和说明 | sidecar 所读 `.pyi` | 当前所选宿主具有完全相同的二进制接口 |
| 当前工程、对象和计算结果 | 宿主模型查询 | 未查询对象和其他副作用的状态 |

当前链路未在每次执行前自动绑定 stub 快照、Skill 快照和宿主二进制版本。

## 6. Python 执行与模型调用链

### 6.1 请求进入宿主

```text
run_qfx_python(code)
  → server.run_qfx_python()
  → _selected_client(context)
  → BridgeClient.request("execute_python", {"code": code})
  → 本机 TCP
  → McpHost::HandleClient()：解析、鉴权、分派 method
  → QfxGuiMcpExecutor::Execute()：加锁并保存请求
  → BlockingQueuedConnection 投递到 GUI 主线程
  → executeOnGuiThread()
  → PythonEngine::ExecStringCapture()
```

内部桥接请求示例：

```json
{
  "id": "<内部请求 UUID>",
  "method": "execute_python",
  "params": {
    "code": "<Python 脚本文本>"
  },
  "token": "<宿主鉴权令牌>"
}
```

外层 MCP JSON-RPC 与内部桥接各自有请求标识。`BridgeClient` 检查内部响应 ID，并把内部失败转换为异常。

源码入口：[Python 工具路由](../mcp/qflux_mcp/server.py)、[TCP 客户端](../mcp/qflux_mcp/bridge.py)、[C++ 协议处理](../qfxLocalControl/qfxMcpHost.cpp)、[GUI 执行器](../txEditor/McpExecutor/qfxGuiMcpExecutor.cpp)。

### 6.2 内嵌 Python 执行

```text
PythonEngine::ExecStringCapture()
  → 获取 GIL 和 __main__.__dict__
  → 用 StringIO 替换 sys.stdout / sys.stderr
  → pybind11::exec(code, pyDict)
  → 读取捕获输出并恢复 stdout / stderr
  → 返回成功标记或异常信息
```

脚本在 QFlux 内嵌 Python 中执行，不能假设它使用 sidecar 的 Python 环境或依赖。

`__main__.__dict__` 跨调用保留，变量不是按每次请求创建。`reset_qfx_python_context()` 清空该宿主 Python 主模块字典，不会重新创建模型或重启解释器。

源码入口：[PythonEngine](../qfxPyApi/qfxPythonEngine.cpp)。

### 6.3 命令修改路径

```text
qxcmd.ICmdXXX(...)
  → BindCommandByProperties 注册的绑定函数
  → 创建 C++ 命令对象
  → Python 参数转换并写入命令属性
  → cmd->Initialize()
  → ExecuteBoundCommand()
  → CMDMANAGER->push(command, true)
  → 具体命令 execute()
  → 前提检查、修改模型、数据构建及界面通知
```

绑定支持静态属性元组与 `RuntimeType()` 运行时反射两种路径。运行时反射路径根据字段元数据处理位置参数、关键字参数和属性写入，再进入同一命令执行入口。

业务检查与副作用由具体命令决定，不能假设所有命令都可撤销或有同样的通知行为。

例如 `ICmdSetPostFaceResultScalar::execute()` 检查目标对象和标量，保存旧属性，更新云图变量和显示配置，构建相关数据，再发送 `PostVizInfoPropertyChanged` 消息。

源码入口：[命令绑定](../qfxPyApi/Include/qfxCmdPyBindingUtils.h)、[命令栈声明](../Include/qxCmd/Include/cmdManager.h)、[后处理命令实现](../qfxCmd/ICmdPostMesh.cpp)。

### 6.4 模型查询路径

```text
runtime.getActiveModel()
  → MODELMANAGER 的 Python 引用包装
  → model.regionMng / boundaryMng / scalarMng 等
  → 宿主进程内 C++ 管理器与模型对象
  → 脚本提取字段并 print
```

`getActiveModel()` 不返回跨进程模型快照。Python 包装和 C++ 对象引用都留在宿主，只有明确输出的字段进入响应。

`qxmod` 部分类型也暴露可写属性；“修改优先走 qxcmd”是使用约定，不能将整个 `qxmod` 视为技术上只读的接口。

源码入口：[runtime 模型绑定](../qfxPyApi/qfxModPyBindingRuntime.cpp)、[qfxPyApi 模块定义](../qfxPyApi/qfxApiPyBinding.cpp)。

### 6.5 单次操作时序

```mermaid
sequenceDiagram
    participant A as AI agent
    participant M as MCP sidecar
    participant H as C++ McpHost
    participant G as GUI 主线程
    participant P as PythonEngine
    participant C as 命令与模型
    A->>M: run_qfx_python(code)
    M->>H: execute_python(code) + token
    H->>G: Execute / BlockingQueuedConnection
    G->>P: ExecStringCapture(code)
    P->>C: qxcmd 命令 / qxmod 查询
    C-->>P: 调用结果或异常
    P-->>G: 成功标记、stdout、stderr、error
    G-->>H: 执行器结果
    H-->>M: 内部 JSON 响应
    M-->>A: MCP 工具结果
```

执行后回读可以写在同一脚本中，也可以另发查询请求；当前服务不会自动生成或执行回读。

## 7. 响应与错误数据流

### 7.1 正常响应

GUI executor 生成业务结果，C++ 桥接再包装为：

```json
{
  "id": "<内部请求 UUID>",
  "ok": true,
  "result": {
    "ok": true,
    "stdout": "{\"currentCase\": \"case.qfx\"}\n",
    "stderr": "",
    "error": ""
  }
}
```

`server.py` 取 `response["result"]`，FastMCP 再包装为工具结果返回客户端。

即使脚本使用 `print(json.dumps(...))`，它仍是 `stdout` 字符串中的 JSON 文本。当前服务不会自动将其提升为业务 schema 下的结构化字段。

### 7.2 失败响应

| 层次 | 例子 | 当前传播方式 |
|---|---|---|
| 连接与协议 | 连接失败、鉴权失败、响应 ID 不匹配 | `BridgeClient` 抛异常，交给 MCP 层处理 |
| Python 或命令执行 | Python 异常、命令失败后抛异常 | executor 返回失败，桥接发送外层 `ok=false` 和错误字符串 |
| 业务结果字段 | 录制路径无效等 | 可在桥接成功响应中返回业务 `ok=false`，调用方仍需检查 |

Python 失败时，`ExecStringCapture()` 会捕获已有输出，GUI executor 也会生成结果对象。但是 executor 同时返回失败，`McpHost::HandleClient()` 的失败分支只发送错误字符串，不附带该结果对象。

因此，失败前的部分 `stdout/stderr` 可能在桥接层丢失。脚本中已发生的模型修改也不会因为响应失败自动回滚。

源码入口：[执行结果封装](../txEditor/McpExecutor/qfxGuiMcpExecutor.cpp)、[桥接成功和失败分支](../qfxLocalControl/qfxMcpHost.cpp)。

## 8. 离线脚本与命令录制

### 8.1 离线脚本链

```text
agent 生成 Python
  → validate_qfx_script()
      → ast.parse()
      → 检查导入模块和顶层符号
      → 根据 stub 签名近似检查参数
      → 返回 errors / warnings / summary
  → save_qfx_script()
      → 再次校验
      → 添加说明、时间及部分 API 哈希
      → 保存 .py 并返回路径
```

默认保存到用户的 `Documents/QFluxScripts`；没有 Documents 时回退到用户目录下的 `QFluxScripts`。可通过 `QFLUX_MCP_SCRIPT_DIR` 覆盖。

离线校验不能验证真实对象是否存在、标量 ID 是否正确、当前工程是否满足业务前提。部分参数问题只产生 warning，`ok=true` 不等于能够在宿主成功执行。

`run_qfx_python()` 不自动调用离线校验器。先读声明、先查询模型、每次单项操作和修改后回读，主要由 instructions 与 Skill 约束，尚未形成服务端强制状态机。

源码入口：[离线校验与保存](../mcp/qflux_mcp/script_tools.py)。

### 8.2 命令脚本录制链

```text
start / stop / get_qfx_script_recording_state
  → BridgeClient
  → McpHost
  → QfxGuiMcpExecutor
  → GUI 主线程上的 ExecuteQfxScriptRecordingRequest()
  → CMDMANAGER 录制状态与录制器
```

该路径不经过 PythonEngine。工具与内部方法对应如下：

| MCP 工具 | 内部 method |
|---|---|
| `start_qfx_script_recording` | `start_script_recording` |
| `stop_qfx_script_recording` | `stop_script_recording` |
| `get_qfx_script_recording_state` | `get_script_recording_state` |

开始录制要求不存在的绝对普通文件路径，并检查父目录、当前录制状态等，避免覆盖文件或打断已有录制。

响应包含 `ok`、`recording`、`output_path`、`last_error`、`error`。命令执行成功与录制成功是两个状态，不能互相替代。

录制使用宿主全局命令栈状态，停止工具也会影响 GUI 开启的录制。它不是会话隔离的录制器，也不同于 `save_qfx_script()` 保存 agent 生成的 Python。

源码入口：[录制控制](../txEditor/McpExecutor/qfxScriptRecording.cpp)。

## 9. 状态、线程与生命周期

| 状态或资源 | 所在位置 | 隔离与生命周期 |
|---|---|---|
| 已选宿主 | sidecar `_selected_host_ids` | 按 MCP session 区分，sidecar 重启后不保留 |
| 启动所有权 | sidecar `_launched_hosts` | 属于当前 sidecar 进程，以 PID、创建时间、token 等校验 |
| TCP 连接 | `BridgeClient.request()` | 每次请求建立，宿主选择不维持长连接 |
| Python 主模块变量 | QFlux `__main__.__dict__` | 同一宿主共享，跨脚本保留 |
| 模型与当前工程 | QFlux 进程 | 同一宿主的操作访问同一套宿主状态 |
| 录制状态 | 宿主 `CMDMANAGER` | 宿主全局，与 GUI 共享 |
| API 声明 | sidecar 所读目录 | 不随宿主选择自动切换，不等于宿主内存 |

C++ `AcceptLoop()` 同步接收连接并逐个执行 `HandleClient()`，没有为每个请求启动独立工作线程。GUI executor 又通过 `BlockingQueuedConnection` 等待主线程。

由当前实现可推导：

- 一个长脚本会占用该宿主的桥接处理链，后续请求需要等待。
- GUI 主线程内的耗时 Python 可能影响界面响应，具体取决于被调业务实现。
- `BridgeClient` 默认 socket 超时为 15 秒，当前桥接没有请求级通用取消机制。
- 客户端超时不代表宿主停止执行，直接重试可能重复修改。
- 一次脚本包含多个写操作时，后续失败不代表前面的修改被撤销。

以上并发、超时后果属于静态分析推论，本轮未进行真实 GUI 压力或超时验证。

## 10. 当前问题与数据流影响

### 10.1 声明链路丢失具体参数签名

2026-12-07 的当前快照统计：

| 指标 | 数量 |
|---|---:|
| MCP 注册工具 | 21 |
| `.pyi` 模块 | 21 |
| ApiCatalog 声明节点 | 10,505 |
| 顶层声明节点 | 1,064 |
| `qxcmd` 顶层 `ICmd*` 函数声明节点 | 270 |
| 其中含 `*args, **kwargs` 的节点 | 269 |

以上按解析节点统计，不等同于去重后的业务能力数量；getter/setter、重载等可能形成多条记录。

当前例如：

```python
# 仅展示声明，不是可直接执行的调用示例。
def ICmdOpenCase(*args, **kwargs) -> None:
    ...
```

运行时 `BindRuntimeCommand` 仍根据元数据验证参数，但 agent 和校验器从 `.pyi` 获取不到完整类型化签名。

已离线复现：下列两种调用分别校验时，都得到 `ok=true`、零警告。

```python
# 错误输入复现样本：不要在真实宿主执行。
from qfxPyApi import qxcmd
qxcmd.ICmdOpenCase()
qxcmd.ICmdOpenCase(NonexistentParameter=123)
```

这会将参数契约问题推迟到真实宿主运行阶段。应检查反射绑定向 stub 生成器提供签名的链路，而不只是搜索展示。

相关入口：[命令绑定](../qfxPyApi/Include/qfxCmdPyBindingUtils.h)、[发布声明](../Bin/x64/Release/qfxPyApi/qxcmd.pyi)、[声明同步脚本](../scripts/sync_qfxPyApi_stubs.py)。

### 10.2 版本与状态边界

- **版本未自动绑定**：查询使用 sidecar 所读目录，执行使用所选宿主，Skill 示例又可独立更新。不能只凭模块 SHA256 判断整条链兼容。
- **会话隔离有限**：选择按 session 区分，但 Python 变量、模型和录制状态按宿主共享。
- **失败上下文不完整**：Python 失败可能丢失已有输出，链路没有统一事务或自动回滚；错误或超时后应先回读状态。

### 10.3 宿主信息不是当前案例摘要

`get_qflux_host_info()` 转发 `get_host_info`；C++ 直接返回启动时保存的 `metadataJson`。当前 GUI 启动时主要写入 `host_type`、`control_enabled`。

虽然工具说明提及当前案例摘要，但该实现没有实时查询模型。当前工程和结果应通过 `runtime.getActiveModel()` 获取。

### 10.4 结构化 RPC 未接入当前源码主线

当前工作区 `server.py` 未注册 `run_qfx_rpc`，GUI executor 中也未发现 `command.list`、`schema.describe` 分派。

会话中外部暴露的 `testProtocol` 工具，不能直接视为这份源码主线已实现的能力。分析实验版本时，需要另行确定其源码、发布目录和宿主实现。

## 11. 验证记录与范围

### 11.1 已完成检查

- 交叉核对 sidecar、桥接、GUI executor、PythonEngine、命令绑定及模型查询源码。
- 用 AST 核对工具数量及在线工具的内部 method 路由。
- 用 `ApiCatalog` 统计当前发布声明与泛化签名数量。
- 用 `validate_script()` 离线复现缺参、未知关键字未告警的问题。
- 运行下列五个测试模块，共 47 项：39 项通过、8 项失败。

| 模块 | 用途 |
|---|---|
| `test_api_catalog` | 搜索、声明、接口与配方一致性 |
| `test_gen_api_index` | API 索引生成器 |
| `test_script_tools` | 离线脚本校验与保存 |
| `test_skill_bundle` | Skill 读取与路径边界 |
| `test_stub_binding_docs` | 声明与绑定说明 |

8 项失败中，7 项涉及发布 stub 不再包含测试期待的具体参数签名；另 1 项是流线相关测试中的源码形态断言与当前源码不匹配。后一项不能直接证明真实界面行为有误。

### 11.2 测试复现命令

在仓库根目录使用相应 Python 环境执行，可运行同一组测试：

```powershell
$env:PYTHONIOENCODING = 'utf-8'
python -c "import sys,unittest; sys.path.insert(0,'mcp/tests'); names=['test_api_catalog','test_gen_api_index','test_script_tools','test_skill_bundle','test_stub_binding_docs']; suite=unittest.TestSuite(unittest.defaultTestLoader.loadTestsFromName(n) for n in names); result=unittest.TextTestRunner(verbosity=1).run(suite); sys.exit(not result.wasSuccessful())"
```

数量与结果是分析时快照；源码、stub 或测试更新后应重新执行。

### 11.3 未覆盖范围

- 当前执行 Python 缺少 `anyio` 和 MCP SDK，未运行依赖它们的服务层测试。
- 未重新构建或核验当前部署的 `qflux-mcp.exe` 与源码是否一致。
- 未启动、选择或连接真实宿主。
- 未进行模型写入、界面联动、长任务超时、取消或多会话并发测试。
- 未验证外部 `testProtocol` 工具对应的实验实现。

因此，本文是源码与离线证据支持的流程分析，不是端到端功能验收报告。

## 12. 后续改进方向

按当前证据，建议依次关注：

1. 恢复反射绑定到 `.pyi` 的参数名、参数类型和返回类型，补充防退化测试。
2. 在发布与连接阶段明确 sidecar、stub、Skill 和宿主的版本对应关系。
3. 统一失败响应，保留错误上下文及失败前输出。
4. 为长操作明确超时、状态查询与取消语义，避免将连接超时当成操作失败。
5. 明确同一宿主下多会话的共享状态与上下文重置边界。
6. 改善检索的顶层/成员过滤、重复属性展示、结果数量与分页信息。

以上方向尚未实施。需要改造时，应先界定兼容范围、责任模块、错误语义和验收标准，再形成单独 Spec。

## 13. 源码与文档导航

| 内容 | 文件及主要符号 |
|---|---|
| MCP 传输入口 | [__main__.py](../mcp/qflux_mcp/__main__.py)：`_stdio_server`、`_run_stdio` |
| 工具与会话路由 | [server.py](../mcp/qflux_mcp/server.py)：`_selected_client`、`run_qfx_python` |
| 宿主管理 | [launcher.py](../mcp/qflux_mcp/launcher.py)：`live_hosts`、`ensure_host`、`stop_host` |
| 桥接客户端 | [bridge.py](../mcp/qflux_mcp/bridge.py)：`HostDescriptor`、`BridgeClient.request` |
| API 检索 | [api_catalog.py](../mcp/qflux_mcp/api_catalog.py)：`ApiCatalog` |
| Skill 发布 | [skill_bundle.py](../mcp/qflux_mcp/skill_bundle.py) |
| 离线脚本 | [script_tools.py](../mcp/qflux_mcp/script_tools.py)：`validate_script`、`save_script` |
| C++ 桥接 | [qfxMcpHost.cpp](../qfxLocalControl/qfxMcpHost.cpp)：`McpHost::Impl` |
| GUI 宿主启动 | [applicationStartup.cpp](../txEditor/Startup/applicationStartup.cpp)：`StartLocalControl` 阶段 |
| GUI 线程执行 | [qfxGuiMcpExecutor.cpp](../txEditor/McpExecutor/qfxGuiMcpExecutor.cpp)：`Execute`、`executeOnGuiThread` |
| 命令录制 | [qfxScriptRecording.cpp](../txEditor/McpExecutor/qfxScriptRecording.cpp)：`ExecuteQfxScriptRecordingRequest` |
| Python 执行 | [qfxPythonEngine.cpp](../qfxPyApi/qfxPythonEngine.cpp)：`ExecStringCapture`、`ResetGlobals` |
| 命令绑定 | [qfxCmdPyBindingUtils.h](../qfxPyApi/Include/qfxCmdPyBindingUtils.h)：`BindRuntimeCommand`、`ExecuteBoundCommand` |
| 模型查询 | [qfxModPyBindingRuntime.cpp](../qfxPyApi/qfxModPyBindingRuntime.cpp)：`getActiveModel` |
| 使用和部署 | [mcp/README.md](../mcp/README.md) |
| 回归验收 | [qflux-mcp 回归测试指南](qflux-mcp-regression-test-guide.md) |
| 反射分析 | [qflux-mcp 反射问题分析](qflux-mcp-reflection-issues-analysis.md) |
