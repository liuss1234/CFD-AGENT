# CFD Agent — QFLUX 与 STAR-CCM+ 本机仿真助手

用自然语言驱动 QFlux 或 STAR-CCM+ 完成「几何建模 → 网格划分 → 求解计算 → 后处理」四环节全流程。
编译型实现（Rust + egui/eframe），Windows 主程序为单文件 GUI exe；几何、网格、求解及独立回读依赖已安装的外部工具和相应 Python 运行时。

测试入口、实际覆盖和未完成的验收项见[验证说明](validation/README.md)。

[仿真助手扩展架构](docs/architecture.md)｜[工作流结构预检](validation/README.md#pipeline-v1)：软件能力、步骤依赖与计算节点分别声明。`--check-pipeline` 只检查连接关系，不启动求解或传输文件。

## 1. 当前源码版本 v0.1.71-t03.local.9.1（本地修订）

**Local09.1 任务诊断。** QFlux 窗口回执不完整时，Agent 会核对原始任务、工程设置和求解日志。确认输入转换失败后，作业管理会显示退出码和排查建议。任务仍待核实，程序不会自动重投。

**Local09 原生项目页。** 工作台和项目为两个主入口。通过运行中、待处理、搜索和筛选管理工程。Agent 自动记录与复核可迁移的网格方法，点击“查看依据”追溯来源。原作业管理、对话案例、核验记录和方案草稿收纳到“项目 → 更多”。详见[使用说明](docs/local09.md)。

**Local08.1 修订。** 缺少选型来源或网格处理记录时保留已有信息，不推断缺失步骤。修正浅色主题的当前阶段、项目名与流程标题对比度，隔离自动测试窗口。

**Local08：原生仿真工作台。** 从“新建任务”进入自然语言规划，从“打开工程”核验已有回执。五个工程页签与 Agent 决策记录联动，显示网格剖切、工况、原生采样与报告。经验库可直接检查复用来源。详见[工作台操作与复验](docs/local08.md)。

**Local07：按证据选后端、改计划、复用经验。** STEP 需求不必写求解器。模型在满足边界和报告指标的可用后端中选择，授权前显示选择；遇到窄隙或曲面体积偏差时调整网格路径。支持从单流体 STEP 新建 STAR 2510 内流模型并在独立进程复核。跨项目经验先回验来源，只迁移处置方法，不搬运参数或执行许可。见[能力矩阵和复验方法](docs/local07.md)。

**Local06：自然语言任务。** 从工作台「新建任务 → 自然语言任务」开始。真实模型拆解需求，在已选单流体 STEP 上识别端口、划分和验收网格，按证据纠错；确认后生成 QFlux 工程并求解，复核末场、分析监测并出中文报告。已配置 QFX / SIM 可沿用原生流程。只复用重新验证过的处置，不复用提交权限。详见[使用与边界](docs/local06.md)。

**Local05：通用工程流程。** 从工作台「打开工程 → 只读检查」或 `--flow inspect` 开始。已配置的可信 QFX 与 SIM 共用发现、授权、原生执行、末场复核和恢复接口；多候选先询问，缺失派生文件可核验后补建，已有冲突不覆盖。助手使用 `case_flow` 只读判断。详见[支持范围与操作](docs/local05.md)。

**Local04：AxialFan 跨求解器流程。** 从已核验 QFlux 基准自动建模设置、受限求解、独立重开并对比。工作台、CLI、助手共享阶段判断，流程完成与数值验收分开；可补报告，不自动重投。仅支持指定基准，不是通用 QFX 转换。见 [运行与验收说明](docs/local04.md)。

**Local03：双求解器实算与分层核验。** 本机 STAR-CCM+ 2510 可从工作台「STAR 本机批算 · SIM 副本」独立启动；只接收已准备好的可信定常流动工程，模型通过 `star_status` 只读核查。QFLUX 的后台任务支持与输入绑定的定常风机多指标诊断，`--mesh-study` 可核对三档同工况圆管。详见 [本机双后端指南](docs/local03.md)。软件目录中的方案依然是不可执行草稿，不等于跨求解器自动转换。

**先看已有案例，不需要先发一条对话。** 打开「结果文件 → 只读打开案例」，选择包含 `00_agent` 或 `03_project` 的**案例根目录**，不要选 `qflux_runs`。这里只读本地任务记录，手动刷新，不切换当前对话，不提供中止、标记失败或写报告等操作。「退出只读」或离开结果页即可返回。命令行等价入口：`qflux-agent.exe --list-tasks "案例根目录"`。

任务面板分开显示**执行状态**和**验收状态**。有多条记录时，可按「待核查 / 跟踪中 / 可查看」筛选，或按任务号、运行号搜索。编号截断不影响搜索。「已结束」不等于收敛，也不等于末场已验收。遇到记录损坏、读取不全或身份不明，先核对原目录，不要重投。出现「复制核查摘要」时，可复制不含路径、任务号及原始日志的核查说明。

**Local02：原始 QSolver 结果也能看。** 选择只含一个 `.qfx` 工程的输出目录。`*-Residual.dat` 和同名 `工程-步号.dat` 应在本层或固定的 `dat/` 子目录，不要混放两批。文件有步号不等于场内容已核验。旧版 `qflux_runs/时间戳/run.json` 会按独立直算批次并列；`ready=true` 仅表示前处理就绪，不会被当作已收敛。后台各区（包括 `fluid` 等自定义区名）必须有同一步完整残差。末十步监测波动只是观察值，不单独判定工程合格。

**复用已有工况。** 原生 GUI 案例通过同批次回执复查且工况数值齐全时，可在任务详情「复制复用核对单」。核对单含包围盒、单元数、入口/出口、密度、动力黏度、末步残差及限值、压差和质量不平衡，不含路径、日志或凭据。只供同工况复测对照，不会自动覆写新案例或启动计算。见 [Local02 复测](validation/README.md#local02-qflux)。

Windows 下修复深目录的临时文件替换错误；查询单个进程不再逐条启动 `tasklist`。这是基于 T03 的本地分支，不是新的稳定版。[复测任务工作流](validation/README.md#local01-tasks)。

### 稳定基线 v0.1.70.1

**稳定性补丁**：原始工程提交中断时运行 `qflux-agent.exe --inspect-submission "案例根目录"`；只读已有票据和原生回执，不启动 QFLUX。请保留原票据，未确认的提交与取消不会自动重发。对解压后的交付副本，使用[离线核验与版本说明](validation/pipeline/pipe-v0.1.70.1.md)，不将迁移副本当成可继续执行的历史宿主。

**本机 TF-QFLUX 已接入标准执行适配器。** 对由随包导出器和固定动作新建的单区 HEX8 米制工程，提交前核对 STEP、网格和已验收的 QFX。提交后按原宿主与任务号查询，独立读回末场、核对同末步监测量，再从原生窗口导出速度、静压和残差图，生成 HTML 与复现卡。旧工程和后台任务仍走原入口。程序接口回归不是模型自主评测，见[圆管真机核验](validation/pipeline/pipe-v0.1.70.md)。

**双击默认展开工作台。** 使用 `--float` 或点击“悬浮窗”进入紧凑模式，原有 `--workbench` 参数仍可用。标题栏切换助手，收起窗口不会中断任务或清空输入。

| 入口 | v0.1.70.1 的行为 |
| --- | --- |
| 新建计算方案 / 当前求解器 | 生成独立草稿，可配置运行方式、核数、迭代步和软件专属选项。不会切换正在运行的求解器。 |
| 方案草稿 | 按方案保存 JSON，可重新编辑、复制或打开目录。Windows：`%APPDATA%\QFluxAgent\solver-plans`；其他平台在配置文件同级的 `solver-plans`。草稿不包含 API Key、对话或历史结果。 |
| 设置 → 多求解器 | 记录 Fluent、STAR-CCM+、OpenFOAM 的安装位置或环境标识。这些备注和方案不授权执行。**STAR 另有本机可信 SIM 入口**，需从工作台显式确认；Fluent、OpenFOAM 仍只记录配置。TF-QFLUX 原配置、MCP、脚本、GUI 与后台求解保持不变。 |
| 网格视图 | 从 `02_mesh` 中唯一的 MSH 2.x ASCII 文件读取三角形/四边形表面，支持轴测和正投影。预览限制 16 MiB、20 万节点、12 万表面单元，大网格抽样显示。只作几何检查，不替代网格验收。 |
| 云图 / 收敛曲线 | 复用报告的当前末场、哈希、回执和非空图校验。点击图片可放大。缺图、来源不符时不重绘。外部软件修改文件后点“刷新”核验。 |
| 工况参数 / 验收记录 | 区分设置记录和同末步监测量，缺值不按零处理。预检、求解、出图和报告分别核对。 |

只有 TF-QFLUX 可通过原助手执行。对于来源一致的 QFLUX 草稿，“填入助手”仅追加一条可编辑的核对请求，不直接发送或覆盖原工程。详见[桌面验证](validation/README.md#v0169-ui)。

### v0.1.68 的 QFLUX 工作流基线

[DeepSeek 圆管实测](validation/README.md#v0168-live)：自主调用网格模板、CGNS 导出器及 7 种固定动作，完成真实求解、末场回读和双图导出。至保存工程，耗时 406.53 → 125.06 秒，已回传用量 177.76 → 61.15 万 Token。报告由测试者补录，非全流程费用对比。

**验收通过后，Agent 直接给下一步工具和参数。** 例如，导出 CGNS 后带上回读路径，网格验收通过后给出 `init_project`；已保存的工程不重新初始化。工况缺失时只列缺项，遇到旧提交或宿主状态不明则先核对，不自动执行。见[阶段衔接](validation/windows/qflux-mcp.md#阶段衔接)和[验证范围](validation/README.md#v0168)。

几何、网格工具成功且无警告时，只对发给模型的长日志做折叠，保留回读指标和下一步参数。失败信息、界面输出与本地记录不折叠。

单区稳态等温液体层流的新建工程可直接使用 `init_project` → `set_material` → `convert_boundary` → `save_project`。从验收通过的米制 CGNS 生成原生 QFX 与工况清单，支持转换默认总压入口。已核验的 GUI 不再重复请求启动。见[调用示例与适用范围](validation/windows/qflux-mcp.md#固定动作)和[真机验证](validation/README.md#v0167)。

修复圆管 HEX8 网格交接：Gmsh 命令行不支持 CGNS 或原生导出丢失命名时，可从已验收的 MSH [导出单区米制 CGNS](assets/skills/freecad-gmsh-qflux/references/qflux-handoff.md#单区结构化圆管)。适用 Windows x64、FreeCAD 1.1 的 VTK 9.3 和指定命名。导出器生成独立回读清单，不设置边界工况，也不代替实际求解。

圆管内流新增[五块 O 型网格参考](assets/skills/freecad-gmsh-qflux/assets/pipe_ogrid.geo)。网格回读列出实际单元类型和数量，QFLUX 的总单元数不再误标为四面体。每轮耗时账本增加 Token、固定动作成败及失败次数。**v0.1.64 真实模型对照未通过全流程**，两组均未进入 GUI 求解；[测试数据和限制](validation/README.md#v0165)。

实时 GUI 的 11 项高频操作改为选择动作、填写参数，无需每次编写 Python。比如已通过 `qflux_verify` 的当前工程，用 `qflux_execute` 传入 `{"action":"export_slice","axis":"z","operation_id":"mid_z_01"}`，即可从已打开的 TF-QFLUX 后处理窗口导出中截面速度和压力图，并从唯一的 Residual 窗口导出收敛曲线。见[固定动作及前置条件](validation/windows/qflux-mcp.md#固定动作)。

查询 API 索引时，Agent 按本机 MCP 清单校验同一安装目录内的声明。随包索引过期时自动重建用户副本，不需要改写安装目录。详见[索引核对](validation/windows/qflux-mcp.md#索引核对)。

v0.1.63 修复 TF-QFLUX 实时宿主启动、HDF5 工程识别和 GUI 结果验收。推荐路径：保存独立 QFX → 回读并重新打开 → 求解前预检 → GUI 求解 → 独立末场核验 → 界面导图。

v0.1.62 修复了对话区和设置页右侧被裁剪的问题。长执行计划、工具目的与路径自动换行，卡片保持左右留白。

v0.1.61 修复了求解已收敛但场回读失败时可能误报完成的问题。离线建工程脚本先于 setup 执行；实际求解仍须通过预检。核验时会启动独立读场进程，不会重算。

Windows 下可在 **设置 → 环境诊断 → 打开管理员 PowerShell** 查看固定启动信息，并按次向 Windows 申请。仅新窗口获得权限，关闭即结束。Agent 不接收授权、不自动执行脚本，不会改变 MCP 或模型工具的权限。

[本版更新](CHANGELOG.md#v0166) · [历史版本](CHANGELOG.md) · [验证记录](validation/README.md#v0166) · [QFLUX MCP 与脚本说明书](validation/windows/qflux-mcp.md)

## 2. 快速开始（Windows）

1. 按第 8 节构建后，双击 `target/release/qflux-agent.exe`，窗口为无边框悬浮窗，默认置顶。
2. 点标题栏右侧「设置」，填写：
   - **AI 引擎**：`DeepSeek / OpenAI 兼容` → Base URL `https://api.deepseek.com/v1`、自己的 API Key、该接口实际支持的模型名称；
     或选 `Ollama 本地` → 地址 `http://127.0.0.1:11434`、模型 `qwen2.5:7b`（需先 `ollama serve` 并 `ollama pull qwen2.5:7b`，模型须支持 tools）。
   - **几何工具**：名称、可执行文件、参数模板（默认 FreeCAD：`freecadcmd`）。
   - **网格软件**：名称、可执行文件、参数模板（默认 Gmsh）。
   - **QFLUX**：安装根目录（`uiToCore`/`partition`/`qcore`/`recombine` 会自动在根目录、`bin/` 与 `Core/` 下查找），
     MPI 启动器、并行核数、环境脚本（仅加载许可证/运行时的 `.bat`，不要填求解启动脚本）。
     「结果校验 Python」可点「自动探测运行时」：优先使用 QFLUX 自带 `pyQFlux.exe`，版本按安装目录 `python3X.dll` 校验；
     再点「测试导入 qfxPyApi」确认可独立回读结果。
   - **工作目录**：案例都创建在该目录下。
3. 点「测试连接」确认模型可用 → 「保存」。
4. 回到聊天页，直接说需求，例如：
   - `新建案例 airfoil-01，用 FreeCAD 建 NACA0012 翼型并导出 STEP`
   - `用 Gmsh 对这个几何划四面体网格，翼面加密到 2mm`
   - `QFLUX 路径是 D:\QFLUX，用 128 核求解这个案例`

### 界面与快捷键

| 操作 | 方式 |
|---|---|
| 展开 / 切回 | 悬浮窗点“工作台”；大窗口点“悬浮窗”。“收起”进入 300 × 58 状态条 |
| 发送消息 | `Ctrl+Enter`（`Enter` 为换行）；或点「发送」 |
| 停止执行 | 运行中点「停止」，取消当前模型请求或本次工具操作并等待确认，同时暂停队列；MCP 外部操作需等待服务端确认 |
| 移动窗口 | 拖拽标题栏空白处 |
| 折叠 / 展开 | 标题栏「收起」按钮，或双击标题栏 |
| 置顶切换 | 标题栏「置顶·开/关」，即时保存 |
| 最小化 / 关闭 | 标题栏 `—` / `×` |
| 查看工具日志 | 工具卡片右侧「日志」展开/收起 |

### 2026-11-21 交互优化

- 默认窗口改为 560×780，最小 440×600，右下角可拖动缩放；收起后展开恢复原尺寸。
- 品牌/窗口操作与页面导航分行，模型选择独立于附件、发送工具栏。
- 示例卡片只填入草稿，可编辑后发送；保留已有输入。支持拖入本地文件、整段复制回答。
- 输入框按内容增高，长文本在框内滚动；附件横向滚动，主操作固定可见。
- 执行期间常驻显示当前操作、耗时和最新日志，主按钮切换为停止；允许提前编辑下一条需求。
- 发送立即锁定，防止连点重复排队；发送通道断开时保留草稿和附件；停止状态等待后台确认。
- 失败工具卡片始终显示；回看历史时可通过「回到最新消息」定位；阶段条结合当前阶段与已有完成记录展示。
- 设置页保留跨页签草稿，连接测试结果常驻显示；保存失败时留在设置页。
- 新增无窗口交互回归，覆盖真实 egui 布局、按钮边界、示例点击、快捷键、发送和停止状态；此类检查不替代 Windows 原生窗口操作验收。

### 回答与结果查看（本轮更新）

- 软件显示名称为 `Agent`，Q＋AI 图标使用真实透明 PNG，无黑色方块底。
- 阶段显示按当前环节补齐前序：网格划分时几何显示完成；求解时几何、网格完成；后处理时前三项完成。这只影响界面，不替代残差等实际验收。
- 回答支持标题层级、加粗重点、引用框、标准 Markdown 表格、代码块及文件/网页链接。表格可横向滚动并复制到 Excel，代码块可单独复制。
- 本地 PNG/JPEG/WebP/GIF/BMP 图片显示缩略图，点击图片或「预览」可放大、缩放；GIF 显示静态帧。网络图片提供浏览器查看入口。
- 文件链接支持「预览」「打开文件」「所在文件夹」。Markdown/TXT 以阅读格式预览，CSV 以表格预览；脚本只提供阅读预览，不直接执行。
- 点击导航「结果文件」可查看当前案例 `04_results`，无需模型先给链接；最多列出 200 个文件，生成新结果后点击刷新。
- 结果文件页顶部的「求解任务」同时列出当前案例中可读取的原生窗口和本机后台任务。当前案例有需跟踪的任务时，面板自动刷新；外部案例只手动刷新。只有当前案例中符合条件的后台任务才有中止或异常处置入口，确认前还会核对身份。面板不提交任务。
- MCP 返回的图片不再丢弃为 `[image 内容]`：保存到当前案例 `04_results/mcp-images` 并在聊天中显示，历史记录保留图片路径；无当前案例时保存在工作目录 `_previews`。
- 图片解码在后台完成，支持缓存与文件修改后刷新。单张图片上限 20 MB，内置预览边长最多 2048 像素；原文件保持原始分辨率，可用系统软件查看。文本预览上限 1 MB，CSV 预览前 200 行。
- 回答提示词改为结论在前、参数/校验使用表格、产物给出查看入口，复杂任务不再被默认 6 行限制截断。

### 表格与回答排版精修

- 参考本机 `ui-ux-pro-max-skill` 的字体层级、内容优先级与表格溢出规则；Rust/egui 的组件实现按当前项目 API 编写。
- 同一轮中，工具原生图片与回答图片按实际文件路径去重；普通「原图」链接只提供文件操作。下一轮再次引用相同图片仍可显示。
- 表格正文 14 逻辑像素，最小行高 40；按多行内容测量行高，单元格上下居中。文字默认左对齐，数值默认右对齐，并保留 Markdown 的显式对齐指示。
- 表头使用浅色背景、半粗字体，正文使用细分隔线和轻微隔行底色；列宽按内容分配，宽表在局部滚动。
- 英文采用系统 Segoe UI、中文回退到微软雅黑，等宽族优先使用真正的等宽字体；正文行高统一，图片标题不重复显示。
- 回答优先一句结论；只有多项数据才用表格，不重复标题/引用/总结，不强制给简单问题套章节。
- `dist/Agent-layout-light.png` 与 `dist/Agent-layout-dark.png` 是真实 egui 字体与网格的软件离屏渲染预览，所用数字是排版示例，非 CFD 计算结果；不替代 Windows 原生 GPU 窗口验收。
- 重建预览：设置 `QFLUX_UI_SNAPSHOT_DIR` 后执行 `cargo test visual_snapshots -- --ignored`。正常回归默认跳过这一文件导出测试。

参考资料：[UI/UX Pro Max](https://github.com/nextlevelbuilder/ui-ux-pro-max-skill)、[Carbon 表格尺寸与居中规范](https://www.carbondesignsystem.com/building-blocks/core/components/data-table/specifications)、[GOV.UK 数值列对齐](https://design-system.service.gov.uk/components/table/#numbers-in-a-table)、[Windows 字体层级](https://learn.microsoft.com/en-us/windows/apps/design/signature-experiences/typography)。

### 后处理阶段修复（2026-11-21）

- 已进入求解上下文时，提出查看结果、云图、流线或统计结果的请求即进入「后处理」；不再一直停在「求解计算」。
- 普通 Python 绘图脚本和 MCP 后处理工具采用同一套阶段更新。只有工具成功且生成有效图片、非空统计表或报告时，才记录后处理产出完成；只写脚本或工具失败不算完成。
- 合并流场属于求解结果整理，不能直接把全部流程标为完成。后处理阶段独立于残差验收，生成图片不会把 `solve_done` 改成通过。
- 恢复旧案例时，结合成功后处理记录和现有结果文件修复漏记的阶段；若随后又重新求解，之前的后处理记录不作为本轮完成凭据。
- 回归验证：88 项通过，1 项离屏预览测试默认跳过；Windows 原生窗口验收仍受宿主 Computer Use 服务超时阻塞，详见 `dist/native-window-diagnostics-20261121.md`。

### 输入区横向工具栏（v0.1.11）

- 模型选择与“过程窗口”在输入框上方同一行并排，右侧保留快捷键或用量提示；输入区减少一行高度。
- 默认宽度 560px 与最小宽度 440px 均可并排，长模型名截断显示，右侧提示可悬停查看完整内容。
- 已复查实际 egui 离屏预览，并通过既有最小窗口、队列及发送交互回归；最终串行全量为 **136 passed / 0 failed / 3 ignored**，并发模拟接口测试的不稳定记录见验证说明。
- 生成预览：设置 `QFLUX_TOOLBAR_SNAPSHOT_DIR` 为输出目录，再运行 `cargo test --locked ui::snapshot::visual_snapshots -- --ignored`。预览用于检查真实绘图布局，不能代替原生窗口截图验收。

### Key 保存与分发（v0.1.10 / Windows）

- 首次使用 Key 为空，需填写自己的凭证。同一个 Windows 账户在同一台电脑上保存后可以记住；不把 Key 写入 `config.json` 或便携包。
- Key 按接口地址保存到当前账户的 Windows 凭据管理器，使用 `CRED_PERSIST_LOCAL_MACHINE`，不启用跨电脑漫游；复制 EXE 或配置文件不复制该凭据。修改接口地址会清空草稿中的旧 Key，避免误发给新接口。
- 旧版配置内的明文 Key 不自动沿用，也不自动导入系统凭据；启动时移除该字段并提示在本机重新填写。其他工具、路径与扩展配置保留；配置不可写时仍拒绝加载旧 Key，并提示清理未完成。
- 设置中“清空”只修改草稿，点击“保存”才移除此接口的本机凭据。取消设置保留原配置；保存和取消后恢复密码掩码。
- Windows 凭据不可读/不可写时给出错误，不降级为明文保存。配置写入失败会尝试回滚本次凭据更新。
- 分发前可运行 `python validation/credentials/verify_release.py --binary target/release/qflux-agent.exe --evidence <新的证据目录>`，核对当前源码/程序不含本机凭证，并对真实 EXE 执行空白配置与旧配置启动测试。可选 `--zip` 检查便携包。
- 本轮回归 **136 passed / 0 failed / 3 ignored**。原始收到方 EXE 未取得，未复现其来源；本机 v0.1.8/v0.1.9 程序扫描未检出本机 Key。已共享的旧 Key 应在对应服务端撤销后换新，程序更新不能撤回已共享凭证。
- 以上安全存储适用于 Windows；Linux 继续原有配置持久化机制，本轮未增加或验收 Linux 系统密钥环。更多证据与边界见[凭证验证说明](validation/credentials/README.md)。

### 历史案例归档与删除（v0.1.9）

| 卡片右下角入口 | 行为 |
|---|---|
| 归档 | 从普通历史列表隐藏；保留整个案例目录与原文件，在“已归档”页可恢复 |
| 恢复 | 在“已归档”页恢复到普通历史列表；重启不会自动打开已归档案例 |
| 删除 | 先显示案例名称和完整目录，确认后永久清理该案例文件夹及全部内容 |

- 归档状态保存在工作目录的 `.agent-history.json`，不移动或修改案例内文件；这是历史列表管理，与 `04_results/runs` 中的求解结果归档用途不同。
- 仅管理当前工作目录下带 `00_agent` 的直接子案例或有删除残留记录的案例；拒绝工作目录本身、外部/嵌套路径、链接和联接目录入口。确认后目录被替换时停止操作。
- 任务运行时禁用管理按钮。目录操作与 Agent 命令在后台串行执行，界面显示处理状态；待发送消息保留并暂停，避免向已删除目录写入新内容。
- 删除文件被占用时可能已有部分文件删除；界面持续显示原因，并保留“删除未完成”入口供关闭占用程序后重试。删除当前案例后退出该案例上下文。
- Windows 回归 **123 passed / 0 failed / 3 ignored**；15 项新增非忽略测试覆盖归档持久化、文件不变、删除范围、文件占用重试、链接边界、确认交互和队列隔离。仅操作临时合成案例，未删除用户真实 CFD 数据。
- 已检查实际 egui 离屏绘图和指针事件；Windows Computer Use 窗口枚举持续超时，原生窗口鼠标与截图验收未完成。复现与限制见[历史管理验证](validation/history/README.md)。

### 消息排队、立即插入与过程窗口（v0.1.8）

- 任务运行时输入和附件可继续发送；“加入队列”按先后执行。队列最多 32 条，可编辑文字、删除和上移；编辑为空的消息会暂停等待处理。待发送队列只保存在当前应用内存中，重启不自动执行。
- 点击草稿或待发送条目旁的 **↪**，中断当前回答或本次本地工具操作，确认旧操作结束后优先处理该消息；保留对话上下文、已验收进展和其他排队消息。未完成的工具调用分片不会执行，旧请求不再发布文本。
- “停止”停止当前轮并暂停队列；失败也会暂停，点击“继续队列”恢复。队列绑定案例，切换到其他案例不会自动执行旧消息。
- OpenAI 兼容接口和 Ollama 均支持在等待首字、流式输出和工具分片期间取消本地 HTTP 请求。不保证服务端停止计费或停止后台推理。
- MCP 请求发送标准取消通知，并等待原请求响应。服务端不支持取消或状态不确定时暂停队列，核对外部工具状态后再继续，不能把关闭本地等待当成外部计算已停止。
- 设置页分别勾选“建模时显示 FreeCAD 窗口”“划分时显示 Gmsh 窗口”；默认关闭，旧后台方式继续可用。输入区的“过程窗口”可选择“按设置／本次打开／本次关闭”，该选择随每条待发送消息保存，不修改全局工具偏好。
- FreeCAD GUI 默认从 FreeCADCmd 同目录定位，也可另填 GUI 路径；执行原建模脚本，在顶层步骤完成后刷新已有文档。只有内核 Shape、没有 GUI 文档的脚本可能只显示空视图，需通过文档对象展示关键几何；单次复杂布尔运算仍可能阻塞重绘。
- Gmsh 可视化使用能导入 `gmsh` 且支持 FLTK 的外部 Python，默认 PATH 中的 python，可在设置页指定。显示真实的 1D/2D/3D 生成阶段和日志；使用该 API 的实际版本，可能与 gmsh.exe 版本不同，日志会注明。
- 可视模式执行一次真实操作，结束后窗口保留供查看，Agent 不必等你关闭窗口才继续独立产物校验。运行中关闭工具窗口且未提交完成状态时按失败处理；Agent 只结束自己本轮启动的进程树。输入区“查看工具窗口”在 Windows 可切回该窗口，其他平台提示通过系统任务栏切换。
- 自定义几何/网格参数模板尚未适配原生过程窗口，开启时明确拒绝，避免忽略用户参数。关闭过程窗口后继续使用原模板。此实现不内嵌 CAD、网格生成或 CFD 算法。

### 全链路审计修复（v0.1.7）

- 外部退出失败、校验失败、启动失败均向模型和步骤返回失败；关闭输出管道后仍响应超时和取消。
- 几何必须本次生成/更新并由独立 FreeCAD 进程回读；网格由外部 Gmsh API 检查维度、非零单元、有限坐标、命名、尺寸和 SICN。网格质量问题只报告，不承诺自动修复。
- `run_mesh` 默认 3D，2D 显式传 `dimension=2`。网格尺寸写入 `.geo` 或参数模板，未知字段和非法参数类型会拒绝。
- 每次前处理在 `03_project/qflux_runs/<ID>` 保存源 QFX 副本、SHA256 和独立 core/case/data，`03_project/active_run.json` 选择当前运行；源 QFX/核心 CASE 改变后必须重新前处理。
- 求解完成要求：进程正常结束、残差有限且非负、非初始化完整场与残差迭代一致、本次输出有更新、官方 API 独立读取成功。同时对比 Agent 门槛与工程实际逐方程门槛，不使用更宽松标准绕过原生要求；守恒、稳定性和物理精度仍须另行验收。
- **设置 → 工具 → QFLUX → 结果校验 Python** 填入与 `qfxPyApi` ABI 匹配的外部 Python；本机实测为 `D:\CFD_Tools\qflux_py38\python.exe`。其他机器填写自己的运行时，不复制本机路径或厂商 DLL。也可通过 `configure.qflux_check_exe` 设置。未配置或校验失败时会提示“进程结束但结果未验收”，不标完成、不归档。
- QFLUX 结果回读与求解器共用环境脚本。修复 Windows `.bat` 路径二次转义；带空格脚本路径已完成真实串行复验。独立校验进程当前限时 2 分钟，超时会拒绝验收；超大工程需另行验证时限和资源需求。
- 网格默认校验要求 PATH 中的 `python` 能导入 `gmsh`。设置页“产物校验设置”可另选校验解释器/程序；几何默认使用配置的 FreeCAD。自定义参数支持 `{exe} {script} {input} {report} {case_dir}`，校验器须写 JSON 报告，包含 `kind`、`valid`、`input_sha256` 及真实的面/单元/字段信息；场报告另含 `qfx_sha256`。未验证的文件不会冒充已完成产物。
- 归档按版本写入 `04_results/runs/<ID>`，`latest.json` 记录最新位置、文件哈希和来源。旧结果保留，结果页优先当前归档，历史版本可从目录查看。后处理脚本应使用工具返回的实际归档路径。
- Windows Gmsh 对案例内输入/输出使用等价相对路径，已实测绕开中文目录下的绝对路径问题；不保证所有版本均支持中文文件名。

本轮真实复验与缺陷逐项状态见 `validation/repair` 测试脚本及交付修复报告。自定义校验器应独立调用对应外部工具，不在 Agent 中实现几何、网格或求解算法。

## 3. 配置

- 配置文件：Windows `%APPDATA%\QFluxAgent\config.json`；Linux `~/.config/qflux-agent/config.json`（受 `XDG_CONFIG_HOME` 影响）。
- 默认后端为 OpenAI 兼容（DeepSeek）；可在设置页切换为本地 Ollama，两种配置各自独立保存。
- 文件缺失或损坏时自动回退默认配置，并在聊天区给出提示。
- 界面设置与「用自然语言改配置」写同一份配置；`configure` 工具支持改几何/网格/QFLUX/核数/LLM 等字段（只传需要改的）。

## 4. 外部工具适配（可插拔）

几何与网格工具通过「可执行文件 + 参数模板」接入，替换工具只需改模板，不需要改代码。
运行前会做占位符替换（含空格的路径会自动加引号）：

| 占位符 | 含义 |
|---|---|
| `{exe}` | 该工具的可执行文件路径 |
| `{script}` | 几何脚本路径（默认在案例目录自动查找 `.py/.FCMacro/.bas/.swp/.scr`） |
| `{input}` | 网格输入文件（自动查找 `.geo/.step/.stp/.brep/.iges/.igs/.msh`） |
| `{output}` | 网格输出（默认 `<案例目录>/mesh.msh`） |
| `{case_dir}` | 当前案例目录 |

默认模板：

```
几何："{exe}" "{script}"
网格："{exe}" -3 -o "{output}" "{input}"
```

其他工具示例（在设置页或对话里改即可）：

| 工具 | 模板 |
|---|---|
| SolidWorks（宏） | `"{exe}" /m "{script}"` |
| Gmsh（指定尺寸） | `"{exe}" -3 -clmax 2 -o "{output}" "{input}"` |
| ICEM CFD（批处理） | `"{exe}" -batch "{script}"` |

> 几何脚本由智能体按需求生成（FreeCAD 默认使用 Python 脚本，经 `freecadcmd` 执行）；若使用 SolidWorks 等需要宏/脚本的工具，请在对话中说明脚本格式。

## 5. QFLUX 流程

| 阶段 | 实际命令 |
|---|---|
| 前处理 | `uiToCore <当前运行>/input.qfx <当前运行>/core/case <当前运行>/core/data` |
| 分区 | `partition -n <cores> -t <data_time> -d <当前运行>/core/data <当前运行>/core/case/<CASE>.memory` |
| 求解（并行） | `<mpi> -n <cores> <qcore> -p --partall 2 -d <当前运行>/core/data [额外选项] <当前运行>/core/case/<CASE>.memory` |
| 合并（并行） | `recombine -n <cores> -t <data_time> -d <当前运行>/core/data <当前运行>/core/case/<CASE>.memory` |

“当前运行”为 `03_project/active_run.json` 指向的 `qflux_runs/<ID>`；仅无运行记录的旧案例兼容原 `03_project/core`。损坏或未完成的当前运行不会静默回退到旧 CASE。

- MPI 留空或核数设为 1 时走串行链路：跳过 `partition.exe`（本机程序要求 `n >= 2`），直接运行 `qcore -d <data> [额外选项] <CASE>.memory`；`qcore` 会直接写结果，Agent 跳过 `recombine.exe`，但仍执行残差验收和结果归档。并行模式下才执行上表中的 partition 和 recombine 命令。
- 不同 QFLUX 版本或工程的 memory 文件名可能是 `SaveData.memory`，也可能按 QFX 内部案例名命名；运行时优先选择 `SaveData.memory`，否则要求 `core/case` 中恰好只有一个 `.memory` 文件。
- `qcore` 退出码为 0 只表示进程正常结束。智能体还会读取 `core/data/*-Residual.dat`，跳过 `iter`、`walltime`、`lefttime` 列，检查所有区域末行残差是否有限且不超过默认阈值 `1e-4`；缺残差、NaN/Inf 或未达阈值时标记失败，不归档本次结果到 `04_results/`。阈值与分区/合并数据时刻可通过 `configure` 的 `qflux_residual_tolerance`、`qflux_data_time` 设置。
- 环境脚本存在时，Windows 用 `cmd /C call "<env.bat>" && 命令`，Linux 用 `bash -lc 'source "<env.sh>" && 命令'`，以正确加载许可证与运行时库。
- 每次执行都会写入 `<案例目录>/logs/agent-YYYYmmdd-HHMMSS.log`，界面卡片可展开查看实时输出，也可让智能体「看最后 60 行」。
- 求解可能长时间运行；`writeControl = atEnd` 的案例中途停止不会产出流场文件（QFLUX 自身行为，非本工具限制）。

## 6. 智能体能力（27 个工具）

- 配置与状态：`configure`、`get_state`、`create_case`、`update_plan`
- 文件：`write_file`、`write_files`、`read_file`、`list_files`、`read_pdf`
- 几何与网格：`run_geometry`、`run_mesh`
- 求解：`qflux_validate`、`qflux_execute`（GUI 宿主直通）、`qflux_run`、`qflux_job`、`qflux_verify`
- 可验证（v0.1.59）：`qflux_precheck`（求解前预检与豁免）、`qflux_diagnose`（失败诊断，beta）、`qflux_report`（证据报告 / 复现卡）
- 可比较（v0.1.60）：`qflux_sweep`（参数扫描）、`qflux_compare`（多方案对比）、`qflux_template`（模板库 / 标准检查）
- 命令与进程：`run_command`、`stop_process`、`get_output`
- 知识库：`search_kb`、`read_kb`

模型以 Function Calling 方式调用工具，单轮最多 12 次工具往返；上下文保留最近 40 条消息。

`qflux_job` 有 7 个动作：`start`（提交离线 QSolver）、`status`、`wait`、`monitors`、`verify`、`stop`（中止排队中/求解中的本任务进程，保留产物、不自动重投）、`resolve_failed`（仅 `unknown`/`untracked` 可用，必须填写 1–200 字原因，把异常记录收口为失败）。结果文件页的「求解任务」面板与这些动作共用同一份只读状态，面板本身不提交任务。

### PDF 读取（v0.1.58）

`read_pdf` 用 Rust 原生 `lopdf` 抽取**文本层** PDF，工具、聊天附件、知识库三条链路共用同一抽取器与缓存：

- 参数：`path`（必填，`.pdf`）、`page_start`（从 1 起）、`page_count`（默认 5，最多 20）、`offset_bytes`（优先于 `page_start`，按上次返回的全文绝对偏移续读）、`max_bytes`（默认与最大 7168）。
- 返回：文件与页范围、总页数、抽取状态、缓存是否命中、带 `[[page:N]]` 页标记的正文、告警、下一次续读游标；单次输出不超过 8 KiB，只在完整字符/行边界截断。
- 缓存：有案例写 `00_agent/pdf_text/<sha256>.txt` 与同名 `.json`，无案例写工作目录 `_previews/pdf_text/`；按源文件 SHA256 与抽取器版本失效，原子写入。
- 上限：单文件 64 MiB、2000 页、单篇抽取文本 32 MiB；超限直接给结论，不做全量解析。
- 附件：PDF 导入案例后自动抽取前 3 页或前 2000 字节（先到者为准），在发给模型的消息中显示「内容预览（截断）」、总页数与抽取状态，并提示用 `read_pdf` 读取完整内容；抽取失败只给结论，不阻断发送。
- 知识库：识别 `.pdf` 并把抽取文本纳入列表、`search_kb`（命中标注行号与可判定页码）与 `read_kb`；失败或超限的 PDF 在设置页显示状态与原因，但不参与检索；抽取文本超过 2 MiB 时显示「可检索（已截断至前 2 MiB）」。缓存按源文件 SHA256 与抽取器版本失效。
- 失败分级：`encrypted`（不带解密，请提供无密码版本）、`no_text_layer`（疑似扫描件，需先 OCR）、`font_missing`（字体缺少 ToUnicode，文本可能乱码）、`corrupt`、`empty`、`too_large`、`unsupported`。任何失败都不返回空文本冒充成功。本版不做 OCR、解密、版面/表格还原与图片抽取，也不执行 PDF 内嵌脚本、动作或外链。

### 可比较（v0.1.60：B1–B3 + S2 收口）

本版主题是「可比较」：在 v0.1.59 的可验证基础上，支持参数扫描、多方案对比与模板库，并收口 13 条遗留 S2。P1（B4 审计/审批、B5 LLM 预算、B6 运行差异）按范围顺延 v0.1.61；其中 S2-07 的重跑审批详情与审计导出已先行落地。

- **B1 参数扫描 v1**：`qflux_sweep` 一次规划 2–5 个工况，支持 `params` 数组或 CSV；参数只接受白名单字段（核数、迭代上限、残差阈值、入口速度、转速、网格单元数、密度），非法映射在执行前拒绝。默认串行，单 run 独立目录/日志/状态/复现卡；已完成 run 续跑时跳过，单 run 失败不影响其他 run。真实模式尚未接入许可证/并发探测，统一标记 `not_started` 并提示人工确认，不产生假失败，也不暗示“有证就会自动跑”。
- **B2 多方案对比 v1**：`qflux_compare` 汇总对比表，选择 baseline 后计算残差与监控指标 delta，并把差异定位到设置/输入/结果具体字段；`action=export` 导出离线 HTML + CSV 到 `04_results/reports/`，不联网、不启动求解，数值直接来自扫描状态文件。
- **B3 模板库 / 标准检查 v1**：内置求解器、边界、材料、网格、修复 5 类模板（`assets/templates/`），均带版本、来源与适用范围；`qflux_template` 支持 list/show/apply/import/export/check。案例引用固定版本写入应用控制目录的 `template-control/<案例键>/applied.json`（不在案例内，模型不能通过 `write_file` 伪造引用），模板升级不会静默改写历史案例；导出写到案例 `04_results/templates/export/`。预检新增 R9 偏差规则，输出 warning/blocker 与证据。
- **S2 收口**：13 条逐项有状态，记录见 `validation/release/v0.1.60-status.json`。S2-05（真实链路 Bench/CI 许可证）与 S2-06（V-1 真机回读）因环境缺失记 `BLOCKED`，不得当作 `PASS`；其余 11 条 `PASS`。
- **Bench 扩展集**：`cargo run --locked -- --bench extension --out validation/bench/out` 运行 B1/B2/B3 契约用例，单独写入 `bench-extension.json/html`，不替换发布门禁的 12 条 mock 基线。

### 可验证（v0.1.59：A0–A5）

本版只做「可验证」的 P0 能力，不包含参数扫描、模板库、审批 UI、Reviewer、MCP Server、语音、生成式几何、云/HPC 与代理模型。

- **A0 边界面命名表**：随包示例与技能统一到 `inlet`、`outlet`、`interface_inlet_stationary/rotating`、`interface_outlet_stationary/rotating`、`Wall`；旋转参考系按网格区声明（`reference_frames[].zone`），不再用 `Wall_rotating` 之类的壁面名区分；QFLUX 参考系接口只接受边界名，同名 `Wall` 跨区无法表达，适配器与预检在 V-1 回读前直接拒绝（不再静默跳过），并按「待裁定」记录；命名表只保留唯一例外 `interface_rotor_stator_stationary/rotating`（内部交界面，默认不启用，须 V-1 真机回读后显式启用）。旧名（`wall_*`、`if_rotor_*`）只读兼容并提示迁移，新示例/模板/报告不再出现逐面壁面名。命名表以 `assets/skills/*/references/boundary-names.json` 为单一来源，脚本在运行时读取，Rust 侧 `src/boundary_names.rs` 编译期内嵌并用测试保证两份副本一致。
- **A1 求解前预检**：`qflux_precheck` 按 8 类规则（单位/量纲、边界与交界面配对、材料物性、初始场、网格-物理匹配含 y+ 与边界层、流量/能量守恒与检测面、求解器与 MRF 参考系、文件与命名口径版本）只读检查，输出 blocker/warning/info、证据路径与可执行建议；缺少某类证据时如实降级为 info，证据字段存在但无法解析时以 `R5_YPLUS_UNKNOWN`/`R6_CONSERVATION_EVIDENCE_UNKNOWN` 明示，并把证据指针指向实际命中的 JSON 字段。存在未豁免 blocker 时程序在进入 Solve 前强制拦截。所有能启动求解的入口共用同一闸门：`qflux_run solve`、`qflux_job start`、GUI `qflux_execute`、MCP `run_qfx_python` 中的求解脚本，以及 `run_command` 直接调用求解器/`mpiexec` 或 `03_project/qflux_runs` 脚本，均先过预检与重跑额度，没有旁路。豁免按 `code` 校验、理由与操作者必填，带作用域与有效期（默认 7 天、最多 30 天），追加写入 `00_agent/precheck/waivers.json` 且可撤销；空案例没有任何证据时以 `R0_NO_EVIDENCE` 阻断。结果页「预检与证据」卡片支持运行预检、一键跳到证据文件、查看/撤销生效豁免、生成报告与导出复现卡。
- **A2 失败诊断（beta）**：`qflux_diagnose` 基于日志、残差序列与任务状态给出最多 3 条根因候选、证据片段、最小修复建议与置信度，覆盖输入路径、许可、MPI、内存、网格、边界、发散、版本、GUI 宿主等类别。没有正式错误码，因此结论按「诊断助手」口径，不宣称已定位根因。证据行按字符边界截断，用户目录/邮箱/IP/长令牌在进入模型前脱敏，原始 `source.log` 仅留本地。出现运行期失败诊断后，任何重跑都必须由用户在界面确认；申请文件写入应用配置目录（不在案例内，`write_file` 对所有路径拒绝写入该控制文件），模型自签 `confirm_rerun=true` 无效。授权一次后仍失败即停下，额度按归一后的真实阶段（solve/partition 等）约束。
- **A3 证据报告**：`qflux_report` 生成自包含离线 HTML（概览、工况设置、网格质量、残差数值及原生窗口图片、验收证据哈希、复现卡、预检与诊断结论、限制声明），写到 `04_results/reports/`，不联网、不启动求解，数值全部来自案例落盘文件。图像必须匹配当前工程和末场，像素检查不通过的图片不嵌入；缺图明确标注，不离屏导出或重绘。固定单区层流案例在设置、末场和独立回读匹配时列出同末步流量、不平衡率、静压差及四项残差。默认同步生成同名 `*.card.json`，无需额外请求独立卡。
- **A4 复现卡**：同一命令的 `card_only=true` 导出 `00_agent/repro/card.json`，记录版本、输入哈希、环境、阶段状态与命名口径；易变字段不参与确定性哈希，同一案例重复生成哈希一致。
- **A5 Bench v0**：一条命令跑完 mock/契约层 12 个任务，另 12 个真实层任务明确记为 `not_run`（规划 24 / 已实现 12 / 未运行 12），输出 JSON + HTML：

```bash
cargo run --locked -- --bench mock --out validation/bench/out
```

  验收指标全部由本次运行计算并写入 `acceptance`（预检召回、误报、诊断 top-3、报告 20/20、复现 3/3），JSON 含 `cases[]` 明细；报告另含通过数、首次通过率、调用次数、人工干预次数、耗时、失败类别与上一版本对比；token 在契约层记为 0 并注明原因。真实层无 CI 许可证只记 `not_run`，需人工抽样，本版不宣称全链路自动验收。

**自测口径（v0.1.60）**：`cargo test --locked` 为 **425 passed / 0 failed / 3 ignored**；Bench 契约层保持 12/12，扩展集（B1/B2/B3）全部通过；真实层 12 项仍为 `not_run`（S2-05 BLOCKED）。V-1 真机回读仍为 `BLOCKED`（S2-06），命名表唯一例外保持默认关闭。

## 7. 安全限制

- 文件读写只允许在工作目录与当前案例目录内（路径做词法归一化，拒绝 `..` 逃逸）。
- `run_command` 拦截明显危险的命令（如格式化磁盘、递归删除根目录等黑名单）。
- API Key 仅保存在本地配置文件，界面摘要中脱敏显示。

## 7.1 内嵌测试桩（v0.1.47 起）

给外部 Agent（Codex 类、Trae 等支持 stdio MCP 的客户端）提供真实窗口内的交互巡检与视觉验收能力。

启动方式（仅显式开启，正常启动不受影响）：

```powershell
# ui profile：Mock LLM + 假宿主，毫秒级回放，不碰真实模型与 CFD；工作区自动落在临时目录
.\target\release\qflux-agent.exe --test-harness --profile ui

# e2e profile：真实 LLM、真实 MCP 宿主与真实求解
.\target\release\qflux-agent.exe --test-harness --profile e2e

# 其他参数：--hidden 只做状态树巡检；--scenario text|tool 控制 Mock 回放；--allow-destructive 放行停止/删除类控件
```

MCP 客户端配置示例：

```json
{
  "mcpServers": {
    "qflux-harness": {
      "command": "C:\\QAgent\\target\\release\\qflux-agent.exe",
      "args": ["--test-harness", "--profile", "ui"]
    }
  }
}
```

工具（8 个）：`harness_state`、`harness_screenshot`、`harness_click`、`harness_wheel`、`harness_type`、`harness_key`、`harness_resize`、`harness_wait`。

- 语义 ID 统一为 `h:<页面>.<区块>.<控件>`；列表项拼业务键（技能名、文件名、记录 ID），同帧重复 ID 会出现在状态树 `duplicate_ids` 中。
- 事件注入发生在 `raw_input_hook`（begin_pass 之前），指针、滚轮、键盘状态与真实输入一致；输入前必须先点击让控件聚焦，测试桩不猜焦点。
- `--hidden` 下窗口不渲染，截图不可用；文件对话框、系统剪贴板、窗口焦点不在这套注入的覆盖范围内。
- 破坏性控件（含 stop/delete/clear/cancel/reset/resolve 关键词）默认拒绝点击，需要 `--allow-destructive`。

## 8. 从源码构建

### 依赖清单

| 平台 | 依赖 |
|---|---|
| 通用 | Rust 1.88+（`lopdf 0.48` 的 MSRV；本项目在 1.92 验证）、`cargo` |
| 运行时（本地模型） | Ollama 0.4+，并已 `ollama pull` 一个支持 tools 的模型（默认 `qwen2.5:7b`） |
| Linux 构建 | `build-essential pkg-config libx11-dev libxkbcommon-dev libgl1-mesa-dev libwayland-dev` |
| Windows 交叉编译 | `gcc-mingw-w64-x86-64`，并 `rustup target add x86_64-pc-windows-gnu` |

Rust 依赖：`eframe/egui 0.31`（glow 渲染）、`reqwest 0.12`（blocking + rustls，无需 OpenSSL）、`serde/serde_json`、`anyhow`、`chrono`、`rfd`（文件选择）、`encoding_rs`（GBK 容错）、`lopdf 0.48`（PDF 文本层抽取，MIT，关闭默认特性；已锁定在 `Cargo.lock`）。

### 构建命令

```bash
# Linux 本机构建
cargo build --release
./target/release/qflux-agent

# Windows 交叉编译（Linux 上产出单文件 exe）
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
cargo build --release --target x86_64-pc-windows-gnu
cp target/x86_64-pc-windows-gnu/release/qflux-agent.exe dist/
```

```powershell
# Windows 原生构建
cargo build --release
# 产物：target\release\qflux-agent.exe
```

### 测试

```bash
cargo test --locked                  # 并发
cargo test --locked -- --test-threads=1   # 串行
```

v0.1.61 Windows 回归及真实案例结果见[验证记录](validation/README.md#v0161)。

历史 v0.1.60 结果：**425 passed / 0 failed / 3 ignored**（v0.1.59 基线 395）。3 个 ignored 为既有显式用例（真实工具驱动、Markdown 离屏预览、历史页离屏预览），新增功能测试未被忽略。

覆盖：配置读写与兼容回退、参数模板解析（含 Windows 反斜杠路径）、QFLUX 命令组装、路径越界拦截、
文件读写工具、日志截断、离线任务列表/中止/异常处置、PDF 抽取分级与缓存失效，以及内置 mock OpenAI 服务的端到端测试（流式解析 + 工具调用 + 文件落盘）。

## 9. 目录结构

```
src/
├── main.rs        入口：窗口属性（无边框/置顶/可缩放）、图标、参数解析
├── config.rs      配置结构、默认值、持久化、脱敏摘要
├── llm/           模型接入（mod / openai / ollama / transport）
├── agent.rs       智能体线程外壳；agent/ 拆分 turn/context/host/recovery/tools_ui
├── tools/         27 个工具的实现与 Schema、路径安全（files/commands/solver/…）
├── workflow.rs    流程状态机、步骤记录、输出尾部缓存
├── workflow_config.rs  声明式阶段校验、白名单与越界检查
├── solver_job.rs  离线任务：提交、状态、监控、校验、中止、异常处置
├── pdf.rs         PDF 文本层抽取、失败分级、缓存与 read_pdf 工具
├── kb.rs + kb/    知识库文档索引与检索（含 PDF、页码）
├── atomic_file.rs 原子写（同目录临时文件 + 替换，不保留 .bak）
├── diagnostics.rs 运行环境诊断汇总
├── process.rs     子进程执行：流式输出、编码容错、可取消、进程树结束
├── adapters.rs    几何/网格模板适配器、QFLUX 命令组装、环境脚本包装
├── prompt.rs      系统提示词（QFLUX 知识 + 工具规范 + 环境摘要）
├── ui.rs          悬浮窗 UI 状态、事件处理与页面布局
└── ui/            对话、任务面板、历史、设置、队列、窗口外壳、组件、主题与交互回归
```

## 10. 已知限制

- 首版以 FreeCAD + Gmsh 为默认链路，其他几何/网格工具需按第 4 节配置模板与脚本格式，未做逐个实测。
- 本地 7B 模型的工具调用与长流程规划能力弱于云端大模型；复杂任务建议 `qwen2.5:14b` 及以上，或临时切到 DeepSeek。
- 未内置超算作业提交（SLURM）；需要时可在对话中让智能体用 `run_command` 调 `ssh`/`sbatch` 扩展。
- QFLUX 许可证与真实求解精度需在目标机器上验证；本仓库的自动化测试使用 mock 模型服务，未覆盖真实求解。
- 折叠窗口为 300×58，展开窗口支持缩放（最小 440×600）。
- PDF 仅支持文本层：扫描件需先 OCR，加密 PDF 本版不解密；不做版面/表格还原、图片抽取、批注与表单处理，也不提供页面渲染或聊天内分页预览。
- 求解任务面板可核对多条历史记录，但不提供并行排队或跨机调度。应用重启后不自动续算。
- 中止只结束本任务记录中的进程并重新读取记录补杀求解进程（结束前核对进程映像名，PID 被其他程序复用时拒绝中止而不是误杀），不删除产物；异常任务（含 PID 被复用、记录已降级为「需核查」的任务）需要人工核查后选择「标记为失败（保留产物）」；若只是读不到进程映像名，任务会保持当前状态并标注「无法确认监控进程身份」，不会被降级，这不是对故障根因的诊断。最近一次离线任务已中止且中止后没有更新末场时 `qflux_verify` 会失败；中止后改用 GUI 重算可正常核验并回填求解完成。
