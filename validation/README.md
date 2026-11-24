# 验证脚本与覆盖范围

这些脚本用于区分 Agent 调度/解析缺陷、参数传递错误和外部 CFD 工具限制。Agent 不原生实现 CAD、网格或 CFD 算法。

## 常规回归

需要 Rust/Cargo 和 PATH 中的 Python 3。在仓库根目录执行：

```powershell
cargo test --locked
cargo build --release --locked
```

2026-11-24 的 v0.1.10 Windows 本机回归结果为 **136 passed / 0 failed / 3 ignored**（v0.1.9 为 123 passed / 0 failed / 3 ignored，v0.1.8 为 108 passed / 0 failed / 2 ignored）。常规回归使用临时目录、本地 HTTP/stdio 模拟服务及合成契约文件，不启动真实 FreeCAD/Gmsh/qFlux；这与真实工具验收分开统计。凭证集成测试仅写入随机测试命名空间并在结束时清理，不读写正式凭据条目。

三个 ignored 项分别是显式真实工具驱动、原有 Markdown 离屏视觉预览和历史页离屏视觉预览。历史预览在 v0.1.9 阶段单独显式运行并检查图片；本轮未重跑。几何、网格、求解及导出是否可用，还依赖实际安装和许可。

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
