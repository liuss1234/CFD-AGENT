# -*- coding: utf-8 -*-
"""测试官方配置 API 的持久化；热/辐射案例只做合法输入与回读，不声称已求解。"""
from pathlib import Path
import json
import os
import sys
import traceback

CASE=Path(sys.argv[1]).resolve()
MODE=sys.argv[2]
READ_ONLY=len(sys.argv)>3 and sys.argv[3]=="inspect"
QHOME=r"C:\Program Files\TenFong\QFLUX"
TIME_STEP_S=0.005                 # 5 ms 按 SI 输入。
WALL_K=60.0+273.15              # 60 摄氏度转换为 K。
KEEP=[]


def main():
    sys.path.insert(0,QHOME)
    KEEP.append(os.add_dll_directory(QHOME))
    os.environ["PATH"]=QHOME+os.pathsep+os.environ.get("PATH","")
    from qfxPyApi import qxapp,qxcmd
    from qfxPyApi.qxmod import physics,region,boundary,types
    from qfxPyApi.qxmod.runtime import getActiveModel
    qxapp.initialize()
    target=CASE/"03_project"/("variant-"+MODE+".qfx")
    op=qxcmd.ICmdOpenCaseParameter()
    op.caseFile=str(target if READ_ONLY else CASE/"03_project/model.qfx")
    op.onlyLoadCase=False
    qxcmd.ICmdOpenCase(op)
    KEEP.append(op)
    model=getActiveModel()
    name=model.regionMng[0].name
    if not READ_ONLY:
        if target.exists():
            raise FileExistsError(target)
        if MODE=="kw":
            turb=physics.CTurbulenceModel.Create(physics.CTurbulenceModelTurbulenceMethod.KW)
            qxcmd.ICmdSetTurbulence(name,turb)
            KEEP.append(turb)
        elif MODE=="transient":
            qxcmd.ICmdSetTimeMode(region.txSolverPatternESTType.UnSteady)
            it=model.solverSet.iteration
            dt=it.unitTimeStep
            dt.value=TIME_STEP_S
            it.unitTimeStep=dt
            it.numTimeSteps=3
            it.numIteration=10
            qxcmd.ICmdSetIterationControl(it)
            KEEP.extend([it,dt])
        elif MODE=="heat_do":
            qxcmd.ICmdSetEnergy(name,True)
            rad=physics.txRadiationModelPattern()
            rad.on=True
            rad_model=physics.txDOModel()
            rad_model.thetaDivisions=2
            rad_model.phiDivisions=2
            rad.model=rad_model
            qxcmd.ICmdSetRadiationPattern(name,rad)
            wall=boundary.CBCWall()
            pri=wall.pri
            energy=pri.energy
            thermal=boundary.CTemperatureThermal()
            temperature=types.variant()
            temperature.value=WALL_K
            thermal.temperature=temperature
            energy.thermalConditionType=boundary.CThermalConditionBaseType.Temperature
            energy.thermalCondition=thermal
            pri.energy=energy
            wall.pri=pri
            qxcmd.ICmdSetBoundaryCondition("wall_duct",wall)
            KEEP.extend([rad,rad_model,wall,pri,energy,thermal,temperature])
        else:
            raise ValueError("未知测试模式："+MODE)
        save=qxcmd.ICmdSaveCaseParameter()
        save.caseFile=str(target)
        save.fileType=1
        save.persistence=qxcmd.ESaveCasePersistence.ProjectFile
        qxcmd.ICmdSaveCase(save)
        KEEP.append(save)
    out=CASE/"checks"/("physics-"+MODE+("-readback" if READ_ONLY else "-setup"))
    out.mkdir(exist_ok=False)
    qxcmd.ICmdExportCaseJson(str(out/"settings.json"))
    print("PHYSICS_VARIANT",MODE,"independent_readback",READ_ONLY,str(target),flush=True)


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
