# -*- coding: utf-8 -*-
"""用匹配 ABI 的 qFlux 官方 API 独立读取最终场，导出检查后返回 JSON；不求解。"""
from pathlib import Path
import hashlib
import json
import math
import os
import re
import sys
import traceback
import xml.etree.ElementTree as ET

request=json.loads(Path(__file__).with_suffix('.json').read_text(encoding='utf-8'))
source=Path(request['input'])
report_path=Path(request['report'])
result={'kind':'field','valid':False}
KEEP=[]


def sha256(path):
    digest=hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda:stream.read(65536),b''):
            digest.update(block)
    return digest.hexdigest()


def normalized(name):
    return ''.join(character.lower() for character in name if character.isalnum())


def read_xml(path,expected_cells):
    """流式扫描原生 ASCII 单元场，不把全部浮点数组载入列表。"""
    fields={}
    inside=False
    cells=None
    for event,node in ET.iterparse(str(path),events=('start','end')):
        if event=='start':
            if node.tag=='Piece':
                cells=int(node.attrib['NumberOfCells'])
            elif node.tag=='CellData':
                inside=True
            continue
        if node.tag=='DataArray':
            if inside:
                if node.attrib.get('format','ascii')!='ascii':
                    raise ValueError('原生导出使用非 ASCII 数组，请配置支持此编码的场校验器')
                count=0
                low=math.inf
                high=-math.inf
                for match in re.finditer(r'\S+',node.text or ''):
                    value=float(match.group())
                    if not math.isfinite(value):
                        raise ValueError('末场包含 NaN/Inf')
                    count+=1
                    low=min(low,value)
                    high=max(high,value)
                components=int(node.attrib.get('NumberOfComponents','1'))
                if count!=expected_cells*components:
                    raise ValueError('导出字段长度与网格单元数不一致')
                fields[normalized(node.attrib.get('Name',''))]={'count':count,'min':low,'max':high}
            node.clear()
        elif node.tag=='CellData':
            inside=False
    if cells!=expected_cells:
        raise ValueError('导出单元数量与工程不一致')
    return fields


try:
    result['input_sha256']=sha256(source)
    qfx=Path(request['qfx'])
    result['qfx_sha256']=sha256(qfx)
    with source.open('rb') as stream:
        header=stream.read(64)
    # 先拒绝文本伪装和明显截断；有效性仍由官方读取器及场回读共同确认。
    if len(header)<64 or b'\0' not in header[:32]:
        raise ValueError('DAT 不是有效的本机二进制结果文件，或文件已截断')
    home=request['qflux_home']
    sys.path.insert(0,home)
    if hasattr(os,'add_dll_directory'):
        KEEP.append(os.add_dll_directory(home))
    os.environ['PATH']=home+os.pathsep+os.environ.get('PATH','')
    from qfxPyApi import qxapp,qxcmd
    from qfxPyApi.qxmod.runtime import getActiveModel
    qxapp.initialize()
    op=qxcmd.ICmdOpenCaseParameter()
    op.caseFile=str(qfx)
    op.onlyLoadCase=False
    qxcmd.ICmdOpenCase(op)
    KEEP.append(op)
    data=qxcmd.ICmdOpenDataParameter()
    data.dataFile=str(source)
    qxcmd.ICmdOpenData(data)
    KEEP.append(data)
    model=getActiveModel()
    if Path(model.currentResult).resolve()!=source.resolve():
        raise ValueError('官方 API 未激活本次指定 DAT')
    settings_path=report_path.parent/'settings.json'
    qxcmd.ICmdExportCaseJson(str(settings_path))
    settings=json.loads(settings_path.read_text(encoding='utf-8-sig'))
    active={region['id']:region['solver'] for region in settings['region']}
    region_names={region['id']:region['name'] for region in settings['region']}
    limits={}
    for monitor in settings.get('monitor',[]):
        if monitor.get('type')!=1 or not monitor.get('on'):
            continue
        criteria=monitor.get('criterion',{})
        for region_id in monitor.get('regions',[monitor.get('region')]):
            name=region_names.get(region_id)
            if name is None:
                continue
            output=limits.setdefault(name,{})
            for variable in monitor.get('validVariables',[]):
                category='continuity' if variable=='continuity' else 'momentum' if variable.startswith('U.') else 'energy' if variable in ['T','h','energy'] else 'turbulence' if variable in ['k','epsilon','omega','nuTilda'] else None
                criterion=criteria.get(category,{}) if category else {}
                if criterion.get('on') and isinstance(criterion.get('delta'),(int,float)) and criterion['delta']>0:
                    output[variable]=criterion['delta']
    result['native_residual_limits']=limits
    available={model.scalarMng[i].fieldName:model.scalarMng[i] for i in range(len(model.scalarMng))}
    zones=[]
    for i in range(len(model.qxZoneMng)):
        zone=model.qxZoneMng[i]
        owners=[model.regionMng[j] for j in range(len(model.regionMng)) if zone.id in model.regionMng[j].zoneIds]
        if len(owners)!=1:
            raise ValueError('网格区所属物理域不唯一')
        owner=owners[0]
        wanted=['T'] if owner.isSolid else ['p','U.mag']
        if active[owner.id].get('energy') and 'T' not in wanted:
            wanted.append('T')
        if any(name not in available for name in wanted):
            raise ValueError('官方 API 缺少所需场变量：'+repr(wanted))
        folder=report_path.parent/('zone-'+str(i))
        folder.mkdir()
        parameter=qxcmd.ICmdExportFileParameter()
        parameter.FileType=qxcmd.fileTypeEnum.vtk_xml
        parameter.FilePath=str(folder/'fields.vtu')
        parameter.Zones=[zone.name]
        parameter.ScalarIDs=[available[name].id for name in wanted]
        parameter.ScalarDataMethod=2
        qxcmd.ICmdExportFile(parameter)
        KEEP.append(parameter)
        files=list(folder.rglob('*.vtu'))
        if len(files)!=1:
            raise ValueError('未找到唯一原生网格区场导出')
        actual=read_xml(files[0],zone.cellCount)
        aliases={'p':'Pressure','U.mag':'VelocityMagnitude','T':'Temperature'}
        for name in wanted:
            candidates={normalized(name),normalized(available[name].name),normalized(aliases[name])}
            if not candidates.intersection(actual):
                raise ValueError('原生导出遗漏所需变量：'+name)
        zones.append({'name':zone.name,'cells':zone.cellCount,'fields':actual})
    if not zones:
        raise ValueError('结果中没有可检查的网格区')
    result.update(valid=True,zones=zones,current_result=model.currentResult)
except Exception as error:
    result['error']=str(error)
    traceback.print_exc()
report_path.write_text(json.dumps(result,ensure_ascii=False),encoding='utf-8')
print('FIELD_VALIDATION',result['valid'],flush=True)
sys.stdout.flush()
sys.stderr.flush()
os._exit(0 if result['valid'] else 1)
