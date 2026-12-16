# v0.1.59 P0（A0–A5）r6 增量终审报告

- 审核对象：`v0159-patches-r6/0001~0019` 按序应用后的终点树（分支 `review/r6`，HEAD `c0d6162`）
- 复现路径：`5eacff1` → `v0158-patches-r6`（14）→ `v0159-patches-r5 0001~0017`（上一轮已验证）→ `v0159-patches-r6 0018~0019`（本轮实测无冲突）
- 等价性：r6 目录的 `0001~0017` 与 r5 **逐字节一致**（仅补丁头序号不同），故在 r5 终点续打 `0018~0019` 与完整 19 补丁链等价
- 增量范围：`git diff ac97c6f HEAD` = 9 个文件，+135 / −24（`0018` 代码、`0019` 口径与待办）
- 结论：**S0 = 0，S1 = 0，可发布**。三个关注点全部按承诺落地，无回归；剩余 6 条 S2 中 4 条已在 CHANGELOG 的 v0.1.60 待办显式登记。

---

## 1 逐条核验

### 1.1 后台 `record_failure` 的日志来源与截断 —— **通过（1 条 S2）**

```rust
// src/solver_job.rs:903-916
for name in ["stdout.log", "stderr.log", "timeline.txt", "worker.log"] {
    let Ok(text) = std::fs::read_to_string(dir.join(name)) else { continue };
    let tail = text.chars().rev().take(8000).collect::<String>().chars().rev().collect::<String>();
    log.push_str("\n--- "); log.push_str(name); log.push_str(" ---\n"); log.push_str(&tail);
}
if crate::diagnosis::looks_runtime(&log) { let _ = crate::diagnosis::from_failure(root, "solve", &log); }
```

- **字符截断安全**：`chars().rev().take(8000)` 双重反转按 Unicode 标量取值，中英混排、CJK 日志都不会切在字节边界上（不会 panic，也不会产生替换字符）。
- **日志来源**：已覆盖 solver 的 `stdout.log`/`stderr.log`、监控 `timeline.txt` 与 worker 自身 stderr，纯 `state.error` 不再是唯一依据 —— r5 的"常见失败落到未知类别"已解决，新增 `background_failure_reads_solver_logs`（`:1749`）验证。
- **S2-1（新）**：这是"保留尾部"而不是"只读尾部"——`read_to_string` 先把整文件读进内存，长算例的 `stdout.log` 可能达数十 MB；且 `read_to_string` 遇到非 UTF-8（中文 Windows 下 GBK 输出）会返回 `Err` 被 `continue` **整份跳过**。建议改为按字节 seek 到文件末尾读 64KB 再 `from_utf8_lossy`，并登记到 v0.1.60。

### 1.2 取消不写诊断、不占额度、状态不被覆盖 —— **通过**

```rust
// src/solver_job.rs:886-900
fn mark_worker_error(state: &mut Value, error: &str) {
    if !matches!(state["state"].as_str(), Some("cancelled" | "timed_out")) {
        state["state"] = if state["pid"].is_number() && state["exit"].is_null() { json!("unknown") } else { json!("failed") };
    }
    state["error"] = json!(error);
}
fn should_record(state: &Value) -> bool { matches!(state["state"].as_str(), Some("failed" | "timed_out")) }
```

- r5 的隐患（worker 收口把 `cancelled` 覆写成 `failed`）已修：`mark_worker_error` 显式保留 `cancelled`/`timed_out`，只补 `error` 与 `ended` 字段，**状态本身不被覆盖**。
- `record_failure` 的触发条件是 `result.is_err() && should_record(&s)`，取消态既不为 `failed` 也不为 `timed_out` → **不写诊断、不占额度**；`stop()` 仍先杀监督进程再写 `cancelled`（`:347-349`、`:411-421`），两层保护一致。
- 新增 `cancelled_job_does_not_record_quota`（`:1732`）覆盖该断言。
- 失败侧仍走 `from_failure(root, "solve")`，与 `qflux_job start` 的 `solve_gate` 同签名，下一次启动即阻断；`timed_out` 计入额度与 r5 口径一致。

### 1.3 `source_cgns` 相对路径 —— **通过（1 条 S2）**

```rust
// src/precheck.rs
let mesh_file = facts.root.join(source_cgns);   // 相对路径按案例根解析，绝对路径 join 后保持不变
```

- 新增 `Facts.root`，`R8_SOURCE_MESH_MISSING` 不再依赖进程 CWD；旧的 `setup_path_dir` 已彻底删除（全仓无残留引用，precheck.rs 1,330 → 1,323 行与之吻合）。
- **绝对路径不回归**：`PathBuf::join` 遇到绝对路径直接替换，示例与 `make_qflux_config.py`（`Path(mesh).resolve()`）产出的都是绝对路径，行为不变。
- 新增相对路径用例（`src/precheck/tests.rs:225-241`，`03_project/source.cgns` 命中），与原先 `02_mesh/missing.cgns` 的缺失用例互补。
- **S2-2（新）**：语义从"相对 setup 文件所在目录"收紧为"相对案例根"。手写 setup 若把 `source_cgns` 写成相对 `03_project/` 的名字，会由原来的命中变成 `R8_SOURCE_MESH_MISSING` 阻断；CHANGELOG 只写了"按案例根解析"，未提示这一行为变化。建议在 CHANGELOG 补一句迁移提示。

### 1.4 文档口径：2 条告警与 7 个侧面 —— **通过（1 条不可实测）**

- **7 个规范侧面**：`fan-example.md` 的清单为 `inlet`、`outlet`、`interface_inlet_stationary`/`interface_inlet_rotating`、`interface_outlet_stationary`/`interface_outlet_rotating`、`Wall` = **7 个**，与 `mesh_fan_gmsh.py` 的 `required`（3 个非交界面 patch + 4 个交界面名）一致；原文"共 8 个侧面""v0.1.59 起为 8 个"与同一句里列出的 7 个名字自相矛盾，本轮统一改为 7，并把"12 个侧面"的沿革写法修正为"含 4 个交界面侧面"，三处（边界集、脚本清单、验证基准）同步。
- **2 条告警**：`looks_like_solver` 改为 `#[cfg(test)]`（`src/tools/commands.rs`），生产构建不再有该 wrapper 的 `dead_code` 告警，Linux 侧回到"2 条既有 dead_code"的口径。全仓确认无生产调用方（仅 `commands/tests.rs` 使用），二进制 crate 无 `tests/` 目录与 `lib.rs`，`cfg(test)` 不会造成集成测试失联。**该条无法在本沙箱构建验证**（无 `cargo/rustc`），但与代码结构和 r4 CHANGELOG 的"Linux 2 条既有 dead_code"自洽。
- CHANGELOG 的测试计数同步为 **394 passed / 0 failed / 3 ignored**，与静态 `#[test]` 411 - 17（历史固定差值，条件编译用例）一致；README 同步 394。

---

## 2 回归检查

| 检查项 | 结果 |
|---|---|
| MODULE_MAP 行数 | `commands.rs 519`、`solver_job.rs 1,696`、`precheck.rs 1,323`、`precheck/tests.rs 241`、总计 `44,319` —— **逐项实测一致** |
| 静态测试 | `#[test]` **411**（r5 408，+3 与本轮新增用例一致），`#[ignore]` 3 |
| `self_test.py` | **14/14 通过**（本轮未改技能脚本，计数不变） |
| 技能 Python | 20 个脚本 `py_compile` 全通过 |
| Bench 基线 | `bench-v0.1.59.json` 仅 `generated_at` 与 case `hash` 变化，`precheck_recall 20/20`、`false_positive 0/10`、`gate 12/12`、24 个 case 结构不变 |
| 预检样本 | `base_mesh()` 含双区 dim-3 + `interface_*` dim-2，新规则不误伤 20/10 样本；`normal_samples` 三区无 `fluid_stationary`，不触发 |
| 移除代码 | `setup_path_dir` 无残留引用；`Facts` 新字段仅一处构造 |

**Rust 未实跑**：本沙箱无 `cargo/rustc`，`cargo test`/`--bench` 均为静态核对与既有产物比对。

---

## 3 S2 清单

| # | 位置 | 问题 | 状态 |
|---|---|---|---|
| S2-1 | `src/solver_job.rs:906-910` | 日志是"保留尾部"而非"只读尾部"：整文件读入内存（大 `stdout.log` 有峰值），非 UTF-8（GBK）文件被整份跳过 | 新，建议 v0.1.60 |
| S2-2 | `src/precheck.rs` R8 | `source_cgns` 相对路径语义由"相对 setup 目录"收紧为"相对案例根"，未在 CHANGELOG 提示旧案例可能新增 `R8_SOURCE_MESH_MISSING` | 新，建议补一句 |
| S2-3 | `CHANGELOG-0.1.59.md` | r2~r4 遗留的 7 条 S2（mesh-only 通过、豁免未绑定证据、`ambiguous_prefix`、`minSICN` 大小写、`host:port` 脱敏、置信度非概率、repro 绝对路径入哈希）仍未列入 v0.1.60 待办，只有一句"既有顺延项" | 延续，建议补清单 |
| S2-4 | `src/solver_job.rs:24` | `Request.root` 无 `#[serde(default)]`，跨版本升级时旧 worker 协议会直接反序列化失败 | 已登记 v0.1.60 |
| S2-5 | `src/precheck.rs:548-568` | 运行态交界面规则对 legacy `if_rotor_*` 网格直接阻断，与"旧名只读兼容"有张力 | 已登记 v0.1.60 |
| S2-6 | `src/tools/commands.rs:377` | `-en/-enco` 缩写、`cmd /c powershell -enc …` 包裹、UTF-16 脚本文本仍可能漏检 | 已登记 v0.1.60 |

---

## 4 最终分级与发布结论

| 级别 | 数量 |
|---|---:|
| S0 | **0** |
| S1 | **0** |
| S2 | 6（2 新 + 4 已登记） |

**最终结论：v0.1.59 可发布。**

- 累计 5 轮共 2×S0、6×S1 全部关闭，r6 的三个增量点（后台诊断日志来源、取消不记、`source_cgns` 相对路径）都按承诺落地，并各自带测试；文档的 7 个规范侧面已与脚本输出对齐，"2 条既有告警"的口径与 `#[cfg(test)]` 改动自洽。
- 本轮无 S0/S1，无回归：MODULE_MAP 行数、测试总数、Bench 指标、Python 自测全部与上一版一致或按预期 +3。
- 剩余 S2 均为精度/可追溯性层面的改进：建议发版前只做两件小事——① 在 CHANGELOG 补一句 `source_cgns` 相对路径语义变化；② 把 `record_failure` 改成按字节读尾部并做 `from_utf8_lossy`；其余按已登记的 v0.1.60 计划推进即可。

至此，v0.1.59（A0–A5）从"不可发布"到"可发布"的闭环完成：安全边界（重跑额度与人工确认）、A0 命名单一来源与失败关闭、A1 预检闸门与豁免留痕、A2 诊断与重跑、A3 报告、A4 复现卡、A5 Bench 七项均有对应的实现证据与回归测试。
