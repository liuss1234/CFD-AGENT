# -*- coding: utf-8 -*-
"""用匹配 ABI 的 qFlux 官方 API 独立读取最终场，导出检查后返回 JSON；不求解。"""
from pathlib import Path
import base64
import hashlib
import mmap
import struct
import zlib
import json
import math
import os
import re
import sys
import traceback
import xml.etree.ElementTree as ET

KEEP=[]


def sha256(path):
    digest=hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda:stream.read(65536),b''):
            digest.update(block)
    return digest.hexdigest()


def normalized(name):
    return ''.join(character.lower() for character in name if character.isalnum())


# QFLUX 的 vtk_xml 使用分开编码的压缩头、数据段。offset 是从 "_" 后开始的编码字节偏移。
# 使用标准库读取，避免把另一 Python ABI 的 VTK DLL 加载进 qfxPyApi 进程。
MAX_BLOCK = 64 * 1024 * 1024


def compressed_values(buffer, start, end, attrs, dtype, count):
    endian = {'LittleEndian': '<', 'BigEndian': '>'}[attrs['byte_order']]
    word = {'UInt32': 'I', 'UInt64': 'Q'}[attrs.get('header_type', 'UInt32')]
    width = struct.calcsize(endian + word)
    number = struct.Struct(endian + {'Float32': 'f', 'Float64': 'd'}[dtype])
    if attrs.get('compressor') != 'vtkZLibDataCompressor':
        raise ValueError('不支持的 VTU 压缩器')
    if start < 0 or start >= end or end > len(buffer):
        raise ValueError('VTU 数组偏移越界')

    def encoded_size(n):
        return 4 * ((n + 2) // 3)

    def decode(pos, size):
        if pos + size > end:
            raise ValueError('VTU 数组被截断')
        return base64.b64decode(buffer[pos:pos + size], validate=True)

    blocks, size, tail = struct.unpack(endian + 3 * word, decode(start, 4 * width))
    # 最后一块满块时 VTK 可写 0。先验证维度再分配内存。
    tail = tail or size
    expected = number.size * count
    if not (0 < size <= MAX_BLOCK and 0 < tail <= size and
            1 <= blocks <= 1_000_000 and (blocks - 1) * size + tail == expected):
        raise ValueError('VTU 压缩头和网格单元数不一致')
    header_len = encoded_size((blocks + 3) * width)
    header = decode(start, header_len)
    lengths = struct.unpack(endian + str(blocks) + word, header[3 * width:])
    pos = start + header_len
    if pos + encoded_size(sum(lengths)) != end:
        raise ValueError('VTU 压缩段长度与偏移不符')

    # 多个 zlib 块共享同一个 base64 流，跨块保留未消费的 0–2 字节。
    carry = partial = b''
    for i, length in enumerate(lengths):
        limit = tail if i == blocks - 1 else size
        if not 0 < length <= MAX_BLOCK * 2:
            raise ValueError('VTU 压缩块长度异常')
        take = encoded_size(max(0, length - len(carry)))
        packed = carry + decode(pos, take)
        pos += take
        carry = packed[length:]
        decoder = zlib.decompressobj()
        raw = decoder.decompress(packed[:length], limit + 1)
        if len(raw) != limit or not decoder.eof or decoder.unused_data or decoder.unconsumed_tail:
            raise ValueError('VTU 压缩块损坏或解压长度不符')
        raw = partial + raw
        cut = len(raw) - len(raw) % number.size
        partial = raw[cut:]
        for (value,) in number.iter_unpack(memoryview(raw)[:cut]):
            yield value
    if partial or carry or pos != end:
        raise ValueError('VTU 数组存在残余字节')


def parse_vtk_xml(raw):
    """优先使用标准 XML；部分 pyQFlux 不带 pyexpat，只接受导出器的简单、无实体标签。"""
    try:
        return ET.fromstring(raw)
    except ImportError:
        pass
    text = raw.decode('utf-8-sig').strip()
    text = re.sub(r'^<\?xml[^>]*\?>\s*', '', text)
    token = re.compile(r'<(/?)(\w+)((?:\s+[\w:.-]+\s*=\s*"[^"<>&]*")*)\s*(/?)>')
    attr = re.compile(r'([\w:.-]+)\s*=\s*"([^"]*)"')
    builder, stack, pos = ET.TreeBuilder(), [], 0
    while pos < len(text):
        if text[pos] != '<':
            end = text.find('<', pos)
            if end < 0 or not stack or (stack[-1] != 'DataArray' and text[pos:end].strip()):
                raise ValueError('VTU 标签外存在异常数据')
            builder.data(text[pos:end])
            pos = end
            continue
        item = token.match(text, pos)
        if not item:
            raise ValueError('当前 pyQFlux 不支持该 XML 标签或属性')
        closing, name, attrs, empty = item.groups()
        if closing:
            if attrs or empty or not stack or stack.pop() != name:
                raise ValueError('VTU 标签未配对')
            builder.end(name)
        else:
            pairs = attr.findall(attrs)
            if len(dict(pairs)) != len(pairs) or (pos and not stack):
                raise ValueError('VTU 标签重复')
            builder.start(name, dict(pairs))
            if empty:
                builder.end(name)
            else:
                stack.append(name)
        pos = item.end()
    if stack or not pos:
        raise ValueError('VTU 结构不完整')
    return builder.close()


def read_xml(path, expected_cells):
    """校验单区 ASCII / appended base64+zlib VTU；拒绝缺失、空场、重复、非有限值。"""
    fields = {}
    if expected_cells <= 0:
        raise ValueError('工程无有效单元')
    with path.open('rb') as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as data:
        tag = data.find(b'<AppendedData')
        offsets = {}
        if tag >= 0:
            # 只解析 XML 头；内存映射按已有偏移读取实际需要的单元场。
            marker = data.find(b'>', tag)
            if marker < 0:
                raise ValueError('缺失 VTU 附加段头')
            declaration = parse_vtk_xml(data[tag:marker] + b'/>')
            if declaration.get('encoding') != 'base64':
                raise ValueError('只支持 base64 格式的附加段')
            first = re.compile(rb'\s*_').match(data, marker + 1)
            last = data.rfind(b'</AppendedData>')
            if not first or last <= first.end() or not re.fullmatch(rb'</AppendedData>\s*</VTKFile>\s*', data[last:]):
                raise ValueError('VTU 附加段不完整')
            while last > first.end() and data[last-1] in b' \r\n\t':
                last -= 1
            header = parse_vtk_xml(data[:tag] + b'</VTKFile>')
            positions = sorted(first.end() + int(n.attrib['offset']) for n in header.iter('DataArray')
                               if n.get('format') == 'appended')
            if not positions or positions[0] < first.end() or positions[-1] >= last or len(set(positions)) != len(positions):
                raise ValueError('VTU 偏移重复或越界')
            offsets = dict(zip(positions, positions[1:] + [last]))
        else:
            header = parse_vtk_xml(data[:])
        pieces = header.findall('./UnstructuredGrid/Piece')
        if len(pieces) != 1 or int(pieces[0].attrib['NumberOfCells']) != expected_cells:
            raise ValueError('导出单元数量与工程不一致')
        for node in pieces[0].findall('./CellData/DataArray'):
            name = normalized(node.attrib['Name'])
            components = int(node.get('NumberOfComponents', '1'))
            if not name or name in fields or not 1 <= components <= 64:
                raise ValueError('VTU 单元场名称或分量数异常')
            expected = expected_cells * components
            fmt = node.get('format', 'ascii')
            if fmt == 'ascii':
                values = (float(m.group()) for m in re.finditer(r'\S+', node.text or ''))
            elif fmt == 'appended' and offsets:
                pos = first.end() + int(node.attrib['offset'])
                values = compressed_values(data, pos, offsets[pos], header.attrib, node.attrib['type'], expected)
            else:
                raise ValueError('不支持的 VTU 单元场编码：' + fmt)
            count = 0
            low, high = math.inf, -math.inf
            for value in values:
                if not math.isfinite(value):
                    raise ValueError('末场包含 NaN/Inf')
                low, high = min(low, value), max(high, value)
                count += 1
            if count != expected:
                raise ValueError('导出字段长度与网格单元数不一致')
            fields[name] = {'count': count, 'min': low, 'max': high}
    if not fields:
        raise ValueError('未找到有效单元场')
    return fields

# Rust 显式传递当前校验请求，pyQFlux file 可能没有 __file__。
if __name__ == '__main__':
    script = globals().get('__file__') or sys.argv[0]
    job = Path(os.environ.get('QFLUX_FIELD_REQUEST') or Path(script).with_suffix('.json'))
    request = json.loads(job.read_text(encoding='utf-8'))
    source = Path(request['input'])
    report_path = Path(request['report'])
    result = {'kind': 'field', 'valid': False, 'agent_version': request.get('agent_version'),
              'python': {'version': sys.version.split()[0], 'executable': sys.executable}}
    # 只在实际读场进程中记录配套 Core，复现卡生成时不得用后来的安装版本倒填。
    try:
        info = (Path(request['qflux_home']) / 'Core' / 'info').read_text(encoding='utf-8-sig')
        version = next(s.strip()[8:].strip() for s in info.splitlines() if s.strip().startswith('version:'))
        if version and all(c in '0123456789.' for c in version) and len(version) <= 48:
            result['qflux_core'] = version
    except (StopIteration, KeyError, OSError, UnicodeError, TypeError):
        result['core_note'] = 'Core/info 未提供可识别的版本号'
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
