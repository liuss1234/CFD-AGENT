# v0.1.59 更新说明（可验证：A0–A5）

基线：v0.1.58 r6（由 v0.1.57 `5eacff1` 顺序应用 14 个补丁到达）。本版只做发布阻断修复与「可验证」P0，不做参数扫描、模板库、审批 UI、Reviewer、MCP Server、语音、生成式几何、云/HPC 与代理模型。

## A0 随包示例命名表修复（发布阻断）

- 单一命名表：`assets/skills/ceiling-fan-cfd/references/boundary-names.json` 与 `assets/skills/freecad-gmsh-qflux/references/boundary-names.json` 内容完全一致；Rust 侧 `src/boundary_names.rs` 编译期内嵌并测试副本一致性。
- 新命名表：`inlet`、`outlet`、`interface_inlet_stationary/rotating`、`interface_outlet_stationary/rotating`、`Wall`；仅两类例外：`Wall_rotating`（旋转参考系壁面，因 QFLUX 按名称设置参考系）与 `interface_rotor_stator_stationary/rotating`（内部交界面，默认不启用，待 V-1 回读）。
- 旧名（`wall_blades`、`wall_hub`、`if_rotor_*` 等）只读兼容并提示迁移；新示例、模板、脚本与报告不再生成逐面壁面名。`qflux-handoff.md` 保留旧名表格但移到「历史兼容：旧名（仅只读兼容）」附录。
- 落地文件：`ceiling-fan-cfd` 的 `qflux.setup.example.json`、`mesh.md`、`domain.md`、`solver.md`、`gmsh_surfaces.py`、`qflux_adapter.py`、`make_qflux_config.py`、`self_test.py`、`check_poly_mesh.py`、`build_room_domain.py`、`MeshCeilingFan.java.in`；`freecad-gmsh-qflux` 的 `qflux-handoff.md`、`fan-example.md`、`build_fan_cfd.py`、`mesh_fan_gmsh.py`、`export_fan_si.py`、`check_fan_mesh.py`、`export_face_signatures.py`、`qflux_handoff.py`。
- 顺带修复 `export_fan_si.py` 的跨区同名边界面漏面问题（`source_data` 原先按单区归属取面，统一 `Wall` 后会漏掉其他区的壁面）。

## A1 求解前预检

- 新增 `src/precheck.rs` 与工具 `qflux_precheck`：8 类规则、blocker/warning/info 三级结论、证据路径（案例内相对路径 + JSON 指针）、可执行建议。
- 阶段闸门：`qflux_run` 的 `solve` 阶段在启动前强制预检；存在未豁免 blocker 直接拒绝，并附报告路径。豁免必须填写理由，写入 `00_agent/precheck/waivers.json`（含登记人与时间），报告存 `00_agent/precheck/latest.json` 与带时间戳历史。
- 结果页新增「预检与证据」卡片：运行预检、结论列表、一键打开证据文件、生成证据报告、导出复现卡；控件挂测试桩语义 ID（`h:chat.evidence.*`）。
- 自测：20 个缺陷样本召回 20/20（要求 ≥80%），10 个正常样本误报 0/10（要求 ≤10%）。

## A2 失败诊断（beta）

- 新增 `src/diagnosis.rs` 与工具 `qflux_diagnose`：模式库 + 残差趋势，输出最多 3 条根因候选（类别、规则、置信度、证据行号、最小修复建议）。
- 覆盖类别：输入/路径、许可/环境、MPI/并行、内存/资源、网格/区域、边界/命名、数值发散、求解器/版本、GUI/宿主、未知。
- 失败自动诊断：`qflux_run`/`qflux_validate` 的运行期失败会记录 `00_agent/diagnosis/latest.json` 并在工具消息中附诊断摘要；纯契约拒绝不进入诊断，避免误占重跑额度。
- 重跑控制：同一失败签名连续出现时程序停止自动重跑；用户确认后 `confirm_rerun=true` 授权一次，仍失败即停下。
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

- 新增 `src/bench.rs` 与 `--bench` 入口：一条命令跑完 mock/契约层 12 个任务（预检 6、诊断 3、报告 1、复现卡 1、重跑额度 1），输出 `validation/bench/out/bench-latest.json` 与 `bench-latest.html`，并与上一版本结果对比。

```bash
cargo run --locked -- --bench mock --out validation/bench/out
```

- 报告含通过数、首次通过率、调用次数、人工干预次数、耗时、失败类别、验收指标与版本对比；契约层 token 记为 0 并注明原因。

## 版本与文档

- 版本号 `0.1.59`；README 工具数 21→24，新增「可验证（v0.1.59）」章节；MODULE_MAP 更新基准与模块清单。
- 新增工具：`qflux_precheck`、`qflux_diagnose`、`qflux_report`（均登记为 passthrough，不改变既有阶段机）。
- 提示词新增三条约束：Solve 前预检与豁免口径、失败诊断与确认重跑口径、证据报告不得替代 `qflux_verify`。

## 自测结果

- `cargo test --locked`：**376 passed / 0 failed / 3 ignored**（基线 348 passed / 3 ignored；3 个 ignored 为既有显式用例）。
- 编译告警与基线一致（Linux 2 条既有 dead_code）。
- `python3 assets/skills/ceiling-fan-cfd/scripts/self_test.py`：11 项通过（含旧名质量报告迁移用例）。
- 两套技能全部 Python 脚本 `py_compile` 通过；无 FreeCAD/Gmsh/QFLUX 实跑。
- Bench：`12/12` 通过，首次通过 10（豁免与重跑额度用例各计 1 次人工干预）。

## 待真机确认（V-1 及外部链路）

1. QFLUX 是否接受统一 `Wall`（同区多壁面合并为一个边界），以及 `Wall_rotating` 是否能按名称正确设置旋转参考系；若必须按区/按面区分，按命名表已预留的唯一例外扩展，不恢复逐面壁面名。
2. QFLUX 是否要求内部旋转/静止交界面独立配对（`interface_rotor_stator_*`），以及同区同名边界的去重/校验规则。
3. `export_fan_si.py` 跨区同名壁面的 CGNS 写入与 QFLUX 回读结果；管壁并入 `Wall` 后网格加密范围是否仍与 2026-10-14 基线一致。
4. FreeCAD/Gmsh/QFLUX 全链路与许可证环境未在本机执行；本版只验证契约层与真实回读报告格式，不宣称真实 CFD 已通过。
5. 诊断模式库来自历史失败日志与手册，置信度为规则权重归一化的相对可信度，不是概率；真实故障需按 top-3 候选人工复核。
