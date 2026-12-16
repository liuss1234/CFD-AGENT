# 验证脚本与覆盖范围

这些脚本用于区分 Agent 调度/解析缺陷、参数传递错误和外部 CFD 工具限制。Agent 不原生实现 CAD、网格或 CFD 算法。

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
