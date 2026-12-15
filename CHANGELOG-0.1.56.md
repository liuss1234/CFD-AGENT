# QFlux Agent 0.1.56 · Windows x64

本地 Release 版，包含从 0.1.54 之后合并的操作跟踪和工程复用改进。解压后运行 QFluxAgent-0.1.56-win64.exe。QFlux、MPI、许可证、模型与工程需另行配置。

## GUI 操作跟踪

- 通过 qflux_execute 调用时，宿主以原子替换方式在案例的 00_agent/gui_operations 目录写入 submitted、running、done 或 failed。未建案例时记录位于工作区的 _previews/gui_operations。
- 对打开、修改、保存等操作指定 operation_id。相同案例、宿主、编号和脚本文本再次调用只读取记录。编号最多 96 个 ASCII 字母、数字、下划线或横线。省略时生成新编号。状态未知时保留原编号和脚本，不要用新编号重复提交。
- MCP 超时后，Agent 继续等待已启动的脚本，默认每 250 毫秒读一次记录，每 10 秒更新进度。等待受求解超时配置和取消按钮约束。未见启动记录时最多额外核对至提交后 30 秒。宿主退出后停止等待并提示核对产物。取消等待不能终止已经进入 GUI 线程的工作。
- done 表示脚本已正常返回。异步求解、收敛和物理结果仍需分别核验。直接调用厂商 MCP 工具不会启用此跟踪机制。日志中可包含脚本打印的内容，请勿打印凭据。

## 在 qflux_execute 的 Python 中使用

- qagent.capabilities() 检查当前 API 是否具备导入导出、LIC 和监控数据加载等接口。
- qagent.si(60, "CFM") 返回 0.028316846592 m³/s，qagent.si(1800, "RPM") 返回 60π rad/s。未知单位或非有限值报错。
- qagent.save_checked(path, verify, edit=None) 先按需导出并交给 edit 原地修改 JSON，再原生导入、重新导出。仅当 verify(document) 明确返回 True 时才保存一次到新的 .qfx 路径。失败不会回滚内存中已经做过的修改。调用方应检查转速、方向、边界和接口，再独立打开保存结果验收。
- qagent.open_once(case, data=None) 只复用本宿主经该方法打开且路径、大小和修改时间一致的活动工程及结果。返回本次实际发生的读取耗时，命中时返回空字典。外部修改、重新加载或切换宿主后需重新核验。该方法不会替换其他活动工程。

## 测试范围

新增延迟完成、编号防重、取消、脚本异常、流量校验、缓存失效等自动化测试。真实工程的重放比较另见 AxialFan 实测报告。对应源码在 src/agent/gui_job.rs、gui_job.py 和 gui_helpers.py。
