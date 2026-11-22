# -*- coding: utf-8 -*-
"""在 FreeCAD GUI 执行同一建模脚本；仅在顶层语句完成后刷新视图，不模拟计算进度。"""
import ast
import json
import os
import sys
import time
import traceback
from pathlib import Path
import FreeCAD as App
import FreeCADGui as Gui
from PySide import QtCore

# 可调刷新间隔：避免逐语句重绘造成明显额外开销。
REFRESH_SECONDS = 0.2
REQUEST = Path(__file__).with_suffix('.json')
CONFIG = json.loads(REQUEST.read_text(encoding='utf-8'))
LAST_REFRESH = 0.0


def status(value):
    path = Path(CONFIG['status'])
    temp = path.with_suffix('.tmp')
    temp.write_text(json.dumps(value, ensure_ascii=False), encoding='utf-8')
    os.replace(str(temp), str(path))


def refresh(force=False):
    global LAST_REFRESH
    if not force and time.monotonic() - LAST_REFRESH < REFRESH_SECONDS:
        return
    LAST_REFRESH = time.monotonic()
    if App.ActiveDocument and Gui.activeDocument():
        Gui.activeDocument().activeView().viewAxonometric()
        Gui.activeDocument().activeView().fitAll()
    Gui.updateGui()


def execute():
    try:
        path = Path(CONFIG['input'])
        os.chdir(CONFIG['case_dir'])
        sys.argv = [str(path)]
        print('[建模] 正在执行：' + str(path), flush=True)
        tree = ast.parse(path.read_text(encoding='utf-8-sig'), filename=str(path))
        statements = []
        # 保持 __future__ 和模块文档字符串的原位置，其他顶层步骤完成后才刷新。
        for node in tree.body:
            statements.append(node)
            if isinstance(node, (ast.Import, ast.ImportFrom)) or (
                isinstance(node, ast.Expr) and isinstance(node.value, ast.Constant) and isinstance(node.value.value, str)
            ):
                continue
            statements.append(ast.Expr(value=ast.Call(func=ast.Name(id='__agent_refresh_view__', ctx=ast.Load()), args=[], keywords=[])))
        tree.body = statements
        ast.fix_missing_locations(tree)
        scope = dict(__file__=str(path), __name__='__main__', __agent_refresh_view__=refresh)
        exec(compile(tree, str(path), 'exec'), scope, scope)
        refresh(True)
        print('[建模] 脚本执行结束，几何文件将独立回读。', flush=True)
        status(dict(ok=True))
    except BaseException as error:
        traceback.print_exc()
        status(dict(ok=False, error=str(error)))


Gui.getMainWindow().setWindowTitle('FreeCAD · Agent · ' + CONFIG['title'])
Gui.getMainWindow().show()
print("[窗口] FreeCAD 界面已就绪", flush=True)
QtCore.QTimer.singleShot(200, execute)
