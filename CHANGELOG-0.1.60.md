# v0.1.60 更新说明（可比较：B1–B3 + S2 收口）

基线：v0.1.59 r8（22 个补丁，395 passed / 0 failed / 3 ignored，Bench 契约层 12/12）。本版主题是「可比较」：参数扫描、多方案对比、模板库 / 标准检查，并收口 13 条遗留 S2。P1（B4 审计/审批、B5 LLM 预算、B6 运行差异）按范围顺延 v0.1.61；S2-07 的重跑审批详情与审计导出已先行落地。

## B1 参数扫描 v1

- 新增 `src/sweep.rs` 与 `qflux_sweep`：一次规划 2–5 个工况，支持 `params` 数组或 CSV。
- 参数映射白名单：`solver.cores`、`solver.max_iterations`、`solver.max_residual`/`solver.residual_tolerance`、`physics.inlet_velocity`、`physics.rpm`、`mesh.cells`、`material.density_kg_m3`；未知字段、非数值、越界、重复工况名在执行前拒绝并说明原因。
- 默认串行；每个 run 独立 `00_agent/sweep/<id>/runs/<case>/` 目录、`setup.json`、`log.txt`、状态与 `repro.json` 复现卡。已完成 run 续跑时跳过；单 run 失败隔离，不污染其他 run。
- 许可感知：真实模式尚未接入许可证/并发探测，`mode=real` 统一标记 `not_started` 并提示人工确认，不标记 `failed`，也不暗示有证就会自动运行；契约层 `mode=mock` 生成可比较的合成残差与指标，明确不宣称真实 CFD。

## B2 多方案对比 v1

- 新增 `src/compare.rs` 与 `qflux_compare`：对比表包含工况、状态、验收、关键设置、残差与监控指标。
- 选择 baseline 后计算 `delta = 当前值 - baseline`；无 baseline 时明确提示且不计算 delta。
- 差异定位到 `setting` / `input` / `result` 三类字段；`action=export` 导出离线 HTML + CSV 到 `04_results/reports/`，不联网、不启动求解。
- 数值直接来自扫描状态文件，保持单一数据源。

## B3 模板库 / 标准检查 v1

- 新增 `assets/templates/` 5 类内置模板（求解器、边界、材料、网格、修复），均带 `kind/id/version/source/scope/summary/checks`。
- 新增 `src/templates.rs` 与 `qflux_template`：`list/show/apply/import/export/check`。
- 案例通过应用控制目录的 `template-control/<案例键>/applied.json` 固定引用具体版本；该目录不在案例内，模型无法用 `write_file` 绕过 apply/import 伪造引用。新版本不会静默改写历史引用；导入同名同版本拒绝覆盖，导出写到案例 `04_results/templates/export/` 并保留来源与版本。
- 预检新增 R9 规则：`R9_TEMPLATE_SOLVER/BOUNDARY/MATERIAL/MESH/REPAIR` 与 `R9_TEMPLATE_VERSION_MISSING`，输出 warning/blocker 与证据路径。

## S2 收口

| ID | 状态 | 说明 |
|---|---|---|
| S2-01 | PASS | `-en`/`-enco` 与 UTF-16LE/BE 脚本（含/不含 BOM）识别；UTF-8 不误报 |
| S2-02 | PASS | legacy `if_rotor_*` 只读兼容并告警，不再被内部交界面规则阻断 |
| S2-03 | PASS | `Request.root` 增加 serde 默认值，旧 payload 可反序列化，非法类型仍拒绝 |
| S2-04 | PASS | `R2_INTERFACE_MISSING` 补 3 缺失 + 3 正常样本 |
| S2-05 | BLOCKED | 无 QFLUX 测试许可证；12 条真实层 `not_run`，见 `validation/release/S2-05-blocked.json` |
| S2-06 | BLOCKED | 无真机回读环境；例外保持默认关闭，见 `validation/release/S2-06-blocked.json` |
| S2-07 | PASS | 重跑审批含理由/证据/预检编号/操作者/时间；审计 JSONL 导出 round-trip |
| S2-08 | PASS | `minSICN`/`minsicn`/`MinSICN`/`MINSICN` 均可匹配，输出规范键且不重复 |
| S2-09 | PASS | 脱敏覆盖 12 类敏感样本；正常日志不误伤 |
| S2-10 | PASS | 豁免必须绑定预检报告编号与 finding 证据；缺绑定/撤销场景可复现 |
| S2-11 | PASS | 缺 setup 以 `R0_SETUP_MISSING` 阻断，不再降级为 mesh-only 通过 |
| S2-12 | PASS | UTF-16LE 日志（含/不含 BOM）解码后仍能命中诊断类别 |
| S2-13 | PASS | 日志尾部读取处理轮转/截断，不 panic、不丢尾行 |

完整的 B1–B6 与 S2 状态、证据见 `validation/release/v0.1.60-status.json`。S2-05/06 只记 `BLOCKED`，未写成 `PASS`。

## BLOCKED 记录

| 项目 | 状态 | 原因 | 记录 |
|---|---|---|---|
| S2-05 真实链路 Bench / CI 许可证 | BLOCKED | 无 QFLUX 测试许可证，真实层 12 条 `not_run` | `validation/release/S2-05-blocked.json` |
| S2-06 V-1 真机回读 | BLOCKED | 无 QFLUX 真机，内部交界面例外保持默认关闭 | `validation/release/S2-06-blocked.json` |
| Windows 14 条平台专属用例 | BLOCKED | 无 Windows x64 真机 | `validation/release/windows-14-blocked.json` |

以上 BLOCKED 均记录责任人、原因、已尝试证据、下一步与复核条件，不计入 PASS。

## 兼容与安全

- 旧配置、旧案例、legacy `if_rotor_*` 仍可读；新模板/新示例只用 `inlet`、`outlet`、`interface_*`、`Wall`。
- 不新增工程/网格/结果外发；模板导入只读有限目录，导出落案例内；审计与诊断文本继续脱敏。
- 求解入口仍统一经过 `precheck` 闸门；模板与扫描不绕过阶段校验。

## 自测

- `cargo test --locked`：**425 passed / 0 failed / 3 ignored**（v0.1.59 基线 395；3 个 ignored 为既有显式用例）。
- Bench 发布门禁：`cargo run --locked -- --bench mock --out validation/bench/out` 保持 **12/12**；真实层 12 项 `not_run`。
- Bench 扩展集：`cargo run --locked -- --bench extension --out validation/bench/out` 覆盖 B1 映射/三工况/许可、B2 差异、B3 五类模板，输出 `bench-extension.json/html`，不覆盖基线产物。
- Linux 编译告警与基线一致（2 条既有 `dead_code`）。
- Python 技能自测与既有脚本 `py_compile` 仍通过；无 FreeCAD/Gmsh/QFLUX 实跑。

## 升级路径

1. 直接用 v0.1.60 覆盖 v0.1.59 程序；旧案例目录与配置保持可读。
2. 需要模板检查时，先运行 `qflux_template list`，再用 `apply` 固定版本；历史案例不会因模板升级改变引用。
3. 参数扫描默认 `mode=mock` 仅供契约层；真实模式尚未接入许可证探测，切换 `mode=real` 也只会标记 `not_started`，需人工确认许可证后再规划后续真实执行。
4. S2-05/06 在环境恢复后先补跑对应验收，再更新状态；BLOCKED 不得计入 PASS。

## 审核修复（r2）

- **S0 路径穿越**：`qflux_sweep` 的 `base_setup` 与 `sweep_id`、`qflux_compare` 的 `sweep_id` 复用路径校验；基准设置强制留在案例内，编号只允许安全字符；新增两条越界测试。
- **S1 断点续跑**：每个 run 的状态、日志、复现卡与总状态逐次落盘，新增 `status.json`；模拟中断后续跑不重复已完成 run。
- **S1 许可文案**：真实模式统一说明“未接入许可证/并发探测，需人工确认”，不再暗示有证自动运行。
- **S1 模板控制面**：`applied.json` 与导入库移到应用控制目录，模型不可通过 `write_file` 伪造；导出改到案例结果目录。
- **S1 样本集**：`mesh-only` 从正常样本移入缺陷样本（`R0_SETUP_MISSING`），正常样本补足 10 条，误报保持 0/10。
- **S2 批量修正**：mock 对比结论改为 `mock_only`；输入差异改用不含结果的 `input_sha`；浮点差异用相对容差；CSV 完整引号转义；`latest.json` 原子写；每 run 增加状态文件；BLOCKED 责任人填实；R9 证据指针补模板 id 与版本。
