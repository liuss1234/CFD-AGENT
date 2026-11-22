# -*- coding: utf-8 -*-
"""生成导出完整性、损坏文件识别和后处理格式交接测试。"""
from pathlib import Path
import json
import shutil
import sys
import h5py

ROOT=Path(sys.argv[1])
FPYTHON=r"D:\Program Files\FreeCAD 1.1\bin\python.exe"
for name in ["check_exports.py","ensight_handoff.py","read_ensight.py"]:
    shutil.copy2(Path(__file__).with_name(name),ROOT/"tools"/name)
steps=[]
for name in ["serial"]:
    steps.append(dict(id="X05_readback_"+name,case=name,name="run_command",args={"program":sys.executable,
        "args":[str(ROOT/"tools/check_exports.py"),str(ROOT/"cases"/name)]}))
for ident,script,exe in [("H03_ensight_prepare","ensight_handoff.py",sys.executable),("H04_ensight_reader","read_ensight.py",FPYTHON)]:
    steps.append(dict(id=ident,case="baseline",name="run_command",args={"program":exe,"args":[str(ROOT/"tools"/script),str(ROOT/"cases/baseline")]},
        config={"extra_programs":[FPYTHON]}))
plan=json.loads((ROOT/"plan-build.json").read_text(encoding="utf-8"))
plan.update(output="observations-post-v2.jsonl",steps=steps)
(ROOT/"plan-post-v2.json").write_text(json.dumps(plan,indent=2),encoding="utf-8")
