# v0.1.60（B1/B2/B3 + S2 收口）审核报告

- 审核对象：完整链终点树（分支 `review/v0160`，HEAD `f42af35`）
- 复现链：`5eacff1`（v0.1.57）→ `v0158-patches-r6` 14 个 → `v0159-patches-r8` 22 个 → `v0160-patches` 8 个；全部 `git am --3way` **无冲突**
- 校验：`v0160-patches` 与 `v0159-patches-r8` 的 `SHA256SUMS` **全部 OK**；r8 的 `0001~0021` 与 r7 补丁体 21/21 逐字节一致，故 r7 终点 + `0022` 与 r8 终点等价
- 增量：`git diff 0dccc4a HEAD` = 38 个文件，**+3662 / −100**（新增 `sweep.rs 516`、`compare.rs 448`、`templates.rs 481`、`textdecode.rs 171`、5 个模板资产、3 份 release 记录）
- 规格：`v0160-spec/{scope, task-cards, test-acceptance}.md`
- 结论：**不可发布（1×S0 / 4×S1 / 8×S2）**。B1/B2/B3 的契约层 DoD 基本达成、13 条 S2 按允许口径收口；但新增的 `qflux_sweep` 引入了**绕过路径校验**的读写入口，直接违反范围定稿 §5.7「路径与权限不回退」与任务单总则「不绕过路径校验」。

---

## 1 S0：新增工具绕过路径校验（可读案例外任意 JSON）

**位置**：`src/sweep.rs:199-204`（`base_setup`）、`src/sweep.rs:55-57` + `:283-288`（`load`/`state_path`）

```rust
fn base_setup(root: &Path, args: &Value) -> Result<Value> {
    if let Some(path) = args["base_setup"].as_str().filter(|value| !value.trim().is_empty()) {
        let path = root.join(path);              // ← 直接拼接，无 resolve_path / 无越界判定
        let bytes = std::fs::read(&path)…?;
        return serde_json::from_slice(&bytes)…;
    }
```

```rust
pub fn load(root: &Path, id: &str) -> Result<Sweep> {
    let id = if id.trim().is_empty() { latest_id(root)? } else { id.trim().to_string() };  // ← 未过 safe_name
    let path = state_path(root, &id);            // dir(root)/<id>/sweep.json
```

**可利用链**：`qflux_sweep {"action":"plan","base_setup":"../../../../Users/<user>/AppData/Roaming/QFluxAgent/config.json", …}` → `plan()` 把解析出的整份 JSON 写入 `00_agent/sweeps/<id>/runs/<case>/setup.json`（`:240-247`），随后模型 `read_file` 该文件即可拿到案例外的 JSON 内容。`sweep_id` 同理可指到案例外读取（`qflux_compare` 复用同一 `load`）。

**为什么是 S0**：
1. 范围定稿 §5.7 把「路径与权限不回退」列为发布出口条件；任务单总则写明「不绕过路径校验」。
2. 仓库已有现成的正确做法（`templates::tool` 的 `import` 用 `paths::resolve_path(ctx, path)`，`src/templates.rs:347`），`sweep` 却没有用，属明确回退而非新设计取舍。
3. 后果是**跨案例读取**：不需要用户显式授权，模型单步即可把案例外 JSON 搬进案例并读取。

**修复建议**：`base_setup` 改用 `resolve_path(ctx, …)` 并拒绝落在案例外；`sweep_id` 一律 `safe_name()` 校验（`plan` 生成的 id 形如 `SW-<unique>`，加前缀校验即可），`compare` 同源生效。补两条测试：`../` 越界读必须报错、`sweep_id` 含 `/` 或 `..` 必须报错。

---

## 2 S1：重要问题（4 条）

### S1-1 B1「断点续跑」只在批末落盘，批内中断会重跑已完成的 run

- `run()` 在循环内只改内存状态，**整个批次结束才 `save(root, &sweep)`**（`src/sweep.rs:319-374`，全函数仅 `:374` 一次落盘，循环内无 `save`）。
- 因此进程被杀/断电时，`sweep.json` 仍把本轮已完成的 run 记为 `pending`；再次 `resume` 会**全部重跑**，与 B1 DoD「中断后续跑，已完成 run 不重复执行」不符。
- 现有测试 `three_runs_isolate_failures_and_resume_without_rerun`（`:461-503`）是**手工把状态改成 `running` 再调 `run()`**，验证的是"已保存状态"的续跑，没有覆盖批内中断。
- 建议：每完成一个 run 立即 `save`（或写 `runs/<name>/status.json`），并把测试改成"执行到第 2 个 run 时中断 → 续跑只跑第 3 个"。

### S1-2 B1 真实模式：无许可证探测，恒 `not_started`，理由文案不可核验

```rust
if !mock {
    run.status = "not_started".into();
    run.reason = if cfg.qflux.root.trim().is_empty() {
        "未配置 QFLUX 安装目录，未启动求解".into()
    } else {
        "未检测到可用许可证（D-1），真实扫描未启动".into()   // 没有任何探测
    };
    continue;
}
```

- 代码里**没有**任何许可证探测分支：只要 `mode=real`，无论是否配置 QFLUX、是否有可用许可证，一律 `not_started`，并且当 `qflux.root` 已配置时直接断言"未检测到可用许可证"。
- 工具描述对模型宣称「真实模式在缺少许可证时标记 not_started」（`src/tools/mod.rs` 的 `qflux_sweep` description），暗示"有许可证就会跑"；实际永远不会跑。范围定稿 §6 明确禁止「把真实 QFLUX 未验证项包装成已验收能力」。
- B1 的 DoD 本身写作"mock/契约层；真实层按 D-1"，所以**不算 DoD 未达**，但属于"语义误导"：应向用户/模型明确区分「真实扫描未实现（BLOCKED）」与「许可证不足」，而不是给出不可核验的许可证结论。
- 建议：`mode=real` 且未实现时统一返回 `not_started` + reason「真实扫描引擎未接入（D-1/未实现）」，并在 `v0.1.60-status.json` 的 B1 证据里显式写明"真实层未实现"。

### S1-3 模板引用状态与模板库落在模型可写目录，版本锁定可被直接改写

- 引用记录：`00_agent/templates/applied.json`（`src/templates.rs:122-131`）；模板库：`00_agent/templates/library/`（`:92-108`）。两者都在案例目录内，`write_file` 可写（`src/tools/common/paths.rs` 仅排除控制目录与安装目录）。
- 后果：模型可绕过 `apply()` 的"同一 kind 只保留一条"（`:141`）与 `import()` 的"同版本不得覆盖"（`:197-199`），直接写 `applied.json` 改引用版本、或覆盖 `library/*.json` 改检查项阈值，使 R9 偏差形同虚设；B3 DoD「历史案例不被新版本静默改写」只在"程序自身行为"层面成立，模型侧没有边界。
- 这与 v0.1.59 把重跑额度/申请移出案例目录的结论相矛盾（同一类教训）。
- 建议：把 `applied.json` 与 `library/` 移到 `control_dir()`（与 `rerun-requests` 同构），或在 `resolve_write_path` 中拒绝 `00_agent/templates/**`。

### S1-4 预检误报从 0/10 退化为 1/10，并作为 measured 基线写入

- `bench-v0.1.60.json`：`precheck_false_positive = 1/10`（v0.1.59 为 **0/10**），阈值 `<=10%` 恰好兜住。
- 根因：S2-11 把"缺 setup"改成阻断（`R0_SETUP_MISSING`），但 `normal_samples()` 里仍保留 `("mesh-only", base_mesh, None, None)`（`src/precheck/samples.rs:187`），于是这个"正常样本"必然出 blocker。
- 结果：规则与样本集不自洽 —— 要么 mesh-only 不算正常样本（应移到 10 个缺陷样本，recall 变 21/21、FP 回到 0/10），要么规则判错。当前提交把矛盾计入基线。
- 建议：把 mesh-only 从 `normal_samples` 移到 `defect_samples` 并断言 `R0_SETUP_MISSING`，恢复 0/10；若坚持保留在正常集，则需在 CHANGELOG 说明这条误报是"预期的阻断"。

---

## 3 S2：次要问题（8 条）

| # | 位置 | 问题 | 建议 |
|---|---|---|---|
| S2-1 | `src/compare.rs:83` | `acceptance` 对 `finished` 一律填 `"passed"`，没有任何判据；mock 合成数值直接显示"验收通过"，与"验收状态"列语义不符 | 改为 `"finished"` 或引入阈值判定，并在报告注明"契约层无验收判据" |
| S2-2 | `src/compare.rs:105-114` | "输入差异"用 `repro_hash` 判定，而该哈希覆盖 `result.residual/metrics/history`（`src/sweep.rs:299-313`）→ 不同参数的 run **必然**被标为输入差异，分类错误 | 复现卡拆出 `input_hash`（仅 params+base_sha），差异检查用该字段 |
| S2-3 | `src/compare.rs:117,123` | 差异判定用 `> f64::EPSILON`，浮点噪声也会生成 result 条目 | 引入相对/绝对容差（如 1e-12 相对 + 1e-9 绝对） |
| S2-4 | `src/sweep.rs:158-173` | CSV 按 `,` 直接切分，不支持引号转义；虽当前值域是数值，含逗号即错列 | 用简单状态机或声明"不支持引号" |
| S2-5 | `src/sweep.rs:271` | `latest.json` 用 `std::fs::write` 非原子写，中断可能留下半文件（`sweep.json` 用的是 `write_json`） | 统一改用 `run_store::write_json` |
| S2-6 | B1 DoD「每 run 独立目录、日志、**状态**与复现卡」 | run 目录只有 `setup.json`/`log.txt`/`repro.json`，状态只存在于 `sweep.json`，无 per-run 状态文件 | 每 run 落 `status.json`（与 S1-1 一并解决） |
| S2-7 | `validation/release/S2-05/06-blocked.json` | `owner` 写「测试 / 产品（…责任人待指派）」，是角色占位而非实名责任人；范围定稿 §3.1 要求「必须有责任人」 | 填实名或明确"待指派"为产品确认项并写入发布记录 |
| S2-8 | `src/templates.rs:281-284` | 偏差证据指针 `#/{kind}/{version}` 缺模板 id，同 kind 多 id 时定位不唯一 | 改为 `#/{kind}/{id}@{version}` |

**已核对无误的边界**：`templates::import` 走 `resolve_path` ✔；`compare::export` 落 `04_results/reports/` ✔；`compare` HTML 自包含（测试断言无 `http(s)://`）✔；`sweep`/`compare`/`templates` 的写路径都在案例 `00_agent` 或 `04_results` 内 ✔（除 S0 的 `base_setup`/`sweep_id`）。

---

## 4 B1/B2/B3 DoD 对照

| 任务 | DoD 项 | 结论 | 证据 |
|---|---|---|---|
| B1 | 3 工况端到端（mock/契约层）+ 每 run 复现卡 | **通过** | `sweep.rs` 3 单测；`bench-extension` 的 `sweep:mapping`/`sweep:runs`/`sweep:license` 全 passed |
| B1 | 参数映射合法/非法样本 | **通过** | 白名单 `param_pointer` + `validate_param`；6/6 用例 |
| B1 | 注入单 run 失败、其他完成 | **通过** | `fail_case` 注入 + `continue` 隔离；测试断言 2 finished / 1 failed |
| B1 | 中断后续跑不重复 | **不通过（S1-1）** | 只在批末落盘，测试是手工造状态 |
| B1 | 许可不足 `not_started` 不假失败 | **通过（语义有瑕，S1-2）** | 3/3 not_started、0 failed |
| B2 | 对比表 + 曲线 + delta | **通过** | `build`/`curve_svg`/`html`/`to_csv`；delta = 当前 − baseline，`note` 明示 |
| B2 | 字段与 run 报告/复现卡一致 | **通过** | 单一数据源 `sweep.json`，未二次计算 |
| B2 | 设置差异定位到字段 | **通过** | 逐 key 比较 `params`；但"输入/结果"分类有瑕（S2-2/3） |
| B2 | 离线导出可核对 | **通过** | HTML/CSV 落 `04_results/reports`，自包含 |
| B3 | 5 类模板最小样例 | **通过** | `assets/templates/*.json` 5 个 + `BUILTINS` |
| B3 | 版本可追溯、历史不被静默改写 | **部分（S1-3）** | 程序侧精确版本匹配、缺失只告警不回退 ✔；模型可改 `applied.json` ✘ |
| B3 | 预检引用模板并给出偏差 | **通过** | `template_rule` 接入预检，severity 映射到 Blocker/Warning（`precheck.rs:344-370`） |
| B3 | 导入/导出可用、来源版本可见 | **通过** | `import`/`export` + `resolve_path` 边界 |

---

## 5 S2-01~S2-13 收口核对

| ID | 声明 | 实测 | 判定 |
|---|---|---|---|
| S2-01 | PASS | `commands.rs:380-383` 已覆盖 `-e/-en/-enc/-enco/-encodedcommand`；脚本正文走 `textdecode::decode` | **PASS** |
| S2-02 | PASS | `R2_LEGACY_BOUNDARY_NAME` 为 Warning，`if_rotor_*` 按交界面别名只读兼容（`precheck.rs:484-490,616`） | **PASS** |
| S2-03 | PASS | `Request.root` 加 `#[serde(default)]`（`solver_job.rs:22-26`） | **PASS** |
| S2-04 | PASS | `interface_missing_samples_are_reproducible`（3 缺失 + 3 正常） | **PASS** |
| S2-05 | BLOCKED | `S2-05-blocked.json` 有原因/证据/下一步/复核条件；12 条 real not_run | **BLOCKED 合规**（责任人待指派，S2-7） |
| S2-06 | BLOCKED | `S2-06-blocked.json` 同上，例外默认关闭 | **BLOCKED 合规** |
| S2-07 | PASS | 诊断记录 reason/evidence/precheck_id/operator/time，`audit_export` 输出 JSONL（`diagnosis.rs:728-737,894`） | **PASS** |
| S2-08 | PASS | 关键词匹配时 `keyword.to_lowercase()`（`diagnosis.rs:395-400`） | **PASS** |
| S2-09 | PASS | 路径/安装路径/URL 凭证/邮箱/IPv4/IPv6/`KEY=VALUE`/API Key/JWT 分段脱敏（`diagnosis.rs:247-322`） | **PASS** |
| S2-10 | PASS | `Waiver{precheck_id,evidence}`，登记时取 `latest.id` 与 finding 证据，缺报告/缺证据直接拒绝（`precheck.rs:1205-1230`） | **PASS** |
| S2-11 | PASS | `missing_setup_degrades_to_mesh_only` 改为断言 `!gate.passed` + `R0_SETUP_MISSING` | **PASS**（引入 S1-4 误报回归） |
| S2-12 | PASS | `textdecode::decode` 覆盖 UTF-8 BOM / UTF-16 BOM / 无 BOM 探测 / GBK 回退 | **PASS** |
| S2-13 | PASS | `read_tail` 按字节定位、越界与截断有测试 | **PASS** |

> 结论：13 条按规格口径收口成立（11 PASS + 2 BLOCKED），未发现把 `not_run` 写成 PASS 的情况。

---

## 6 工具数与文档口径

| 检查项 | 实测 |
|---|---|
| 工具数 | `tools::defs()` 中 `name:` 计数 **27**（24+3：`qflux_sweep`/`qflux_compare`/`qflux_template`）✔ |
| dispatch 与直通 | 三个新工具均接入 `dispatch`；`builtin.json` 直通清单已补（补丁 0007）✔ |
| 文档 | README「27 个工具」、MODULE_MAP「27 个」、CHANGELOG-0.1.60 一致 ✔ |
| 版本号 | `README.md:8-12` 与 `CHANGELOG-0.1.60.md` 均为 v0.1.60 ✔ |
| Bench | 基线 12 条 `gate.mock_passed 12/12`、`recall 20/20`、`real_chain not_run(12)`；扩展集 5 条全 passed ✔；误报 1/10（见 S1-4） |

---

## 7 发布结论

**不可发布**，需先修 1 条 S0：

1. **（S0）`qflux_sweep` 的 `base_setup` 与 `sweep_id` 必须走路径校验**（`resolve_path` + `safe_name`），否则新增工具成为案例外 JSON 的读取通道，直接违反 v0.1.60 自己的出口条款 §5.7 与任务单「不绕过路径校验」。修复量很小（两处校验 + 两条测试），修完即可再评。

建议同批处理 4 条 S1（都指向"能力宣称与实现不一致"，属本版主题的可信度问题）：

2. B1 断点续跑改为逐 run 落盘（并补真实中断测试）；
3. B1 真实模式文案改为"真实扫描未接入"，或在 `v0.1.60-status.json` 里把 B1 真实层明确标 BLOCKED；
4. 模板引用/模板库移出模型可写范围（或在写路径层拒绝 `00_agent/templates/**`）；
5. 把 mesh-only 从正常样本移到缺陷样本，恢复预检误报 0/10。

S2 的 8 条不阻塞发布，其中 S2-1（`acceptance` 恒为 passed）与 S2-2（用覆盖结果的哈希当"输入差异"）直接影响 B2「对比数值可核对」的可信度，建议与 S1 一并处理。
