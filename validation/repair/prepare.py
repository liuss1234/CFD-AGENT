# -*- coding: utf-8 -*-
"""为修复版准备全新真实案例及原问题反例；原审计目录只读。"""
from pathlib import Path
import json
import shutil
import sys

ROOT=Path(sys.argv[1])
AUDIT=Path(r"C:\Users\liuss\QFluxCases\AgentAudit20261121")
FREECAD=r"D:\Program Files\FreeCAD 1.1\bin\FreeCADCmd.exe"
GMSH=r"D:\Program Files\FreeCAD 1.1\bin\gmsh.exe"
QPYTHON=r"D:\CFD_Tools\qflux_py38\python.exe"
QHOME=r"C:\Program Files\TenFong\QFLUX"
STEPS=[]


def write(path,value):
    path.parent.mkdir(parents=True,exist_ok=True)
    path.write_text(value if isinstance(value,str) else json.dumps(value,ensure_ascii=False,indent=2),encoding='utf-8')


def new_case(name):
    path=ROOT/'cases'/name
    path.mkdir(parents=True,exist_ok=False)
    for sub in ['01_geometry','02_mesh','03_project','04_results','checks']:
        (path/sub).mkdir()
    return path


def add(ident,case,name,args,**kwargs):
    STEPS.append(dict(id=ident,case=case,name=name,args=args,**kwargs))


def main():
    ROOT.mkdir(parents=True,exist_ok=True)
    (ROOT/'evidence').mkdir(exist_ok=True)
    (ROOT/'tools').mkdir(exist_ok=True)
    for name in ['mesh_export_vtk.py','cfd_common.py','qflux_case_audit.py']:
        shutil.copy2(AUDIT/'tools'/name,ROOT/'tools'/name)
    config=dict(workspace=str(ROOT/'cases'),geometry=dict(exe=FREECAD),mesh=dict(exe=GMSH),
        qflux=dict(root=QHOME,cores=2,mpi=r'C:\Program Files\Microsoft MPI\Bin\mpiexec.exe',check_exe=QPYTHON,
                   residual_tolerance=1e-5,solve_timeout_mins=2),command_timeout_mins=2)
    for name,source_name,cores in [('fine','fine',2),('serial','baseline',1)]:
        case=new_case(name)
        source=AUDIT/'cases'/source_name
        shutil.copy2(source/'01_geometry/build.py',case/'01_geometry/build.py')
        shutil.copy2(source/'02_mesh/duct_fixed.geo',case/'02_mesh/duct.geo')
        for file in ['case.json','environment.json','regions.json']:
            shutil.copy2(source/file,case/file)
        cfg=json.loads((case/'case.json').read_text(encoding='utf-8'))
        cfg['name']='agent_repair_'+name
        cfg['files']['mesh_msh']='02_mesh/mesh.msh'
        cfg['solver']['cores']=cores
        write(case/'case.json',cfg)
        add('R_G_'+name,name,'run_geometry',{'script':'01_geometry/build.py'})
        add('R_M_'+name,name,'run_mesh',{'input':'02_mesh/duct.geo'})
        add('R_CGNS_'+name,name,'run_command',{'program':sys.executable,'args':[str(ROOT/'tools/mesh_export_vtk.py'),'--case',str(case)]})
        for action in ['setup-basic','inspect']:
            add('R_C_'+action+'_'+name,name,'run_command',{'program':QPYTHON,'args':[str(ROOT/'tools/qflux_case_audit.py'),action,'--case',str(case)]})
        for stage in ['preprocess','partition','solve','recombine']:
            add('R_S_'+stage+'_'+name,name,'qflux_run',{'stage':stage,'qfx':'03_project/model.qfx'},config={'qflux':{'cores':cores}})
    for name in ['negative','empty_mesh','fake_geometry','spawn']:
        new_case(name)
    write(ROOT/'cases/fine/01_geometry/no_export.py',"print('NO_NEW_GEOMETRY')\n")
    add('R_G_stale','fine','run_geometry',{'script':'01_geometry/no_export.py'})
    write(ROOT/'cases/fake_geometry/01_geometry/fake.py',"from pathlib import Path\nPath('01_geometry/fake.step').write_text('NOT A STEP')\n")
    add('R_G_corrupt','fake_geometry','run_geometry',{'script':'01_geometry/fake.py'},config={'geometry':{'exe':sys.executable,'check_exe':FREECAD}})
    write(ROOT/'cases/empty_mesh/02_mesh/point.geo','Point(1)={0,0,0,1};\n')
    add('R_M_empty','empty_mesh','run_mesh',{'input':'02_mesh/point.geo'})
    add('R_E_exit','negative','run_command',{'program':sys.executable,'args':['-c','import sys;sys.exit(17)']})
    write(ROOT/'cases/spawn/01_geometry/noop.py','# exists\n')
    add('R_E_spawn','spawn','run_geometry',{'script':'01_geometry/noop.py'},config={'geometry':{'exe':str(ROOT/'absent-FreeCAD.exe')}})
    add('R_P_cores','negative','configure',{'cores':-2})
    add('R_P_args','negative','run_command',{'program':sys.executable,'args':[123]})
    add('R_P_unknown','negative','run_mesh',{'input':'x.geo','size_m':-0.01})
    for name,text in [('residual_only','#iter continuity U.x\n10 1e-7 1e-7\n'),('negative_residual','#iter continuity U.x\n10 -1 -2\n')]:
        case=new_case(name)
        write(case/'03_project/core/data/fluid-Residual.dat',text)
        STEPS.append(dict(id='R_V_'+name,case=name,kind='verify'))
    STEPS.append(dict(id='R_timeout_closed',case='negative',kind='process',program=sys.executable,
        args=['-c','import os,time;os.close(1);os.close(2);time.sleep(3)'],timeout_ms=500))
    STEPS.append(dict(id='R_archive',case='archive_fixture',kind='archive'))
    write(ROOT/'plan-repair.json',dict(root=str(ROOT),config=config,output='observations-repair.jsonl',steps=STEPS))
    print(ROOT/'plan-repair.json')


if __name__=='__main__':
    main()
