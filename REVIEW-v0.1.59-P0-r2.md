# v0.1.59 P0（A0–A5）r2 复审报告

- 审核对象：`v0159-patches-r2/0001~0010` 按序应用后的终点树（分支 `review/r2`，HEAD `184fa92`）
- 复现路径：`5eacff1`（v0.1.57）→ `v0158-patches-r6/0001~0014`（14 个，全部无冲突）→ `v0159-patches-r2/0001~0010`（10 个，全部无冲突）
- 规格：`v0159-spec/v0.1.59-scope-and-tasks.md`
- 复审基线：上一轮 r1 报告（`REVIEW-v0.1.59-P0.md`，1×S0 / 9×S1 / 12×S2）
- 审核方式：补丁逐条读码 + 调用链静态核对 + Python 侧实跑 + A0 脚本对账实测；**未修改任何业务代码**
- 结论：**不通过，不可发布（2×S0 / 4×S1 / 13×S2）**。r1 的 S0（求解闸门只挂两处）已实质收敛；但 A2 的重跑闸门在真实失败路径上恒放行，且"用户确认"可由模型自行伪造，两项 A2 验收承诺均不成立。A0 的唯一例外与默认关闭已自洽，但"按区声明参考系"在适配器落地时被跳过，双区网格脚本默认不可用。

---

## 1 结论摘要

### 1.1 r1 问题已确认修复

| r1 问题 | r2 状态 | 证据 |
|---|---|---|
| S0：闸门只挂 `qflux_run solve` / `qflux_job start` | **已修** | 新增 `precheck::solve_gate`（`src/precheck.rs:1199-1208`），四个官方入口 + `run_command` 具名求解器全部接入 |
| S1-1 A0 示例默认启用例外、存在两类例外 | **已修** | 示例 `boundaries=["Wall"]`、`exceptions.internal_interface=false`、`interfaces=[]`（`assets/skills/ceiling-fan-cfd/assets/qflux.setup.example.json:43-82`）；命名表只剩一类例外且 `enabled_by_default=false` |
| S1-2 A2 按字节截断可 panic | **已修** | `truncate_chars` 按字符截断（`src/diagnosis.rs:204-212`） |
| S1-3 首次重跑免确认、模型自签 | **部分修复** | `streak<2` 免确认分支已删除（`src/diagnosis.rs:575-596`）；但改为可伪造的申请文件，见 S0-2 |
| S1-4 豁免永久生效、覆盖历史 | **已修** | `Waiver{id,scope,operator,created_at,expires_at,revoked_at,revoked_by}`，追加写、可撤销、默认 7 天（`src/precheck.rs:45-81,1019-1096`） |
| S1-5 Bench 验收指标硬编码 | **已修** | `acceptance` 全部由本次运行计算（`src/bench.rs:531-550`）；已提交基线中 `precheck_recall=20/20` 等均为 `status=measured` |
| S1-6 基线产物含随机 ID/PID | **已修** | `CaseResult.name` 稳定（`precheck:defect-recall`…），临时路径不再入库；删除带时间戳副本（`src/bench.rs:81-113,579-585`） |
| S1-7 日志未脱敏 | **部分修复** | 证据行与返回模型文本过 `redact`（`src/diagnosis.rs:192-290,652-654`）；`source.log` 明确保留本地原文；host:port 形式仍有缺口（S2-6） |
| S1-8 空案例判通过 | **已修** | `R0_NO_EVIDENCE` blocker（`src/precheck.rs:332-343`），Bench/单测均覆盖（`src/bench.rs:174-193`、`src/precheck/tests.rs:64-71`） |
| S1-9 A0 示例未与脚本对账 | **部分修复** | 新增真实执行 `make_qflux_config.py` 的对账测试（`src/boundary_names.rs:397-469`，本次实测通过）；但未覆盖 `gmsh_surfaces.py`，见 S1-2 |

### 1.2 问题分级统计

| 级别 | 数量 | 含义 |
|---|---:|---|
| S0 | 2 | 阻断发布：承诺的安全/验收约束在真实路径上不成立或可被绕过 |
| S1 | 4 | 重要：A0 落地不自洽、闸门残留旁路、验收测试在目标平台不可靠 |
| S2 | 13 | 次要/建议：规则噪声、口径、脱敏覆盖面、文档与产物一致性 |

---

## 2 审核前置与可验证性

1. **补丁完整性**：`sha256sum -c SHA256SUMS` **10/10 OK**；14 个 v0158-r6 补丁与 10 个 r2 补丁按序 `git am --3way` **全部无冲突**。
2. **r1 树一致性**：`0001~0007` 终点（`e383114`）与上一轮审核树 `review/base-r6` 逐文件一致（唯一差异是本轮审核报告文件），增量确认为 `0008~0010`。
3. **可执行验证**：
   - `python3 self_test.py`：**12/12 通过**（含"唯一例外默认拒绝""旧名迁移"）；
   - 全部 20 个技能 Python 脚本 `py_compile` 通过；
   - 复刻 A0 DoD③ 对账测试（同一 fixture 直接调用 `make_qflux_config.py`）：**通过**，`boundaries/boundary_zones/reference_frames/interfaces/naming_version` 与示例完全一致。
4. **Rust 侧无法实跑**：本沙箱无 `cargo/rustc/cc/pkg-config`，非 root 无法安装；`cargo test` 与 `--bench` 均未执行。
   - 静态 `#[test]` 计数 **398**，`#[ignore]` **3**；与 CHANGELOG 的 381 passed 相差 17（Windows-only/条件编译用例），**可解释但未证实**。
   - README 仍写 376 passed，与 CHANGELOG 的 381 不一致（见 S2-13）。

---

## 3 S0：A2 重跑闸门与人工确认在真实路径上不成立

### S0-1 重跑闸门恒放行：记录的 `stage` 是工具名，闸门比对的是 `"solve"`

**调用链**

- 失败自动诊断：`src/tools/mod.rs:484-492` → `from_failure(&root, name, ...)`，其中 `name` 是工具名（`qflux_run` / `qflux_validate`）。
- 落盘：`src/diagnosis.rs:518-531` 把 `input.stage` 写进 `RerunState.stage`，即 `"qflux_run"` / `"qflux_validate"`。
- 闸门：`src/precheck.rs:1203-1207` 统一调用 `rerun_gate(root, "solve")`。
- 判定：`src/diagnosis.rs:577-581`

```rust
if state.signature.is_empty() || (!state.stage.is_empty() && state.stage != stage) {
    return Ok(());
}
```

`"qflux_run" != "solve"` → **直接放行**。

**影响**

- 经 `qflux_run`/`qflux_validate` 真实失败产生的诊断，**永远不会阻断下一次求解**；"同一失败最多重跑一次""重跑需用户确认"两项 A2 验收在真实路径上均不成立。
- 单测与 Bench 用手工构造的 `Input{stage:"solve"}` 记录状态（`src/diagnosis/tests.rs:93`、`src/bench.rs:266`），因此测试 100% 通过，完全没有覆盖真实调用方的传参。
- `qflux_diagnose` 工具默认 `stage="unknown"`（`src/diagnosis.rs:698`），同样不会匹配。

**建议**

- `from_failure` 的外部调用改传工作流阶段（`solve`/`partition`/`preprocess`），或让 `RerunState` 记录规范化阶段而不是工具名；
- 增加一条"从 `tools::execute("qflux_run")` 真实失败 → 下一次 `solve_gate` 必须阻断"的集成型测试；
- 若确实要按工具名区分，则 `rerun_gate` 需接收同一命名空间，不能一边工具名一边阶段名。

### S0-2 "用户确认"可被模型伪造：申请文件位于模型可写目录

**实现**

- `authorize` 要求存在 `00_agent/diagnosis/rerun-request.json`（`src/diagnosis.rs:544-551`）。
- 该文件由界面按钮调用 `request_rerun` 写入（`src/ui/evidence.rs:154-190`）。
- 但 `request_rerun` 的落点就是案例目录下（`src/diagnosis.rs:476-478`），而 `write_file` 的写路径校验只排除软件安装目录，**不排除 `00_agent`**（`src/tools/common/paths.rs:71-90`、`src/tools/files.rs:408`）。

**模型可执行的绕过序列**

1. `read_file 00_agent/diagnosis/latest.json` 取 `id`；
2. `write_file 00_agent/diagnosis/rerun-request.json`，内容 `{"diagnosis_id":"<id>","operator":"<任意名>","requested_at":"..."}`；
3. `qflux_diagnose confirm_rerun=true` → `authorize` 通过；
4. 下一次 `qflux_run solve` 消耗授权。

**影响**

- README/CHANGELOG 宣称"模型自签 `confirm_rerun=true` 无效""必须由用户在界面确认"（`README.md:239`、`CHANGELOG-0.1.59.md:25`），实际只提高了自签门槛，**没有形成人机边界**。
- `operator` 只是申请文件里的字符串，模型可任意填写；`confirmed_by/confirmed_at` 因此也不具备审计价值。

**建议**

- 申请文件放到模型写路径之外（应用配置目录/用户数据目录），或由界面在内存中生成一次性 nonce 并随 `qflux_diagnose` 参数回传，服务端校验 nonce（模型不可见）；
- 或在写路径层显式禁止 `00_agent/**`（同时保留运行记录由程序自身写入）；
- 补一条测试：模拟 `write_file` 伪造申请后 `authorize` 必须失败。

---

## 4 S1：重要问题

### S1-1 A0 "旋转参考系按区声明"在 QFLUX 落地时被跳过，预检却判为通过

- 命名表/示例/预检三方在"声明层"是自洽的：同名 `Wall` 可同时出现在 `fluid_stationary(frame=0)` 与 `fluid_rotating(frame=1)`（`qflux.setup.example.json:54-68`）；R2 冲突只比较同一 `zone`（`src/precheck.rs:469-494`）；R7 要求旋转区存在 `frame=1` 记录（`src/precheck.rs:881-900`）。
- 但适配器明确承认 QFLUX 的接口**按名称设置参考系，无法表达同名跨区壁面**，于是直接跳过（`assets/skills/ceiling-fan-cfd/scripts/qflux_adapter.py:223-232`）：

```python
if len(values) == 1:
    qxcmd.ICmdSetBoundaryReferenceFrame([name], next(iter(values)))
else:
    migrate('壁面 %s 同时出现在静止区与旋转区，按名称设置参考系的接口无法区分；已跳过…' % name)
```

  回读侧也只对"唯一参考系"的名称做断言（同文件 `:395-404`）。

- 结果：示例 setup 声明了"旋转区的 Wall 属于 frame=1"，生成的工程里该壁面**没有任何参考系设置**；预检只看 setup，因此照样通过，给出"旋转壁面已配置"的假阳性结论。
- CHANGELOG 已把这条列为 V-1 待裁定（"若按名称设置参考系的接口无法表达同名跨区壁面…"），属于如实披露，但 A0 DoD⑤（QFLUX 回读/契约验证边界类型与数量符合命名表）与 A1"缺少证据不得判通过"的口径仍未闭合。

**建议**：在 V-1 结论出来前，把"同名跨区壁面 + 按区参考系"降级为 blocker 或明确的"未评估"（不参与 `gate.passed`），或在预检中检测"setup 声明了跨区同名壁面"并给出 blocker；不要仅以 `migrate` 提示放行。

### S1-2 A0 双区网格脚本默认不可用，示例边界集不是该脚本的产物

- `gmsh_surfaces.py` 的 `mesh` 分支在例外未启用时先拒绝包含内部交界面的标签（`:55-58`），随后又**无条件要求**每个区都带内部交界面对应侧（`:61-62`）：

```python
if ({PAIR[0],PAIR[1]} & set(face_labels.values())) and not {PAIR[0],PAIR[1]} <= enabled:
    raise ValueError('内部交界面是命名表唯一例外…请…显式启用后再生成网格')
groups = ...
interface = INTERFACE[zone]
if interface not in groups: raise ValueError('缺内部交界面对应侧：' + interface)
```

- 即：默认 `case.json`（`exceptions.internal_interface=false`）下，带内部交界面 → 第一条拒绝；不带 → 第二条拒绝。**该脚本在默认配置下不可能成功生成双区网格**。
- 同时，示例 setup 的边界集合是 `["Wall"]`、`interfaces=[]`、双区（`qflux.setup.example.json:43-82`），这不是 `gmsh_surfaces.py` 能产出的边界集（它必然产出 `interface_rotor_stator_*`）。
- DoD③ 新增的对账测试只跑 `make_qflux_config.py`（`src/boundary_names.rs:397-469`），fixture 的 `zones[*].boundaries` 直接写成 `["Wall"]`（`:422-431`），因此没有暴露这条链路矛盾；Python `self_test` 也只覆盖 `make_qflux_config`。

**建议**：把 `gmsh_surfaces.py` 的内部交界面要求改成"仅当 `exceptions.internal_interface=true` 时要求并生成"；并在 DoD③ 中增加一条"双区网格脚本产物 → 质量报告 → setup"的端到端对账（或明确注明双区网格必须启用例外，且示例不是它的产物）。

### S1-3 S0 闸门对 `run_command` 的"任务脚本"仍有旁路

- 具名求解器（`qcore`/`QSolver`/`mpiexec qcore`/配置的 core）已覆盖（`src/tools/commands.rs:288-306`），这一点已修复。
- 但脚本识别只认 `03_project/qflux_runs/*.py`（`:303-304`）；模型写 `03_project/solve_case.py`、`01_geometry/run.py` 等任意脚本调用 `qfxPyApi`/`subprocess QSolver`，不会命中；全局模式下 `cmd/powershell/bash -Command` 包裹同样不命中（`program_basename` 对带参数的整体字符串失配）。
- 实时 GUI 模式下 `guard_live_qflux_command` 会扫描脚本内 `qfxpyapi` 等标识（`src/tools/commands.rs:36-150`），能拦住这条；但**离线模式（`live_gui=false`）不启用该扫描**，正是 `qflux_run solve` 的主用模式。
- README 因此宣称"均先过预检与重跑额度，没有旁路"（`README.md:238`），与实现不符。

**建议**：把"脚本是否启动求解"统一交给一个检测器（复用实时模式的 `api_marker` 扫描 + 求解器名/参数特征），或明确声明 `run_command` 为不受闸门约束的逃生通道；不要用单一路径前缀作为判据。

### S1-4 新增 A0 对账测试硬编码 `python3`，Windows 主目标上 `cargo test` 可能失败

- `src/boundary_names.rs:439-454`：

```rust
std::process::Command::new("python3")
    ...
    .expect("需要 python3 运行技能脚本");
```

- 项目主目标是 Windows x64；python.org 安装通常只提供 `python.exe`（无 `python3.exe`），此时该 `#[test]` 直接 panic，`cargo test` 从 0 failed 变成 1 failed，直接违反 6.1 回归门禁。
- 仓库内已有可复用的解释器探测顺序（`src/diagnostics.rs:42`：`python.exe` → `python3` → `python`），该测试没有使用。

**建议**：按 `python.exe`/`python3`/`python` 顺序探测并跳过（或标注 ignored）不可用环境；或改用配置里的解释器路径。

---

## 5 S2：次要问题与口径

| # | 位置 | 问题 | 建议 |
|---|---|---|---|
| S2-1 | `src/precheck.rs:611-635` 与 `:666-690` | ⑤ 的 y+ 匹配块完整重复两遍，每条报告都会出现两份 `R5_YPLUS_HIGH` / `R5_BOUNDARY_LAYER_MISSING`；测试只用 `contains` 未发现 | 删除重复块，并对 findings 做 code 去重 |
| S2-2 | `src/precheck/tests.rs:161-168` | 只有网格、没有 setup 的案例仍 `gate.passed`（"mesh-only"被当作正常样本）；缺 R3/R4/R7/R8 全部未评估却显示通过 | 引入"未评估"状态或把缺 setup 设为 blocker |
| S2-3 | `src/precheck.rs:496-518` | "例外未启用"只检查 `setup.boundaries`，网格 `physical_groups` 里的例外名不提示；`requires_readback`/`enabled_by_default` 仍未接入闸门 | 同时检查 mesh 组名；启用例外时要求 V-1 回读证据 |
| S2-4 | `src/precheck.rs:1019-1066,1255-1273` | 豁免未绑定证据/预检报告 id（只按 code + 作用域 + 有效期）；模型可用 `qflux_precheck` 自建豁免，`operator` 取 OS 登录名，无法区分人工/Agent | 记录 evidence 指纹或 precheck id；界面登记时标注操作来源 |
| S2-5 | `boundary-names.json:106-111`、`src/boundary_names.rs:52-57`、`fan_case.py:48-59`、`qflux-handoff.md:176-178` | `ambiguous_prefix: if_` 在 JSON 中声明，Rust/Python 都不读取；文档承诺"`if_rotor_*` → `interface_rotor_stator_*`"，实际只有 4 个精确名可迁移，其它 `if_*` 直接报未知 | 实现前缀规则，或删除字段并收窄文档承诺 |
| S2-6 | `src/diagnosis.rs:261-290,397-402` | 脱敏不覆盖 `host:port` 形式的许可证服务器/主机（IPv4 判断要求整 token 都是点分数字）；`sources.state` 原样保留任务状态中的路径 | 增加 host:port 与绝对路径规则；`sources.state` 落盘前脱敏 |
| S2-7 | `src/diagnosis.rs:137` vs `:195` | 关键词 `minSICN` 含大写，而匹配用 `to_lowercase()`，该模式永不命中 | 关键词统一小写 |
| S2-8 | `src/tools/mod.rs:484-492`、`src/workflow_config.rs:469` | 自动诊断只挂 `qflux_run`/`qflux_validate`，异步 `qflux_job` 失败不生成诊断；`clear` 只在 `qflux_run solve` 成功时调用，job 成功后重跑状态可能残留 | job 验收成功/失败同样记录与清理 |
| S2-9 | `src/diagnosis.rs:386,413`、`src/report.rs:159-165` | 仍以"置信度 0.94"展示规则权重归一化值，工具输出/报告没有"非概率"标注（仅 CHANGELOG 说明） | 改标"相对权重（非概率）"或展示命中规则数 |
| S2-10 | `src/precheck.rs:200-201` | `latest_setup` 取字典序最大文件名当"最新"，同目录存在 `setup.json`/`zz.setup.json` 时可能读旧配置 | 按 mtime 或 setup 内时间戳选择，并在证据里写明所用文件 |
| S2-11 | `src/repro.rs:212-226,164` | 确定性哈希包含 `qflux_root`、可执行文件绝对路径，换机器/安装目录即变；`stages` 同 `attempt` 平局依赖 `read_dir` 顺序 | 环境只留版本/核数/MPI 名；路径相对化或不入哈希；平局加稳定键 |
| S2-12 | `src/report.rs:73-90`、`src/bench.rs:531-568` | 报告数值没有逐项来源（"来源文件#/pointer"）且 facts 未落盘；A5 未测"建议可执行率"；12 个真实层是占位 `not_run` 而非真实案例；`generated_at` 使基线 JSON 不能逐字节复现 | 数值单元格带来源并保存 evidence 快照；文档标清"建议可执行率需人工评审"；对比脚本忽略时间字段 |
| S2-13 | `README.md:238-250,335`、`CHANGELOG-0.1.59.md:58`、`MODULE_MAP.md:135-143` | README 仍写 376 passed，CHANGELOG 写 381；MODULE_MAP 三个文件行数偏差（`boundary_names` 435/436、`precheck` 1209/1233、`diagnosis` 678/679）、总非空行 43,673/43,699，且完全漏登 `precheck/samples.rs`；README 的"没有旁路""模型不能自签"与实现不符 | 统一测试数；用脚本重算行数并登记 `samples.rs`；按 S0/S1 修复后修正措辞 |

---

## 6 五个重点逐条回答

### 6.1 S0 闸门是否覆盖所有求解入口

| 入口 | 位置 | 过闸 | 说明 |
|---|---|---|---|
| `qflux_run` solve | `src/workflow_config.rs:405-410` | 是 | `solve_gate` |
| `qflux_job start` | `src/solver_job.rs:684-686` | 是 | `solve_gate` |
| GUI `qflux_execute` | `src/agent/turn.rs:420-434` | 是 | 先 `precheck_solve_gate`，再 `gui_solve_gate` |
| MCP `run_qfx_python` | `src/agent/turn.rs:468-479` | 是（仅 host 工具分支） | 依赖关键字命中，`qflux_requires_host` 为真 |
| `run_command` `qcore`/`QSolver`/`mpiexec`/配置 core | `src/tools/commands.rs:230-235,286-306` | 是 | basename/参数匹配 |
| `run_command` `03_project/qflux_runs/*.py` | 同上 | 是 | 路径前缀匹配 |
| `run_command` 其它 Python 脚本 / shell 包裹 | 同上 | **否（离线/全局）** | S1-3 |
| 适配器内部启动 qcore | `src/adapters.rs:278-295` | 是（经 `qflux_run`） | 同一路径 |

结论：**官方入口已收敛**，但"任务脚本"只覆盖一个目录，且检测基于字符串启发式；README 的"没有旁路"仍不成立。

### 6.2 A0 唯一例外与按区参考系

- 唯一例外：**成立**。命名表只有 `interface_rotor_stator_*` 一对带 `exception`，`enabled_by_default=false`、`requires_readback=true`；`Wall_rotating` 已从规范名移除，旧名归一到 `Wall`；示例 `exceptions.internal_interface=false`、`interfaces=[]`；`make_qflux_config.py`/`gmsh_surfaces.py` 在未启用时拒绝生成。
- 按区声明：**声明自洽，落地不自洽**（S1-1）。预检与示例按 zone 声明参考系，但 QFLUX 的 `ICmdSetBoundaryReferenceFrame` 按名称生效，适配器对同名跨区 `Wall` 直接跳过并只打印迁移提示；预检仍判通过。
- 示例与脚本一致性：`make_qflux_config` 已真实对账（本次复跑通过）；`gmsh_surfaces.py` 未对账且默认不可用（S1-2）。

### 6.3 A1 的 ⑤⑥ 规则、豁免留痕与撤销、空案例阻断

- ⑤ 网格-物理匹配：y+、边界层、分区单元数、旋转区数量等规则齐全；但 y+ 块重复两遍（S2-1）。
- ⑥ 质量/能量守恒：进出口流量相对偏差（>20% blocker、>1% warning）、检测面几何与中心点、能量 balance 均已实现；`energy=true` 会被 R7 判为不支持物理，能量守恒检查实际只在异常配置下可达（可接受但应注明）。
- 豁免：id/作用域/操作者/有效期/撤销/追加留痕均已实现，UI 可查看与撤销（`src/ui/evidence.rs:135-150`）；但未绑定证据或预检报告 id，模型可自建豁免（S2-4）。
- 空案例：`R0_NO_EVIDENCE` 已阻断（本次检查确认 `gate` 返回错误且 Bench 用例覆盖）；但"只有网格、没有 setup"仍判通过（S2-2）。

### 6.4 A2 截断与脱敏、重跑人工确认

- 截断：已改为按字符边界（`truncate_chars`），不再 panic。
- 脱敏：证据行与返回模型文本已脱敏；`source.log` 仅本地保留（符合"不默认外发"），但 host:port 与 `sources.state` 路径仍有缺口（S2-6）。
- 人工确认：**不成立**。真实失败路径的 `stage` 是工具名，`rerun_gate("solve")` 恒放行（S0-1）；即使修正阶段，"界面确认"也可由模型 `write_file` 伪造（S0-2）。"最多一次"与"用户确认"两项验收均未落地。

### 6.5 A5 指标是否由运行计算、24 案例口径与 `cases[]`

- 指标：`precheck_recall`/`precheck_false_positive`/`diagnosis_top3`/`report_generated` 由本次运行的 20/10/20/20 个样本计算，`repro_hash_consistency` 由 3 次构建结果计算（`src/bench.rs:72-79,531-550`）；已提交基线为 `measured`，不再是常量。
- 24 案例口径：`planned=24`（12 mock + 12 real），`implemented=12`、`not_run=12`，真实层明确 `not_run` 并附原因（`src/bench.rs:14-17,81-113`）；JSON 含完整 `cases[]`（24 条）与稳定任务名。
- 未覆盖：真实层是占位任务而非真实案例；"建议可执行率"未测；`generated_at` 使 JSON 无法逐字节复现（S2-12）。整体判断：**A5 本轮通过**，属于"可核"而非"真实成功率"。

---

## 7 发布结论与建议顺序

**结论：不可发布。** r2 已把 r1 的 S0（官方入口闸门缺失）修到可用程度，A0 的命名表/唯一例外/默认关闭也基本达标，A5 的实测指标问题已解决。但 A2 的两项验收承诺在真实路径上不成立，属于发布阻断：

1. **P0（必须）**：修 `from_failure` 的阶段传参（或统一 `RerunState.stage` 命名），并补"真实 `qflux_run` 失败 → 下一次 `solve_gate` 阻断"的集成测试（S0-1）。
2. **P0（必须）**：把重跑申请移出模型可写目录，或在写路径层禁止 `00_agent/**` 并改用界面 nonce；补"write_file 伪造申请必须失败"测试（S0-2）。
3. **P1（发布前建议）**：A0 的跨区参考系要么在预检中阻断，要么标注"未评估"（S1-1）；修 `gmsh_surfaces.py` 默认路径与示例对账（S1-2）。
4. **P1**：`run_command` 脚本检测统一到 API 标记扫描，或明确文档边界（S1-3）；A0 测试改用解释器探测（S1-4）。
5. **P2**：S2 表逐项清理，优先删重复 y+ 块、统一 README/CHANGELOG 测试数与 MODULE_MAP 行数。

> 说明：本轮未修改业务代码；`review/r2` 分支为"v0.1.58 r6 + v0.1.59 r2"的完整复现树，可直接用于逐行核对。Rust 侧仍需在有工具链的环境执行 `cargo test --locked` 与 `cargo run --locked -- --bench mock`，重点确认 398 个静态用例的实际通过数与 Windows 上 `python3` 相关测试。
