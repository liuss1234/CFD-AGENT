# v0.1.59 P0（A0–A5）r5 终审报告

- 审核对象：`v0159-patches-r5/0001~0017` 按序应用后的终点树（分支 `review/r5`，HEAD `ac97c6f`）
- 复现路径：`5eacff1` → `v0158-patches-r6`（14）→ `v0159-patches-r4 0001~0015`（上一轮已验证）→ `v0159-patches-r5 0016~0017`（本轮实测无冲突）
- 等价性：r5 目录的 `0001~0015` 与 r4 **逐字节一致**（仅补丁头序号不同），故在 r4 终点续打 `0016~0017` 与完整 17 补丁链等价
- 增量范围：`git diff 503001b HEAD` = 12 个文件，+157 / −49
- 结论：**S0 = 0，S1 = 0，可发布**。两条 S1 均已实质关闭，关键 S2 全部落地；未发现回归。剩余 8 条 S2 属"可延后"（开发已声明登记 v0.1.60），其中 1 条建议在发布说明中显式标注（后台诊断证据来源）。

---

## 1 逐条核验

### 1.1 S1-1：失败桩跨平台且不再依赖错误文案 —— **已关闭**

`src/tools/solver/tests.rs:507-519` 改为按平台生成可执行失败桩：

```rust
let failing = if cfg!(windows) {
    // failing_partition.cmd: @echo License checkout failed: … 1>&2 / @exit /b 3
} else {
    // failing_partition.sh: #!/bin/sh … >&2 / exit 3，并 set_permissions(0o755)
};
```

- **Unix**：`#!/bin/sh` + 0o755，直接 spawn 成功，打印固定许可失败并 `exit 3`；`run_and_report` 的错误链含退出码与日志尾部 → `looks_runtime()` 命中 → 走通"真实求解失败 → 诊断 → 额度"链路，而不是 r4 的 `Permission denied`。
- **Windows**：`.cmd` 由 Rust 的 `Command` 经 `cmd.exe` 执行（BatBadBut 之后的标准行为），`exit /b 3` 提供可控退出码，同样产出固定日志。
- 断言只看产品文案（`"诊断"`、`"重跑"`）与 `state.stage == "partition"`（`:525-533`），**不再依赖任何 OS 错误文案或语言环境**。
- 与 r4 的差别可确认：`qflux_run_dispatch_records_stage_and_blocks_retry` 仍然经过 `execute("qflux_run", …)` 真实 dispatch → `prepare` → 工具体 → `from_failure()`，r4 评审要求的"真实 dispatch 集成测试"现在成立。

### 1.2 S1-2：`qflux_job` 后台失败写诊断并计入 solve 额度 —— **已关闭**

- `Request` 新增 `root`（`src/solver_job.rs:24`），`start()` 一并序列化到 worker 的 stdin（`:821-828`）；worker 进程继承同一环境，`Config::path()` 解析出同一 `rerun-requests/` 控制目录。
- worker 收口（`:885-887`）：

```rust
if result.is_err() && matches!(s["state"].as_str(), Some("failed" | "timed_out")) {
    record_failure(&req.root, &req.dir, &s);
}
```

- `record_failure()`（`:892-905`）拼 `state.error` + `worker.log` 末尾 8000 字符，经 `looks_runtime()` 过滤后调用 `diagnosis::from_failure(root, "solve", …)` → 写入统一诊断并占用 **solve** 额度；下一次 `qflux_job start` 的 `solve_gate` 读到同一签名即阻断。
- **取消不记**：`stop()` 先 `terminate` 监督进程（`:347-349`）并等待退出，再由 `finish_stop()` 写 `cancelled`（`:411-421`）；worker 已被杀死，无法再走 `:873-887` 的失败分支，因此取消不会写诊断、不占额度。`timed_out` 与 `failed` 才计数，与文档一致。
- 新增单测 `background_failure_records_diagnosis_and_quota`（`:1701-1711`）验证"落盘诊断 + `rerun_gate("solve")` 阻断 + `clear` 清理"。
- 文档一致：`README.md:250` 补"额度按「任务 ID + 阶段 + 错误签名」计数，人工申请只授权一次、不重置计数"；实现上 `signature()` 含 stage + job_id + tail + 残差，`authorize()` 只置 `authorized`、不动 `reruns`，`consume()` 才 +1，口径相符。

### 1.3 关键 S2

| 项 | 状态 | 证据 |
|---|---|---|
| `self_test` 计数 | **已修** | CHANGELOG 改 14；本轮实跑 `self_test.py` **14/14** |
| MODULE_MAP 补 `samples.rs` | **已修** | 新增 `precheck/samples.rs 232`；`precheck.rs 1,330`、`precheck/tests.rs 231`、`solver_job.rs 1,651`、`workflow_config.rs 563`、总量 `44,270` **逐项实测一致**；文件末尾换行已恢复 |
| PowerShell `-ec` 解码 | **已修** | `src/tools/commands.rs:377` 增加 `-ec`；新增 `powershell_encoded_command_variants_are_decoded`（`src/tools/commands/tests.rs:216-227`）覆盖 `-EncodedCommand/-enc/-ec/-e` |
| `R2_INTERFACE_MISSING` 运行态 | **已修** | 新增网格侧检查（`src/precheck.rs:548-568`）：dim-3 同时有 `fluid_stationary`/`fluid_rotating` 且无任何 `interface_*` 组即 Blocker，带 `already` 去重；新增 `runtime_two_zone_mesh_requires_interface_groups`（`src/precheck/tests.rs:209-223`） |
| 额度计数口径 | **已修（文档）** | README/CHANGELOG 与 `signature()`+`authorize()`+`consume()` 行为一致 |

### 1.4 回归检查

- **预检样本**：`base_mesh()` 已含 dim-3 两区 + dim-2 `interface_rotor_stator_*`（`src/precheck/samples.rs:29-32`），新运行态规则不会误伤既有 20 缺陷/10 正常样本；`normal_samples` 的 open-duct 为 3 区且无 `fluid_stationary`，同样不触发。
- **Bench**：重新生成的 `bench-v0.1.59.json` 仅时间戳/耗时/复现哈希变化，`precheck_recall 20/20`、`precheck_false_positive 0/10`、`gate 12/12`、`diagnosis_top3 20/20`、24 个 case 结构不变 → 无指标回退。
- **Python 侧**：`self_test.py` 14/14、两个技能 20 个脚本 `py_compile` 全通过。
- **静态测试总量**：`#[test]` **408**（r4 405，+3 与本轮新增用例数一致），`#[ignore]` 3；文档 391（388+3），差值 17 与历次一致，属条件编译/平台用例。
- **Rust 未实跑**：本沙箱无 `cargo/rustc`，`cargo test` 与 `--bench` 均为静态核对（上面 S1-1 的跨平台结论基于 Rust/Win32 语义与既有 fixture 写法；`workflow_config/tests.rs` 早就用同一套"编译夹具"思路，可信度高）。

---

## 2 S2：剩余项（均不影响发布）

| # | 位置 | 问题 | 建议 |
|---|---|---|---|
| S2-1 | `src/solver_job.rs:892-905` | 后台诊断只拼 `state.error` + `worker.log`（worker 自身 stderr）；求解输出在 `stdout.log`/`stderr.log`/`timeline.txt`（`:930-938`），常见失败会落到"未知"类别，证据价值低 | 改为读 `stderr.log` 尾部 + `timeline.txt` 末段；并在发布说明标注"后台诊断证据精度待 v0.1.60 提升" |
| S2-2 | `src/solver_job.rs:1696-1711` | 只有 `record_failure` 的单元测试，没有"启动真实 worker → 失败 → 额度"的集成测试；"取消不记"没有测试（仅结构保证） | 补一条 `stop` 后 `rerun_state` 仍为空的用例 |
| S2-3 | `src/solver_job.rs:24,821` | `Request.root` 为必填新字段：升级瞬间在途任务/旧 worker 协议会反序列化失败（`worker()` 直接返回错误） | 加 `#[serde(default)]` + 空值回退到 `dir` 的父级推导 |
| S2-4 | `src/tools/commands.rs:377` | 仍只覆盖 `-e/-enc/-ec/-encodedcommand`；`-en/-enco/-enco…` 等合法缩写、`cmd /c powershell -enc …` 包裹、UTF-16 脚本文本仍漏检 | 按 `-e` 前缀统一匹配；对脚本正文做 UTF-16 探测 |
| S2-5 | `src/precheck.rs:548-568` | 运行态规则只认 `interface_` 前缀与固定区名；旧名网格（`if_rotor_*`）会被直接阻断，与"旧名只读兼容"存在张力 | 阻断文案中提示"旧名需重新标注"，或对 legacy 名先给 Warning |
| S2-6 | 多处（r2/r3 遗留） | mesh-only 仍判通过、豁免未绑定证据、`ambiguous_prefix` 未消费、`minSICN` 关键词大小写、`host:port` 脱敏、置信度非概率标注、repro 绝对路径入哈希 | 开发已声明"其余 S2 登记 v0.1.60"；建议在 README/CHANGELOG 列出已知缺口清单 |
| S2-7 | `CHANGELOG-0.1.59.md:102` | "其余 S2 登记 v0.1.60"没有对应条目/版本位置，难以追踪 | 在 v0.1.60 计划或 issue 列表落一条 |
| S2-8 | `src/diagnosis.rs:750-758` | 手动诊断仍写 `00_agent/diagnosis/<id>.json`，模型可覆盖正文/`latest.json`（不影响额度） | 手动诊断产物只读或加来源标记 |

---

## 3 分级与发布结论

| 级别 | 数量 | 说明 |
|---|---:|---|
| S0 | **0** | — |
| S1 | **0** | S1-1、S1-2 均已在真实路径关闭 |
| S2 | 8 | 其中 S2-1/S2-2 建议在发布说明中主动披露，其余为已接受延期 |

**最终结论：可发布。**

理由：

1. 前四轮累计的 2×S0、6×S1 全部关闭，且每一条都有"真实路径 + 可重复验证"的测试或对账支撑：额度/申请已出案例目录且案例内文件不再被读取；手动诊断不再改额度；跨区壁面与双区交界面在适配器、预检（setup 与运行态两侧）共同失败关闭；`run_command` 的脚本/编码旁路按 `cwd` 与 `-EncodedCommand` 解码收敛；`qflux_job` 后台失败进入同一诊断与 solve 额度。
2. r5 的改动面很小（+157/−49，集中在测试夹具、worker 收口与一条预检规则），没有触碰 A0 命名表、报告、复现卡、Bench 指标口径；Bench 重跑结果与上一版一致，未见回归。
3. 剩余 8 条 S2 均为准确性/可追溯性层面的改进，不影响本条版本的验收承诺；唯一建议是主动披露"后台诊断证据来源仍是 worker 日志、精度待提升"，避免使用者对 job 诊断质量产生过高预期。

发布前可选的最小动作（不影响结论）：把 S2-1 的日志来源改为 `stderr.log`/`timeline.txt`，并补一条"取消不记额度"的测试。
