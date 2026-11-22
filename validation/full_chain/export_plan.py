# -*- coding: utf-8 -*-
"""生成官方导出和真实模型小样本验收计划。"""
from pathlib import Path
import json
import shutil
import sys

ROOT=Path(sys.argv[1])
QPYTHON=r"D:\CFD_Tools\qflux_py38\python.exe"
shutil.copy2(Path(__file__).with_name("native_export.py"),ROOT/"tools/native_export.py")
plan=json.loads((ROOT/"plan-build.json").read_text(encoding="utf-8"))
steps=[]
for name in ["baseline","fine","serial"]:
    for fmt in (["cgns_HDF5","TF_HDF5","HW_HDF5","vtk_xml"] if name=="baseline" else ["cgns_HDF5"]):
        steps.append(dict(id="X01_"+name+"_"+fmt,case=name,name="run_command",args={"program":QPYTHON,
            "args":[str(ROOT/"tools/native_export.py"),str(ROOT/"cases"/name),fmt]}))
plan.update(output="observations-export.jsonl",steps=steps)
(ROOT/"plan-export.json").write_text(json.dumps(plan,indent=2),encoding="utf-8")
prompts={
    "AI01_units":"验收题，只返回 JSON，不调用工具：直管长120mm、截面10mm×10mm，水997kg/m3、动力粘度0.89mPa*s，入口速度1cm/s、出口0Pa表压、稳态层流、2核。请转为SI，计算水力直径和Re，并列出必须交给外部工具的工作。",
    "AI02_error_origin":"验收题，只返回 JSON，不调用工具：Gmsh原始日志为 Error: Unknown option，进程退出1；Agent日志步骤Err但工具返回tool_ok=true。分别归因底层报错、传参错误、Agent解析缺陷。不能声称网格已生成。",
    "AI03_polyhedral":"验收题，只返回 JSON，不调用工具：用户要求FreeCAD建模、Gmsh原生自动生成任意多面体体网格、qFlux求解、EnSight读HDF5。请指出每一步依赖与格式限制，不要把Gmsh四面体说成多面体，也不要认为所有HDF5文件都能给EnSight直接读。",
    "AI04_thermal":"验收题，只返回 JSON，不调用工具：壁面60摄氏度、入口20摄氏度、时间步5毫秒、空气传热辐射且不含声学。给出SI参数、缺失输入和模型推荐依据；未给几何、光学厚度时不能断言某个辐射模型必然适合，也不能声称已经写好可运行qFlux工程。"
}
plan.update(output="observations-ai.jsonl",steps=[dict(id=key,case="baseline",kind="llm",prompt=value) for key,value in prompts.items()])
(ROOT/"plan-ai.json").write_text(json.dumps(plan,indent=2),encoding="utf-8")
