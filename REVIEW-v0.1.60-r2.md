# v0.1.60（B1/B2/B3 + S2 收口）r2 复审报告

- 审核对象：`v0160-patches` 现 11 个补丁后的终点树（分支 `review/v0160r2`，HEAD `d48c6b2`）
- 复现：`5eacff1` → v0158-r6（14）→ v0159-r8（22）→ v0160 `0001~0008`（上一轮已验）→ 本轮 `0009~0011`，`git am --3way` **无冲突**；`sha256sum -c SHA256SUMS` **11/11 OK**
- 增量：`git diff ab8d7d1 HEAD` = 19 个文件，+349 / −125
- 结论：**可发布（S0 = 0 / S1 = 0 / S2 = 7）**。上一轮 1×S0、4×S1、8×S2 全部实质关闭；剩余 7 条 S2 为口径与可追溯性细化，其中 2 条（工具 Schema 文案、MODULE_MAP 行数）建议发版前顺手修。

---

## 1 S0 复核：路径穿越 —— **已关闭**

| 修复点 | 证据 | 判定 |
|---|---|---|
| `base_setup` 强制留在案例内 | 新增 `resolve_case_path()`：`real_path` 归一后 `starts_with(案例根)`，否则 `bail!("路径越界…")`（`src/tools/common/paths.rs:98-109`）；`sweep.rs:212` 改用它 | **关闭** |
| 双保险 | `tool()` 入口先按工具策略 `resolve_path(ctx, raw)` 再交给 `plan` 做案例内二次包含校验（`sweep.rs:466-472`）；Global 模式下 `resolve_path` 放行、`resolve_case_path` 仍会拦住 | **关闭** |
| `sweep_id` 白名单 | 新增 `safe_id()`（长度 ≤128、仅字母数字 `-` `_`），`load()` 在拼路径前校验（`sweep.rs:75-82,306-310`）；`latest_id()` 的返回值同样经 `load` 校验 | **关闭** |
| 越界用例 | `base_setup_cannot_escape_case`（`sweep.rs` 尾部）用 `../secret-*.setup.json` 断言失败；`compare::sweep_id_cannot_escape_case` 断言 `../../etc`、`..` 均报错 | **关闭** |

结论：新增工具不再具备"把案例外 JSON 搬进案例再读取"的通道，读路径与写路径都回到案例内。

---

## 2 S1 复核：四条全部关闭

### 2.1 S1-1 逐 run 落盘与真实中断 —— **已关闭**

- 新增 `persist_run()`：每个 run 状态变化即写 `runs/<name>/status.json` 并 `save(sweep)`（`src/sweep.rs:347-354`），`running`/`failed`/`finished`/`not_started` 四个分支都调用（`:390-392`、`:396-399`、`:427`）。
- 新增 `run_until(..., limit)` 作为可测的中断注入点（`:356-375`），测试用 `Some(1)` 模拟"只处理 1 个 run 就被打断"，再次 `run` 时不重复已完成 run（`:600`）——不再依赖手工改 state.json。
- 残留（S2）：仍是进程内 `limit` 模拟，未做真实 kill；但每 run 已落盘，最坏只重跑 1 个 run。

### 2.2 S1-2 真实模式文案 —— **已关闭（Schema 文案残留，S2-1）**

- 代码：`not_started` 的理由统一为「真实扫描未接入许可证/并发探测，需人工确认许可证后运行（D-1）」，不再按 `qflux.root` 是否有值给出"未检测到可用许可证"的断言（`sweep.rs:386-391`）；模块头部注释同步（`:1-4`）。
- 测试：`missing_license_marks_not_started` 增断言 `reason.contains("未接入许可证")`。
- 残留：`qflux_sweep` 的工具描述仍写「真实模式在缺少许可证时标记 not_started」（`src/tools/mod.rs:224`），与实现不一致 —— 见 S2-1。

### 2.3 S1-3 模板控制面 —— **已关闭**

- `templates::dir()` 改为 `control_root()/case_key(root)`：生产为 `Config::path().parent()/template-control/<sha256(案例路径)[..32]>`，与 `rerun-requests` 同构，**在案例外**（`src/templates.rs:82-105`）。
- `library/`（导入库）与 `applied.json`（版本固定）同在该控制目录；`write_file` 的案例内白名单不覆盖它，模型无法再伪造引用或覆盖检查项。
- 导出改为案例内 `04_results/templates/export/`（`templates.rs:228-231`），属输出物、不参与校验。
- 代码内已无 `00_agent/templates` 残留引用（全仓 grep 仅命中上一轮审核报告）。

### 2.4 S1-4 mesh-only 与误报 —— **已关闭**

- `normal_samples()` 移除 `("mesh-only", base_mesh, None, None)`；`defect_samples()` 以 `("missing-setup", setup=Null)` 覆盖 `R0_SETUP_MISSING`（`precheck/samples.rs:131-137`）。
- Bench 实测：`precheck_false_positive` 回到 **0/10**、`precheck_recall 20/20`、`gate.mock_passed 12/12`、24 个 case 无重名。
- 附带修好 `latest_setup()`：残缺/`null` 的 setup 视为不存在，不会被当成"有设置"而降级（`precheck.rs:209-219`）。

---

## 3 S2 复核：8 条全部关闭（新增 7 条遗留细化）

| r1 编号 | 修复 | 判定 |
|---|---|---|
| S2-1 `acceptance` 恒 passed | mock 结论改为 `mock_only`，仅非 mock 且 finished 才 `passed`（`compare.rs:83-90`），并加测试断言全部行 `mock_only` | **关闭** |
| S2-2 输入差异用含结果的哈希 | 新增 `Run.input_sha`（仅 base_sha+mode+params+setup，`sweep.rs:259-268`），对比改用 `input_sha`（`compare.rs:112-121`） | **关闭** |
| S2-3 `f64::EPSILON` | 新增 `differs()` 相对容差 `1e-9 * max(|a|,|b|,1.0)`（`compare.rs:150-153`）+ 3 条用例 | **关闭** |
| S2-4 CSV 不转义 | 新增 `csv_cell()`：含 `, " \n \r` 或首尾空格时加引号并双写引号（`compare.rs:156-166`）+ 用例 | **关闭** |
| S2-5 `latest.json` 非原子 | 改用 `run_store::write_json`（`sweep.rs:290`） | **关闭** |
| S2-6 缺 per-run 状态 | 新增 `runs/<name>/status.json`（与 S1-1 同一处落盘） | **关闭** |
| S2-7 BLOCKED 责任人 | `owner` 由"待指派"改为「测试组（许可证与 CI 环境执行）；产品负责人升级复核」等（S2-05/06/Windows 三份） | **关闭**（仍非实名，见 S2-7） |
| S2-8 R9 指针缺 id | 证据改为 `templates/applied.json#/{kind}/{id}@{version}`（`templates.rs:306`）；版本缺失告警也补了 `#/{name}`（`precheck.rs:360`） | **关闭**（路径可解析性见 S2-3） |

---

## 4 剩余 S2（7 条，均不阻塞发布）

| # | 位置 | 问题 | 建议 |
|---|---|---|---|
| S2-1 | `src/tools/mod.rs:224` | `qflux_sweep` 描述仍写"真实模式在缺少许可证时标记 not_started"，与实现「未接入许可证/并发探测」矛盾，且这是**模型可见**的唯一口径 | 改成"真实模式尚未接入，统一 not_started 需人工确认" |
| S2-2 | `MODULE_MAP.md:112-114` | 三个行数与实测都不符：`sweep.rs` 写 616（非空 588 / 总 621）、`compare.rs` 写 497（非空 474 / 总 497）、`templates.rs` 写 515（非空 486 / 总 520）；表头是"非空行"，实际混用了总行数与旧值 | 统一按非空行重算三处，或把表头改为"总行"并全部重算 |
| S2-3 | `src/templates.rs:306`、`src/precheck.rs:360` | 证据指针写 `templates/applied.json#/…`，但该文件已移到**应用控制目录**，案例内不存在这个相对路径，人工核对时无法定位 | 写成"控制目录 + 案例键 + applied.json#…"，或在预检报告里给出可复制的绝对路径摘要 |
| S2-4 | `src/templates.rs:86-105` | `control_root()` 在 `#[cfg(test)]` 下返回固定临时目录，与生产路径不同；"模型不可写"这一属性**没有测试覆盖** | 补一条：`write_file` 指向 `template-control/.../applied.json` 必须失败（受限于案例白名单） |
| S2-5 | `src/sweep.rs:38-40`、`src/compare.rs:112` | 旧扫描记录无 `input_sha`（serde default 空串），与同样空串比较 → 旧数据的"输入差异"静默消失 | 空值时回退到 `repro_hash` 并标注"旧记录"，或在 `load` 时补算 |
| S2-6 | `src/precheck/samples.rs` `normal_samples()` | 正常样本名称不唯一（至少 3 条同为 `valid-variant`），误报定位与报告可读性受影响；Bench 用编号命名才未暴露重名 | 给每个变体独立名字（如 `valid-variant-cores16` / `valid-variant-static`） |
| S2-7 | `validation/release/*.json` | `owner` 仍是组织/角色（"测试组…；产品负责人升级复核"），范围定稿 §3.1 要求"责任人"；CHANGELOG 写"责任人填实"略过头 | 填实名或明确记录"责任人指派中"为产品确认项 |

---

## 5 回归与口径核对

| 项 | 实测 |
|---|---|
| 补丁链 | 11 个补丁 SHA 全 OK；`0009~0011` 无冲突 |
| 测试计数 | 静态 `#[test]` **442**（v0.1.59 412，本版 +30）；文档 **425 passed / 0 failed / 3 ignored**（395+30）；差值 17 与历史一致 |
| Bench 基线 | `gate.mock_passed 12/12`、`precheck_recall 20/20`、`precheck_false_positive **0/10**`、`diagnosis_top3 20/20`、`report_generated 20/20`、`real_chain not_run(12)`；扩展集 5 条（`sweep:mapping`/`sweep:runs`/`sweep:license`/`compare:diffs`/`template:kinds`）全 passed |
| 状态表 | B1/B2/B3 = PASS（证据已改为"逐 run 落盘可续跑""mock_only"）；S2-05/06 = BLOCKED；P1 顺延 v0.1.61 |
| 工具数 | 仍 27 个；README/MODULE_MAP/CHANGELOG 一致 |
| 兼容 | 未新增工程/网格/结果外发；模板控制面、扫描控制指针均在案例外或 `04_results` 内；`write_file` 路径策略未被放宽 |

---

## 6 发布结论

**可发布。**

- 上一轮唯一的 S0（新工具路径穿越）已在两处入口同时收口并有越界用例；4 条 S1（断点续跑、真实模式文案、模板控制面、mesh-only 误报）均实质修复，Bench 误报回到 0/10。
- 8 条 S2 全部按建议落地，且大多附带测试（`differs`、`csv_cell`、`mock_only`、双越界用例）。
- 剩余 7 条 S2 属口径与可追溯性细化，不影响 P0 DoD 与 S2 收口结论；建议发版前顺手修 S2-1（模型可见文案）与 S2-2（MODULE_MAP 行数），其余随 v0.1.61 处理。

至此 v0.1.60 从"不可发布"到"可发布"闭环完成：B1/B2/B3 契约层 DoD 达成，13 条 S2 按规格口径收口（11 PASS + 2 BLOCKED 有证据与下一步），安全出口条款 §5.7 恢复满足。
