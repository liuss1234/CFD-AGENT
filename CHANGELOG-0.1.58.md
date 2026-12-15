# QFlux Agent 0.1.58 · Windows x64 Release

解压后运行 `QFluxAgent-0.1.58-win64.exe`。QFlux、MPI、许可证与模型需在本机另行配置；此包不含用户工程或任何密钥。

本版主题：离线求解任务可用化 + PDF 文本读取 + 版本一致性清理。工具数 20 → 21（新增 `read_pdf`），`qflux_job` 动作数 7。

## 求解任务面板（结果文件页）

- 结果文件页顶部新增「求解任务」区块，位于结果文件列表之前，不新增顶级导航页。
- 数据来自当前案例 `03_project/qflux_runs/job-*/state.json`，只读；最多 20 条，按提交时间倒序，最新任务默认展开。
- 展示 job_id、状态、PID、提交时间、耗时（终态取 `duration`，运行中为当前时间减 `started`）、当前迭代、最新残差与 `residual_converged`。
- 状态中文映射集中定义：queued=排队中、running=求解中、finished=已完成、failed=失败、timed_out=超时、cancelled=已中止、unknown=状态不明、untracked=未跟踪。工具与 `get_state` 仍返回英文协议值。
- 手动「刷新」+ 自动刷新：仅当结果页可见且存在排队/求解中任务时每 2 秒一次；切页或切换案例后停止。
- 面板不提供「提交任务」按钮，任务仍由对话或 `qflux_job` 发起。刷新只读 `state.json` 与残差文件尾部，不写文件、不启动进程、不加载三维场。
- `live_gui=true` 时提示「当前为实时 GUI 模式，不能提交离线任务；如需后台求解，请在设置关闭「实时操作 QFLUX 窗口」」。
- 「打开任务目录」经 `real_path` 校验仍在当前案例内。

## 任务中止（`qflux_job action=stop`）

- 新增终态 `cancelled`。仅 `queued`、`running` 可中止；其他状态幂等返回当前状态且不改写文件。
- 省略 `job_id` 时作用于最近任务。中止前重新读取并校验 `job_id`、`directory`、`worker_pid`、`pid`，只结束任务记录中的 PID（Windows `taskkill /T`，其他平台进程组补杀），确认结束才写终态。
- 写入 `cancelled_at`、`cancel_reason="用户中止"`，保留 `pid`、`exit`、`duration`、`field`、`field_sha`；任务目录、日志、末场与工程副本均保留，不自动重投，同一 `job_id` 仍不可复用。
- 不改变工作流阶段、不写失败步骤。取消 `wait` 只表示停止等待，不产生 `cancelled`。
- 记录为非终态但进程已不存在时收敛为 `cancelled`，并在 `warning` 注明「进程已不存在，按用户中止处理」。
- UI：排队中/求解中任务显示「中止」，二次确认展示 job_id 与任务目录并说明「不删除结果、不会自动重算」；确认后按钮禁用，完成后提示结果。该控件受测试桩 `--allow-destructive` 守卫。
- 中止后 `qflux_verify` 失败并说明任务已中止；`get_state` 摘要显示 cancelled。

## 异常状态处置（`unknown` / `untracked`）

- 面板对异常任务显示醒目警示与「核查」入口。核查为只读详情：状态字段（去 token）、监督/求解 PID 是否存活、`stdout.log`/`stderr.log`/`worker.log`/`timeline.txt`/末场是否存在及大小、最近残差、提交与结束时间、`warning`/`error`。
- 「标记为失败（保留产物）」仅对 `unknown`/`untracked` 可用，原因必填（1–200 字）。写入 `state=failed`、`resolved_by=user`、`resolved_reason`、`resolved_at`，并在 `events` 追加记录（保留最近 20 条）。
- 写前重新读取并比对 `job_id`、`directory`、当前状态；外部修改后拒绝覆盖并提示重新核查。原子替换写入（同目录临时文件 + 替换，不保留 `.bak`）。
- 不删除、不移动任何文件，不启动或结束进程，不改工作流阶段。`latest_job.json` 保留；新 `job_id` 可继续启动任务。
- 工具侧同名能力：`qflux_job action=resolve_failed job_id=... reason=...`。模型不得在用户未明确要求时自动调用，也不得把标记失败当作求解成功或真实故障诊断。

## PDF 文本读取

三条链路共用同一抽取器（`src/pdf.rs`，抽取器版本 `pdf-text-1`），只处理文本层 PDF：不做 OCR、密码解密、版面/表格还原与图片抽取；PDF 内嵌脚本、动作与外链一律不执行。

- `read_pdf`（第 21 个工具，直通工具，不推进阶段）：`path` 必填；`page_start` 从 1 起；`page_count` 默认 5、最多 20；`offset_bytes` 优先于 `page_start` 续读；`max_bytes` 默认与最大 7168。返回文件与页范围、总页数、抽取状态、缓存是否命中、带 `[[page:N]]` 页标记的正文、告警与下一次续读游标；游标始终是抽取文本的**全文绝对偏移**，按页范围读取后可直接用它续读后续页。单次输出不超过 8 KiB，只在完整字符/行边界截断。
- 缓存：有案例写 `00_agent/pdf_text/<sha256>.txt` 与同名 `.json`；无案例写工作目录 `_previews/pdf_text/`；知识库写根目录 `.qagent-pdf/`。按源 SHA256 与抽取器版本失效，全部原子写入。
- 上限：单文件 64 MiB、2000 页、单篇抽取文本 32 MiB；超限直接返回结论，不做全量解析。
- 失败分级与结论：
  - `encrypted`：存在 `/Encrypt` 或解析要求密码 → 本版不支持解密，请提供无密码版本。
  - `no_text_layer`：无文本且页面含图像对象 → 疑似扫描件，需先 OCR 生成文本层。
  - `font_missing`：字体缺少 ToUnicode、替换符/控制字符比例超阈值，或有文字绘制指令却抽不出字符 → 文本可能乱码，请提供可复制文本的 PDF。
  - `corrupt`、`empty`、`too_large`、`unsupported` 分别给出可执行结论。任何失败都不返回空字符串冒充成功。
- 附件：PDF 先按既有流程导入案例，再从导入副本抽取；无案例时从原文件只读抽取并写 `_previews/pdf_text/`。消息中显示「内容预览（截断）」、总页数、抽取状态，范围取前 3 页与 2000 字节的先到者，并提示用 `read_pdf` 读取完整内容。失败只给结论，不阻断发送，其余附件不受影响；同一文件重复发送命中缓存。
- 知识库：`SUPPORTED_EXTS` 增加 `pdf`；PDF 文件上限 64 MiB，参与索引的抽取文本上限 2 MiB。标题优先取 PDF 元数据标题，其次取抽取文本首个非空行，最后回退文件名。`search_kb` 命中 PDF 时标注行号与可判定的页码；`read_kb` 返回带页码的行号视图。加密/扫描件/字体缺失/损坏/超限的 PDF 在设置页显示状态与原因，但不参与检索；单篇失败不影响其他文档。

## 依赖与文档

- 新增依赖 `lopdf 0.48`（MIT，`default-features = false`），已锁定在 `Cargo.lock`；`lopdf 0.48` 要求 Rust 1.88+，本项目在 1.92 验证。
- README、MODULE_MAP、validation/README 与代码中的版本号、工具数（21）、`qflux_job` 动作数（7）、测试数同步更新。
- 修复既有回归缺陷：`default_check_args_template` 跨平台解析 Windows 路径、环境脚本把 `runtime.sh` 误判为启动器、440px 下待发送队列「×」横向溢出。
- 稳定性：Mock 服务改为显式 `accept` 循环并对 Windows WSAEWOULDBLOCK(10035)/中断重试；HTTP 中断测试的读超时与回执等待放宽并允许重试；任务提交/中止锁改为短暂等待重试，避免并发 stop 抢占失败。

## 自测记录：三类失败 PDF 的消息样本

附件消息（`compose_message`）对失败 PDF 只追加结论行，不阻断发送，也不打印解析堆栈：

```
附件：locked.pdf（12.3 KB）
  PDF 抽取失败（encrypted）：文件已加密，本版不支持解密；请提供无密码版本后再读取。
附件：scan.pdf（8.1 KB）
  PDF 抽取失败（no_text_layer）：疑似扫描件或无文本层，本版不支持 OCR；请先 OCR 生成文本层 PDF 后再读取。
附件：garbled.pdf（7.6 KB）
  PDF 抽取失败（font_missing）：字体缺少 ToUnicode 映射，抽取文本可能乱码；本版不还原字形，请提供带文本层的可复制 PDF。
```

对应的 `read_pdf` 输出以 `抽取状态`、`结论` 与 `正文：（没有返回可读正文，本次不当作读取成功）` 收尾；知识库列表对同一批文件显示「已加密，未索引」「疑似扫描件，未索引」「字体缺少映射，未索引」及原因。

## 审核修复（r2）

- 中止：结束监督进程后确认其确实退出才写 `cancelled`（未退出直接报错、不改记录）；结束前核对进程映像名，PID 被其他程序复用时**拒绝中止并提示用 `resolve_failed` 处置**，不写终态也不结束该进程；写回基于结束进程后的最新记录（重新读取并按最新 `pid` 补杀求解进程），保留监督进程写入的 `exit`/`duration`/`field`/`progress`，并用整份记录的等值比对拒绝覆盖外部修改。
- `qflux_verify`：最近一次离线任务为 `cancelled` 时直接失败并说明原因，不再回填 `solve_done`。
- `read_pdf`：页范围读取的续读游标改为全文绝对偏移（此前是切片内偏移），修正页范围标注的 off-by-one。
- 知识库：缓存有效期改用源文件 SHA256（不再用大小/修改时间）；抽取文本超过 2 MiB 时列表显示「可检索（已截断至前 2 MiB）」；列表/检索路径不再做 PDF 状态计算，只有设置页读取状态。
- 界面：知识库扫描与 PDF 预热、结果页任务列表读取全部移到后台线程；任务列表单次最多检查 200 个任务目录、只展示 20 条；中止/标记失败弹窗在后台执行期间保持显示「正在中止…」并禁用按钮。
- 测试：新增 PID 复用反例、字段保留、页范围绝对游标、SHA256 缓存失效、截断状态、弹窗进行中分支、`cancelled` 拒绝核验等用例。

## 复核修复（r3）

- N-1：`stop` 结束监督进程后重新读取记录，按最新 `pid` 补杀求解进程再落终态；不再要求当前状态与初始快照一致，queued→running 过渡窗口也能收敛，不留下孤儿 QSolver；监督进程在结束过程中自己写了终态时保留其结论。
- N-2：`qflux_verify` 只在「中止后没有更新的末场」时拒绝；中止后改用 GUI 重算（末场晚于 `cancelled_at`）可正常核验并回填 `solve_done`。
- N-3：启动路径改用轻量列表（不哈希 PDF）；设置页 PDF 状态改用一次性 `.qagent-pdf/` 索引，去掉逐篇扫描目录的 O(N²)。
- N-4：后台知识库扫描与任务列表读取未就绪时每 120 ms 请求重绘，结果不再等下一次输入才出现。
- N-5：PID 映像名不匹配一律拒绝中止（错误提示引导用 `inspect`/`resolve_failed`），不再以启发式写 `cancelled` 而把仍在运行的进程留在后台。
- N-6：32 MiB 截断后按「文本实际覆盖到的页」判定页范围，越界时提示截断范围；页范围标注取 `covered_pages`。
- N-7：Linux 映像名改读 `/proc/<pid>/exe`（避免 `comm` 15 字符截断）；`control_tests` 两处等待循环加 90/120 秒总期限；`.bak` 文档描述与 `atomic_file` 实现对齐。
- 测试：新增过渡窗口收敛、监督进程终态保留、GUI 重算放行核验、`covered_pages` 用例；总数为 345。

## 复核修复（r4）

- X-1（S1）：`derive()` 改为复用 `identify()`——映像名与任务记录不符时按「进程不存在」处理，记录降级为 `unknown`/`untracked`，结果页出现「核查 / 标记为失败」。此前收紧 N-5 后，PID 被复用的记录会同时被 `stop`、`resolve_failed`、`start` 拒绝，只能手改 `state.json`。错误文案改为指向真实存在的收口动作「标记为失败（保留产物）」（`qflux_job action=resolve_failed`），不再提不存在的 `qflux_job inspect`。新增回归用例：`state=running` 且 `pid` 指向存活的非本程序进程时，`stop` 拒绝、派生为 `unknown`、`resolve_failed` 收口为 `failed`，无关进程未被结束。
- X-3：`kb::list_docs`、`pdf::kb_cached`、`pdf::kb_status` 已无调用方，直接删除以收缩 API；`cargo check --locked --all-targets` 未新增 `dead_code` 告警（Linux 仅剩 2 条既有 `cfg(windows)` 告警，见回归结果）。
- X-4：告警快照更新——**Windows 为 0 条；Linux 仍有 2 条既有告警**（`agent/host.rs` 的 `parse_qflux_processes` 在 Linux 未被调用、`process.rs` 的 `windows_raw_args` 在 Linux 无读取方，均由 `cfg(windows)` 分支使用），两条均为既有项，与 v0.1.58 改动无关。此前「Windows 与 Linux 均 0 告警」的写法按实测修正。
- X-6（未修，留给产品）：设置页 PDF 状态读取在一次刷新里对每篇 PDF 计算两遍 SHA256（`kb_status_with` 一次、预热 `extract` 一次）。修法需要把摘要从 `extract()` 透传到列表构建（或给 `Extract` 增加 `sha256` 字段并在预热后按摘要重建 DocMeta），属于跨模块改动，本版未做；当前只在打开设置页时发生，且已在后台线程执行。
- 测试：新增 PID 复用→降级→收口用例；总数 346。

## 复核修复（r5）

- Y-1（S2）：`derive()` 区分「已退出/映像名不符」与「读不到映像名」。只有 `Reused`（PID 被复用）降级为 `unknown`/`untracked`；`Unknown` 保持原状态并标注「无法确认监控进程身份（读不到映像名）」。此前读不到映像名被等价为已退出，会把健康任务降级，用户标记失败后仍被存活的 worker 回写 `running/completed`，同时 `start` 已放行，可能出现两个 QSolver。新增 `presence` 判定表与 `derive_with` 注入测试。
- 文档矛盾修正：回归结果中的「`--release` 剩余 2 条既有告警」与 X-4 的「0 告警」冲突，按实测统一为「Windows 0 条 / Linux 2 条既有」。

### v0.1.59 待办

- Y-2：同程序多实例的 PID 复用仍可能误判（映像名相同、无法区分实例）。
- Y-3：`derive()` 逐条调用 `tasklist`，写文件路径叠加延迟；需要批量查询或进程快照缓存。
- Y-4：Windows 上 `spawn` 后未确认子进程存活即记录 PID。
- X-4：`had_worker`/`had_solver` 告警快照失真——这两个值取自结束进程前，若监督进程在中止过程中拉起求解进程，`warning` 文案（「进程已不存在」/「PID 被复用」）可能与实际不符，需要改为基于结束后的最新记录判定。

## 回归结果

- 串行 `cargo test --locked -- --test-threads=1`：**348 passed / 0 failed / 3 ignored**。
- 并发 `cargo test --locked`：**348 passed / 0 failed / 3 ignored**。
- 3 个 ignored 均为既有显式用例（真实工具驱动、Markdown 离屏预览、历史页离屏预览），新增测试未使用 `#[ignore]`。
- 编译告警按平台：**Windows 0 条**；**Linux 仍有 2 条既有告警**（`parse_qflux_processes` never used、`windows_raw_args` never read，均为 `cfg(windows)` 使用），与本版改动无关。
