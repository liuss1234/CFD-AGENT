# -*- coding: utf-8 -*-
"""通过外部 Gmsh Python API 读取网格、名称、尺寸与质量；不生成或自动修复网格。"""
from pathlib import Path
import hashlib
import json
import math
import os
import traceback
import sys



def circular_cap(tag, node_ids, coords):
    """Planar QUAD4 disk with a single regular circular rim, in raw mesh units."""
    from collections import Counter, defaultdict
    faces, edges, nodes = [], Counter(), set()
    for entity in gmsh.model.getEntitiesForPhysicalGroup(2, tag):
        types, _, blocks = gmsh.model.mesh.getElements(2, int(entity))
        if list(types) != [3] or len(blocks[0]) + 4*len(faces) > 400000:
            return None
        for quad in zip(*[iter(map(int, blocks[0]))]*4):
            nodes.update(quad)
            faces.append(quad)
            for a, b in zip(quad, quad[1:]+quad[:1]):
                edges[tuple(sorted((a, b)))] += 1
    ring = defaultdict(list)
    for (a, b), count in edges.items():
        if count == 1:
            ring[a].append(b); ring[b].append(a)
        elif count != 2:
            return None
    if len(ring) < 8 or any(len(v) != 2 for v in ring.values()):
        return None
    walk = [next(iter(ring))]
    while len(walk) <= len(ring):
        a, b = ring[walk[-1]]
        nxt = b if len(walk) > 1 and walk[-2] == a else a
        if nxt == walk[0]:
            break
        walk.append(nxt)
    if len(walk) != len(ring):  # holes / multiple caps
        return None
    xyz = {int(n): coords[3*i:3*i+3] for i, n in enumerate(node_ids) if int(n) in nodes}
    span = [max(p[k] for p in xyz.values()) - min(p[k] for p in xyz.values()) for k in range(3)]
    axis = span.index(min(span))
    if span[axis] > max(span)*1e-9 or max(span) <= 0:
        return None
    u, v = (axis+1)%3, (axis+2)%3
    cx, cy = [math.fsum(xyz[n][k] for n in ring)/len(ring) for k in (u, v)]
    xy = {n: (float(pt[u]-cx), float(pt[v]-cy)) for n, pt in xyz.items()}
    radii = [math.hypot(*xy[n]) for n in ring]
    if max(radii) <= 0 or min(radii) < max(radii)*(1-1e-6):
        return None
    def area(loop):
        return abs(math.fsum(xy[a][0]*xy[b][1]-xy[b][0]*xy[a][1]
                             for a,b in zip(loop, loop[1:]+loop[:1]))) / 2
    measured = math.fsum(map(area, faces))
    if measured <= 0 or not math.isclose(measured, area(walk), rel_tol=1e-8):
        return None
    center = [0.0]*3
    center[axis], center[u], center[v] = float(xyz[walk[0]][axis]), cx, cy
    return dict(axis=axis, edges=len(ring), area=measured, radius=math.fsum(radii)/len(ring), center=center)

request=json.loads(Path(__file__).with_suffix('.json').read_text(encoding='utf-8'))
source=Path(request['input'])
result={'kind':'mesh','valid':False,'agent_version':request.get('agent_version'),
        'python':{'version':sys.version.split()[0],'executable':sys.executable}}
gmsh=None
try:
    with source.open('rb') as stream:
        digest=hashlib.sha256()
        for block in iter(lambda:stream.read(65536),b''):
            digest.update(block)
    result['input_sha256']=digest.hexdigest()
    import gmsh
    gmsh.initialize()
    gmsh.option.setNumber('General.Terminal',0)
    # 相对文件名避开某些 Windows Gmsh 构建对 Unicode 绝对路径的限制。
    os.chdir(str(source.parent))
    gmsh.open(source.name)
    dimension=max((dim for dim in range(4) if sum(len(tags) for tags in gmsh.model.mesh.getElements(dim)[1])>0),default=-1)
    types,tags,_=gmsh.model.mesh.getElements(int(request['dimension']))
    cells=sum(len(values) for values in tags)
    # 只统计目标维度。边界 QUAD4 不应被混入体网格，也不从文件名或期望值推断单元类型。
    elements = {}
    for code, group in zip(types, tags):
        if len(group):
            name = gmsh.model.mesh.getElementProperties(int(code))[0]
            elements[name] = elements.get(name, 0) + len(group)
    if sum(elements.values()) != cells:
        raise ValueError('Gmsh 类型统计与目标维度单元数不一致')
    result['element_types'] = elements
    node_ids,coords,_=gmsh.model.mesh.getNodes()
    if dimension!=int(request['dimension']) or cells==0 or len(node_ids)==0:
        raise ValueError('网格没有期望维度的体/面单元，不能标记完成')
    coords=list(coords)
    if not all(math.isfinite(value) for value in coords):
        raise ValueError('网格坐标包含 NaN/Inf')
    bbox=[[min(coords[axis::3]) for axis in range(3)],[max(coords[axis::3]) for axis in range(3)]]
    groups={(dim,gmsh.model.getPhysicalName(dim,tag)) for dim,tag in gmsh.model.getPhysicalGroups()}
    manifest_path=Path(request['case_dir'])/'regions.json'
    if manifest_path.exists():
        manifest=json.loads(manifest_path.read_text(encoding='utf-8-sig'))
        domain_dimension=int(request['dimension'])
        expected={(domain_dimension,zone['physical_volume']) for zone in manifest['zones']}|{(domain_dimension-1,patch['physical_surface']) for zone in manifest['zones'] for patch in zone['boundaries']}
        if not expected.issubset(groups):
            raise ValueError('区域/边界缺失：'+repr(expected-groups))
        case_path=Path(request['case_dir'])/'case.json'
        config=json.loads(case_path.read_text(encoding='utf-8-sig')) if case_path.exists() else {}
        units=config.get('mesh',{}).get('input_units','m')
        if units not in ['m','mm']:
            raise ValueError('必须明确网格输入单位 m 或 mm')
        scale=0.001 if units=='mm' else 1.0
        target=[[min(z['bbox_m'][0][a] for z in manifest['zones']) for a in range(3)],
                [max(z['bbox_m'][1][a] for z in manifest['zones']) for a in range(3)]]
        tolerance=config.get('validation',{}).get('bbox_tolerance_m',1e-8)
        if max(abs(bbox[i][a]*scale-target[i][a]) for i in range(2) for a in range(3))>tolerance:
            raise ValueError('网格尺寸/单位与 regions.json 不一致')
        result['units']=units
    qualities=gmsh.model.mesh.getElementQualities([int(tag) for values in tags for tag in values],'minSICN')
    if len(qualities)!=cells or any(not math.isfinite(value) or value<=0 for value in qualities):
        raise ValueError('存在非正质量/退化/倒置单元或质量无法读取；需要检查网格')
    # 一阶全六面体：直接交付正体积与雅可比证据，不让模型额外编写 Gmsh 脚本。
    # 无单位的 MSH 只能报告坐标单位的三次方，不冒称 m³。
    if dimension == 3 and elements == {'Hexahedron 8': cells}:
        ends = {}
        for name in ('inlet', 'outlet'):
            caps = [t for d,t in gmsh.model.getPhysicalGroups(2) if gmsh.model.getPhysicalName(d,t) == name]
            if len(caps) == 1:
                cap = circular_cap(caps[0], node_ids, coords)
                if cap is not None:
                    ends[name] = cap
        if ends:
            result['circular_sections'] = ends
        ids = next(group for group in tags if len(group))
        for metric, field in (('volume', 'min_volume'), ('minDetJac', 'min_det_jac')):
            values = gmsh.model.mesh.getElementQualities(ids, metric)
            if len(values) != cells or any(not math.isfinite(v) or v <= 0 for v in values):
                raise ValueError('HEX8 存在非正或无效的 ' + metric)
            result[field] = float(min(values))
    result.update(valid=True,dimension=dimension,cells=cells,nodes=len(node_ids),bbox=bbox,min_sicn=float(min(qualities)),
        physical_groups=[{'dimension':dim,'name':name} for dim,name in sorted(groups)],gmsh_version=gmsh.__version__)
except Exception as error:
    result['error']=str(error)
    traceback.print_exc()
finally:
    if gmsh is not None and gmsh.isInitialized():
        gmsh.finalize()
Path(request['report']).write_text(json.dumps(result,ensure_ascii=False),encoding='utf-8')
print('MESH_VALIDATION',result['valid'])
