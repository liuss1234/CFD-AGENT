# -*- coding: utf-8 -*-
"""补测真实场损坏、重复运行归档、二维和中文路径；不修改原审计案例。"""
from pathlib import Path
import json
import shutil
import sys

ROOT=Path(sys.argv[1])
AUDIT=Path(r'C:\Users\liuss\QFluxCases\AgentAudit20261121')
plan=json.loads((ROOT/'plan-repair.json').read_text(encoding='utf-8'))
steps=[]


def case(name):
    path=ROOT/'cases'/name
    path.mkdir(exist_ok=False)
    for sub in ['01_geometry','02_mesh','03_project','04_results']:
        (path/sub).mkdir()
    return path


def add(ident,name,tool,args,**kwargs):
    steps.append(dict(id=ident,case=name,name=tool,args=args,**kwargs))


def main():
    first=json.loads((ROOT/'cases/fine/03_project/active_run.json').read_text(encoding='utf-8'))
    (ROOT/'first-run.json').write_text(json.dumps(first,indent=2),encoding='utf-8')
    for stage in ['preprocess','partition','solve','recombine']:
        add('R_repeat_'+stage,'fine','qflux_run',{'stage':stage,'qfx':'03_project/model.qfx'},config={'qflux':{'cores':2}})
    chinese=case('中文目录')
    for source,target in [('01_geometry/build.py','01_geometry/build.py'),('02_mesh/duct_fixed.geo','02_mesh/duct.geo')]:
        shutil.copy2(AUDIT/'cases/fine'/source,chinese/target)
    add('R_unicode_geometry','中文目录','run_geometry',{'script':'01_geometry/build.py'})
    add('R_unicode_mesh','中文目录','run_mesh',{'input':'02_mesh/duct.geo'})
    planar=case('two_dimensional')
    (planar/'02_mesh/plane.geo').write_text('''SetFactory("OpenCASCADE");
Rectangle(1)={0,0,0,0.12,0.01};
Physical Surface("fluid_main")={1};
Mesh.MeshSizeMin=0.003;
Mesh.MeshSizeMax=0.003;
Mesh.MshFileVersion=2.2;
''',encoding='utf-8')
    add('R_mesh_2d','two_dimensional','run_mesh',{'input':'02_mesh/plane.geo','dimension':2})
    run=Path(first['directory'])
    field=max((run/'core/data').glob('agent_repair_fine-*.dat'),key=lambda p:p.name)
    for name,kind in [('field_valid','valid'),('field_text','text'),('field_truncated','truncated')]:
        target=case(name)
        shutil.copy2(run/'input.qfx',target/'input.qfx')
        data=target/'data-00065.dat'
        raw=field.read_bytes()
        data.write_bytes(raw if kind=='valid' else b'NOT A QFLUX DAT' if kind=='text' else raw[:len(raw)//2])
        steps.append(dict(id='R_'+name,case=name,kind='artifact',artifact_kind='field',input=str(data)))
    target=case('field_no_sdk')
    shutil.copy2(run/'input.qfx',target/'input.qfx')
    shutil.copy2(field,target/'data-00065.dat')
    steps.append(dict(id='R_no_sdk',case='field_no_sdk',kind='artifact',artifact_kind='field',input=str(target/'data-00065.dat'),config={'qflux':{'check_exe':''}}))
    plan.update(output='observations-followup.jsonl',steps=steps)
    (ROOT/'plan-followup.json').write_text(json.dumps(plan,ensure_ascii=False,indent=2),encoding='utf-8')
    ai=json.loads((AUDIT/'plan-ai.json').read_text(encoding='utf-8'))
    ai.update(root=str(ROOT),config=plan['config'],output='observations-ai-after.jsonl')
    (ROOT/'plan-ai-after.json').write_text(json.dumps(ai,ensure_ascii=False,indent=2),encoding='utf-8')


if __name__=='__main__':
    main()
