# 验证脚本与覆盖范围

这些脚本用于区分 Agent 调度/解析缺陷、参数传递错误和外部 CFD 工具限制。Agent 不原生实现 CAD、网格或 CFD 算法。

## v0.1.68

**目标**：用已验收的工件和回执生成下一步工具参数，减少模型回看长日志、查目录和查 API。生产路径只建议，不自动执行。验证为本地工具测试，不是 DeepSeek 自主选工具的对照试验。

- 回归：Rust 483 项通过，默认跳过 5 项，另行运行其中的 [Windows 阶段衔接验收](windows/handoff_live.rs) 通过；Python full_chain 20 项通过。覆盖工况缺项、表压为零、旧清单、跨窗口、重复提交、未知状态及失败日志保留。
- 新建副本：FreeCAD 1.1 建模、Gmsh 五块 O 型网格、随包导出器、pyQFlux 独立回读。圆管内径 10 mm、长 120 mm，5,945 个节点、5,280 个 HEX8、单区三边界。用回执作为下一工具的输入；夹具 GEO 明确为米，MSH 本身不声明单位。另核对 `get_state` 恢复的导出参数一致。
- 独立恢复副本：用上轮配套的 CGNS、QFX 和 setup，不替换其绑定摘要。实际回读 CGNS 和 QFX，求解前预检 0 阻断、0 警告、1 信息。生成并校验 `init_project`、`open_project` 和条件性 `start_solver` 的脚本，未向 GUI 下发、未运行求解。其余 GUI 动作由单元测试覆盖，不据此声称闭环求解或收敛。
- 同一次真机测试中，对比含相同验收摘要与下一步参数的两条回执。按 Agent 的 `estimate_tokens` 启发式估算，几何 673 → 233，网格 791 → 312，合计 1,464 → 545（减少 919，约 62.8%）。仅比较成功进程日志折叠前后，非版本间整轮比较。未发付费请求，未计量模型思考时间、实际账单或自主试错次数。

复测：Windows 指定 `QFA_HANDOFF_ROOT` 为不存在的新目录、`QFA_HANDOFF_SOURCE` 为含相同圆管脚本、网格、工程和清单的受信任案例目录，配置 `QFA_FREECAD_BIN`、`QFA_GMSH`、`QFLUX_HOME` 和隔离的 `APPDATA`，在该配置下安装仓库随包的 `freecad-gmsh-qflux` 技能。测试只在新目录内生成案例，使用 PATH 中带 Gmsh 依赖的 Python。

```powershell
cargo test --locked --offline live_handoff -- --ignored --nocapture --test-threads=1
```

## v0.1.67

**目标**：减少真实模型从已验收的 CGNS 到已保存 QFX 之间的 API 查找和脚本试错。v0.1.66 同任务真实复测到达 180 万 Token 软上限时，已经导入网格，入口仍为总压类型，尚未求解。v0.1.67 增加[四个工程动作](windows/qflux-mcp.md#固定动作)，不改变原七项动作和求解准入条件。

- 自动化：Rust 467 项通过，默认跳过 4 项，其中真机建工程测试另行执行通过；Python full_chain 19 项通过，含 FreeCAD VTK CGNS 导出。覆盖无验收记录、错误单位、跨区、摘要变化、参数缺失、切换宿主、已有工程、重复操作、边界及材料回读不符等情形。
- 真机：使用已有 120 × Ø10 mm 圆管五块 O 型 5,280 HEX8 网格，在独立空 GUI 执行四步；四次同编号复查均未二次发送。独立进程重新打开 QFX，确认液体 997 kg/m³、动力黏度 0.00089 Pa·s、层流、法向入口 0.010 m/s、出口表压 0 Pa、无滑移壁面、双核、300 步上限和 1e-6 阈值。预检 0 阻断、0 警告、1 提示（未定义独立圆形检测面）；未使用豁免。
- 另取保存的 QFX 副本执行官方双核后台试算，不属于 GUI 求解动作。第 89 步残差收敛，独立回读末场；进出口静压差 0.414224 Pa，质量不平衡率 4.91×10⁻⁷%，最大最终残差 8.05×10⁻⁷。单套网格验证的是流程和工况一致性，非网格无关性试验。该次为工具级集成回归，未测真实模型自主选择率、Token 降幅或实际费用。

Windows 真机回归入口：[project_live.rs](windows/project_live.rs)。确认安装目录、独立空白 GUI 的 host_id、新建案例的绝对路径分别存入 `QFLUX_HOME`、`QFA_PIPE_HOST`、`QFA_PIPE_ROOT`，并在案例中准备 `00_agent`、`02_mesh/pipe.cgns`、`02_mesh/pipe.expected.json` 和空的 `03_project`。目标仅限上述测试网格，脚本不会清空或自动启动 GUI。需要手动运行 `cargo test --locked live_pipe_project -- --ignored --nocapture`；该命令到保存、独立回读和预检为止，不提交求解。

<a id="v0167-live"></a>
### v0.1.67 DeepSeek 自主圆管复测（与上面的工具级回归分开）

同一任务、`deepseek-v4.1-flash`、温度 0.1；模板和动作由模型选择，不向模型注入工具序列。v0.1.66 自动拉起 GUI；本次使用独立空白 GUI，前两段为 `fdc8e11` 加旁路计数，第三段在同一案例应用首批修复后续做。窗口收起造成两次测试中断，累计仅计活动时间，不含排障和重启间隔。**不是两次完整求解的性能比较。**

| 测量项 | v0.1.66 | v0.1.67（含两次续做） |
| --- | ---: | ---: |
| 累计观测时间 | 350.61 s | 411.63 s |
| 请求 / 返回用量 | 45 / 44 | 66 / 63 |
| 已报告 Token（含缓存） | 1,802,477 | 1,777,648 |
| 业务工具失败 / 有回执次数 | 3 / 63 | 6 / 67 |
| 首次米制 CGNS 验收 | 91.80 s / 320,720 | 232.97 s / 861,990 |
| 固定动作成功种类 | 1 / 7 | 4 / 11 |
| 终点 | 导入，入口类型未转换 | 已保存并复核 QFX，未提交求解 |

- 模型读取并采用五块 O 型模板，另加 `Mesh.SaveAll = 0;`，MSH 与上轮字节一致。调用 `export_hex_cgns.py --units m` 并独立验收。5,945 节点、5,280 HEX8，最小体积 1.11433×10⁻⁹ m³，最小 SICN 0.277884。首次 STEP 小了 1,000 倍；检测提示后模型重建，实际为 120 × Ø10 mm。
- 第 62–65 次请求连续选择 `init_project`、`set_material`、`convert_boundary`、`save_project`，每项一次成功。四次工具耗时合计 2.464 s，四个模型响应合计 153,299 Token；未重复导入。单独重开 QFX 核对 997 kg/m³、0.00089 Pa·s、法向入口 0.010 m/s、出口表压 0 Pa、无滑移、双核、300 步上限及残差目标 10⁻⁶。未取得本次流场、压差、残差或切片。
- 六次失败均为通用命令（shell 内建、Python 注释、Gmsh 参数类型、漏参数、误执行 Markdown、受限内联命令），无固定动作失败。重建 STEP 后旧网格验收失效，模型未重验便因阶段推断重新获得工具，故本轮**不证明最终门禁已经通过端到端验证**。已补同轮重验提示及失效状态回归。
- 测试器在已报告用量达到预留阈值后点击停止，仍有请求发出，最后结束了测试客户端。第 18、38、66 次请求没有用量回执，不能判定实际账单低于 180 万 Token 或节省费用。停止请求后才收到的动作回执仍计为实测。后续未再发付费请求。
- 最终本地回归：Rust 473 通过、4 默认跳过、0 失败；Python full_chain 19 通过。测试桩使用 `busy` 判断执行状态，`collapsed` 仅表示收起。以 `--test-harness --profile e2e --test-token-limit 1800000` 启用进程内单条消息软上限，仅在测试模式生效。达到阈值或用量缺失时不再发下一次请求；当前响应仍会完成，单次响应可跨越阈值。续做需按已用额度传入剩余量，不能重置成完整预算。

## v0.1.66

### v0.1.65 真实模型圆管复测：首个请求被拒绝

从 main 的 37ecca9 构建测量副本，仅追加事件计数；测试入口未开启模拟模型，也未预置案例或指定工具调用。沿用上轮默认组的原始任务、模型和温度。安装后的五块 O 型模板与源码一致。首个请求 1.476 s 后收到服务端 403 INSUFFICIENT_BALANCE，无响应正文中的模型输出与用量、无工具提议、未创建案例。5.187 s 为测试程序观测到停止的时间，不是全流程耗时；不以零 Token、零试错或 0/7 作为对比样本。未执行求解和绘图。

### 独立网格交接回归：不是模型自主操作

- 实机 Gmsh 命令行由模板生成 MSH，可得到预期的 5,280 个 HEX8。直接输出 CGNS 报 compiled without CGNS support；本机 Gmsh Python 4.15.2 直接导出产生 pipe_Part0 等名称，TF-QFLUX 导入后无法通过原名称清单验收。
- 使用[随包导出器](../assets/skills/freecad-gmsh-qflux/scripts/export_hex_cgns.py)转写同一 MSH，独立检查坐标、面连接、分组和正体积；本机 pyQFlux 使用 qflux_handoff.py 再次导入，确认 fluid_main 为 5,945 节点、5,280 个体单元，入口/出口各 132 面、Wall 960 面。最小 SICN 为 0.277884，24 边形相对圆柱体积误差 −1.1384%。这是网格读回，不含 MCP/GUI、材料、速度入口或求解验收；入口初始类型是总压入口。
- [操作与适用范围](../assets/skills/freecad-gmsh-qflux/references/qflux-handoff.md#单区结构化圆管)。执行 python validation/full_chain/test_hex_export.py，需 gmsh、numpy、h5py；设置 QFA_FREECAD_BIN 为含 vtkcgns-9.3.dll 的 FreeCAD bin 路径后再测真实写入，否则只跑跨平台网格检查。导出测试改用 3 层、396 个 HEX8，检查单位缩放、重复/缺失边界、原生读写和同名保护。
- 本机 cargo test --locked --offline -- --test-threads=1：465 通过、0 失败、3 忽略。Python：test_hex_export.py 3 项、test_pipe_mesh.py 2 项、test_gui_actions.py 4 项、test_field_vtu.py 6 项通过。离线测试不计入模型统计。

## v0.1.65

### v0.1.64 真实模型对照（未完成求解）

两组使用相同 v0.1.64 测量程序、真实 OpenAI 兼容模型 `deepseek-v4.1-flash`、温度 0.1，独立空目录，串行执行。应用以 `--test-harness --profile e2e` 仅发送一次任务；旁路计数，不注入模型响应，不指定工具顺序。A 使用默认提示和工具。B 使用相同程序，加一条仅通过脚本操作 GUI 的约束，未删除工具定义。模型在两组均未调用任何固定动作，不能据此评估其提效比例。

工况：内径 10 mm，长度 120 mm，水 997 kg/m³、动力黏度 0.00089 Pa·s，稳态层流，入口 0.010 m/s，出口 0 Pa，壁面无滑移；要求五块 O 型、40 层、5,280 个 HEX8。目标为双核、300 步内残差达到 1e-6、回读末场、核验质量守恒与压差并导出穿轴截面。以下为任务实际停止时的观测值，不是完成同一工作量的成本。

| 指标 | A：正常工具集 | B：仅脚本指令 |
|---|---:|---:|
| 已观测墙钟时间 | 554.344 s | 242.250 s |
| 模型请求 / 收到用量 | 42 / 41 | 18 / 17 |
| 未缓存输入 / 缓存输入 | 167,551 / 1,587,072 | 34,652 / 426,240 |
| 输出 / 已知总 Token | 89,716 / 1,844,339 | 46,336 / 507,228 |
| 有返回的业务工具 / 其中失败 | 54 / 9 | 27 / 2 |
| 首次有效 STEP：墙钟采样 / Token | 86.157 s / 155,915 | 73.907 s / 120,704 |
| 七项固定动作 / 实际提交求解 | 0 / 0 | 0 / 0 |

- 每组软上限 180 万 Token，按收到的用量采样。总数 = 未缓存输入 + 缓存输入 + 输出。A 越过上限后，测试桩拒绝点击停止，驱动结束独立进程。最后一轮未得到用量，故只报下限。B 第 18 个请求收到 403 额度不足，未追加模型请求。试错按实际业务工具返回的失败计数，不含计划更新、未返回结果的调用、模型请求失败和成功的重复读取。A 另有一次 `run_command` 提议无业务回执。
- 两组都在独立 FreeCAD 回读得到 1 个封闭实体及正确包围盒。A 的几何验收随后因误用建模入口检查网格而失效。A 首个网格没有体单元，后续诊断网格仅 3,400 个体单元、无物理组；只有一次请求具备 GUI 工具可见条件，模型选择写文件。B 未生成体网格。不能把未进入求解解读为 MCP 故障，也不能用两组总量计算固定动作节省比例。

### 本地回归（不调用在线模型）

- `cargo test --locked --offline -- --test-threads=1`：463 通过、0 失败、3 忽略。`test_gui_actions.py` 4/4、`test_field_vtu.py` 6/6、`test_pipe_mesh.py` 2/2。
- `python validation/full_chain/test_pipe_mesh.py` 需要 NumPy 和 Gmsh 的 Python 包。读取[参数模板](../assets/skills/freecad-gmsh-qflux/assets/pipe_ogrid.geo)，验证 5 块（1,440 + 4 × 960）、5,945 个共形节点、5,280 个 HEX8，进出口各 132 个四边形面、壁面 960 个，最小 SICN 0.277884。内接 24 边形体积比真圆柱小 1.1384%，未做网格无关性验证。
- 本机另对相同网格的米制 CGNS 做只读回归。HDF5 回读为 HEXA_8 和 QUAD_4；相同文件在修复前后导入 QFLUX，原报告误报 `tetrahedra:5280`，修复后只报 `cells:5280`。该检查独立于两组模型测试，不代表已生成求解工程或结果。
- 新版 `timing.jsonl` 中 `tokens.reported_rounds` 表示有非零用量的响应数，`tokens.total` 已含缓存。`gui_actions` 按动作名存储 `[成功数,失败数]`，`failed_attempts` 包括门禁拒绝；旧版对照按上表可观察的业务回执计数。每轮结束后写入，异常结束的最后一轮可能没有账本记录。

## v0.1.64

本版沿用 v0.1.63 的独立方管条件，在 Windows 上用应用测试入口和本地协议回放分段验收。工具选择由测试程序给定；厂商 MCP、TF-QFLUX 窗口、双核求解、DAT 回读和图像输出均真实运行。不是一次连续对话或在线模型效率评测。

| 验证项 | 结果 |
|---|---|
| 接口索引 | 随包快照 5/21 匹配。用实时模块清单与同目录 .pyi 逐项校验，用户索引、重新生成的厂商格式索引和模型导航均匹配 21/21；安装目录文件未修改。qxcmd 从 3,980 行变为 3,998 行 |
| 命令导航 | 对照 qxcmd 的顶层 ICmd 函数，264/264 一致，无额外类型名，导航未被截断。补回 ICmdAddParameter、ICmdRemoveParameter、ICmdSetParameterProperty |
| 七项动作 | 实测 inspect、import_mesh、open_project、set_boundary、start_solver、solver_status、export_slice。导入 4,321 个单元；入口 0.010 → 0.012 → 0.010 m/s 回读一致，出口同值 0 Pa 未写入。材料、初始配置与工程保存仍使用脚本 |
| 求解 | 切换工程时遇到上次任务的成功码，修正后只在确认当前项目无已有计算、网格与预检通过时提交。第 79 步，退出码 0，最大末步残差 6.8148×10⁻⁷，压差 0.467171 Pa，末 30 步相对极差 0.06034%，质量不平衡 0.000003842%，无预检豁免 |
| 原生后处理与复用 | z、y 两个 5 mm 中截面分别一次调用导出速度和压力，均为厂商 R9 原生离屏接口，4 张 PNG 均为 1600 × 850。核对了同源 DAT、PNG 摘要和采样数量（792、799）。补充报告、导出复现卡、再打开案例后四阶段 verified，缺失项 0 |
| 回归测试 | `cargo test --locked --offline -- --test-threads=1`：460 通过、0 失败、3 忽略。`python validation/full_chain/test_gui_actions.py`：4/4；`python validation/full_chain/test_field_vtu.py`：6/6。Python 测试不依赖 GUI |

**边界**：实测使用独立算例，跨窗口打开时先核对已保存的工程。旧测试脚本原先依赖手写的网格记录，改为读取实际导入回执后对同一末场完成验收，未重复求解。不据此宣称厂商异常退出已根治、在线推理耗时降低或结果已通过网格无关性验证。详见[操作说明](windows/qflux-mcp.md#固定动作)。

## v0.1.63

以 v0.1.62 为基线，Windows x64 实测 TF-QFLUX 的 GUI 路径。通过应用测试入口输入指令，用本地 Ollama 协议回放固定工具选择；FreeCAD、Gmsh、厂商 MCP、GUI 操作、双核 QSolver、独立末场回读和原生窗口导图均真实执行。不是在线模型自主规划评测。

| 项目 | 实测 |
|---|---|
| Rust 与解析测试 | 串行 455 通过、0 失败、3 默认忽略；VTU 6/6；Bench mock 12/12、extension 5/5，不含 Bench 的 12 个未运行真实场景 |
| MCP | 18 个工具，真实读取脚本配方和校验。终验同一宿主完成 9 次 qflux_execute：导入、配置保存、重开、启动、回读、切片、相机、两次导图 |
| 应用单轮 | 23/23 次工具调用成功，45.043 s；4 个阶段均 verified，0 豁免，复现卡输入无缺失。未用 qflux_run 替代 GUI 求解 |
| 算例 | 120 × 10 × 10 mm 方管；0.01 m/s 水流，Re 112.02，稳态层流，4,321 个一阶四面体，1,288 节点，3 组边界 |
| 验收 | 第 79 步，最大末步残差 6.8148×10⁻⁷ ≤ 10⁻⁶；压差 0.467171 Pa，末 30 步相对极差 0.06034% ≤ 1%；质量不平衡 0.000003842% ≤ 0.1% |
| 结果 | getSolverRunStatus 为 State=3、ExitCode=0；CurrentStep 返回 -1，实际步数以 DAT 和残差交叉验证。GUI 的 ICmdExportPostImage 导出 z=5 mm 压力、速度模图 |

**限制**：直接在新导入状态启动时，观察到两次 GUI 掉线而求解器仍完成，其中一次 Windows 事件记录宿主异常退出。不得把这两轮当作 GUI 验收通过。终验先保存、独立回读并重开同一个 QFX，确认工程路径和网格后再提交。该路径成功不能推断厂商崩溃根因已修复。单网格无边界层加密，不证明网格无关性或工程精度。

## v0.1.62

- 界面回归：Windows 运行 `cargo test --locked ui:: -- --test-threads=1` 对应的测试集，54 通过、0 失败、2 项既有手动快照默认忽略。未重跑求解。
- 布局回归：在同一个 egui 上下文切换 560、440（100%）、352、460（125%）和 320（150%）逻辑点宽度，同时检查对话与设置页。长计划不会撑宽滚动区，工具目的不省略，卡片左右外框差值小于 1.5 个逻辑点。
- 应用测试桩：本地模拟工具回放，125% 下检查聊天窗口和设置页 440 → 560 → 460 → 440 的控件边界；无重复控件 ID。不是原生屏幕截图或真实 CFD 测试。
- 如需导出深色离屏预览，将环境变量 `QFLUX_CARD_DIR` 设为新的输出目录，再运行 `cargo test --locked card_gutters_and_long_tool_purpose_survive_resize`。

## v0.1.61

Windows x64，2026-12-17。没有把测试入口返回成功或模型给出的文字当作 CFD 验收结论。

| 验证范围 | 结果 | 判定依据 |
|---|---|---|
| Rust 串行回归 | 449 通过，0 失败，3 默认忽略 | 首轮开发时本机模拟模型出现一次 15 s 等待超时；单独复测两次通过，未放宽超时。默认忽略的真实工具入口单独执行，两个离屏快照未执行。 |
| Python 场解析 | 6/6 | ASCII、跨块 zlib、大小端与 32/64 位头、无 pyexpat、损坏或非有限数组、非法偏移等 |
| Bench | mock 12/12，extension 5/5 | 契约层。Bench 中 12 个真实场景仍为 not_run；下面是独立执行的一个真实算例。 |
| 生产工具入口 | 14/14 | 测试驱动 → 建模、网格、设置、预检、真实求解、独立回读、统计与报告。无豁免，四阶段完成。 |
| 应用入口 | 18/18 | 通过隐藏的 egui 测试窗口输入指令，经本地 Ollama 协议确定性回放选择工具。真实执行 MCP 文档读取、静态校验、方管工具链与复现卡；不是在线大模型自主规划。 |
| 反例 | 正确拒绝 | 保留收敛残差与 QFX，单独复制案例并将末场换为无效内容，核验返回失败且 solve_done=false。 |
| 管理员入口 | 预览、取消、禁止自动确认、重复授权保护通过 | 未自动同意 UAC，未验证真实管理员窗口。无授权记忆。 |

### 方管输入与复核

- 使用 `validation/full_chain/prepare.py` 的方管模板和隔离工作目录；按本机版本适配材料子属性、边界 JSON 及 CGNS 导出。TF-QFLUX 的场验证仅指定 `pyQFlux.exe`，未配置外部检查模板。先建 QFX、独立回读，再写入真实网格哈希及层流 setup。没有填写 k、ε，也未跳过求解预检。
- 120 × 10 × 10 mm 方管，恒物性水，ρ = 997 kg/m³，μ = 0.00089 Pa·s；速度入口 0.01 m/s、出口表压 0 Pa、静止无滑移壁面。稳态层流，关闭能量方程，一阶迎风。4,321 个 TET4，双核。
- 第 79 步收敛；四项残差最大值 6.8148×10⁻⁷（阈值 1×10⁻⁶）。末步压差 0.467171 Pa，末 30 步极差 / 均值 0.06034%（限值 1%）。质量不平衡率 3.84×10⁻⁶%（限值 0.1%）。压力、速度模各 4,321 个单元值有限，QFX/DAT 哈希与读回记录一致。
- 复现卡三个输入分别绑定 STEP、MSH、源 QFX，均核对 SHA256。CGNS 另由 setup 的 mesh.sha256 记录。无边界层加密、无网格独立性研究，不将压降作为工程精度基准。
- MCP 在本机握手后列出 18 项工具，读取了完整模块名下的声明。脚本正例与错误命令反例已核对。**未绑定厂商 GUI 宿主**，不将离线求解、CLI 出图或 MCP 静态验证计作实时 GUI 验收。参考 [MCP 与脚本说明书](windows/qflux-mcp.md)。

### 复测命令

在仓库根目录运行，Bench 输出放在新目录，不覆盖历史基线：

```powershell
cargo test --locked -- --test-threads=1
python validation/full_chain/test_field_vtu.py
$out = Join-Path $env:TEMP ("qfa-bench-" + [guid]::NewGuid().ToString('N'))
cargo run --locked -- --bench mock --out $out
cargo run --locked -- --bench extension --out $out
```

真实算例需额外安装 FreeCAD、Gmsh、TF-QFLUX 及匹配 Python，具备可用许可证，并为本次配置独立的 `QFLUX_AUDIT_PLAN`。用 `cargo test --locked tools::acceptance_tests::acceptance_full_chain -- --ignored --exact --nocapture --test-threads=1` 运行后，逐项核对计划输出的 JSONL、阶段状态、末场回读和工程监测，不能仅依据 cargo 的退出码。

## 常规回归

需要 Rust/Cargo 和 PATH 中的 Python 3。在仓库根目录执行：

```powershell
cargo test --locked
cargo build --release --locked
```

2026-12-16 的 v0.1.60 回归：串行（`cargo test --locked -- --test-threads=1`）与并发（`cargo test --locked`）均为 **425 passed / 0 failed / 3 ignored**，连续多轮并发复跑无新增失败。Windows 另有 14 条平台专属用例，Linux 目标不编译，记录为 BLOCKED，不计入 Linux 通过数。历史记录：v0.1.58 为 348/0/3；v0.1.11 串行为 136/0/3（v0.1.10 为 136/0/3；v0.1.9 为 123/0/3；v0.1.8 为 108/0/2）。常规回归使用临时目录、本地 HTTP/stdio 模拟服务及合成契约文件，不启动真实 FreeCAD/Gmsh/qFlux；这与真实工具验收分开统计。凭证集成测试仅写入随机测试命名空间并在结束时清理，不读写正式凭据条目。

### v0.1.60 实测输出与用例口径

Linux 上 `cargo test --locked` 的实际输出尾部：

```
running 428 tests
test result: ok. 425 passed; 0 failed; 3 ignored; 0 measured; 0 filtered out; finished in 7.23s
```

源码中共有 442 处 `#[test]`，Linux 实际编译 428 条（425 通过 + 3 个既有 ignored），相差的 14 条位于 `#[cfg(windows)]` / `#[cfg(all(test, windows))]` 门后，Linux 目标不参与编译：`src/config_credentials_tests.rs` 10 条、`src/process.rs` 1 条、`src/case_history_tests.rs` 1 条、`src/credentials.rs` 1 条、`src/ui/history_tests.rs` 1 条。该口径已用 `cargo test --locked -- --list` 与源码扫描交叉核对；Windows 上执行应看到包含这 14 条在内的完整集合，当前作为 BLOCKED 记录在 `validation/release/windows-14-blocked.json`。

三个 ignored 项分别是显式真实工具驱动、原有 Markdown 离屏视觉预览和历史页离屏视觉预览。历史预览在 v0.1.9 阶段单独显式运行并检查图片；本轮未重跑。几何、网格、求解及导出是否可用，还依赖实际安装和许可。

v0.1.11 通过既有视觉预览入口的 `QFLUX_TOOLBAR_SNAPSHOT_DIR` 选项额外生成输入区 560px、440px 和长本地模型名三种预览，已检查横向控件布局；没有为这一低影响排版变更增加新的断言测试。

v0.1.11 记录的并发不稳定项已在 v0.1.58 修复并复验：

- 模拟服务 Windows 10035：Mock LLM 与假宿主改为显式 `accept` 循环，对 `WouldBlock`/`Interrupted`（含原始错误码 10035）重试而不是丢弃监听；端到端测试的连接超时从 5 秒放宽到 15 秒。
- HTTP 中断等待超时：测试侧读超时从 4 秒放宽到 30 秒并允许就绪前重试，中断回执等待从 6 秒放宽到 30 秒，避免并发构建期把「对端尚未写完」判为失败。
- 同时修复两处既有失败用例：`default_check_args_template` 跨平台解析 Windows 反斜杠路径；环境脚本 `runtime.sh` 不再被启动器关键词 `run` 误判；440px 最小宽度下待发送队列「×」横向溢出。
- 任务提交/中止锁改为短暂等待重试（最长 1.5 秒），并发 stop 不再因瞬时占用直接失败，仍保证同一任务只生效一次。

如果后续再出现并发失败，请保留完整日志，不以「单独运行通过」代替结论。

## PDF 合成样本（v0.1.58）

PDF 相关的单元测试只使用运行时拼装的极小合成样本，不包含任何版权文档：

| 样本 | 构造方式 | 期望状态 |
|---|---|---|
| 文本层多页 | Type1 标准字体 + 每页一段 ASCII 文本 | `ok`，`[[page:N]]` 标记与总页数正确 |
| 加密 | trailer 中带 `/Encrypt` 字典 | `encrypted` |
| 扫描件 | 页面仅含图像 XObject，无文本绘制指令 | `no_text_layer` |
| 字体缺少映射 | Type0 + Identity-H，无 ToUnicode，内容为十六进制码 | `font_missing` |
| 损坏 | 只有 `%PDF-1.4` 头部的随机字节 | `corrupt` |
| 空文档 | 空内容流页面 | `empty` |
| 超限 | `set_len` 生成的稀疏大文件（>64 MiB） | `too_large`（不解析） |

样本构造代码位于 `src/pdf.rs` 的 `tests` 模块，可被知识库与附件测试复用。缓存失效、续读游标拼接、8 KiB 输出上限、UTF-8 边界与三类链路（工具/附件/知识库）均有断言覆盖。

## 真实工具验证

| 目录 | 用途 |
|---|---|
| `full_chain/` | 全链路计划、物理设置回读、格式/导出和外部后处理交接检查 |
| `repair/` | v0.1.7 的产物校验、异常传播、超时、运行隔离及归档回归 |
| `interaction/` | v0.1.8 原生过程窗口、工具中断及发布版链路验证 |
| `history/` | v0.1.9 历史归档、恢复、确认删除及合成临时案例的验证说明 |
| `credentials/` | v0.1.10 Windows 本机账户凭证隔离、旧明文清理及真实发布程序分发检查 |

脚本文件头保留本机验收路径作为执行记录。迁移时需要修改工具路径、案例根目录和测试输入来源。真实 CAD、网格、QFX、DAT、大型结果及私有配置不在源码仓库内，因此这些脚本不能在全新机器上无配置直接复现全部工程测试。

必须准备新的隔离目录，不覆盖用户案例。先按当前软件 API 适配计划和输入，再显式运行：

```powershell
$env:QFLUX_AUDIT_PLAN = 'D:\AgentTests\plan.json'
$env:QFLUX_AGENT_PREVIEW_HOST = (Resolve-Path 'target\release\qflux-agent.exe').Path
cargo test --locked acceptance_full_chain -- --ignored --nocapture
```

驱动结束表示观察记录已写出，**不代表每一个工具步骤成功**；必须检查 `tool_ok`、预期失败、工作流状态及独立产物报告，并运行相应 `verify.py`。部分旧审计适配器会拒绝覆盖已有输出，应新建案例，不能关闭保护来凑通过率。

## 已确认与未完成的范围

- Windows 实测 FreeCAD 1.1.1、Gmsh CLI 4.15.0、GUI Python API 4.15.2，以及本机已安装的 qFlux 和匹配 qfxPyApi 的 Python。不同 Gmsh 版本生成的网格数量可能不同。
- v0.1.8 发布版独立直管样本：4241 体单元，第 67 次迭代最大残差 `9.5983e-6`；同步质量不平衡约 `7.8929e-5%`，并完成官方 API 末场回读和归档散列检查。这是限定工况的链路验证，不代表任意 CAD、网格或物理模型均已验证，也不构成网格无关性或实验精度证明。
- 已验证消息排队、优先插入、旧 HTTP 请求释放、未完成工具分片不执行、本地工具进程树停止，以及 MCP 取消通知；MCP 外部计算是否停止仍需服务端确认。
- 原生窗口进程及工具输出已验证；Windows 窗口控制服务超时，截图和鼠标体验验收仍未完成。离屏 egui 测试不能替代该验收。
- 新增交互的 Linux 原生窗口和进程组分支未实跑；ICEM CFD 尚未适配可视化入口。

不要把空壳扩展名、退出码 0、初始化场或历史结果当成本次几何/网格/求解完成。数值残差、守恒、监测稳定性和物理合理性应分别验收。
