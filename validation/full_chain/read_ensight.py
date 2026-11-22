# -*- coding: utf-8 -*-
"""使用独立 VTK EnSight reader 验证交接文件；不是运行 EnSight 桌面客户端。"""
from pathlib import Path
import json
import sys
import vtk

CASE=Path(sys.argv[1])
source=CASE/"04_results/ensight handoff/results.case"
reader=vtk.vtkGenericEnSightReader()
reader.SetCaseFileName(str(source))
reader.ReadAllVariablesOn()
reader.Update()
output=reader.GetOutput()
blocks=[]
for i in range(output.GetNumberOfBlocks()):
    block=output.GetBlock(i)
    if block is None:
        raise ValueError("EnSight 读回空分块")
    fields={block.GetPointData().GetArrayName(j):block.GetPointData().GetArray(j).GetRange() for j in range(block.GetPointData().GetNumberOfArrays())}
    assert set(fields)=={"Pressure","VelocityMagnitude","VelocityX","VelocityY","VelocityZ"}
    blocks.append(dict(name=output.GetMetaData(i).Get(vtk.vtkCompositeDataSet.NAME()),points=block.GetNumberOfPoints(),cells=block.GetNumberOfCells(),fields=fields))
assert len(blocks)==4 and sorted(item["cells"] for item in blocks)==[26,26,756,1114]
report={"reader":"VTK "+vtk.vtkVersion.GetVTKVersion()+" vtkGenericEnSightReader","client_gui_tested":False,"path":str(source),"blocks":blocks,"passed":True}
(CASE/"checks/ensight-readback.json").write_text(json.dumps(report,indent=2),encoding="utf-8")
print("ENSIGHT_READER_PASS",json.dumps(report))
