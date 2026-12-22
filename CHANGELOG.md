# QFLUX Agent 更新日志

## 版本目录

| 版本 | 主要更新 |
| --- | --- |
| [v0.1.70.1](#v01701) | 取消去重、提交恢复、离线工程包复核、阶段版本记录和最小化保护 |
| [v0.1.70](#v0170) | 本机标准执行适配器、TF-QFLUX 原生任务绑定和同一末场回读 |
| [v0.1.69](#v0169) | 自适应工作台、独立求解器草稿、网格与原生出图核验 |
| [v0.1.68](#v0168) | 按验收状态推荐下一步、恢复工程参数、精简模型回执 |
| [v0.1.67](#v0167) | 新建工程、恒物性、边界类型转换、原生保存与宿主去重 |
| [v0.1.66](#v0166) | 单区 HEX8 的 CGNS 导出、命名保持及回读 |
| [v0.1.65](#v0165) | 圆管结构网格、阶段误判、单元类型与用量计量 |
| [v0.1.64](#v0164) | GUI 固定动作、MCP 索引实时校准与后处理复用修复 |
| [v0.1.63](#v0163) | TF-QFLUX GUI 注册、工程识别、原生求解与末场验收 |
| [v0.1.62](#v0162) | 窄窗口对话卡片换行、设置页左右留白与缩放适配 |
| [v0.1.61](#v0161) | 末场验收、脚本预检、层流、复现卡、日志诊断与 Windows 按次授权 |
| [v0.1.60](#v0160) | 参数扫描、多方案对比、模板库与标准检查 |
| [v0.1.59](#v0159) | 求解前预检、失败诊断、证据报告与复现卡 |
| [v0.1.58](#v0158) | 求解任务面板、任务中止、异常状态处理与 PDF 读取 |
| [v0.1.57](#v0157) | 离线求解任务与三维后处理 |
| [v0.1.56](#v0156) | GUI 操作跟踪与工程复用 |
| [v0.1.54](#v0154) | 工程状态校验、读取性能优化与环境诊断 |

## v0.1.70.1

- 本机 TF-QFLUX：独立持久化原生任务的取消意图，区分已受理、明确拒绝和传输未确认。状态查询、重启和换操作号不会重发未决取消。取消受理不等于作业已停止。
- 工程提交：在独占票据与发送之间增加持久化标记。新增只读 `--inspect-submission`，区分未发送、可能已发送、已绑定、待核查。缺少可核对的原始回执时不认领最近任务，不删票重算。
- 新增[离线工程包复核](validation/pipeline/audit_package.py)，对已解压的旧版原件及有包外可信摘要的新工程包按相对路径和 SHA-256 核验，不连接历史窗口。并非迁移后续算。
- 复现卡区分建网 CLI、网格回读 API、各阶段 Python、FreeCAD、QFLUX Core、执行与报告 Agent 版本。版本缺失列入缺项，不使用当前安装环境补写。Cargo 内部版本为 `0.1.70+hotfix.1`，展示号为 `0.1.70.1`。
- 桌面最小化占位尺寸不再触发布局切换；测试桩记录缩放、窗口状态与控件范围。测试和本机适配器共用完整生命周期调度。没有增加新厂商或远程执行。见[候选版验收记录](validation/pipeline/pipe-v0.1.70.1.md)。

## v0.1.70

- 统一软件能力、工作流依赖、执行节点与验收边界。求解器表单按内置目录生成，兼容旧草稿；`--check-pipeline` 仅做结构预检，支持分支汇合、版本化端口和计划文件交接。
- 首个执行器复用 TF-QFLUX 本机 GUI 和 MCP。对新建的单区 HEX8 工程，签收 CGNS、原始网格、几何和工况摘要；提交独占，重启或超时只查询原任务，不自动重算。保留原 11 个动作，另设按任务号核对的取消请求；停止等待不等于原生任务已停止。
- 独立回读非初始化 DAT 后核对本次同末步质量流量、不平衡率、静压差及四项残差。原生图按宿主、批次、工程、DAT、摘要与像素验收。完整报告要求同批速度、静压和残差图；复现卡含版本、运行号、工况、网格和结果证据。
- 修复工程文件移动时路径检查报错、状态查询中断后误用旧成功回执的风险；不再用 MSH 缺少单位字段否定已经过完整米制交接的 CGNS。
- [结构网格圆管真机记录](validation/pipeline/pipe-v0.1.70.md)。没有新增其他求解器、远程执行或付费模型测试。

## v0.1.69

- 桌面端保留悬浮窗与收起条，增加可隐藏助手的工作台及 `--workbench` 启动选项。小窗口、中等宽度与三栏共享任务、输入和队列。
- 新增求解器目录、软件位置设置、JSON 方案草稿。Fluent、STAR-CCM+、OpenFOAM 仅提供配置，不可提交；QFLUX 仍走原有执行链。
- 工作台只读预览实际 MSH 表面、工况、同末步监测值及已核验原生图片。切换案例时隔离异步回执；不为缺失图像生成替代图。
- 修复收起条被提示层遮挡、宽屏输入框按全屏宽度换行、助手与主窗口关闭控件标识重复及深色标题对比度问题。见[验证方法](validation/README.md#v0169-ui)。

## v0.1.68

- [DeepSeek 原生出图复测](validation/README.md#v0168-native)后修复：导出前激活 Residual 图表，按像素拒绝空白窗口图。固定工况报告加入同一末步的质量不平衡、静压差和四项残差，随 HTML 导出同名复现卡。补充历史空图恢复提示及验图脚本目录保护。

- 报告出图修复：切片改用 TF-QFLUX 后处理窗口，残差直接取 Residual 图表窗口。核对工程、末场与原图摘要后原样嵌入；旧离屏图不复用，缺图不补画。多方案对比保留数值，不再从数列绘制曲线。

- [真实圆管复测](validation/README.md#v0168-live)后修复：MSH 已通过时导出并验收 CGNS 后重开误失效；求解器写回 QFX 导致成功状态未能引导独立核验；开头的 Gmsh 错误被末尾进度淹没。增加同末步监测摘要、恢复出图后的报告提示和本地技能路径说明。

- 在本轮工具回执、续聊上下文和 `get_state` 中给出单步建议，复用已验收的文件路径、边界信息和工况。要求模型按用户目标补齐缺项，不自动运行工具。
- 初始化可暂存物性及边界值；后续仍由各固定动作单独执行、回读。按 CGNS、清单、QFX、setup 和 GUI 作业记录判断是否需要复验或等待，保留求解预检和操作编号保护。
- 只折叠模型看到的长篇成功进程输出，不裁剪验收数据和错误。两条实测回执估算减少 62.8%，不是整轮模型用量或费用降幅。见[验证记录](validation/README.md#v0168)。

## v0.1.67

- 真实圆管复测修复：独立回读全 HEX8 的最小体积和雅可比行列式，明确 FreeCAD 毫米单位，在新工程导入前核对 STEP 与米制网格的千倍尺度差。
- 修复单区 CGNS 重新验收后仍缺少 GUI 入口、重建几何未提示重验、查询文档误推进阶段等问题。同步技能说明与四个建工程动作，既有 setup 仍按路径和摘要核验。
- 测试桩状态增加 `busy`、`collapsed`，支持 `--test-token-limit N`；按单次用户消息的实际回传用量在下一请求前暂停，详见[实测与限制](validation/README.md#v0167-live)。
- 新增四个 [GUI 固定动作](validation/windows/qflux-mcp.md#固定动作)，从已验收 CGNS 初始化空白工程、设置恒定密度和动力黏度、转换法向速度入口与压力出口、保存 QFX 及工况清单。首批覆盖单区稳态等温液体层流。
- 绑定宿主、网格和操作编号，按回执提示下一步。修复已选中 GUI 后仍向 MCP 重发宿主准备请求造成的误报。
- 增加离线拒绝路径、真机回读及重复操作测试。详见[验证记录](validation/README.md#v0167)。

## v0.1.66

- 修复五块 O 型圆管网格缺少可保持命名的 CGNS 交接路径。随包技能新增 [export_hex_cgns.py](assets/skills/freecad-gmsh-qflux/scripts/export_hex_cgns.py)，从单区 HEX8 MSH 导出米制坐标和 QUAD4 边界，独立回读并生成 qflux_validate 所需的清单。仅支持明确的库版本、体区和三组边界。
- run_mesh 保留不支持 CGNS 的真实错误，提示改用 MSH；在启用对应技能且回读符合适用条件时提示导出器。是否调用由模型决定，不自动执行或变更工程。
- [测试与边界](validation/README.md#v0166)：本机验证了导出和 TF-QFLUX 网格回读，不代表真实模型完成 GUI 求解。

## v0.1.65

- 修复读取 TF-QFLUX 安装目录就触发求解预检的问题。显式启动求解、实时 GUI 入口和脚本限制仍生效。
- 案例 `02_mesh` 中的 Python 文件误传给 `run_geometry` 时，在调用 FreeCAD 和重置阶段之前拒绝，保留已有几何验收。
- Gmsh 独立回读按目标维度返回 `element_types`；QFLUX 交接报告改用 `validation.cells`，不再把所有体单元总数命名为 `tetrahedra`。读取旧报告的程序需区分这两个版本的字段。
- 加入可调的五块 O 型圆管网格模板及共形性、外表面覆盖、方向与正体积测试；统一内置技能和 GUI 工具的使用优先级。
- `00_agent/timing.jsonl` 按轮记录模型用量覆盖数、未缓存输入、缓存输入、输出、固定动作成败与失败次数。不记录调用参数和消息全文。
- [v0.1.64 真实模型对照及本版回归](validation/README.md#v0165)。用量不足和测试预算截断均保留为未完成，不把本地模板验收算作模型成功。

## v0.1.64

- `qflux_execute` 新增检查工程、导入网格、打开工程、修改常量边界、首次求解、查询状态和导出截面七个动作。查询实时执行；写操作使用唯一编号和既有回执。保留 `code`、`script` 两个脚本入口。
- 在本地 `qflux-mcp` 下，API 索引按模块名、行数和规范化文本的完整 SHA-256 核对。随包索引过期时从已核验声明重建，完整文件存入用户配置目录，向模型返回模块表和命令导航。支持常用短模块名；若 MCP 与本地声明不一致，停止返回旧索引。
- 区分宿主最近任务与当前工程。启动前检查已验收网格、预检、工程与求解目录，已有结果或求解记录时拒绝重复提交。切片绑定核验过的 DAT，导出记录包含字段、范围和文件摘要。
- 同一阶段连续输出图表或报告会更新验收指纹；单独生成证据报告不代表后处理已完成。修复重新打开案例时报后处理缺少验收的问题。
- [操作示例](validation/windows/qflux-mcp.md#固定动作) · [实测范围和限制](validation/README.md#v0164)

## v0.1.63

- 优先使用显式宿主入口或已安装的 TF-QFLUX.exe；拉起后的注册等待预算调整为 90 秒。自动改绑到新窗口时暂停旧脚本。
- 识别旧 tar 和本机 TF-QFLUX 的 HDF5 工程清单，不把普通 CGNS 当作 QFX。
- 实时模式支持在已保存、预检通过且当前窗口路径匹配的独立案例中调用 GUI 原生启动命令。GUI 自己生成核心 CASE，不再要求先完成离线计算。
- 原生 GUI 结果按项目名定位监测目录、临时 CASE 和求解日志，核对任务结束码、末场、迭代与独立回读。CGNS 转换后，只有与当前 setup 来源与哈希匹配的独立验证才记录网格基线。
- 实测方管在保存后重新打开工程的流程通过；直接在导入窗口求解曾发生宿主退出，厂商根因未确认。[验证记录](validation/README.md#v0163) · [MCP 说明书](validation/windows/qflux-mcp.md)

[返回版本目录](#版本目录)

---

## v0.1.62

- 执行计划、工具名称、调用目的及文件路径按剩余宽度换行，工具状态和详情操作保持在卡片内。
- 设置卡片按当前滚动视口统一计算宽度，左右各预留 12 个逻辑点。按钮和开关先占位，模型名、路径及扩展信息使用剩余空间。
- 窄窗缩短工具栏选项，保留完整悬停提示；调整标题栏间距，避免置顶按钮挤压版本号。
- 增加多宽度和不同 DPI 下的卡片边界回归测试。仅调整界面，不更改求解及验收逻辑。

[返回版本目录](#版本目录)

---

## v0.1.61

**求解验收与 Windows 兼容性修复 · 2026-12-17**

1. **完成状态**：`qflux_verify` 与 `qflux_run` 共用独立末场回读。残差达标但 DAT 损坏、缺少运行时或工程来源变化时，核验失败，不保留旧的求解及后处理完成标志。核验不启动求解，但会启动校验进程。
2. **场文件**：为 `pyQFlux.exe file` 显式传递检查请求路径，兼容没有 `__file__` 和 `pyexpat` 的运行时。支持本机 QFLUX 逐区导出的 ASCII 与附加段 Base64 + zlib VTU，检查数据长度、单元数、变量和非有限值，不再要求另外配置 VTK 进程。
3. **设置顺序**：离线脚本导网格、建工程、读写设置及读场与启动求解分开判定。混合脚本出现求解特征仍需预检，实时模式的宿主限制不变。
4. **层流**：显式声明层流时不要求 k、ε；没有声明或模型冲突时保留既有检查。温度和物性检查不变。
5. **复现卡**：按有效 active_run 和已验证阶段的文件哈希选择输入；无绑定时仅合并相同内容的副本。来源冲突、失效或变化不猜选。
6. **日志诊断**：Inf、Infinity、NaN 使用完整数值标记匹配，避免把 EqnSolveInfo 判成发散。候选与证据行使用相同规则。

**Windows 设置**：在“环境诊断”里新增独立管理员 PowerShell 入口。每次手动确认，不保存权限，不自动执行模型指令。测试模式禁用授权确认。

[验证记录](validation/README.md#v0161) · [QFLUX MCP 与脚本说明书](validation/windows/qflux-mcp.md)

[返回版本目录](#版本目录)

---

## v0.1.60

**可比较：B1–B3 + S2 收口**

基线：v0.1.59 r8（22 个补丁，395 passed / 0 failed / 3 ignored，Bench 契约层 12/12）。本版主题是「可比较」：参数扫描、多方案对比、模板库 / 标准检查，并收口 13 条遗留 S2。P1（B4 审计/审批、B5 LLM 预算、B6 运行差异）按范围顺延 v0.1.61；S2-07 的重跑审批详情与审计导出已先行落地。

### B1 参数扫描 v1

- 新增 `src/sweep.rs` 与 `qflux_sweep`：一次规划 2–5 个工况，支持 `params` 数组或 CSV。
- 参数映射白名单：`solver.cores`、`solver.max_iterations`、`solver.max_residual`/`solver.residual_tolerance`、`physics.inlet_velocity`、`physics.rpm`、`mesh.cells`、`material.density_kg_m3`；未知字段、非数值、越界、重复工况名在执行前拒绝并说明原因。
- 默认串行；每个 run 独立 `00_agent/sweep/<id>/runs/<case>/` 目录、`setup.json`、`log.txt`、状态与 `repro.json` 复现卡。已完成 run 续跑时跳过；单 run 失败隔离，不污染其他 run。
- 许可感知：真实模式尚未接入许可证/并发探测，`mode=real` 统一标记 `not_started` 并提示人工确认，不标记 `failed`，也不暗示有证就会自动运行；契约层 `mode=mock` 生成可比较的合成残差与指标，明确不宣称真实 CFD。

### B2 多方案对比 v1

- 新增 `src/compare.rs` 与 `qflux_compare`：对比表包含工况、状态、验收、关键设置、残差与监控指标。
- 选择 baseline 后计算 `delta = 当前值 - baseline`；无 baseline 时明确提示且不计算 delta。
- 差异定位到 `setting` / `input` / `result` 三类字段；`action=export` 导出离线 HTML + CSV 到 `04_results/reports/`，不联网、不启动求解。
- 数值直接来自扫描状态文件，保持单一数据源。

### B3 模板库 / 标准检查 v1

- 新增 `assets/templates/` 5 类内置模板（求解器、边界、材料、网格、修复），均带 `kind/id/version/source/scope/summary/checks`。
- 新增 `src/templates.rs` 与 `qflux_template`：`list/show/apply/import/export/check`。
- 案例通过应用控制目录的 `template-control/<案例键>/applied.json` 固定引用具体版本；该目录不在案例内，模型无法用 `write_file` 绕过 apply/import 伪造引用。新版本不会静默改写历史引用；导入同名同版本拒绝覆盖，导出写到案例 `04_results/templates/export/` 并保留来源与版本。
- 预检新增 R9 规则：`R9_TEMPLATE_SOLVER/BOUNDARY/MATERIAL/MESH/REPAIR` 与 `R9_TEMPLATE_VERSION_MISSING`，输出 warning/blocker 与证据路径。

### S2 收口

| ID | 状态 | 说明 |
|---|---|---|
| S2-01 | PASS | `-en`/`-enco` 与 UTF-16LE/BE 脚本（含/不含 BOM）识别；UTF-8 不误报 |
| S2-02 | PASS | legacy `if_rotor_*` 只读兼容并告警，不再被内部交界面规则阻断 |
| S2-03 | PASS | `Request.root` 增加 serde 默认值，旧 payload 可反序列化，非法类型仍拒绝 |
| S2-04 | PASS | `R2_INTERFACE_MISSING` 补 3 缺失 + 3 正常样本 |
| S2-05 | BLOCKED | 无 QFLUX 测试许可证；12 条真实层 `not_run`，见 `validation/release/S2-05-blocked.json` |
| S2-06 | BLOCKED | 无真机回读环境；例外保持默认关闭，见 `validation/release/S2-06-blocked.json` |
| S2-07 | PASS | 重跑审批含理由/证据/预检编号/操作者/时间；审计 JSONL 导出 round-trip |
| S2-08 | PASS | `minSICN`/`minsicn`/`MinSICN`/`MINSICN` 均可匹配，输出规范键且不重复 |
| S2-09 | PASS | 脱敏覆盖 12 类敏感样本；正常日志不误伤 |
| S2-10 | PASS | 豁免必须绑定预检报告编号与 finding 证据；缺绑定/撤销场景可复现 |
| S2-11 | PASS | 缺 setup 以 `R0_SETUP_MISSING` 阻断，不再降级为 mesh-only 通过 |
| S2-12 | PASS | UTF-16LE 日志（含/不含 BOM）解码后仍能命中诊断类别 |
| S2-13 | PASS | 日志尾部读取处理轮转/截断，不 panic、不丢尾行 |

完整的 B1–B6 与 S2 状态、证据见 `validation/release/v0.1.60-status.json`。S2-05/06 只记 `BLOCKED`，未写成 `PASS`。

### BLOCKED 记录

| 项目 | 状态 | 原因 | 记录 |
|---|---|---|---|
| S2-05 真实链路 Bench / CI 许可证 | BLOCKED | 无 QFLUX 测试许可证，真实层 12 条 `not_run` | `validation/release/S2-05-blocked.json` |
| S2-06 V-1 真机回读 | BLOCKED | 无 QFLUX 真机，内部交界面例外保持默认关闭 | `validation/release/S2-06-blocked.json` |
| Windows 14 条平台专属用例 | BLOCKED | 无 Windows x64 真机 | `validation/release/windows-14-blocked.json` |

以上 BLOCKED 均记录责任人、原因、已尝试证据、下一步与复核条件，不计入 PASS。

### 兼容与安全

- 旧配置、旧案例、legacy `if_rotor_*` 仍可读；新模板/新示例只用 `inlet`、`outlet`、`interface_*`、`Wall`。
- 不新增工程/网格/结果外发；模板导入只读有限目录，导出落案例内；审计与诊断文本继续脱敏。
- 求解入口仍统一经过 `precheck` 闸门；模板与扫描不绕过阶段校验。

### 自测

- `cargo test --locked`：**425 passed / 0 failed / 3 ignored**（v0.1.59 基线 395；3 个 ignored 为既有显式用例）。
- Bench 发布门禁：`cargo run --locked -- --bench mock --out validation/bench/out` 保持 **12/12**；真实层 12 项 `not_run`。
- Bench 扩展集：`cargo run --locked -- --bench extension --out validation/bench/out` 覆盖 B1 映射/三工况/许可、B2 差异、B3 五类模板，输出 `bench-extension.json/html`，不覆盖基线产物。
- Linux 编译告警与基线一致（2 条既有 `dead_code`）。
- Python 技能自测与既有脚本 `py_compile` 仍通过；无 FreeCAD/Gmsh/QFLUX 实跑。

### 升级路径

1. 直接用 v0.1.60 覆盖 v0.1.59 程序；旧案例目录与配置保持可读。
2. 需要模板检查时，先运行 `qflux_template list`，再用 `apply` 固定版本；历史案例不会因模板升级改变引用。
3. 参数扫描默认 `mode=mock` 仅供契约层；真实模式尚未接入许可证探测，切换 `mode=real` 也只会标记 `not_started`，需人工确认许可证后再规划后续真实执行。
4. S2-05/06 在环境恢复后先补跑对应验收，再更新状态；BLOCKED 不得计入 PASS。

### 审核修复（r2）

- **S0 路径穿越**：`qflux_sweep` 的 `base_setup` 与 `sweep_id`、`qflux_compare` 的 `sweep_id` 复用路径校验；基准设置强制留在案例内，编号只允许安全字符；新增两条越界测试。
- **S1 断点续跑**：每个 run 的状态、日志、复现卡与总状态逐次落盘，新增 `status.json`；模拟中断后续跑不重复已完成 run。
- **S1 许可文案**：真实模式统一说明“未接入许可证/并发探测，需人工确认”，不再暗示有证自动运行。
- **S1 模板控制面**：`applied.json` 与导入库移到应用控制目录，模型不可通过 `write_file` 伪造；导出改到案例结果目录。
- **S1 样本集**：`mesh-only` 从正常样本移入缺陷样本（`R0_SETUP_MISSING`），正常样本补足 10 条，误报保持 0/10。
- **S2 批量修正**：mock 对比结论改为 `mock_only`；输入差异改用不含结果的 `input_sha`；浮点差异用相对容差；CSV 完整引号转义；`latest.json` 原子写；每 run 增加状态文件；BLOCKED 责任人填实；R9 证据指针补模板 id 与版本。

[返回版本目录](#版本目录)

---

## v0.1.59

**可验证：A0–A5**

基线：v0.1.58 r6（由 v0.1.57 `5eacff1` 顺序应用 14 个补丁到达）。本版只做发布阻断修复与「可验证」P0，不做参数扫描、模板库、审批 UI、Reviewer、MCP Server、语音、生成式几何、云/HPC 与代理模型。

### A0 随包示例命名表修复（发布阻断）

- 单一命名表：`assets/skills/ceiling-fan-cfd/references/boundary-names.json` 与 `assets/skills/freecad-gmsh-qflux/references/boundary-names.json` 内容完全一致；Rust 侧 `src/boundary_names.rs` 编译期内嵌并测试副本一致性。
- 新命名表：`inlet`、`outlet`、`interface_inlet_stationary/rotating`、`interface_outlet_stationary/rotating`、`Wall`；旋转参考系按网格区声明（`reference_frames[].zone`），不再保留 `Wall_rotating`。命名表只允许唯一例外 `interface_rotor_stator_stationary/rotating`（内部交界面），`enabled_by_default=false`，需 V-1 真机回读后在 `case.json` 的 `exceptions.internal_interface` 显式启用；示例与脚本默认一律不启用。
- 旧名（`wall_blades`、`wall_hub`、`if_rotor_*` 等）只读兼容并提示迁移；新示例、模板、脚本与报告不再生成逐面壁面名。`qflux-handoff.md` 保留旧名表格但移到「历史兼容：旧名（仅只读兼容）」附录。
- 落地文件：`ceiling-fan-cfd` 的 `qflux.setup.example.json`、`mesh.md`、`domain.md`、`solver.md`、`gmsh_surfaces.py`、`qflux_adapter.py`、`make_qflux_config.py`、`self_test.py`、`check_poly_mesh.py`、`build_room_domain.py`、`MeshCeilingFan.java.in`；`freecad-gmsh-qflux` 的 `qflux-handoff.md`、`fan-example.md`、`build_fan_cfd.py`、`mesh_fan_gmsh.py`、`export_fan_si.py`、`check_fan_mesh.py`、`export_face_signatures.py`、`qflux_handoff.py`。
- 顺带修复 `export_fan_si.py` 的跨区同名边界面漏面问题（`source_data` 原先按单区归属取面，统一 `Wall` 后会漏掉其他区的壁面）。

### A1 求解前预检

- 新增 `src/precheck.rs` 与工具 `qflux_precheck`：8 类规则、blocker/warning/info 三级结论、证据路径（案例内相对路径 + JSON 指针）、可执行建议。
- 阶段闸门：所有求解入口共用同一闸门（`qflux_run solve`、`qflux_job start`、GUI `qflux_execute`、MCP `run_qfx_python` 求解脚本、`run_command` 直接调用求解器/`mpiexec`/`qflux_runs` 脚本）；存在未豁免 blocker 直接拒绝，并附报告路径。豁免按 `code` 校验、必须填理由与操作者、带作用域与有效期（默认 7 天、最多 30 天），追加留痕不覆盖旧记录，可 `revoke_code` 撤销；报告存 `00_agent/precheck/latest.json`。空案例没有任何证据时以 `R0_NO_EVIDENCE` 阻断，不再判为通过。
- 结果页新增「预检与证据」卡片：运行预检、结论列表、一键打开证据文件、生成证据报告、导出复现卡；控件挂测试桩语义 ID（`h:chat.evidence.*`）。
- 自测：20 个缺陷样本召回 20/20（要求 ≥80%），10 个正常样本误报 0/10（要求 ≤10%）。

### A2 失败诊断（beta）

- 新增 `src/diagnosis.rs` 与工具 `qflux_diagnose`：模式库 + 残差趋势，输出最多 3 条根因候选（类别、规则、置信度、证据行号、最小修复建议）。
- 覆盖类别：输入/路径、许可/环境、MPI/并行、内存/资源、网格/区域、边界/命名、数值发散、求解器/版本、GUI/宿主、未知。
- 失败自动诊断：`qflux_run`/`qflux_validate` 的运行期失败会记录 `00_agent/diagnosis/latest.json` 并在工具消息中附诊断摘要；纯契约拒绝不进入诊断，避免误占重跑额度。
- 重跑控制：出现运行期失败诊断后，任何重跑都必须先由用户在界面「预检与证据」卡片确认，写入 `00_agent/diagnosis/rerun-request.json`；模型调用 `confirm_rerun=true` 不能自签，没有人工申请一律拒绝。授权一次后仍失败即停下，重跑额度只约束同一阶段。证据行按字符边界截断，用户目录/邮箱/IP/长令牌在进入模型前脱敏，原始 `source.log` 仅留本地。
- 自测：20 个历史失败样本 top-3 命中 20/20（要求 ≥70%）。

### A3 证据报告

- 新增 `src/report.rs` 与 `qflux_report`：生成自包含离线 HTML 到 `04_results/reports/evidence-*.html`，含概览、工况与设置、网格质量、残差曲线（内联 SVG）、验收证据哈希、复现卡、预检与诊断结论、命名口径、限制声明。
- 数值全部来自案例落盘文件；缺证据标「未记录」；不联网、不启动求解、不写求解目录；AI 摘要默认关闭。
- 自测：20 个案例 100% 生成，关键数值与来源一致；离线检查（无 http/https、无外链样式/脚本）通过。

### A4 复现卡

- 新增 `src/repro.rs`：`00_agent/repro/card.json` 记录版本、命名口径、输入哈希（qfx/几何/网格）、环境（核数、MPI、可执行文件、环境脚本哈希）、各阶段最近一次状态与产物哈希，并引用最近一次预检闸门结论与诊断编号。
- 易变字段（生成时间、操作者、主机名）不参与确定性哈希；缺字段写「未记录」，不猜测、不含密钥。
- 自测：同案例重复生成哈希 3/3 一致；输入变化哈希随之变化。

### A5 Bench v0

- 新增 `src/bench.rs` 与 `--bench` 入口：一条命令跑完 mock/契约层 12 个任务，另 12 个真实层任务因无 CI 许可证明确记为 `not_run`（规划 24 / 已实现 12 / 未运行 12，不伪造成功率）。所有验收指标由本次运行计算（预检召回、误报、诊断 top-3、报告 20/20、复现 3/3），JSON 含 `cases[]` 明细；输出 `bench-latest.json/html` 与文件名稳定的 `bench-v<version>.json`，不再写带时间戳副本。

```bash
cargo run --locked -- --bench mock --out validation/bench/out
```

- 报告含通过数、首次通过率、调用次数、人工干预次数、耗时、失败类别、实测验收指标与版本对比；契约层 token 记为 0 并注明原因。

### 版本与文档

- 版本号 `0.1.59`；README 工具数 21→24，新增「可验证（v0.1.59）」章节；MODULE_MAP 更新基准与模块清单。
- 新增工具：`qflux_precheck`、`qflux_diagnose`、`qflux_report`（均登记为 passthrough，不改变既有阶段机）。
- 提示词新增三条约束：Solve 前预检与豁免口径、失败诊断与确认重跑口径、证据报告不得替代 `qflux_verify`。

### 自测结果

- `cargo test --locked`：**395 passed / 0 failed / 3 ignored**（基线 348 passed / 3 ignored；3 个 ignored 为既有显式用例）。
- 编译告警与基线一致（Linux 2 条既有 dead_code）。
- `python3 assets/skills/ceiling-fan-cfd/scripts/self_test.py`：14 项通过（含唯一例外默认拒绝与旧名迁移用例）。
- 两套技能全部 Python 脚本 `py_compile` 通过；无 FreeCAD/Gmsh/QFLUX 实跑。
- Bench：mock/契约层 `12/12` 通过，首次通过 10（豁免与重跑额度用例各计 1 次人工干预），真实层 12 项 `not_run`。

### 待真机确认（V-1 及外部链路）

1. QFLUX 是否接受统一 `Wall`（同区多壁面合并为一个边界）以及按网格区声明的旋转参考系；这是 V-1 待裁定项：若按名称设置参考系的接口无法表达同名跨区壁面，只能等真机回读后再裁定实现方式，不恢复逐面壁面名，也不默认启用例外。
2. QFLUX 是否要求内部旋转/静止交界面独立配对（`interface_rotor_stator_*`），以及同区同名边界的去重/校验规则。
3. `export_fan_si.py` 跨区同名壁面的 CGNS 写入与 QFLUX 回读结果；管壁并入 `Wall` 后网格加密范围是否仍与 2026-10-14 基线一致。
4. FreeCAD/Gmsh/QFLUX 全链路与许可证环境未在本机执行；本版只验证契约层与真实回读报告格式，不宣称真实 CFD 已通过。
5. 诊断模式库来自历史失败日志与手册，置信度为规则权重归一化的相对可信度，不是概率；真实故障需按 top-3 候选人工复核。

### A6 / A7 顺延

- A6（真实链路 Bench 补齐）与 A7（真实故障诊断抽样）本版不实现：无 CI 许可证，且需要 FreeCAD/Gmsh/QFLUX 真实安装与工程数据；Bench 将其明确标记为 `not_run`，不以 mock 结果替代。
- 真实层的人工抽样与 V-1 回读结论将作为 A6/A7 的前置输入；在此之前不宣称真实 CFD 链路已通过。

### r3 复审修复

- S0-1：诊断阶段统一归一（`qflux_run`/`qflux_validate` → `solve`，`partition` 保持独立），重跑额度与确认按真实阶段比较；新增「工具失败 → 落盘 → 闸门」集成测试，不再只靠手工构造 `stage:"solve"`。
- S0-2：人工重跑申请移出案例目录，写入应用配置目录 `rerun-requests/<案例哈希>.json`；`write_file` 在所有权限模式下拒绝写入该目录及 `rerun-request.json`，模型不能自写申请后授权。
- S1-1：同名跨区 `Wall` 不再被适配器静默跳过；`qflux_adapter.py` 在准备阶段直接拒绝，预检新增 `R2_REFERENCE_FRAME_UNSUPPORTED` 阻断，示例的跨区参考系在 V-1 回读前按「待裁定」处理。
- S1-2：`gmsh_surfaces.py` 的分组逻辑抽为 `groups_for()`，只有例外显式启用时才要求内部交界面成对出现；新增 Python 自测与示例 `boundaries` 对账。
- S1-3：`run_command` 求解识别覆盖任意目录脚本正文、`python -c` 内联代码与 shell 包裹中的求解器/`mpiexec`，不再只认 `03_project/qflux_runs/*.py`。
- S1-4：新增 Rust 测试改用 `test_python()`，Windows 下不再硬编码 `python3`。
- P1/P2：清理 `mesh_rule` 重复 y+ 代码块；y+ 返回实际命中的 JSON 指针，未知 y+ 与流量证据分别以 `R5_YPLUS_UNKNOWN`、`R6_CONSERVATION_EVIDENCE_UNKNOWN` 明示，不再静默忽略。

### r4 复审修复

- S0-2：重跑额度状态与人工申请都只存放应用配置目录，案例内 `rerun.json`/`rerun-request.json` 一律不读；手动 `qflux_diagnose` 只出结论、不再写额度，换 `stage`/`log` 参数不能清零；签名纳入任务 ID，按失败签名计数；新增走 `tools::execute("qflux_run")` dispatch 的真实失败集成测试。
- S1-1：`run_command` 的相对脚本按实际 `cwd` 解析，并解码 PowerShell `-EncodedCommand/-enc/-e` 的 UTF-16LE+base64 命令后再识别求解器。
- S1-2：默认 `qflux.setup.example.json` 改为单区静态，双区旋转模板另存 `qflux.setup.mrf.example.json` 并标注 V-1；`make_qflux_config.py` 支持单区、拒绝双区同名 Wall，示例不再包含会被自身阻断的结构。
- S1-3：双区（`fluid_stationary` + `fluid_rotating`）网格未声明内部交界面时新增 `R2_INTERFACE_MISSING` 阻断。
- S1-4：`partition`/`recombine` 进入重跑额度；`qflux_job` 复用 solve 闸门并以人工处置记录，不自动重跑。
- 记录：`R2_INTERFACE_MISSING`、`R5_YPLUS_UNKNOWN`、`R6_CONSERVATION_EVIDENCE_UNKNOWN` 已登记 `known_codes()`，可豁免。
- A0：`fan_example` 的 `mesh_fan_gmsh.py`/`export_fan_si.py` 改为直接输出 `interface_inlet_stationary/rotating`、`interface_outlet_stationary/rotating` 完整名，不再剥后缀，与 `fan-example.md` 的 7 个规范侧面一致。

### r5 终审修复

- S1-1：dispatch 集成测试改用可执行失败桩（Unix `#!/bin/sh`、Windows `.cmd`），打印固定许可证失败并退出 3，不再依赖 `Permission denied` 文案。
- S1-2：`qflux_job` 后台失败在 worker 收口时写统一诊断并计入 solve 额度（取消不记），`qflux_job` 不再绕过人工确认；新增后台失败落盘测试。
- S2：CHANGELOG 的 `self_test` 数量改为 14；MODULE_MAP 补 `precheck/samples.rs`；PowerShell `-ec` 缩写纳入解码；`R2_INTERFACE_MISSING` 增加运行态网格检查（双区但无 `interface_*` 组即阻断）；文档说明失败签名包含任务 ID，额度按「任务 + 阶段 + 错误签名」计数，人工申请不重置计数。
- 其余 S2 登记 v0.1.60。

### r6 复审修复

- 后台诊断补齐日志来源：`state.error` 之外同时读取 `stdout.log`、`stderr.log`、`timeline.txt`、`worker.log` 尾部，常见 MPI/许可证/残差失败不再落到「未知」类别。
- 取消不记额度：worker 收口保留 `cancelled` 状态，不再覆盖成 `failed`；取消不写诊断、不占重跑额度，并补对应测试。
- `mesh.source_cgns` 相对路径按案例根目录解析，不再依赖进程 CWD 误判 `R8_SOURCE_MESH_MISSING`，补相对路径用例；语义变化：相对路径从「设置文件目录」改为「案例根目录」，旧设置若写相对设置文件的路径需迁移。
- 告警口径：`looks_like_solver` 改为测试专用，Linux 恢复 2 条既有告警。
- 风扇示例文档统一为 7 个规范侧面（`inlet`、`outlet`、`Wall` 与 4 个交界面侧面），与脚本输出一致。

### v0.1.60 待办（13 条遗留 S2，登记，不阻塞 v0.1.59 发布）

1. PowerShell `-en` / `-enco` 缩写与 UTF-16 脚本（含/不含 BOM）仍可能漏检求解入口。
2. legacy `if_rotor_*` 等旧交界面名的网格会被新命名规则阻断，需要只读兼容与迁移提示，不能静默放行。
3. `Request.root` 无 serde 默认值，旧版 worker 协议跨版本升级时需兼容或显式拒绝。
4. `R2_INTERFACE_MISSING` 边界：单区网格、仅 2D 交界面、非 `fluid_*` 区域名等场景的误报/漏报需补样本。
5. 真实链路 Bench 与 CI 许可证：真实层仍为 `not_run`，需人工抽样并补可重复的许可证内验收。
6. V-1 真机回读：统一 `Wall` 的按区参考系、内部交界面例外、真实 fan_example CGNS 导出仍未在真机确认。
7. 重跑人工确认只有界面按钮，缺申请审批详情、操作者审计导出与拒绝留痕。
8. `minSICN` 大小写处理不一致：日志与报告中的 `minSICN` 变体未被统一匹配，该关键词目前永不命中，需统一归一化。
9. 脱敏只覆盖 `@localhost` / `@127.` 形式，其他本机地址与短主机名仍可能进入模型文本。
10. 豁免未绑定证据或预检 id：同一 code 的其他案例/证据也可被豁免覆盖，需记录 finding/证据指纹并校验。
11. `missing_setup_degrades_to_mesh_only` 场景仍判通过：缺 setup 时降级为仅网格证据后不应给出整体通过结论。
12. UTF-16LE 日志经 `from_utf8_lossy` 后成 NUL 间隔（如 `L\0i\0c\0...`），关键词无法命中，需先识别编码再去 NUL 解码。
13. 日志并发写/轮转时按字节 seek 可能越界，尾部只剩空头；需校验读取起点与文件长度快照。

[返回版本目录](#版本目录)

---

## v0.1.58

**Windows x64 Release**

解压后运行 `QFluxAgent-0.1.58-win64.exe`。QFlux、MPI、许可证与模型需在本机另行配置；此包不含用户工程或任何密钥。

本版主题：离线求解任务可用化 + PDF 文本读取 + 版本一致性清理。工具数 20 → 21（新增 `read_pdf`），`qflux_job` 动作数 7。

### 求解任务面板（结果文件页）

- 结果文件页顶部新增「求解任务」区块，位于结果文件列表之前，不新增顶级导航页。
- 数据来自当前案例 `03_project/qflux_runs/job-*/state.json`，只读；最多 20 条，按提交时间倒序，最新任务默认展开。
- 展示 job_id、状态、PID、提交时间、耗时（终态取 `duration`，运行中为当前时间减 `started`）、当前迭代、最新残差与 `residual_converged`。
- 状态中文映射集中定义：queued=排队中、running=求解中、finished=已完成、failed=失败、timed_out=超时、cancelled=已中止、unknown=状态不明、untracked=未跟踪。工具与 `get_state` 仍返回英文协议值。
- 手动「刷新」+ 自动刷新：仅当结果页可见且存在排队/求解中任务时每 2 秒一次；切页或切换案例后停止。
- 面板不提供「提交任务」按钮，任务仍由对话或 `qflux_job` 发起。刷新只读 `state.json` 与残差文件尾部，不写文件、不启动进程、不加载三维场。
- `live_gui=true` 时提示「当前为实时 GUI 模式，不能提交离线任务；如需后台求解，请在设置关闭「实时操作 QFLUX 窗口」」。
- 「打开任务目录」经 `real_path` 校验仍在当前案例内。

### 任务中止（`qflux_job action=stop`）

- 新增终态 `cancelled`。仅 `queued`、`running` 可中止；其他状态幂等返回当前状态且不改写文件。
- 省略 `job_id` 时作用于最近任务。中止前重新读取并校验 `job_id`、`directory`、`worker_pid`、`pid`，只结束任务记录中的 PID（Windows `taskkill /T`，其他平台进程组补杀），确认结束才写终态。
- 写入 `cancelled_at`、`cancel_reason="用户中止"`，保留 `pid`、`exit`、`duration`、`field`、`field_sha`；任务目录、日志、末场与工程副本均保留，不自动重投，同一 `job_id` 仍不可复用。
- 不改变工作流阶段、不写失败步骤。取消 `wait` 只表示停止等待，不产生 `cancelled`。
- 记录为非终态但进程已不存在时收敛为 `cancelled`，并在 `warning` 注明「进程已不存在，按用户中止处理」。
- UI：排队中/求解中任务显示「中止」，二次确认展示 job_id 与任务目录并说明「不删除结果、不会自动重算」；确认后按钮禁用，完成后提示结果。该控件受测试桩 `--allow-destructive` 守卫。
- 中止后 `qflux_verify` 失败并说明任务已中止；`get_state` 摘要显示 cancelled。

### 异常状态处置（`unknown` / `untracked`）

- 面板对异常任务显示醒目警示与「核查」入口。核查为只读详情：状态字段（去 token）、监督/求解 PID 是否存活、`stdout.log`/`stderr.log`/`worker.log`/`timeline.txt`/末场是否存在及大小、最近残差、提交与结束时间、`warning`/`error`。
- 「标记为失败（保留产物）」仅对 `unknown`/`untracked` 可用，原因必填（1–200 字）。写入 `state=failed`、`resolved_by=user`、`resolved_reason`、`resolved_at`，并在 `events` 追加记录（保留最近 20 条）。
- 写前重新读取并比对 `job_id`、`directory`、当前状态；外部修改后拒绝覆盖并提示重新核查。原子替换写入（同目录临时文件 + 替换，不保留 `.bak`）。
- 不删除、不移动任何文件，不启动或结束进程，不改工作流阶段。`latest_job.json` 保留；新 `job_id` 可继续启动任务。
- 工具侧同名能力：`qflux_job action=resolve_failed job_id=... reason=...`。模型不得在用户未明确要求时自动调用，也不得把标记失败当作求解成功或真实故障诊断。

### PDF 文本读取

三条链路共用同一抽取器（`src/pdf.rs`，抽取器版本 `pdf-text-1`），只处理文本层 PDF：不做 OCR、密码解密、版面/表格还原与图片抽取；PDF 内嵌脚本、动作与外链一律不执行。

- `read_pdf`（第 21 个工具，直通工具，不推进阶段）：`path` 必填；`page_start` 从 1 起；`page_count` 默认 5、最多 20；`offset_bytes` 优先于 `page_start` 续读；`max_bytes` 默认与最大 7168。返回文件与页范围、总页数、抽取状态、缓存是否命中、带 `[[page:N]]` 页标记的正文、告警与下一次续读游标；游标始终是抽取文本的**全文绝对偏移**，按页范围读取后可直接用它续读后续页。单次输出不超过 8 KiB，只在完整字符/行边界截断。
- 缓存：有案例写 `00_agent/pdf_text/<sha256>.txt` 与同名 `.json`；无案例写工作目录 `_previews/pdf_text/`；知识库写根目录 `.qagent-pdf/`。按源 SHA256 与抽取器版本失效，全部原子写入。
- 上限：单文件 64 MiB、2000 页、单篇抽取文本 32 MiB；超限直接返回结论，不做全量解析。
- 失败分级与结论：
  - `encrypted`：存在 `/Encrypt` 或解析要求密码 → 本版不支持解密，请提供无密码版本。
  - `no_text_layer`：无文本且页面含图像对象 → 疑似扫描件，需先 OCR 生成文本层。
  - `font_missing`：字体缺少 ToUnicode、替换符/控制字符比例超阈值，或有文字绘制指令却抽不出字符 → 文本可能乱码，请提供可复制文本的 PDF。
  - `corrupt`、`empty`、`too_large`、`unsupported` 分别给出可执行结论。任何失败都不返回空字符串冒充成功。
- 附件：PDF 先按既有流程导入案例，再从导入副本抽取；无案例时从原文件只读抽取并写 `_previews/pdf_text/`。消息中显示「内容预览（截断）」、总页数、抽取状态，范围取前 3 页与 2000 字节的先到者，并提示用 `read_pdf` 读取完整内容。失败只给结论，不阻断发送，其余附件不受影响；同一文件重复发送命中缓存。
- 知识库：`SUPPORTED_EXTS` 增加 `pdf`；PDF 文件上限 64 MiB，参与索引的抽取文本上限 2 MiB。标题优先取 PDF 元数据标题，其次取抽取文本首个非空行，最后回退文件名。`search_kb` 命中 PDF 时标注行号与可判定的页码；`read_kb` 返回带页码的行号视图。加密/扫描件/字体缺失/损坏/超限的 PDF 在设置页显示状态与原因，但不参与检索；单篇失败不影响其他文档。

### 依赖与文档

- 新增依赖 `lopdf 0.48`（MIT，`default-features = false`），已锁定在 `Cargo.lock`；`lopdf 0.48` 要求 Rust 1.88+，本项目在 1.92 验证。
- README、MODULE_MAP、validation/README 与代码中的版本号、工具数（21）、`qflux_job` 动作数（7）、测试数同步更新。
- 修复既有回归缺陷：`default_check_args_template` 跨平台解析 Windows 路径、环境脚本把 `runtime.sh` 误判为启动器、440px 下待发送队列「×」横向溢出。
- 稳定性：Mock 服务改为显式 `accept` 循环并对 Windows WSAEWOULDBLOCK(10035)/中断重试；HTTP 中断测试的读超时与回执等待放宽并允许重试；任务提交/中止锁改为短暂等待重试，避免并发 stop 抢占失败。

### 自测记录：三类失败 PDF 的消息样本

附件消息（`compose_message`）对失败 PDF 只追加结论行，不阻断发送，也不打印解析堆栈：

```
附件：locked.pdf（12.3 KB）
  PDF 抽取失败（encrypted）：文件已加密，本版不支持解密；请提供无密码版本后再读取。
附件：scan.pdf（8.1 KB）
  PDF 抽取失败（no_text_layer）：疑似扫描件或无文本层，本版不支持 OCR；请先 OCR 生成文本层 PDF 后再读取。
附件：garbled.pdf（7.6 KB）
  PDF 抽取失败（font_missing）：字体缺少 ToUnicode 映射，抽取文本可能乱码；本版不还原字形，请提供带文本层的可复制 PDF。
```

对应的 `read_pdf` 输出以 `抽取状态`、`结论` 与 `正文：（没有返回可读正文，本次不当作读取成功）` 收尾；知识库列表对同一批文件显示「已加密，未索引」「疑似扫描件，未索引」「字体缺少映射，未索引」及原因。

### 审核修复（r2）

- 中止：结束监督进程后确认其确实退出才写 `cancelled`（未退出直接报错、不改记录）；结束前核对进程映像名，PID 被其他程序复用时**拒绝中止并提示用 `resolve_failed` 处置**，不写终态也不结束该进程；写回基于结束进程后的最新记录（重新读取并按最新 `pid` 补杀求解进程），保留监督进程写入的 `exit`/`duration`/`field`/`progress`，并用整份记录的等值比对拒绝覆盖外部修改。
- `qflux_verify`：最近一次离线任务为 `cancelled` 时直接失败并说明原因，不再回填 `solve_done`。
- `read_pdf`：页范围读取的续读游标改为全文绝对偏移（此前是切片内偏移），修正页范围标注的 off-by-one。
- 知识库：缓存有效期改用源文件 SHA256（不再用大小/修改时间）；抽取文本超过 2 MiB 时列表显示「可检索（已截断至前 2 MiB）」；列表/检索路径不再做 PDF 状态计算，只有设置页读取状态。
- 界面：知识库扫描与 PDF 预热、结果页任务列表读取全部移到后台线程；任务列表单次最多检查 200 个任务目录、只展示 20 条；中止/标记失败弹窗在后台执行期间保持显示「正在中止…」并禁用按钮。
- 测试：新增 PID 复用反例、字段保留、页范围绝对游标、SHA256 缓存失效、截断状态、弹窗进行中分支、`cancelled` 拒绝核验等用例。

### 复核修复（r3）

- N-1：`stop` 结束监督进程后重新读取记录，按最新 `pid` 补杀求解进程再落终态；不再要求当前状态与初始快照一致，queued→running 过渡窗口也能收敛，不留下孤儿 QSolver；监督进程在结束过程中自己写了终态时保留其结论。
- N-2：`qflux_verify` 只在「中止后没有更新的末场」时拒绝；中止后改用 GUI 重算（末场晚于 `cancelled_at`）可正常核验并回填 `solve_done`。
- N-3：启动路径改用轻量列表（不哈希 PDF）；设置页 PDF 状态改用一次性 `.qagent-pdf/` 索引，去掉逐篇扫描目录的 O(N²)。
- N-4：后台知识库扫描与任务列表读取未就绪时每 120 ms 请求重绘，结果不再等下一次输入才出现。
- N-5：PID 映像名不匹配一律拒绝中止（错误提示引导用 `inspect`/`resolve_failed`），不再以启发式写 `cancelled` 而把仍在运行的进程留在后台。
- N-6：32 MiB 截断后按「文本实际覆盖到的页」判定页范围，越界时提示截断范围；页范围标注取 `covered_pages`。
- N-7：Linux 映像名改读 `/proc/<pid>/exe`（避免 `comm` 15 字符截断）；`control_tests` 两处等待循环加 90/120 秒总期限；`.bak` 文档描述与 `atomic_file` 实现对齐。
- 测试：新增过渡窗口收敛、监督进程终态保留、GUI 重算放行核验、`covered_pages` 用例；总数为 345。

### 复核修复（r4）

- X-1（S1）：`derive()` 改为复用 `identify()`——映像名与任务记录不符时按「进程不存在」处理，记录降级为 `unknown`/`untracked`，结果页出现「核查 / 标记为失败」。此前收紧 N-5 后，PID 被复用的记录会同时被 `stop`、`resolve_failed`、`start` 拒绝，只能手改 `state.json`。错误文案改为指向真实存在的收口动作「标记为失败（保留产物）」（`qflux_job action=resolve_failed`），不再提不存在的 `qflux_job inspect`。新增回归用例：`state=running` 且 `pid` 指向存活的非本程序进程时，`stop` 拒绝、派生为 `unknown`、`resolve_failed` 收口为 `failed`，无关进程未被结束。
- X-3：`kb::list_docs`、`pdf::kb_cached`、`pdf::kb_status` 已无调用方，直接删除以收缩 API；`cargo check --locked --all-targets` 未新增 `dead_code` 告警（Linux 仅剩 2 条既有 `cfg(windows)` 告警，见回归结果）。
- X-4：告警快照更新——**Windows 为 0 条；Linux 仍有 2 条既有告警**（`agent/host.rs` 的 `parse_qflux_processes` 在 Linux 未被调用、`process.rs` 的 `windows_raw_args` 在 Linux 无读取方，均由 `cfg(windows)` 分支使用），两条均为既有项，与 v0.1.58 改动无关。此前「Windows 与 Linux 均 0 告警」的写法按实测修正。
- X-6（未修，留给产品）：设置页 PDF 状态读取在一次刷新里对每篇 PDF 计算两遍 SHA256（`kb_status_with` 一次、预热 `extract` 一次）。修法需要把摘要从 `extract()` 透传到列表构建（或给 `Extract` 增加 `sha256` 字段并在预热后按摘要重建 DocMeta），属于跨模块改动，本版未做；当前只在打开设置页时发生，且已在后台线程执行。
- 测试：新增 PID 复用→降级→收口用例；总数 346。

### 复核修复（r5）

- Y-1（S2）：`derive()` 区分「已退出/映像名不符」与「读不到映像名」。只有 `Reused`（PID 被复用）降级为 `unknown`/`untracked`；`Unknown` 保持原状态并标注「无法确认监控进程身份（读不到映像名）」。此前读不到映像名被等价为已退出，会把健康任务降级，用户标记失败后仍被存活的 worker 回写 `running/completed`，同时 `start` 已放行，可能出现两个 QSolver。新增 `presence` 判定表与 `derive_with` 注入测试。
- 文档矛盾修正：回归结果中的「`--release` 剩余 2 条既有告警」与 X-4 的「0 告警」冲突，按实测统一为「Windows 0 条 / Linux 2 条既有」。

#### v0.1.59 待办

- Y-2：同程序多实例的 PID 复用仍可能误判（映像名相同、无法区分实例）。
- Y-3：`derive()` 逐条调用 `tasklist`，写文件路径叠加延迟；需要批量查询或进程快照缓存。
- Y-4：Windows 上 `spawn` 后未确认子进程存活即记录 PID。
- X-4：`had_worker`/`had_solver` 告警快照失真——这两个值取自结束进程前，若监督进程在中止过程中拉起求解进程，`warning` 文案（「进程已不存在」/「PID 被复用」）可能与实际不符，需要改为基于结束后的最新记录判定。

### 回归结果

- 串行 `cargo test --locked -- --test-threads=1`：**348 passed / 0 failed / 3 ignored**。
- 并发 `cargo test --locked`：**348 passed / 0 failed / 3 ignored**。
- 3 个 ignored 均为既有显式用例（真实工具驱动、Markdown 离屏预览、历史页离屏预览），新增测试未使用 `#[ignore]`。
- 编译告警按平台：**Windows 0 条**；**Linux 仍有 2 条既有告警**（`parse_qflux_processes` never used、`windows_raw_args` never read，均为 `cfg(windows)` 使用），与本版改动无关。

[返回版本目录](#版本目录)

---

## v0.1.57

**Windows x64 Release**

解压后运行 QFluxAgent-0.1.57-win64.exe。QFlux、MPI、许可证和模型需在本机另行配置。此包不含用户工程或任何密钥。

### 离线求解任务

适用于本机安装 QSolver.exe 的 Windows 环境。实时 GUI 模式不允许提交离线任务。用户明确指定工程并授权求解后，先把准备好的 QFX 放在案例内并独立回读边界、接口和转速。确认设置里的核数与资源限制。用 qflux_job 工具管理任务。

| action | 用法 |
|---|---|
| start | 指定 job_id 与案例内 qfx 路径。在 03_project/qflux_runs/job-编号 中复制并校验输入后提交。重复调用同编号和相同输入只返回已有状态。 |
| status | 查询 PID、最近一条完整残差、求解状态。省略 job_id 查询最近一次。 |
| wait | 等待至结束或达到 seconds（默认 30，最多 3600），期间有新残差时写入工具日志。取消等待不会停止计算。 |
| monitors | 读取外部监控 DAT 的表头和末尾，每份文件取最新完整的数值行。无需启动宿主或载入三维结果。 |
| verify | 进程成功退出后，重新计算工程和末场的 SHA256，核对末场编号及各残差文件的最终步数。 |

独立监控进程随任务启动，Agent 退出后仍运行。重新打开案例可看到最近任务，get_state 也会显示摘要。重新查询不会触发求解。任务硬超时沿用求解超时设置，0 表示不限时。唯一编号在该案例内不可复用。遇到 unknown 或 untracked，先核查 state.json、PID、日志和产物，不得盲目重投。机器重启后不自动续算。仅由 qflux_job 启动的任务受此机制管理。

finished 说明进程正常退出且存在非零步结果。residual_converged 单独记录求解器的残差收敛提示。verify 不替代工程独立回读、监控稳定性或物理验收，也不会自动完成全部工作流阶段。保留原有 qflux_run 分阶段路径，两个入口的运行目录和验收机制各自独立。

### 三维后处理

在 qflux_execute 的 Python 中用 qagent.open_once(case, data) 打开工程与末场。长操作继续使用 operation_id 追踪。

- qagent.cylinders(specs, draw) 按几何参数和排除区域建立圆柱切面，批量隐藏表面并切换切面。每个 spec 提供 origin、axis、radius 和可选的 exclude_zones。draw(spec, name, item) 执行数值范围检查、视角及出图。每次重新绘图，返回几何创建耗时、总耗时、复用标记和回调结果。复用范围限当前 GUI 宿主和已核对的工程。切勿手动修改 QA_ 前缀的受管切面。
- qagent.load_monitors(folder, sources, minimum) 载入外部监控数据，检查最少行数。工程、末场、监控来源和文件大小及修改时间未变时，可复用已加载曲线。需要核对导出曲线与原始监控数据。
- 大文件仅查询监控值时优先选择 qflux_job 的 monitors。需要云图、通量重构或空间分布时再打开完整末场。

[返回版本目录](#版本目录)

---

## v0.1.56

**Windows x64**

本地 Release 版，包含从 0.1.54 之后合并的操作跟踪和工程复用改进。解压后运行 QFluxAgent-0.1.56-win64.exe。QFlux、MPI、许可证、模型与工程需另行配置。

### GUI 操作跟踪

- 通过 qflux_execute 调用时，宿主以原子替换方式在案例的 00_agent/gui_operations 目录写入 submitted、running、done 或 failed。未建案例时记录位于工作区的 _previews/gui_operations。
- 对打开、修改、保存等操作指定 operation_id。相同案例、宿主、编号和脚本文本再次调用只读取记录。编号最多 96 个 ASCII 字母、数字、下划线或横线。省略时生成新编号。状态未知时保留原编号和脚本，不要用新编号重复提交。
- MCP 超时后，Agent 继续等待已启动的脚本，默认每 250 毫秒读一次记录，每 10 秒更新进度。等待受求解超时配置和取消按钮约束。未见启动记录时最多额外核对至提交后 30 秒。宿主退出后停止等待并提示核对产物。取消等待不能终止已经进入 GUI 线程的工作。
- done 表示脚本已正常返回。异步求解、收敛和物理结果仍需分别核验。直接调用厂商 MCP 工具不会启用此跟踪机制。日志中可包含脚本打印的内容，请勿打印凭据。

### 在 qflux_execute 的 Python 中使用

- qagent.capabilities() 检查当前 API 是否具备导入导出、LIC 和监控数据加载等接口。
- qagent.si(60, "CFM") 返回 0.028316846592 m³/s，qagent.si(1800, "RPM") 返回 60π rad/s。未知单位或非有限值报错。
- qagent.save_checked(path, verify, edit=None) 先按需导出并交给 edit 原地修改 JSON，再原生导入、重新导出。仅当 verify(document) 明确返回 True 时才保存一次到新的 .qfx 路径。失败不会回滚内存中已经做过的修改。调用方应检查转速、方向、边界和接口，再独立打开保存结果验收。
- qagent.open_once(case, data=None) 只复用本宿主经该方法打开且路径、大小和修改时间一致的活动工程及结果。返回本次实际发生的读取耗时，命中时返回空字典。外部修改、重新加载或切换宿主后需重新核验。该方法不会替换其他活动工程。

### 测试范围

新增延迟完成、编号防重、取消、脚本异常、流量校验、缓存失效等自动化测试。真实工程的重放比较另见 AxialFan 实测报告。对应源码在 src/agent/gui_job.rs、gui_job.py 和 gui_helpers.py。

[返回版本目录](#版本目录)

---

## v0.1.54

**Windows x64 本地测试版**

解压后启动同目录的 QFluxAgent-0.1.54-win64.exe。命令行可用 --version 核对版本。该包使用本地 GNU Rust 开发配置构建，主程序关闭调试断言并去除符号，未开启完整 release 优化。外部工具、许可证、Python、模型密钥和用户工程均需另行提供。

### 从 0.1.50 升级

- 0.1.51 工程状态。每阶段保留独立验收指纹，输入变化使下游失效。历史恢复与同名案例复用均重新核对。旧工程缺少有效指纹时需要重验。运行中断后不得直接沿用完成状态。case_state.json 使用同目录原子替换，上一份有效状态保存在 case_state.json.bak。
- 0.1.52 读取性能。普通对话不再刷新验收基线。验收和恢复时流式计算完整 SHA256，单次扫描共享输入与产物哈希。大日志按需定位，tail 直接读取文件末尾。read_file 正文上限 7168 字节，续读时使用返回的 offset_bytes 并关闭 tail。知识库按文档增量索引，.qagent-index 保存分块位置和词项散列，不写入原文。手动重扫可清除内存缓存。
- 0.1.53 设置。知识库支持零篇、部分和全部。设置中的环境诊断按已保存配置检查工作目录、Python 依赖、几何和网格工具、MPI、求解组件路径和已注册 MCP 工具。工具注册不能证明宿主就绪。
- 0.1.54 维护。Agent 的 turn、context、host、recovery、tools_ui 和测试分别维护。QAGENT_TEST_PYTHON 可指定测试 Python。运行标识加入进程号和进程内序列。

### 验证方式

运行 cargo test --locked --offline。需要 Rust 依赖缓存与 Python 3。两轮各通过 304 项，失败 0 项。默认忽略的三项为真实外部工具验收和两项界面截图测试。此记录只覆盖软件回归，不代表具体 CFD 工况收敛。

测试桩参数 --test-harness --profile ui 使用模拟模型与模拟宿主。--test-harness --profile e2e 使用进程实际配置，可能启动外部工具并产生计算费用。请使用隔离工作目录与工程副本。

[返回版本目录](#版本目录)
