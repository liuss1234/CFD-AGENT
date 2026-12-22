# qflux-agent 模块依赖与调用关系清单

> 当前版本：v0.1.70；下表行数基准：v0.1.69（按源码过滤空行）　｜　统计口径：`src/**/*.rs`，行数为非空行
> 生成方式：扫描全部 `mod` 声明与 `use crate::` 依赖，并抽取关键函数调用点核对
>
> 下列统计为 v0.1.69 基线快照。v0.1.70 新增 `src/pipeline/`（目录、离线预检、标准接口与本机 TF-QFLUX 适配器）及 `src/agent/pipe_live.rs`（显式启用的真机回归），未计入基线。详见[扩展架构](docs/architecture.md)。

---

## 一、总体规模

| 指标 | 数值 |
|---|---|
| Rust 源文件 | 116 个（含测试文件） |
| 非空代码行 | 53,724 |
| 顶层模块 | 43 个（main.rs 声明） |
| 对外工具 | 27 个（`tools::defs()`；`qflux_job` 7 个、`qflux_execute` 11 个固定动作） |
| 界面视图 | 6 个（Chat / Workbench / Plans / History / Results / Settings） |
| 工作流阶段 | 4 个（几何 → 网格 → 求解 → 后处理） |

技术栈：Rust + eframe/egui 0.31（Glow 渲染）+ serde + anyhow + std::process。主界面与 Agent 通过线程、通道通信；模型网络传输使用 Tokio。

---

## 二、分层结构

```
┌──────────────────────────────────────────────────────────┐
│  入口层    main.rs                                        │
│            参数解析 / 配置装配 / harness 接线 / 窗口启动    │
└───────────────┬──────────────────────────────────────────┘
                │
    ┌───────────┴────────────┐
    ▼                        ▼
┌─────────────────┐   ┌─────────────────────────────────────┐
│ 界面层 ui/       │   │ 智能体层 agent.rs                    │
│ App 状态与渲染   │◄─►│ 独立线程，AgentCmd / AgentEv 双向通道 │
│ 6 视图 + 控件库  │   │ turn 主循环 / 工具调度 / 宿主闸门     │
└────────┬────────┘   └───────┬─────────────┬───────────────┘
         │                    │             │
         │              ┌─────▼─────┐  ┌────▼──────┐
         │              │ llm/      │  │ mcp.rs    │
         │              │ 模型调用   │  │ 宿主 MCP   │
         │              └───────────┘  └───────────┘
         │                    │
         │              ┌─────▼─────────────────────────────┐
         │              │ tools/ 27 个工具 + workflow_config │
         │              │ 声明式阶段校验 + outcome 结构化落盘 │
         │              └─────┬─────────────────────────────┘
         │                    │
         ▼                    ▼
┌──────────────────────────────────────────────────────────┐
│  支撑层                                                    │
│  config / store / process / adapters / prompt / skill     │
│  experience / kb / markdown / validation / progress       │
│  solver_job / pdf / atomic_file / diagnostics ...         │
└──────────────────────────────────────────────────────────┘
```

关键结构性事实：

1. **harness 零耦合**：三个 harness 文件不含任何 `use crate::`，由入口和界面层主动调用，正常模式不启动测试服务。
2. **`mcp__*` 直通**：宿主工具在 `agent.rs` 内被拦截，不经过 `tools` 层，因此不受 `workflow_config` 阶段校验约束。
3. **循环存在**：`tools` ↔ `workflow_config` 互相引用（Rust 同 crate 内合法），修改任一方的公开接口需同时检查另一方。

---

## 三、模块清单

### 3.1 入口与配置

| 文件 | 非空行 | 职责 |
|---|---:|---|
| `main.rs` | 279 | 参数解析（`--fake-mcp` / `--preview-job` / `--check-config` / `--test-harness` / `--workbench` 等）、自动探测接线、窗口构建 |
| `config.rs` | 993 | `Config` 及子结构、加载/保存/恢复、模型列表缓存、漂移告警 |
| `credentials.rs` | 152 | Windows 凭据管理器封装（API Key 加密存储） |
| `builtin_skill.rs` | 5 | 内嵌技能清单的编译期引用 |

### 3.2 智能体与模型

| 文件 | 非空行 | 职责 |
|---|---:|---|
| `agent.rs` | 447 | Agent 线程外壳：命令/事件通道、`run` 循环、字段定义、`spawn` 接线 |
| `agent/turn.rs` | 922 | `turn` 主循环：LLM 调用编排、工具调度、历史裁剪、失败熔断 |
| `agent/host.rs` | 1,043 | QFLUX 宿主预检、窗口绑定、重连、进程存活探测 |
| `agent/context.rs` | 437 | 消息组装：附件导入、PDF 预览、上下文摘要、模型成功日志折叠 |
| `agent/tools_ui.rs` | 275 | 工具卡片摘要与默认目的（含 `read_pdf`） |
| `agent/gui_job.rs` | 467 | 实时 GUI 单次执行任务与宿主会话 |
| `agent/recovery.rs` | 71 | 宿主恢复状态机 |
| `llm/mod.rs` | 162 | `Msg` / `ToolCall` 定义，按 `Provider` 分发 |
| `llm/openai.rs` | 441 | OpenAI 兼容协议（SSE 流式、工具调用、用量归一化） |
| `llm/ollama.rs` | 150 | Ollama 协议适配 |
| `llm/transport.rs` | 128 | HTTP 传输与取消令牌 |
| `prompt.rs` | 297 | 系统提示词三段拼装：`stable`（稳定前缀）/ `context`（动态上下文）/ `build` |

### 3.3 工具与工作流

| 文件 | 非空行 | 职责 |
|---|---:|---|
| `handoff.rs` | 350 | 生成单步建议；GEO、MSH、CGNS 与复验路径、动作回执分派 |
| `handoff/project.rs` | 295 | 工程与清单绑定、草稿参数、已有任务和首次求解判定 |
| `handoff/tests.rs` | 348 | 验收失效、工况、窗口、提交与恢复回归 |
| `tools/mod.rs` | 546 | 工具注册表 `defs()`、`execute` / `execute_configured` 入口、`dispatch` 路由、结果持久化包装 |
| `tools/commands.rs` | 580 | `run_command`、程序白名单、超时、策略拒绝判定 |
| `tools/files.rs` | 636 | `write_file` / `write_files` / `read_file` / `list_files` |
| `tools/geometry.rs` | 153 | `run_geometry`（FreeCAD 驱动） |
| `tools/mesh.rs` | 159 | `run_mesh`（Gmsh 驱动、HEX8 交接提示） |
| `tools/solver.rs` | 723 | `qflux_validate` / `qflux_run` / `qflux_verify` |
| `tools/solver/project.rs` | 284 | 验收绑定与新建工程动作；内嵌 `tools/solver/gui_project.py` |
| `tools/solver/recipe.rs` | 262 | GUI 固定动作参数、工程和末场绑定；内嵌 `tools/solver/gui_actions.py`（Python 不计入 Rust 行数） |
| `tools/solver/monitors.rs` | 222 | 绑定当前单区、监测定义和末步，汇总质量流量、静压与残差 |
| `tools/solver/validation.rs` | 691 | 求解前置与收敛判据 |
| `tools/knowledge.rs` | 73 | `search_kb` / `read_kb`（PDF 走抽取文本） |
| `tools/common.rs` + `common/paths.rs` | 331 + 184 | `ToolCtx`、案例根目录与越界校验 |
| `tools/outcome.rs` | 181 | `ToolOutcome` 结构化结果与 JSON 落盘 |
| `workflow.rs` | 226 | 四阶段状态机 `Workflow`、步骤记录、失败记录 |
| `workflow_config.rs` + `post.rs` | 579 + 184 | 声明式阶段配置、前置条件、glob 越界校验、阶段推进与回退 |
| `progress.rs` | 245 | 依据命令/工具特征推断阶段 |
| `run_store.rs` | 131 | run 目录、唯一 ID、当前 run 检索 |
| `sweep.rs` | 588 | v0.1.60 B1 参数扫描：白名单映射、2–5 工况、失败隔离、逐 run 落盘、续跑、not_started、每 run 复现卡 |
| `compare.rs` | 411 | v0.1.60 B2 多方案对比：对比表、残差曲线、baseline delta、input_sha/设置/结果差异、离线 HTML/CSV |
| `templates.rs` | 486 | v0.1.60 B3 模板库：5 类内置模板、控制目录固定版本、企业导入导出、预检 R9 偏差 |
| `textdecode.rs` | 160 | S2-01/12/13：UTF-16/GBK/UTF-8 解码与轮转安全的日志尾部读取 |
| `solver_job.rs` | 1,794 | 离线 QSolver 任务：提交、状态派生、监控、校验、中止 `stop`、异常处置 `inspect` / `resolve_failed` |
| `pdf.rs` | 1,177 | PDF 文本层抽取、页标记、失败分级、SHA256 缓存与 `read_pdf` 工具 |

### 3.4 宿主与外部程序

| 文件 | 非空行 | 职责 |
|---|---:|---|
| `mcp.rs` | 627 | MCP 客户端：stdio JSON-RPC、工具注册、超时、重连、自动发现 QFLUX MCP |
| `mcp/catalog.rs` | 299 | 校验 MCP 模块清单与声明，按需重建用户副本和命令导航 |
| `adapters.rs` | 1,689 | 外部程序探测（FreeCAD/Gmsh/QFLUX/Python）、参数模板配对、运行时匹配、阶段解析 |
| `process.rs` | 437 | 子进程执行、超时、整棵进程树结束（含按记录 PID 结束）、输出截断 |

### 3.5 持久化与数据

| 文件 | 非空行 | 职责 |
|---|---:|---|
| `store.rs` | 619 | 案例目录约定、`state` / `session` / `summary` 读写、历史索引 |
| `case_history.rs` | 317 | 历史案例浏览与删除 |
| `reuse.rs` | 644 | 案例复用与时间前缀 |
| `validation.rs` | 263 | SHA256、文件戳 `Stamp`、快照比对（判断产物是否变化） |
| `telemetry.rs` | 254 | 每轮用量、耗时、固定动作与失败计数 |
| `media.rs` | 178 | 应用图标、图片加载 |
| `atomic_file.rs` | 49 | 原子写：同目录临时文件 + 替换；不保留 `.bak`（状态备份由运行目录自行管理） |
| `diagnostics.rs` | 174 | 运行环境诊断汇总（工具探测、路径与版本） |
| `boundary_names.rs` | 463 | v0.1.59 边界面命名表（编译期内嵌 JSON、旧名迁移与审计） |
| `precheck.rs` | 1,498 | 求解前预检：8 类规则、三级结论、豁免留痕与阶段闸门 |
| `precheck/samples.rs` | 244 | 预检与 Bench 共用的 20 个缺陷、10 个正常与 20 个诊断样本构造器 |
| `precheck/tests.rs` | 470 | 预检召回/误报回归（20 缺陷 + 10 正常样本） |
| `diagnosis.rs` | 900 | 失败诊断：模式库 + 残差趋势、top-3 候选与重跑额度 |
| `diagnosis/tests.rs` | 329 | 诊断 top-3 命中率与重跑额度回归 |
| `repro.rs` | 475 | 复现卡：确定性字段哈希、输入/环境/阶段快照 |
| `report.rs` | 401 | 证据报告：自包含离线 HTML、原生窗口 PNG、预检/诊断章节 |
| `report/native.rs` | 329 | 核对窗口回执、工程/末场哈希和 PNG 结构与内容；界面和报告共用 |
| `report/tests.rs` | 262 | 20 案例生成与数值一致性、离线自包含回归 |
| `bench.rs` | 776 | Bench v0：12 个 mock/契约任务、JSON + HTML 报告与版本对比 |
| `ui/evidence.rs` | 262 | 结果页「预检与证据」卡片与证据跳转（语义 ID `h:chat.evidence.*`） |

### 3.6 扩展能力

| 文件 | 非空行 | 职责 |
|---|---:|---|
| `skill.rs` | 904 | 技能扫描、GitHub 安装/删除（支持多技能仓库 `#子路径` 定位）、升级合并、提示词注入 |
| `experience.rs` | 444 | 任务经验生成、索引、检索（最多 3 条 / 1800 字） |
| `kb.rs` + `kb/index.rs` | 1,018 + 180 | 知识库目录、文档索引与检索（md/txt/pdf，页码与 PDF 状态） |
| `markdown.rs` + `assets.rs` | 798 + 774 | 消息 Markdown 渲染、代码块、表格、图片资源 |
| `preview.rs` | 254 | `--preview-job` 离线预览执行 |

### 3.7 界面

| 文件 | 非空行 | 职责 |
|---|---:|---|
| `ui.rs` | 1,331 | `App` 状态字段（约 100 个）、`update` 主循环、`pump` 事件泵、`dispatch_text`、`raw_input_hook` |
| `solver_catalog.rs` | 303 | 求解器元数据、目标参数验证、来源绑定与独立草稿持久化，不负责执行 |
| `ui/workbench.rs` | 871 | 自适应导航、工作台、助手、工况与验收展示 |
| `ui/run_view.rs` | 171 | 后台读取当前案例快照，切换及刷新时丢弃过期回执 |
| `ui/mesh_view.rs` | 164 | 按实际 MSH 表面单元绘制网格线框，不读取求解场 |
| `ui/plans.rs` | 462 | 求解器选择、设置与独立草稿编辑器 |
| `ui/chat.rs` | 2,182 | 对话页：气泡、工具卡片、工作流进度、输入区、结果页与任务面板入口 |
| `ui/jobs.rs` | 621 | 结果页「求解任务」面板：只读列表、自动刷新、中止与异常处置弹窗 |
| `ui/admin_shell.rs` | 232 | Windows 用户手动确认的独立管理员终端，测试桩禁止发起系统授权 |
| `ui/settings.rs` | 1,381 | 设置页：基础 / 工作流 / 扩展（技能·MCP·知识库）/ 关于 |
| `ui/shell.rs` | 505 | 无边框标题栏、导航页签、折叠栏、窗口按钮 |
| `ui/widgets.rs` | 909 | 通用控件：按钮、卡片、输入框、配色 |
| `ui/theme.rs` | 210 | 亮/暗配色令牌 |
| `ui/history.rs` | 216 | 历史案例页 |
| `ui/experience_ui.rs` | 236 | 经验整理弹窗 |
| `ui/queue.rs` | 267 | 待发送消息队列 |
| `ui/snapshot.rs` | 576 | egui 布局回归及可选的工作台快照（测试构建） |
| `ui/picker.rs` | 80 | 文件选择器封装 |

### 3.8 测试桩

| 文件 | 非空行 | 职责 |
|---|---:|---|
| `harness/mod.rs` | 709 | 语义 ID 注册表、帧同步、事件注入、截图、快照 |
| `harness/mcp.rs` | 159 | stdio MCP 服务、8 个工具定义 |
| `harness/mock.rs` | 239 | Mock LLM（SSE）、假宿主 `--fake-mcp` |

---

## 四、模块依赖矩阵

读取方式：`A → B` 表示 A 的源码中出现 `use crate::B`。

| 模块 | 依赖（顶层） |
|---|---|
| `agent` | config, experience, llm, mcp, pdf, prompt, store, tools, workflow |
| `agent/context` | media, pdf, reuse, store, tools |
| `agent/host` | adapters, config, process |
| `ui` | adapters, agent, config, kb, skill, solver_job |
| `ui/jobs` | solver_job, harness, markdown |
| `ui/history` | case_history |
| `ui/experience_ui` | experience |
| `tools` | adapters, llm, pdf, workflow |
| `tools/common` | adapters, process, workflow |
| `handoff` | config, workflow, tools, validation, precheck, run_store, case_history, skill |
| `handoff/project` | tools, validation, precheck, run_store |
| `agent/turn` | handoff, tools, prompt, reuse |
| `tools/files` | handoff, workflow |
| `tools/commands` | config, process, handoff |
| `tools/solver` | adapters, workflow, handoff, reuse |
| `tools/solver/monitors` | run_store, case_history, tools/solver/validation |
| `tools/solver/validation` | adapters, workflow |
| `tools/geometry` | workflow |
| `tools/mesh` | workflow, precheck, handoff |
| `tools/outcome` | workflow |
| `workflow_config` | tools |
| `progress` | workflow, workflow_config |
| `prompt` | config, workflow, handoff |
| `store` | workflow |
| `run_store` | validation |
| `validation` | adapters, config, process, tools |
| `mcp` | config, llm |
| `mcp/catalog` | atomic_file, config |
| `tools/solver/project` | tools, boundary_names, run_store, validation, precheck |
| `tools/solver/recipe` | tools, precheck, run_store, validation |
| `llm` | config |
| `skill` | config |
| `kb` | config, pdf |
| `pdf` | atomic_file, tools |
| `solver_job` | agent（PID 存活）, process, run_store, store |
| `reuse` | config |
| `case_history` | store |
| `experience` | config, llm, skill |
| `preview` | config, process |
| `adapters` | config, process |
| `harness` | 无 |

依赖特征：

- **入度最高**：`config`（14 个模块引用），改 `Config` 字段名影响面最大。
- **出度最高**：`agent`（8 个顶层依赖），是唯一的编排中心。
- **孤岛**：`harness`、`media`、`telemetry`、`workflow`、`markdown`、`credentials`、`builtin_skill`、`atomic_file` 无 `crate::` 出向依赖。

---

## 五、关键调用链

### 5.1 启动链

```
main()
 ├─ --fake-mcp?                → harness::mock::serve_fake_mcp() → exit
 ├─ --preview-job <path>?      → preview::run() → exit
 ├─ Config::load_or_default()
 ├─ --check-config?            → 打印 JSON → exit
 ├─ mcp::autodetect(&mut cfg)          // 登记 QFLUX 自带 MCP
 ├─ adapters::autodetect_config(&mut cfg) // 探测 FreeCAD/Gmsh/QFLUX/Python
 ├─ --test-harness?
 │   ├─ mock::start_llm()              // ui profile：Mock LLM
 │   ├─ cfg.mcp_servers = 自身 --fake-mcp
 │   ├─ cfg.workspace = %TEMP%\qflux-harness\<pid>
 │   ├─ cfg_changed = false             // 绝不写回用户配置
 │   └─ harness::mcp::spawn()           // 起 stdio MCP 服务线程
 ├─ skill::bootstrap_bundled(&mut cfg)  // 释放内嵌技能
 ├─ kb::knowledge_root() 建目录
 ├─ cfg_changed → cfg.save()
 ├─ drift_warnings(&cfg)                // 只提示不改
 └─ eframe::run_native → ui::App::new(cc, cfg, startup_notes)
                           └─ agent::spawn(cfg) → (cmd_tx, ev_rx, cancel)
```

### 5.2 一轮对话链（UI → 模型 → UI）

```
用户点击发送
 └─ ui::App::send_input → send_text → dispatch_text
     └─ cmd_tx.send(AgentCmd::User { text, images, files, preview })
         └─ agent::Agent::run 取出命令
             └─ turn()
                 ├─ prompt::stable(&cfg)            // 稳定前缀，缓存命中
                 ├─ store::load_session / write_state  // 会话恢复
                 ├─ experience::retrieval(&cfg, text)  // ≤3 条经验注入
                 ├─ llm::chat_with_cancel(...)         // llm/mod.rs:144
                 │   ├─ Provider::OpenAi → llm::openai::chat  // SSE 流式
                 │   └─ Provider::Ollama → llm::ollama::chat
                 │        └─ on_delta → AgentEv::Delta → ui::App::on_event
                 ├─ 解析 ToolCall 列表
                 ├─ 逐个执行（见 5.3）
                 ├─ store::append_session / write_summary    // 落盘
                 └─ experience::record_task(...)             // 经验归档
```

### 5.3 工具执行链（含宿主分支）

```
call.name 判断（agent.rs:1273）
 │
 ├─ 以 "mcp__" 开头 或 等于 "qflux_execute"
 │   └─ self.mcp.call_controlled_timeout(...)   // 直通 QFLUX 宿主
 │       ├─ qflux_execute：单次超时 5 分钟
 │       └─ 先过宿主预检：is_host_control_tool + qflux_host_ready
 │
 └─ 其他 19 个内置工具
     └─ tools::execute(name, args, ctx)          // tools/mod.rs:283
         └─ workflow_config::builtin()
             └─ execute_configured(config, ...)  // 291
                 ├─ dispatch(...)                // 322
                 │   ├─ 参数 JSON 解析 + 旧格式兼容（run_command / qflux_run）
                 │   ├─ live_gui 时拦截 qflux_run
                 │   ├─ workflow_config::prepare  // 前置条件、input 解析、glob 越界
                 │   ├─ validate_tool_args
                 │   └─ tool_xxx 分支（18 个）
                 ├─ outcome.finish(output)
                 ├─ workflow_config::finish       // 阶段提交 / invalidate
                 ├─ outcome.persist(case_root, run_id)
                 └─ outcome.render() → 返回模型
```

`qflux_execute` 不在 `dispatch` 分支中，这是「GUI 求解唯一入口」在代码层面的落点。

### 5.4 工作流阶段推进链

`handoff` 读取工具已验收的状态，每次只返回一条建议，不修改阶段标志、不自行执行。回执、`get_state` 和续聊上下文使用同一套证据；`precheck` 仅在当次求解预检通过且没有既有提交时才可能建议首次启动。

```
工具执行前：workflow_config::prepare
 ├─ 取 StageConfig（工具白名单）
 ├─ 检查前置产物（如 mesh 需要几何文件存在且非空）
 └─ resolve_input → 解析 input 路径并做 glob 越界校验

工具执行后：workflow_config::finish
 ├─ start(&mut wf, &outcome) → Workflow::begin_step
 ├─ verified_result / solve_result → 按业务判据决定成功与否
 ├─ finish → Workflow::end_step
 └─ invalidate → 失败时回退阶段并记录

非工具路径：run_command
 └─ workflow_config::advance_command
     └─ progress::infer_stage(program, args)  // gmsh/FreeCAD/qcore 特征推断
         └─ stage_rank 保证只前进不回退

界面呈现：ui::App::display_completed_stages() → shell/chat 读 [bool;4]
```

### 5.5 测试桩链

```
启动（--test-harness）
 ├─ harness::enable(allow_destructive)
 ├─ harness::mock::set_scenario(text|...)
 ├─ harness::mcp::spawn()                   // stdin/stdout JSON-RPC
 └─ 窗口可见（默认）/ --hidden 不可见

每帧
 ├─ ui::App::update 首行 harness::frame_begin()
 ├─ raw_input_hook 注入 RawInput（点击/滚轮/键盘/缩放）
 ├─ 控件注册 harness::on / on_val（约 100 个交互 ID，含列表项业务键）
 └─ frame_end(ctx, view, visible) → 收集快照 + 同帧查重

MCP 工具 → harness
 ├─ harness_state      → ui/snapshot.rs 生成状态树
 ├─ harness_click      → resolve_target + guard_destructive
 ├─ harness_screenshot → ViewportCommand::Screenshot → PNG
 └─ harness_resize     → ViewportCommand::InnerSize
```

---

## 六、工具清单与归属

| # | 工具名 | 处理位置 | 是否受阶段校验 |
|---:|---|---|---|
| 1 | `configure` | `tools/mod.rs` | 否 |
| 2 | `get_state` | `tools/mod.rs` | 否 |
| 3 | `create_case` | `tools/mod.rs` | 否 |
| 4 | `write_file` | `tools/files.rs` | 否 |
| 5 | `write_files` | `tools/files.rs` | 否 |
| 6 | `read_file` | `tools/files.rs` | 否 |
| 7 | `list_files` | `tools/files.rs` | 否 |
| 8 | `run_geometry` | `tools/geometry.rs` | 是（Geometry） |
| 9 | `run_mesh` | `tools/mesh.rs` | 是（Mesh） |
| 10 | `qflux_validate` | `tools/solver.rs` | 是（Solve） |
| 11 | `qflux_execute` | **`agent.rs` → `mcp.rs`** | 否（宿主直通） |
| 12 | `qflux_run` | `tools/solver.rs` | 是（Solve） |
| 13 | `qflux_verify` | `tools/solver.rs` | 是（Solve） |
| 14 | `run_command` | `tools/commands.rs` | 是（按程序推断） |
| 15 | `stop_process` | `tools/mod.rs` | 否 |
| 16 | `get_output` | `tools/mod.rs` | 否 |
| 17 | `update_plan` | `tools/mod.rs` | 否 |
| 18 | `search_kb` | `tools/knowledge.rs` | 否 |
| 19 | `read_kb` | `tools/knowledge.rs` | 否 |
| 20 | `qflux_job` | `solver_job.rs` | 否（start/stop 内部自校验） |
| 21 | `read_pdf` | `pdf.rs` | 否（passthrough） |
| 22 | `qflux_precheck` | `precheck.rs` | 否（passthrough） |
| 23 | `qflux_diagnose` | `diagnosis.rs` | 否（passthrough） |
| 24 | `qflux_report` | `report.rs` | 否（passthrough） |
| 25 | `qflux_sweep` | `sweep.rs` | 否（passthrough） |
| 26 | `qflux_compare` | `compare.rs` | 否（passthrough） |
| 27 | `qflux_template` | `templates.rs` | 否（passthrough） |

---

## 七、关键数据结构

| 结构 | 位置 | 作用 |
|---|---|---|
| `Config` | `config.rs` | 全局配置根：llm / paths / qflux / mcp_servers / workspace / theme |
| `LlmConfig` | `config.rs` | provider / base_url / api_key / model / temperature |
| `AgentCmd` / `AgentEv` | `agent.rs` | UI→Agent 命令、Agent→UI 事件 |
| `Msg` / `ToolCall` | `llm/mod.rs` | 对话消息与工具调用 |
| `ToolCtx` | `tools/common.rs` | 工具执行上下文：cfg / wf / cancel / emit |
| `ToolOutcome` | `tools/outcome.rs` | 结构化结果：阶段、run_id、产物、证据 |
| `Workflow` / `Stage` | `workflow.rs` | 四阶段状态与步骤记录 |
| `JobRow` / `JobList` | `solver_job.rs` | 任务面板只读行（状态、PID、耗时、残差） |
| `Extract` / `Status` / `Meta` | `pdf.rs` | PDF 抽取结果、失败分级与缓存元数据 |
| `DocMeta` / `PdfInfo` | `kb.rs` | 知识库文档与 PDF 索引状态 |
| `StageConfig` | `workflow_config.rs` | 工具白名单、输出 glob、前置条件 |
| `McpRegistry` | `mcp.rs` | 已连接 MCP 服务与工具表 |
| `App` | `ui.rs` | 界面全部状态（约 120 字段，含任务面板） |
| `View` / `ExtTab` | `ui.rs` | 6 视图 / 扩展页 3 页签 |
| `Node` / `FrameBuf` | `harness/mod.rs` | 语义 ID 节点与帧缓冲 |

---

## 八、修改影响速查

| 想改什么 | 必读文件 | 连带检查 |
|---|---|---|
| 加/改工具 | `tools/mod.rs`（`defs` + `dispatch`） | 对应 `tool_xxx` 实现、`workflow_config` 白名单、`prompt.rs` 工具说明 |
| 改工作流阶段 | `workflow.rs`、`workflow_config.rs` | `ui.rs::display_completed_stages`、`progress.rs`、`ui/chat.rs` 进度条 |
| 改模型接入 | `llm/openai.rs` / `ollama.rs`、`config.rs` | `llm/mod.rs` 分发、`agent.rs` 重试与错误分类、设置页模型下拉 |
| 改宿主行为 | `agent.rs`（预检/闸门/重连）、`mcp.rs` | `qflux_host_*` 系列函数、`workflow_config::is_host_control_tool` |
| 改提示词 | `prompt.rs`、`skill.rs` | `agent.rs` 的 `refresh_system`、经验注入 |
| 改设置页 | `ui/settings.rs` | `config.rs` 字段、`ui.rs::draft` 保存/取消逻辑 |
| 改首页/对话页 | `ui/chat.rs` | `ui.rs` 状态字段、`ui/widgets.rs`、`markdown.rs` |
| 加交互控件 | 对应 `ui/*.rs` | 必须同步 `harness::on/on_val` 语义 ID，否则测试桩覆盖缺口 |
| 改案例目录 | `store.rs`、`run_store.rs` | `case_history.rs`、`reuse.rs`、`validation.rs` 快照 |
| 改测试桩 | `harness/*`、`ui/snapshot.rs` | `main.rs` 参数、`README.md` 7.1 节 |

---

## 九、风险提示

1. **`config` 是最大公约数**：14 个模块引用。改字段名建议保留 serde 默认值，避免旧 `config.json` 读取失败。
2. **`tools` ↔ `workflow_config` 循环**：新增阶段或工具时必须两边同步，否则出现「工具能调用但不推进阶段」或反之。
3. **`qflux_execute` 旁路**：它不经过 `workflow_config`，因此阶段推进依赖 `agent.rs` 内的宿主结果处理；新增宿主工具需评估是否也要旁路。
4. **`agent/turn.rs` 922 行**：`turn` 函数承担编排、重试、裁剪、落盘、经验归档，是改动风险最高的单点。
5. **`ui.rs` 约 120 个字段**：新增界面状态优先放入对应子模块的结构体，避免 `App` 继续膨胀。
6. **语义 ID 覆盖**：约 100 个交互控件已挂 ID（v0.1.58 新增任务面板 9 类）；新增控件未挂 ID 时测试桩不可见，且不会报错（静默缺口）。
