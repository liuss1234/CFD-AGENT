# -*- coding: utf-8 -*-
"""把 qFlux 已导出的原生节点场直接封装为 EnSight Gold；不运行 CFD 或重构场。"""
from pathlib import Path
import json
import sys
import h5py
import numpy as np

CASE=Path(sys.argv[1])
OUT=CASE/"04_results/ensight handoff"
FIELDS=["Pressure","VelocityMagnitude","VelocityX","VelocityY","VelocityZ"]


def lines(values):
    """按 EnSight ASCII 规定逐行输出，避免受平台区域数字格式影响。"""
    return "\n".join("%.16e"%value for value in np.asarray(values).ravel())+"\n"


def variable_elements(section):
    """兼容新 CGNS offset 与本机原生 CGNS 3.4 的带长度连接流。"""
    data=section["ElementConnectivity/ data"][...].ravel().tolist()
    if "ElementStartOffset" in section:
        offsets=section["ElementStartOffset/ data"][...].ravel().tolist()
        rows=[data[a:b] for a,b in zip(offsets[:-1],offsets[1:])]
    else:
        rows=[]
        pos=0
        while pos<len(data):
            count=data[pos]
            assert count>0
            rows.append(data[pos+1:pos+1+count])
            pos+=count+1
        assert pos==len(data)
    extent=section["ElementRange/ data"][...].ravel()
    assert len(rows)==extent[1]-extent[0]+1
    return int(extent[0]),rows


def main():
    OUT.mkdir(exist_ok=False)
    source=CASE/"04_results/native-cgns_HDF5/fields.cgns"
    with h5py.File(source,"r") as f:
        zone=f["QFX_MESH_UnstrF/fluid_main"]
        xyz=np.column_stack([zone["GridCoordinates/"+axis+"/ data"][...].ravel() for axis in ["CoordinateX","CoordinateY","CoordinateZ"]])
        parts=[]
        faces={}
        cells=[]
        for name,node in zone.items():
            if node.attrs.get("label")!=b"Elements_t":
                continue
            element_type=int(node[" data"][0])
            if element_type==22:
                start,rows=variable_elements(node)
                faces.update({start+i:row for i,row in enumerate(rows)})
                if name!="inner-face":
                    parts.append((name,"nsided",rows))
            elif element_type==23:
                _,cells=variable_elements(node)
            else:
                raise ValueError("本适配器显式接受 NGON/NFACE，拒绝静默忽略其他单元类型")
        assert cells and faces
        volume=[[faces[abs(face)][::(-1 if face<0 else 1)] for face in cell] for cell in cells]
        parts.insert(0,("fluid_main","nfaced",volume))
        data={name:zone["FlowSolution.N:1/"+name+"/ data"][...].ravel() for name in FIELDS}
    text="EnSight Gold\nQFlux native exported fields; SI\nnode id assign\nelement id assign\n"
    for index,(name,kind,connectivity) in enumerate(parts,1):
        text+="part\n%d\n%s\ncoordinates\n%d\n"%(index,name,len(xyz))
        for axis in range(3):
            text+=lines(xyz[:,axis])
        text+=kind+"\n"+str(len(connectivity))+"\n"
        text+="\n".join(str(len(row)) for row in connectivity)+"\n"
        if kind=="nfaced":
            text+="\n".join(str(len(face)) for cell in connectivity for face in cell)+"\n"
            text+="\n".join(" ".join(map(str,face)) for cell in connectivity for face in cell)+"\n"
        else:
            text+="\n".join(" ".join(map(str,row)) for row in connectivity)+"\n"
    (OUT/"mesh.geo").write_text(text,encoding="ascii")
    case="FORMAT\ntype: ensight gold\n\nGEOMETRY\nmodel: mesh.geo\n\nVARIABLE\n"
    for name,values in data.items():
        content=name+"\n"
        for index,_ in enumerate(parts,1):
            content+="part\n%d\ncoordinates\n"%index+lines(values)
        filename=name+".scl"
        (OUT/filename).write_text(content,encoding="ascii")
        case+="scalar per node: %s %s\n"%(name,filename)
    (OUT/"results.case").write_text(case,encoding="ascii")
    (OUT/"handoff.json").write_text(json.dumps({"source_cgns":str(source),"case_file":str(OUT/"results.case"),
        "parts":[{"name":name,"element_type":kind,"cells":len(conn)} for name,kind,conn in parts],"fields":FIELDS,
        "units":{"coordinates":"m","Pressure":"Pa","Velocity":"m/s"},
        "method":"原生导出节点场直接复制；外部格式适配，不是 Agent 内部后处理计算", "client_gui_tested":False},indent=2),encoding="utf-8")
    print("ENSIGHT_HANDOFF_READY",OUT/"results.case")


if __name__=="__main__":
    main()
