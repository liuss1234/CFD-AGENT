# v0.1.70 · TF-QFLUX 本机执行适配器圆管回归

**2026-12-22，程序接口真机联调通过。** 在一个独立空白的 TF-QFLUX 窗口，新建工程、实际提交一次求解、独立回读末场、导出原生图片并自动生成报告。未调用付费模型，未验证模型自主选工具的能力。无人工补录，无后台降级，无离屏重绘。

[脱敏数据、调用耗时与 SHA-256](pipe-v0.1.70.json) · [架构与执行边界](../../docs/architecture.md) · [真机测试入口](../../src/agent/pipe_live.rs) · [反例与交付复核](../../src/pipeline/qflux/tests.rs)

## 1. 基准与实测

| 项目 | 本次设置或独立回读 |
| --- | --- |
| 工具 | FreeCAD 1.1.1；Gmsh 建网 CLI 5.0.0-git-9294c5a，回读 API 4.15.2；TF-QFLUX Core 5707 |
| 几何 | X 轴直圆管，内径 10 mm、长 120 mm；STEP 回读为 1 个封闭实体 |
| 网格 | 五块 O 型结构化网格，轴向 40 层；5,945 节点，5,280 个体单元，100% HEX8。单区米制 CGNS；入口、出口、壁面分别 132、132、960 个面 |
| 最小质量指标 | 体积 1.11433×10⁻⁹ m³，minDetJac 9.42069×10⁻¹¹，minSICN 0.277884 |
| 物性与边界 | 水，ρ = 997 kg/m³，μ = 0.00089 Pa·s；入口 0.010 m/s，出口表压 0 Pa，无滑移壁面 |
| 数值设置 | 稳态层流，不计重力与能量方程，动量一阶迎风，双核，最多 300 步，残差限值 10⁻⁶ |

| 末步验收项 | 第 89 步实测 | 判据 | 结果 |
| --- | ---: | --- | --- |
| 迭代步数 | 89 | 1–300，非初始化 DAT | 通过 |
| 最大残差（连续性） | 8.04660×10⁻⁷ | 各方程 ≤ 10⁻⁶ | 通过 |
| 相对质量不平衡 | 4.90875047×10⁻⁷ % | ≤ 0.01% | 通过 |
| 静压差（入口减出口） | 0.41422420991 Pa | 相对同工况基准 0.414224 Pa 偏差 ≤ 5% | 通过，偏差 0.00005068% |
| 原生图与报告 | 速度、静压、残差各 1 张 | 与同一次末场关联，HTML 中各嵌入一次且字节相同 | 通过 |
| 重复提交 / 手工补录 | 0 / 0 | 均为 0 | 通过 |

- 入口、出口有符号质量流量分别为 −7.741277639×10⁻⁴、+7.741277677×10⁻⁴ kg/s。计算式为 `abs(入口 + 出口) / abs(入口) × 100%`，绝对差约 3.80×10⁻¹² kg/s。
- 入口、出口监测静压分别为 0.41422420991、−1.19484×10⁻¹⁷ Pa。三项速度残差 U.x、U.y、U.z 为 6.72×10⁻⁹、2.0578×10⁻⁷、1.0326×10⁻⁷。
- 本次宿主状态没有返回步号。用原生加载的 `pipe-00089.dat`、末场独立回读、求解日志和同末步监测表交叉确认，不把退出码 0 当作收敛。历史对照见[圆管记录](../README.md#v0168-live)。此项验证同设置的回归一致性，不是网格无关性研究或实测精度证明。

## 2. 验收与边界

| 编号 | 结果 | 依据与限制 |
| --- | --- | --- |
| T01 标准接口 | 通过 | [ExecutionAdapter](../../src/pipeline/execution.rs) 分开 describe、probe、validate、submit、status、cancel、collect；[本机实现](../../src/pipeline/qflux.rs) 与调用方分离。 |
| T02 原生执行 | 通过 | 测试走 Agent 的固定配方和 MCP 宿主校验，经本机适配器生成 `solve.json`，对应原生任务 1、attempt 1；没有改用控制台。 |
| T03 输入 | 通过 | [输入检查](../../src/pipeline/qflux/inputs.rs) 对照 STEP、MSH、米制单区 CGNS、分组、网格清单、验收后的 QFX 和工况。非本次文件或摘要变化拒收。 |
| T04 提交 | 通过 | 同一案例按排他创建保留首算。实测仅提交一次；超时、重启、换操作号重复提交由隔离测试覆盖，不再发求解命令。 |
| T05 状态和取消 | 通过（含隔离测试） | 正常完成走真机；错任务、断连、状态不明、取消拒绝、取消请求与确认分离用受控回执验证。未中断真机作业，未验证真机取消终态。 |
| T06 末场 | 通过 | 末场、监测量和同工程回执独立复核；旧场、初始化场、同名替换和不同宿主均不能充当本次结果。保留求解前和写回后的 QFX 摘要。 |
| T07 原生后处理 | 通过 | TF-QFLUX 原生窗口导出 z=0 速度、静压和四条残差曲线。批次、场摘要、原图字节与有效像素检查；旧图、空白、透明等用反例覆盖。 |
| T08 报告 | 通过 | 自动生成 HTML 与独立复现卡，`missing=[]`。核对工况、网格、版本、同末步监测量、数据来源和三张原图。 |
| T09 兼容性 | 通过（所测范围） | 旧方案、工作台和悬浮窗、原有 11 个固定动作及后台路径保留。结构预检和方案草稿仍然是 `executable:false`，没有增加远程执行。 |
| T10 效率 | 已记录；模型自主测试未做 | 记录每次工具用时及实际调用数。没有模型请求，不将程序耗时与模型自主测试比较。 |
| T11 可扩展性 | 通过 | 测试适配器复用泛型 launch，非法输入在发送前拦截。附加目录不能借此获得执行权限。没有新增厂商接口。 |

**真机用时 39.42 s**。18 次 Agent 工具调用，失败 0 次，重试 0 次。其中实际用了 8 种原有固定动作：inspect、init_project、set_material、convert_boundary、save_project、start_solver、solver_status（3 次轮询）、export_slice。随包 CGNS 转换脚本独立调用，耗时计入总时长，不计作 Agent 工具。模型请求、Token、缓存 Token 和用量缺报均为 0。

**修复与复核范围：** 首算预检 0 阻塞、1 警告、2 提示，其中警告是 MSH 无显式单位。保留原报告；现仅在 STEP、MSH、CGNS 与米制清单全部匹配时消除该警告。另修复工程移动后的路径错误、查询中断可能沿用旧状态、终态到独立读场之间同名替换等问题。首算后用同一批原件只读复核，并以隔离反例测试修复项，没有重投求解。

## 3. 证据定位

仓库只保留脱敏 JSON，不包含工程、宿主设置、原始日志或厂商程序。以下为独立测试案例内的相对路径：

| 对象 | 路径 |
| --- | --- |
| 几何、网格 | `01_geometry/pipe.step`、`02_mesh/pipe.msh`、`02_mesh/pipe.cgns`、`02_mesh/pipe.expected.json` |
| 工程与末场 | `03_project/pipe.qfx`、`03_project/pipe-00089.dat`；`pipe-00000.dat` 不可用于验收 |
| 提交到导出 | `00_agent/pipeline/` 下的 `solve.json`、`status.json`、`result.json`、`native.json`；`00_agent/gui_operations/op-solve.json` 和 `op-native.json` |
| 原生图片 | `04_results/slices/native/` 下的 `speed.png`、`pressure.png`、`residual.png` |
| 交付 | `04_results/reports/evidence-20261222-133347-962.html` 及同名 `.card.json` |

## 4. 最终回归与复测方法

- Rust 默认回归：**514 通过、0 失败、8 默认跳过**。其中 3 项显式执行通过：`structured_pipe` 真机首算，以及 `audit_delivered_pipe`、`handoff_solved_receipt` 两项只读复核。
- 余下 5 项未执行：`live_handoff` 需要专用 Windows/VTK 夹具；`live_pipe_project` 需要另一空白窗口和新工程；`acceptance_full_chain` 需要单独的 QFLUX_AUDIT_PLAN；`history_visual_snapshots` 和 `visual_snapshots` 是手工生成 UI 预览的任务。
- Python 全链测试 **24 通过、0 失败**。开发版构建通过，版本输出 0.1.70。[四种 CLI 预检](../README.md#pipeline-v1)退出码依次为 0、0、2、2，均不可执行。
- Windows 原生工作台 125% 缩放，模型和宿主为本地桩：第一次切回对话时记录到约 159×27 的异常窗口尺寸，断言失败；同一构建、单独配置连续两次复测通过，覆盖草稿隔离、窄窗、收起展开和输入保持。首次尺寸变化原因未确定。

以下命令在仓库根目录运行，需要 Rust 工具链和可用 Python（含 gmsh、numpy、h5py）。将 `QFA_FREECAD_BIN` 指向包含 FreeCADCmd.exe 的安装目录；非默认 Python 另设 `QAGENT_TEST_PYTHON`。

```powershell
cargo test --locked
python -m unittest discover -s validation/full_chain -p 'test_*.py' -v
cargo build --locked
python validation/interaction/workbench_smoke.py target/debug/qflux-agent.exe
```

**只读复核**：将 `QFA_SOLVED_ROOT` 设置为原始案例根目录（包含 00_agent、03_project），不需要新窗口，不提交作业。原始回执含绝对路径，移动后的副本不能假定仍满足路径校验。

```powershell
cargo test --locked --bin qflux-agent -- --ignored --exact pipeline::qflux::tests::audit_delivered_pipe agent::tests::handoff_live::handoff_solved_receipt --nocapture --test-threads=1
```

**新建真机案例**：以下命令会实际求解一次，不属于只读复核。需要 Windows 交互桌面、可用的 TF-QFLUX 和随包 MCP。先单独打开一个空白且已注册的 TF-QFLUX 窗口，再设置本进程环境变量：

| 变量 | 要求 |
| --- | --- |
| QFA_LIVE_DIR | 父目录存在、目标目录尚不存在的新绝对路径 |
| QFA_QFLUX_ROOT | 含 pyQFlux.exe 和 qflux-mcp 子目录的安装根目录 |
| QFA_QFLUX_GUI_PID | 刚打开的独立空白 TF-QFLUX 进程号，不自动改绑其他窗口 |
| QFA_FREECAD_BIN / QFA_GMSH_EXE | FreeCAD 的 bin 目录及 Gmsh 可执行文件完整路径 |

```powershell
cargo test --locked --bin qflux-agent agent::pipe_live::structured_pipe -- --ignored --exact --nocapture --test-threads=1
```
