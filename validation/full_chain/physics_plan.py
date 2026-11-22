# -*- coding: utf-8 -*-
"""生成多个物理配置模式的独立进程设置/回读计划。"""
from pathlib import Path
import json
import shutil
import sys

ROOT=Path(sys.argv[1])
QPYTHON=r"D:\CFD_Tools\qflux_py38\python.exe"
script=ROOT/"tools/physics_variants.py"
shutil.copy2(Path(__file__).with_name(script.name),script)
plan=json.loads((ROOT/"plan-build.json").read_text(encoding="utf-8"))
steps=[]
for mode in ["kw","transient","heat_do"]:
    for action in ["setup","inspect"]:
        args=[str(script),str(ROOT/"cases/baseline"),mode]+(["inspect"] if action=="inspect" else [])
        steps.append(dict(id="C10_"+mode+"_"+action,case="baseline",name="run_command",args={"program":QPYTHON,"args":args}))
plan.update(output="observations-physics.jsonl",steps=steps)
(ROOT/"plan-physics.json").write_text(json.dumps(plan,indent=2),encoding="utf-8")
