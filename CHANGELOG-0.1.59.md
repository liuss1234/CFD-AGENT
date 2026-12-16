# v0.1.59 更新说明（可验证：A0–A5）

基线：v0.1.58 r6（由 v0.1.57 `5eacff1` 顺序应用 14 个补丁到达）。本版只做发布阻断修复与「可验证」P0，不做参数扫描、模板库、审批 UI、Reviewer、MCP Server、语音、生成式几何、云/HPC 与代理模型。

## A0 随包示例命名表修复（发布阻断）

- 单一命名表：`assets/skills/ceiling-fan-cfd/references/boundary-names.json` 与 `assets/skills/freecad-gmsh-qflux/references/boundary-names.json` 内容完全一致；Rust 侧 `src/boundary_names.rs` 编译期内嵌并测试副本一致性。
- 新命名表：`inlet`、`outlet`、`interface_inlet_stationary/rotating`、`interface_outlet_stationary/rotating`、`Wall`；旋转参考系按网格区声明（`reference_frames[].zone`），不再保留 `Wall_rotating`。命名表只允许唯一例外 `interface_rotor_stator_stationary/rotating`（内部交界面），`enabled_by_default=false`，需 V-1 真机回读后在 `case.json` 的 `exceptions.internal_interface` 显式启用；示例与脚本默认一律不启用。
- 旧名（`wall_blades`、`wall_hub`、`if_rotor_*` 等）只读兼容并提示迁移；新示例、模板、脚本与报告不再生成逐面壁面名。`qflux-handoff.md` 保留旧名表格但移到「历史兼容：旧名（仅只读兼容）」附录。
- 落地文件：`ceiling-fan-cfd` 的 `qflux.setup.example.json`、`mesh.md`、`domain.md`、`solver.md`、`gmsh_surfaces.py`、`qflux_adapter.py`、`make_qflux_config.py`、`self_test.py`、`check_poly_mesh.py`、`build_room_domain.py`、`MeshCeilingFan.java.in`；`freecad-gmsh-qflux` 的 `qflux-handoff.md`、`fan-example.md`、`build_fan_cfd.py`、`mesh_fan_gmsh.py`、`export_fan_si.py`、`check_fan_mesh.py`、`export_face_signatures.py`、`qflux_handoff.py`。
- 顺带修复 `export_fan_si.py` 的跨区同名边界面漏面问题（`source_data` 原先按单区归属取面，统一 `Wall` 后会漏掉其他区的壁面）。

## A1 求解前预检

- 新增 `src/precheck.rs` 与工具 `qflux_precheck`：8 类规则、blocker/warning/info 三级结论、证据路径（案例内相对路径 + JSON 指针）、可执行建议。
- 阶段闸门：所有求解入口共用同一闸门（`qflux_run solve`、`qflux_job start`、GUI `qflux_execute`、MCP `run_qfx_python` 求解脚本、`run_command` 直接调用求解器/`mpiexec`/`qflux_runs` 脚本）；存在未豁免 blocker 直接拒绝，并附报告路径。豁免按 `code` 校验、必须填理由与操作者、带作用域与有效期（默认 7 天、最多 30 天），追加留痕不覆盖旧记录，可 `revoke_code` 撤销；报告存 `00_agent/precheck/latest.json`。空案例没有任何证据时以 `R0_NO_EVIDENCE` 阻断，不再判为通过。
- 结果页新增「预检与证据」卡片：运行预检、结论列表、一键打开证据文件、生成证据报告、导出复现卡；控件挂测试桩语义 ID（`h:chat.evidence.*`）。
- 自测：20 个缺陷样本召回 20/20（要求 ≥80%），10 个正常样本误报 0/10（要求 ≤10%）。

## A2 失败诊断（beta）

- 新增 `src/diagnosis.rs` 与工具 `qflux_diagnose`：模式库 + 残差趋势，输出最多 3 条根因候选（类别、规则、置信度、证据行号、最小修复建议）。
- 覆盖类别：输入/路径、许可/环境、MPI/并行、内存/资源、网格/区域、边界/命名、数值发散、求解器/版本、GUI/宿主、未知。
- 失败自动诊断：`qflux_run`/`qflux_validate` 的运行期失败会记录 `00_agent/diagnosis/latest.json` 并在工具消息中附诊断摘要；纯契约拒绝不进入诊断，避免误占重跑额度。
- 重跑控制：出现运行期失败诊断后，任何重跑都必须先由用户在界面「预检与证据」卡片确认，写入 `00_agent/diagnosis/rerun-request.json`；模型调用 `confirm_rerun=true` 不能自签，没有人工申请一律拒绝。授权一次后仍失败即停下，重跑额度只约束同一阶段。证据行按字符边界截断，用户目录/邮箱/IP/长令牌在进入模型前脱敏，原始 `source.log` 仅留本地。
- 自测：20 个历史失败样本 top-3 命中 20/20（要求 ≥70%）。

## A3 证据报告

- 新增 `src/report.rs` 与 `qflux_report`：生成自包含离线 HTML 到 `04_results/reports/evidence-*.html`，含概览、工况与设置、网格质量、残差曲线（内联 SVG）、验收证据哈希、复现卡、预检与诊断结论、命名口径、限制声明。
- 数值全部来自案例落盘文件；缺证据标「未记录」；不联网、不启动求解、不写求解目录；AI 摘要默认关闭。
- 自测：20 个案例 100% 生成，关键数值与来源一致；离线检查（无 http/https、无外链样式/脚本）通过。

## A4 复现卡

- 新增 `src/repro.rs`：`00_agent/repro/card.json` 记录版本、命名口径、输入哈希（qfx/几何/网格）、环境（核数、MPI、可执行文件、环境脚本哈希）、各阶段最近一次状态与产物哈希，并引用最近一次预检闸门结论与诊断编号。
- 易变字段（生成时间、操作者、主机名）不参与确定性哈希；缺字段写「未记录」，不猜测、不含密钥。
- 自测：同案例重复生成哈希 3/3 一致；输入变化哈希随之变化。

## A5 Bench v0

- 新增 `src/bench.rs` 与 `--bench` 入口：一条命令跑完 mock/契约层 12 个任务，另 12 个真实层任务因无 CI 许可证明确记为 `not_run`（规划 24 / 已实现 12 / 未运行 12，不伪造成功率）。所有验收指标由本次运行计算（预检召回、误报、诊断 top-3、报告 20/20、复现 3/3），JSON 含 `cases[]` 明细；输出 `bench-latest.json/html` 与文件名稳定的 `bench-v<version>.json`，不再写带时间戳副本。

```bash
cargo run --locked -- --bench mock --out validation/bench/out
```

- 报告含通过数、首次通过率、调用次数、人工干预次数、耗时、失败类别、实测验收指标与版本对比；契约层 token 记为 0 并注明原因。

## 版本与文档

- 版本号 `0.1.59`；README 工具数 21→24，新增「可验证（v0.1.59）」章节；MODULE_MAP 更新基准与模块清单。
- 新增工具：`qflux_precheck`、`qflux_diagnose`、`qflux_report`（均登记为 passthrough，不改变既有阶段机）。
- 提示词新增三条约束：Solve 前预检与豁免口径、失败诊断与确认重跑口径、证据报告不得替代 `qflux_verify`。

## 自测结果

- `cargo test --locked`：**395 passed / 0 failed / 3 ignored**（基线 348 passed / 3 ignored；3 个 ignored 为既有显式用例）。
- 编译告警与基线一致（Linux 2 条既有 dead_code）。
- `python3 assets/skills/ceiling-fan-cfd/scripts/self_test.py`：14 项通过（含唯一例外默认拒绝与旧名迁移用例）。
- 两套技能全部 Python 脚本 `py_compile` 通过；无 FreeCAD/Gmsh/QFLUX 实跑。
- Bench：mock/契约层 `12/12` 通过，首次通过 10（豁免与重跑额度用例各计 1 次人工干预），真实层 12 项 `not_run`。

## 待真机确认（V-1 及外部链路）

1. QFLUX 是否接受统一 `Wall`（同区多壁面合并为一个边界）以及按网格区声明的旋转参考系；这是 V-1 待裁定项：若按名称设置参考系的接口无法表达同名跨区壁面，只能等真机回读后再裁定实现方式，不恢复逐面壁面名，也不默认启用例外。
2. QFLUX 是否要求内部旋转/静止交界面独立配对（`interface_rotor_stator_*`），以及同区同名边界的去重/校验规则。
3. `export_fan_si.py` 跨区同名壁面的 CGNS 写入与 QFLUX 回读结果；管壁并入 `Wall` 后网格加密范围是否仍与 2026-10-14 基线一致。
4. FreeCAD/Gmsh/QFLUX 全链路与许可证环境未在本机执行；本版只验证契约层与真实回读报告格式，不宣称真实 CFD 已通过。
5. 诊断模式库来自历史失败日志与手册，置信度为规则权重归一化的相对可信度，不是概率；真实故障需按 top-3 候选人工复核。

## A6 / A7 顺延

- A6（真实链路 Bench 补齐）与 A7（真实故障诊断抽样）本版不实现：无 CI 许可证，且需要 FreeCAD/Gmsh/QFLUX 真实安装与工程数据；Bench 将其明确标记为 `not_run`，不以 mock 结果替代。
- 真实层的人工抽样与 V-1 回读结论将作为 A6/A7 的前置输入；在此之前不宣称真实 CFD 链路已通过。

## r3 复审修复

- S0-1：诊断阶段统一归一（`qflux_run`/`qflux_validate` → `solve`，`partition` 保持独立），重跑额度与确认按真实阶段比较；新增「工具失败 → 落盘 → 闸门」集成测试，不再只靠手工构造 `stage:"solve"`。
- S0-2：人工重跑申请移出案例目录，写入应用配置目录 `rerun-requests/<案例哈希>.json`；`write_file` 在所有权限模式下拒绝写入该目录及 `rerun-request.json`，模型不能自写申请后授权。
- S1-1：同名跨区 `Wall` 不再被适配器静默跳过；`qflux_adapter.py` 在准备阶段直接拒绝，预检新增 `R2_REFERENCE_FRAME_UNSUPPORTED` 阻断，示例的跨区参考系在 V-1 回读前按「待裁定」处理。
- S1-2：`gmsh_surfaces.py` 的分组逻辑抽为 `groups_for()`，只有例外显式启用时才要求内部交界面成对出现；新增 Python 自测与示例 `boundaries` 对账。
- S1-3：`run_command` 求解识别覆盖任意目录脚本正文、`python -c` 内联代码与 shell 包裹中的求解器/`mpiexec`，不再只认 `03_project/qflux_runs/*.py`。
- S1-4：新增 Rust 测试改用 `test_python()`，Windows 下不再硬编码 `python3`。
- P1/P2：清理 `mesh_rule` 重复 y+ 代码块；y+ 返回实际命中的 JSON 指针，未知 y+ 与流量证据分别以 `R5_YPLUS_UNKNOWN`、`R6_CONSERVATION_EVIDENCE_UNKNOWN` 明示，不再静默忽略。

## r4 复审修复

- S0-2：重跑额度状态与人工申请都只存放应用配置目录，案例内 `rerun.json`/`rerun-request.json` 一律不读；手动 `qflux_diagnose` 只出结论、不再写额度，换 `stage`/`log` 参数不能清零；签名纳入任务 ID，按失败签名计数；新增走 `tools::execute("qflux_run")` dispatch 的真实失败集成测试。
- S1-1：`run_command` 的相对脚本按实际 `cwd` 解析，并解码 PowerShell `-EncodedCommand/-enc/-e` 的 UTF-16LE+base64 命令后再识别求解器。
- S1-2：默认 `qflux.setup.example.json` 改为单区静态，双区旋转模板另存 `qflux.setup.mrf.example.json` 并标注 V-1；`make_qflux_config.py` 支持单区、拒绝双区同名 Wall，示例不再包含会被自身阻断的结构。
- S1-3：双区（`fluid_stationary` + `fluid_rotating`）网格未声明内部交界面时新增 `R2_INTERFACE_MISSING` 阻断。
- S1-4：`partition`/`recombine` 进入重跑额度；`qflux_job` 复用 solve 闸门并以人工处置记录，不自动重跑。
- 记录：`R2_INTERFACE_MISSING`、`R5_YPLUS_UNKNOWN`、`R6_CONSERVATION_EVIDENCE_UNKNOWN` 已登记 `known_codes()`，可豁免。
- A0：`fan_example` 的 `mesh_fan_gmsh.py`/`export_fan_si.py` 改为直接输出 `interface_inlet_stationary/rotating`、`interface_outlet_stationary/rotating` 完整名，不再剥后缀，与 `fan-example.md` 的 7 个规范侧面一致。

## r5 终审修复

- S1-1：dispatch 集成测试改用可执行失败桩（Unix `#!/bin/sh`、Windows `.cmd`），打印固定许可证失败并退出 3，不再依赖 `Permission denied` 文案。
- S1-2：`qflux_job` 后台失败在 worker 收口时写统一诊断并计入 solve 额度（取消不记），`qflux_job` 不再绕过人工确认；新增后台失败落盘测试。
- S2：CHANGELOG 的 `self_test` 数量改为 14；MODULE_MAP 补 `precheck/samples.rs`；PowerShell `-ec` 缩写纳入解码；`R2_INTERFACE_MISSING` 增加运行态网格检查（双区但无 `interface_*` 组即阻断）；文档说明失败签名包含任务 ID，额度按「任务 + 阶段 + 错误签名」计数，人工申请不重置计数。
- 其余 S2 登记 v0.1.60。

## r6 复审修复

- 后台诊断补齐日志来源：`state.error` 之外同时读取 `stdout.log`、`stderr.log`、`timeline.txt`、`worker.log` 尾部，常见 MPI/许可证/残差失败不再落到「未知」类别。
- 取消不记额度：worker 收口保留 `cancelled` 状态，不再覆盖成 `failed`；取消不写诊断、不占重跑额度，并补对应测试。
- `mesh.source_cgns` 相对路径按案例根目录解析，不再依赖进程 CWD 误判 `R8_SOURCE_MESH_MISSING`，补相对路径用例；语义变化：相对路径从「设置文件目录」改为「案例根目录」，旧设置若写相对设置文件的路径需迁移。
- 告警口径：`looks_like_solver` 改为测试专用，Linux 恢复 2 条既有告警。
- 风扇示例文档统一为 7 个规范侧面（`inlet`、`outlet`、`Wall` 与 4 个交界面侧面），与脚本输出一致。

## v0.1.60 待办（13 条遗留 S2，登记，不阻塞 v0.1.59 发布）

1. PowerShell `-en` / `-enco` 缩写与 UTF-16 脚本（含/不含 BOM）仍可能漏检求解入口。
2. legacy `if_rotor_*` 等旧交界面名的网格会被新命名规则阻断，需要只读兼容与迁移提示，不能静默放行。
3. `Request.root` 无 serde 默认值，旧版 worker 协议跨版本升级时需兼容或显式拒绝。
4. `R2_INTERFACE_MISSING` 边界：单区网格、仅 2D 交界面、非 `fluid_*` 区域名等场景的误报/漏报需补样本。
5. 真实链路 Bench 与 CI 许可证：真实层仍为 `not_run`，需人工抽样并补可重复的许可证内验收。
6. V-1 真机回读：统一 `Wall` 的按区参考系、内部交界面例外、真实 fan_example CGNS 导出仍未在真机确认。
7. 重跑人工确认只有界面按钮，缺申请审批详情、操作者审计导出与拒绝留痕。
8. `minSICN` 大小写处理不一致：日志与报告中的 `minSICN` 变体未被统一匹配，该关键词目前永不命中，需统一归一化。
9. 脱敏只覆盖 `@localhost` / `@127.` 形式，其他本机地址与短主机名仍可能进入模型文本。
10. 豁免未绑定证据或预检 id：同一 code 的其他案例/证据也可被豁免覆盖，需记录 finding/证据指纹并校验。
11. `missing_setup_degrades_to_mesh_only` 场景仍判通过：缺 setup 时降级为仅网格证据后不应给出整体通过结论。
12. UTF-16LE 日志经 `from_utf8_lossy` 后成 NUL 间隔（如 `L\0i\0c\0...`），关键词无法命中，需先识别编码再去 NUL 解码。
13. 日志并发写/轮转时按字节 seek 可能越界，尾部只剩空头；需校验读取起点与文件长度快照。

