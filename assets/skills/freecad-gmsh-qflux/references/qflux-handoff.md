# 米制转换、QFlux 命名与原生工程交付

> **官方技能优先**：QFLUX 安装目录自带 `qflux-skill`（`SKILL.md` + 7 份 references），可用 MCP 工具
> `get_qflux_skill("references/02-post-recipes.md")` 直接读取。切片、云图变量、色带值域、原生窗口导图、
> 求解控制、边界与材料设置**一律以官方配方为准**；本文件只保留官方未覆盖的实测补充
> （CGNS 转换、MSH 丢物理组、命名表、单位写入、axis 写法、case JSON 回灌）。

## 单区结构化圆管

模板坐标是 **m**。先取得当前案例的合格 MSH，再导出 CGNS，不要改文件后缀、把 HEX8 交给 TET4 导出器或靠丢弃命名组修复导入问题。以下方法只覆盖有一个命名体区、全部为一阶 HEX8、外表面恰为 inlet、outlet、Wall 三组 QUAD4 的共形网格。

依赖：Windows x64、已验证的 FreeCAD 1.1 bin 下的 vtkcgns-9.3.dll（64 位索引），普通 Python x64 安装 gmsh、numpy、h5py。不是用 pyQFlux 执行导出。其他库须单独适配前缀、索引宽度与依赖项。

案例根目录中的 PowerShell 示例（FreeCAD 目录以 get_state 实际配置为准）：

~~~powershell
$export = Join-Path $env:APPDATA 'QFluxAgent\skills\freecad-gmsh-qflux\scripts\export_hex_cgns.py'
python $export 02_mesh/pipe.msh --units m --freecad-bin 'D:\Program Files\FreeCAD 1.1\bin'
~~~

模型调用 run_command 时直接传 Python 解释器，cwd 为案例根。args 数组依次传导出脚本绝对路径、MSH 相对路径、--units、实际坐标单位、--freecad-bin 和 FreeCAD 安装 bin 目录。输入是 mm 时明确用 mm，避免重复缩放。输出在 MSH 旁，禁止覆盖；换文件名需先重新生成同名 MSH。体网格和物理组不满足约束则停止，不猜测边界分类。

导出回读器检查 CGNS 的单位、坐标、类型、连接、面范围和归属，命令输出中 input 与 expected 是 qflux_validate 的两个参数。清单取自 MSH，还要对照设计尺寸、节点数和面数；导出成功不等于 QFLUX 回读成功，更不代表已求解。工程的 mesh.source_cgns 应指向本次核验的真实文件。

**入口类型需另验收。** 本机回读时 BCInflow 被映射为 CBCPressInlet（总压入口）。要求速度入口时先 inspect 检查类型；确需转换时用正式边界接口建立 CBCVeloInlet 并回读，再用 set_boundary 设置速度。固定动作只改已有常量，不能把总压入口自动改成速度入口。请同时核对出口表压、壁面、材料和流动模型。

## 名称与单位

名称使用无空格的稳定英文标识符。边界命名按 `references/boundary-names.json`（命名策略 v0.1.59）：只保留入口、出口、进出口交界面和统一壁面 `Wall`。`inlet` / `outlet` 被 QFlux 自动识别为进出口属于预期行为；用户关心的是每个边界独立可见、可选且名称完整。保存工程时显式设定 `Wall` 的壁面类别；旋转参考系按网格区（`reference_frames[].zone`）声明。

| 对象 | 本例名称 |
|---|---|
| 流体网格区 | `fluid_inlet`、`fluid_rotating`、`fluid_outlet` |
| 入口/出口 | `inlet`、`outlet` |
| 静止壁面（管壁、机框、电机壳、支撑） | `Wall` |
| 旋转参考系壁面（转子：叶片、轮毂、锥罩表面） | `Wall`（与静止壁同名，参考系由 `fluid_rotating` 区声明；同名跨区在 V-1 回读前被适配器与预检拒绝，待裁定） |
| 上游接口 | `interface_inlet_stationary` ↔ `interface_inlet_rotating` |
| 下游接口 | `interface_outlet_stationary` ↔ `interface_outlet_rotating` |

壁面只保留统一 `Wall`，不按部件或逐面划分：静止区内的管壁、电机壳、支撑与机框，以及旋转区内的转子接触面，全部并入 `Wall`；旋转参考系由网格区声明，不再写成独立壁面名。命名表只允许一类例外：内部旋转/静止交界面 `interface_rotor_stator_stationary` / `_rotating`（默认关闭，须 V-1 回读后显式启用），本例不使用。旧名只读兼容，见文末附录。

这些是本例命名，不能作为所有模型固定的 3 区/8 边界约束。通用检查脚本从外部清单读取期望对象。

mm → m 要对节点坐标乘 0.001。面积乘 1e-6，体积乘 1e-9。仅改单位标签不能替代缩放，已是米制的文件不能再次缩放。检查实际包围盒、至少一个已知尺寸和总流体体积。

## 格式经验

- 本例最初 MSH 4.1 binary 在目标导入路径未被正确解析；MSH 2.2 ASCII 可读。此结论是目标版本与当时路径的实测，不能泛化成所有 QFlux 都不支持 binary。
- 即便 MSH 能导入，物理分组可能未被该导入路径正确恢复。多区 CGNS 能显式表达网格区、区域内边界与接口节点对应关系，是本例推荐交换格式。
- 每个 CGNS Zone 使用自己的节点序号，接口节点在两区各存一份。各区节点数之和大于全局唯一节点数属于正常情况；检查的是实际几何和单元连接。
- 三角面按各区外法向写入，四面体为正体积。每个区的外表面只能归类一次，不能漏标或重复。
- `fan_example/export_fan_si.py` 使用本机 `qxcgns64.dll` 原生 C API 写 CGNS/HDF5。当前库的 `cgsize_t` 为 64 位，换库前须确认 ABI；不要因名称含 64 就假定所有 CGNS 库如此。
- 本机已验证 `cg_units_write(2,2,2,2,3)` 表示 kg、m、s、K、rad。长度坐标也实际缩放。按 CGNS 名称长度限制保持名称不超过 32 字节。
- 手工用 h5py 拼 HDF5 节点曾得到目标软件无法读取的文件。h5py 可用于独立回读，但不以“HDF5 可打开”证明 CGNS 合规。标准写入后还需 Gmsh 和 QFlux 回读。

### 本机 2026-12 实测：MSH 的 physical groups 必然丢失

- `qfxPyApi/qxcmd.pyi` 的 `fileTypeEnum` 只有 `msh`，没有独立的 `gmsh` 类型；界面「fluent file (*.msh …)」与「Gmsh file (*.msh)」只是文件过滤器，背后是同一个解析器，选哪个结果相同。
- 探针实验：两个相距 1 m、零连通的 1×1×1 立方体（289 节点，zoneA 414 tet + zoneB 378 tet，wallA 264 tri + wallB 258 tri）。`ICmdImportMesh` 导入后得到 1 个 `zone-0`（792 单元合并）、1 个 `bc-1`（522 面合并），`$PhysicalNames` 四条名称全部丢弃。两个体不连通仍被压成一区，说明导入器不按连通性分组，而是整体合并。
- 真实双区网格（3.59M 单元）同样只得到 `zone-0` 与 `bc-1`（25,016 面），与探针结论一致。
- 结论：MSH 路径只能做单区单面组的拓扑最小验证；双区 MRF 与命名边界**必须**用多区 CGNS，没有等价的 MSH 路径。
- 此处记录的是原多区案例的 `qxcgns340.dll` 配置，不是所有安装包的通用入口。不要手工用 h5py 拼节点。换库前须重新确认 API、ABI 与单位表；单区 HEX8 用上面的已验证适配器。
- 转换要点：只读打开 MSH，按 Physical Volume 拆 Zone；由正体积四面体统计三角面出现次数提取外表面（1 次=外表面，2 次=内部面，>2 次=非流形直接报错）；接口节点在两个 Zone 各存一份；每个 Physical Surface 只归入其实际作为外表面的那一区；写完后用 h5py 独立回读核对节点数、单元数、面数、包围盒与有向体积。
- 本机实测结果（历史记录，边界名为当时的旧命名，不代表当前命名表）：33 万单元双区网格转换为 14.6 MB CGNS，导入回读得到 `rotating_zone`（264,090 面）与 `static_zone`（447,858 面），以及 6 个命名边界（`interface_1`/`rotor`/`rod_1`、`interface_2`/`inlet`/`outlet`/`walls`/`rod_2`）；独立 h5py 回读 31 项检查 0 失败，界面几何位置核对 inlet 在 z=3.0 顶面、outlet 在 z=0 地面、walls 在 x/y=±2.0。按 v0.1.59 命名表，这类逐部件壁面名（`walls`/`rotor`/`rod_*`）现在统一为 `Wall`，旋转参考系改按网格区声明。

## QFlux 组织规则

同一流路的三个网格区在本例中放在一个流体求解计算域 `fluid` 下。旋转运动应分配给 `fluid_rotating`；不必为了显示三个网格区而创建三个独立求解计算域。

本机曾在跨独立求解计算域设置接口时提示 energy equation is off。不要因此开启能量方程；先检查区域组织是否符合物理问题。

`ICmdSetBoundaryPaired(..., CBCInterfaceBoundary())` 在此版本提示 target boundary condition is not a paired condition。`ICmdSetBoundaryInterfaceGroup` 可以改变边界类型，但当前导出仍有 `interfaceGroup=[]`；自动匹配也没有给出持久化分组证据。因此附带工具只设置/检查 Interface 类别，报告接口组数，**不承诺求解耦合已就绪**。需要接口设置时继续依据本机版本文档/GUI 实际状态操作和复核。

不要将 `interface_pairs` 这种脚本自己写入的预期列表当作已配对证据。有效验证应来自 QFlux 的实际对象/序列化设置，以及需要时的接口连接或守恒检查。

## 通用检查工具

`scripts/qflux_handoff.py` 使用独立 Python 3.8 进程，输入 CGNS 或 QFX 和期望 JSON。它验证：

- 完整网格区名称集合、节点数、体单元数；
- 每区边界名称、三角面数；
- QFlux 边界管理器名称、所属网格区与实际类别；
- 各区米制包围盒；
- 显式接口组和运动属性的实际数量，分别报告未验证的求解状态。

期望 JSON 的最小结构（省略具体数值时不能运行，以下为结构说明）：

```json
{
  "units": "m",
  "regions": {
    "fluid_zone": {
      "cells": 1,
      "nodes": 4,
      "bbox_m": [[0, 0, 0], [1, 1, 1]],
      "boundaries": {"Wall": 4}
    }
  }
}
```

实际使用 `si_export_check.json` 中的测量数据，不以这个结构示例作为模型参数。无固定区数、面数或管径。

```powershell
# 从本机配置读取 Python 和安装目录，不依赖原开发电脑路径。
$fanEnvironment = Get-Content local/fan-environment.json -Raw | ConvertFrom-Json
$handoffScript = 'skills/freecad-gmsh-qflux/scripts/qflux_handoff.py'

# 导入并保存为新的原生工程；网格与清单路径按实际导出位置填写。
& $fanEnvironment.python_qflux $handoffScript `
  'cases/fan_cfd_m.cgns' --expected 'cases/si_export_check.json' `
  --qflux-directory $fanEnvironment.qflux_directory `
  --output-dir 'cases/qflux_import_new' --save-project

# 在另一个进程打开刚保存的工程，再核对名称与尺寸。
& $fanEnvironment.python_qflux $handoffScript `
  'cases/qflux_import_new/project.qfx' --expected 'cases/si_export_check.json' `
  --qflux-directory $fanEnvironment.qflux_directory `
  --output-dir 'cases/qflux_reopen_new' --open-case
```

输出目录必须不存在，避免覆盖旧报告和工程。原生 API 会输出较多日志，建议重定向到单独日志文件；查看 JSON 时按字段解析，避免打印整行巨大 settings.json。`.qfx` 保存成功之后仍须独立回读。

## 版本依赖 API

以安装目录 `qfxPyApi/*.pyi` 为准。此版本已使用：`qxapp.initialize()`、`getActiveModel()`、`ICmdImportMesh`、`ICmdSetRegionName`、`ICmdSetRegionZone`、`ICmdSetBoundaryCondition(BC, Property)`、`ICmdSaveCase`、`ICmdOpenCase`、`ICmdExportCaseJson`。

保存采用 `fileType=1` 与 `ESaveCasePersistence.ProjectFile`；回读采用 `onlyLoadCase=True`。脚本未调用任何启动求解命令。

## QFlux API 调用高频坑点（2026-12 实测）

1. **实时模式不要用 `run_command` 启动独立 QFLUX/API 进程**：该进程不同步当前窗口，连接失败也不能回退后台；改用 `qflux_execute` 或绑定 GUI 的 MCP 工具。
2. **先探活再执行长脚本**：`run_qfx_python` 异常时，先用一条最小 `qflux_execute` 指令验证 GUI 通道，避免把通道故障误判为接口错误。
3. **按报错签名改参，不追加默认空值**：`ICmdOpenData` / `ICmdOpenDataParameter` 多传 `[]` 或 `False` 会失败；`ICmdExportFileParameter` 传“参数对象 + `[0]`”失败；保存类接口存在“参数对象 + 枚举”与“仅参数对象”两种签名，多传位置参数即 `TypeError`。
4. **外层 `ok:true` 不是业务成功**：业务 JSON 位于 `stdout` 字符串中，需二次解析后再核对键名与字段。
5. **导出/保存的成功提示不等于成功**：错误文本里的“已导出”不可作为依据；即使返回 `ok`、`path`、`bytes`，也要回读文件是否存在、非零、可解析。
6. **`Solver is running` 不是完成**：记录 `TaskId` 与 `State`，MCP 服务恢复后重查同一任务，再判断保存或后处理。
7. **退出码不可单独采信**：同一脚本首次 1、第二次 0 时，保留两次完整输出做差异对比，并对落盘结果独立验收。
8. **结论限定执行环境**：实时 GUI 结论绑定宿主标识（如 `gui-20268`）；后台只读的 `checked=true` 只覆盖文件回读，不证明 GUI 状态、接口耦合或求解收敛。
9. **对象创建后回读身份**：切片等对象创建返回 `ok` 后，回读 `names` 与范围元数据，以回读值作为创建证据。

## 宿主内设置与后处理实测经验（2026-12，AxialFan-4 / 1800 RPM / 60 CFM）

本节只记录**官方 `qflux-skill` 未覆盖**的经验。以下官方已覆盖，请改用 `get_qflux_skill` 读取，不要按本节推断：

| 主题 | 官方出处 |
|---|---|
| 切片创建与位置语义（`n·x = position`）、显式命名 | `02-post-recipes.md` R2、`05-pitfalls.md` 2/3 |
| 云图变量设置后必须 `buildField()` | `02-post-recipes.md` R3、`05-pitfalls.md` 6.2 |
| 色带值域是变量级、`ICmdSetPostScalarLegendRange` | `02-post-recipes.md` R5 |
| 原生残差窗口 / 后处理窗口 PNG（报告禁止离屏和重绘） | `02-post-recipes.md` R11/R12 |
| 求解启动、网格导入、结果文件打开 | `00-quickstart.md`、`03-solver-recipes.md` R7/R8 |
| 失败弹模态框、`ShadowDialog` 恢复 | `05-pitfalls.md` 6 |

以下结论来自本机 TF-QFLUX 上完整跑通的记录，优先于对 `qfxPyApi/*.pyi` 的静态推断；`.pyi` 只声明部分反射成员，查不到不等于运行期没有。

1. **带单位的量不要直接写 `.value`**：`.value` 读写的是标准单位原始值（角速度 rad/s、体积流量 m³/s），写 1800 会变成 17189 RPM。优先用 `variant.setValue(值, "单位名")`，如 `rot.velocity.setValue(1800, "RPM")`、`pri.volumeRate.setValue(60, "CFM")`；本机 `.pyi` 未声明该方法（属反射动态成员），若运行期报 `AttributeError` 再回退 `.value = 换算值`（RPM→rad/s 乘 π/30，CFM→m³/s 乘 0.0004719474432）。写入后用 `par.getUnitTypeCategory` / `getUnitNameList` 反查单位并换算回读，不以 `ok` 代替回读。
2. **导出云图前先置 `attribute.highlight = False`**，否则叶片型线与切面边缘会带红橙描边。
3. **取景必须手设 `ParallelScale`**：软件自动适配按整模型包围盒计算，单个切面会缩到看不清；按切面半径比例给值，不要保留兜底最小值。
4. **直接导出当前工程的 Residual 窗口**：不删除、不重建、不从监测数据重画。没有唯一的原生控件则标记缺图。
5. **后处理对象不随工程保存**：重开工程后先核对末场及原生窗口，不能拿旧图补缺。

6. **旋转区转速与轴必须成对写入**：`axis` 直接传 `list[float]`，`velocity` 只能走 `setValue(值, "单位名")`，两者改完后同一次提交：

   ```python
   rigid = pick(motion.rigidSystem.rigids, "rotor_Rotation")
   rot = rigid.rotate
   rot.axis = [0.0, 0.0, -1.0]          # 传 list，不要传 DoubleVector 等引用类型
   rot.velocity.setValue(1800.0, "RPM")  # 不要给 velocity 直接赋 float
   qxcmd.ICmdSetRigidBody(region_name, rigid_name, rigid)
   ```

   - `axis` 传 `DoubleVector`、`velocity` 直接赋 float，都会报 `TypeError: 运行时反射对象参数类型不匹配`；同一错误累计 3 次会触发工具冻结，整轮中断。
   - 提交后从 `model` 重新取刚体回读 `axis` 与 `velocity.value`，不复用提交前的旧引用。
   - 找不到运动块或刚体时，先回读 `motion.rigidSystem.rigids` 的名字再按名匹配，不要按下标猜。

换算自检值：60 CFM = 0.028316846592 m³/s；1800 RPM = 188.495559 rad/s。

7. **空（`None`）的函数型数值字段不能直接赋值**：新导入工程里 `rotate.velocity`、`pri.volumeRate` 读出来是 `None`。传 `float`、`variant(0)`、`doubleUnitValue()`、`txRotationVardefine()`、字典全部报 `TypeError: 运行时反射对象参数类型不匹配`；新建的 `txDefineAxisAngleVelocity()` / `bd.CBCFlowRate()` 内部字段同样是 `None`，`body.setRotate()` 返回的 `txDefineVelocity` 也一样。不要把这种失败归因为参数拼接错误或接口不存在，改用第 8 条。

8. **用 case JSON 回灌写空字段（本机实测可行）**：绕过反射层的唯一稳定路径，三步：

   ```python
   qxcmd.ICmdExportCaseJson(r"case_01.json")     # 1) 导出当前工程
   # 2) 本地改 JSON（这些键名已在导出文件里确认）
   #    转速：region[0].motion[0].rigidBodySystem.rigidBody[0]
   #          .custom.rotate.axisAngleVelocity.velocity
   #          .const = [1800.0]，initValue = 1800.0（unitType 1025 = RPM，直接填 RPM）
   #    流量：publicData.momentum.volumeRate.const = [0.028316846]（unitType 2816 = m³/s）
   qxcmd.ICmdImportCaseJson(r"case_02.json")     # 3) 导回
   qxcmd.ICmdExportCaseJson(r"case_03.json")     # 4) 再导出回读，不靠返回值判成功
   ```

   - 流量这一步要先让宿主生成字段：用 `bd.CBCFlowRate()` + `outFlow=1`、`flowType=1`、`directionType=1`、`referenceFrame=0` 调 `ICmdSetBoundaryCondition` 提交**类型**（不填值），导出后 `publicData.momentum` 里就会出现 `volumeRate` / `massRate`，此时再改 `const`。
   - `ICmdImportCaseJson` / `ICmdExportCaseJson` 只接受路径字符串；`ICmdOpenCase` 必须传 `ICmdOpenCaseParameter`（`caseFile` + `onlyLoadCase=True`），传字符串会报反射类型错误。
   - 实测结果：1800 RPM（unitType 1025）+ 60 CFM（unitType 2816）+ 轴 [0,0,-1] 写入并保存 `.qfx`，独立进程重开回读一致。

## 附录

### 历史兼容：旧名（仅只读兼容）

2026-12 之前的示例按下表逐部件命名壁面，现已废弃。旧名只在读取旧工程/旧清单时兼容，并须给出显式迁移提示，不得据此生成新模板。

| 对象 | 旧名称 | 现在应改为 |
|---|---|---|
| 转子壁面 | `wall_rotor`（脚本内为 `wall_rotor_rotating`） | `Wall`（参考系由网格区声明） |
| 静止部件壁面 | `wall_stator`、`wall_stator_rotating`、`wall_stator_stationary_outlet` | `Wall` |
| 管壁 | `wall_duct_upstream`、`wall_duct_rotating`、`wall_duct_downstream` | `Wall` |
| 上游接口 | `interface_inlet`（语义含两侧） | `interface_inlet_stationary` / `interface_inlet_rotating` |
| 下游接口 | `interface_outlet`（语义含两侧） | `interface_outlet_stationary` / `interface_outlet_rotating` |
| 内部交界面 | `if_rotor_stat`、`if_rotor_rot` 等 | `interface_rotor_stator_stationary` / `interface_rotor_stator_rotating` |

迁移规则：`wall_*` → `Wall`；`if_rotor_*` → `interface_rotor_stator_*`；`interface_inlet` / `interface_outlet` 分不清两侧参考系，读取时必须提示拆成 `_stationary` / `_rotating`，不得静默改名。
