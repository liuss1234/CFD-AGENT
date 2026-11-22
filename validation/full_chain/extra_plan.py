# -*- coding: utf-8 -*-
"""补充六面体、原生多面体编码回读、含空格路径和归档重名测试。"""
from pathlib import Path
import hashlib
import json
import shutil
import sys

ROOT=Path(sys.argv[1])
QPYTHON=r"D:\CFD_Tools\qflux_py38\python.exe"
BASE=ROOT/"cases/baseline"
steps=[]


def new_case(name):
    path=ROOT/"cases"/name
    path.mkdir(exist_ok=False)
    for sub in ["01_geometry","02_mesh","03_project","04_results","checks"]:
        (path/sub).mkdir()
    return path


def add(ident,name,tool,args,config=None):
    row=dict(id=ident,case=name,name=tool,args=args)
    if config:
        row["config"]=config
    steps.append(row)


roundtrip=new_case("poly_roundtrip")
source=BASE/"04_results/native-cgns_HDF5/fields.cgns"
shutil.copy2(source,roundtrip/"02_mesh/mesh.cgns")
for name in ["case.json","environment.json","regions.json"]:
    shutil.copy2(BASE/name,roundtrip/name)
check=json.loads((BASE/"checks/mesh.json").read_text(encoding="utf-8"))
check["cgns_sha256"]=hashlib.sha256(source.read_bytes()).hexdigest()
(roundtrip/"checks/mesh.json").write_text(json.dumps(check),encoding="utf-8")
add("M10_ngon_roundtrip","poly_roundtrip","run_command",{"program":QPYTHON,"args":[str(ROOT/"tools/qflux_case_audit.py"),"inspect","--mesh","--case",str(roundtrip),"--output","checks/roundtrip"]})

hexcase=new_case("hex_gmsh")
geo='''SetFactory("OpenCASCADE");
Box(1)={0,0,0,0.12,0.01,0.01};
Transfinite Curve{:}=3;
Transfinite Surface{:};
Recombine Surface{:};
Transfinite Volume{:};
Physical Volume("fluid_main")={1};
Mesh.MshFileVersion=2.2;
'''
(hexcase/"02_mesh/hex.geo").write_text(geo,encoding="utf-8")
add("M11_hex_generation","hex_gmsh","run_mesh",{"input":"02_mesh/hex.geo"})
code="import gmsh,json;gmsh.initialize();gmsh.open('02_mesh/mesh.msh');types,tags,conn=gmsh.model.mesh.getElements(3);print('MESH_TYPES',json.dumps([(gmsh.model.mesh.getElementProperties(int(t))[0],len(a)) for t,a in zip(types,tags)]));gmsh.finalize()"
add("M12_hex_readback","hex_gmsh","run_command",{"program":sys.executable,"args":["-c",code]})

spaced=new_case("case with spaces")
shutil.copy2(BASE/"03_project/model.qfx",spaced/"03_project/model.qfx")
for stage in ["preprocess","partition","solve","recombine"]:
    add("S11_spaces_"+stage,"case with spaces","qflux_run",{"stage":stage,"qfx":"03_project/model.qfx"},{"qflux":{"cores":1}})

add("P02_invalid_mesh_parameter","hex_gmsh","run_mesh",{"input":"02_mesh/hex.geo","size_m":-0.001,"output":"02_mesh/ignored-size.msh"})
steps.append(dict(id="A09_stale_archive",case="archive_fixture",kind="archive"))
plan=json.loads((ROOT/"plan-build.json").read_text(encoding="utf-8"))
plan.update(output="observations-extra.jsonl",steps=steps)
(ROOT/"plan-extra.json").write_text(json.dumps(plan,indent=2),encoding="utf-8")
