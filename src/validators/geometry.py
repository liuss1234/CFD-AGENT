# -*- coding: utf-8 -*-
"""由 FreeCAD 独立进程回读产物；只输出事实，不进行几何修复。"""
from pathlib import Path
import hashlib
import json
import math
import traceback
import sys

request=json.loads(Path(__file__).with_suffix('.json').read_text(encoding='utf-8'))
source=Path(request['input'])
result={'kind':'geometry','valid':False,'agent_version':request.get('agent_version'),
        'python':{'version':sys.version.split()[0],'executable':sys.executable}}
try:
    with source.open('rb') as stream:
        digest=hashlib.sha256()
        for block in iter(lambda:stream.read(65536),b''):
            digest.update(block)
    result['input_sha256']=digest.hexdigest()
    try:
        import FreeCAD
        result['freecad_version'] = '.'.join(FreeCAD.Version()[:3])
    except (ImportError, AttributeError, TypeError):
        # 老版本仅缺版本字段时仍须保留几何回读逻辑。
        pass
    if source.suffix.lower()=='.stl':
        import Mesh
        shape=Mesh.Mesh(str(source))
        if shape.CountFacets<=0:
            raise ValueError('STL 不包含面片')
        result.update(faces=shape.CountFacets,closed=shape.isSolid(),units='unspecified')
    else:
        import Part
        shape=Part.Shape()
        shape.read(str(source))
        if shape.isNull() or not shape.isValid() or not shape.Faces:
            raise ValueError('FreeCAD 回读为空或几何无效')
        result.update(faces=len(shape.Faces),solids=len(shape.Solids),closed=shape.isClosed(),units='mm')
    box=shape.BoundBox
    bounds=[box.XMin,box.YMin,box.ZMin,box.XMax,box.YMax,box.ZMax]
    if not all(math.isfinite(value) for value in bounds):
        raise ValueError('几何尺寸包含非有限值')
    result.update(valid=True,bbox=bounds)
except Exception as error:
    result['error']=str(error)
    traceback.print_exc()
Path(request['report']).write_text(json.dumps(result,ensure_ascii=False),encoding='utf-8')
print('GEOMETRY_VALIDATION',result['valid'])
