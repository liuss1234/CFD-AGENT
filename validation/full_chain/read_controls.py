# -*- coding: utf-8 -*-
"""独立 API 进程核对时间步、并行控制及原生多面体导入的真实名称。"""
from pathlib import Path
import json
import os
import sys
import traceback

ROOT=Path(sys.argv[1])
MODE=sys.argv[2]
QHOME=r"C:\Program Files\TenFong\QFLUX"
KEEP=[]


def main():
    sys.path.insert(0,QHOME)
    KEEP.append(os.add_dll_directory(QHOME))
    os.environ["PATH"]=QHOME+os.pathsep+os.environ.get("PATH","")
    from qfxPyApi import qxapp,qxcmd
    from qfxPyApi.qxmod.runtime import getActiveModel
    qxapp.initialize()
    if MODE=="poly":
        qxcmd.ICmdImportMesh([str(ROOT/"cases/poly_roundtrip/02_mesh/mesh.cgns")])
    else:
        op=qxcmd.ICmdOpenCaseParameter()
        op.caseFile=str(ROOT/"cases/baseline/03_project"/("model.qfx" if MODE=="base" else "variant-transient.qfx"))
        op.onlyLoadCase=False
        qxcmd.ICmdOpenCase(op)
        KEEP.append(op)
    model=getActiveModel()
    control=model.solverSet.iteration
    parallel=model.solverSet.mpiOption
    report={"mode":MODE,"time_step_s":control.unitTimeStep.value,"time_steps":control.numTimeSteps,
        "cores":parallel.numCoreMPI,"mpi_enabled":parallel.flagMPI,
        "zones":[{"name":model.qxZoneMng[i].name,"nodes":model.qxZoneMng[i].pointCount,"cells":model.qxZoneMng[i].cellCount,
            "boundaries":{model.qxZoneMng[i].surface(j).name:model.qxZoneMng[i].surface(j).count for j in range(model.qxZoneMng[i].surfaceCount)}} for i in range(len(model.qxZoneMng))]}
    if MODE=="transient":
        assert abs(report["time_step_s"]-.005)<1e-12 and report["time_steps"]==3
    if MODE=="base":
        assert report["cores"]==2 and report["mpi_enabled"]
    (ROOT/"evidence"/("control-"+MODE+".json")).write_text(json.dumps(report,indent=2),encoding="utf-8")
    print("CONTROL_READBACK",json.dumps(report),flush=True)


if __name__=="__main__":
    try:
        main()
        sys.stdout.flush()
        sys.stderr.flush()
        os._exit(0)
    except Exception:
        traceback.print_exc()
        sys.stdout.flush()
        sys.stderr.flush()
        os._exit(1)
