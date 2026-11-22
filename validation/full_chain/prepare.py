# -*- coding: utf-8 -*-
"""准备隔离的全链路验收输入，不修改已有 CFD 案例或用户配置。"""
from pathlib import Path
import json
import shutil
import sys

# 所有机器路径和验收控制集中于此；可传第一个参数指定新的证据目录。
DEFAULT_ROOT = Path(r"C:\Users\liuss\Documents\ChatGPT\AI智能体开发\CFD-Agent-Audit-20261121")
FREECAD = r"D:\Program Files\FreeCAD 1.1\bin\FreeCADCmd.exe"
GMSH = r"D:\Program Files\FreeCAD 1.1\bin\gmsh.exe"
PYTHON = sys.executable
QPYTHON = r"D:\CFD_Tools\qflux_py38\python.exe"
QHOME = r"C:\Program Files\TenFong\QFLUX"
MPI = r"C:\Program Files\Microsoft MPI\Bin\mpiexec.exe"
SKILL = Path(r"C:\Users\liuss\.codex\skills\cfd-case-workflow")
SUBDIRS = ["01_geometry", "02_mesh", "03_project", "04_results"]


def write(path, value):
    """仅在新建的验收根目录中写入文本或 JSON。"""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) if not isinstance(value, str) else value, encoding="utf-8")


def main():
    root = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_ROOT
    root.mkdir(parents=True, exist_ok=False)
    (root / "evidence").mkdir()
    shutil.copytree(SKILL / "scripts", root / "tools", ignore=shutil.ignore_patterns("__pycache__"))
    config = {"workspace": str(root / "cases"), "geometry": {"exe": FREECAD}, "mesh": {"exe": GMSH},
              "qflux": {"root": QHOME, "cores": 2, "mpi": MPI, "solve_timeout_mins": 2}, "command_timeout_mins": 2}
    steps = []

    def case(name):
        path = root / "cases" / name
        for sub in SUBDIRS:
            (path / sub).mkdir(parents=True, exist_ok=True)
        return path

    def tool(ident, name, args, c="baseline", **kwargs):
        steps.append(dict(id=ident, case=c, name=name, args=args, **kwargs))

    freecad_script = '''import FreeCAD as App, Part, json
from pathlib import Path
root = Path(__file__).resolve().parents[1]
doc = App.newDocument("AuditDuct")
a = Part.makeBox(60,10,10)
b = Part.makeBox(60,10,10,App.Vector(60,0,0))
raw = a.fuse(b)
clean = raw.removeSplitter()
obj = doc.addObject("Part::Feature","fluid_main")
obj.Label = "fluid_main"
obj.Shape = clean
doc.recompute()
target = root / "01_geometry" / "duct_mm.step"
Part.export([obj],str(target))
reloaded = Part.Shape()
reloaded.read(str(target))
faces = {"inlet":[],"outlet":[],"wall_duct":[]}
for i,face in enumerate(reloaded.Faces,1):
    x=face.CenterOfMass.x
    faces["inlet" if abs(x)<1e-7 else "outlet" if abs(x-120)<1e-7 else "wall_duct"].append(i)
report = {"freecad_version":App.Version(),"source_units":"mm","declared_length":"120 mm",
    "parsed_length_m":App.Units.Quantity("120 mm").getValueAs("m").Value,
    "valid":reloaded.isValid(),"closed":reloaded.isClosed(),"solids":len(reloaded.Solids),
    "raw_faces":len(raw.Faces),"clean_faces":len(clean.Faces),"roundtrip_faces":len(reloaded.Faces),
    "bbox_mm":[reloaded.BoundBox.XLength,reloaded.BoundBox.YLength,reloaded.BoundBox.ZLength],
    "volume_mm3":reloaded.Volume,"semantic_names":faces}
(root/"geometry_check.json").write_text(json.dumps(report,indent=2),encoding="utf-8")
assert report["valid"] and report["closed"] and report["solids"]==1
doc.saveAs(str(root/"01_geometry"/"duct.FCStd"))
print("GEOMETRY_CHECK",json.dumps(report))
'''
    geo_template = '''SetFactory("OpenCASCADE");
Merge "../01_geometry/duct_mm.step";
Dilate {{0,0,0},0.001} { Volume{:}; }
eps=1e-7;
inlet()=Surface In BoundingBox{-eps,-eps,-eps,eps,0.0100001,0.0100001};
outlet()=Surface In BoundingBox{0.1199999,-eps,-eps,0.1200001,0.0100001,0.0100001};
walls()=Surface{:}; walls()-=inlet(); walls()-=outlet();
Physical Volume("fluid_main")={Volume{:}};
Physical Surface("inlet")={inlet()};
Physical Surface("outlet")={outlet()};
Physical Surface("wall_duct")={walls()};
Mesh.CharacteristicLengthMin=SIZE;
Mesh.CharacteristicLengthMax=SIZE;
Mesh.MshFileVersion=2.2;
General.NumThreads=2;
'''
    for name, size in [("baseline", .004), ("fine", .0025)]:
        path = case(name)
        write(path / "01_geometry/build.py", freecad_script)
        write(path / "02_mesh/duct.geo", geo_template.replace("SIZE",str(size)))
        cfg = json.loads((SKILL / "assets/duct.case.json").read_text(encoding="utf-8"))
        cfg["name"] = "agent_audit_" + name
        cfg["mesh"].update(size_m=size)
        cfg["physics"]["inlet_speed_m_s"] = .01
        cfg["solver"].update(max_iterations=1000, save_interval=100)
        cfg["files"].update(mesh_msh="02_mesh/mesh.msh",mesh_cgns="02_mesh/mesh.cgns",qfx="03_project/model.qfx")
        write(path / "case.json",cfg)
        write(path / "environment.json",{"build_python":PYTHON,"qflux_python":QPYTHON,"qflux_home":QHOME,
            "cgns_library":QHOME+r"\qxcgns450.dll","cgns_index_bits":32,"extra_python_paths":[]})
        write(path / "regions.json",{"units":"m","zones":[{"name":"fluid_main","physical_volume":"fluid_main",
            "kind":"fluid","region":"fluid","bbox_m":[[0,0,0],[.12,.01,.01]],"cad_volume_m3":.000012,
            "boundaries":[{"name":"inlet","physical_surface":"inlet","role":"velocity_inlet"},
            {"name":"outlet","physical_surface":"outlet","role":"pressure_outlet"},
            {"name":"wall_duct","physical_surface":"wall_duct","role":"wall"}]}],"interfaces":[]})
        tool("G01_"+name,"run_geometry",{"script":"01_geometry/build.py"},name)
        tool("M01_"+name,"run_mesh",{"input":"02_mesh/duct.geo"},name)
        tool("M02_"+name,"run_command",{"program":PYTHON,"args":[str(root/"tools/mesh_export.py"),"--case",str(path)]},name)

    stale = root / "cases/baseline"
    write(stale/"01_geometry/no_export.py","print('NO_NEW_GEOMETRY')\n")
    tool("G02_stale_artifact","run_geometry",{"script":"01_geometry/no_export.py"})
    for name in ["freecad_error","mesh_invalid","mesh_empty","no_executable","exceptions","bad_geometry"]:
        case(name)
    write(root/"cases/freecad_error/01_geometry/fail.py","raise RuntimeError('AUDIT_FREECAD_INPUT_ERROR')\n")
    tool("G03_freecad_error","run_geometry",{"script":"01_geometry/fail.py"},"freecad_error")
    tool("G04_missing_file","run_geometry",{"script":"01_geometry/absent.py"},"exceptions")
    write(root/"cases/mesh_invalid/02_mesh/bad.geo","THIS IS NOT GMSH SYNTAX !\n")
    tool("M03_syntax_error","run_mesh",{"input":"02_mesh/bad.geo"},"mesh_invalid")
    write(root/"cases/mesh_empty/02_mesh/point.geo","Point(1)={0,0,0,1};\n")
    tool("M04_no_volume_cells","run_mesh",{"input":"02_mesh/point.geo"},"mesh_empty")
    write(root/"cases/no_executable/01_geometry/build.py","print('unused')\n")
    tool("E01_start_failure","run_geometry",{"script":"01_geometry/build.py"},"no_executable",
         config={"geometry":{"exe":str(root/"absent-FreeCAD.exe")}})
    tool("E02_nonzero_exit","run_command",{"program":PYTHON,"args":["-c","import sys;print('TOOL_ERROR',file=sys.stderr);sys.exit(17)"]},"exceptions")
    tool("E03_resource_error_injected","run_command",{"program":PYTHON,"args":["-c","raise MemoryError('SIMULATED_RESOURCE_EXHAUSTION')"]},"exceptions")
    tool("E04_invalid_json","run_mesh",{},"exceptions",raw_args="{broken")
    tool("E05_bad_args_type","run_command",{"program":PYTHON,"args":[123]},"exceptions")
    tool("E06_missing_qfx","qflux_run",{"stage":"preprocess","qfx":"03_project/missing.qfx"},"exceptions")
    tool("P01_negative_cores","configure",{"cores":-2},"exceptions")
    write(root/"cases/bad_geometry/01_geometry/fake.py","from pathlib import Path\nPath('01_geometry/fake.step').write_text('NOT A STEP FILE')\n")
    tool("G05_corrupt_nonempty_step","run_geometry",{"script":"01_geometry/fake.py"},"bad_geometry",
         config={"geometry":{"exe":PYTHON,"args_template":'"{exe}" "{script}"'}})
    residuals = {"S01_valid_no_field":"# iter continuity U.x\n10 1e-7 2e-7\n",
        "S02_nan":"# iter continuity U.x\n10 NaN 2e-7\n",
        "S03_inf":"# iter continuity U.x\n10 inf 2e-7\n",
        "S04_diverging":"# iter continuity U.x\n9 1e-2 1e-2\n10 1e4 1e4\n",
        "S05_negative":"# iter continuity U.x\n10 -1 -2\n",
        "S06_truncated_tail":"# iter continuity U.x\n10 1e-7 2e-7\n11 1e-7\n",
        "S07_mixed_regions":"# iter continuity U.x\n10 1e-7 2e-7\n"}
    for ident, text in residuals.items():
        path = case(ident)
        write(path/"03_project/core/data/fluid-Residual.dat",text)
        if ident=="S07_mixed_regions":
            write(path/"03_project/core/data/solid-Residual.dat","# iter T\n10 NaN\n")
        steps.append(dict(id=ident,case=ident,kind="verify"))
    for ident, code in [("E07_timeout","import time;print('START',flush=True);time.sleep(5)"),
                        ("E08_closed_pipes","import os,time;os.close(1);os.close(2);time.sleep(3)")]:
        steps.append(dict(id=ident,case="exceptions",kind="process",program=PYTHON,args=["-c",code],timeout_ms=500))
    write(root/"plan-initial.json",dict(root=str(root),config=config,output="observations-initial.jsonl",steps=steps))
    write(root/"environment-summary.json",dict(freecad=FREECAD,gmsh=GMSH,python=PYTHON,qflux_python=QPYTHON,qflux_home=QHOME,mpi=MPI))
    print(root)


if __name__ == "__main__":
    main()
