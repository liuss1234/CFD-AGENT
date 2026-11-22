# -*- coding: utf-8 -*-
"""绕过 Agent 直接调用相同二进制，确认路径和退出码问题的责任边界。"""
from pathlib import Path
import json
import subprocess
import sys

ROOT=Path(sys.argv[1])
UNICODE_ROOT=Path(r"C:\Users\liuss\Documents\ChatGPT\AI智能体开发\CFD-Agent-Audit-20261121")
GMSH=r"D:\Program Files\FreeCAD 1.1\bin\gmsh.exe"
FREECAD=r"D:\Program Files\FreeCAD 1.1\bin\FreeCADCmd.exe"

records=[]
for name,root in [("unicode",UNICODE_ROOT),("ascii",ROOT)]:
    case=root/"cases/baseline"
    cmd=[GMSH,"-3","-o",str(case/"02_mesh/direct-reference.msh"),str(case/"02_mesh/duct.geo")]
    result=subprocess.run(cmd,cwd=case,capture_output=True,timeout=30)
    records.append(dict(test="direct_gmsh_"+name,command=cmd,code=result.returncode,output_exists=(case/"02_mesh/direct-reference.msh").exists(),
        stdout=result.stdout.decode("utf-8",errors="replace"),stderr=result.stderr.decode("utf-8",errors="replace")))
case=ROOT/"cases/freecad_error"
cmd=[FREECAD,str(case/"01_geometry/fail.py")]
result=subprocess.run(cmd,cwd=case,capture_output=True,timeout=30)
records.append(dict(test="direct_freecad_exception",command=cmd,code=result.returncode,stdout=result.stdout.decode("utf-8",errors="replace"),stderr=result.stderr.decode("utf-8",errors="replace")))
(ROOT/"evidence/direct-reference.json").write_text(json.dumps(records,ensure_ascii=False,indent=2),encoding="utf-8")
print(json.dumps([{k:record.get(k) for k in ["test","code","output_exists"]} for record in records]))
