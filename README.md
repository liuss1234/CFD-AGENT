# QFLUX Agent — CFD 全流程 AI 智能体（桌面悬浮窗）

用自然语言驱动 QFLUX 完成「几何建模 → 网格划分 → 求解计算 → 后处理」四环节全流程。
编译型实现（Rust + egui/eframe），Windows 主程序为单文件 GUI exe；几何、网格、求解及独立回读依赖已安装的外部工具和相应 Python 运行时。

测试入口、实际覆盖和未完成的验收项见[验证说明](validation/README.md)。

## V0.2 多智能体开发分支

设置页勾选「按需派单，每轮最多一批」，保存后发送新消息。原有配置默认关闭此功能。例如「新建案例，让网格专家生成单位立方体的三维 Gmsh 脚本，仅保存，告诉我路径」。简单任务主控可直接执行。

- 主控可以通过 `delegate_task` 选择几何、网格、求解、后处理或优化角色。每条用户消息最多派单一次，复用当前模型和取消信号。专家仅收到角色提示、主控提取的任务（最多 2,000 字符）和显式依赖的产物回执，没有主会话历史、附件、命令行、MCP 或再次派单权限。
- `advice` 只给建议。`save` 由专家调用唯一的角色交付工具，在当前案例新建文件，回读内容并计算 SHA256。主控收到简短回执，无需重发脚本。`run` 在交付后进入对应的执行与独立校验流程。

### 批量派单与依赖

并发专家上限默认为 1，保留单项模式。设为 2 或 3 后，主控可选择 `delegate_batch`，每批 2 至 3 个不同角色，每项消耗一次模型请求，按共享预算控制。普通任务仍可直接执行。

试用指令示例：「新建案例，网格专家生成单位立方体三维网格并运行，优化专家同时保存尺寸候选方案。网格验收通过后让后处理专家根据实际网格路径保存检查脚本。」运行前需配置 Gmsh 和校验器并启用脚本执行。

- 每项指定 `role`、`task`、`action`（save 或 run）。可用 `depends_on` 列出前置角色名。批次开始前检查重复角色、依赖环、权限和调用次数，至少保留一次主控请求。每组先计入全部输入，按剩余预算分配输出上限。
- 同组并行生成，随后由主线程依次写文件、执行和回读。上游失败只阻止依赖它的任务；取消后不再启动后续组。保存仅说明文件写入成功。几何和网格同批运行时，网格必须依赖几何。求解验收可指定 `input: "@mesh"` 并依赖 mesh/run，程序使用本批已验收的网格路径。
- 派单期间持有案例文件锁 `.qagent-engineering.lock`，同版本的写文件、运行命令、建模、划网格、求解及输入验收工具遇锁时直接返回，不自动重跑。锁随句柄释放，空文件可以保留。此锁不控制外部软件、MCP、其他版本或手工编辑。

| 专家 | 保存位置 | run 权限 |
| --- | --- | --- |
| geometry | 01_geometry/*.py | 运行建模脚本，回读几何 |
| mesh | 02_mesh/*.geo | 生成独立命名的 MSH，回读维度、单元数及质量 |
| solver | 03_project/*.json | 依据期望清单回读指定的案例内 QFX、CGNS 或 MSH，不提交求解 |
| post | 04_results/*.py | 仅保存 |
| optimization | 03_project/*.json | 仅保存 |

几何与网格的直接执行需勾选「允许专家直接运行新建的建模和网格脚本」，默认关闭。开关仅控制专家派单入口，主控已有工具权限不变。外部软件以本机用户权限运行，脚本没有系统沙箱。未指定 GMSH_HOME 时，专家默认网格模板为每次运行隔离 Gmsh 配置，避免版本冲突。完整执行记录位于 `00_agent/runs`，已保存脚本不代表验收通过。

- 默认每轮共享 15 次模型调用和 50,000 Token，包含缓存输入，专家输出最多 1,536 Token。聊天输入区上方显示本轮用量，悬停查看会话统计。协作模式关闭 OpenAI 客户端的瞬时错误重试。
- 调用次数按模型请求控制。Token 预算按请求前估算和服务端用量更新，缺少用量时沿用估算。OpenAI 兼容后端需支持 `max_tokens`，Ollama 使用 `num_predict`。分词差异、失败请求及服务端忽略上限都可能导致实际费用偏差。预算仅覆盖本轮主控和专家，不含单独的连接测试与经验整理。
- 预算不足会暂停下一次模型调用，保留已有产物。模型明确报告输出截断时，不执行该响应的工具。需继续时先检查已有结果，再发新消息，避免重复操作。

离线验证使用本地模拟模型。运行 `cargo test --locked isolated_expert_then_engineering_tools` 可检查派单隔离、草稿回传和案例文件写入。运行 `cargo test --locked team::tests` 可检查预算、旧配置和任务参数。`cargo test --locked direct_delivery` 检查主控不会收到脚本正文。另可设置 `QAGENT_GMSH`（Gmsh 可执行文件）与 `QAGENT_GMSH_PYTHON`（可导入 gmsh 的 Python）后运行 `cargo test --locked expert_real_gmsh_roundtrip -- --ignored --nocapture` 验证真实网格流程。

## 1. 已交付产物

本 GitHub 仓库发布源码，`dist/` 中的本机程序、压缩包和诊断文件不纳入 Git。首次克隆后可运行 `cargo build --release --locked`，程序生成于 `target/release/`。下面列出的是本机已经生成的交付文件。

| 文件 | 说明 |
|---|---|
| `dist/Agent-v0.1.13-20261125.exe` | v0.1.13 Windows x64 单文件程序，提示词前缀缓存与上下文压缩优化 |
| `dist/Agent-v0.1.13-win64-20261125.zip` | 便携包，含 Agent.exe、更新说明、输入区预览和散列清单，不含个人配置 |
| `dist/Agent-v0.1.13-win64-20261125.zip.sha256` | 压缩包 SHA256 校验文件 |
| `src/` | 全部源码（含中文注释，可调参数集中在 `config.rs` 文件头部与 `ui.rs` 视觉常量区） |

本机保留旧版程序；当前程序以上述 v0.1.13 文件为准。源码仓库不包含本机案例、私有配置和厂商程序。

## 2. 快速开始（Windows）

1. 双击 `dist/Agent-v0.1.13-20261125.exe`，窗口为无边框悬浮窗，默认置顶。
2. 点标题栏右侧「设置」，填写：
   - **AI 引擎**：`DeepSeek / OpenAI 兼容` → Base URL `https://api.deepseek.com/v1`、自己的 API Key、该接口实际支持的模型名称；
     或选 `Ollama 本地` → 地址 `http://127.0.0.1:11434`、模型 `qwen2.5:7b`（需先 `ollama serve` 并 `ollama pull qwen2.5:7b`，模型须支持 tools）。
   - **几何工具**：名称、可执行文件、参数模板（默认 FreeCAD：`freecadcmd`）。
   - **网格软件**：名称、可执行文件、参数模板（默认 Gmsh）。
   - **QFLUX**：安装根目录（`uiToCore`/`partition`/`qcore`/`recombine` 会自动在根目录、`bin/` 与 `Core/` 下查找），
     MPI 启动器、并行核数、环境脚本（加载许可证的 `.bat`）。
   - **工作目录**：案例都创建在该目录下。
3. 点「测试连接」确认模型可用 → 「保存」。
4. 回到聊天页，直接说需求，例如：
   - `新建案例 airfoil-01，用 FreeCAD 建 NACA0012 翼型并导出 STEP`
   - `用 Gmsh 对这个几何划四面体网格，翼面加密到 2mm`
   - `QFLUX 路径是 D:\QFLUX，用 128 核求解这个案例`

### 界面与快捷键

| 操作 | 方式 |
|---|---|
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

## 6. 智能体能力（12 个工具）

`configure`、`get_state`、`create_case`、`write_file`、`read_file`、`list_files`、
`run_geometry`、`run_mesh`、`qflux_run`、`run_command`、`stop_process`、`get_output`。

模型以 Function Calling 方式调用工具，单轮最多 12 次工具往返；上下文保留最近 40 条消息。

## 7. 安全限制

- 文件读写只允许在工作目录与当前案例目录内（路径做词法归一化，拒绝 `..` 逃逸）。
- `run_command` 拦截明显危险的命令（如格式化磁盘、递归删除根目录等黑名单）。
- API Key 仅保存在本地配置文件，界面摘要中脱敏显示。

## 8. 从源码构建

### 依赖清单

| 平台 | 依赖 |
|---|---|
| 通用 | Rust 1.80+（本项目在 1.92 验证）、`cargo` |
| 运行时（本地模型） | Ollama 0.4+，并已 `ollama pull` 一个支持 tools 的模型（默认 `qwen2.5:7b`） |
| Linux 构建 | `build-essential pkg-config libx11-dev libxkbcommon-dev libgl1-mesa-dev libwayland-dev` |
| Windows 交叉编译 | `gcc-mingw-w64-x86-64`，并 `rustup target add x86_64-pc-windows-gnu` |

Rust 依赖：`eframe/egui 0.31`（glow 渲染）、`reqwest 0.12`（blocking + rustls，无需 OpenSSL）、`serde/serde_json`、`anyhow`、`chrono`、`rfd`（文件选择）、`encoding_rs`（GBK 容错）。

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
cargo test
```

覆盖：配置读写与兼容回退、参数模板解析（含 Windows 反斜杠路径）、QFLUX 命令组装、路径越界拦截、
文件读写工具、日志截断，以及内置 mock OpenAI 服务的端到端测试（流式解析 + 工具调用 + 文件落盘）。

## 9. 目录结构

```
src/
├── main.rs        入口：窗口属性（无边框/置顶/可缩放）、图标
├── config.rs      配置结构、默认值、持久化、脱敏摘要
├── llm/           模型接入
│   ├── mod.rs     统一消息/工具定义与分发、连接测试
│   ├── openai.rs  OpenAI 兼容接口（DeepSeek）SSE 流式 + tool_calls 合并
│   └── ollama.rs  Ollama /api/chat 流式
├── process.rs     子进程执行：流式输出、编码容错、可取消
├── adapters.rs    几何/网格模板适配器、QFLUX 命令组装、环境脚本包装
├── workflow.rs    流程状态机、步骤记录、输出尾部缓存
├── tools.rs       12 个工具的实现与 Schema、路径安全
├── prompt.rs      系统提示词（QFLUX 知识 + 工具规范 + 环境摘要）
├── agent.rs       智能体线程：多轮工具调用循环、历史裁剪、取消处理
├── ui.rs          悬浮窗 UI 状态、事件处理与页面布局
└── ui/            对话、历史、设置、窗口外壳、组件、主题与交互回归
```

## 10. 已知限制

- 首版以 FreeCAD + Gmsh 为默认链路，其他几何/网格工具需按第 4 节配置模板与脚本格式，未做逐个实测。
- 本地 7B 模型的工具调用与长流程规划能力弱于云端大模型；复杂任务建议 `qwen2.5:14b` 及以上，或临时切到 DeepSeek。
- 未内置超算作业提交（SLURM）；需要时可在对话中让智能体用 `run_command` 调 `ssh`/`sbatch` 扩展。
- QFLUX 许可证与真实求解精度需在目标机器上验证；本仓库的自动化测试使用 mock 模型服务，未覆盖真实求解。
- 折叠窗口为 300×58，展开窗口支持缩放（最小 440×600）。
