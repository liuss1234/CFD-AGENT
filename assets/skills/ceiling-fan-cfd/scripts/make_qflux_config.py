# -*- coding: utf-8 -*-
"""由本案例参数与已验收多面体报告构建QFlux配置，不读取旧型号参数。"""
import argparse
import copy
import json
import sys
from pathlib import Path
from fan_case import CONFIG_REL,SKILL,read_json,write_json,validate_config,digest
from fan_case import boundary_frame,boundary_kind,boundary_pairs,boundary_table,canonical_boundary
from fan_case import enabled_exceptions,exception_names

def zone_key(name):
    """质量报告里的区名带后缀，这里只取静止/旋转语义。"""
    return 'fluid_rotating' if 'rotating' in name else 'fluid_stationary' if 'stationary' in name else None


def named(row):
    """质量报告可能仍是旧名：映射到命名表名称并提示迁移，未知名直接报错。"""
    return sorted({canonical_boundary(name) for name in row['boundaries']})


def make(case, quality, mesh, target, result_dir, output):
    """路径显式指定；源网格哈希匹配验收记录后才生成设置。"""
    cfg=read_json(Path(case)/CONFIG_REL);derived=validate_config(cfg);q=read_json(quality)
    if not q.get('passed') or digest(mesh)!=q.get('mesh_sha256'):raise ValueError('网格验收记录或哈希不符')
    if len(q['zones']) not in (1,2) or sum(r['cells'] for r in q['zones'].values())!=q['cells_total']:raise ValueError('网格区数或单元统计不一致（只支持单区静态或双区）')
    semantic={};zones={}
    for name,row in q['zones'].items():
        kind=zone_key(name)
        if kind is None or kind in semantic:raise ValueError('网格区语义不唯一')
        semantic[kind]=row['cells'];zones[kind]=named(row)
    if len(semantic)==2 and set(semantic)!={'fluid_stationary','fluid_rotating'}:raise ValueError('双区网格必须同时包含 fluid_stationary 与 fluid_rotating')
    boundaries=sorted({n for names in zones.values() for n in names})
    # 未验证例外默认关闭：网格里出现例外名时必须由配置显式启用，否则拒绝生成设置。
    enabled=enabled_exceptions(cfg)
    missing=sorted((exception_names() & set(boundaries))-enabled)
    if missing:
        raise ValueError('网格包含未启用例外（V-1 待真机回读）：%s；请在 case.json 的 exceptions.internal_interface 显式启用' % missing)
    for a,b,_ in boundary_pairs():
        if (a in boundaries)!=(b in boundaries):raise ValueError('交界面必须成对出现：%s / %s'%(a,b))
    pairs=[(a,b) for a,b,_ in boundary_pairs() if {a,b}<=set(boundaries)]
    out=copy.deepcopy(read_json(SKILL/'assets/qflux.setup.example.json'))
    out.update(model=cfg['case_id'],rpm=cfg['operating']['rpm'],qflux_run=str(Path(result_dir).resolve()))
    out['naming_version']=boundary_table()['naming_version']
    out['mesh']=dict(source_cgns=str(Path(mesh).resolve()),sha256=digest(mesh),cells=q['cells_total'],
        zone_cells=semantic,zone_names_cells={n:r['cells'] for n,r in q['zones'].items()})
    out['files']['QFlux']=str(Path(target).resolve())
    out['names']=dict(QFlux=Path(target).stem,rotor='rotor_%grpm'%cfg['operating']['rpm'])
    out['physics'].update(omega_rad_s=derived['omega_vector_rad_s'][2],axis_origin_m=cfg['operating']['axis_origin_m'],
        temperature_K=cfg['fluid']['temperature_K'],density_kg_m3=cfg['fluid']['density_kg_m3'],viscosity_Pa_s=cfg['fluid']['viscosity_Pa_s'])
    out['boundaries']=boundaries
    out['boundary_zones']=zones
    # 参考系按网格区声明：同一 Wall 可同时出现在静止区与旋转区，不再用壁面名区分。
    out['reference_frames']=[dict(zone=zone,boundaries=[n for n in names if boundary_kind(n)=='wall'],
        frame=1 if 'rotating' in zone else 0)
        for zone,names in ((zone,zones.get(zone,[])) for zone in ('fluid_stationary','fluid_rotating')) if any(boundary_kind(n)=='wall' for n in names)]
    name_frames={}
    for frame in out['reference_frames']:
        for name in frame['boundaries']:name_frames.setdefault(name,set()).add(frame['frame'])
    conflicts=sorted(n for n,v in name_frames.items() if len(v)>1)
    if conflicts:
        raise ValueError('同名壁面跨区参考系（%s）无法按 QFLUX 名称接口表达，V-1 待真机回读；已拒绝生成。默认示例只提供单区静态，请等待按区参考系接口或唯一例外扩展' % ', '.join(conflicts))
    specs={s['name']:s for s in boundary_table()['names']}
    out['interfaces']=[dict(stationary=a,rotating=b,kind=specs[a].get('side'),
        exception='exception' in specs[a],requires_v1_readback='exception' in specs[a]) for a,b in pairs]
    out['exceptions']={'internal_interface':bool(enabled)}
    out['solver'].update(cores=cfg['solver']['cores'],max_iterations=cfg['solver']['iterations'],save_interval=cfg['solver']['save_interval'],run_full_iterations=cfg['solver'].get('run_full_iterations',False))
    out['measurement'].update(name='measurement_signed_volume_flux',
        height_above_floor_m=cfg['measurement']['height_above_floor_m'],diameter_offset_m=cfg['measurement']['diameter_offset_m'],
        center_m=[0.,0.,cfg['measurement']['height_above_floor_m']],normal=cfg['measurement']['normal'],
        radius_m=derived['measurement_diameter_m']/2,diameter_m=derived['measurement_diameter_m'])
    path=Path(output)
    if path.exists():raise FileExistsError(path)
    write_json(path,out);return out


if __name__=='__main__':
    p=argparse.ArgumentParser(description=__doc__)
    for key in ['case','quality','mesh','target','result-dir','output']:p.add_argument('--'+key,required=True)
    a=p.parse_args()
    try:
        make(a.case,a.quality,a.mesh,a.target,a.result_dir,a.output);print('QFLUX_CONFIG_CREATED')
    except Exception as exc:print(str(exc),file=sys.stderr);sys.exit(1)
