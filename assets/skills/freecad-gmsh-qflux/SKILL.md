---
name: freecad-gmsh-qflux
description: "使用 FreeCAD/OCC 与 Gmsh 完成 CFD 几何清理、流体域及旋转区建立、分区网格和米制导出，并在本机 QFlux 验证全部网格区、边界名称与工程回读。用于 CAD 到 QFlux 的前处理、Gmsh 导入兼容和分区丢失问题；附七叶风扇可复现示例，不包含 CFD 求解或气动设计优化。"
metadata:
  version: "1.2.9"
---

# FreeCAD → Gmsh → QFlux CFD 前处理

将 CAD、网格物理分组和 QFlux 内实际识别的对象对应起来。交付依据是落盘后独立回读的尺寸、名称、归属和面数，不以命令返回成功或软件启动替代验证。

## 按任务选择资料

- FreeCAD 的 Part.makeCylinder 返回 Shape，不要给它设置 Label；命名时创建 Part::Feature、赋值 Shape，再设置文档对象的 Label。

- 首次运行或换电脑：读 [环境与软件职责](references/environment.md)，复制 `assets/environment.example.json` 到仓库外，填写目标电脑路径后执行 `scripts/probe_environment.py --profile <配置文件> --check-imports`。不要把一台机器的路径或 Python ABI 当作其他电脑的默认值。
- 建模、几何清理、流体域或网格生成：读 [几何与网格流程](references/geometry-meshing.md)。涉及真实工况的网格策略时，结合可用的 `cfd-preprocessing` 技能；本技能自身包含必要的几何和命名验收约束。
- 米制导出、QFlux 中只显示一个区或边界缺失：读 [QFlux 交付与检查](references/qflux-handoff.md)，使用通用检查工具 `scripts/qflux_handoff.py`；这是 Agent 本地文件，不能用厂商 get_qflux_skill 读取。已有固定动作回执时无需查手册；仅自行编写 API 脚本前查「调用高频坑点」。
- FreeCAD 的 Part 长度以 mm 给出，不能将以 m 表示的长度直接传给 Part。独立回读 STEP 的毫米包围盒，与米制 CGNS 换算后比较。
- 圆管内流的结构化六面体网格：参考 [参数化五块 O 型模板](assets/pipe_ogrid.geo)，仅按实际长度、半径与分段数调整，勿增加无效的 Mesh.GenerateBoundaryLayer 选项；不用四面体导出器处理 HEX8。Transfinite Curve 填“单元数 + 1”；挤出四边形的返回顺序是顶面、体、侧面，不能把顶面编号当作体。按各块单元数、边界名/面数、共形性和最小质量独立回读。不能把仅含面、无命名的诊断网格当作交付网格。
- 该模板需交付 CGNS 时，先用 run_mesh 生成 02_mesh 内的 MSH；不要假设 Gmsh 支持 CGNS 或保留原物理组。Windows x64、FreeCAD bin 含 vtkcgns-9.3.dll 时，在案例根用 run_command 调用技能内 [单区 HEX8 导出器](scripts/export_hex_cgns.py)。参数示例见[说明](references/qflux-handoff.md#单区结构化圆管)。返回的 input、expected 交给 qflux_validate，通过后才能按工程配置导入 GUI。
- 复现本次风扇或适配脚本：读 [七叶风扇示例与运行方法](references/fan-example.md)。`run_fan_example.py` 是这份特定风扇的运行器；其他零件需要重建零件映射、流体域方案及边界清单。
- 小案例回归、验收口径或耗时对比：读 [圆柱绕流 2D 标准案例](references/standard-case-cylinder2d.md)，按其参数基线与后处理固定动作执行，并用 `write_files` 一次落盘脚本与参数文件。
- 排查宿主连接、MCP 工具缺失、脚本执行链路或 API 声明不一致：读 [qflux-mcp 调用链与数据流](assets/qflux-mcp-architecture.md)，按其中的分层职责与失败分支定位，不凭工具名猜实现。
- 实时 GUI：优先使用 `qflux_execute` 已声明的固定动作，参数按本机 schema。新建单区、无运动和接口的稳态等温不可压层流工程时，米制 CGNS 验收通过后用 `init_project`（已包含导入，无需先写 setup）；物性用 `set_material`，入口/出口/壁面类型用 `convert_boundary`，保存用 `save_project`。只有固定动作确实不覆盖的操作才用脚本；不重复查询已取得的证据。需要厂商配方时按需读 `get_qflux_skill` 的 `references/02-post-recipes.md`、`03-solver-recipes.md`、`05-pitfalls.md`；本技能只补官方未覆盖的实测项（CGNS 转换、MSH 丢组、单位写入、axis 写法、case JSON 回灌）。

## 工作约定

1. 从当前文档建立独立快照，记录模型坐标单位、研究范围和需要保留/删除的几何特征。既有项目参数优先；未知转速、流量、压力、湍流与 y+ 不补猜测值。默认交付 m；输入单位必须有几何尺度或 CAD 元数据证据。
2. 使用 FreeCAD/OCC 处理 STEP/实体布尔与封闭性。孔洞、槽、圆角、倒角和装配间隙按流动影响及用户指令决策；不能把“有缝”直接等同于坏几何。记录修改位置和体积/面积/最小间隙变化。
   基础有效/封闭后仍需按风险检查 BOP 自交、曲面参数、补面外形与 STEP 独立回读；`removeSplitter()` 不等于去倒角。失败候选不能作为最终清理版，参见几何参考中的深度检查。
3. 旋转流体域是包络扣除真实固体后的体积。参考包络与显示剖切体不进入体网格。检查区域无重叠、无遗漏、接口两侧面积一致和法向相反。
4. 在 Gmsh 中显式创建 Physical Volume / Physical Surface，并检验全部流体边界均有名称。导入 STEP 或布尔运算后不沿用旧面编号；按邻接、面积、形心与曲面性质恢复标签。边界名以 [边界命名表](references/boundary-names.json)（命名策略 v0.1.59）为准：除入口、出口和进出口交界面外，壁面统一用 `Wall`，旋转参考系按网格区声明，不按部件或逐面命名；`wall_*`、`Wall_rotating` 等旧名只读兼容并须提示迁移。
5. 默认保持已有网格，只在需要时重划。先检查正体积、重复单元、非流形、边界覆盖和接口邻接，再报告最差质量与位置。没有边界层时明确用途及限制。
6. 针对本机 QFlux 的多区交付，优先显式多区 CGNS，再保存原生 QFX。MSH 2.2 ASCII 可解决格式兼容问题，但“可解析”不代表所有 physical groups 都被恢复。
7. 将预期区域/边界清单与 QFlux 管理器实际读数逐项比较，保存后在新进程回读。输出全部名称、面数、所属网格区和 m 制尺寸。一个流体求解计算域可以包含多个网格区，不人为拆成多个求解计算域来增加显示数量。

## 不混淆三种完成状态

| 状态 | 必要证据 |
|---|---|
| 边界识别完成 | QFlux 实际名称集合、归属、边界面数与导出清单一致，QFX 回读保持 |
| 接口连接完成 | 实际静止侧/旋转侧关系与持久化设置可核查；只设 Interface 类型不算配对成功 |
| 旋转工况就绪 | 旋转网格区、轴、原点、转速/方向和壁面参考系设置正确；转速未知时只能交付几何/网格 |

若 `interfaceGroup` 导出为空，不推断接口已经配好，也不推断该版本绝对无法耦合；报告当前 API 能验证到的状态。不要为绕过接口错误擅自开启能量方程。

## 工具与范围

- FreeCAD GUI 用原生宏/Qt 事件循环连续展示步骤；批量 OCC 运算可交给 FreeCADCmd，并定期读进度。无用户要求时不人为逐步暂停。使用现有 GUI 时先确认目标文档。
- QFlux Python API 的独立进程不等于控制正在打开的 GUI。只用已安装版本的公开 API/类型声明；GUI 交互在相应工具可用时再使用 `computer-use` 技能。缺少桌面操作工具时不要伪称完成了界面点击。
- Blender 仅在三角网格修复、可视化等任务实际需要时加入，不是这条已验证 BREP/CGNS 工作流的必需依赖。
- 软件和计算在用户指定位置运行。本机已满足需求时不再寻找远程连接；此技能不自带 SSH、凭据或外部传输。
- 模板脚本复制到新工作目录后运行，保护原始模型和已交付文件。处理失败保留日志/中间结果并定位阶段，避免无变化重复尝试。

## 交付

交付清理记录、CAD/流体域、命名清单、网格质量、米制 CGNS/QFX 和实际导入/回读报告。按当前任务范围选择所需产物，指出接口、旋转工况、边界层和网格无关性尚未完成的部分。可用新工程路径正常启动 GUI 供用户查看；只有已读取的文件/窗口信息才作为打开成功证据。


## 已整理的任务经验
用户审阅过的适用经验见 references/agent-experience/README.md。执行前按软件文件标识与任务特征检索；经验不能替代当前接口声明、产物回读和工程验收。

### 本机定常风机诊断（Local03）

先在独立副本用本机 `pyQFlux` 回读工况、网格、监测面和受力壁面。对单流体区域、三维定常等温 k-ε、恒密度、单轴旋转、压力入口与固定体积流量出口的 HDF5 QFX，可用 `python scripts/fan_policy.py <工程.qfx>` 只读预览（需要 h5py）。脚本以区域、边界 ID、方法及变量联合匹配；不凭监测名猜测。旧格式、UDF、变密度、多转子、轴心或扭矩面不明确时停止，请人工核实。**不要把模型输入、静压或固定出口代入自由送风量或总压升。**

只有用户已授权本地副本时，才可显式加 `--prepare <全新目录> --pyqflux <本机绝对路径/pyQFlux.exe>`。仅补缺少的进出口面积加权总压和两侧质量流量，在新目录 `verified/` 独立另存并检查设置，不会求解。仍要独立打开核对模型、转轴、单位、受力面、停止条件及签名；不得利用副本绕过预检或重投保护。确认后将 `.qfx` 与同名 `.fan.json` 一起放到新案例的 `03_project/verified`，按实际设置更新 setup 与网格证据。阈值是本案筛查建议，需在提交前确定。

`qflux_job` 的 `status`/`monitors`/`verify` 及结果页可读 `fan_diagnosis`。总压升=出口总压−入口总压；观察入口质量流量换算的体积流量、带符号轴向扭矩和两端质量守恒，同时对照固定出口设定。比较相邻连续两窗各自极差/绝对均值和窗均值漂移，核对全部启用残差。任何缺步、错列、错指纹、未完成核验都不能当作稳定。不因诊断自动续算。先给出最小修复和证据，再由用户决定是否另开副本。

单圆管筛查：`qflux_precheck` 读取单实体 STEP 解析圆截面和一阶六面体网格的双端 QUAD4 真实面积，不用包围盒代替面积。`qflux-agent.exe --mesh-study <粗案例绝对目录> <中案例绝对目录> <细案例绝对目录>` 只读复核三个已签收的等工况定常层流圆管，检查周向与体网格加密、压差与入口流量变化。仅代表所测工况的敏感性，不是 GCI 或风机网格无关性证明。
