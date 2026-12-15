# v0.1.58 P0 实现任务单（交付代码编辑）

- 基准：v0.1.57
- 关联需求：R-01 / R-02 / R-03
- 通用约束：不新增外部依赖；不改四阶段工作流语义；不引入异步运行时；UI 线程不做长阻塞操作；所有新路径做案例内校验；任何输出不得包含 `token` 或凭据；文档随代码同步更新。

## 通用交付要求

1. 每个任务单独提交，提交说明包含任务编号（T-01/T-02/T-03）。
2. 自测至少运行相关模块测试与一次全量 `cargo test --locked`。
3. 不修改用户真实工程；测试使用临时目录与合成任务记录。
4. 新增 UI 控件必须注册语义 ID，否则测试桩不可见。
5. 涉及工具动作变更时，同步 `tools/mod.rs` 描述、`prompt.rs` 工具说明与 README。

---

## T-01 求解任务面板

关联需求：R-01

### 目标

在结果文件页提供当前案例的只读任务视图，让用户不必通过对话即可看到求解任务的状态与进度；同时给出实时/离线模式引导。

### 建议改动点

| 文件 | 内容 |
|---|---|
| `src/solver_job.rs` | 新增 UI 可用的只读列表/快照接口；复用现有 `directory`、`read`、`monitors`；输出前移除 `token` |
| `src/ui.rs` | `App` 增加任务列表、最近刷新时间、刷新失败提示等状态字段 |
| `src/ui/chat.rs` | `results_ui` 顶部新增「求解任务」区块与刷新逻辑 |
| `src/ui/jobs.rs`（可新建） | 若逻辑较多，独立任务面板与后台操作，避免 `chat.rs` 继续膨胀 |
| `README.md` | 结果文件页说明补充任务面板 |

### 行为规格

1. 位置：结果文件页顶部，标题「求解任务」，位于结果文件列表之前。
2. 数据来源：当前案例 `03_project/qflux_runs/latest_job.json` 与 `job-*/state.json`；最多展示 20 条，按提交时间倒序；最新任务默认展开，其余折叠。
3. 展示字段：job_id、状态、PID、提交时间、耗时（终态用 `duration`，运行中用当前时间减 `started`）、当前迭代、最新残差（区域名与值）、`residual_converged`。
4. 状态中文映射集中定义：queued=排队中、running=求解中、finished=已完成、failed=失败、timed_out=超时、cancelled=已中止、unknown=状态不明、untracked=未跟踪。工具返回仍用英文状态值，不改协议。
5. 刷新：
   - 手动「刷新」按钮；
   - 结果页可见且存在非终态任务时自动刷新，间隔不短于 2 秒；
   - 切换到其他页面或切换案例后停止自动刷新；
   - 刷新只读，不写 `state.json`、不启动进程、不调用 QSolver。
6. 打开目录：提供「打开任务目录」，路径必须经 `real_path` 校验在工作目录内；复用现有打开文件夹方式。
7. 模式引导：`live_gui=true` 时显示提示「当前为实时 GUI 模式，不能提交离线任务；如需后台求解，请在设置关闭「实时操作 QFLUX 窗口」」。提示文案必须与设置项名称完全一致。
8. 空态：
   - 无案例：提示先创建或恢复案例；
   - 有案例无任务：提示本案例暂无离线求解任务，并显示模式提示（若为实时模式）；
   - 存在损坏记录：底部显示「N 个任务记录无法读取」，不影响其他任务展示。
9. 不提供「提交任务」按钮；本期任务仍由对话或 `qflux_job` 工具发起。
10. 语义 ID：`h:chat.results.jobs.refresh`、`h:chat.results.jobs.item.<job_id>`、`h:chat.results.jobs.open.<job_id>`；同帧唯一。
11. 容错：`state.json` 缺失、超大、非法 JSON、PID 不存在、目录被删时显示异常状态，不 panic、不阻塞页面。
12. 性能：单次刷新只读取 `state.json` 与残差文件尾部；不得全量读取三维场或 DAT 文件；目录扫描上限 20 条。

### 禁止与边界

- 不得在面板中直接启动或重投任务。
- 不得修改任务目录内任何文件。
- 不得把 `token` 或完整 `state.json` 原样渲染到界面。
- 不得新增第 5 个顶级导航页。

### 验收标准

1. 面板显示的状态、PID、迭代步、最新残差与同一时刻 `qflux_job status` 返回一致。
2. 点击刷新与自动刷新前后，`state.json` 的修改时间不变，系统进程数不变。
3. `live_gui=true` 与 `false` 两种模式提示正确，文案与设置项一致。
4. 无案例、无任务、损坏记录三类空态均可复现且提示明确。
5. `harness_state` 能看到新增语义 ID；440px 最小宽度下无横向溢出，亮/暗主题截图通过。
6. 单元测试覆盖：列表排序、状态映射、损坏记录跳过、输出不含 `token`。
7. UI 测试覆盖：空态、有任务、实时模式提示。
8. 离开结果页后不再触发自动刷新（代码审查或计数器测试证明）。

### 交付物

- 代码与测试。
- 结果页说明更新。
- 自测记录：测试命令与结果。

---

## T-02 任务中止

关联需求：R-02

### 目标

让用户能够安全中止排队中或运行中的本地求解任务，并保证产物与记录不被破坏。

### 建议改动点

| 文件 | 内容 |
|---|---|
| `src/solver_job.rs` | 终态集合增加 `cancelled`；新增 `stop` 实现与安全校验；工具入口复用 |
| `src/tools/mod.rs` | `qflux_job` 参数 `action` 枚举增加 `stop`；更新描述 |
| `src/agent/tools_ui.rs` | 工具卡片摘要支持 stop |
| `src/prompt.rs` | 说明 stop 的使用条件与“取消等待不等于中止” |
| `src/ui/chat.rs` / `src/ui/jobs.rs` | 中止按钮、二次确认、进行中状态 |
| `src/process.rs` | 复用或补充进程树结束能力 |
| `README.md` / `CHANGELOG-0.1.58.md` | 行为说明 |

### 行为规格

1. `qflux_job action=stop`，`job_id` 省略时作用于最近任务。
2. 仅 `queued`、`running` 可中止；其他状态返回当前状态且不报错（幂等）。
3. 中止前必须重新读取 `state.json`，校验 `job_id`、`directory`、`worker_pid`、`pid` 与记录一致；只允许结束记录中的 PID，不接受外部传入 PID。
4. 结束顺序：先结束监督进程树（含 QSolver 子进程），再核对 `state.pid` 是否仍存活并补杀；确认均结束后写终态。
5. 写入 `state=cancelled`，并记录 `cancelled_at`、`cancel_reason="用户中止"`；保留 `pid`、`exit`、`duration`、`field`、`field_sha`（若已产生）。
6. 不删除任务目录、日志、末场与工程副本；不自动重投；同一 `job_id` 仍不可复用。
7. 不改工作流阶段、不写失败步骤、不触发阶段回退。
8. 与 `wait` 取消区分：取消等待只返回“任务仍在运行”，不得写 `cancelled`。
9. 若记录为非终态但监督进程与 QSolver 均已不存在，`stop` 可将状态收敛为 `cancelled`，并在 `warning` 注明“进程已不存在，按用户中止处理”。
10. UI：queued/running 任务行显示「中止」按钮；点击弹出二次确认，展示 job_id、任务目录，并明确“不删除结果、不会自动重算”；确认后按钮禁用并显示「正在中止」；完成后提示结果。
11. 破坏性守卫：控件 ID 含 `stop`，测试桩未加 `--allow-destructive` 时必须拒绝点击。
12. 并发：同一任务并发两个 stop 请求时，文件锁与原子写保证只生效一次，不重复杀进程。

### 禁止与边界

- 不得结束非本任务记录的进程。
- 不得借中止删除任何文件。
- 不得把中止当作求解完成或成功。
- 不得在中止后自动提交新任务。
- 不得让 `verify` 通过已中止任务。

### 验收标准

1. 真实 Windows 环境：运行中任务执行 stop 后，QSolver 与监督进程在 5 秒内消失（前后进程列表对比），`state=cancelled`，任务目录、日志、末场仍在。
2. `qflux_job status` 正常显示 cancelled；`qflux_verify` 失败并说明任务已中止；`get_state` 摘要不显示 finished。
3. 重复 stop 幂等；对 finished/failed/cancelled/timed_out 任务 stop 不改变状态文件。
4. queued 任务 stop 后，日志中没有 QSolver 启动记录。
5. 取消 `wait` 不产生 cancelled 状态。
6. 跨案例、非法 `job_id`、伪造 PID 均被拒绝；合成记录指向无害进程的反例测试中不得误杀。
7. 测试桩未授权时点击「中止」被拒；授权后可完成确认流程。
8. 单元测试覆盖终态扩展、幂等、记录校验、进程不存在分支；至少一条集成测试使用合成任务目录。

### 交付物

- 代码与测试。
- 工具描述与提示词更新。
- 真实环境验证记录（进程前后对比、状态文件、目录快照）。

---

## T-03 异常状态处置

关联需求：R-03

### 目标

为 `unknown` / `untracked` 提供可核查、可收口的处置路径，避免用户手工编辑 `state.json` 或盲目重投。

### 建议改动点

| 文件 | 内容 |
|---|---|
| `src/solver_job.rs` | 新增只读 `inspect` 详情与 `resolve_failed`；`events` 记录 |
| `src/tools/mod.rs` | `qflux_job` 增加 `resolve_failed` 动作与 `reason` 参数 |
| `src/ui/chat.rs` / `src/ui/jobs.rs` | 异常警示、核查详情、标记失败确认 |
| `src/prompt.rs` | 明确模型不得在用户未要求时自动 resolve |
| `README.md` / `CHANGELOG-0.1.58.md` | 行为说明 |

### 行为规格

1. 面板对 `unknown/untracked` 显示醒目警示与「核查」入口，不得只显示状态词。
2. 核查详情为只读，包含：状态字段（去 token）、PID 是否存活、任务目录内 `stdout.log`/`stderr.log`/`worker.log`/末场文件是否存在及大小、最近残差、提交与结束时间、`warning`/`error`。
3. 「标记为失败（保留产物）」仅对 `unknown` 与 `untracked` 可用；点击需二次确认，原因必填，长度 1–200 字。
4. 写入内容：`state=failed`、`resolved_by=user`、`resolved_reason`、`resolved_at`；在 `events` 数组追加一条记录（保留最近 20 条）。
5. 写前重新读取并校验 `job_id`、`directory`、当前状态仍为异常态；不一致时拒绝写入并提示刷新，不覆盖他人修改。
6. 使用原子替换写入，保留现有 `.bak` 行为。
7. 不删除、不移动、不重命名任何文件；不启动或结束进程；不改工作流阶段。
8. 工具侧：`qflux_job action=resolve_failed job_id=... reason=...`；缺 `reason`、空白或超长直接报错。
9. 允许矩阵：仅 unknown/untracked 可 resolve；running、queued、finished、failed、cancelled、timed_out 一律拒绝，状态不变。
10. 标记失败后 `latest_job.json` 保留；用户可用新 `job_id` 启动新任务；旧 `job_id` 目录仍不可复用。
11. UI 语义 ID：`h:chat.results.jobs.inspect.<job_id>`、`h:chat.results.jobs.resolve.<job_id>`、确认弹窗 `h:chat.results.jobs.resolve_confirm.confirm` / `.cancel`。
12. 破坏性守卫：确认按钮 ID 含 `stop` 或 `resolve` 均须受 `--allow-destructive` 保护（实现时至少保证停止类语义受保护）。

### 禁止与边界

- 不得在 running/queued 上直接标记失败，必须先中止或等待结束。
- 不得把标记失败当作求解成功或失败原因的真实诊断结论。
- 不得自动重投、自动清理目录、自动修改工程文件。
- 不得因标记失败而删除残差、日志或末场。

### 验收标准

1. 合成的 unknown/untracked 记录可打开核查详情，字段与 `state.json`、日志、目录内容一致。
2. resolve 后 `state.json` 字段与 `events` 正确，其他文件修改时间不变，系统无新增进程。
3. 对非异常态调用 resolve 被拒绝，`state.json` 字节级不变。
4. 缺少原因、纯空白、超过 200 字均被拒绝。
5. 并发外部修改时，resolve 拒绝覆盖并提示重新核查。
6. 标记失败后可用新 `job_id` 启动任务；同 `job_id` 仍被拒绝。
7. 单元测试覆盖允许/拒绝矩阵、事件上限 20 条、原子写与冲突分支。
8. UI 测试覆盖警示展示、详情打开、原因必填与确认流程。

### 交付物

- 代码与测试。
- 工具描述与提示词更新。
- 状态处置说明（写入 `CHANGELOG-0.1.58.md` 或 README）。

---

## 三任务共同验收基线

1. 全量 `cargo test --locked` 串行通过，新增测试不被 `#[ignore]` 默认跳过。
2. 不新增编译告警；不引入新依赖。
3. 所有新输出路径均通过案例内校验；跨案例、`..`、符号链接、联接目录均拒绝。
4. 界面文案与设置项、工具返回值、文档三方一致。
5. 任何日志、工具结果、界面文本不出现 `token`、API Key 或完整凭据。
