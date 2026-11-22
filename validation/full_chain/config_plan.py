# -*- coding: utf-8 -*-
"""用显式版本文件测试 qFlux 配置与独立回读，保留之前失败的输出。"""
from pathlib import Path
import json
import sys

ROOT=Path(sys.argv[1])
QPYTHON=r"D:\CFD_Tools\qflux_py38\python.exe"

plan=json.loads((ROOT/"plan-build.json").read_text(encoding="utf-8"))
steps=[]
for name in ["baseline","fine"]:
    case_root=ROOT/"cases"/name
    manifest_path=case_root/"regions.json"
    text=manifest_path.read_text(encoding="utf-8")
    original=case_root/"regions-original.json"
    if not original.exists():
        original.write_text(text,encoding="utf-8")
    manifest=json.loads(text)
    for zone in manifest["zones"]:
        zone["region"]="fluid_main"
    manifest_path.write_text(json.dumps(manifest,indent=2),encoding="utf-8")
    for action in ["inspect"]:
        steps.append(dict(id="C07_"+action+"_"+name,case=name,name="run_command",args={"program":QPYTHON,
            "args":[str(ROOT/"tools/qflux_case_audit.py"),action,"--case",str(case_root),"--output","checks/"+action+"-v5"]}))
plan.update(output="observations-config-v5.jsonl",steps=steps)
(ROOT/"plan-config-v5.json").write_text(json.dumps(plan,indent=2),encoding="utf-8")
