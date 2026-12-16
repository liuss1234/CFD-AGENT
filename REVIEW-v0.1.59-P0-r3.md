# v0.1.59 P0（A0–A5）r3 复审报告

- 审核对象：`v0159-patches-r3/0001~0013` 按序应用后的终点树（分支 `review/r3`，HEAD `394ab80`）
- 复现路径：`5eacff1`（v0.1.57）→ `v0158-patches-r6/0001~0014`（14 个）→ `v0159-patches-r2/0001~0010`（10 个，上一轮已验证无冲突）→ `v0159-patches-r3/0011~0013`（3 个，本轮实测无冲突）
- 增量范围：`git diff 184fa92 HEAD` = 22 个文件，+367 / −120；其中 `0011` 为代码修复、`0012` 为文档口径、`0013` 为 y+ 重复块清理
- 规格：`v0159-spec/v0.1.59-scope-and-tasks.md`
- 审核方式：补丁逐条读码 + 调用链静态核对 + Python 实跑 + DoD③ 对账复刻；**未修改任何业务代码**
- 结论：**不通过，不可发布（1×S0 / 4×S1 / 14×S2）**。r2 的 S0-1 已实质关闭；S0-2 只关闭了一半——申请文件确实移出了模型可写范围，但闸门真正信任的额度状态 `00_agent/diagnosis/rerun.json` 仍在案例目录内且 `write_file` 可写，模型仍能一条写入就恢复重跑额度，"必须由用户确认"的人机边界依旧不成立。S1-1/S1-2/S1-4 已关闭（有残余），S1-3 仅部分关闭。

---

## 1 结论摘要

### 1.1 r2 两条 S0 的关闭状态

| r2 问题 | r3 状态 | 证据 |
|---|---|---|
| S0-1 诊断记录的 `stage` 是工具名，闸门比对 `"solve"` → 真实路径恒放行 | **已关闭** | 新增 `stage_key()` 归一（`src/diagnosis.rs:494-502`），`diagnose/record/rerun_gate` 统一走归一（`:392`、`:551`、`:605`）；`dispatch` 失败分支按 `args["stage"]` 落真实阶段（`src/tools/mod.rs:489-493`），`qflux_run` 的 stage 在入口已标准化为 `solve/partition/preprocess/recombine`（`src/tools/mod.rs:401-413`） |
| S0-2 "用户确认"可由模型伪造（申请文件在案例内） | **未关闭（换了一个文件）** | 申请文件已移到应用配置目录（`src/diagnosis.rs:477-491`），`write_file` 在所有权限模式下拒绝该目录与同名文件（`src/tools/common/paths.rs:71-83`）。但 `rerun_gate` 读的是案例内 `00_agent/diagnosis/rerun.json`（`:472-474`、`:603-607`），该文件没有写入保护，模型 `write_file` 一次即可把 `signature` 清空或写 `authorized:true, reruns:0`，闸门直接放行 |

### 1.2 四条 S1 的关闭状态

| r2 问题 | r3 状态 | 说明 |
|---|---|---|
| S1-1 跨区壁面不失败关闭 | **已关闭** | 适配器 `prepared()` 直接抛错（`qflux_adapter.py:85-91`）、`configure()` 取消"跳过"分支（`:227-237`）、`readback()` 无条件断言（`:396-404`）；预检新增 `R2_REFERENCE_FRAME_UNSUPPORTED` Blocker（`src/precheck.rs:494-517`）。单区不误伤（仅"同名且 frame 不同"才触发） |
| S1-2 双区网格脚本默认不可用、示例非其产物 | **已关闭（留一条新缺口）** | 分组逻辑抽为 `groups_for()`（`gmsh_surfaces.py:29-40`），仅在例外启用时才要求交界面成对；新增 Python 自测（`self_test.py:138-151`）；DoD③ 对账本轮实测仍通过。缺口见 S1-3 |
| S1-3 `run_command` 求解识别有旁路 | **部分关闭** | shell 包裹与内联命令已覆盖（`src/tools/commands.rs:287-345`）；**相对路径脚本仍不命中**（`script_mentions_solver(Path::new(token))` 未按命令 `cwd` 解析，`:335`），编码变体（UTF-16/`-EncodedCommand`）与动态导入仍可绕过 |
| S1-4 新增测试硬编码 `python3` | **已关闭（残余 S2）** | 改用 `crate::test_python()`（`src/boundary_names.rs:439`），按 `QAGENT_TEST_PYTHON` → `python.exe`/`python3`/`python` 探测（`src/main.rs:18-31`）。无 Python 时仍 `expect` 直接 panic，没有 skip/ignore |

### 1.3 分级统计

| 级别 | 数量 | 含义 |
|---|---:|---|
| S0 | 1 | 阻断发布：A2 的"人工确认 + 同一失败最多一次"在真实路径上仍可被模型单方面解除 |
| S1 | 4 | 重要：闸门旁路、官方示例与自家 Blocker 冲突、双区无交界面可过闸、额度只覆盖 solve |
| S2 | 14 | 次要：名单不同步、脱敏/关键词口径、豁免绑定、文档计数与资产一致性 |

---

## 2 审核前置与可验证性

1. **补丁完整性**：`sha256sum -c SHA256SUMS` **13/13 OK**；`0011~0013` 在 `review/r2`（= 5eacff1 + v0158-r6 14 + r2 10）之上 `git am --3way` **全部无冲突**。
2. **可执行验证（本轮实测）**：
   - `python3 assets/skills/ceiling-fan-cfd/scripts/self_test.py`：**13/13 通过**（新增"表面分组与示例对账"用例）；
   - 两个技能共 **20 个** Python 脚本 `py_compile` 全部通过；
   - **复刻 DoD③ 对账**（同一 fixture 直接调用 `make_qflux_config.py`）：通过，`boundaries / boundary_zones / reference_frames / interfaces / naming_version` 与示例逐字段一致。
3. **Rust 侧仍无法实跑**：本沙箱无 `cargo/rustc/cc/pkg-config` 且非 root，`cargo test` 与 `--bench` 均未执行。
   - 静态 `#[test]` 计数 **402**（r2 为 398，+4 与本轮新增用例数一致），`#[ignore]` **3**；
   - README 与 CHANGELOG 本轮同步为 **385 passed**（r2 的 376/381 不一致已消除）；静态 402 与 385 仍差 17，与 r2 差值相同、未随新增用例扩大，可解释为条件编译/平台用例，但**未实测证实**。
4. 工作树干净，分支 `review/r3` 为正常本地分支（非 detached HEAD）。

---

## 3 S0：人机边界仍可被模型单方面解除（A2 验收不成立）

### S0-1 申请文件已移出，但闸门信任的额度状态仍可写

**已修的部分（真实有效）**

- 申请文件落点改为应用配置目录：`control_dir()` = `Config::path().parent()/rerun-requests`（`src/diagnosis.rs:477-482`），文件名用案例绝对路径哈希（`:485-491`），不在案例目录内。
- `write_file` 侧在任何权限模式之前拒绝（`src/tools/common/paths.rs:73-78`）：

```rust
if path.starts_with(crate::diagnosis::control_dir())
    || path.file_name().is_some_and(|name| name == "rerun-request.json")
{
    bail!("重跑申请只能由界面「预检与证据」卡片写入，模型不能修改或伪造");
}
// 全局模式是用户显式选择的完全访问，保持原语义。
if ctx.cfg.exec_scope.unrestricted() { return Ok(path); }
```

  因为守卫在 `unrestricted()` 之前，Global 模式同样被拦；`resolve_path` 先经 `real_path`（`std::fs::canonicalize` + 词法 `..` 归一，`paths.rs:100-125`）再比较，`..`、符号链接、绝对/相对写法都归一到同一路径；`write_files` 复用同一函数（`src/tools/files.rs:451`）。这一条符合 r2 建议。
- 成功后清理：`clear()` 同时删 `rerun.json` 与申请文件（`src/diagnosis.rs:639-645`），新增测试断言 `!request_path(&case.root).exists()`（`src/diagnosis/tests.rs:204-205`）。

**未修的部分（阻断发布）**

闸门判断的是案例内的额度状态，而不是申请文件：

```rust
// src/diagnosis.rs:603-607
pub fn rerun_gate(root: &Path, stage: &str) -> Result<()> {
    let state = rerun_state(root);          // 读 00_agent/diagnosis/rerun.json
    if state.signature.is_empty() || (!state.stage.is_empty() && state.stage != stage_key(stage)) {
        return Ok(());                      // 签名空 → 直接放行
    }
```

`rerun.json` 位于案例目录（`dir(root) = <case>/00_agent/diagnosis`，`:472-474`），而 `resolve_write_path` 只排除控制目录与安装目录，**没有排除 `00_agent`**（`paths.rs:71-96`）。因此模型有两条独立、可单步完成的解除路径：

1. **直接覆写状态**：`read_file 00_agent/diagnosis/rerun.json` → `write_file` 同一路径，写入 `{}` 或任意非法内容（`rerun_state()` 是 `.ok().and_then(from_slice).unwrap_or_default()`，`:504-509`，解析失败即返回空状态，`signature` 为空 → 放行），或写入 `{"signature":"<同签名>","stage":"solve","reruns":0,"authorized":true,...}` 让"已授权/未用完额度"成立，两条都使 `rerun_gate("solve")` 返回 `Ok`。
2. **借 `qflux_diagnose` 重置额度**：该工具接受模型给出的 `stage` 与 `log`（`src/diagnosis.rs:725-740`），`record()` 在签名变化时把 `reruns` 归零并写入新 `stage`（`:550-552`）。模型只要写一个内容略微不同的日志文件并传 `stage:"mesh"`，签名即变化 → 额度清零且 `stage` 变成 `"mesh"`，`rerun_gate("solve")` 因阶段不匹配再次放行。

**影响**

- README/CHANGELOG 的承诺"模型自签 `confirm_rerun=true` 无效""额度只约束同一阶段"（`README.md:238-239`、`CHANGELOG-0.1.59.md:79-80`）字面成立、实质不成立：模型不需要伪造申请文件，伪造状态更省事。
- Bench `diagnosis:rerun-budget` 的 `model_cannot_self_sign: true`（`validation/bench/out/bench-v0.1.59.json`）与 `src/bench.rs:265-289` 只验证了"没有申请文件时 `authorize` 失败"，没有验证"额度状态不可被外部改写"，因此指标仍然全绿。

**建议**

- 把额度状态移出案例目录，与申请文件同放 `control_dir()`（按案例哈希分文件）；或对 `00_agent/diagnosis/**` 一律拒绝模型写入（运行记录本就由程序自己写）。
- `qflux_diagnose` 改为只读诊断：不得调用 `record()` 重置额度；额度只由真实工具失败路径写入。
- 补两条测试：① `write_file` 写 `00_agent/diagnosis/rerun.json` 必须失败；② 模型构造新日志调用 `qflux_diagnose` 后 `rerun_gate("solve")` 仍必须阻断。

---

## 4 S1：重要问题

### S1-1 `run_command` 求解识别：相对路径脚本仍然漏检，README 仍称"没有旁路"

- 已覆盖：程序 basename、参数 token、内联命令文本标记、`mpiexec + qcore/qsolver/qflux` 组合、任意脚本正文标记（`src/tools/commands.rs:287-345`），闸门在 `:231-235` 统一接入 `solve_gate`。

```rust
let path = Path::new(token.trim_matches('"'));   // :333-336
if script_mentions_solver(path) { return true; }
```

- **缺口**：`Path::new(token)` 直接按 Agent 进程的当前目录解析，**没有拼命令自己的 `cwd`**（`cwd` 在 `:218-228` 已解析成绝对路径，但未传入检测）。模型最常见的写法 `write_file 03_project/solve_case.py` + `run_command {"program":"python","args":["03_project/solve_case.py"]}` 因此落到 `script_mentions_solver` 的 `path.metadata()` 失败分支直接 `return false`（`:291-293`），求解闸门被绕过。
- 其它仍可绕过的形态：UTF-16LE 脚本（`from_utf8_lossy` 后字符间夹 NUL，标记不命中，`:297-298`）、`powershell -EncodedCommand <base64>`、`importlib.import_module("qfx"+"PyApi")` 之类动态导入（任何静态扫描都无能为力）。这些说明"字符串特征扫描"只能降低概率，不能给出"没有旁路"的保证。
- `README.md:238` 仍然写"均先过预检与重跑额度，没有旁路"，`CHANGELOG-0.1.59.md:83` 也写"不再只认 `03_project/qflux_runs/*.py`"，与"相对路径即失效"的现状不符。
- **建议**：检测前把 token 按 `cwd` 解析（`cwd.join(token)` 再 `real_path`）；文档改为"尽力识别 + 明确声明 `run_command` 是受策略约束但非完全可控的逃生通道"，并给出 `qflux_run` 为唯一推荐入口。

### S1-2 官方示例与生成器仍产出被自家 Blocker 拒绝的配置

- r3 的失败关闭本身是对的，但**资产没跟着改**：`assets/skills/ceiling-fan-cfd/assets/qflux.setup.example.json:56-68` 仍然是 `fluid_stationary`（frame 0）与 `fluid_rotating`（frame 1）各声明一个 `Wall`。
- 结果是两条链路同时拒绝该示例：
  - 预检：新增 Blocker `R2_REFERENCE_FRAME_UNSUPPORTED`（`src/precheck.rs:494-517`），并新增测试明确断言示例必须被拦（`src/precheck/tests.rs:185-198`）；
  - 适配器：`prepared()` 抛 `ValueError`（`qflux_adapter.py:89-91`），`configure()` 不再有"跳过"分支（`:227-237`）。
- `solver.md` 仍写"配置见 `assets/qflux.setup.example.json`"（本轮只加了一句"同名跨区…被拒绝，待裁定"）。也就是说：**用户按官方示例走，必然被拦；A0 唯一的旋转双区案例在 V-1 之前完全不可用**，而示例仍是 `make_qflux_config.py` 的正常输出（本轮 DoD③ 实测通过，产物与示例逐字段一致）。
- 这不是"误伤单区"（单区/单 frame 不触发），而是"示例与闸门自相矛盾"的资产一致性问题。
- **建议**：二选一并写进口径——① 示例改成按区唯一壁面名（如 `Wall_stationary`/`Wall_rotating` 之外的、命名表内的可表达方案），生成器同步；② 明确把示例标注为"V-1 前不可用样本"，并在 `make_qflux_config.py` 产出后立即以 blocker 告知，不要让用户先拿到一份必被拒的 setup。

### S1-3 例外关闭后，双区网格可以没有内部交界面而通过预检

- r3 把"必须成对"改成"仅在例外启用时要求"（`gmsh_surfaces.py:34-39`），修掉了 r2 的"默认配置永远无法生成双区网格"。
- 但反面代价没有被闸门兜住：**例外关闭时，双区网格不要求任何内部交界面**，而预检 `R2_INTERFACE_UNPAIRED` 只在"一侧出现、另一侧缺失"时触发（`src/precheck.rs:452-476`），`interfaces: []` 的多区 setup 完全不报错；`R5_ZONE_COUNT` 只要求旋转算例有 ≥2 个网格区（`:684-696`）。于是"两个互不相连的网格区 + 转速"这一物理上无法耦合的算例可以过闸门进入求解。
- 这与 A1 的"缺少某类证据时如实降级、未评估不得判通过"冲突：多区无交界面属于**缺失关键证据**，当前既不是 blocker 也不是"未评估"，而是直接算通过。
- **建议**：多区 + 转速场景下，若 `interfaces` 为空且网格 `physical_groups` 中没有内部交界面名，输出 blocker（或至少 `R2_INTERFACE_UNPAIRED` 的多区变体），不要静默通过。

### S1-4 重跑额度只覆盖 solve，`partition`/`recombine`/`qflux_job` 没有额度

- `stage_key` 为 `mesh/geometry/post` 预留了归一（`src/diagnosis.rs:497-499`），但自动诊断只挂在 `qflux_run`/`qflux_validate` 上（`src/tools/mod.rs:484-493`），`run_mesh`/`run_geometry` 失败根本不生成诊断，这三个分支在自动路径上不可达。
- `qflux_run stage=partition/preprocess/recombine` 会生成诊断并记 `stage:"partition"` 等，但**只有 `solve_gate` 消费额度**（`src/precheck.rs:1251-1257`，四个调用点都传 `"solve"`），`partition` 等 key 没有任何闸门比对 → 分区/合并失败可以无限自动重试。
- `qflux_job` 的异步失败不生成诊断（r2 S2 残留），失败后 `clear` 也不会被调用。
- `README.md:239` 写"额度按归一后的真实阶段（solve/partition 等）约束"，会让读者以为 partition 也受约束，实际没有。
- **建议**：要么为 partition/preprocess/recombine 各加一个入口闸门（同一 `rerun_gate`，传对应阶段），要么把口径收窄为"额度只约束 solve"，并在 `stage_key` 中删掉不可达分支。

---

## 5 S2：次要问题与口径

| # | 位置 | 问题 | 建议 |
|---|---|---|---|
| S2-1 | `src/precheck.rs:84-90` vs `:652,828,839` | 新 code `R5_YPLUS_UNKNOWN`、`R6_CONSERVATION_EVIDENCE_UNKNOWN` 已产出，但**未加入 `known_codes()`**；`:1077` 的豁免登记会直接拒绝这两个 code | 同步 `known_codes()`，并加"每条 finding 的 code 必在名单内"的回归断言 |
| S2-2 | `src/precheck/tests.rs:161-168` | 只有网格、没有 setup 的案例仍 `gate.passed`（"mesh-only"被当作正常样本），R3/R4/R7/R8 全部未评估却显示通过 | 引入"未评估"状态，或把缺 setup 设为 blocker |
| S2-3 | `src/diagnosis.rs:137` | 关键词 `minSICN` 含大写，而匹配用 `to_lowercase()`（`:195`），该模式永不命中 | 关键词统一小写 |
| S2-4 | `src/diagnosis.rs:259-290` | 脱敏只处理 `@localhost`/`@127.`，通用 `host:port` 与纯主机名不覆盖；`sources.state` 仍原样保留任务状态中的路径 | 增加 `host:port` 与绝对路径规则，`sources.state` 落盘前脱敏 |
| S2-5 | `src/precheck.rs:1019-1066` | 豁免只按 code + 作用域 + 有效期，未绑定证据指纹/预检报告 id；模型可用 `qflux_precheck` 自建豁免，`operator` 取 OS 登录名 | 绑定 evidence 指纹或 precheck id；界面登记时标注来源 |
| S2-6 | `assets/skills/*/references/boundary-names.json:106` | `ambiguous_prefix` 仍在 JSON 声明，Rust/Python 都不读取（本轮 grep 确认无消费方） | 实现前缀规则，或删字段并收窄 `fan_case.py`/handoff 文档承诺 |
| S2-7 | `CHANGELOG-0.1.59.md:60` | 仍写 `self_test.py`"12 项通过"，实际 13 项（本轮实跑 13/13） | 改为 13 项 |
| S2-8 | `MODULE_MAP.md` | 行数已对齐（tools/mod 484、commands 451、precheck 1280、diagnosis 704、boundary_names 436、两个 tests 207/191 均实测一致），但**仍缺 `precheck/samples.rs`**，且文件末尾丢失换行（`\ No newline at end of file`） | 补模块行并恢复末尾换行 |
| S2-9 | `src/report.rs:159-165`、`src/diagnosis.rs:386` | 仍以"置信度 0.94"展示规则权重归一化值，工具输出与报告没有"非概率"标注（只有 CHANGELOG 说明） | 字段改名或加 `confidence_note` |
| S2-10 | `src/repro.rs` | 复现卡仍可能把绝对路径纳入哈希（r2 S2 未处理），当前仅靠 `card_only` 口径 | 统一做案例相对化后再哈希 |
| S2-11 | `src/tools/mod.rs:484` | 自动诊断只挂 `qflux_run`/`qflux_validate`；`qflux_job` 失败无诊断，job 成功后也不清额度 | job 成功/失败同样记录与清理 |
| S2-12 | `src/diagnosis.rs:649-668` | `looks_runtime` 关键词不含 `import error`/`modulenotfounderror`/`traceback` 等；解释器/ABI 类真实失败（`ModuleNotFoundError: qfxPyApi`）不生成诊断，也就没有额度 | 补充 Python/ABI 特征词 |
| S2-13 | `src/diagnosis.rs:477-482` | `control_dir()` 未 `real_path` 归一；若 `HOME`/`APPDATA` 本身是符号链接，Global 模式下 `starts_with` 可能不命中 | 与 `resolve_path` 一样先归一 |
| S2-14 | `src/diagnosis/tests.rs:179-205`、`src/bench.rs:265-289` | 新增"真实失败路径"测试实际**直接调用 `from_failure`**，没有经过 `tools::execute("qflux_run")` 的 dispatch 分支（`args["stage"]` 取值、`looks_runtime` 过滤、`policy` 排除都未覆盖）；bench 同样手工构造 `stage:"solve"` | 补一条 dispatch 级集成测试：真实工具失败 → 落盘 → 下一次 `solve_gate` 必须阻断 |

---

## 6 逐条回答本次复核重点

1. **S0-1 的 `stage_key` 是否覆盖所有真实失败路径？**
   `qflux_run`/`qflux_validate` → `solve` 已覆盖且闸门真正消费（这是 r2 S0-1 的真因，**已关闭**）。`partition` 归一为自身 key，但没有任何闸门比对（S1-4）；`mesh`/`geometry`/`post` 分支在自动路径不可达（`run_mesh` 不生成诊断）。集成测试**没有**走工具失败链路（S2-14），dispatch 里 `args["stage"]` 的实际取值无测试保护。
2. **S0-2 的申请目录是否完全脱离 `write_file` 可写范围？成功后是否清理？**
   申请目录本身**是**：守卫位于 `unrestricted()` 之前（Global 同样拦）、`write_files` 同函数、`real_path` 归一 `..`/符号链接/盘符写法。成功求解后 `clear()` 删除申请文件与状态，测试有断言。**但**闸门信任的 `rerun.json` 仍在案例内且可写，`qflux_diagnose` 也能重置额度，人机边界**未建立** → 判 S0 未关闭。
3. **S1-1 跨区壁面是否严格失败关闭？新阻断是否误伤单区？**
   严格失败关闭：适配器 `prepared()` 拒绝 + `configure()` 不再跳过 + `readback()` 无条件断言 + 预检 Blocker，四层一致。单区不误伤：只有"同名边界出现在两个不同 `frame`"才触发。**但**示例与生成器没有同步，导致官方示例必然被拦（S1-2）。
4. **S1-2 gmsh 分组与示例对账？**
   `groups_for()` 逻辑正确，默认只出 `Wall`，例外启用后才要求并校验内部交界面；Python 自测把分组结果与示例 `boundaries` 对账；DoD③（`make_qflux_config.py` → 示例）本轮实测逐字段一致。**但**例外关闭时不再要求交界面，形成 S1-3。
5. **S1-3 `run_command` 是否仍有 shell 包裹或编码变体旁路？**
   shell 包裹（`bash -c "mpiexec ... qcore"`）、`python -c` 内联、任意路径脚本正文（绝对路径）都已覆盖；**相对路径脚本**、UTF-16/`-EncodedCommand`、动态导入仍可绕过，README "没有旁路"的表述仍不成立。
6. **S1-4 Windows 测试兼容？**
   `python3` 硬编码已改为 `test_python()` 探测（`python.exe` → `python3` → `python`，并排除 `WindowsApps` 存根），Windows 主目标可用；无 Python 时仍 panic（无 skip），属于 S2。
7. **P1/P2 与文档**：
   已修：y+ 重复代码块删除（`src/precheck.rs:636-668` 只剩一份）、y+ 证据指针与判定同源（`return Some((value, pointer))`）、未知 y+ 与未知守恒证据分别以 `R5_YPLUS_UNKNOWN`/`R6_CONSERVATION_EVIDENCE_UNKNOWN` 明示、README/CHANGELOG 测试数对齐 385、MODULE_MAP 行数对齐。
   未修/新引入：两个新 code 未登记 `known_codes()`（不可豁免）、`minSICN` 大小写、`host:port` 脱敏、`ambiguous_prefix`、mesh-only 通过、豁免未绑定证据、job 无诊断、置信度口径、repro 绝对路径、CHANGELOG `self_test` 仍写 12、MODULE_MAP 缺 `samples.rs` 且末尾缺换行。

---

## 7 发布结论

**不可发布（1×S0 / 4×S1 / 14×S2）。**

r3 在 S0-1、S1-1、S1-2、S1-4 上是实质推进，值得肯定：阶段归一真正接进了闸门，跨区壁面从"静默跳过"变成"四层拒绝"，双区网格脚本从"永远不可用"变成"可按例外开关工作"，Windows 测试不再硬编码解释器。

但以下四项必须在发布前处理：

1. **（S0）把重跑额度状态移出模型可写范围**：`00_agent/diagnosis/rerun.json` 与"控制目录内的申请文件"位置不对称；同时禁止 `qflux_diagnose` 重置额度。否则 A2 的"必须由用户确认""同一失败最多一次"仍是一句文案。
2. **（S1）补 dispatch 级验证**：`tools::execute("qflux_run")` 真实失败 → 落盘 → 下一次 `solve_gate` 阻断；并加"伪造 rerun.json 必须无效"的反向测试。当前新增测试绕过了 dispatch，等于没测到修复点。
3. **（S1）修 `run_command` 相对路径漏检**（按 `cwd` 解析脚本），并把文档从"没有旁路"改成"尽力识别 + 推荐 `qflux_run`"。
4. **（S1）统一示例/生成器与 V-1 阻断口径**，并给"多区旋转必须有交界面"加闸门；顺手登记两个新 code、修 `self_test` 计数与 MODULE_MAP 收尾。

完成 1、2 后可再评；3、4 建议同批处理，否则即便 S0 关闭，"官方示例必被拦"和"相对路径旁路"仍会在真实使用中立即暴露。
