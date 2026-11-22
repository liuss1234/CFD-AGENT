# -*- coding: utf-8 -*-
"""为已安装 VTK 的带前缀 CGNS C API 建立显式适配，保留失败库配置作为证据。"""
from pathlib import Path
import json
import sys

ROOT=Path(sys.argv[1])
LIBRARY=Path(r"D:\Program Files\FreeCAD 1.1\bin\vtkcgns-9.3.dll")
QPYTHON=r"D:\CFD_Tools\qflux_py38\python.exe"


def main():
    source=(ROOT/"tools/mesh_export.py").read_text(encoding="utf-8")
    source=source.replace("lib = ct.CDLL(library)","""raw_library = ct.CDLL(library)
    class PrefixAdapter:
        # VTK 为避免符号冲突给官方 CGNS C API 添加前缀；不修改厂商二进制。
        def __getattr__(self, name):
            return getattr(raw_library, 'vtkcgns_' + name)
    lib = PrefixAdapter()""")
    (ROOT/"tools/mesh_export_vtk.py").write_text(source,encoding="utf-8")
    plan=json.loads((ROOT/"plan-build.json").read_text(encoding="utf-8"))
    steps=[]
    for name in ["baseline","fine"]:
        path=ROOT/"cases"/name
        envpath=path/"environment.json"
        original=envpath.read_text(encoding="utf-8")
        if not (path/"environment-original.json").exists():
            (path/"environment-original.json").write_text(original,encoding="utf-8")
        env=json.loads(original)
        env.update(cgns_library=str(LIBRARY),cgns_index_bits=64)
        envpath.write_text(json.dumps(env,indent=2),encoding="utf-8")
        steps.append(dict(id="M08_vtk93_cgns_"+name,case=name,name="run_command",args={"program":sys.executable,
            "args":[str(ROOT/"tools/mesh_export_vtk.py"),"--case",str(path)]}))
        for action in ["setup-basic","inspect"]:
            steps.append(dict(id="C03_"+action+"_"+name,case=name,name="run_command",args={"program":QPYTHON,
                "args":[str(ROOT/"tools/qflux_case.py"),action,"--case",str(path)]}))
    plan.update(output="observations-cgns93.jsonl",steps=steps)
    (ROOT/"plan-cgns93.json").write_text(json.dumps(plan,indent=2),encoding="utf-8")


if __name__=="__main__":
    main()
