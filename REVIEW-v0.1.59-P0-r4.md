# v0.1.59 P0（A0–A5）r4 终审报告

- 审核对象：`v0159-patches-r4/0001~0015` 按序应用后的终点树（分支 `review/r4`，HEAD `503001b`）
- 复现路径：`5eacff1`（v0.1.57）→ `v0158-patches-r6/0001~0014`（14 个）→ `v0159-patches-r3/0001~0013`（13 个，上一轮已验证）→ `v0159-patches-r4/0014~0015`（2 个，本轮实测无冲突）
- 等价性确认：r4 目录的 `0001~0013` 与 r3 目录**逐字节一致**（唯一差异是补丁头 `PATCH n/13` → `n/15`），因此在 r3 终点树上续打 `0014~0015` 与完整 15 补丁链等价
- 增量范围：`git diff 394ab80 HEAD` = 25 个文件，+569 / −117
- 规格：`v0159-spec/v0.1.59-scope-and-tasks.md`
- 审核方式：补丁逐条读码 + 调用链静态核对 + Python 实跑 + DoD③ 复刻；**未修改任何业务代码**
- 结论：**S0 清零，可发布（附两项条件）**。A2 的重跑额度与人工申请已真正移出模型可写范围，案例内文件不再被读取，手动诊断不再写额度；A0 的默认示例改为单区静态并与 MRF 模板隔离，生成器拒绝会"自打脸"的双区同名 Wall；A1 新增双区交界面阻断；`known_codes()` 已补齐。遗留 2×S1（均为"声明/验证"层面，不是安全回退）与 15×S2。

---

## 1 结论摘要

### 1.1 逐条核验（对本轮七个关注点）

| 关注点 | 结论 | 关键证据 |
|---|---|---|
| S0-2 额度与申请只在应用配置目录 | **通过** | `state_path()` → `control_dir()/<case_key>.state.json`，`request_path()` → `control_dir()/<case_key>.json`（`src/diagnosis.rs:479-501`） |
| 案例内文件是否完全不读 | **通过** | 全仓 grep：没有任何读取案例内 `rerun.json`/`rerun-request.json` 的代码；仅剩 `paths.rs:75` 的防御性拒写与测试构造（`src/diagnosis/tests.rs:226-233`） |
| 手动 `qflux_diagnose` 是否不写额度 | **通过** | `tool()` 只写诊断正文 JSON，不再调用 `record()`，返回文案带"未改变重跑额度"（`src/diagnosis.rs:750-758`） |
| 换 `stage`/`log` 是否无法清零 | **通过** | 额度只在 `from_failure()`→`record()` 写入，`from_failure` 仅由 `qflux_run`/`qflux_validate` 的真实失败调用（`src/tools/mod.rs:484-496`）；手动诊断参数不再进入额度链路 |
| 签名是否含任务 ID | **通过（有副作用，见 S2-5）** | `signature()` 追加 `state.job_id`/`state.id`（`src/diagnosis.rs:433-448`） |
| 集成测试是否走 `tools::execute` 真实 dispatch | **形式上通过，实质有缺陷** | 新增 `qflux_run_dispatch_records_stage_and_blocks_retry` 确实调用 `execute("qflux_run", …)`（`src/tools/solver/tests.rs:499-533`），但被执行的"求解器"是一个**不可执行的 .py**，见 S1-1 |
| S1-1 相对路径与 `-EncodedCommand` 旁路 | **通过（留 S2）** | `looks_like_solver_in(..., cwd)` 按命令 `cwd` 解析相对脚本（`src/tools/commands.rs:347-360`）；`powershell_encoded()` 解码 base64+UTF-16LE（`:314-328`、`:373-417`） |
| S1-2 默认示例单区与 MRF 模板隔离 | **通过** | 示例改为 `example_duct_static`/`rpm=0`/单区（`qflux.setup.example.json:1-60`），双区模板另存 `qflux.setup.mrf.example.json` 并带 V-1 说明；`make_qflux_config.py` 拒绝双区同名 Wall（`:57-62`） |
| S1-3 双区交界面阻断 | **通过（留 S2-7）** | 新增 Blocker `R2_INTERFACE_MISSING`（`src/precheck.rs:520-546`） |
| S1-4 额度覆盖 | **部分通过** | `partition`/`recombine` 已接入 `rerun_gate`+`consume`（`src/tools/solver.rs:132-142`）；`qflux_job` 仍未接入，见 S1-2 |
| `known_codes()` 与文档口径 | **通过（留 S2-1/2/3）** | 三个新 code 已登记（`src/precheck.rs:86-96`）；MODULE_MAP 行数与 `44,175` 逐项实测一致；CHANGELOG 自测数未更新 |

### 1.2 分级统计

| 级别 | 数量 | 含义 |
|---|---:|---|
| S0 | **0** | 阻断发布的安全/验收约束全部在真实路径成立 |
| S1 | 2 | 重要：一条新集成测试在 Windows 上必然失败且未真正覆盖求解失败；一条文档承诺（`qflux_job` 进入额度）未实现 |
| S2 | 15 | 次要：口径、脱敏/规则遗留、测试边界、注释与行数 |

---

## 2 审核前置与可验证性

1. **补丁完整性**：`sha256sum -c SHA256SUMS` **15/15 OK**；`0014`、`0015` 在 r3 终点树 `git am --3way` **无冲突**。
2. **可执行验证（本轮实测）**：
   - `python3 assets/skills/ceiling-fan-cfd/scripts/self_test.py`：**14/14 通过**（新增"双区同名 Wall 被拒绝"用例）；
   - 两个技能 **20 个** Python 脚本 `py_compile` 全部通过；
   - **DoD③ 复刻**：单区 fixture → `make_qflux_config.py` 产物与 `qflux.setup.example.json` 的 `boundaries/boundary_zones/reference_frames/interfaces/naming_version` **逐字段一致**；同一 fixture 换成双区质量报告 → 脚本以 `V-1` 报错退出（退出码 1），与新增断言一致。
3. **Rust 侧仍无法实跑**：本沙箱无 `cargo/rustc`，`cargo test` 与 `--bench` 未执行。
   - 静态 `#[test]` **405**（r3 402，+3 与本轮新增用例一致），`#[ignore]` **3**；文档写 388，差值 17 与历次一致，属条件编译/平台用例，**未实测证实**。
4. 工作树干净，分支 `review/r4` 为正常本地分支。

---

## 3 S0：本轮无阻断项

r3 的唯一 S0（额度状态可被 `write_file` 伪造 / 手动诊断可清零）已按建议修复，且四条子要求都落在真实路径上：

1. **状态与申请同域**：`state_path/request_path` 都在 `control_dir()`（配置目录下 `rerun-requests/`），以案例绝对路径 sha256 前 32 位为键；`write_file`/`write_files` 的守卫位于 `unrestricted()` 之前（`src/tools/common/paths.rs:71-83`），Global 模式同样拒写。
2. **案例内文件彻底不读**：`rerun_state()` 只读控制目录；新增测试主动在案例内伪造 `rerun.json` + `rerun-request.json`，断言 `authorize` 与 `rerun_gate` 仍然拒绝（`src/diagnosis/tests.rs:210-241`）。
3. **手动诊断不写额度**：`tool()` 不再调用 `record()`，测试断言调用前后 `signature`/`reruns` 不变（`:242-253`）。
4. **换参数不能清零**：`record()` 的唯一调用方是 `from_failure()`，后者只由 `qflux_run`/`qflux_validate` 失败触发；`qflux_diagnose` 的 `stage`/`log` 只影响返回的正文。

**残余（S2-15）**：`run_command` 在受限模式允许 `python <脚本>`（`src/tools/commands.rs:504`），脚本以进程权限运行，理论上可由模型自算案例哈希后改写控制目录。这是命令沙箱的固有面（代码注释也写明"不是任意 Python 代码的安全沙箱"），但 README 未声明这层强度；若要求"即使模型能执行任意脚本也不能自签"，需用界面侧一次性 nonce 或 OS 密钥环 HMAC 对申请文件签名。

---

## 4 S1：重要问题（2 条）

### S1-1 新集成测试在 Windows 上必然失败，且并未覆盖"真实求解失败"

`src/tools/solver/tests.rs:499-533` 的写法：

```rust
let failing = root.join("failing_partition.py");
std::fs::write(&failing, b"import sys\nprint('License checkout failed: …')\nsys.exit(3)\n").unwrap();
cfg.qflux.mpi = crate::test_python();
cfg.qflux.partition = failing.to_string_lossy().to_string();
…
let first = execute("qflux_run", r#"{"stage":"partition"}"#, &mut ctx);
assert!(first.content.contains("诊断"), …);
```

- `QStage::Partition` **不会**用 `mpi` 包裹，`resolve_qflux_exe` 直接把 `.py` 当作可执行程序（`src/adapters.rs:258-276`、`:369-376`），`process::run` 用 `Command::new(program)` 直接 spawn（`src/process.rs:233,265-270`）。
- 该文件由 `std::fs::write` 创建，Unix 权限 0644、无 shebang，Windows 也不是 PE，因此 **spawn 必然失败**（本机实测同类脚本返回 `Permission denied`；Windows 返回 `os error 193`）。
- Linux 上测试之所以"通过"，是因为 anyhow 链里带 `Permission denied`，被 `looks_runtime()` 的 `"permission denied"` 关键词命中（`src/diagnosis.rs:669-677`），于是产生了一条 **D10 权限类**诊断并占额度——断言全部成立，但走的是"程序没启动"而不是"求解失败日志"。
- Windows 上同样的 spawn 失败，错误文案是"不是有效的 Win32 应用程序"，**不在关键词表内** → 不生成诊断 → `assert!(first.content.contains("诊断"))` 直接失败。项目的 6.1 回归门禁要求 0 failed，而主目标是 Windows x64。
- 影响：这条 3 处新增用例里最关键的"真实 dispatch 验证"，在目标平台会变红；在 Linux 上也没有验证"求解进程退出码 + 日志 → 诊断"的路径。
- **建议**：改用与 `workflow_config/tests.rs:243-270` 相同的做法——用 `rustc` 现场编译一个 `partition_fixture` 可执行夹具（跨平台、退出码可控、能打印任意日志），或至少 Unix 下写 shebang 并 `set_permissions(0o755)`、Windows 下 `#[cfg(unix)]` 标记。测试应断言日志命中许可/退出码，而不是命中权限错误。

### S1-2 `qflux_job` 失败仍未进入人工确认与额度（文档已宣称实现）

- CHANGELOG：`- S1-4：… qflux_job 复用 solve 闸门并以人工处置记录，不自动重跑。`（`CHANGELOG-0.1.59.md:93`）
- README：`qflux.run partition/recombine 与 qflux_job 的失败同样进入人工确认与额度记录，不自动重跑。`（`README.md:250`）
- 实际：`src/solver_job.rs` 本轮**没有任何改动**（`git diff` 不含该文件），`from_failure()` 的调用方仍只有 `qflux_run`/`qflux_validate`（`src/tools/mod.rs:484-496`）；异步任务失败不会写 `record()`，`rerun_state().signature` 仍为空。
- 结果：一次异步求解失败后，`qflux_job start` 再次调用时 `solve_gate` 读到的签名是空的（`src/diagnosis.rs:615`）→ 直接放行，可无限重试，既没有"人工确认"，也没有"额度"。这与 r2 的 S1-3"没有旁路"属同一类：入口有闸门，但闸门对这条路径没有失败记忆。
- **建议**：在 `qflux_job` 的 `status/wait/verify` 检出终态失败时调用同一条 `from_failure`（stage 用 `solve`，日志取 worker.log 尾部与状态快照），或在任务进入终态失败时写一条 `record()`；否则把 CHANGELOG/README 的口径改回"仅入口闸门，失败不占额度"。

---

## 5 S2：次要问题与口径

| # | 位置 | 问题 | 建议 |
|---|---|---|---|
| S2-1 | `CHANGELOG-0.1.59.md:60` | 仍写 `self_test.py`"12 项通过"，本轮实测 **14 项** | 改为 14 项 |
| S2-2 | `MODULE_MAP.md` | 各文件非空行数与 `44,175` 逐项实测一致，但**仍缺 `precheck/samples.rs`**；文件末尾缺换行 | 补一行并恢复换行 |
| S2-3 | `src/ui/evidence.rs:154`、`src/tools/common/paths.rs:75` | 注释仍写"界面写入 rerun-request.json"，实际是 `<case_key>.json`；同名文件禁令已成冗余防御 | 更新注释，保留禁令（纵深防御） |
| S2-4 | `src/diagnosis.rs:747-758` | 手动诊断仍写 `00_agent/diagnosis/<id>.json`，模型可覆盖 `latest.json`/正文（不影响额度，但 UI 证据卡可能展示伪造诊断） | 手动诊断产物加只读标记，或 UI 只认程序自写记录 |
| S2-5 | `src/diagnosis.rs:433-448` | 签名纳入 `job_id` 后，模型启动一次新 `qflux_job` 即可换签名 → `reruns` 归零，`"已按诊断重跑过一次"`硬停分支在 job 场景几乎不触发；仍有人工确认，故不是绕过 | 明确"按任务实例计数"还是"按失败模式计数"；若后者，签名不应含易变 job id |
| S2-6 | `src/tools/commands.rs:316-320,373-417` | PowerShell 只识别 `-e/-enc/-encodedcommand`，合法缩写 `-ec/-en/-enco` 未覆盖；`cmd /c powershell -enc …` 与 UTF-16LE 脚本正文仍漏检 | 按前缀匹配 `-e…`，并对脚本正文做 UTF-16 探测 |
| S2-7 | `src/precheck.rs:520-546` | `R2_INTERFACE_MISSING` 只听 `setup.boundaries`，不校验网格 `physical_groups` 是否真有该交界面（setup 可被伪造） | 交叉校验 mesh 组名，缺失时同样阻断 |
| S2-8 | `src/precheck/tests.rs:161-168` | 只有网格、没有 setup 的案例仍 `gate.passed`（r2 遗留） | 引入"未评估"状态或把缺 setup 设为 blocker |
| S2-9 | `src/precheck.rs:1019-1066` | 豁免仍未绑定证据/报告 id（r2 遗留），模型可用 `qflux_precheck` 自建豁免 | 记录 evidence 指纹或 precheck id |
| S2-10 | `assets/skills/*/references/boundary-names.json:106` | `ambiguous_prefix` 仍声明但 Rust/Python 都不消费（r2 遗留） | 实现前缀规则或删字段 |
| S2-11 | `src/diagnosis.rs:137` | `minSICN` 关键词含大写而匹配用 `to_lowercase()`，永不命中（r2 遗留） | 关键词统一小写 |
| S2-12 | `src/diagnosis.rs:259-290` | 脱敏仍不覆盖通用 `host:port`；`sources.state` 原样保留路径（r2 遗留） | 增加 `host:port` 与绝对路径规则 |
| S2-13 | `src/report.rs:159-165`、`src/diagnosis.rs:386` | 仍以"置信度 0.94"展示权重归一化值，未标注非概率（r2 遗留） | 字段改名或加 `confidence_note` |
| S2-14 | `src/repro.rs` | 复现卡仍可能把绝对路径纳入哈希（r2 遗留，本轮未改该文件） | 统一案例相对化后再哈希 |
| S2-15 | `src/tools/commands.rs:504`、`README.md` | 受限模式放行 `python <脚本>`，脚本可越出工具层写控制目录；README 未声明这层边界强度 | 文档明示"额度边界是工具层"；如需强隔离用界面 nonce/HMAC 签名申请 |

---

## 6 与 r3 结论的对照

| r3 问题 | r4 状态 |
|---|---|
| S0-2 额度状态可伪造 / 手动诊断清零 | **已关闭**：状态与申请同移配置目录、案例内不读、手动诊断不写额度、签名含任务 ID、新增反伪造测试 |
| S1-1 `run_command` 相对路径漏检 | **已关闭**：`looks_like_solver_in` 按 `cwd` 解析；`-EncodedCommand` 解码 |
| S1-2 示例与自家 Blocker 冲突 | **已关闭**：示例改单区静态，双区另存 MRF 模板并拒绝生成 |
| S1-3 双区无交界面可过闸 | **已关闭**：`R2_INTERFACE_MISSING` blocker |
| S1-4 额度只覆盖 solve | **部分关闭**：`partition`/`recombine` 已接入；`qflux_job` 未接入（S1-2） |
| S2-1 新 code 未登记 `known_codes()` | **已关闭** |
| S2-7 `self_test` 计数、S2-8 MODULE_MAP 缺 `samples.rs` | **未关闭**（S2-1/2） |
| r3 其余 S2（mesh-only、豁免绑定、`ambiguous_prefix`、`minSICN`、host:port、置信度、repro、job 无诊断） | **全部未处理**（S2-8~14） |

新增 A0 附带修复：`fan_example` 的 `mesh_fan_gmsh.py`/`export_fan_si.py`/`check_fan_mesh.py` 改为直接产出 `interface_inlet_stationary/rotating`、`interface_outlet_stationary/rotating` 全名（`export_fan_si.py:19-31,45-52,96-110`、`mesh_fan_gmsh.py:80-118`），与 `fan-example.md:13` 的"8 个侧面"一致；旧 `interface_inlet/outlet` 在 `source_data()` 中显式报错而非静默降级，属可接受的破坏性收紧（需在技能说明中标注不支持旧 manifest）。

---

## 7 发布结论

**S0 清零，建议"可发布（附两项条件）"。**

- 本轮真正解决了前四轮反复出现的核心问题：重跑额度与人工申请不再落在模型可写目录，案例内文件不再被信任，手动诊断不再能改额度，且都有对应测试；A0 的示例/生成器/预检三方口径终于自洽（单区静态默认可跑、双区旋转明确待裁定），A1 补上了双区交界面的阻断，`known_codes()` 与文件名对齐。
- 两条 S1 均属"声明与验证"层面，不构成新的安全回退，但会影响发布质量：
  1. **S1-1** 在 Windows 上会让 `cargo test` 变红（并让"388 passed / 0 failed"的声明失真），且没有真正覆盖"求解进程失败"的链路——建议发布前改成跨平台可执行夹具。
  2. **S1-2** 若不在发布前实现 `qflux_job` 失败记账，就必须把 CHANGELOG/README 的措辞降级为"仅入口闸门"，否则又是一条"文档承诺强于实现"的记录。
- 可接受的最低放行条件：修 S1-1 的测试夹具 + 把 `qflux_job` 口径改真实（或实现记账），同时把 `self_test` 计数与 MODULE_MAP 补全。完成这三项后，本评审认为 v0.1.59 可以发布，V-1 相关项继续以"待裁定、默认阻断"的方式随版本披露。
