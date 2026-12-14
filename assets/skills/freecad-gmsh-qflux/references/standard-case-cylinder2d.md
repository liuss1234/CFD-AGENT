# 圆柱绕流 2D 标准案例：运行与验收模板

本文件固定一个可复现的「小案例」基准，用于回归响应速度与产物完整性。它只约束流程、参数记录方式和产物口径，不替代具体几何/网格参数；几何与网格尺寸以当次案例目录内的脚本为准。

## 参数基线（已实测）

| 项目 | 基线值 | 说明 |
|---|---|---|
| 工况 | 圆柱绕流，Re = 200，二维 | 层流涡街演示 |
| 时间推进 | 600 步，dt = 0.2 s | 物理时间 120 s |
| 内迭代 | 10 | 与 600 步组合实测 1225 次迭代 |
| 并行核数 | 4 | 超过本机逻辑核心数会明显变慢 |
| 求解墙钟 | 约 103 s | 2026-12-06 实测：1264 次迭代、4 核、600 步 |
| 残差验收 | max residual ≤ 1e-3 | 演示阶段允许 2e-2，但只能标注「数值稳定」，不能作为收敛结论 |

> 调参后必须重新记录实测耗时，不能沿用上表。网格加密、时间步增大或核数变化都会改变耗时。

## 启动前预检

1. 核数不超过本机逻辑核心数；超订只会更慢。
2. 残差阈值 ≥ 1e-2 时，只能作为演示，正式交付前改回 ≤ 1e-3。
3. 求解前确认前处理产物存在（`core/case` 目录），避免启动后才失败。
4. 几何脚本、网格配置、参数文件一次写入：使用 `write_files` 批量落盘，不要逐个文件多轮往返。

## 一次落盘的典型文件集

| 文件 | 作用 |
|---|---|
| `01_geometry/cylinder.py` | FreeCAD 建模脚本 |
| `02_mesh/cylinder.geo` | Gmsh 网格配置 |
| `03_project/case_params.json` | 本次运行的步数、dt、内迭代、核数、残差阈值 |
| `03_project/run_notes.md` | 参数来源、与基线的差异、预期耗时 |

## 工程 JSON 必填项（实测踩坑）

`qsolver` 启动后由 `uiToCore` 读取工程 JSON；非稳态段缺字段会立即失败（`solver.log` 只有 `ui2Core error`，`qsolver: finish run!`，`solver finished, code = 3`，不写任何结果）。本次实测缺 `innerIters` 时的报错：

```text
In function 'setTime'
[json.exception.out_of_range.403] key 'innerIters' not found
qsolver: ui2Core error!
```

启动求解前必须确认 `unSteady` 下这些键存在：

| 字段 | 含义 | 本次实测值 |
|---|---|---|
| `unSteady.innerIters` | 每个时间步的内迭代次数 | 10 |
| `unSteady.timeStep.value` | 时间步长 | 0.2 |
| `unSteady.timeStepsNumber` | 总时间步数 | 600 |
| `unSteady.saveFreqType` | 结果保存方式 | 与案例设置一致 |

用一行命令自检，报 `KeyError` 就先补字段再启动，不要盲目重跑：

```bash
python -c "import json,sys;d=json.load(open(sys.argv[1],encoding='utf-8'));print(d['unSteady']['innerIters'])" case.json
```

## 后处理与验收（固定动作）

求解完成后按以下顺序核对，结论写入案例目录，不凭界面截图猜测：

1. 定位真实运行目录：优先 `runs/<最新>/`，旧版本回退到 `03_project/core/data`；确认时间戳与本次求解一致。
2. 读末场：记录输出时刻、网格单元数、速度/压力场是否有限值。
3. 涡量云图：使用涡量幅值（vorticity magnitude），色标范围固定为本次案例的 ±最大幅值并记录数值；再输出 Z 向视图（俯视/正向）截图。
4. 残差：读取 `solver.log` 末行最大残差，与阈值比较；超过阈值时明确写「未收敛」。
5. 产物命名：`vorticity_mag.png`、`vorticity_mag_z.png`、`residual_tail.txt`，放在结果目录，不覆盖历史运行。

## 时间戳记录

每轮回归至少记录：几何完成、网格完成、求解开始、求解结束、后处理完成五个时间点，用于计算阶段耗时并对比上表基线。
