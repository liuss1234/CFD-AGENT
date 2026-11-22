# -*- coding: utf-8 -*-
"""在 Gmsh 原生 FLTK 窗口执行真实网格生成；阶段日志不伪装精确百分比。"""
import json
import os
import sys
import traceback
from pathlib import Path

CONFIG = json.loads(Path(__file__).with_suffix('.json').read_text(encoding='utf-8'))


def status(value):
    path = Path(CONFIG['status'])
    temp = path.with_suffix('.tmp')
    temp.write_text(json.dumps(value, ensure_ascii=False), encoding='utf-8')
    os.replace(str(temp), str(path))


try:
    import gmsh
    gmsh.initialize(['gmsh', '-nopopup'])
    gmsh.option.setNumber('General.Terminal', 1)
    gmsh.fltk.initialize()
    print("[窗口] Gmsh 界面已就绪", flush=True)
    gmsh.logger.start()
    source = Path(CONFIG['input'])
    os.chdir(str(source.parent))
    print('[网格] Gmsh Python API ' + gmsh.__version__, flush=True)
    print('[网格] 读取几何与尺寸设置', flush=True)
    gmsh.open(source.name)
    errors = [line for line in gmsh.logger.get() if line.lower().startswith('error:')]
    if errors:
        raise RuntimeError('Gmsh 输入错误：' + '; '.join(errors))
    gmsh.fltk.update()
    for dimension in range(1, CONFIG['dimension'] + 1):
        print('[网格] 正在生成 ' + str(dimension) + 'D 网格', flush=True)
        gmsh.model.mesh.generate(dimension)
        gmsh.fltk.update()
        gmsh.fltk.wait(0.05)
    target = Path(CONFIG['output'])
    os.chdir(str(target.parent))
    gmsh.write(target.name)
    gmsh.fltk.update()
    errors = [line for line in gmsh.logger.get() if line.lower().startswith('error:')]
    if errors:
        raise RuntimeError('Gmsh 执行错误：' + '; '.join(errors))
    gmsh.logger.stop()
    status(dict(ok=True, version=gmsh.__version__))
    print('[网格] 已写出网格，保留窗口供查看。', flush=True)
    gmsh.fltk.run()
    gmsh.finalize()
except BaseException as error:
    traceback.print_exc()
    status(dict(ok=False, error=str(error)))
    sys.exit(1)
