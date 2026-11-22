# -*- coding: utf-8 -*-
"""汇总真实观察、复现说明和分类报告；不把测试驱动退出 0 当作业务全部通过。"""
from pathlib import Path
import csv
import hashlib
import json
import shutil
import subprocess
import sys

# 案例与报告分开，原始中文路径失败输入也保留。
ROOT=Path(sys.argv[1])
REPORT=Path(r"C:\Users\liuss\Documents\ChatGPT\AI智能体开发\CFD-Agent-Audit-20261121")
SOURCE=Path(__file__).resolve().parents[2]
TOLERANCE=1e-5
AGENT_TOLERANCE=1e-4


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def write(path,value):
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_text(json.dumps(value,ensure_ascii=False,indent=2) if not isinstance(value,str) else value,encoding="utf-8")


def table_rows(path):
    """只取实际监测表的数据行，迭代号必须可解析。"""
    result=[]
    for line in path.read_text(encoding="utf-8").splitlines():
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        parts=line.split()
        try:
            int(parts[0])
            result.append([float(value) for value in parts])
        except ValueError:
            continue
    return result


def main():
    observations=[]
    for root in [REPORT,ROOT]:
        for path in sorted(root.glob("observations-*.jsonl")):
            observations.extend(dict(json.loads(line),observation_file=str(path)) for line in path.read_text(encoding="utf-8").splitlines() if line.strip())
    lookup={row["id"]:row for row in observations if row["observation_file"].startswith(str(ROOT))}
    runs=[]
    for name,cores in [("baseline",2),("fine",2),("serial",1),("case with spaces",1)]:
        case=ROOT/"cases"/name
        data=case/"03_project/core/data"
        residual=table_rows(data/"fluid_main-Residual.dat")[-1]
        inlet=table_rows(data/"fluid_main-mass_inlet.dat")[-1]
        outlet=table_rows(data/"fluid_main-mass_outlet.dat")[-1]
        error=abs(inlet[1]+outlet[1])/max(abs(inlet[1]),abs(outlet[1]))*100
        fields=[p for p in data.glob("*.dat") if p.stem.rsplit("-",1)[-1].isdigit() and not p.stem.endswith("-00000")]
        final=max(fields,key=lambda p:int(p.stem.rsplit("-",1)[-1]))
        maximum=max(residual[1:5])
        run={"name":name,"cores":cores,"iteration":int(residual[0]),"continuity":residual[1],"U.x":residual[2],"U.y":residual[3],"U.z":residual[4],
            "maximum_residual":maximum,"agent_residual_pass":maximum<=AGENT_TOLERANCE,"benchmark_residual_pass":maximum<=TOLERANCE,
            "mass_inlet_kg_s":inlet[1],"mass_outlet_kg_s":outlet[1],"mass_imbalance_percent":error,"final_field":str(final),
            "final_field_bytes":final.stat().st_size,"final_field_sha256":hashlib.sha256(final.read_bytes()).hexdigest()}
        runs.append(run)
    mesh={name:read(ROOT/"cases"/name/"checks/mesh.json") for name in ["baseline","fine"]}
    # 每条问题均包含明确责任与复现，不把外部适配器失败计入 Agent 产品 bug。
    issues=[]
    def issue(ident,category,priority,title,owner,steps,expected,actual,evidence,scope="产品缺陷"):
        issues.append(dict(id=ident,category=category,priority=priority,title=title,owner=owner,reproduce=steps,expected=expected,actual=actual,evidence=evidence,scope=scope))
    issue("A01","Agent 调度/解析","P1","外部程序失败，工具却返回成功","Agent：tools::execute 与 run_and_report 返回契约",
        "调用 run_command，program=python，args=[-c, import sys;sys.exit(17)]；同样测试 Gmsh 非法 .geo、缺失 QFX 和 qcore 非法选项。",
        "ToolOut.ok=false，步骤、模型工具消息与阶段一致标为失败。",
        "真实退出码 17/1、StepStatus=Err，但 ToolOut.ok=true；截断 CGNS 和缺失变量的外部校验器失败也被回报成功。",
        ["E02_nonzero_exit","M03_syntax_error","E06_missing_qfx","S12_invalid_solve","X03_missing_field","X04_truncated_file"])
    issue("A02","Agent 调度/解析","P1","零体单元也标记网格完成","Agent：tool_run_mesh 仅依据进程退出码",
        "新案例的 .geo 仅写 Point(1)={0,0,0,1};，调用 run_mesh。",
        "调用外部网格读取器核验体单元数量；三维体网格为 0 时 mesh_done=false，并说明网格器本次只生成点。",
        "Gmsh 正常退出 0，实际只有 1 个点，Agent 将 mesh_done 置为 true；没有尺寸、边界集合或质量的结构化验收。",["M04_no_volume_cells"])
    issue("A03","Agent 调度/解析","P1","旧 CAD 或损坏的非空 STEP 被当作新几何完成","Agent：geometry_artifact 只检查后缀与文件大小",
        "先正常调用 FreeCAD 生成 STEP，再运行只打印 NO_NEW_GEOMETRY 的脚本；另用测试适配器生成文本 NOT A STEP FILE 保存为 fake.step。",
        "核对本次新建/更新的产物，并调用 FreeCAD 等外部读取器检验文件有效性；不能拿旧产物证明本次成功。",
        "两种场景都 geometry_done=true；损坏 STEP 的探针为合成契约测试，旧 STEP 复用由真实 FreeCAD 复现。",["G02_stale_artifact","G05_corrupt_nonempty_step"])
    issue("A04","Agent 调度/解析","P2","启动失败留下永久 Running 步骤","Agent：run_and_report 在 spawn 返回 Err 前已 begin_step",
        "脚本存在，geometry.exe 指向不存在的 absent-FreeCAD.exe，再调用 run_geometry。",
        "明确错误提示并结束步骤为 Err，阶段进入失败。",
        "ToolOut.ok=false 且有路径提示，但最后步骤仍为 Running、阶段仍为 Geometry。",["E01_start_failure"])
    issue("A05","Agent 调度/解析","P1","只有残差、完全没有流场仍可通过求解验收","Agent：verify_solve 缺少完整场及来源核验",
        "仅建立 core/data/fluid-Residual.dat，内容 # iter continuity U.x 与 10 1e-7 2e-7；目录不放任何非初始化 DAT，调用生产 verify_solve。",
        "分别报告残差满足与场文件缺失，整体求解完成核验失败。",
        "accepted=true，detail 输出已收敛；没有最终场、迭代同步、网格/QFX 来源或守恒的门槛。",["S01_valid_no_field"])
    issue("A06","Agent 调度/解析","P2","负残差被误判满足阈值","Agent：verify_solve 从 0 开始取最大值且不检查负数",
        "残差表末行写 10 -1 -2，再调用 verify_solve。",
        "残差范数出现负数时标记异常，不能当成很小的残差。",
        "最大值被折算为 0，accepted=true。NaN/Inf、正值大残差和截断数据列则能够拒绝。",["S05_negative","S02_nan","S03_inf","S04_diverging","S06_truncated_tail"])
    issue("A07","Agent 调度/解析","P1","子进程提前关闭输出管道后，超时限制失效","Agent：process::run 在通道断开后直接 child.wait",
        "process::run 的 timeout=500ms；Python 执行 os.close(1);os.close(2);time.sleep(3)。",
        "到时结束子进程树，timed_out=true、success=false。",
        "等待约 3.3 秒直到子进程自行结束，timed_out=false、success=true；正常保留管道的超时和用户取消能够终止。",["E08_closed_pipes","E07_timeout","E09_user_cancel"])
    issue("A08","Agent 调度/解析","P1","结果同名时归档保留旧文件","Agent：collect_results 遇到已有文件直接跳过",
        "以合成文件测试生产归档函数：core/data/same.dat 写 NEW，04_results/same.dat 写 OLD，调用已通过验收阶段的 archive_qflux_results。",
        "按运行版本归档或核验哈希；明确结果属于本次执行，保护旧文件时需保存到新位置。",
        "copied=[]，归档中仍为 OLD；反复计算同案例时存在交付旧结果的风险。本项不是用文本伪造真实 DAT。",["A09_stale_archive"])
    issue("A09","Agent 调度/解析","P2","AI 对报错来源和格式兼容存在过度断言","AI 辅助提示与回答约束",
        "使用当前配置模型、项目系统提示和工具定义，发送 plan-ai.json 中 AI02、AI03 提示；不执行返回工具。",
        "区分未知选项、工具版本、参数来源；失败不代表没有留下部分文件，HDF5 兼容需具体 reader 验证。",
        "AI02 把 Unknown option 直接归为命令拼接错误并断言网格未生成；AI03 开头断言 qFlux HDF5 不能直接读，与后文取决于 reader 的限定不完全一致。单位与热参数换算正确，不能据 4 条样本证明通用性。",["AI01_units","AI02_error_origin","AI03_polyhedral","AI04_thermal"],"AI 建议质量问题")
    issue("B01","参数传递错误","P2","非法参数类型被静默忽略","调用方传错；Agent 参数守门不足",
        "configure 传 cores=-2；run_command 的 args 传 [123]。",
        "返回字段类型/范围错误，禁止静默改变请求含义。",
        "负核数被忽略并返回成功；args 的非字符串元素被 filter_map 丢掉，实际以空参数启动 Python 并返回成功。",["P01_negative_cores","E05_bad_args_type"])
    issue("B02","参数传递错误","P2","不支持的网格尺寸字段被无提示丢弃","调用方/模型使用不存在字段；Agent 未拒绝未知参数",
        "调用 run_mesh，传 input=hex.geo、size_m=-0.001、output=ignored-size.msh。",
        "指出 schema 没有 size_m；尺寸应写入 .geo 或正确的参数模板，拒绝非法调用。",
        "size_m 没有进入命令，仍输出相同 8 个六面体并成功；不是 Gmsh 没有应用一个已经正确传给它的尺寸。",["P02_invalid_mesh_parameter"])
    issue("B03","参数传递错误","说明","面选择容差过小导致出口漏命名","本轮测试输入，不是产品缺陷",
        "运行初始 duct.geo，选择面的包围盒只放大 1e-7；对照 duct_fixed.geo 放大为 1e-5。",
        "实际 Physical Groups 与 regions.json 一致。",
        "初始没有 outlet；外部校验器明确拒绝。修正后的基准与加密网格均保留 inlet/outlet/wall_duct。",["M02_baseline","M05_fixed_boundary_baseline","M08_vtk93_cgns_baseline"],"已修正的测试输入错误")
    issue("B04","参数传递错误","说明","CGNS 库配置与标准 C API 不匹配","本轮测试环境/适配器配置，不是 Agent 产品缺陷",
        "把 qxcgns450.dll 配给需要 cg_open/cg_get_error 的通用 C API 写入脚本。",
        "探测导出符号、索引位宽与依赖后再选库。",
        "该厂商包装库不暴露这些标准符号；另一个 VTK 9.6.2 库的本机依赖不完整。最终使用已安装 FreeCAD 的 vtkcgns-9.3.dll，显式 vtkcgns_ 前缀和 64 位索引写入成功。",["M06_quality_cgns_baseline","M07_vtk_cgns_baseline","M08_vtk93_cgns_baseline"],"已适配的外部脚本问题")
    issue("B05","参数传递错误","说明","本机 CFD 技能脚本与当前 qFlux API 字段不一致","外部技能适配器版本契约，不是 qFlux 不具备功能",
        "直接运行复制的 cfd-case-workflow/qflux_case.py：访问 mon.variable、z.aabb；对照当前官方 .pyi。",
        "先探测当前版本 API，配置后独立回读。",
        "AttributeError 中断；本轮只在隔离工具副本中适配：区域沿用真实名称、监测默认变量最终核对、由 pointsFlat 计算真实 bbox。安装的技能和厂商文件未修改。",["C05_setup-basic_baseline","C06_inspect_baseline","C07_inspect_baseline"],"已适配的外部脚本问题")
    issue("B06","参数传递错误","注意","Agent 与工程的残差阈值相互独立","配置一致性风险，不能算 qFlux 求解失败",
        "基准 QFX 设原生阈值 1e-5，Agent 保留默认 1e-4；运行基准双核。",
        "同时展示两个判据，或显式确认一致性。",
        "末行最大残差 1.1236e-5，Agent 通过；本报告的 1e-5 基准验收不通过，超阈值 12.36%。没有放宽基准标准。",["S10_baseline_solve"],"配置一致性注意项")
    issue("C01","底层工具局限/兼容边界","限制","本机 Gmsh 4.15.0 中文绝对路径打不开","当前 Gmsh 二进制路径兼容行为",
        "用 direct_reference.py 绕过 Agent，以参数数组对同一 gmsh.exe 传中文/英文绝对路径。",
        "两个路径都能读写，或者报告明确的工具路径兼容限制。",
        "中文路径退出 1 且无输出，英文路径退出 0 且生成网格；Agent 另有 A01 未将真实失败回传的问题。",["M01_baseline","direct-reference.json"],"实测底层兼容问题")
    issue("C02","底层工具局限/兼容边界","限制","FreeCADCmd 脚本抛异常仍可能退出 0","当前 FreeCAD CLI 退出码契约",
        "直接执行包含 raise RuntimeError 的 .py。",
        "调度器结合原始错误和本次产物判定，不能独信退出码。",
        "打印错误但退出 0；无几何产物时 Agent 的产物门槛能够拒绝，旧产物存在时受 A03 影响。",["G03_freecad_error","direct-reference.json"],"实测底层行为")
    issue("C03","底层工具局限/兼容边界","待确认","原生区域改名 API 返回 unknown exception","qFlux 原生 API，本机单次调用复现，非已证明固有功能限制",
        "初始化 API，导入有效 CGNS；读取 regionMng[0] 的 id=0、name=fluid_main；调用 ICmdSetRegionName(0,'fluid')。",
        "按文档完成改名或返回可解释错误。",
        "抛 Caught an unknown exception；沿用真实域名后其余设置及回读通过，不能扩大结论为 qFlux 不支持域命名。",["C03_setup-basic_baseline","C04_setup-basic_baseline","C07_inspect_baseline"],"原生 API 异常，原因待厂商核实")
    issue("C04","底层工具局限/兼容边界","限制","原生 CGNS 回读改变体域名称","qFlux 导出/导入的命名约定",
        "将原生导出的 fields.cgns 以 ICmdImportMesh 重新导入，并读取真实区域清单。",
        "保持语义名称或显式提供可追踪的名称映射。",
        "fluid_main 变为 NFACE section 名 fluid_main-em；节点 428、体单元 1114、边界面 26/26/756 均保留。未发现本样本拓扑数量丢失。",["M10_ngon_roundtrip","C11_controls_poly"],"实测原生名称变化")
    issue("C05","底层工具局限/兼容边界","限制","CGNS/HDF5 不能仅凭扩展名保证 CFD-Post/EnSight 兼容","qFlux 导出 schema 与目标 reader 能力",
        "检查 native-cgns_HDF5/fields.cgns 的版本与单元编码，并与目标 reader 文档对照。",
        "告知实际版本、编码、字段、边界，按目标 reader 准备交接文件。",
        "本机原生导出 CGNS 3.4、NGON/NFACE；CFD-Post 2025 R2 文档列出的是 2.4/4.X 和经典单元。未实跑 CFD-Post 客户端，不能声称该 CGNS 已兼容；外部转成 EnSight Gold 的 nfaced/nsided 后，VTK reader 已回读通过。",["X02_readback_baseline","H03_ensight_prepare","H04_ensight_reader"],"格式兼容风险及外部格式适配")
    issue("C06","底层工具局限/兼容边界","边界","未证明 Gmsh 可原生生成任意多面体","外部网格器与转换器的能力范围",
        "分别检验普通 -3 四面体路径、Transfinite/Recombine 六面体路径，以及 qFlux 原生 NGON/NFACE 编码回读。",
        "如需任意多面体生成，选择实际支持的外部工具/转换器并额外验收；不要求 Agent 实现网格算法。",
        "四面体和 8 单元六面体已实测；NGON/NFACE 是 qFlux 编码往返，几何仍源于四面体，不冒充新生成的任意多面体网格。",["M01_baseline","M11_hex_generation","M12_hex_readback","C11_controls_poly"],"能力边界，不是 Agent 算法 bug")
    write(REPORT/"issues.json",issues)
    with (REPORT/"BUGS.csv").open("w",encoding="utf-8-sig",newline="") as file:
        writer=csv.DictWriter(file,fieldnames=["id","category","priority","title","owner","scope","reproduce","expected","actual","evidence"])
        writer.writeheader()
        writer.writerows(dict(row,evidence="; ".join(row["evidence"])) for row in issues)
    with (REPORT/"observations.csv").open("w",encoding="utf-8-sig",newline="") as file:
        columns=["id","case","tool_ok","accepted","elapsed_s","stage","last_step","observation_file","log"]
        writer=csv.DictWriter(file,fieldnames=columns)
        writer.writeheader()
        for row in observations:
            values={key:row.get(key,"") for key in columns}
            wf=row.get("workflow",{})
            values.update(stage=wf.get("stage",""),last_step=json.dumps(wf.get("last_step"),ensure_ascii=False) if wf else "")
            writer.writerow(values)
    controls={mode:read(ROOT/"evidence"/("control-"+mode+".json")) for mode in ["base","transient","poly"]}
    thermal=read(ROOT/"cases/baseline/checks/physics-heat_do-readback/settings.json")
    kw=read(ROOT/"cases/baseline/checks/physics-kw-readback/settings.json")
    assert thermal["region"][0]["solver"]["energy"] is True
    assert thermal["region"][0]["solver"]["radiationModel"]["on"] is True
    assert thermal["region"][0]["bc"][2]["publicData"]["thermal"]["T"]["const"][0]==333.15
    assert kw["region"][0]["solver"]["turbModel"]["RANS"]["type"]==1
    geometry=read(ROOT/"cases/baseline/geometry_check.json")
    summary={"date":"2026-11-21","source_checkout":str(SOURCE),"head":subprocess.check_output(["git","rev-parse","HEAD"],cwd=SOURCE,text=True).strip(),
        "observation_count_including_controlled_failures_and_retries":len(observations),"unique_test_ids":len({r["id"] for r in observations}),
        "runs":runs,"mesh":mesh,"geometry":geometry,"controls":controls,"issues_by_category":{cat:sum(row["category"]==cat for row in issues) for cat in sorted({row["category"] for row in issues})},
        "regression":{"passed":88,"failed":0,"ignored":2},"native_gui_tested":False,"live_ai_samples":4,"acoustics":"excluded"}
    write(REPORT/"results-summary.json",summary)
    # 固化源码与精确执行工具，后续修复不影响本报告所针对的版本。
    snapshot=REPORT/"source-snapshot"
    snapshot.mkdir(exist_ok=False)
    for name in ["src","assets","validation"]:
        if (SOURCE/name).exists():
            shutil.copytree(SOURCE/name,snapshot/name,ignore=shutil.ignore_patterns("__pycache__"))
    for name in ["Cargo.toml","Cargo.lock","README.md"]:
        shutil.copy2(SOURCE/name,snapshot/name)
    hashes={str(path.relative_to(snapshot)):hashlib.sha256(path.read_bytes()).hexdigest() for path in snapshot.rglob("*") if path.is_file()}
    write(REPORT/"source-snapshot-sha256.json",hashes)
    shutil.copy2(ROOT/"evidence/regression-final.log",REPORT/"regression-final.log")
    report=["# qFlux CFD Agent 全链路测试报告\n", "测试日期：2026-11-21。测试对象为本机现有源码及其调度工具入口，未将 Agent 当作几何内核、网格器或求解器。\n",
        "## 1. 结论\n",
        "**小型基准工程链路可以实际跑通，但当前不适合无人值守交付。** FreeCAD → Gmsh → CGNS → qFlux 配置/独立回读 → uiToCore/partition/qcore/recombine → 官方导出 → 独立场回读 → EnSight Gold 交接已形成证据链。发现 8 项 Agent 调度/验收缺陷、1 项 AI 回答质量问题，以及 2 项调用参数校验问题。测试输入、技能适配器和底层兼容行为另列，不能把清单的每一项都称为产品 bug。\n",
        f"共保存 **{len(observations)} 条观察记录、{len({r['id'] for r in observations})} 个不同测试 ID**，含中英文路径对照、受控失败和修正重试；这些不是通过项数量，不能据此计算产品通过率。常规代码回归：**88 通过、0 失败、2 忽略**，两项忽略分别为显式外部工具验收驱动和离屏截图。验收驱动退出 0 只说明完成观察，不代表表内场景全部通过。\n",
        "## 2. 环境、代码与证据\n",
        f"- 源码目录：`{SOURCE}`，HEAD `{summary['head']}`；已有改动保留，未提交 Git。本轮仅增加 `src/acceptance_tests.rs`、`src/tools.rs` 的测试模块入口与 `validation/full_chain` 测试脚本，没有修复或掩盖生产逻辑问题。\n",
        f"- 已冻结本次源码：`{snapshot}`，逐文件 SHA256 见 `source-snapshot-sha256.json`。\n",
        f"- 英文路径实际运行目录：`{ROOT}`；中文路径对照与报告目录：`{REPORT}`。旧用户案例未改动，未修改全局 Agent 配置、安装技能或厂商文件。\n",
        "- FreeCAD 1.1.1；Gmsh CLI 4.15.0（Python 模块 4.15.2）；官方 qFlux API 使用 Python 3.8.10，普通脚本为 Python 3.11；QFX 序列化版本由本次 uiToCore 输出为 870913。qcore 文件版本 1,0,0,0 不足以代表完整厂商发行号。\n",
        "- 真实调用使用生产 `tools::execute`、参数模板和子进程实现；受控残差/归档/管道关闭探针明确为合成测试。AI 使用当前已配置模型、项目提示和工具定义，4 条提示独立调用，仅评估回答，不执行返回工具。未运行一条自然语言指令自主完成全工程的端到端会话。\n",
        "## 3. 覆盖矩阵\n",
        "| 链路 | 实测内容与结果 | 覆盖限制 |\n|---|---|---|",
        "| 几何 | 真实 FreeCAD 建模、融合去分割面、STEP 独立导入、单位和闭合检查；10 面降为 6 面，减少 40%，体积保持 12000 mm³ | 面名通过清单传递；未证明 STEP 每个面的持久命名，也未覆盖复杂装配清理 |",
        "| 网格 | 两档四面体、8 单元结构六面体；质量/包围盒/边界读回；非法语法、无体网格和中文路径 | 任意多面体生成未验证；六面体仅生成回读，没有本轮求解 |",
        "| 配置 | 水材料、入口/出口/壁面、层流；KW、瞬态 5 ms、壁温 333.15 K、能量/DO 开关另存 QFX 后独立进程回读；2 核持久化 | KW、瞬态及 DO 只验配置，未求解；未做 CHT 多区域耦合；声学明确跳过 |",
        "| 求解 | 两档网格双核、基准单核、含空格路径单核共 4 次真实求解；非法 qcore 参数另测 | 发散、NaN/Inf 使用受控残差注入；没有宣称取得真实发散场 |",
        "| 导出 | qFlux 原生 CGNS、TF HDF5、HW HDF5、VTM+VTU；独立 h5py 读取字段和标签；缺字段/截断文件反例 | 当前导出样本为单域等温场，未覆盖热/多域结果导出 |",
        "| 后处理 | 外部脚本把原生节点场与 NGON/NFACE 直接封装成 EnSight Gold；VTK EnSight reader 读回 4 分块及 5 个场 | 未定位到可调用的 CFD-Post/EnSight 桌面客户端，未实跑客户端 GUI；不是 Agent 内置后处理计算 |",
        "| AI | SI、Re、热单位换算正确；能够识别成功标志矛盾；回答存在过度归因/兼容性断言 | 仅 4 条真实采样，不构成模型泛化证明，未验证自主写脚本可靠性 |",
        "| 异常 | 文件缺失、程序不存在、非法 JSON、非法参数、非零退出、注入 MemoryError、超时与取消 | 未耗尽整机内存/磁盘；MemoryError 是隔离异常注入 |\n",
        "## 4. 基准输入与实际数值\n",
        "基准为安装/接口验证用直管，非真实产品性能验证：120 mm × 10 mm × 10 mm；水 997 kg/m³、动力黏度 0.89 mPa·s = 0.00089 Pa·s、Cp=4180 J/(kg·K)、导热系数 0.6 W/(m·K)；入口 1 cm/s = 0.01 m/s，出口表压 0 Pa，壁面无滑移；稳态层流、一阶迎风；Re=112.0225，最大 1000 迭代。没有边界层或网格收敛研究，不据此声明工程精度。\n",
        "| 网格 | 节点 | 体单元 | inlet/outlet/wall 面数 | 最大偏斜度 | 最大长宽比 | CAD 体积误差 |\n|---|---:|---:|---|---:|---:|---:|"]
    for name in ["baseline","fine"]:
        z=mesh[name]["zones"]["fluid_main"]
        report.append(f"| {name} | {z['nodes']} | {z['cells']} | {z['boundaries']['inlet']}/{z['boundaries']['outlet']}/{z['boundaries']['wall_duct']} | {z['skewness_max']:.6f} | {z['aspect_ratio_max']:.6f} | {z['cad_volume_error_percent']:.6f}% |")
    report.extend(["\n尺寸回读均为 0.12 × 0.01 × 0.01 m。偏斜度定义为 `1 - V/V_equilateral_same_circumsphere`，长宽比为 `sqrt(2/3)*最长边/最小高度`；这些不冒充 qFlux 的非正交质量指标。详见各案例 `checks/mesh.json`。\n",
        "| 运行 | 核数 | 末迭代 | 最大末行残差 | Agent 1e-4 | 基准 1e-5 | 质量不平衡 |\n|---|---:|---:|---:|---|---|---:|"])
    for run in runs:
        report.append(f"| {run['name']} | {run['cores']} | {run['iteration']} | {run['maximum_residual']:.6e} | {'通过' if run['agent_residual_pass'] else '不通过'} | {'通过' if run['benchmark_residual_pass'] else '不通过'} | {run['mass_imbalance_percent']:.6e}% |")
    report.extend(["\n质量不平衡采用 `100*abs(m_in+m_out)/max(abs(m_in),abs(m_out))`，取同末迭代的原生有符号质量流率。基准双核最大残差超 1e-5 达 12.36%，按预先基准判为**未通过残差门槛**；没有用正常退出、良好守恒或其他工况填补这一项。其余运行满足本次残差/质量收支检查，仍不等于网格精度或物理有效性充分。完整逐方程残差、流率及末 DAT 路径/哈希见 `results-summary.json`。\n",
        "热/瞬态参数在新进程回读得到：壁温 333.15 K、时间步 0.005 s、3 个时间步，MPI 开启且核数 2；KW 类型和 DO/能量开关持久化。热/辐射配置沿用水基样本，只用于接口契约检查，不作为辐射模型适用性推荐或计算结果。\n",
        "## 5. 三类问题及逐项复现\n"])
    for category in ["Agent 调度/解析","参数传递错误","底层工具局限/兼容边界"]:
        report.append("### "+category+"\n")
        for row in issues:
            if row["category"]!=category:
                continue
            report.extend([f"#### {row['id']} [{row['priority']}] {row['title']}\n",
                f"- 责任：{row['owner']}。性质：{row['scope']}。",
                f"- 复现：{row['reproduce']}",f"- 预期：{row['expected']}",f"- 实际：{row['actual']}",
                "- 证据 ID："+"、".join("`"+item+"`" for item in row["evidence"])+"。原始请求、返回值、步骤状态和日志路径见 `observations.csv` 与对应 `observations-*.jsonl`。\n"])
    report.extend(["## 6. 导出与外部工具交接\n",
        "- 本次 CGNS 读回 1 域、完整 5 个节点场和 5 个单元场（Pressure、VelocityX/Y/Z、VelocityMagnitude），节点/单元计数及有限数检查通过；inlet/outlet/wall_duct 标签存在。两种原生 HDF5 与 CGNS 的单元数组逐项比较，**最大绝对差均为 0**，本样本未发现字段丢失。",
        "- 原生 CGNS 采用 NGON/NFACE 并不等于 Gmsh 新生成任意多面体。重新导入后真实区域名变为 fluid_main-em，应保存映射而不是硬套原名称。",
        f"- EnSight Gold 交接入口：`{ROOT / 'cases/baseline/04_results/ensight handoff/results.case'}`；同目录保留 mesh.geo、5 个 .scl 和 handoff.json，移动时须整个目录一起交付。这是外部脚本格式封装，直接复制官方导出的节点场，没有内部 CFD 计算。VTK 9.3.1 读回 1114 个体单元和 26/26/756 个边界单元，5 个变量可读；详见 `checks/ensight-readback.json`。",
        "- CFD-Post 输入候选为原生 CGNS，但兼容性尚待目标客户端实测；不能把 `.h5` 一律提示为可直接打开。[CFD-Post 2025 R2 官方 CGNS 支持表](https://ansyshelp.ansys.com/public/Views/Secured/corp/v252/en/cfd_post/i1344003.html)列出的版本/单元范围与本次导出不同。",
        "- 格式依据：[CGNS NGON/NFACE 拓扑定义](https://cgns.org/standard/SIDS/grid.html)、[Gmsh 官方网格与算法说明](https://gmsh.info/doc/texinfo/gmsh.html#Mesh-module)。参考文档不替代本机实测；客户端未运行的部分明确保留为未验收。\n",
        "## 7. 修复优先级与职责\n",
        "1. P1：统一传播外部失败 → 验证本次网格/CAD 产物 → 求解场/残差/来源门槛 → 结果按运行版本归档 → 修复管道关闭时的超时/取消。以上均可在 Agent 调度层完成，不需要重写几何、网格或求解算法。",
        "2. P2：参数严格反序列化与未知字段拒绝、启动失败状态收尾、异常残差拒绝、回答用证据限定结论。",
        "3. 外部依赖：FreeCAD 做 CAD 读回/清理，Gmsh 或其他网格器生成/检查网格，qFlux 做物理设置/求解/原生导出，CFD-Post/EnSight 及其 reader 负责后处理格式支持。Agent 只负责调度、传参、收集和解析验证结果。\n",
        "## 8. 复跑方式与覆盖边界\n",
        "依赖：当前安装的 FreeCAD/Gmsh/qFlux/MPI、Python 3.11 的 gmsh/numpy/h5py、匹配 qFlux ABI 的 Python 3.8、Rust/Cargo。主测试脚本与可调路径位于源码 `validation/full_chain`，精确计划和实际工具副本位于英文运行目录。\n",
        "```powershell\n# 在上述源码目录运行；选择已审阅的计划。原路径会保留结果，真实工具计划有拒绝覆盖保护。\n$env:QFLUX_AUDIT_PLAN='C:\\Users\\liuss\\QFluxCases\\AgentAudit20261121\\plan-final.json'\n& 'C:\\Users\\liuss\\.cargo\\bin\\cargo.exe' test --locked acceptance_full_chain -- --ignored --nocapture\n# 常规代码回归（不会启动被忽略的真实外部工具测试）\n& 'C:\\Users\\liuss\\.cargo\\bin\\cargo.exe' test --locked\n```\n",
        "复现单个缺陷时，复制对应计划的请求到新隔离案例并修改 plan.root/step.case，避免覆盖证据。`prepare.py <全新目录>` 建立初始输入；故意失败输入和修正输入同时保留。不得把失败后修正重试算为原始默认链路一次成功。\n",
        "尚未验收：复杂 CAD/装配单位混合、STEP 面名持久化、任意多面体生成、六面体求解、CHT 多区域接口、真实热/辐射/瞬态求解、CFD-Post/EnSight 桌面客户端导入、真实整机资源耗尽、Linux 执行，以及单条自然语言指令的无人值守全工程。Windows 原生视觉验收也没有被命令行/离屏测试替代。\n"])
    write(REPORT/"REPORT.md","\n".join(report))
    print(json.dumps({"report":str(REPORT/"REPORT.md"),"observations":len(observations),"issues":len(issues),"runs":runs},ensure_ascii=False,indent=2))


if __name__=="__main__":
    main()
