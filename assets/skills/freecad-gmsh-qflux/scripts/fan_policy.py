"""Read a local QFlux HDF5 project, plan missing monitors or repair a fresh copy.

Default is read-only. No mesh changes, solver start, GUI binding, or remote calls.
Requires Python 3.10+ with h5py. The optional copy step uses vendor pyQFlux.exe.
"""
import argparse
import hashlib
import json
import math
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys


def require(ok, msg):
    if not ok:
        raise ValueError(msg)


def one(items, label):
    items = list(items)
    require(len(items) == 1, f'{label}应唯一，实际 {len(items)} 项；请人工确认')
    return items[0]


def sha(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def settings(path):
    import h5py
    require(path.is_file() and not path.is_symlink() and path.suffix.lower() == '.qfx', '需要本地 QFX 普通文件')
    with h5py.File(path, 'r') as f:
        for name in ('cases', 'case-01.json'):
            require(isinstance(f.get(name, getlink=True), h5py.HardLink), '不支持外链或旧工程；先独立另存新版 QFX')
            f = f[name]
            if name == 'cases':
                require([k for k in f if k.startswith('case-')] == ['case-01.json'], '仅支持单工程')
        data = f.attrs['context']
        require(isinstance(data, (str, bytes)) and len(data) < 16*1024*1024, '无效工程描述')
        return json.loads(data)


def describe(s, digest):
    """Match type/region/patch IDs and enabled variables, never display names alone."""
    r = one(s['region'], '流体区域')
    require(not s['UDF'].get('udfDll') and not s['UDF'].get('udfRecord', {}).get('srcFile'), '不自动处理带 UDF 的工程')
    require(r['solver']['time'] == 1 and r['solver']['turbModel']['RANS']['type'] == 2
            and r['solver']['turbModel']['type'] == 2 and not r['solver']['energy'], '仅支持定常等温 k-ε 风机')
    m = one((v for v in s['material'] if v['id'] == r['material']), '介质')
    inlet, outlet = [one((b for b in r['bc'] if b['type'] == t), label) for t,label in ((5,'压力入口'),(3,'指定出口'))]
    require(all(b['type'] in (1, 3, 5, 10) for b in r['bc']), '另有未识别的边界，不能自动绑定')
    momentum = outlet['publicData']['momentum']
    require(momentum['flowType'] == 1 and momentum['volumeRate']['type'] == 0 and m['density']['type'] == 0, '仅支持恒密度、固定体积流量出口')
    q, rho = momentum['volumeRate']['const'][0], m['density']['const'][0]
    body = one(one(r['motion'], '旋转运动')['rigidBodySystem']['rigidBody'], '刚体')
    rot = body['custom']['rotate']['axisAngleVelocity']
    axis = one((i for i,x in enumerate(rot['axis']) if abs(x) > 1e-9), '非零转轴分量')
    require(len(rot['axis']) == 3 and rot['velocity']['type']==0 and abs(rot['velocity']['const'][0])>0, '需要非零恒定转速')
    component = 'xyz'[axis]
    monitors = [v for v in s['monitor'] if v['on'] and v['regions']==[r['id']]]
    residual = one((v for v in monitors if v['type']==1), '残差监测')
    limits = [residual['criterion'][k] for k in ('continuity', 'momentum', 'turbulence')]
    require(residual['name']=='Residual' and all(x['on'] and x['delta']==limits[0]['delta'] for x in limits), '需统一启用连续性、动量、湍流残差判据')
    limit = limits[0]['delta']
    require(all(math.isfinite(v) and v>0 for v in (rho,q,limit)), '工况与残差必须为有限正值')
    def active(mon, var):
        return any(v['innerName']==var and v['state']==1 for v in mon['vars'])
    moment = one((v for v in monitors if v['type']==3 and active(v,'total.'+component)), '轴向力矩监测')
    walls = {b['id']:b['name'] for b in r['bc'] if b['type']==1}
    require(moment['ids'] and set(moment['ids']) <= walls.keys(), '扭矩必须绑定已知壁面')
    n = s['couplingSolver']['steady']['iters']
    require(n>=20, '少于 20 步，无法形成两个观察窗口')
    policy = dict(kind='steady_fan_v1',source_sha256=digest,region=r['name'],moment=moment['name'],axis=component,
                  density_kg_m3=rho,fixed_outlet_m3_s=q,max_iterations=n,residual_limit=limit,window=10,
                  pressure_span_pct=2.,torque_span_pct=2.,flow_span_pct=1.,mass_error_pct=0.1)
    missing = []
    used = {v['name'].lower() for v in s['monitor']}
    require(len(used)==len(s['monitor']), '监测名冲突')
    for role, bc, key, method, proposed in [('inlet_total',inlet,'total_p',0,'Inlet_Total'),
            ('outlet_total',outlet,'total_p',0,'Outlet_Total'), ('inlet_mass',inlet,'rho',6,'mass_inlet'),
            ('outlet_mass',outlet,'rho',6,'mass_outlet')]:
        found = [v for v in monitors if v['type']==5 and v['method']==method and active(v,key)
                 and v['surfaces']==[{'type':0,'bc':bc['id']}]]
        if found:
            policy[role] = one(found, role)['name']
        else:
            require(proposed.lower() not in used, f'{proposed} 已存在但未满足绑定要求；请检查启用状态或变量')
            missing.append(dict(name=proposed, patch=bc['id'], variable=key, method=method, region=r['id']))
    names = [policy[k] for k in ('region','moment','inlet_total','outlet_total','inlet_mass','outlet_mass') if k in policy]
    require(r['name'].startswith('region-') and all(re.fullmatch(r'[A-Za-z0-9_-]{1,72}',v) for v in names), '区域或监测名不符合安全的本地文件命名约定')
    return dict(status='missing_monitors' if missing else 'ready_for_review', missing=missing,
                source_sha256=digest, torque_faces=[walls[k] for k in moment['ids']], center=moment['center']['value'],
                axis=rot['axis'], omega_rad_s=rot['velocity']['const'][0], residual_limit=limit,
                policy=None if missing else policy, auto_submit=False,
                action='仅在副本中补监测，不替换静压，不改停止条件。' if missing else '核对扭矩受力面、转轴、单位及工程阈值；不代表已收敛。')


# No user-provided code is interpolated. Run through an explicitly selected vendor
# executable in a blank process and never connect to an existing QFlux session.
NATIVE = '''
import json, os, traceback
from pathlib import Path
from qfxPyApi import qxcmd as c
from qfxPyApi.qxmod import runtime, monitor
base=Path(__BASE__)
try:
    cfg=json.loads((base/'request.json').read_text(encoding='utf8'))
    src=base/'input'/cfg['file']; dst=base/'verified'/cfg['file']
    if runtime.getActiveModel().currentCase or dst.exists(): raise RuntimeError('not a fresh process or directory')
    op=c.ICmdOpenCaseParameter();op.caseFile=str(src);op.onlyLoadCase=False;c.ICmdOpenCase(op)
    model=runtime.getActiveModel()
    if Path(model.currentCase).resolve()!=src.resolve() or model.currentResult:raise RuntimeError('unexpected active case')
    for add in cfg['missing']:
        mon=monitor.txMonitorBase.Create(monitor.txMonitorType.Face)
        mon.name=add['name'];mon.regions=[add['region']];mon.on=1;mon.faceDefinition.ids=[add['patch']]
        mon.method=add['method'];mon.precision=10
        for v in mon.variable:v.state=int(v.innerName==add['variable'])
        c.ICmdAddMonitor(mon)
    it=model.solverSet.iteration;it.folder=str(dst.parent);it.name=dst.stem;c.ICmdSetIterationControl(it)
    save=c.ICmdSaveCaseParameter();save.fileType=1;save.persistence=c.ESaveCasePersistence.ProjectFile;save.caseFile=str(dst);c.ICmdSaveCase(save)
    os._exit(0)
except BaseException:
    (base/'error.txt').write_text(traceback.format_exc(),encoding='utf8');os._exit(1)
'''


def same_setting(a, b):
    # QFlux 另存会重序列化双精度数；整数、布尔值、字段及顺序仍须严格相同。
    if type(a) is not type(b):
        return False
    if isinstance(a, dict):
        return a.keys()==b.keys() and all(same_setting(a[k], b[k]) for k in a)
    if isinstance(a, list):
        return len(a)==len(b) and all(same_setting(i,j) for i,j in zip(a,b))
    if isinstance(a, float):
        return math.isfinite(a) and math.isclose(a,b,rel_tol=1e-14,abs_tol=0.0)
    return a==b


def monitor_signature(mon):
    # Vendor save changes runtime paths, display translations and the catalog of
    # inactive fields. Keep every active field, scale, unit, patch and method.
    result = {k:v for k,v in mon.items() if k not in ('runtimeFile','vars')}
    require(all(v['state'] in (-1,0,1) for v in mon['vars']), '监测变量状态未知')
    result['vars'] = [{k:v for k,v in col.items() if k!='name'}
                      for col in mon['vars'] if col['state']==1]
    return result


def check_copy(original, after, missing):
    for key in ('region','material','couplingSolver','interfaceGroup','UDF','controllers','expert'):
        first, second = original[key], after[key]
        if key=='couplingSolver':
            def without_path(v):
                return dict(v,save={k:x for k,x in v['save'].items() if k!='path'})
            first,second = without_path(first),without_path(second)
        require(same_setting(first,second), f'{key} 回读差异；不生成判据，请核对副本')
    count=len(original['monitor'])
    require(len(after['monitor'])==count+len(missing), '监测数量不匹配')
    for a,b in zip(original['monitor'],after['monitor']):
        require(same_setting(monitor_signature(a),monitor_signature(b)), '原有监测变量、面或设置有变化')
    for want, got in zip(missing, after['monitor'][count:]):
        require(got['name']==want['name'] and got['method']==want['method']
                and got['surfaces']==[{'type':0,'bc':want['patch']}]
                and [v['innerName'] for v in got['vars'] if v['state']==1]==[want['variable']], '新增监测回读不匹配')


def prepare(src, dest, vendor, original, plan):
    require(not dest.exists() and dest.parent.is_dir(), '必须指定未使用的新目录')
    if plan['missing']:
        require(vendor and vendor.is_absolute() and vendor.name.lower()=='pyqflux.exe' and vendor.is_file(), '缺监测时需明确指定本机 pyQFlux.exe')
    dest.mkdir(); (dest/'verified').mkdir()
    output = dest/'verified'/src.name
    if plan['missing']:
        (dest/'input').mkdir(); tmp = dest/'input'/src.name
        shutil.copyfile(src, tmp)
        require(sha(tmp)==plan['source_sha256'], '复制的工程已变化')
        (dest/'request.json').write_text(json.dumps(dict(file=src.name,missing=plan['missing'])), encoding='utf8')
        script = dest/'add_monitors.py'
        script.write_text(NATIVE.replace('__BASE__',repr(str(dest))), encoding='utf8')
        env = {k:v for k,v in os.environ.items() if k not in ('PYTHONPATH','PYTHONHOME','PYTHONUSERBASE','PYTHONUTF8')}
        with (dest/'native.log').open('xb') as log:
            subprocess.run([vendor,'file',script], cwd=vendor.parent,env=env,stdin=subprocess.DEVNULL,
                           stdout=log,stderr=subprocess.STDOUT,check=True,timeout=540,creationflags=getattr(subprocess,'CREATE_NO_WINDOW',0))
    else:
        shutil.copyfile(src,output)
        require(sha(output)==plan['source_sha256'],'复制工程指纹变化')
    after=settings(output)
    require(sha(src)==plan['source_sha256'],'原工程发生变化，停止签发')
    check_copy(original, after, plan['missing'])
    built=describe(after,sha(output))
    require(not built['missing'], '副本仍缺监测')
    with output.with_suffix('.fan.json').open('x',encoding='utf8') as f:
        json.dump(built['policy'],f,indent=2,ensure_ascii=False)
    return built


def main():
    cli=argparse.ArgumentParser(description=__doc__)
    cli.add_argument('qfx',type=Path)
    cli.add_argument('--prepare',type=Path,help='new directory for a copy only')
    cli.add_argument('--pyqflux',type=Path,help='absolute pyQFlux.exe path for missing monitors')
    args=cli.parse_args()
    conf=settings(args.qfx);plan=describe(conf,sha(args.qfx))
    if args.prepare:
        plan['prepared']=prepare(args.qfx,args.prepare.absolute(),args.pyqflux,conf,plan)
    print(json.dumps(plan,indent=2,ensure_ascii=False))


if __name__=='__main__':
    try:
        main()
    except (OSError,ValueError,KeyError,IndexError,TypeError,subprocess.SubprocessError) as err:
        print(json.dumps(dict(status='review_required',reason=str(err),auto_submit=False),ensure_ascii=False))
        sys.exit(2)
