# -*- coding: utf-8 -*-
"""从已独立回读的 QFX 建立串/并行试算，源工程保留，限制为最多两核。"""
from pathlib import Path
import hashlib
import json
import shutil
import sys

ROOT=Path(sys.argv[1])
SUBDIRS=["01_geometry","02_mesh","03_project","04_results"]

plan=json.loads((ROOT/"plan-build.json").read_text(encoding="utf-8"))
serial=ROOT/"cases/serial"
serial.mkdir(exist_ok=False)
for sub in SUBDIRS:
    (serial/sub).mkdir()
shutil.copy2(ROOT/"cases/baseline/03_project/model.qfx",serial/"03_project/model.qfx")
steps=[]
for name,cores in [("baseline",2),("fine",2),("serial",1)]:
    qfx=ROOT/"cases"/name/"03_project/model.qfx"
    if name!="serial":
        check=json.loads((ROOT/"cases"/name/"checks/inspect-v5/check.json").read_text(encoding="utf-8"))
        assert check["passed"] and check["source_sha256"]==hashlib.sha256(qfx.read_bytes()).hexdigest()
    for stage in ["preprocess","partition","solve","recombine"]:
        steps.append(dict(id="S10_"+name+"_"+stage,case=name,name="qflux_run",args={"stage":stage,"qfx":"03_project/model.qfx"},
            config={"qflux":{"cores":cores}}))
plan.update(output="observations-solver.jsonl",steps=steps)
(ROOT/"plan-solver.json").write_text(json.dumps(plan,indent=2),encoding="utf-8")
