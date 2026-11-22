# -*- coding: utf-8 -*-
"""独立回读原生导出，比较 CGNS 与两种 HDF5 的实际单元场、尺寸及边界标签。"""
from pathlib import Path
import hashlib
import json
import sys
import h5py
import numpy as np

CASE=Path(sys.argv[1])
EXPECTED_FIELDS=["Pressure","VelocityX","VelocityY","VelocityZ","VelocityMagnitude"]
EXPECTED_BOUNDARIES={"inlet","outlet","wall_duct"}


def label(item):
    """标签属于 CGNS 结构，不能靠扩展名断言文件内容。"""
    value=item.attrs.get("label",b"")
    return value.decode() if isinstance(value,bytes) else str(value)


def inspect_cgns(path):
    report={"path":str(path),"sha256":hashlib.sha256(path.read_bytes()).hexdigest(),"zones":{}}
    fields={}
    with h5py.File(path,"r") as file:
        report["version"]=float(file["CGNSLibraryVersion/ data"][0])
        for base in file.values():
            if label(base)!="CGNSBase_t":
                continue
            for zone in base.values():
                if label(zone)!="Zone_t":
                    continue
                n,c,_=zone[" data"][...].ravel()
                xyz=np.column_stack([zone["GridCoordinates/"+axis+"/ data"][...].ravel() for axis in ["CoordinateX","CoordinateY","CoordinateZ"]])
                assert len(xyz)==n and np.isfinite(xyz).all()
                boundaries={}
                for patch in zone["ZoneBC"].values():
                    name=bytes(patch["FamilyName/ data"][...]).decode().strip("\0")
                    boundaries[name]=int(patch["PointList/ data"].size)
                assert set(boundaries)==EXPECTED_BOUNDARIES
                summary={"nodes":int(n),"cells":int(c),"bbox_m":[xyz.min(axis=0).tolist(),xyz.max(axis=0).tolist()],
                    "boundary_vertex_counts":boundaries,"solutions":{},"sections":{}}
                for section in zone.values():
                    if label(section)=="Elements_t":
                        summary["sections"][section.name.rsplit("/",1)[-1]]={"type":int(section[" data"][0]),"range":section["ElementRange/ data"][...].ravel().tolist()}
                    if label(section)!="FlowSolution_t":
                        continue
                    cell=section.name.rsplit("/",1)[-1].startswith("FlowSolution.E")
                    actual={name:section[name+"/ data"][...].ravel() for name in EXPECTED_FIELDS if name in section}
                    assert set(actual)==set(EXPECTED_FIELDS),"导出字段缺失"
                    assert all(len(v)==(c if cell else n) and np.isfinite(v).all() for v in actual.values()),"字段长度错误或 NaN/Inf"
                    summary["solutions"]["cell" if cell else "node"]={name:{"count":len(v),"min":float(v.min()),"max":float(v.max())} for name,v in actual.items()}
                    if cell:
                        fields=actual
                report["zones"][zone.name.rsplit("/",1)[-1]]=summary
    assert report["zones"],"没有网格区"
    return report,fields


def main():
    root=CASE/"04_results"
    cgns,fields=inspect_cgns(root/"native-cgns_HDF5/fields.cgns")
    report={"cgns":cgns,"hdf5":{}}
    if (root/"native-TF_HDF5/fields.h5").exists():
        for fmt,fieldpath,boundarypath in [
            ("TF_HDF5","Mesh/Series0/fluid_main/CellResults","Mesh/Series0/fluid_main/Sets"),
            ("HW_HDF5","Domain/TransientAnalysis/67/fluid_main/CellData","Domain/Surfaces")]:
            path=root/("native-"+fmt)/"fields.h5"
            with h5py.File(path,"r") as f:
                group=f[fieldpath]
                errors={name:float(np.max(np.abs(values-group[name.replace('Velocity','Velocity-') if name.startswith('Velocity') else name][...].ravel()))) for name,values in fields.items()}
                assert all(value==0 for value in errors.values()),"跨格式单元数据不一致"
                assert set(f[boundarypath])==EXPECTED_BOUNDARIES
                report["hdf5"][fmt]={"field_max_abs_difference_from_cgns":errors,"boundaries":sorted(f[boundarypath]),"passed":True}
    report["passed"]=True
    out=CASE/"checks/export-readback.json"
    out.parent.mkdir(parents=True,exist_ok=True)
    out.write_text(json.dumps(report,indent=2),encoding="utf-8")
    print("EXPORT_READBACK_PASS",out)


if __name__=="__main__":
    if len(sys.argv)>2:
        inspect_cgns(Path(sys.argv[2]))
        print("SINGLE_CGNS_CHECK_PASS")
    else:
        main()
