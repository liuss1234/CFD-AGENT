# 几何清理参考（SpaceClaim Prepare 对标）

脚本：`scripts/geom_cleanup.py`，运行于 FreeCAD 1.1（OCCT）。所有几何判断以**导出后独立回读**的模型为准，内存中的临时 Shape 不作为交付依据。

## 1. 调用方式

FreeCADCmd 会自行解析 `-` 开头的选项，`--pass` 只放过紧随其后的一个参数，所以不支持 `--input a --action run` 这种多参数写法。统一用作业 JSON：

```
& "<geometry.exe>" "<技能目录>/scripts/geom_cleanup.py" --pass "作业.json"
```

在 QFluxAgent 中对应 `run_command`：`program` 填 geometry.exe 路径，`args` 依次为脚本路径、`--pass`、作业文件路径。cwd 默认为案例根目录。

作业 JSON 字段（键名固定）：

```json
{
  "input": "01_geometry/cad.step",
  "output": "01_geometry/cad_clean.step",
  "report": "01_geometry/cad_clean_report.json",
  "action": "run",
  "sew_tol": 0.01,
  "max_fix_pass": 3,
  "min_face_area": 0.01,
  "min_edge_length": 0.5,
  "unify": true,
  "vol_tol_pct": 2.0,
  "clearance_warn": 1.0,
  "thickness_warn": 1.0,
  "thickness_samples": 12
}
```

`output`/`report` 省略时分别默认 `<输入名>_clean.step` 与 `<输出名>_report.json`。`detect`/`analyze` 不写模型副本。

退出码：`0` 通过，`2` 判定失败（报告可读），`1` 脚本异常。

## 2. 参数表

| 参数 | 默认 | 含义 | 调整建议 |
|---|---|---|---|
| `sew_tol` | 0.01 | 缝合/容差修复的工作精度（模型单位） | 输入单位 mm 时 0.01~0.1；大于最小特征尺寸会误伤 |
| `max_fix_pass` | 3 | 容差修复最大轮数，每轮容差×5 | 持续失败说明缝隙过大，应回 CAD 补面 |
| `min_face_area` | 0.01 | 小于该面积的面视为碎面删除 | 先 analyze 看面积分布；删除后必须体积验收 |
| `min_edge_length` | 0.5 | 短边阈值，仅触发容差修复，不直接删边 | 小于网格尺寸的边才需要处理 |
| `unify` | true | 合并共面同域面（removeSplitter） | 需要保留分割面做边界命名时设 false |
| `vol_tol_pct` | 2.0 | 体积变化允许百分比 | CFD 关注流道体积时可收紧到 0.5 |
| `clearance_warn` | 1.0 | 最小间隙预警值 | 按装配公差设置 |
| `thickness_warn` | 1.0 | 壁厚预警值（近似） | 按最小可制造壁厚设置 |
| `thickness_samples` | 12 | 壁厚抽样面数上限 | 大模型可减小以控制耗时 |

## 3. 与 SpaceClaim Prepare 功能对应

| SC 功能 | 本工具实现 | 说明 |
|---|---|---|
| Stitch / 缝合 | `repair_shape` → `Shape.fix(working, min, max)` | 逐轮放大容差；失败保留原几何 |
| Solidify | `solidify` | 仅接受有效且体积>0 的闭合壳 |
| Small Faces / 碎面 | `solid.defeaturing(small_faces)` | OCCT 删面并自动愈合；面数未下降视为未生效 |
| Short Edges / 短边 | 放大容差 `fix` | 不直接删边补洞，避免改变外形 |
| Unify / 共面合并 | `removeSplitter()` | 结果无效则回滚 |
| Interference / 干涉 | 实体两两 `common()` 体积 | 大于 `interference_tol` 记一组 |
| Clearance / 间隙 | `distToShape` 最小距离 | 小于预警值进 `warn_pairs` |
| Thickness / 壁厚 | 面形心到其余面最近距离 | 近似筛查，非滚动球精确壁厚 |
| 自由边/非流形边 | 边使用次数统计 | 1 次为自由边，>2 次为非流形边 |

## 4. 报告结构与验收口径

报告字段：`params`、`before`、`log`、`detect`、`after`、`output`、`verdict`、`elapsed_s`。`verdict.reasons` 非空即 `pass=false`：

- 清理后 `isValid=false`；
- 实体数减少（输入有实体时）；
- 输入闭合、输出不闭合；
- 实体模型仍有自由边；或输入自由边在修复后未减少；
- 体积变化超过 `vol_tol_pct`。

`warnings` 不判失败，但必须向用户说明：实体干涉、最小间隙低于预警、抽样壁厚低于预警、自由边部分减少但未清零。

## 5. 典型结果与处理

| 现象 | 报告表现 | 处理 |
|---|---|---|
| 碎面删除成功 | `small_faces_removed`，面数下降，体积变化≈0 | 正常，检查边界命名是否仍可识别 |
| 碎面删除被拒 | `small_faces_rejected` + 原因 | 提高 `sew_tol` 后重试；仍失败则保留碎面，交 CAD 处理 |
| 开口壳无法闭合 | `run` 后 `开放边界未修复：仍有 N 条自由边` | 缺口过大，需在 CAD 补面；不要用封盖伪造实体 |
| 装配干涉 | `interferences` 有体积、`verdict` 提示 | 确认是设计意图（过盈）还是坐标错误 |
| 间隙 1.0mm 触发预警 | `warn_pairs` 中 distance=1.0 | 按公差判断；边界值属于预警不判失败 |
| 体积超差 | `体积变化 x% 超过阈值` | 缩小 `sew_tol`/提高 `min_face_area`，或放弃该步清理 |

## 6. 已知限制

- STL 只做网格体检（面数、体积、包围盒），不做 B-rep 修复。
- 壁厚为形心射线近似，凹面/复杂曲面可能高估，仅用于发现明显薄壁。
- `defeaturing` 对相邻碎面成组删除，可能连带小圆角；务必核对体积与关键特征。
- 大装配两两 `common()` 为 O(n²)，实体很多时先按包围盒初筛或分批检测。
- 单位不做换算：模型为 inch/m 时阈值需同步换算。
