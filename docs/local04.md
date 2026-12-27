# Local04 · AxialFan 跨求解器工作流

这条专用流程从 Local03 **已归档体网格**建立新的 STAR-CCM+ 工程，不反推 CAD，不复用 STAR 解，不是任意 QFX 导入器。通用的可信 SIM 入口不变，见 [Local03](local03.md)。流程、规则与 Java 宏随主程序内置，独立于语言模型。模型不能代签执行。

## 架构与权限

**基准 → 建模设置 → 求解 → 独立重开 → 对比。** `workflow_state` 说明流程进度；`status` 说明当前证据的用途。两者不是同一个通过标志。例如 `completed + diagnostic_only` 表示对照流程已跑完，结果不能按稳定工况签收。

| 层 | 责任与边界 |
| --- | --- |
| `src/star/fan.rs` | 工作台、命令行、`star_fan_review` 共用 Rust 入口，只使用编入程序的流程与宏。模型仅能只读查询预设案例，不能传入宏、路径、执行参数或替代操作员确认。 |
| `stages.py` / `workflow.py` | 按先后依赖发现阶段，返回 `stage`、`action`、`next`。独立主管进程负责新建、执行、复核及落盘。已存在的输出永远不是创建任务的许可。 |
| `contract.py` / `mesh.py` | 将 QFlux 已签收原件转成 SI 条件与原体网格，明确旋向、坐标系、物性、流量、接口和力矩面。不是由语言模型猜参数。 |
| `BuildFan.java` / `FanField.java` | 调用本机 STAR，分建模、四核求解和无迭代重开三个进程，分别记录启动、退出和产物。 |
| `review.py` | 从源数据重算，核对完整监控和每次停步/续算决策，输出证据、差异和限制。不读取已生成的比较报告来判定成功。 |

## 操作顺序

要求 Windows、STAR-CCM+ 2510 Build 20.06.007（已验证 R8）、可信 CPython 3.11+、NumPy、h5py。沿用本机有效许可。预留至少 10 GiB 输出空间及足够的物理/虚拟内存，避免同时运行其他求解。`$agent`、`$py`、`$ref`、`$run`、`$star` 均为本机绝对路径。`$ref` 为 `AxialFan-L03` 根目录；新算时 `$run` 是旧案以外**尚不存在**的本机 NTFS 目录，父目录须存在；复核时则指定已有结果目录；`$star` 可指定安装目录中的 `starccm+.exe` 或其所在目录。Windows GUI 版在 PowerShell 下可通过 `| Out-String` 等待并捕获 JSON。

```powershell
# 只读：核对真实输入、QFX/DAT 与六份逐步表，不测试许可
& $agent --star-fan-plan $py $ref | Out-String
# 自动判断：空路径先预检，已有路径仅跟踪或复核。不启动 STAR，不写文件
& $agent --star-fan-inspect $py $ref $run | Out-String
# 仅当操作者明确授权本机求解时执行一次。此调用会等待计算及独立重开
& $agent --star-fan-run $py $ref $run $star | Out-String
# 另开终端只读查看进度；最后一行不代表进程仍在运行
& $agent --star-fan-status $py $ref $run | Out-String
# 计算后可独立复核；不启动求解器，不采信现成的 comparison.json
& $agent --star-fan-review $py $ref $run | Out-String
# 仅在已完成重开、但需补存报告时使用：重新复核，原子创建；同内容幂等，冲突拒绝。不启动 STAR
& $agent --star-fan-finalize $py $ref $run | Out-String
```

本地启动器预设 `QAGENT_FAN_PYTHON`、`QAGENT_FAN_REFERENCE`、`QAGENT_FAN_RESULT`。在工作台点 **AxialFan → 检查全流程**。随附启动器指向这次真实结果，默认仅复核，不提供重复启动。若在另一个启动环境中指定全新输出和可信的 `QAGENT_STAR_HOME`，预检成功才显示单次确认和启动按钮；关闭工作台不等于停止求解。普通 SIM 副本批算仍独立。模型工具只对与预设路径相符的当前案例可用，不接受参数，不自动切换案例。

- `ready / request_confirmation`：参考原件与新目录通过预检，尚未核验许可。运行时再次检查版本与路径并独占创建目录。
- `unconfirmed / check_process`：仅有部分现场，首先人工核对本机进程；日志最后一行不证明进程仍在运行。退出码 0 不能代替末场。
- `blocked`：按最早缺失或失败的依赖给出下一步。即使已经有比较报告，只要原件、阶段或回读证据异常就不签收。不得删目录、换号重投或放宽阈值。
- `awaiting_review`：只看进度时至多到此。用 `inspect` 或 `review` 从原件复核；`finalize` 只补持久报告，不会从任意中间 SIM 重启。
- `completed`：核验、对照已完成，必须继续读 `status`、`findings`、`decisions` 和 `torque_evidence`。缺 STAR 压力与黏性分项时不能拿 QFlux 分项比例作因果推断。

## Agent 做什么

1. 对照固定基准审计摘要及源文件 SHA-256，拒绝换网格、换结果、错版本、缺表、覆盖旧目录。读取 QFX 内部 HDF5 分区、边界编号、介质、转轴、接口、壁面参考系、初值、出入口湍流与扭矩面，输出 `contract.json`。这是一份特定基准的适配约束，不允许手改工况后沿用原基准。
2. 直接导出 17 位有效数字的 SI 节点和原多面体连接，逐区偏移点/单元索引，反转面环以匹配 Fluent c0 约定。校验全部面分段及输出指纹。导入新的 STAR 会话，核验三域单元数、20 个面组归属，建立稳态、定密度气体、分离流、二阶动量、Realizable k-ε 双层全 y+、MRF 和两对内部接口。存档为 `build/prepared.sim`。
3. 四进程在本机从 `solve/start.sim` 开始。先跑 200 步；若六个 STAR 归一化残差的末值最大值超过 1e-4，保存 `step200.sim`，每次续算 40 步再判断，最多 360 步。只延长同一次求解，不自动修改物性、工况、网格、门槛或重投。退出异常、证据缺失先核查原进程与 `started.json`、`exit.json`，不要换编号重复提交。厂商 `native.log` 保留本机排查，不随程序分发。
4. 保存 `solve/terminal.sim`。另起单进程重开二进制一致的 `reopen/saved.sim`，不初始化、不迭代。两份 `evidence.tsv` 核对步号、三域单元数、转轴、转速、六面参考系、密度、黏度、边界设定、七个报告及六个残差的完整历史、四种场量极值。有限值比较容差 `abs=1e-12, rel=1e-9`。运行方应保管好原始证据目录，文件哈希用于检测意外漂移，不是抵抗恶意篡改的数字签名。
5. 求解退出、独立回读、稳定性和物理有效性分离。`field_verified` 只说明回读一致。`diagnostic_only` 表示不能按稳定工况验收；`stable_operating_point` 也不代表试验精度。退出码 0 表示命令成功，不能代替读取状态。检查连续两个十步窗口内极差及均值漂移：总压升/力矩 ≤2%，入口流量 ≤1%；20 步最大质量不平衡和出口设定偏差各 ≤0.1%；独立核查末步最大残差 ≤1e-4。两软件的残差归一化不同。

## 对照口径

- 区域 In / Out / Rotation，共 1,991,944 单元；轴向 −Z，转速 1,800 rpm。旋转域外壳为实验室系，其余五个面随区域旋转，力矩相对原点取 +Z，不转换为轴功率。
- ρ=1.225 kg/m³，μ=1.789e−5 Pa·s。入口总表压 0 Pa；出口固定 60 CFM，即 0.028316846592 m³/s。STAR 质量流入口类型用负设定值表示外流，外法向报告必须入口负、出口正。QFlux 出流约束与 STAR 法向定质量流量的速度剖面可能不同。固定点不是自由风量。
- 压力取同名进出口面积平均，升量为出口减入口。`总压升差 = 静压升差 + 出口动压差 − 入口动压差`，差异百分比为 `100*(STAR−QFlux)/abs(QFlux)`。质量不平衡分母是两端质量流量绝对值较大者。不能用压升差直接归因于网格、壁面或求解器准确度。
- 未做网格独立性、实测标定、全 P-Q 曲线或瞬态验证。要隔离出口处理影响，应保留原始方案，另案只改变出口约束，在共同的上游内截面复核速度剖面和压力。

开发回归：`python validation/star/test_axial.py`（合成反例，不消耗许可）。真实复核使用上面的 `--star-fan-review`，不要从工作副本运行案例目录里的脚本。

回放测试：`python validation/star/replay_axial.py <基准目录> <已有完整结果目录> <二者之外的临时父目录>`。从真实输入重新打通 `run`，在调用原生进程的边界回放本次归档输出，对照报告并在临时副本注入损坏。此回放不等于另一次原生求解，且不写入原案。`validation/interaction/workbench_smoke.py <exe> --fan-expect completed` 通过隐藏窗口调用预设复核，不点击提交。
