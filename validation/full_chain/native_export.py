# -*- coding: utf-8 -*-
"""以 qFlux 官方 API 回读完成场并导出，源 QFX/DAT 只读；需要 Python 3.8。"""
from pathlib import Path
import hashlib
import json
import os
import sys
import traceback

# 可调参数由命令行指定：案例目录、导出格式；结果固定进入案例下的新目录。
CASE=Path(sys.argv[1]).resolve()
FORMAT=sys.argv[2]
QHOME=r"C:\Program Files\TenFong\QFLUX"
FIELDS=["p","U.x","U.y","U.z","U.mag"]
KEEP=[]


def main():
    sys.path.insert(0,QHOME)
    KEEP.append(os.add_dll_directory(QHOME))
    os.environ["PATH"]=QHOME+os.pathsep+os.environ.get("PATH","")
    from qfxPyApi import qxapp,qxcmd
    from qfxPyApi.qxmod.runtime import getActiveModel
    qxapp.initialize()
    qfx=CASE/"03_project/model.qfx"
    candidates=[p for p in (CASE/"03_project/core/data").glob("*.dat") if p.stem.rsplit("-",1)[-1].isdigit() and not p.stem.endswith("-00000")]
    if not candidates:
        raise ValueError("没有非初始化完整场；拒绝导出")
    data=max(candidates,key=lambda p:int(p.stem.rsplit("-",1)[-1]))
    out=CASE/"04_results"/("native-"+FORMAT)
    out.mkdir(exist_ok=False)
    op=qxcmd.ICmdOpenCaseParameter()
    op.caseFile=str(qfx)
    op.onlyLoadCase=False
    qxcmd.ICmdOpenCase(op)
    KEEP.append(op)
    dp=qxcmd.ICmdOpenDataParameter()
    dp.dataFile=str(data)
    qxcmd.ICmdOpenData(dp)
    KEEP.append(dp)
    model=getActiveModel()
    available=[dict(id=model.scalarMng[i].id,field=model.scalarMng[i].fieldName) for i in range(len(model.scalarMng))]
    selected=[item["id"] for item in available if item["field"] in FIELDS]
    if len(selected)!=len(FIELDS):
        raise ValueError("所需场缺失："+repr(available))
    parameter=qxcmd.ICmdExportFileParameter()
    parameter.FileType=getattr(qxcmd.fileTypeEnum,FORMAT)
    extension={"cgns_HDF5":"cgns","TF_HDF5":"h5","HW_HDF5":"h5","vtk_xml":"vtu"}[FORMAT]
    parameter.FilePath=str(out/("fields."+extension))
    parameter.Zones=[model.qxZoneMng[i].name for i in range(len(model.qxZoneMng))]
    parameter.ScalarIDs=selected
    parameter.ScalarDataMethod=3
    qxcmd.ICmdExportFile(parameter)
    KEEP.append(parameter)
    report={"qfx":str(qfx),"qfx_sha256":hashlib.sha256(qfx.read_bytes()).hexdigest(),"data":str(data),
        "data_sha256":hashlib.sha256(data.read_bytes()).hexdigest(),"iteration":int(data.stem.rsplit("-",1)[-1]),
        "format":FORMAT,"fields_requested":FIELDS,"available":available,"zones":parameter.Zones,
        "boundaries":[model.boundaryMng[i].name for i in range(len(model.boundaryMng))],
        "files":[dict(path=str(p),bytes=p.stat().st_size,sha256=hashlib.sha256(p.read_bytes()).hexdigest()) for p in out.rglob("*") if p.is_file()]}
    if not report["files"]:
        raise ValueError("官方导出未生成任何文件")
    (out/"provenance.json").write_text(json.dumps(report,indent=2),encoding="utf-8")
    print("QFLUX_EXPORT",json.dumps(report),flush=True)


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
