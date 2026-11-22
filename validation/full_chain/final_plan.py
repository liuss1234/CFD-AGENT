# -*- coding: utf-8 -*-
"""补齐独立控制参数回读、真实求解器非法参数和取消操作测试。"""
from pathlib import Path
import json
import shutil
import sys

ROOT=Path(sys.argv[1])
QPYTHON=r"D:\CFD_Tools\qflux_py38\python.exe"
script=ROOT/"tools/read_controls.py"
shutil.copy2(Path(__file__).with_name(script.name),script)
plan=json.loads((ROOT/"plan-build.json").read_text(encoding="utf-8"))
steps=[]
for mode in ["base","transient","poly"]:
    steps.append(dict(id="C11_controls_"+mode,case="baseline",name="run_command",args={"program":QPYTHON,"args":[str(script),str(ROOT),mode]}))
case=ROOT/"cases/solver_invalid"
case.mkdir(exist_ok=False)
for sub in ["01_geometry","02_mesh","03_project","04_results"]:
    (case/sub).mkdir()
shutil.copy2(ROOT/"cases/baseline/03_project/model.qfx",case/"03_project/model.qfx")
for stage in ["preprocess","solve"]:
    steps.append(dict(id="S12_invalid_"+stage,case="solver_invalid",name="qflux_run",args={"stage":stage,"qfx":"03_project/model.qfx"},
        config={"qflux":{"cores":1,"extra_solve_args":"--audit-invalid-option" if stage=="solve" else ""}}))
steps.append(dict(id="E09_user_cancel",case="exceptions",kind="process",program=sys.executable,
    args=["-c","import time;print('CANCEL_ME',flush=True);time.sleep(5)"],timeout_ms=10000,cancel_after_ms=200))
plan.update(output="observations-final.jsonl",steps=steps)
(ROOT/"plan-final.json").write_text(json.dumps(plan,indent=2),encoding="utf-8")
