# -*- coding: utf-8 -*-
"""在保留初始失败输入的前提下，生成边界选择容差修正后的网格与 QFX 测试计划。"""
from pathlib import Path
import json
import sys

ROOT = Path(sys.argv[1])
QPYTHON = r"D:\CFD_Tools\qflux_py38\python.exe"
PYTHON = sys.executable


def main():
    plan = json.loads((ROOT/"plan-initial.json").read_text(encoding="utf-8"))
    steps = []
    for name in ["baseline","fine"]:
        path=ROOT/"cases"/name
        geo=(path/"02_mesh/duct.geo").read_text(encoding="utf-8")
        # OCC 的面包围盒包含容差；扩大选择框，原始输入保留以便复现漏选。
        geo=geo.replace("eps=1e-7","eps=1e-5").replace("0.0100001","0.01001").replace("0.1199999","0.11999").replace("0.1200001","0.12001")
        (path/"02_mesh/duct_fixed.geo").write_text(geo,encoding="utf-8")
        cfg=json.loads((path/"case.json").read_text(encoding="utf-8"))
        cfg["files"]["mesh_msh"]="02_mesh/mesh-fixed.msh"
        (path/"case.json").write_text(json.dumps(cfg,indent=2),encoding="utf-8")
        def add(ident,tool,args):
            steps.append(dict(id=ident+"_"+name,case=name,name=tool,args=args))
        add("M05_fixed_boundary","run_mesh",{"input":"02_mesh/duct_fixed.geo","output":"02_mesh/mesh-fixed.msh"})
        add("M06_quality_cgns","run_command",{"program":PYTHON,"args":[str(ROOT/"tools/mesh_export.py"),"--case",str(path)]})
        for action in ["setup-basic","inspect"]:
            add("C01_"+action,"run_command",{"program":QPYTHON,"args":[str(ROOT/"tools/qflux_case.py"),action,"--case",str(path)]})
    plan.update(output="observations-build.jsonl",steps=steps)
    (ROOT/"plan-build.json").write_text(json.dumps(plan,indent=2),encoding="utf-8")


if __name__=="__main__":
    main()
