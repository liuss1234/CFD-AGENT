# QFLUX Agent — CFD 全流程 AI 智能体（桌面悬浮窗）

用自然语言驱动 QFLUX 完成「几何 → 网格 → 前处理 → 分区 → 求解 → 后处理」全流程。
编译型实现（Rust + egui/eframe），无运行时依赖，Windows 下为单文件 GUI exe。

## 1. 已交付产物

| 文件 | 说明 |
|---|---|
| `dist/qflux-agent.exe` | Windows x64 单文件程序（PE32+ GUI，无需控制台窗口，约 7.6 MB） |
| `src/` | 全部源码（含中文注释，可调参数集中在 `config.rs` 文件头部与 `ui.rs` 视觉常量区） |

## 2. 快速开始（Windows）

1. 双击 `dist/qflux-agent.exe`，窗口为无边框悬浮窗，默认置顶。
2. 点标题栏右侧「设置」，填写：
   - **AI 引擎**：`DeepSeek / OpenAI 兼容` → Base URL `https://api.deepseek.com/v1`、API Key、模型 `deepseek-chat`；
     或选 `Ollama 本地` → 地址 `http://127.0.0.1:11434`、模型 `qwen2.5:7b`（需先 `ollama serve` 并 `ollama pull qwen2.5:7b`，模型须支持 tools）。
   - **几何工具**：名称、可执行文件、参数模板（默认 FreeCAD：`freecadcmd`）。
   - **网格软件**：名称、可执行文件、参数模板（默认 Gmsh）。
   - **QFLUX**：安装根目录（`uiToCore`/`partition`/`qcore`/`recombine` 会自动在根目录、`bin/` 与 `Core/` 下查找），
     MPI 启动器、并行核数、环境脚本（加载许可证的 `.bat`）。
   - **工作目录**：案例都创建在该目录下。
3. 点「测试连接」确认模型可用 → 「保存」。
4. 回到聊天页，直接说需求，例如：
   - `新建案例 airfoil-01，用 FreeCAD 建 NACA0012 翼型并导出 STEP`
   - `用 Gmsh 对这个几何划四面体网格，翼面加密到 2mm`
   - `QFLUX 路径是 D:\QFLUX，用 128 核求解这个案例`

### 界面与快捷键

| 操作 | 方式 |
|---|---|
| 发送消息 | `Ctrl+Enter`（`Enter` 为换行）；或点「发送」 |
| 停止执行 | 运行中点「停止」，会终止外部进程；模型调用随即中断 |
| 移动窗口 | 拖拽标题栏空白处 |
| 折叠 / 展开 | 标题栏「收起」按钮，或双击标题栏 |
| 置顶切换 | 标题栏「置顶·开/关」，即时保存 |
| 最小化 / 关闭 | 标题栏 `—` / `×` |
| 查看工具日志 | 工具卡片右侧「日志」展开/收起 |

## 3. 配置

- 配置文件：Windows `%APPDATA%\QFluxAgent\config.json`；Linux `~/.config/qflux-agent/config.json`（受 `XDG_CONFIG_HOME` 影响）。
- 默认后端为 OpenAI 兼容（DeepSeek）；可在设置页切换为本地 Ollama，两种配置各自独立保存。
- 文件缺失或损坏时自动回退默认配置，并在聊天区给出提示。
- 界面设置与「用自然语言改配置」写同一份配置；`configure` 工具支持改几何/网格/QFLUX/核数/LLM 等字段（只传需要改的）。

## 4. 外部工具适配（可插拔）

几何与网格工具通过「可执行文件 + 参数模板」接入，替换工具只需改模板，不需要改代码。
运行前会做占位符替换（含空格的路径会自动加引号）：

| 占位符 | 含义 |
|---|---|
| `{exe}` | 该工具的可执行文件路径 |
| `{script}` | 几何脚本路径（默认在案例目录自动查找 `.py/.FCMacro/.bas/.swp/.scr`） |
| `{input}` | 网格输入文件（自动查找 `.geo/.step/.stp/.brep/.iges/.igs/.msh`） |
| `{output}` | 网格输出（默认 `<案例目录>/mesh.msh`） |
| `{case_dir}` | 当前案例目录 |

默认模板：

```
几何："{exe}" "{script}"
网格："{exe}" -3 -o "{output}" "{input}"
```

其他工具示例（在设置页或对话里改即可）：

| 工具 | 模板 |
|---|---|
| SolidWorks（宏） | `"{exe}" /m "{script}"` |
| Gmsh（指定尺寸） | `"{exe}" -3 -clmax 2 -o "{output}" "{input}"` |
| ICEM CFD（批处理） | `"{exe}" -batch "{script}"` |

> 几何脚本由智能体按需求生成（FreeCAD 默认使用 Python 脚本，经 `freecadcmd` 执行）；若使用 SolidWorks 等需要宏/脚本的工具，请在对话中说明脚本格式。

## 5. QFLUX 流程

| 阶段 | 实际命令 |
|---|---|
| 前处理 | `uiToCore <case>.qfx <03_project>/core/case <03_project>/core/data`（自动在案例目录查找唯一 `.qfx`） |
| 分区 | `partition -n <cores> -t <data_time> -d <03_project>/core/data <03_project>/core/case/<CASE>.memory` |
| 求解（并行） | `<mpi> -n <cores> <qcore> -p --partall 2 -d <03_project>/core/data [额外选项] <03_project>/core/case/<CASE>.memory` |
| 合并（并行） | `recombine -n <cores> -t <data_time> -d <03_project>/core/data <03_project>/core/case/<CASE>.memory` |

- MPI 留空或核数设为 1 时走串行链路：跳过 `partition.exe`（本机程序要求 `n >= 2`），直接运行 `qcore -d <data> [额外选项] <CASE>.memory`；`qcore` 会直接写结果，Agent 跳过 `recombine.exe`，但仍执行残差验收和结果归档。并行模式下才执行上表中的 partition 和 recombine 命令。
- 不同 QFLUX 版本或工程的 memory 文件名可能是 `SaveData.memory`，也可能按 QFX 内部案例名命名；运行时优先选择 `SaveData.memory`，否则要求 `core/case` 中恰好只有一个 `.memory` 文件。
- `qcore` 退出码为 0 只表示进程正常结束。智能体还会读取 `core/data/*-Residual.dat`，跳过 `iter`、`walltime`、`lefttime` 列，检查所有区域末行残差是否有限且不超过默认阈值 `1e-4`；缺残差、NaN/Inf 或未达阈值时标记失败，不归档本次结果到 `04_results/`。阈值与分区/合并数据时刻可通过 `configure` 的 `qflux_residual_tolerance`、`qflux_data_time` 设置。
- 环境脚本存在时，Windows 用 `cmd /C call "<env.bat>" && 命令`，Linux 用 `bash -lc 'source "<env.sh>" && 命令'`，以正确加载许可证与运行时库。
- 每次执行都会写入 `<案例目录>/logs/agent-YYYYmmdd-HHMMSS.log`，界面卡片可展开查看实时输出，也可让智能体「看最后 60 行」。
- 求解可能长时间运行；`writeControl = atEnd` 的案例中途停止不会产出流场文件（QFLUX 自身行为，非本工具限制）。

## 6. 智能体能力（12 个工具）

`configure`、`get_state`、`create_case`、`write_file`、`read_file`、`list_files`、
`run_geometry`、`run_mesh`、`qflux_run`、`run_command`、`stop_process`、`get_output`。

模型以 Function Calling 方式调用工具，单轮最多 12 次工具往返；上下文保留最近 40 条消息。

## 7. 安全限制

- 文件读写只允许在工作目录与当前案例目录内（路径做词法归一化，拒绝 `..` 逃逸）。
- `run_command` 拦截明显危险的命令（如格式化磁盘、递归删除根目录等黑名单）。
- API Key 仅保存在本地配置文件，界面摘要中脱敏显示。

## 8. 从源码构建

### 依赖清单

| 平台 | 依赖 |
|---|---|
| 通用 | Rust 1.80+（本项目在 1.92 验证）、`cargo` |
| 运行时（本地模型） | Ollama 0.4+，并已 `ollama pull` 一个支持 tools 的模型（默认 `qwen2.5:7b`） |
| Linux 构建 | `build-essential pkg-config libx11-dev libxkbcommon-dev libgl1-mesa-dev libwayland-dev` |
| Windows 交叉编译 | `gcc-mingw-w64-x86-64`，并 `rustup target add x86_64-pc-windows-gnu` |

Rust 依赖：`eframe/egui 0.31`（glow 渲染）、`reqwest 0.12`（blocking + rustls，无需 OpenSSL）、`serde/serde_json`、`anyhow`、`chrono`、`rfd`（文件选择）、`encoding_rs`（GBK 容错）。

### 构建命令

```bash
# Linux 本机构建
cargo build --release
./target/release/qflux-agent

# Windows 交叉编译（Linux 上产出单文件 exe）
export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc
export CC_x86_64_pc_windows_gnu=x86_64-w64-mingw32-gcc
export AR_x86_64_pc_windows_gnu=x86_64-w64-mingw32-ar
cargo build --release --target x86_64-pc-windows-gnu
cp target/x86_64-pc-windows-gnu/release/qflux-agent.exe dist/
```

```powershell
# Windows 原生构建
cargo build --release
# 产物：target\release\qflux-agent.exe
```

### 测试

```bash
cargo test
```

覆盖：配置读写与兼容回退、参数模板解析（含 Windows 反斜杠路径）、QFLUX 命令组装、路径越界拦截、
文件读写工具、日志截断，以及内置 mock OpenAI 服务的端到端测试（流式解析 + 工具调用 + 文件落盘）。

## 9. 目录结构

```
src/
├── main.rs        入口：窗口属性（无边框/透明/置顶/不可缩放）、图标
├── config.rs      配置结构、默认值、持久化、脱敏摘要
├── llm/           模型接入
│   ├── mod.rs     统一消息/工具定义与分发、连接测试
│   ├── openai.rs  OpenAI 兼容接口（DeepSeek）SSE 流式 + tool_calls 合并
│   └── ollama.rs  Ollama /api/chat 流式
├── process.rs     子进程执行：流式输出、编码容错、可取消
├── adapters.rs    几何/网格模板适配器、QFLUX 命令组装、环境脚本包装
├── workflow.rs    流程状态机、步骤记录、输出尾部缓存
├── tools.rs       12 个工具的实现与 Schema、路径安全
├── prompt.rs      系统提示词（QFLUX 知识 + 工具规范 + 环境摘要）
├── agent.rs       智能体线程：多轮工具调用循环、历史裁剪、取消处理
└── ui.rs          悬浮窗 UI：聊天、工具卡片、阶段进度、设置页、字体
```

## 10. 已知限制

- 首版以 FreeCAD + Gmsh 为默认链路，其他几何/网格工具需按第 4 节配置模板与脚本格式，未做逐个实测。
- 本地 7B 模型的工具调用与长流程规划能力弱于云端大模型；复杂任务建议 `qwen2.5:14b` 及以上，或临时切到 DeepSeek。
- 未内置超算作业提交（SLURM）；需要时可在对话中让智能体用 `run_command` 调 `ssh`/`sbatch` 扩展。
- QFLUX 许可证与真实求解精度需在目标机器上验证；本仓库的自动化测试使用 mock 模型服务，未覆盖真实求解。
- 窗口为固定尺寸（440×690，折叠后 300×58），暂不支持自由缩放。
