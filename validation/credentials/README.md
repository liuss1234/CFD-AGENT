# v0.1.10 Windows Key 与分发验证

Windows 的 API Key 改由当前账户的系统凭据管理器保存，并按接口地址分条目。`config.json` 不再序列化 Key，旧明文 Key 不自动导入；首次使用或升级旧明文配置后，需要在本机明确填写自己的 Key。

本机 v0.1.8/v0.1.9 两份已发布 EXE 未检测到内置的本机 Key 或高置信度 Key 字符串。用户报告另一台电脑只收到 EXE 后看到了真实 Key，但未取得收到方的原始文件，因此不能认定已定位原始泄露来源。新版本针对已确认的明文配置保存/自动加载问题修复，并验证新交付的行为。

## 验证范围

| 验证 | 证据性质 |
|---|---|
| 凭据读写与清空 | 真实 Windows Credential API；只使用随机 `QFluxAgent/test/...` 目标和合成测试值 |
| 当前账户持久化策略 | 代码实际使用 `CRED_PERSIST_LOCAL_MACHINE`，读取时检查该标志 |
| 账户间配置复制 | 使用独立模拟凭据仓库，验证同一 JSON 不包含或携带原 Key；未登录第二个真实 Windows 账户 |
| 发布版首次启动 | 复制刚构建的 EXE 到新目录，使用空 APPDATA，运行与 GUI 相同的配置加载入口 |
| 旧明文配置 | 在隔离 APPDATA 放置合成 Key，实际 EXE 不加载该 Key，且移除明文项 |
| 分发内容 | 检查本机实际凭证 ASCII/UTF-16 值和 Key 字符串特征；ZIP 排除配置文件、检查 Agent.exe 一致性 |
| 失败处理 | 凭据读写失败、配置文件占用、写入失败回滚，均不降级明文 |
| UI | 实际 egui 绘图与指针事件验证空白提示、掩码、清空草稿及取消语义 |

新增 13 项测试：配置与失败处理 10 项、真实系统凭据 1 项、UI 1 项、configure 接口切换 1 项。2026-11-24 全量 **136 passed / 0 failed / 3 ignored**；使用隔离 APPDATA，核对真实用户配置前后散列一致。

依据微软文档，[CREDENTIALW 的持久化策略](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw)将 `LOCAL_MACHINE` 限于同一用户在同一电脑上的后续登录；读取凭据使用[当前令牌的登录凭据集](https://learn.microsoft.com/en-us/windows/win32/api/wincred/nf-wincred-credreadw)。这不是防止当前账户内其他受信任应用读取凭据的承诺，也无法撤销已共享的 Key。

## 复现

需要 Rust/Cargo、Python 3、正常的交互式 Windows 用户登录会话和系统凭据服务，不需要管理员权限。

```powershell
cargo test --locked credential
cargo test --locked api_key_settings
cargo test --locked configure_new_endpoint
cargo test --locked
cargo build --release --locked
python validation/credentials/verify_release.py --binary target/release/qflux-agent.exe --evidence C:/Temp/agent-key-check
```

打包后加 `--zip dist/Agent-v0.1.10-win64-20261124.zip`。脚本只输出是否命中和散列，不输出 Key；`--private-config` 可指定要比对的配置，默认读取本机 `%APPDATA%/QFluxAgent/config.json`，只用于本地秘密值比对，不上传。

`Agent.exe --check-config` 仅输出配置路径、是否配置 Key、后端和脱敏提示，不启动 GUI、模型、MCP 或 CFD 工具。它走正常配置读取路径，因此会执行旧明文清理；验收脚本只在新建的隔离 APPDATA 中运行，不修改真实配置。证据目录保留合成配置供复查，不删除用户目录。

Windows 窗口控制服务本轮枚举仍超时，未做原生窗口截图验收；上述 egui 和实际 EXE 的 CLI 启动验证独立记录。Linux 安全存储未在本轮实现或测试，保持既有行为。
