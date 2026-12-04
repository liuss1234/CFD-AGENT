# 用户审阅过的任务经验

以下均有任务证据来源；适用性仍需核对，不替代当前工具声明与工程验收。

## MCP 脚本异常时先探活 GUI 通道
- 类别：已验证操作（非工程验收）
- 范围：本次 Windows GUI 实时宿主 gui-49668 的启动测试；仅覆盖两条调用记录，不涉及求解或网格验收。
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:f33cd70c4ad1dd6d9f08581a1f7f722d8c4b3832c19ee0240667b3a742c054aa; qflux=QFLUX.exe:de9edf9de1b86a4c689ff55d55d215b8b2921c24496bf1e2687f507abd310656; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:5a3d78f28b4ad7ce93bdd6b18c6aace81cbded5807b7382e624ea44bdd693d5d
- 经验：日志显示 MCP run_qfx_python 执行报 TypeError: 'str' object is not callable；同次 qflux_execute 实时 GUI 调用返回成功。只能确认该次调用差异，不能据此推断失败根因或工具固有限制。（底层工具/版本）
- 建议：先用一条最小 qflux_execute 实时 GUI 指令探活，再执行较长脚本。
- 来源任务：20261129-141311-1795932791523355000；证据编号：[1, 2]；摘要 SHA256：9ff70f1dcc4c17a934b1d399aa2491ccb555732b9cf8abdd0409805984954190

## 读取湍流设置回显枚举
- 类别：已验证操作（非工程验收）
- 范围：同次初始测试；仅针对 ICmdSetTurbulence 的命令回显，未包含求解、收敛或网格验收。
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:f33cd70c4ad1dd6d9f08581a1f7f722d8c4b3832c19ee0240667b3a742c054aa; qflux=QFLUX.exe:de9edf9de1b86a4c689ff55d55d215b8b2921c24496bf1e2687f507abd310656; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:5a3d78f28b4ad7ce93bdd6b18c6aace81cbded5807b7382e624ea44bdd693d5d
- 经验：成功调用回显为 after ICmdSetTurbulence: CTurbLaminar | CTurbulenceModelTurbulenceMethod.Laminar，可作为该次设置回显证据。（参数传递）
- 建议：执行湍流设置后保存并读取回显中的模型枚举。
- 来源任务：20261129-141311-1795932791523355000；证据编号：[2]；摘要 SHA256：9ff70f1dcc4c17a934b1d399aa2491ccb555732b9cf8abdd0409805984954190

## 校验器调用前确认输入存在
- 类别：失败事实与避坑
- 范围：使用 qflux_validate 进行 QFlux 交付验收时
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:f33cd70c4ad1dd6d9f08581a1f7f722d8c4b3832c19ee0240667b3a742c054aa; qflux=QFLUX.exe:e944de6cc3534930858b12bd42ce0306019d4e6bc7564edc62494645f176ea55; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：记录 8 显示：验收输入必须是已有 QFX/CGNS/MSH 文件，expected 必须是已有 JSON 清单；本次因输入前置条件不满足直接失败，未产生网格验收结论。（底层工具/版本）
- 建议：调用前先确认网格文件与 JSON 清单路径均存在。
- 来源任务：20261130-162910-1796027350717223600；证据编号：[8]；摘要 SHA256：306a833afa2e01b3e0f539d44b5f0d4c2bfe369b73009f5264641b9995fedc6f

## 后台回读通过不等于 GUI 更新
- 类别：已有验收证据
- 范围：qflux_validate 独立后台只读验收返回 passed=true 时
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:f33cd70c4ad1dd6d9f08581a1f7f722d8c4b3832c19ee0240667b3a742c054aa; qflux=QFLUX.exe:e944de6cc3534930858b12bd42ce0306019d4e6bc7564edc62494645f176ea55; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：记录 11 仅确认该文件回读的边界数、单位、分区数和四面体数等清单结果，并明确不证明接口耦合、收敛或当前 GUI 已更新。（底层工具/版本）
- 建议：交付说明引用检查报告，并把结论限定为文件回读。
- 来源任务：20261130-162910-1796027350717223600；证据编号：[11]；摘要 SHA256：306a833afa2e01b3e0f539d44b5f0d4c2bfe369b73009f5264641b9995fedc6f

## 打开结果文件只确认文件身份
- 类别：已验证操作（非工程验收）
- 范围：qflux_execute 返回 opened 与 currentResult 路径时
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:f33cd70c4ad1dd6d9f08581a1f7f722d8c4b3832c19ee0240667b3a742c054aa; qflux=QFLUX.exe:e944de6cc3534930858b12bd42ce0306019d4e6bc7564edc62494645f176ea55; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：记录 6 仅证明实时 GUI 打开了结果文件并回显 currentResult 路径，未提供收敛、残差或网格验收证据。（底层工具/版本）
- 建议：记录该路径用于文件身份核对，不据此宣称计算完成或验收通过。
- 来源任务：20261130-162910-1796027350717223600；证据编号：[6]；摘要 SHA256：306a833afa2e01b3e0f539d44b5f0d4c2bfe369b73009f5264641b9995fedc6f

## QFlux 导出参数类型失败时先核对绑定签名
- 类别：失败事实与避坑
- 范围：适用于 run_qfx_python 调用 QFlux 导出 API；仅限本次失败记录，不代表版本或工具固有限制
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:f33cd70c4ad1dd6d9f08581a1f7f722d8c4b3832c19ee0240667b3a742c054aa; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：失败记录显示 TypeError: incompatible function arguments：绑定声明支持 ICmdExportFileParameter 与字符串序列，实际传入对象和 [0]；只能确认参数传递与签名不匹配，不能推断 QFlux 不支持导出或版本问题（参数传递）
- 建议：按绑定声明改写参数类型后，先用小样本导出并回读落盘文件
- 来源任务：20261202-221202-1796220722790544400；证据编号：[6]；摘要 SHA256：8624c614fbbae68df0bc73cab7e44b1df04fc398fdc55800529e6c3b2d732e95

## 实时GUI切片后回读对象名
- 类别：已验证操作（非工程验收）
- 范围：仅当前实时GUI宿主会话；切片对象存在不代表求解收敛或网格验收通过
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:f33cd70c4ad1dd6d9f08581a1f7f722d8c4b3832c19ee0240667b3a742c054aa; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：工具返回 ok，回读 names 含 slice-zmid 并给出范围元数据，可确认该切片对象已在当前会话创建；本次未做独立收敛或网格检查。（底层工具/版本）
- 建议：创建切片后读取并记录 names 与范围元数据，仅用于对象身份核对。
- 来源任务：20261202-225418-1796223258668207900；证据编号：[1]；摘要 SHA256：74030615320fbf020b2ebbc08d7fe710e0234ad172bb2410ae2b72575ab896d5

## 导出图像后独立核对落盘文件
- 类别：已验证操作（非工程验收）
- 范围：仅本次导出路径与文件身份；不据此宣称求解完成或结果有效
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:f33cd70c4ad1dd6d9f08581a1f7f722d8c4b3832c19ee0240667b3a742c054aa; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：导出调用返回 ok、path 和 bytes，但日志未显示独立文件回读；不能把导出返回成功或字节字段直接当作文件验收。（底层工具/版本）
- 建议：对导出路径做存在性和非零大小回读，再引用检查报告。
- 来源任务：20261202-225418-1796223258668207900；证据编号：[2]；摘要 SHA256：74030615320fbf020b2ebbc08d7fe710e0234ad172bb2410ae2b72575ab896d5

## 实时GUI结论限定当前宿主
- 类别：已验证操作（非工程验收）
- 范围：适用于实时GUI执行结果；不能外推到其他宿主、后台任务或后续会话
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:f33cd70c4ad1dd6d9f08581a1f7f722d8c4b3832c19ee0240667b3a742c054aa; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：两条结果均标明执行方式为实时GUI、目标宿主为 gui-20268；结论应限定在该宿主会话内。（底层工具/版本）
- 建议：归档时记录执行方式与目标宿主标识，并随证据限定结论范围。
- 来源任务：20261202-225418-1796223258668207900；证据编号：[1, 2]；摘要 SHA256：74030615320fbf020b2ebbc08d7fe710e0234ad172bb2410ae2b72575ab896d5

## QFlux 保存接口按报错签名调用
- 类别：失败事实与避坑
- 范围：仅限本次通过 qflux-mcp 的 run_qfx_python 调用 ICmdSaveCaseParameter/ICmdSaveCase；错误只证明该次实参组合被 Python 绑定拒绝，不能据此判定版本缺陷或根因。
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：两条 TypeError 分别列出支持签名：一条需要参数对象与枚举，另一条只接受单个参数对象；本次传入整数或额外枚举位置参数均失败。（底层工具/版本）
- 建议：调用前先按该绑定报错列出的签名构造参数，并用最小调用验证；未通过前不继续保存流程。
- 来源任务：20261203-181539-1796292939327583500；证据编号：[12, 14]；摘要 SHA256：7c9134fbe944c3223fe3e8f0ef508c888170248e79cf7bb92012ca776a04d0c3

## 求解运行中状态不能视为完成
- 类别：失败事实与避坑
- 范围：仅适用于本次 qflux-mcp 返回的求解任务状态；State、ExitCode 与消息语义不得外推到其他宿主或工具。
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：一条成功返回显示 Message 为 Solver is running；随后调用超时且 MCP 服务 tools/call 超时，不能据此判断求解完成或失败。（归属待确认）
- 建议：记录 TaskId 与 State，待 MCP 服务恢复后重新查询同一任务，再决定保存或后处理。
- 来源任务：20261203-181539-1796292939327583500；证据编号：[17, 18, 19]；摘要 SHA256：7c9134fbe944c3223fe3e8f0ef508c888170248e79cf7bb92012ca776a04d0c3

## 解析 run_qfx_python 的 stdout 业务结果
- 类别：已验证操作（非工程验收）
- 范围：适用于该 MCP 以 stdout 字符串包装 JSON 的读取调用；外层成功只证明传输完成，不代表业务字段已核验。
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：本次外层 ok:true 时，实际业务 JSON 位于 stdout 字符串中，需要二次解析才能取得对象字段。（底层工具/版本）
- 建议：回读后先解析 stdout 为结构化对象，再核对键名与字段，不直接引用外层 ok。
- 来源任务：20261203-181539-1796292939327583500；证据编号：[16]；摘要 SHA256：7c9134fbe944c3223fe3e8f0ef508c888170248e79cf7bb92012ca776a04d0c3

## 交付前跑独立终检
- 类别：已有验收证据
- 范围：本次 cow_on_cylinder 融合实体，FreeCADCmd 可执行且 final_check.py 已成功运行
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：preview 退出码 0 只记录工具窗口启动；同一文件 final_check 才提供实体数、壳体数、面边数、isClosed、isValid、BOP、包围盒与体积等交付依据。（底层工具/版本）
- 建议：落盘后运行 final_check.py，记录闭合、有效、BOP 与体积/包围盒，再决定交付。
- 来源任务：20261203-185020-1796295020035765500；证据编号：[3, 10]；摘要 SHA256：9dce26465a38b66022217b50cdfe44b76758c9282f8e462c4c1922e50c57ff60

## 导出提示不等于工具成功
- 类别：失败事实与避坑
- 范围：run_qfx_python 返回 RuntimeError 且错误文本同时包含“场景 JSON 已导出”时；不验证文件完整性。
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：日志显示该次调用仍被工具标记为失败，错误文本中的“已导出”不能作为成功或可继续回读的依据。（底层工具/版本）
- 建议：保留错误文本与行号，独立检查导出 JSON 是否落盘且可解析，再决定重试或继续。
- 来源任务：20261204-124706-1796359626265692100；证据编号：[19, 20, 21, 25]；摘要 SHA256：f7f61d02b4f2329dcd1834f390c245996fdf051b30850627d8143bedccd5631b

## MSH 2.2 ASCII 元素连接偏移修正
- 类别：失败事实与避坑
- 范围：仅限本次 verify_mesh.py 对 MSH 2.2 ASCII（binary=0、dsize=8）的元素解析；不推广为其他 MSH 版本规则。
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：连接段使用 p[4+ntags:] 时脚本先后出现拆包与后续索引错误；改为 p[3+ntags:] 后脚本完成声明/解析节点单元计数、物理组及边界面积输出。（底层工具/版本）
- 建议：下次解析前先打印首个元素行和 tags 数，按本次格式修正连接偏移后重跑校验。
- 来源任务：20261204-141800-1796365080145263100；证据编号：[6, 7, 8, 9]；摘要 SHA256：e6f1c61685cbb975779f84b6901d5ee11a28ae131c6abfe95cc547750e504fce

## physical surface 未知面警告不可忽略
- 类别：失败事实与避坑
- 范围：本次 run_mesh 预览任务退出1且输出末尾出现 physical surface 4 加入 unknown surface 的警告；不推断其他任务或工具版本的根因。
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：该警告与退出1同现；另一次 run_mesh 退出0，但不能据此认定该警告消失或物理组面归属正确。（底层工具/版本）
- 建议：出现该警告时保留日志，落盘后独立解析 physical group 名称与面数，并与几何面 tag 对照。
- 来源任务：20261204-141800-1796365080145263100；证据编号：[2, 5]；摘要 SHA256：e6f1c61685cbb975779f84b6901d5ee11a28ae131c6abfe95cc547750e504fce

## 实时模式禁用独立进程启动
- 类别：失败事实与避坑
- 范围：QFlux 实时 GUI 模式且需操作当前窗口时
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：日志明确实时模式禁止用 run_command 启动独立 QFLUX/API 进程；该进程不会同步当前窗口，连接失败也不能回退后台。（底层工具/版本）
- 建议：改用 qflux_execute 或已绑定 GUI 的 MCP 工具操作当前窗口。
- 来源任务：20261204-142542-1796365542115917900；证据编号：[5]；摘要 SHA256：4ab69e138d253fd2f429361cad365581b38d719ea19fad98c522c9d79e125460

## 区分只读验收与 GUI 状态
- 类别：已有验收证据
- 范围：QFlux 落盘网格只读验收；不用于 GUI 更新、接口耦合或收敛结论
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：独立后台只读验收通过会返回边界数、区数、单元数和单位，并明确不证明当前 GUI 已更新、接口耦合或收敛；GUI 实时回读与后台验收需分开记录。（底层工具/版本）
- 建议：交付记录以 checked=true 的独立只读验收为准，并注明其不覆盖 GUI 与求解结论。
- 来源任务：20261204-142542-1796365542115917900；证据编号：[16]；摘要 SHA256：4ab69e138d253fd2f429361cad365581b38d719ea19fad98c522c9d79e125460

## 同脚本退出码1后又0，不能直接采信
- 类别：失败事实与避坑
- 范围：仅限本次日志：同一命令 04_results/post/post_process.py 由 FreeCAD 自带 python.exe 执行；不推广到其他脚本、机器或网格。
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：同一脚本首次退出码1，第二次退出码0；两次输出末尾均出现端口统计和 vtu/mesh cells 匹配信息，但首次失败记录仍在，退出码0不能证明失败原因已消除或结果已通过验收。（归属待确认）
- 建议：下次先保存两次完整输出并对比差异，再对落盘结果做 checked=true 的独立只读验收；不要直接用第二次 exit 0 当验收。
- 来源任务：20261204-173705-1796377025246270500；证据编号：[1, 2]；摘要 SHA256：11191651be721dafb8b3bce61bb71f55a0154834443b5ad94412f06efd3e5f36

## qfxPyApi 打开数据参数签名不匹配
- 类别：失败事实与避坑
- 范围：本次通过 mcp__qflux-mcp__run_qfx_python 调用 qfxPyApi 的 ICmdOpenDataParameter/ICmdOpenData；仅限该实时 GUI 宿主与本次调用，不推广为工具固有限制
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：id2 报 ICmdOpenDataParameter 支持签名与实参对象+[] 不匹配，id3 报 ICmdOpenData 支持签名与实参对象+False 不匹配，均触发 TypeError；这是本次传参与签名不一致，不能据此断言 QFlux API 固有限制（参数传递）
- 建议：下次调用前先核对可用函数签名，只传签名允许的实参，不追加空列表或布尔，并保留失败输出
- 来源任务：20261204-183903-1796380743875538400；证据编号：[2, 3]；摘要 SHA256：360bb41e7364b31d0b9937374142b1658ea20124a294704b1118068c5dfbfa01

## 实时 GUI 查看表面压力的成功调用链
- 类别：已验证操作（非工程验收）
- 范围：已绑定 GUI 的 qflux-mcp 实时会话，且已有结果数据可打开；不覆盖求解收敛、单位或独立验收
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：id4 成功打开结果数据并返回结果路径与边界数，id5 返回 zoneFace/zoneFaceGroup，id6 设置标量 Pressure 并返回标量 ID、面数与 visibleOk，id7 读取标量 ID 与坐标；这些调用均 ok=true 但 checked=false（底层工具/版本）
- 建议：下次按“打开已有结果数据→设置或读取 Pressure 标量→读取面/点信息”执行，另存返回值，不把 ok=true 或 visibleOk 当交付验收
- 来源任务：20261204-183903-1796380743875538400；证据编号：[4, 5, 6]；摘要 SHA256：360bb41e7364b31d0b9937374142b1658ea20124a294704b1118068c5dfbfa01

## 后台只读验收并落盘报告
- 类别：已验证操作（非工程验收）
- 范围：仅本次已落盘网格/边界数据的独立回读；不更新 GUI、不保存输入工程，不替代求解验证
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：qflux_validate 后台只读验收通过并生成检查报告；该次操作未改 GUI、未保存输入工程（底层工具/版本）
- 建议：需要独立验收时，用后台只读校验并落盘报告，不动当前 GUI 和输入工程
- 来源任务：20261204-203638-1796387798591666000；证据编号：[1]；摘要 SHA256：645b93bb74f3dabc765dd4b6ec6323be5d61f2ad245e5c48005c58fe003eaeca

## 验收通过不等于接口收敛或 GUI 更新
- 类别：已有验收证据
- 范围：本次 qflux_validate 报告显示 passed=true 时，只覆盖落盘边界/区域/网格回读
- 文件标识：软件文件标识（不是版本验收）：platform=windows;gui=true; geometry=FreeCADCmd.exe:c78d063921cdb6774b33977d89881a8455b51526bcc7a4bb4f0264569b527853; mesh=gmsh.exe:d6be805b478a56c6dfae081285f8ba9cd916ddd1e4ddc5bcf97b0a250f7de962; qflux=QFLUX.exe:e1d7b5d4e7fe58e7dba3ae059ef87dc6df245daf76bc41d42c0223c8b3f83105; mcp=qflux-mcp; mcp-qflux-mcp=qflux-mcp.exe:a274277b8420ba9fc0362719d1a6f34b2754cade20524c91deb4e90a234b7508
- 经验：日志明确该结果不证明接口耦合、收敛或当前 GUI 已更新（Agent 调度/解析）
- 建议：交付报告须列出这些未证明项，避免被当作求解或 GUI 验收
- 来源任务：20261204-203638-1796387798591666000；证据编号：[1]；摘要 SHA256：645b93bb74f3dabc765dd4b6ec6323be5d61f2ad245e5c48005c58fe003eaeca
