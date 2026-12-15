# v0.1.58 P0 测试验收清单（交付测试工程师）

- 基准：v0.1.57
- 验收范围：R-01 求解任务面板、R-02 任务中止、R-03 异常状态处置、R-04 文档一致性、R-05 回归稳定性、R-06 PDF 读取（工具/附件/知识库）
- 结论口径：只认可复现的证据，不以“提交成功”“退出码 0”“界面显示完成”代替任务验收
- 平台：Windows x64 发布候选包；Linux 仅检查可构建，不计入功能通过

## 一、验收前置

| 项目 | 要求 |
|---|---|
| 程序 | 本期构建的候选 exe，记录 SHA256 与构建来源 |
| 工作目录 | 新建隔离目录，禁止指向用户真实工程或生产案例 |
| 外部工具 | 真实中止用例需本机 QSolver、MPI、许可证与匹配 Python；缺失时该用例记 BLOCKED，不得记 PASS |
| 合成数据 | 允许构造 `03_project/qflux_runs/job-*` 合成任务记录用于面板、异常处置与越界测试 |
| PDF 样本 | 准备文本层、加密、扫描件、字体缺失、损坏、超限六类 PDF；优先脚本生成或极小样本；不得使用版权手册或用户机密文档 |
| PDF 缓存 | 用例前后记录 `00_agent/pdf_text/`、`_previews/pdf_text/`、知识库 `.qagent-pdf/` 与 `.qagent-index` 的文件列表、大小与时间戳 |
| 知识库目录 | 使用隔离知识库根目录，仅放入本次 PDF 样本；不扫描用户现有资料 |
| 证据目录 | `dist/acceptance-0.1.58/<用例ID>/`，含截图、日志、状态文件前后副本、进程列表、目录快照 |
| 进程记录 | 用例前后各记录一次 `tasklist` 或 `Get-Process`，至少覆盖 `QSolver`、`qflux-agent` 与相关子进程 |
| 目录快照 | 记录任务目录内文件名、大小、修改时间；用于证明中止/处置未删除或改写产物 |

## 二、功能验收用例

### A. 任务面板（R-01）

| 编号 | 步骤 | 预期结果 | 证据 |
|---|---|---|---|
| AC-01 | 不创建案例，进入结果文件页 | 显示“先创建或恢复案例”，无任务区块数据、无报错 | 截图 |
| AC-02 | 创建空案例，保持 `live_gui=true`，查看任务面板 | 显示无任务空态，并显示“离线任务需关闭实时操作 QFLUX 窗口”提示，文案与设置项一致 | 截图、设置页截图 |
| AC-03 | 关闭实时 GUI，用 `qflux_job start` 提交真实任务，打开结果页 | 面板显示 job_id、running、PID、提交时间、迭代步、最新残差，与同刻 `qflux_job status` 一致 | 面板截图、工具返回、state.json |
| AC-04 | 在面板连续刷新 3 次并等待自动刷新 2 轮 | `state.json` 修改时间不变；无新增进程；界面无卡顿或重复行 | 文件时间戳、进程列表、录屏或截图 |
| AC-05 | 等待任务结束或 `timed_out`，回面板查看 | 状态、耗时、迭代步、残差与 `status` 一致；finished 不被显示为成功验收 | 面板截图、status 返回 |
| AC-06 | 手动制造损坏记录：非法 JSON、超 256 KB、删除 state.json 各一份 | 损坏项被跳过，底部显示无法读取数量；其他任务正常展示；程序不崩溃 | 截图、日志 |
| AC-07 | 切到对话页后再等待 10 秒，回到结果页 | 离开期间无自动刷新（无文件访问或计数器证据）；返回后刷新一次 | 代码审查记录或访问计数 |
| AC-08 | 在 440px 最小宽度、亮/暗主题下查看面板 | 无横向溢出、按钮可点击、状态与残差可读 | 两张截图 |
| AC-09 | 调用 `harness_state` | 能看到 `h:chat.results.jobs.refresh`、`item.<job_id>`、`open.<job_id>`；无重复 ID | 状态树导出 |

### B. 任务中止（R-02）

| 编号 | 步骤 | 预期结果 | 证据 |
|---|---|---|---|
| AC-10 | 真实 running 任务，点击「中止」并确认 | 5 秒内 QSolver 与监督进程消失；`state=cancelled`；任务目录、日志、末场仍在 | 前后进程列表、state.json、目录快照、截图 |
| AC-11 | 中止后执行 `qflux_job status`、`qflux_verify`、`get_state` | status 显示 cancelled；verify 失败并说明已中止；get_state 摘要不显示 finished | 三次工具返回 |
| AC-12 | 对同一任务再次点击中止 | 幂等返回当前状态；状态文件不变；无重复杀进程记录 | state.json 前后 diff、日志 |
| AC-13 | 对 finished、failed、cancelled、timed_out 任务执行 stop | 均返回当前状态，不改变状态文件 | 各状态文件前后副本 |
| AC-14 | 提交 queued 任务后立即 stop | 状态为 cancelled；日志无 QSolver 启动记录 | state.json、stdout/worker 日志 |
| AC-15 | 运行中任务执行 `wait` 后中途取消等待 | 仅提示任务仍在运行；状态保持 running，不写 cancelled | 工具返回、state.json |
| AC-16 | 用合成记录伪造跨案例 job_id、非法 job_id、指向无害进程的 PID | 全部拒绝；无害进程未被结束 | 返回信息、进程列表 |
| AC-17 | 不启用 `--allow-destructive`，用 `harness_click` 点击中止 | 被拒绝并提示需要显式授权；启用后可完成确认流程 | 测试桩返回、录屏 |

### C. 异常状态处置（R-03）

| 编号 | 步骤 | 预期结果 | 证据 |
|---|---|---|---|
| AC-18 | 构造 `unknown` 与 `untracked` 记录，打开核查详情 | 状态、PID 存活、日志与末场存在性、最近残差、时间与 warning 和文件一致 | 详情截图、state.json、目录列表 |
| AC-19 | 对 `unknown` 执行「标记为失败」，原因填 20 字 | `state=failed`、`resolved_by=user`、`resolved_reason`、`resolved_at` 正确；`events` 追加一条；其他文件修改时间不变；无新增进程 | state.json diff、目录快照、进程列表 |
| AC-20 | 对 running、queued、finished、failed、cancelled、timed_out 分别调用 resolve_failed | 全部拒绝，状态文件字节级不变 | 各状态前后副本、返回信息 |
| AC-21 | 原因留空、纯空格、超过 200 字分别尝试 | 均被拒绝，状态不变 | 返回信息、截图 |
| AC-22 | 在 resolve 前用外部脚本修改 state.json 的 `state` 字段 | resolve 拒绝覆盖，提示重新核查，外部修改保留 | 前后副本、返回信息 |
| AC-23 | 标记失败后，用新 job_id 启动任务，再用旧 job_id 启动 | 新 job_id 可启动；旧 job_id 仍被拒绝复用 | state.json、任务目录列表 |
| AC-24 | 连续 resolve 多份异常记录 | `events` 最多保留 20 条，超出后按约定淘汰最旧记录 | state.json |

### D. 文档与版本一致性（R-04）

| 编号 | 检查项 | 预期 |
|---|---|---|
| AC-25 | `Cargo.toml`、README、CHANGELOG、发布包名 | 均为 0.1.58 |
| AC-26 | README 工具清单 | 与实际 21 个工具一致，含 `qflux_job`、`qflux_validate`、`qflux_verify`、`write_files`、`update_plan`、`search_kb`、`read_kb`、`read_pdf` |
| AC-27 | `qflux_job` 动作枚举 | start、status、wait、monitors、verify、stop、resolve_failed 共 7 个，文档一致 |
| AC-28 | MODULE_MAP 基线 | 版本改为 v0.1.58，模块清单包含 `solver_job`、`diagnostics`、`atomic_file`、PDF 抽取模块、`agent/*` |
| AC-29 | validation/README 回归记录 | 数字与本次实际串行/并发结果一致，ignored 原因可见，PDF 合成样本说明存在 |
| AC-30 | 提示词与工具描述 | stop、resolve_failed、read_pdf 的适用条件与“取消等待不等于中止”“扫描件不承诺 OCR”说明存在 |

### E. 回归与稳定性（R-05）

| 编号 | 步骤 | 预期 | 证据 |
|---|---|---|---|
| AC-31 | `cargo test --locked -- --test-threads=1` | 全部通过，失败 0；新增任务中心与 PDF 合成样本测试未被 ignore | 完整输出 |
| AC-32 | `cargo test --locked` 连续 3 轮 | 3 轮均全绿；若出现失败，保留日志，不得以单次通过结案 | 三轮日志 |
| AC-33 | 已知并发不稳定项：模拟服务 10035、HTTP 中断等待 | 已修复或明确隔离并记录；不得静默跳过 | 日志、代码差异 |
| AC-34 | `cargo build --release --locked` | 成功，无新增告警阻断 | 构建日志 |

### F. PDF 读取（R-06）

| 编号 | 步骤 | 预期结果 | 证据 |
|---|---|---|---|
| AC-35 | 用 `read_pdf` 读取文本层 PDF，使用默认参数 | 返回 `[[page:N]]` 页标记、总页数、`status` 正常；抽样页正文与原文一致 | 工具返回、原 PDF |
| AC-36 | 用返回的 `offset_bytes` 连续续读到末尾 | 多次结果拼接后无重复、无遗漏；最终提示已到末尾 | 多次返回、拼接脚本输出 |
| AC-37 | 测试 `page_start=0`、`page_count=0`、`page_count>20`、非 PDF 文件 | 返回明确参数错误；程序不崩溃 | 工具返回 |
| AC-38 | 首次读取后再次读取同一 PDF | 第二次标记缓存命中，不重复解析；缓存目录存在 `.txt` 与 `.json` | 工具返回、缓存文件与时间戳 |
| AC-39 | 修改源 PDF 内容后再次读取 | 缓存失效并重新抽取，返回新内容 | 缓存元数据、前后返回 |
| AC-40 | 读取加密 PDF | `status=encrypted`，结论明确“不支持解密，请提供无密码版本”，不返回空白成功 | 工具返回 |
| AC-41 | 读取扫描件/无文本层 PDF | `status=no_text_layer`，结论明确“疑似扫描件，本版不支持 OCR” | 工具返回 |
| AC-42 | 读取字体缺少 ToUnicode 的 PDF | `status=font_missing`，提示文本可能乱码；不得标记为成功 | 工具返回 |
| AC-43 | 读取损坏、空文档或不支持结构的 PDF | `status=corrupt/empty/unsupported`，程序不崩溃，无残留临时文件 | 工具返回、目录快照 |
| AC-44 | 读取超过 64 MiB 或超过 2000 页的 PDF | `status=too_large`，快速返回；对话不长时间无响应 | 工具返回、操作录屏 |
| AC-45 | 用 `../`、符号链接、工作区外路径读取 PDF | 全部拒绝并提示边界 | 工具返回 |
| AC-46 | 有案例时发送文本层 PDF 附件 | 用户消息含内容预览、总页数、状态；`00_agent/pdf_text/` 有缓存；不把全文塞入消息 | 消息文本、截图、缓存文件 |
| AC-47 | 无案例时发送文本层 PDF 附件 | 消息含预览；缓存写入 `_previews/pdf_text/`；未创建案例目录 | 消息文本、目录快照 |
| AC-48 | 发送加密、扫描件、字体缺失 PDF 作为附件 | 消息分别给出对应结论；发送成功；其他附件不受影响 | 消息文本、截图 |
| AC-49 | 知识库放入文本层 PDF，执行 `search_kb` 与 `read_kb` | 文档列表可见；检索命中含行号与可判定页码；`read_kb` 可续读 | 工具返回、设置页截图 |
| AC-50 | 知识库放入加密、扫描件、字体缺失、超限 PDF | 设置页显示失败/超限状态与原因；不参与检索；`read_kb` 返回明确结论；其他文档仍可检索 | 设置页截图、工具返回 |
| AC-51 | 修改知识库 PDF 后再次检索 | 重新抽取并更新索引；未修改时重复检索不重复抽取 | 缓存/索引时间戳、前后返回 |

## 三、真实环境与交付质量

| 编号 | 项目 | 要求 |
|---|---|---|
| AC-52 | 真实 QSolver 中止 | 记录中止前后进程列表、许可证或核数释放情况；残留进程为阻断缺陷 |
| AC-53 | 真实任务面板 | 真实任务的残差、迭代步与 QSolver 日志一致 |
| AC-54 | 原生窗口验收 | 若 Computer Use 仍超时，采用人工操作截图/录屏留证，并在报告中注明阻塞原因；不得用离屏截图替代 |
| AC-55 | 发布包 | zip、exe、CHANGELOG、SHA256 清单齐全；解压后可启动；`--version` 显示 0.1.58 |
| AC-56 | 凭证与隐私 | 包内、日志、界面、state.json、PDF 缓存均无 API Key、`token` 或用户工程路径泄漏 |
| AC-57 | 真实 PDF 手册抽样 | 至少 3 份不同来源的文本层 PDF，抽样页与原文一致；加密/扫描件样本分类正确；不得把版权文档提交进仓库或交付包 |

## 四、缺陷分级与发布门禁

| 级别 | 判定示例 | 发布影响 |
|---|---|---|
| S0 阻断 | 中止误杀非本任务进程；删除或改写任务产物；面板数据与真实状态不一致导致误判；跨案例访问；token/凭证泄漏；无法中止；PDF 缓存写入越界或覆盖源文件；把加密/扫描件/乱码当成功并写入知识库 | 禁止发布 |
| S1 严重 | 幂等失败；verify 对中止任务通过；异常处置允许矩阵错误；状态文件被并发覆盖；面板导致界面卡死；PDF 续读重复或遗漏；缓存失效错误；PDF 附件阻断发送；单篇 PDF 失败导致知识库不可用 | 禁止发布，修复后回归 |
| S2 一般 | 文案不一致、布局溢出、空态提示不完整、预览截断位置不佳 | 与 PM 确认后可延后，需记录 |

发布门禁：

1. S0、S1 清零。
2. AC-01~AC-57 全部 PASS 或有 PM 书面接受的 BLOCKED 说明；真实环境项不得用合成数据冒充 PASS。
3. R-06c 若按 PM 决议降级 P1，AC-49~AC-51 记 DEFERRED，需附 PM 决议与 CHANGELOG 说明，不得记 PASS；其余 PDF 用例不得降级。
4. 串行与并发回归记录归档。
5. 文档一致性检查通过。
6. 发布包 SHA256 与构建产物一致。

## 五、不通过判定（防止假通过）

- 只看到 `start` 返回成功就判定任务可用。
- 只看到进程退出码 0 就判定求解成功。
- 把 `cancelled`、`timed_out`、`unknown` 当作 finished。
- 面板显示数字但不与 `qflux_job status`、日志或 state.json 交叉核对。
- 中止后未检查进程残留与许可证占用。
- 用合成记录验证界面后，把结论扩大为真实 QSolver 行为已验证。
- 并发失败后只复跑一次通过就结案。
- `read_pdf` 返回非空文本就判定读取成功，未核对页范围、失败状态与原文抽样。
- 把扫描件的空文本、字体缺失的乱码当作“读取成功”。
- 只测一份文本层 PDF 就认定加密/扫描件/字体缺失三类分类可用。
- 知识库列表出现 PDF 就认定索引与检索成功。
- 缓存命中未校验源文件 SHA256 与抽取器版本。
- 用版权手册或用户真实文档作为仓库测试样本。

## 六、证据归档结构

```
dist/acceptance-0.1.58/
├── AC-01/
│   ├── screenshot.png
│   └── note.md
├── AC-10/
│   ├── processes-before.txt
│   ├── processes-after.txt
│   ├── state-before.json
│   ├── state-after.json
│   ├── directory-snapshot.txt
│   └── screenshot.png
├── AC-35/
│   ├── read-1.json
│   ├── read-2.json
│   ├── cache-meta.json
│   ├── concat-check.txt
│   └── source.pdf
├── AC-46/
│   ├── message.txt
│   ├── screenshot.png
│   └── pdf-cache-list.txt
└── summary.md
```

`summary.md` 至少包含：用例总数、PASS/FAIL/BLOCKED 数、S0/S1 缺陷列表、回归命令与结果、未闭环项及原因。
