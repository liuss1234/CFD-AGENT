# Local05 · 通用本机工程流程

这个入口处理**已有、可信、自包含、已设置的原生工程**。它不是通用 CAD 自动建模器，也不在 QFX 和 SIM 之间转换。旧版建模、网格、QFlux 工作流和 [AxialFan 专项](local04.md) 仍独立可用。新入口在本机运行，不依赖模型、SSH 或 Slurm。

## 工作台

1. 展开 **通用工程 · 识别、求解与恢复**。用「选工程」指定 `.qfx` / `.sim`；或「选目录」指定输入目录、已有 Local05 结果根目录。目录只检查本层和 `03_project` 的直属工程，不递归搜索旧作业。多份工程请明确选择；发现旧任务或同目录 DAT 时不由目录推断提交权。
2. 点 **只读检查**（Local05 原名「检查与规划」）。`ready` 只说明格式、路径和指纹可供确认，未核实外部软件、工程内容、许可或物理设置。原生工程可能包含自动动作；只使用已审查、无外部脚本、外部写入或自动导出的工程。程序不能把不受信任的原生文件变成安全文件。
3. 若需计算，填一个**尚不存在**的本机 NTFS 目录（父目录须存在），选择可信软件安装路径，核对核数或新增步数，确认一次本机离线计算。请预留多份副本空间，避免与其他求解任务并行。更改输入、目标、安装或资源后需要重新确认。计算开始后不要关闭程序；关闭不等于中止。
4. 计算后结果根目录包含 `04_results/report.json`。重新「检查与规划」会从原件复验，不信任现有报告。也可从结果页只读打开该根目录，查看底层任务。工作台检查不会改变当前聊天案例。助手的 `case_flow` 只读工具只看当前案例，不接受路径、宏、资源或启动参数。

### QFlux 后台隔离

执行前需要 **Python 3.11+ 与 h5py** 只读检查保存后的 HDF5 元数据。启动器已配置本机解释器；手动运行 CLI 可用 `$env:QAGENT_FLOW_PYTHON` 指定可信的 `python.exe` 绝对路径。未配置时依次尝试预设解释器和 PATH（跳过 WindowsApps）。这不是厂商自带的 `pyQFlux.exe`。检查不用 Python 修改 QFX。

QFX 内部可以保留原工程的绝对监测路径，单纯复制文件、查看 GUI 导出的 JSON 都不能证明路径隔离。新运行将源文件按哈希冻结在 `00_agent/flow/prepare/model.qfx`，用原生接口另存 `03_project/model.qfx`，检查持久化的 `save.path`、每个 `runtimeFile` 及残差监测器，再用独立原生进程重开工作副本、核对规范化设置。`routing.json` 记录两份工程的指纹和监测器数。求解闸门与后台作业绑定执行副本。`review_output_paths` 表示这条链未通过，停止在求解前。当前仅接收安全的 ASCII 区域与监测名称，不接受多案例 QFX、重启动或 CSR 导出。

`native_precheck_warning` 表示 QSolver 自带预检输出过异常，与 Agent 自己的前置检查和末场验收分别记录。遇到该提示应检查本次作业的 `stdout.log` 和 `stderr.log`，不能把结果当成厂商预检通过。若旧任务在求解后没有自身残差表，不借用旧工程监测、不补造回执。

## 共用协议

`src/flow.rs` 负责有界发现、权限、冻结输入、独占建案和结果发布；`src/flow/adapters.rs` 桥接现有 QSolver 独立监督器与 STAR 原生批算；`src/flow/review.rs` 根据 `task_view` 的任务身份、执行和验收状态核验原件，决定可执行的下一步。新目录即一次任务的隔离边界，固定子任务号 `flow05` 在不同案例间不可互换。用户确认是对本次输入的授权，不是对目录里任意代码的授权。仅外部工具负责几何、网格或计算。

| 分支 | 执行与复核 | 支持范围 |
| --- | --- | --- |
| QFlux | 内置 `qflux_read.py` 通过 `pyQFlux.exe file` 在副本上回读原生工程。核对区域、材料、面集合和边界类型，生成本次 `model.setup.json`；保留原生边界名、角色和对称面，不重写源工程。走原有 `solve_gate`，不接受豁免。校验进程退出、末步残差、工程与 DAT 指纹，再开独立进程读回压力和速度四个量的范围，并复核设置。 | 已配置单区定常、无重力、等温层流，常量物性，单个法向速度入口和压力出口、静止无滑移壁面、可含原生对称面。1–8 核，工程迭代上限 1–10000，监督器限时 45 分钟。瞬态、旋转或不支持的类型不强行套模板。 |
| STAR-CCM+ | 复用本机 STAR 入口和内置宏；核对安装、额外步数，保存 `terminal.sim` 后由独立进程无迭代重开，核对网格、步号、场采样、报告和残差。 | 已设好网格、连续体、边界及物理的自包含定常流动 SIM，单进程，新增 1–1000 步；本机验证 2510 Build 20.06.007。沿用已有工程解。 |

`workflow_state` 是流程状态；`stage` 是当前环节；`action`、`next` 是下一步。`field_verified` 只代表相应原生末场核验。`finish_reason` 由复核时的原始证据推导，和永久报告分离：`solver_reported_residual` 是厂商报告；`iteration_limit` 是到达步数上限且未见达标回执；`requested_steps` 是完成指定新增步数；`stop_unclassified` 需核查。即使 `completed`，`convergence_verified` 和 `auto_resubmit` 仍为 false。没有网格无关性或物理精度背书。

### 只修派生物，不猜测求解状态

- `choose_input` / `inspect_history`：选择具体工程或检查历史，绝不按最近修改时间投算。`select_transient_workflow`：已识别瞬态，保留物理设置，需另选支持瞬态的流程。
- `unconfirmed`：缺少完整回执。查本机进程和原任务，切勿把末行当作进程仍在运行的证明。既不自动重算，也不把已有报告当成功凭据。
- `resume_readback`：仅 QFlux 已成功结束、末场唯一、原生回读尚未创建、先前明确停在回读前，且输入、预检、任务、末步和文件指纹全部匹配时，允许一次**只回读**。独占写恢复回执；既不执行 QSolver，也不删除原失败记录。已尝试或状态不明不能反复补读。
- `restore_derived`：从独立原件重算证据并逐字节比对封存记录，检查所有已有派生文件无冲突后，独占补建缺失报告或设置，复核后才报完成。重复操作只读。丢失原件、指纹不符、已有内容冲突、复制或搬移导致身份不符时拒绝修补。SHA-256 用于一致性检查，不是身份认证或防恶意篡改的签名。

### 本机 CLI

PowerShell 下 GUI 子系统程序可以通过管道等待并取得 JSON。路径均为本机绝对路径；`$src` 是文件或目录，`$out` 是新案例根，`$install` 是 QFlux 安装目录或可信 STAR 入口。计划之后须人工核对所选文件、哈希及计算范围。`--flow run` 本身即明确的一次运行授权。

```powershell
$p = (& $agent --flow inspect $src | Out-String) | ConvertFrom-Json
$p | Format-List
# 仅当请求确认且已人工检查输入和资源时执行。QFlux 为核数，STAR 为新增步数。
& $agent --flow run $src $out $install $limit $p.input_sha256 | Out-String
& $agent --flow inspect $out | Out-String
& $agent --list-tasks $out | Out-String
# 仅在对应 action 出现时择一使用：
& $agent --flow repair $out | Out-String
& $agent --flow resume $out $install | Out-String
```

CLI 退出码 0 可能是 `ready`、`repairable` 或 `completed`；必须解析状态，不凭退出码签收。2 表示阻断、未确认或参数错误。`00_agent/flow/` 保存请求、阶段证据和核验清单。验证依据为本案例内的冻结输入，不依赖后来可变的外部原件或最新任务指针。整目录复制到别处不赋予新任务的提交权。
