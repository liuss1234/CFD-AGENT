# QFlux Agent 0.1.57 · Windows x64 Release

解压后运行 QFluxAgent-0.1.57-win64.exe。QFlux、MPI、许可证和模型需在本机另行配置。此包不含用户工程或任何密钥。

## 离线求解任务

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

## 三维后处理

在 qflux_execute 的 Python 中用 qagent.open_once(case, data) 打开工程与末场。长操作继续使用 operation_id 追踪。

- qagent.cylinders(specs, draw) 按几何参数和排除区域建立圆柱切面，批量隐藏表面并切换切面。每个 spec 提供 origin、axis、radius 和可选的 exclude_zones。draw(spec, name, item) 执行数值范围检查、视角及出图。每次重新绘图，返回几何创建耗时、总耗时、复用标记和回调结果。复用范围限当前 GUI 宿主和已核对的工程。切勿手动修改 QA_ 前缀的受管切面。
- qagent.load_monitors(folder, sources, minimum) 载入外部监控数据，检查最少行数。工程、末场、监控来源和文件大小及修改时间未变时，可复用已加载曲线。需要核对导出曲线与原始监控数据。
- 大文件仅查询监控值时优先选择 qflux_job 的 monitors。需要云图、通量重构或空间分布时再打开完整末场。
