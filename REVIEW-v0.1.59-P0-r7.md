# v0.1.59 P0（A0–A5）r7 增量终审报告

- 审核对象：`v0159-patches-r7/0001~0021` 按序应用后的终点树（分支 `review/r7`，HEAD `b0ecd42`）
- 等价性：`0001~0019` 的补丁体（去掉邮件头后）与 r6 目录 **19/19 逐字节一致**，`sha256sum -c SHA256SUMS` **21/21 OK**；`0020~0021` 在 r6 终点上 `git am --3way` **无冲突**
- 增量范围：`git diff 2a0fbd0 HEAD` = 7 个文件，+65 / −38（`src/solver_job.rs` 为主，其余为文档与 Bench 时间戳）
- 结论：**S0 = 0，S1 = 0，可发布**。r7 的两个补丁都按承诺落地，无回归；剩余 6 条 S2 中 4 条仍未进入 v0.1.60 待办清单。

---

## 1 `0020`：日志按字节读尾 + 容错解码 —— **通过**

```rust
// src/solver_job.rs:903-923
const TAIL_BYTES: u64 = 16 * 1024;
let mut log = state["error"].as_str().unwrap_or_default().to_string();
for name in ["stdout.log", "stderr.log", "timeline.txt", "worker.log"] {
    let Ok(mut file) = std::fs::File::open(dir.join(name)) else { continue };
    let Ok(meta) = file.metadata() else { continue };
    use std::io::{Read, Seek, SeekFrom};
    if meta.len() > TAIL_BYTES && file.seek(SeekFrom::Start(meta.len() - TAIL_BYTES)).is_err() { continue; }
    let mut buffer = Vec::new();
    if file.take(TAIL_BYTES).read_to_end(&mut buffer).is_err() { continue; }
    log.push_str("\n--- "); log.push_str(name); log.push_str(" ---\n");
    log.push_str(&String::from_utf8_lossy(&buffer));
}
if crate::diagnosis::looks_runtime(&log) { let _ = crate::diagnosis::from_failure(root, "solve", &log); }
```

### 1.1 每份是否真正限制 16 KB —— **是**

- 起点：`meta.len() > TAIL_BYTES` 时 `seek(len - 16384)`，否则从头读（短文件全额读入，天然 ≤ 16 KB）。
- 上界：`file.take(TAIL_BYTES)` 对读取字节数硬截断，`read_to_end` 不可能超过 16 KiB —— 即使文件在读取期间继续增长也不会超。
- 合计：4 个文件 → `log` 最多约 64 KiB（外加 `state.error`），内存有明确上界；r6 的"整文件入内存"已消除。
- 短路正确：`seek` 失败才 `continue`，短文件不走 seek 分支。

### 1.2 非 UTF-8 是否不再整份跳过 —— **是**

- `String::from_utf8_lossy(&buffer)` 把非法字节替换为 U+FFFD，不再出现 `read_to_string` 返回 `Err` 导致整份 `continue` 的路径。
- 新增 `background_failure_tolerates_non_utf8_logs`（`:1759-1774`）设计得当：写 40 KB `0xD0` 垃圾字节 + **末尾**一行 ASCII 许可证失败信息，正好同时验证两件事——`seek` 落在有效尾部（否则那行 ASCII 读不到）与 lossy 解码后 `looks_runtime` 仍能命中（否则 `rerun_state` 为空）。
- 补充说明：`0xD0` 在 GBK 中常作为双字节首字节，lossy 后生成成对的替换字符，属预期噪声，不影响关键词匹配。

### 1.3 字节边界安全 —— **是**

- `seek` 起点 `len-16384` 可能切在多字节字符中间，首字符被 `from_utf8_lossy` 替换为 U+FFFD，**不会 panic、不会产生非法 UTF-8 字符串**；这是"按字节读 + lossy"相对"按字节切片 `&s[a..b]`"的关键区别，后者才会 panic。
- 行首可能出现半行残片，但下游 `evidence_lines` 逐行匹配关键词、`truncate_chars` 按字符截断 240，均不受影响。
- 编译风险复核：`Read`/`Seek`/`SeekFrom` 在使用前导入；`file.take(...)` 是 `file` 的最后一次使用（移动合法）；对临时值调用 `&mut self` 的 `read_to_end` 是 Rust 允许的常见写法。**本沙箱无 `cargo`，未实机编译**。

### 1.4 新 S2（2 条，均不影响发布）

- **S2-5**：若 QFLUX 在 Windows 上输出 **UTF-16LE**（带 BOM），`from_utf8_lossy` 会得到大量 `\0` 间隔文本，关键词仍不命中而落到"未知"类别。GBK/UTF-8 已覆盖，UTF-16 未覆盖；建议在 v0.1.60 与 `run_command` 的 UTF-16 脚本检测一并处理。
- **S2-6**：日志仍在被 solver 写入/轮转时读取——`seek` 目标可能越过当前 EOF，此时会留下 `--- name ---` 空头；文件恰好为空时同样只留头。无 panic、无错误结论，仅是多一行噪声。

---

## 2 `0021`：CHANGELOG 与 v0.1.60 待办 —— **通过（1 条 S2）**

### 2.1 `source_cgns` 说明是否准确 —— **准确**

> 语义变化：相对路径从「设置文件目录」改为「案例根目录」，旧设置若写相对设置文件的路径需迁移。

与实现一致：r6 前按 `setup` 文件父目录解析，r6 起按 `facts.root.join()`；绝对路径不受影响（示例与 `make_qflux_config.py` 产出的都是绝对路径）。这补齐了我上一轮提出的迁移提示。

### 2.2 待办清单 —— **数量对上了，内容未对上（S2-3）**

CHANGELOG 标题为"前几轮遗留的 7 条 S2"，实际列出 7 条：PowerShell `-en/-enco`、legacy `if_rotor_*`、`Request.root`、`R2_INTERFACE_MISSING` 边界、真实链路 Bench、V-1 真机回读、审批与审计。前 4 条与我在 r5/r6 提的一致；第 5~7 条属"既有顺延项"的细化，而**我 r6 报告点名的另外 4 条仍未登记、且实测仍未修**：

| 项 | 位置 | 现状 |
|---|---|---|
| `minSICN` 关键词含大写，而匹配前 `to_lowercase()` | `src/diagnosis.rs:137` | 该关键词永不命中（`negative volume` 等其它词仍在，故不是致命） |
| 脱敏只覆盖 `@localhost` / `@127.` | `src/diagnosis.rs:279-281` | `license_server:6600`、`host:port` 形式仍原样进模型 |
| 豁免未绑定证据/预检 id | `src/precheck.rs` `Waiver{code,scope,reason,operator,…}` | `operator` 取 OS 登录名，仍无法区分人工/Agent |
| 仅网格无 setup 仍判通过 | `src/precheck/tests.rs:163` `missing_setup_degrades_to_mesh_only` | 设计上"降级"，但 `gate.passed` 依旧为真 |

建议把标题改为"7 条（含 4 条前几轮 S2）"或直接把上表 4 条并入清单，避免读者误以为复审遗留已全部登记。

### 2.3 顺带确认（无问题）

- `ambiguous_prefix` 在 `boundary-names.json` 与 `references/*.md` 中均已不存在（r2 的"声明了却无人读取"已消除），不再计入待办。
- 复现卡输入的绝对路径问题已由 `rel(root, path)` 修掉，`purge` 只剔易变键，`deterministic()` 组合稳定。

---

## 3 回归检查

| 检查项 | 结果 |
|---|---|
| MODULE_MAP | `solver_job.rs` **1,721**（实测 1,721）、总计 **44,344**（实测 44,344）——一致；其余行数未变 |
| 测试计数 | 静态 `#[test]` **412**（r6 411，+1 与新增 GBK 用例一致）；文档 **395 passed / 0 failed / 3 ignored**，README/CHANGELOG 同步（-17 历史差值不变） |
| `self_test.py` | **14/14 通过**（本轮未改技能脚本） |
| 技能 Python | 20 个脚本 `py_compile` 全通过 |
| Bench 基线 | `bench-v0.1.59.json` / `bench-latest.*` 仅 `generated_at` 与 case `hash` 变化，指标（recall 20/20、误报 0/10、gate 12/12、24 case）不变 |
| 取消/额度/闸门 | `0020` 未触碰 `should_record`、`mark_worker_error`、`authorize`、`rerun_gate`，r5/r6 的关闭结论继续成立 |

**Rust 未实跑**：沙箱无 `cargo/rustc`，`cargo test`/`--bench` 均为静态核对与既有产物比对。

---

## 4 最终分级与发布结论

| 级别 | 数量 |
|---|---:|
| S0 | **0** |
| S1 | **0** |
| S2 | 6（2 新 + 4 未登记遗留） |

**最终结论：v0.1.59 可发布。**

- r7 两处增量都准确命中上一轮的 S2-1/S2-2：日志读取从"整文件读入"变为"每份 ≤16 KB 的字节尾部 + lossy 解码"，非 UTF-8 不再整份丢弃，字节边界由 lossy 兜底，不 panic；`source_cgns` 的语义变化补上了迁移提示。
- 无回归：补丁链等价性、MODULE_MAP 行数、测试总数、Bench 指标、Python 自测全部一致或按预期 +1。
- 剩余 6 条 S2 全部为精度/可追溯性改进，均不触碰发布门禁；建议发版说明里把 4 条未登记项并入 v0.1.60 待办（尤其 `host:port` 脱敏与豁免绑证据两条涉及审计口径）。

至此 v0.1.59（A0–A5）历经 r1→r7 七轮，累计 2×S0、6×S1 全部关闭，最终无 S0/S1、无回归，具备发布条件。
