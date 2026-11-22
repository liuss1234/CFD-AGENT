# -*- coding: utf-8 -*-
"""准备交互修复的真实工具回归；仅创建新案例，不改既有审计和用户案例。"""
from pathlib import Path
import json
import shutil
import sys

ROOT = Path(sys.argv[1])
SOURCE = Path(r'C:\Users\liuss\QFluxCases\AgentRepair20261121')
FREECAD = r'D:\Program Files\FreeCAD 1.1\bin\FreeCADCmd.exe'
GMSH = r'D:\Program Files\FreeCAD 1.1\bin\gmsh.exe'
PYTHON = sys.executable
QPYTHON = r'D:\CFD_Tools\qflux_py38\python.exe'
STEPS = []


def write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(data if isinstance(data, str) else json.dumps(data, ensure_ascii=False, indent=2), encoding='utf-8')


def case(name):
    path = ROOT / 'cases' / name
    path.mkdir(parents=True, exist_ok=False)
    for directory in ['01_geometry', '02_mesh', '03_project', '04_results']:
        (path / directory).mkdir()
    return path


def add(ident, name, tool, args, **extra):
    STEPS.append(dict(id=ident, case=name, name=tool, args=args, **extra))


def main():
    (ROOT / 'tools').mkdir(exist_ok=True)
    for name in ['mesh_export_vtk.py', 'cfd_common.py', 'qflux_case_audit.py']:
        shutil.copy2(SOURCE / 'tools' / name, ROOT / 'tools' / name)
    for name, visible in [('background', False), ('可视化直管', True)]:
        target = case(name)
        for item in ['case.json', 'regions.json', 'environment.json', '01_geometry/build.py']:
            shutil.copy2(SOURCE / 'cases/fine' / item, target / item)
        shutil.copy2(SOURCE / 'cases/fine/02_mesh/duct.geo', target / '02_mesh/duct.geo')
        config = json.loads((target / 'case.json').read_text(encoding='utf-8'))
        config['name'] = 'agent_interaction_visual' if visible else 'agent_interaction_background'
        config['solver']['cores'] = 1
        write(target / 'case.json', config)
        add('V_geometry_' + name, name, 'run_geometry', dict(script='01_geometry/build.py'), config={'geometry': {'visualize': visible}})
        add('V_mesh_' + name, name, 'run_mesh', dict(input='02_mesh/duct.geo'), config={'mesh': {'visualize': visible}})
        if visible:
            add('V_export', name, 'run_command', dict(program=PYTHON, args=[str(ROOT / 'tools/mesh_export_vtk.py'), '--case', str(target)]))
            for action in ['setup-basic', 'inspect']:
                add('V_' + action, name, 'run_command', dict(program=QPYTHON, args=[str(ROOT / 'tools/qflux_case_audit.py'), action, '--case', str(target)]))
            for stage in ['preprocess', 'partition', 'solve', 'recombine']:
                add('V_' + stage, name, 'qflux_run', dict(stage=stage, qfx='03_project/model.qfx'))
    target = case('plane')
    write(target / '02_mesh/plane.geo', 'SetFactory("OpenCASCADE");\nRectangle(1)={0,0,0,0.12,0.01};\nPhysical Surface("fluid_main")={1};\nMesh.MeshSizeMin=0.003;Mesh.MeshSizeMax=0.003;Mesh.MshFileVersion=2.2;\n')
    add('V_mesh_2d', 'plane', 'run_mesh', dict(input='02_mesh/plane.geo', dimension=2))
    for name in ['freecad_error', 'gmsh_error', 'cancel_freecad', 'cancel_gmsh', 'launch_error']:
        target = case(name)
        if name == 'freecad_error':
            write(target / '01_geometry/build.py', 'raise RuntimeError("intentional GUI script error")\n')
            add('V_error_freecad', name, 'run_geometry', dict(script='01_geometry/build.py'))
        elif name == 'gmsh_error':
            write(target / '02_mesh/mesh.geo', 'THIS IS INVALID GMSH INPUT;\n')
            add('V_error_gmsh', name, 'run_mesh', dict(input='02_mesh/mesh.geo'))
        elif name == 'cancel_freecad':
            write(target / '01_geometry/build.py', 'import FreeCAD as App, Part, time\ndoc=App.newDocument("AgentCancelTest")\nPart.show(Part.makeBox(10,10,10))\ndoc.recompute()\ntime.sleep(20)\nPart.export(doc.Objects,"01_geometry/partial.step")\n')
            add('V_cancel_freecad', name, 'run_geometry', dict(script='01_geometry/build.py'), cancel_after_ms=5000)
        elif name == 'cancel_gmsh':
            write(target / '02_mesh/mesh.geo', 'Sleep 20;\nPoint(1)={0,0,0,1};\n')
            add('V_cancel_gmsh', name, 'run_mesh', dict(input='02_mesh/mesh.geo'), cancel_after_ms=5000)
        else:
            write(target / '01_geometry/build.py', 'print("unused")\n')
            add('V_launch_error', name, 'run_geometry', dict(script='01_geometry/build.py'), config={'geometry': {'gui_exe': str(ROOT / 'absent-FreeCAD.exe')}})
    config = dict(workspace=str(ROOT / 'cases'), command_timeout_mins=2,
                  geometry=dict(exe=FREECAD, visualize=True),
                  mesh=dict(exe=GMSH, visualize=True, gui_python=PYTHON),
                  qflux=dict(root=r'C:\Program Files\TenFong\QFLUX', cores=1, mpi='', check_exe=QPYTHON, residual_tolerance=1e-5, solve_timeout_mins=2))
    write(ROOT / 'plan-native.json', dict(root=str(ROOT), config=config, output='observations-native.jsonl', steps=STEPS))
    print(ROOT / 'plan-native.json')


if __name__ == '__main__':
    main()
