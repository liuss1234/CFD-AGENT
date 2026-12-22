# v0.1.70.1 稳定性补丁 · 程序接口验收

**2026-12-22，用户已确认验收。** RC3 的 F01–F07 在约定范围内通过。本版基于 [v0.1.70](https://github.com/liuss1234/CFD-AGENT/commit/71e0aeabefd20e62cd34be6c4038337fae7f8135)，未增加新求解器、远程运行或付费模型调用。程序接口测试与模型自主执行不混计。

[实测数据与完整摘要](pipe-v0.1.70.1.json) · [统一更新日志](../../CHANGELOG.md#v01701) · [上版记录](pipe-v0.1.70.md)

## 验收结论

| ID | 判定 | 复现、修复与验证 |
| --- | --- | --- |
| F01 | 通过（隔离） | 修复前，已受理后查询 running 再换编号，发送 2 次。现在[取消意图](../../src/pipeline/qflux/recovery.rs)独立于厂商状态，按运行、宿主、提交操作号和原生任务关联。已受理及传输不明两组，经断连、进程状态重建、连续 3 次查询和换号后均只发送 1 次。明确拒绝、受理、未确认及实际终态分别验证。 |
| F02 | 通过（隔离与 CLI） | 修复前，写票后没有原回执时状态核查失败。现在[核查入口](../../src/pipeline/qflux.rs)及 CLI 区分未发、可能已发、待核查、已绑定；无回执时只保留观察，不据最近任务认领。迟到的原回执可恢复原绑定，换宿主被拒。自动重投 0 次。 |
| F03 | 通过（旧、新实包） | [独立复核器](audit_package.py)按包外可信摘要和包内相对路径核对。旧包 90 文件、新包 91 文件移到独立目录，禁止读取包外文件仍通过。缺 DAT、同名同大小替换、跨目录 expected.json、路径逃逸均拒绝；源包文件树前后相同。 |
| F04 | 通过（实测及反例） | [溯源](../../src/repro/provenance.rs)取自与输入摘要匹配的几何、网格、转换和末场记录。真实复现卡缺项为空。未知版本构造反例命中 missing；更换当前安装配置不改变历史版本。CLI、桌面、PE、报告与卡片按展示版本统一；旧卡维持原版本。 |
| F05 | 通过（原生桌面） | 125% / 120 DPI，880×720 工作台与对话连续往返 20 次，非预期缩小、关键内容裁剪、输入丢失、断言失败均为 0。另做主动最小化还原探针。见[脚本](../interaction/workbench_smoke.py)和[欢迎页](../../src/ui/chat.rs)。 |
| F06 | 通过（共享调度） | [Dispatcher](../../src/pipeline/execution.rs)为测试适配器及本机实现共用入口，覆盖 describe、probe、validate、submit、status、cancel、collect，验证正常收集、断连恢复、取消、不重复发送。草稿、附加目录没有执行入口。 |
| F07 | 通过（最终候选真机） | [首算](../../src/agent/pipe_live.rs)实际绑定新开的独立空白 TF-QFLUX GUI，建模至报告 38.38 s；终态 QFX 和 DAT 摘要、独立读场、同末步监测表及原生三图同时通过。之后未改动运行代码、未重算。 |

### 构建与回归

- 冻结清单 275 文件，源码指纹 `06edcbc25b4afdacd98ba1a2e55599cc644fb5c1cdce368b257f9f84b6196e71`。同源 Windows 开发构建用于 UI/CLI，测试构建用于受控真实接口调用。各自 SHA-256 见数据 JSON；不是安装器或发布签名。
- RC3 全量 Rust **524 通过、0 失败、8 默认跳过**；Python **26 通过、0 失败**。相对上版增加 10 个默认 Rust 测试、2 个 Python 测试。另跑适配器子集 13 通过、1 默认跳过，属于全量子集，不重复计数。CLI 预检退出码 0、0、2、2，均不可执行。独立 CLI 中断夹具 5 种观察均无写入或重投。
- 8 个默认跳过中，另显式完成 `structured_pipe` 一次真机首算；`audit_delivered_pipe`、`handoff_solved_receipt` 两项分别对新旧原件只读执行，各 2 通过。其余 5 项未运行：`live_handoff` 要求专用历史 Windows/VTK 夹具；`live_pipe_project` 需要额外空白窗口和新案例；`acceptance_full_chain` 依赖另一份 QFLUX_AUDIT_PLAN；`history_visual_snapshots`、`visual_snapshots` 为可选手工 UI 预览任务。
- 早期桌面证据：RC1 虽通过行为测试，截图发现首页图标被滚动区裁掉一截。RC2 扩展检查后，440×600 排队状态暴露居中文字边界断言。RC3 将欢迎页与对话的滚动分离、收紧装饰留白，按可用宽度绘制提示；同一断言及 20 次往返均通过。前两版没有提交真机求解。
- 最小化探针：Windows `IsIconic=true`，客户区与系统最小化指标均为 199×34 物理像素，换算 159.2×27.2 逻辑点，吻合原 159.1875×27.1875 记录。原日志没有记录最初由谁触发最小化。现只暂停异常占位帧的布局、导航与浮层，不强行恢复窗口或暂停后台任务。主动诊断和正常往返分开计数。

### 真机结果

FreeCAD 1.1.1 → Gmsh CLI 5.0.0-git-9294c5a → 独立 Gmsh Python API 4.15.2 → 米制单区 CGNS → TF-QFLUX Core 5707 本机 GUI → 原生后处理。几何、网格、导出、末场回读分别记录 FreeCADCmd.exe / Python 3.11.14、python.exe / 3.11.9、python.exe / 3.11.9、pyQFlux.exe / 3.8.0。

直管内径 10 mm、长 120 mm，水 997 kg/m³，动力黏度 0.00089 Pa·s，入口 0.010 m/s，出口表压 0 Pa，无滑移，稳态层流、动量一阶迎风、双核。五块 O 型结构化网格，5,280 个体单元全部 HEX8，5,945 个节点。基准只用于同设置软件回归，不代表网格无关或实验验证。

| 验收量 | 实测 | 门槛 |
| --- | ---: | --- |
| 末步 | 89 | 1–300 |
| 最大残差（连续性） | 8.0466×10⁻⁷ | ≤ 10⁻⁶ |
| U.x / U.y / U.z | 6.72×10⁻⁹ / 2.0578×10⁻⁷ / 1.0326×10⁻⁷ | 各 ≤ 10⁻⁶ |
| 入口 / 出口质量流量 | −7.741277639×10⁻⁴ / +7.741277677×10⁻⁴ kg/s | 同一末步有符号数据 |
| 相对质量不平衡 | 4.90875047×10⁻⁷ % | ≤ 0.01% |
| 静压差（入口 − 出口） | 0.41422420991 Pa | 对 0.414224 Pa 相对偏差 0.00005068%，≤ 5% |
| 原生图 | 2 张云图 + 1 张四曲线残差图 | 同批同场，HTML 解码逐字节一致 |
| 重复求解 / 人工补录 | 0 / 0 | 均为 0 |

- 本轮 18 次 Agent 工具调用，含 3 次状态轮询；求解提交一次、工具失败 0、重试 0。CGNS 转换为独立脚本，计入总时长。上轮 39.42 s，本轮 38.38 s，单轮少 1.04 s（2.64%），不作性能提升统计推断。未安排真实大模型请求，Token、费用或自主决策效率不作对比。
- 本次 `pipe-00089.dat` 与旧末场内容散列相同，不能只凭 DAT 证明来源。复核新宿主、独立工程、运行号、写回前后 QFX 和监测区域均与旧案例有别。时间顺序为 14:57:25.009 写发送标记 → 14:57:32.155 生成独立 DAT → 14:57:35.387 固定终态摘要 → 14:57:37.056 独立回读签收 → 14:57:40.620 原生图签收。两个 DAT 不指向同一文件。终态一步读不到步号时，按当前 DAT、求解记录及五份末步监测表交叉核验。
- 工程内 `00_agent/pipeline/` 包含 solve、dispatch、status、result、native 的 JSON 记录；`03_project/pipe.qfx`、`03_project/pipe-00089.dat` 是工程与末场；`04_results/slices/native/` 保存三张原图；`04_results/reports/evidence-20261222-145743-175.html` 和同名 `.card.json` 为自动交付件。原始工程、绝对路径、窗口记录与本机回归日志不纳入仓库。

## 可复核步骤

在仓库根目录、Windows 交互桌面使用 PowerShell 运行。编译环境 Rust 1.99.1，Python 3.11.9，gmsh 4.15.2、NumPy 2.4.6、h5py 3.16.0。需要 FreeCAD 的 bin 目录（`QFA_FREECAD_BIN`，含 FreeCADCmd.exe 和 VTK CGNS 库）和 Python（`QAGENT_TEST_PYTHON`）。程序显示号 `0.1.70.1`，Cargo 使用 `0.1.70+hotfix.1`，均不是下一功能版版本号。

### 1. 隔离回归与桌面

```powershell
cargo test --locked --offline pipeline::qflux:: -- --nocapture --test-threads=1
cargo test --locked --offline pipeline::execution::
cargo test --locked --offline --no-fail-fast
python -m unittest discover -s validation/full_chain -p "test_*.py" -v
cargo build --locked --offline
$exe = (Resolve-Path target/debug/qflux-agent.exe).Path
& $exe --version
python validation/interaction/workbench_smoke.py $exe --scale 1.25 --probe-minimized --cycles 20
```

工作台用独立配置和本地桩，不连真实求解器或模型。诊断阶段仅最小化和恢复测试脚本自己的窗口，主动最小化不计入 20 次往返。各轮检查 880×720、缩放、折叠状态、导航、输入、发送按钮、首页标志及四张任务卡。另测三栏、窄窗、收起展开、方案草稿与模拟对话。四项 [CLI 预检](../README.md#pipeline-v1) 的成功/失败均需 `executable:false`。

### 2. 只读核查和归档迁移

```powershell
# QFA_SOLVED_ROOT 是保存原始任务回执的案例根，不是解压目录。
& $exe --inspect-submission $env:QFA_SOLVED_ROOT
# QFA_ARCHIVE_ROOT 是已经解压的案例目录。可信树摘要来自包外受控记录，不能根据待验副本自签。
$anchor = (Get-Content -Raw validation/pipeline/pipe-v0.1.70.1.json | ConvertFrom-Json).archive_tree_sha256
python -I validation/pipeline/audit_package.py $env:QFA_ARCHIVE_ROOT --sha256 $anchor
python -I validation/pipeline/check_migration.py $env:QFA_ARCHIVE_ROOT --sha256 $anchor
```

- `not_sent`：新票据已写入但尚无发送标记和 GUI 操作记录。仅陈述记录所示进度，不提供重投授权。
- `possibly_sent`：已越过发送标记，未见对应操作回执；`review_required`：历史票据无派发证据、操作未结束或回执不一致。对照原窗口、求解日志、`00_agent/pipeline/` 和 `00_agent/gui_operations/`，不得删除票据或根据最近任务号认领结果。
- `bound`：原生提交回执、宿主、工程及任务号一致。在线时只查 `solver_status`，独立核验前仍非完成。取消状态存在单独的 `cancel.json`（明确拒绝后的再次请求另存），传输不明确时只允许核对。不把请求受理当作厂商已经停止。
- 归档复核使用 Python 标准库，不导入包内代码、不连接旧窗口、不修改回执。旧版原始 ZIP 解压后省略 `--sha256` 即使用已固定的 90 文件树摘要。树摘要为对所有普通文件的「相对 POSIX 文件名 → SHA-256」映射用 Python `json.dumps(..., sort_keys=True, separators=(",", ":"))` 规范化后再次取 SHA-256。链接、越界、多余文件、同名替换及缺件均拒收。对新目录用原生工程回读入口仍应执行原路径约束；离线复核不授予续算权限。

### 3. 真机首算与只读复核

独立测试需明确指定新绝对目录、独立空白 GUI PID 和安装路径。详细参数见[上版环境说明](pipe-v0.1.70.md#4-最终回归与复测方法)。下列首条命令会启动一次真实求解，**已交付案例不要重跑第一条**。后两项只读复核用原始目录，不修改旧工程。

```powershell
cargo test --locked --offline --bin qflux-agent agent::pipe_live::structured_pipe -- --ignored --exact --nocapture --test-threads=1
cargo test --locked --offline --bin qflux-agent -- --ignored --exact pipeline::qflux::tests::audit_delivered_pipe agent::tests::handoff_live::handoff_solved_receipt --nocapture --test-threads=1
```

### 范围与回滚

- 未测试付费模型自主执行、其他厂商、跨机调度或厂商实际取消终态。没有在唯一一轮已授权的首算中注入真实断连或取消。取消、拒绝和超时的反例在隔离测试中执行。
- 发现问题时保留新旧工程和全部回执。先核对未决任务，再在独立目录恢复 [71e0aea](https://github.com/liuss1234/CFD-AGENT/commit/71e0aeabefd20e62cd34be6c4038337fae7f8135) 的源码和对应二进制。新票据含新增协议字段，不让旧版接管未决任务；不要删票、覆盖工程或对同一目录重复提交。如需回退共享分支，应使用新的回退提交保留历史，不改写已发布记录。
