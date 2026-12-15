# QFLUX 设置与后处理速查（实测）

细节、报错原文与对照实验见 `references/qflux-handoff.md` 第 1、6、7、8 条。

1. 带单位量不要直接写 `.value`（那是标准单位）；优先 `setValue(值,"单位名")`，无此方法再填换算值。
2. `rotate.axis` 必须传 `list[float]`，`velocity` 不要直接赋 float，两者在同一次 `ICmdSetRigidBody` 提交。
3. 值为 `None` 的字段无法直接赋值时，必须改用 case JSON 回灌：导出 → 改 `const` → 导入 → 再导出回读。
4. 出口流量必须先提交 `bd.CBCFlowRate()` 类型（outFlow=1、flowType=1），宿主生成 `volumeRate` 后才能改值。
5. 导出云图前必须置 `attribute.highlight = False`，取景必须手设 `ParallelScale`。
6. 曲线窗口每次导出前必须先删再建；后处理对象不随工程保存，必须由脚本重建。
