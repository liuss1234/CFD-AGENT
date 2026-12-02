# Agent + FreeCAD MCP 离线发布包（Windows x64）

包含 Agent 0.1.15、FreeCAD MCP 0.1.32、MCP Bridge 0.1.30、Python 3.12.10、Node 24.11.1 及 Python 依赖。
同时包含 `freecad-gmsh-qflux` 技能 1.1.0（正文、参考资料、脚本及自带风扇示例）。安装后自动启用，已有同名技能先备份。
这些运行环境仅用于 MCP；不会替换系统 Python、Node 或 FreeCAD 内置 Python。
Agent 同时包含透明 Q/AI 文件图标、工具记录合并折叠，以及空助手消息不再显示头像的修复。

## 首次使用

1. 将 ZIP 完整解压，关闭 Agent 和 FreeCAD，再双击 `Install-FreeCAD-MCP.cmd`。不需要管理员权限或联网。
2. 安装脚本核对文件哈希，把组件复制到当前用户 `%LOCALAPPDATA%\QFluxAgent\components`，两个插件放入 `%APPDATA%\FreeCAD\Mod`。
3. 启动 FreeCAD，切换到 **MCP Addon** 工作台，点击 **Start RPC Server**。连接限定 `127.0.0.1:9875`。
4. 启动本目录 `Agent.exe`，在“设置 → MCP”确认 `freecad` 已启用。模型接口和 Key 由使用者自己配置。
5. 可要求 Agent：“使用 FreeCAD MCP 列出当前文档”，确认连接后再建模。工具可用性取决于 FreeCAD 插件是否正在运行。

默认仅启用 Python MCP，Bridge 已安装但未启用，避免给模型重复暴露相近的工具。
若 Python MCP 插件配置了认证，双击 `Configure-RPC-Token.cmd`，输入该插件对应的本机 Token。

## 切换 Bridge

在 FreeCAD 的“编辑 → 首选项 → MCP Bridge”中生成本机 Token，双击 `Configure-Bridge.cmd` 隐藏输入同一 Token。
脚本启用 `freecad-bridge` 并停用 `freecad`，然后重启 Agent。在 FreeCAD 中打开 MCP Bridge，默认地址 `127.0.0.1:39280`。
Bridge 默认 Ask 权限模式可能需要在 FreeCAD 中确认操作。Token 用 Windows 当前用户 DPAPI 加密保存，不写入 Agent 配置或命令行。
切回 Python MCP：关闭两个软件，重新运行 `Install-FreeCAD-MCP.cmd`。

## 保留与外部依赖

- 原配置可容忍 UTF-8 BOM；仅合并两个 FreeCAD MCP 条目，保留模型设置、未知字段、案例路径和其他 MCP；保存前保留最近 3 份备份，写临时文件后原子替换。无效配置会中止安装。
- 原插件移到 `%APPDATA%\QFluxAgent\plugin-backups` 后安装新版；不会删除原插件备份。
- 配置位置：`%APPDATA%\QFluxAgent\config.json`；本机 MCP 凭证：`%LOCALAPPDATA%\QFluxAgent\mcp-credentials`。
- 安装路径与用户账户绑定。给其他人使用时发送本 ZIP，由对方运行安装脚本；不要转发安装后的用户配置目录。
- 必须另行安装 FreeCAD GUI（插件需要图形界面）。Gmsh、qFlux 和许可证均不在包内，仍需分别安装配置。
- MCP 提供建模工具连接，Agent 负责调度；只有服务端握手成功不能证明实际几何建模或 CFD 全链路已通过。

## 校验与许可

`Verify-Package.cmd` 只核对发布文件 SHA256，不修改配置。`manifest.json` 记录组件版本、来源、原始归档哈希和每个发布文件的 SHA256。
两个 MCP 上游均以 MIT 许可提供，源代码和 LICENSE 随组件保留。Python、Node 和 Python 依赖的许可也随运行环境保留。
Python 来自 https://www.python.org/ftp/python/3.12.10/ ，Node 来自 https://nodejs.org/dist/v24.11.1/ 。
本包不包含发布者的模型 Key、Bridge Token、DSH 配置、个人仿真案例或运行日志；技能自带教学示例予以保留。

## 0.1.14 新电脑初始化与宿主检查

单个 Agent.exe 已内嵌技能的 18 个文件。全新账户首次启动会自动部署并启用 freecad-gmsh-qflux；已有技能文件和用户关闭状态不会被覆盖。只有 FreeCAD MCP 运行环境与插件安装仍需要运行本包安装脚本。
QFLUX 控制操作执行前检查真实宿主列表：无宿主时按配置尝试启动并回读注册状态；未就绪则拦截当前操作。仅有一个宿主且会话未选择时自动选定；有多个宿主时要求明确选择目标，避免操作错误工程。查阅 API 文档不启动宿主。界面新增自动启动宿主开关。
configure 支持 enabled_skills 数组并拒绝未安装技能；get_state 显示真实配置文件、技能目录和已安装清单。结果回读解释器仍需实际验证，不会仅因存在 pyQFlux.exe 而自动认定配置正确。

## 0.1.15 QFLUX 实时操作

- 默认勾选“实时操作 QFLUX 窗口”。GUI 导入、设置和后处理使用 qflux_execute 或对应 MCP 控制工具，并在会话中固定 GUI host_id。
- 多个 GUI 需要明确选择；已绑定窗口消失时暂停。首次绑定按宿主 PID 请求显示目标窗口，Windows 是否允许前台切换会如实写入过程记录。
- GUI 未就绪时，本轮后续操作暂停，不回退独立 pyQFlux。run_command 及专用外部命令的路由检查拦截直接 QFLUX 程序、常见 Python API 代码、脚本和本地 import 包装；该检查用于约束正常执行路径，不是任意代码安全沙箱。
- qflux_execute 接受 code/script 二选一，脚本须位于允许目录；不能直接套用含 qxapp.initialize/退出命令的独立进程脚本。较长操作应拆成短调用；界面可能在每次调用返回后刷新，不保证逐条代码动画。
- qflux_validate 仅运行固定的独立回读脚本，读取 QFX/CGNS/MSH 和 expected 清单，输出独立验收报告，不改当前 GUI、不保存输入工程；需要用户配置与本机 qfxPyApi 匹配的 qflux_check_exe，不靠文件名猜测。
- qflux_run 仍是明确标注的后台命令行计算。独立末场验收继续通过原求解验收入口执行。
- 确需运行任意离线 QFLUX 脚本时，由用户在设置中关闭实时模式；关闭后外部进程结果仍不代表当前 GUI 已更新。

本次验收覆盖路由与暂停逻辑、脚本检查和独立目录初始化；未对新电脑做真实 QFLUX GUI 导入及逐步刷新验收。
