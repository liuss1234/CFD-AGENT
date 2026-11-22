# v0.1.9 历史案例管理验证

历史页卡片右下角提供“归档 / 删除”；“已归档”页提供“恢复 / 删除”。归档保留案例位置、所有文件和对话，删除在确认完整目录后清理整个案例文件夹。两种操作不需要调用 FreeCAD、Gmsh 或 qFlux。

## 自动测试

依赖 Rust/Cargo。Windows 目录联接测试用系统 `cmd.exe` 创建临时 junction，不修改 PowerShell 执行策略。测试目录为系统 TEMP 下随机 `qflux-case-history-*` 和 `qflux-ui-history-*`，清理前校验绝对路径与前缀；不会管理用户真实案例。

```powershell
cargo test --locked case_history::tests
cargo test --locked ui::history_tests
cargo test --locked
```

2026-11-22：后端 7 项通过，历史 UI 8 项通过，全量 **123 passed / 0 failed / 3 ignored**。Linux 兼容分支存在，但本轮未实跑。

| 覆盖 | 核验内容 |
|---|---|
| 归档与恢复 | 重复扫描仍隐藏，归档页可恢复；前后所有原文件逐字节一致 |
| 删除范围 | 只移除选中案例，相邻案例与工作目录保留；拒绝根目录、外部和嵌套路径 |
| 确认间目录变更 | 目录文件 ID 改变后拒绝操作，不清理同名替换目录 |
| 文件占用 | Windows 锁文件触发部分删除失败；保留列表入口，释放占用后可以重试 |
| 链接 | 拒绝 junction/符号链接作为案例入口；内部链接的外部目标原文件保留 |
| 索引损坏 | 停止归档和删除，原文件保持不变 |
| egui 指针交互 | 删除先弹确认，取消保留目录；点击按钮不误进详情，空列表可切归档页 |
| 列表排版 | 卡片紧凑、短标题左对齐，长名称不会挤掉按钮 |
| 当前上下文与消息 | 删除当前案例后退出上下文；队列保留但暂停，管理期间不能插入执行 |
| 命令顺序 | Resume 与删除串行，陈旧 Resume 不重建删除目录；启动跳过归档和删除残留案例 |

## 视觉复查

```powershell
$env:QFLUX_HISTORY_SNAPSHOT_DIR = Join-Path $env:TEMP 'Agent-history-previews'
cargo test --locked history_visual_snapshots -- --ignored
```

生成 `history-list.png`、`history-delete-confirm.png`、`history-archived.png`，来自实际 egui 绘制后软件光栅化。它验证文字、布局和绘图，不能代替原生 Windows 缩放、窗口管理和鼠标体验验收。

本轮 Windows Computer Use 的窗口枚举在重试、重置和最后重试后仍超时，原生窗口验收未完成。按本机 computer-use 技能恢复规则停止重试，没有使用旧坐标操作真实案例。

## 手动验收

在独立工作目录准备两个临时案例，用 Agent 对话建立 `00_agent` 记录后再操作，避免直接用生产案例测试永久删除。

1. 在“历史案例”点击某卡片右下角“归档”，目录与文件应保持不变；切到“已归档”查看并恢复。
2. 点击“删除”，核对确认框名称与完整路径；先点“取消”，文件应保留。
3. 确认删除一个临时案例，列表和目标目录均应消失，另一案例不受影响。
4. 运行任务期间按钮应不可用；删除当前案例后旧消息仍保留在暂停队列中，不自动继续。

索引 `.agent-history.json` 属于该工作目录，迁移目录时需一起保留。删除不是回收站操作，发生文件占用等错误时可能已删除部分内容；只在确定清理该案例时确认。
