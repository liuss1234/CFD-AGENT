# v0.1.59 P0（A0–A5）代码审核报告

- 审核对象：`/trae/shared/agv2_0b51f03c434e80c69df1a14df01bcac5bbaa1b24/v0159-patches/0001~0007` 应用后的终点树（等价于开发分支 a0eed01 的 7 个提交）
- 审核基线：任务给定的 `13dd4ec`（v0.1.57）在本环境不存在；实际基线为 `5eacff1`（v0.1.57），补丁真实基线为 v0.1.58（见 §2）
- 规格：`v0159-spec/v0.1.59-scope-and-tasks.md`
- 审核方式：逐补丁读码 + 静态调用图核对 + Python 侧实跑 + 全部补丁 SHA256 校验
- 结论：**不通过（1×S0 / 9×S1 / 12×S2）**。未发现数据被写入求解目录、未发现静默改写工程；但 A1 的“求解前闸门”存在官方支持的绕过路径，A5 的验收指标是硬编码常量，需修复后再发。

---

## 1 结论摘要

### 1.1 亮点（已核实）

1. **A0 单一来源成立**：两份 `references/boundary-names.json` 字节一致（SHA256 均为 `707ee6cd…c1b65e`），Rust 侧 `src/boundary_names.rs:21` 编译期内嵌并以单测锁定副本一致；Python 侧 `fan_case.py:43-67` 运行时读取同一份表，没有第三份硬编码名单。
2. **旧名不静默改名**：Rust `resolve/audit`（`src/boundary_names.rs:124-171`）与 Python `canonical_boundary`（`fan_case.py:62-67`）都对旧名给出迁移提示、对未知名报错；`make_qflux_config.py` 迁移旧质量报告后输出文件内不再出现旧名（`self_test.py:126-143` 实测通过）。
3. **A1 规则覆盖面**：R1–R8 八类规则齐全且顺序固定（`src/precheck.rs:249-261`），每条 finding 都带 `code/title/detail/evidence/suggestion`，证据是可跳转的案例内相对路径 + JSON 指针。
4. **A4 哈希确定性设计正确**：`repro.rs:36-57` 显式剔除 `generated_at/operator/host`，JSON Map 键序稳定；单测与 bench 均验证同案例 3 次生成一致。
5. **A3 自包含**：CSS/SVG 内联，无 `http(s)`、无外链 `<script>`/`<link>`（`report/tests.rs:83-94`）；缺字段统一写“未记录”，不画空曲线。
6. **文档口径自洽**：工具数 24（`tools/mod.rs` 实际 24 个 `ToolDef`）、版本 0.1.59（`Cargo.toml`/`Cargo.lock`）、MODULE_MAP 行数与实测非空行一致（如 `boundary_names.rs` 326）。

### 1.2 问题分级统计

| 级别 | 数量 | 含义 |
|---|---:|---|
| S0 | 1 | 阻断发布：承诺的安全/验收约束可被绕过 |
| S1 | 9 | 重要：验收偏差、可审计性缺口、可触发的运行期缺陷 |
| S2 | 12 | 次要/建议：口径、文档、健壮性 |

---

## 2 审核前置：补丁应用与可验证性（重要）

1. **补丁完整性**：`sha256sum -c SHA256SUMS` 7/7 OK。
2. **无法按任务字面基线应用**：在 `5eacff1`（v0.1.57）上直接 `git am --3way`，0001 可过，0002 起失败：
   - `src/main.rs` 报“sha1 信息缺失或无效 / could not build fake ancestor”（补丁 preimage 对象不在本仓库）；
   - 上下文要求 `mod mcp; mod media; mod pdf; mod preview;` 与 `read_pdf` 工具定义，本仓库只有 20 个工具、无 `src/pdf`。
   - 结论：**7 个补丁是基于 v0.1.58 树切的**，与任务给出的“基线 v0.1.57 / 13dd4ec”不符；`13dd4ec` 在本环境不存在。
3. **实际采用的复现路径**（不改补丁内容）：
   - 先按序 `git am --3way` 应用 `v0158-patches-r6/0001~0014`（14 个补丁全部无冲突），得到 v0.1.58 基线 `52c1659`（21 个工具、含 `read_pdf`/`pdf` 模块）；
   - 再按序应用 `v0159-patches/0001~0007`，**7 个全部无冲突**，终点 `cd30028`（分支 `review/base-r6`）。
   - 说明：无法取得 a0eed01，因此只能确认 7 个补丁终点自洽，无法做终点树逐字节比对。
4. **可执行验证**：
   - `python3 self_test.py`：**11/11 通过**（含“旧名质量报告迁移”用例）；
   - 全部 20 个技能 Python 脚本 `py_compile` 通过；
   - **Rust 侧无法验证**：本沙箱无 `cargo/rustc/cc/pkg-config`，且无 root 无法安装；`cargo test`、`--bench` 均未实跑。
   - README/CHANGELOG 的“376 passed / 0 failed / 3 ignored”未复验；静态统计 `#[test]` 为 393，其中 17 个为 `#[cfg(windows)]`/凭据相关用例，与 376 口径自洽，但属“可解释”而非“已证实”。

---

## 3 S0：A1 预检闸门存在官方支持的绕过路径

**位置**
- 闸门只挂在两处：`src/workflow_config.rs:407-411`（`qflux_run` + `operation=="solve"`）、`src/solver_job.rs:684-686`（`qflux_job start`）。
- 实时 GUI 模式：`src/tools/mod.rs:419-424` 直接拒绝 `qflux_run`，并明确引导“请在 QFLUX GUI 中通过 `qflux_execute` 完成求解”。
- `qflux_execute` 的准入门禁只有 `src/agent/turn.rs:387-415` → `gui_solve_gate`（`src/agent.rs:370-397`），它只校验“运行记录 ready + core/case 有 .memory”，**完全不读 `00_agent/precheck`、不调用 `precheck::gate`**。
- 更宽的口子：同一个分支里只有 `native_live`（`qflux_execute`）会走 `gui_solve_gate`；模型直接调用 MCP 的 `mcp__qflux-mcp__run_qfx_python` 时走 `turn.rs:424` 的 `exec_args.clone()`，连这一步准入都没有。
- `run_command` 白名单（`src/tools/commands.rs:366`）内置放行 `mpiexec`、`python/python3/py`，且 `declared` 列表包含 `cfg.qflux.qcore`（`:321-331`）——可直接用 `run_command` 调 `QSolver.exe` 或用 python 导入 qfxPyApi 求解，同样不经过预检。

**影响**
- 规格 A1 验收第一条“存在 blocker 时不得进入 Solve”在**默认/官方推荐的实时 GUI 模式**下不成立；规格 §6.2“所有 blocker 可豁免但必须填理由并留痕”也无法覆盖这些路径。
- `README.md:237`、`src/prompt.rs:47` 均宣称“进入 Solve 前程序会强制执行/强制拦截”，与实现不一致，属于对用户与模型的双重误导：模型会以为预检必然生效，用户会以为已经检查过。

**建议**
1. 把“求解前置检查”提升为统一入口：在 `gui_solve_gate` 内复用 `precheck::gate`（识别 `gui_launches_solver` 后统一走预检+重跑额度），MCP `run_qfx_python` 在 `live_gui` 或命中求解特征时同样过闸。
2. 对 `run_command` 的求解类程序（`qcore`/`mpiexec` + 含 `QSolver`/`qfxPyApi` 的参数）加同样的前置检查，或明确在文档中声明“`run_command` 为逃生通道、不受闸门约束”，不能保持模糊。
3. 文档按实际入口限定措辞（“`qflux_run solve` 与 `qflux_job start` 强制预检”），避免承诺越界。

---

## 4 S1：重要问题

### S1-1 A0 示例默认启用未验证例外，并新增了第二类例外（偏离规格）

- 命名表把 `Wall_rotating` 与 `interface_rotor_stator_*` 都标为 `requires_readback`（`boundary-names.json:60-91`），其中内部交界面 `enabled_by_default:false`。
- 但随包示例 `assets/skills/ceiling-fan-cfd/assets/qflux.setup.example.json:43-83` 的 `boundaries`/`boundary_zones`/`reference_frames`/`interfaces` **默认就包含这两个例外**；`src/boundary_names.rs:297-298、317-318` 的单测还反过来断言“示例必须包含 `Wall_rotating`/`interface_rotor_stator_*`”，把未验证例外固化成契约。
- 规格 §1.2 V-1 / §9 的口径是：“默认统一 `Wall`；**唯一例外**是内部交界面，且未经 V-1 回读不启用”。实现变成**两类例外 + 示例默认启用**，属于范围与验收口径变更，未见 D 决策点记录。
- `enabled_by_default`/`requires_readback` 目前只是元数据：全仓 grep 除结构体与测试外无任何消费点，预检与适配器都不会因“缺少 V-1 回读证据”而拦截或告警。

**建议**：示例默认回到 `Wall`（+`inlet`/`outlet`），例外以注释块或第二份可选片段给出；把 `requires_readback` 接进预检（无回读证据 → warning/blocker）；或补一份产品确认记录，正式修订规格第 9 节。

### S1-2 A2 证据行按字节截断，可 panic

`src/diagnosis.rs:198`：

```rust
let text = if text.len() > 240 { format!("{}…", &text[..240]) } else { text.to_string() };
```

`text.len()` 是字节数，`&text[..240]` 在 UTF-8 字符中间截断会 panic。QFLUX stdout 典型为“英文前缀 + 中文说明”混排，字节 240 落在汉字中间的概率不低。工具路径会被 `turn.rs` 的 `catch_unwind` 兜成“执行失败”，但 bench 与单测路径会直接 panic。
**建议**：`text.chars().take(240)`，或用 `char_indices` 回退到最近边界。

### S1-3 A2 “重跑需用户确认”未落实为人工确认，且首次重跑免确认

- `src/diagnosis.rs:430-435`：`streak < 2` 时直接放行，注释写“首次失败允许用户自行重试”；`441-446` 才要求确认。
- `bench.rs:218-231` 把 `first_retry_allowed=true` 写成期望，等于把“免确认首次重跑”固化为验收。
- `authorize`（`diagnosis.rs:410-427`）的唯一“确认”来源是模型工具参数 `confirm_rerun=true`（`diagnosis.rs:527-537`），没有界面确认，也没有记录确认人；`rerun.json` 只有 `authorized:bool` 与 `updated_at`。
- 规格 A2 验收与 §6.2 均要求“重跑最多一次且需用户确认”，`prompt.rs:48` 只是提示词约束，程序层不成立。

**建议**：结果页加“确认重跑”按钮（复用现有语义 ID 体系），或在 `authorize` 里写 `operator/来源/时间`；首次重跑也要显式授权。

### S1-4 A1 豁免一次登记永久生效，且历史被静默覆盖

- `precheck.rs:751-763`：`waivers.retain(|w| w.code != code)` 后 push，新理由直接覆盖旧理由；不校验 `code` 是否真实存在于本次 findings；`operator` 可选。
- `evaluate`（`765-780`）按 `code` 匹配，因此同一 code 在**未来任意一次预检**（包括证据、配置已变化）都自动豁免。
- 没有失效条件（证据哈希变化、预检报告 id、有效期），也没有界面展示“豁免了哪条、理由、谁批的”；UI 只能看到 `gate.waived` 里的 code。

**影响**：满足“写理由并留痕”的最低要求，但审计无法回答“这次豁免对应哪份证据/哪次预检”，也无法阻止一次豁免永久放行后续同类 blocker。
**建议**：豁免记录 `evidence` 指纹（或 precheck 报告 id）+ 操作者 + 有效期；证据变化自动失效；保留历史而非覆盖；未知 code 拒绝登记。

### S1-5 A5 Bench 的“验收指标”是硬编码常量

`src/bench.rs:414-420`：

```rust
"precheck_recall": "20/20（单元回归，见 src/precheck/tests.rs）",
"precheck_false_positive": "0/10",
"diagnosis_top3": "20/20",
"report_generated": "20/20",
"repro_hash_consistency": "3/3",
```

这些值不是本次 bench 运行测量的：`run_suite()` 只有 12 个契约任务（诊断 3、报告 1、复现卡 1），`report_generated`/`diagnosis_top3` 都没有对应的 20 个样本执行。提交的 `validation/bench/out/bench-latest.json` 与 HTML 直接把这些常量当作基线产出，`README.md:250` 又引用同样的数字。

**影响**：预检/诊断规则一旦退化，Bench 仍显示 20/20，属于“报告伪造成功率”的风险；对外也容易被读成 Bench 实测值。
**建议**：要么由本次运行实际计算（跑满 20/10 样本），要么把该字段改名为 `referenced_unit_regression` 并附可复算命令与文件定位，且不要写进“验收指标”同一栏。

### S1-6 A5 基线产物不可重复（随机 ID/PID/时间入库）

- `bench.rs:90-101` 用 `unique_id()` 建临时根目录；`109-116` 把目录名写进 `CaseResult.name`。
- 已提交的 `validation/bench/out/bench-latest.html` 中出现 `precheck:qfa-bench-20261216-110141-1797390101115295785-60304-0-clean` 这类名字（含纳秒时间、PID）。
- 结果：两次运行的任务名不同，HTML/JSON 无法逐项 diff，版本对比只能看汇总；同时与 README“构建产物不入库”口径冲突。

**建议**：`name` 使用稳定标识（`precheck:clean`、`diagnose:license`…），临时路径只进 `observed` 或干脆不记录；基线产物改为 CI 生成，不入库。

### S1-7 A2/A3 日志未脱敏（外发与落盘都是原文）

- `diagnosis::record`（`403-405`）把日志原文写入 `00_agent/diagnosis/source.log`；`evidence_lines`（`191-202`）把日志原文行返回，经工具消息进入模型上下文。
- 全仓只有 `sanitize_tool_output`（去 ANSI/限长）与配置脱敏，没有针对路径/用户名/许可证服务器的 redact。
- 规格 §1.1 固定假设要求“A2/A3 的提示词与日志片段必须脱敏”，A3 验收也写了“日志/路径脱敏”。

**建议**：抽一个 `redact_paths/redact_log`（绝对路径→案例相对、用户名→`<user>`、`host:port`→`<license-host>`），在 `evidence_lines`、`source.log` 落盘前统一应用，并在报告/诊断里注明“已脱敏”。

### S1-8 A1 无任何证据也判“通过”

- `precheck.rs:250-261` 的规则在缺 facts 时直接 `return`；`files_rule` 在无 setup 时 `return`（`656-657`）。
- 因此“空案例”（无 setup、无 mesh 回读）findings 为空，`evaluate`（`779`）得到 `passed=true`。
- `precheck/tests.rs:193-194` 明确把 `mesh-only`、`empty-case` 当“正常样本”并断言零 finding。
- 这与模块头注释“缺少某类证据时降级为 info，不凭空判定通过”（`precheck.rs:3-4`）自相矛盾。

**建议**：缺 mesh/setup 回读报告时至少给 blocker（或引入“未评估”状态，不参与 `passed`），避免闸门在前处理未留证时形同虚设。

### S1-9 A0 DoD③“示例与脚本输出一致”未真正对账

`boundary_names.rs:274-299` 只校验 `qflux.setup.example.json` 的 `boundaries` 等于它自己的 `boundary_zones` 并集，**没有**与 `build_room_domain.py`/`gmsh_surfaces.py`/`make_qflux_config.py` 的实际产出对账；其余测试是文本黑名单（`322-337`）。规格 DoD③ 要求“示例的边界集合与示例脚本输出一致”。

**建议**：给脚本加“只输出边界清单”的 dry-run（不依赖 FreeCAD/Gmsh），在单测中断言集合相等；或把脚本生成的清单快照纳入 `include_str!` 比对。

---

## 5 S2：次要问题与口径

| # | 位置 | 问题 | 建议 |
|---|---|---|---|
| S2-1 | `boundary-names.json:112-117` / `boundary_names.rs:52-57` / `fan_case.py:48-59` | `ambiguous_prefix`（`if_` 前缀）在 JSON 里声明，但 Rust `LegacyExact` 无该字段、Python 也未读取；`qflux-handoff.md:178` 承诺“`if_rotor_*` → `interface_rotor_stator_*`”，实际只有 4 个精确名能迁移，其余 `if_*` 直接判未知名/报错 | 要么实现前缀规则，要么删除 JSON 字段与文档承诺 |
| S2-2 | `precheck.rs:144-145` | `latest_setup` 用 `candidates.sort(); pop()` 取字典序最大文件名，不是“最近生成”；案例内同时存在 `setup.json` 与 `new_setup.json` 时可能读旧配置 | 按 mtime 或 setup 内时间戳选择，并在 finding 证据里写明所用 setup 路径 |
| S2-3 | `diagnosis.rs:136` vs `241-244` | 关键词 `minSICN` 含大写，而匹配用的是 `log.to_lowercase()`，该模式永远不会命中 | 关键词统一小写，或匹配前统一归一化 |
| S2-4 | `tools/mod.rs:479-488` | 自动诊断只挂在 `qflux_run`/`qflux_validate`；官方推荐的 `qflux_job` 异步失败没有自动诊断 | `qflux_job` 状态观察到失败时补一次 `from_failure` |
| S2-5 | `diagnosis.rs:461-469` | `clear` 只在 `workflow_config.rs:471` 的 solve 成功路径调用；离线 `qflux_job` 成功后重跑状态残留，下一次同签名失败会被旧额度拦住 | job 验收成功后同样清理 |
| S2-6 | `diagnosis.rs:290-293、298`、`report.rs:165` | 展示为“置信度 0.94”，实际是规则权重归一化后的相对值（单规则 3 关键词即可到 0.94），工具输出与报告都没有“非概率”说明（只有 CHANGELOG 里写了） | 输出改为“相对权重（非概率）”，或直接展示命中规则/关键词数 |
| S2-7 | `repro.rs:212-226、294-302` | 确定性哈希包含 `qflux_root`、可执行文件 `resolved` 绝对路径 → 换机器/换安装目录哈希就变；`stages` 同 `attempt` 平局时依赖 `read_dir` 顺序（`164`） | 环境字段只保留版本/核数/MPI 名；路径做相对化或不入哈希；平局加稳定次序键 |
| S2-8 | `report.rs:73-90` | 报告数值没有逐项来源标注（规格 R6 建议“数值单元格带来源”），`facts()` 只在内存返回、未作为快照落盘，评审无法复核某个数字取自哪份文件 | 每个数值附 `来源文件#/json/pointer`，并把 `facts` 存成 `reports/evidence-*.json` |
| S2-9 | `report.rs:168-191` | “验收证据”只有工作流产物 SHA/回读状态，缺规格 A3 要求的“末场/步数”（`solver_job` 已有 `field/iteration` 可读） | 增加末场文件名、迭代步数与 `qflux_verify` 结论 |
| S2-10 | `bench.rs` 全篇 | 只有 12 个 mock/契约任务；规格的“12 + 12 真实可选”完全未实现，CHANGELOG 也未写明“真实层顺延” | 在 CHANGELOG/README 明确记录真实层未实现与目标版本 |
| S2-11 | `README.md:237`、`CHANGELOG-0.1.59.md:16` | README 未限定闸门适用入口（与 S0-1 呼应）；CHANGELOG 只写 `qflux_run` 而漏了实际已接入的 `qflux_job start` | 按实际入口改写 |
| S2-12 | `mesh_fan_gmsh.py:80-84、111` | 中间产物 `*_mm.msh` 的物理面仍叫 `interface_inlet`/`interface_outlet`（命名表判为“歧义旧名”），要到 `export_fan_si.py:105-106` 才补 `_stationary/_rotating`；与 `fan-example.md:13` 的“8 个新名侧面”表述不一致 | 生成阶段即写 `_stationary/_rotating`，或在文档注明“中间网格 6 组、导出后 8 组” |
| 补充 | `precheck.rs:534-588`、`462-532` | R6 名为“质量/能量守恒与流量一致性”，实际只做检测面半径/直径/中心几何；R5 无 y+/边界层检查（规格⑤要求） | 在规格或规则说明中降级描述，或补相应检查（可标 info） |

---

## 6 DoD 对照表

### A0 命名表与示例一致性

| DoD | 结论 | 依据 |
|---|---|---|
| ① 新示例/模板不再出现逐面壁面名 | **基本满足，但有例外默认启用问题** | 静态扫描 7 个脚本 + 示例 + handoff 正文无 `wall_*`；`self_test.py` 中的旧名仅作兼容夹具；例外见 S1-1 |
| ② 两套技能命名表一致 | 满足 | 两份 JSON SHA256 相同；单测 `skills_share_one_table` |
| ③ 示例边界集合与示例脚本输出一致 | **未真正验证** | 仅自洽校验（S1-9） |
| ④ 旧名读取兼容用例通过 | 满足 | Rust 单测 + Python `self_test` 11/11 |
| ⑤ QFLUX 回读验证边界类型/数量 | **未验证（V-1）** | 文档已声明待真机回读 |
| ⑥ CHANGELOG/README 记录迁移 | 满足 | `CHANGELOG-0.1.59.md:9`、`README.md:237` |

### A1 预检

| 验收 | 结论 |
|---|---|
| 8 类规则齐全 | 满足（R1–R8） |
| 20 缺陷召回 ≥80% / 10 正常误报 ≤10% | 单测覆盖（20/20、0/10），未实跑复验 |
| blocker 时不得进入 Solve | **不满足**：GUI/MCP/run_command 路径无闸门（S0-1） |
| 每条结论带证据路径 | 满足 |
| 豁免填理由并留痕可追溯 | 部分满足：字段有，但一次豁免永久生效、历史被覆盖、无界面（S1-4） |
| 不自动修改工程 | 满足 |

### A2 诊断

| 验收 | 结论 |
|---|---|
| 10 类分类 / top-3 / 证据 / 1–3 条建议 | 满足（`diagnosis.rs:18-29、99-176`） |
| top-3 ≥70% | 单测 20/20，未实跑复验 |
| 不自动改工程、不宣称已修复 | 满足 |
| 重跑最多一次且需用户确认 | **不满足**：首次免确认、确认由模型自签（S1-3） |
| 退出码 0 不单独作为成功 | 满足（保留 `qflux_verify`） |
| 日志脱敏 | **不满足**（S1-7） |

### A3 证据报告

| 验收 | 结论 |
|---|---|
| 20 案例 100% 生成 | 单测覆盖（`report/tests.rs:60-79`） |
| 数值与源文件一致 | 基本满足（全部取自落盘 JSON），但缺来源标注（S2-8） |
| 离线可开、无网络 | 满足 |
| 生成不触发求解、不写求解目录 | 满足（写 `04_results/reports/`） |
| AI 摘要不编造 | 满足（默认关闭且未实现调用） |
| 日志/路径脱敏 | **不满足**（S1-7） |

### A4 复现卡

| 验收 | 结论 |
|---|---|
| 确定性字段哈希 100% 一致 | 单测 + bench 3/3（同机同输入） |
| 不含 API Key/许可证/密码 | 满足（字段白名单 + 测试） |
| 能定位输入与产物 | 满足（qfx/几何/网格/阶段产物 SHA） |
| 缺字段标“未记录”不猜测 | 满足 |
| 排除时间/操作者/主机 | 满足，但环境绝对路径仍入哈希（S2-7） |

### A5 Bench v0

| 验收 | 结论 |
|---|---|
| 一条命令跑完 mock/契约层 | 满足（`--bench mock`） |
| 输出 JSON + HTML | 满足 |
| 连续两版可对比 | 结构可对比，但任务名随机（S1-6） |
| 真实层只记录不伪造 | **不满足**：真实层未实现，且 mock 报告硬编码验收指标（S1-5） |
| CI 不依赖许可证 | 满足 |

### 文档与版本口径

- 工具数 24：满足（`tools/mod.rs` 24 个 `ToolDef`，README/MODULE_MAP/CHANGELOG 一致）。
- 版本 0.1.59：满足（`Cargo.toml`、`Cargo.lock`）。
- 376 用例：静态 393（含 17 个 windows-only）可解释为 376，但未实跑复验。
- 三处 ignored 维持既有显式用例：满足（`acceptance_tests.rs:35`、`ui/snapshot.rs:9`、`ui/history_tests.rs:374`）。

---

## 7 未验证项（审核边界）

1. **Rust 编译与 `cargo test --locked` 未执行**：沙箱无工具链、无 C 编译器、无 root；因此“376 passed”只能做静态口径核对。
2. **Bench 未实跑**：`validation/bench/out/*` 的内容来自作者机器，本次未复现。
3. **V-1 全部未验证**：QFLUX 是否接受统一 `Wall`、`Wall_rotating` 能否按名设参考系、`interface_rotor_stator_*` 是否需要独立配对，均无真机回读证据。
4. **真实 CFD 链路**未执行（无 FreeCAD/Gmsh/QFLUX/许可证），A0 脚本仅 `py_compile` + `self_test`。
5. **a0eed01 终点树不可得**，无法与开发分支逐文件比对。

---

## 8 复现步骤（本次审核）

```bash
cd /workspace/CFD-AGENT-ck2yp9ss
git checkout -b review/base-r6 5eacff1
for p in /trae/shared/.../v0158-patches-r6/000{1..9}*.patch \
         /trae/shared/.../v0158-patches-r6/001{0..4}*.patch; do git am --3way "$p"; done
# => 52c1659（v0.1.58，21 工具）
for p in /trae/shared/.../v0159-patches/000{1..7}*.patch; do git am --3way "$p"; done
# => cd30028（v0.1.59，24 工具，7 提交）
python3 assets/skills/ceiling-fan-cfd/scripts/self_test.py   # 11/11 OK
python3 -m py_compile $(find assets/skills -name '*.py')     # 20 files OK
sha256sum assets/skills/*/references/boundary-names.json     # 两份一致
```

> 工作区状态：分支 `review/base-r6`，工作树干净；未做任何代码修改（仅新增本报告）。
