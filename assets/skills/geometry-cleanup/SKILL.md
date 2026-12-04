---
name: geometry-cleanup
description: "几何清理与体检（对标 SpaceClaim/SCDM Prepare 页）：缝合与容差修复、开放边界诊断、碎面删除与共面合并、短边处理，以及实体干涉/间隙/壁厚检测；基于 FreeCAD/OCC，输出清理后模型与可断言的几何指标报告。用于 STEP/IGES/BREP 导入后无法闭合、面数过多、装配干涉或壁厚过薄等问题。"
metadata:
  version: "1.0.0"
---

# 几何清理（SC Prepare 对标）

用 FreeCAD/OCC 完成几何修复、清理与检测。**不以命令退出码作为成功依据**，最终结论只看报告里的 `verdict`（由导出后独立回读的指标计算）。

## 工具位置与调用

- 脚本：技能目录下的 `scripts/geom_cleanup.py`（安装位置随技能根目录，不要硬编码用户路径）
- 解释器：配置项 `geometry.exe`（本机为 `D:\Program Files\FreeCAD 1.1\bin\FreeCADCmd.exe`），不要用 `bin\python.exe`。
- FreeCADCmd 会自行解析 `-` 开头的参数，`--pass` 只放行紧随其后的一个参数，因此**必须用作业 JSON 单参数调用**；用 `run_geometry` 传不了附加参数，改用 `run_command`：
  `program = <geometry.exe>`，`args = ["<脚本绝对路径>", "--pass", "<作业.json>"]`，cwd 保持案例根目录。
- 作业 JSON 内相对路径相对案例根目录。必须先 `analyze`，再按需执行修复/清理。

作业 JSON 示例（写入案例目录后用上法执行）：

```json
{
  "input": "01_geometry/cad.step",
  "output": "01_geometry/cad_clean.step",
  "report": "01_geometry/cad_clean_report.json",
  "action": "run",
  "min_face_area": 0.01,
  "min_edge_length": 0.5,
  "sew_tol": 0.01,
  "vol_tol_pct": 2.0
}
```

## 动作

| action | 作用 | 输出 |
|---|---|---|
| `analyze` | 只体检：面/边/实体数、自由边、非流形边、短边、有效性、闭合性、体积 | 仅报告 |
| `repair` | 逐轮放大容差 `fix` + 壳转实体（Solidify） | 模型 + 报告 |
| `cleanup` | 共面合并 → 碎面删除（Defeaturing）→ 短边容差修复，每步有回滚闸门 | 模型 + 报告 |
| `detect` | 实体两两干涉体积、最小间隙、抽样壁厚（近似口径） | 仅报告 |
| `run` | repair + cleanup + detect 全流程 | 模型 + 报告 |

## 工作流程

1. `analyze`：确认输入是否有效、是否闭合、自由边/短边数量，并记录体积基准。
2. 含装配时先 `detect` 看干涉与间隙，判断是设计意图还是建模误差，再决定是否清理。
3. 需要交付模型时执行 `repair` 或 `run`；破坏性操作只对副本生效，原始文件不改。
4. 读报告 `verdict`：`pass=false` 时必须处理 `reasons`（无效、实体减少、闭合丢失、自由边未修复、体积超差），不能把“已导出”当作“已修复”。`warnings` 中的干涉/间隙/壁厚需向用户确认设计意图。

## 硬性约束

- 体积变化默认阈值 2%；超阈值视为清理破坏了设计意图，必须回退或说明原因。
- 面数减少必须伴随有效性、闭合性、实体数与体积验收，任一不满足就回滚该步。
- 开口壳/曲面模型不会被强行封闭；`run` 后仍有自由边即判失败，报告中给出剩余条数。
- 壁厚为“面形心到其余面最近距离”的近似估算，只用于筛查薄壁，不能作为精确壁厚结论。
- 尺寸阈值与模型单位一致；默认按 mm。STEP/IGES/BREP 走 B-rep 流程，STL 仅体检不修复。
- 参数含义、SC 功能对应、阈值口径与失败处理见 `references/geometry-cleanup.md`，需要时用 `read_file` 读取。
