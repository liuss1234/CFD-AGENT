# -*- coding: utf-8 -*-
"""只在 QFLUX GUI 的已选宿主中运行。动作参数由 Rust 校验，运行时再验证对象和产物。"""
import hashlib
import json
import math
import os
import struct
import tempfile
from pathlib import Path
from qfxPyApi import qxcmd as _qfa_cmd
from qfxPyApi.qxmod import runtime as _qfa_runtime


def _qfa_require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def _qfa_hash(path):
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _qfa_path(value, expected):
    try:
        return bool(value) and Path(value).resolve(strict=True) == Path(expected).resolve(strict=True)
    except (OSError, RuntimeError):
        # 工程被移动、链接失效或路径不可访问时，归属校验必须明确失败。
        return False


def _qfa_read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def _qfa_status():
    state = _qfa_cmd.getSolverRunStatus()
    number = int(state.State)
    names = {0: "idle", 1: "submitted", 2: "running", 3: "succeeded", 4: "failed"}
    follow = {0: "确认设置", 1: "等待，勿重投", 2: "等待，勿重投", 3: "qflux_verify", 4: "qflux_diagnose"}
    model = _qfa_runtime.getActiveModel()
    # 状态是宿主最近一次请求，不是当前工程的验收结论。切换工程后成功码仍可能为旧值。
    result = str(model.currentResult or "")
    if number == 3 and not result:
        follow[number] = "最近任务已结束，当前未加载结果；先核对本项目文件，不要沿用旧任务状态"
    return dict(task=int(state.TaskId), state=names.get(number, "unknown"),
                current_result=result, project=str(model.currentCase or ""),
                step=int(state.CurrentStep) if state.CurrentStep >= 0 else None,
                exit_code=int(state.ExitCode), next=follow.get(number, "停止并检查宿主"))


def _qfa_inspect(model):
    """一次读取实际工程、计算域、边界、可用标量和状态；限制回传量。"""
    zones = []
    for i in range(min(len(model.qxZoneMng), 24)):
        z = model.qxZoneMng[i]
        zones.append(dict(name=z.name, cells=z.cellCount, nodes=z.pointCount, bounds_m=list(z.aabb)))
    bounds = []
    for i in range(min(len(model.boundaryMng), 48)):
        b = model.boundaryMng[i]
        bounds.append(dict(name=b.name, zone=b.zoneId, kind=type(b.bCondition).__name__))
    return dict(pid=os.getpid(), project=str(model.currentCase or ""), result=str(model.currentResult or ""),
                zones=zones, zone_count=len(model.qxZoneMng), boundary_count=len(model.boundaryMng),
                boundaries=bounds, regions=len(model.regionMng), slices=len(model.sliceFaceMng),
                fields=[model.scalarMng[i].fieldName for i in range(min(len(model.scalarMng), 32))],
                solver=_qfa_status())


def _qfa_active(a):
    m = _qfa_runtime.getActiveModel()
    _qfa_require(_qfa_path(m.currentCase, a["qfx"]), "当前窗口不是 setup 指定的工程；请 inspect 后选择正确宿主")
    return m


def _qfa_prepare_start(a):
    """仅支持当前案例首次求解；不自动覆盖或续算。启动语句由 Rust 单独注入并走原有预检。"""
    m = _qfa_active(a)
    qfx = Path(a["qfx"])
    previous = _qfa_status()
    _qfa_require(previous["state"] in ("idle", "succeeded"), "宿主并非空闲或上次任务失败，先查看 solver_status；不得重复启动")
    # 旧成功码不应锁死新工程，但只要本工程已有求解记录就不允许自动重投。
    _qfa_require(not (qfx.parent / (qfx.stem + "_data") / "solver.log").exists(),
                 "本工程已有求解记录，请核对已有任务，不重复提交")
    _qfa_require(not m.currentResult and not any(qfx.parent.glob("*.dat")), "存在旧结果，固定启动动作不覆盖它")
    _qfa_require(len(m.qxZoneMng) > 0 and len(m.regionMng) > 0, "工程未加载网格或计算域")
    _qfa_require(_qfa_path(m.solverSet.iteration.folder, qfx.parent) and m.solverSet.iteration.name == qfx.stem,
                 "求解输出目录或名称与当前工程不一致")
    return previous["task"]


def _qfa_boundary(a, model):
    """只处理已有的常量法向速度入口与常量压力出口。已有结果或非 SI 配置不自动改动。"""
    name = a["boundary"]
    ids = [i for i in range(len(model.boundaryMng)) if model.boundaryMng[i].name == name]
    _qfa_require(len(ids) == 1, "边界不存在或名称不唯一，请 inspect")
    speed = "speed_m_s" in a
    kind, prop, unit = ("CBCVeloInlet", "velocity", 2304) if speed else ("CBCPressOutlet", "staticP", 3328)
    _qfa_require(type(model.boundaryMng[ids[0]].bCondition).__name__ == kind, "边界类型不符，不自动转换边界类型")
    value = a["speed_m_s" if speed else "gauge_pa"]
    _qfa_require(math.isfinite(value) and (not speed or value >= 0), "无效的边界值")

    def target(doc):
        matches = [b for r in doc["region"] for b in r["bc"] if b["name"] == name]
        _qfa_require(len(matches) == 1, "导出设置中边界不唯一")
        momentum = matches[0]["publicData"]["momentum"]
        _qfa_require(not speed or momentum["defineDirection"] == 1, "仅支持法向入口，保留当前方向定义")
        v = momentum[prop]
        _qfa_require(v["type"] == 0 and v["unitType"] == unit and len(v["const"]) == 1,
                     "仅支持常量 m/s 或 Pa，未修改表达式、表格或其他单位")
        return v

    with tempfile.TemporaryDirectory(prefix="qfa-bc-") as tmp:
        def export(label):
            dest = Path(tmp) / (label + ".json")
            _qfa_cmd.ICmdExportCaseJson(str(dest))
            return _qfa_read(dest)
        before = export("before")
        v = target(before)
        previous = v["const"][0]
        if previous == value:
            return dict(name=name, value=value, changed=False)
        _qfa_require(not model.currentResult, "已加载结果，禁止修改当前工况；请先建立独立工况")
        # 绑定中有些 variant 返回 None；仅写由当前版本导出的目标项，操作后重新读回。
        v.update(const=[value], initValue=value)
        change = Path(tmp) / "edit.json"
        change.write_text(json.dumps(before, ensure_ascii=False, allow_nan=False), encoding="utf8")
        try:
            _qfa_cmd.ICmdImportCaseJson(str(change))
            _qfa_require(target(export("after"))["const"] == [value], "边界回读不匹配")
        except Exception:
            _qfa_cmd.ICmdImportCaseJson(str(Path(tmp) / "before.json"))
            _qfa_require(target(export("restored"))["const"] == [previous], "恢复失败，请核对工程")
            raise
    return dict(name=name, previous=previous, value=value, changed=True, saved=False,
                next="同步 setup、保存新工程并重新预检；未启动求解")


def _qfa_png(target, source, **meta):
    """只验收原生窗口实际写出的 PNG；不对像素或图例做二次加工。"""
    with target.open("rb") as stream:
        header = stream.read(24)
    _qfa_require(len(header) == 24 and header[:8] == b"\x89PNG\r\n\x1a\n"
                 and header[12:16] == b"IHDR", "窗口未导出 PNG")
    width, height = struct.unpack(">II", header[16:24])
    _qfa_require(width > 0 and height > 0, "窗口图片尺寸无效")
    return dict(path=str(target), source=source, width=width, height=height,
                sha256=_qfa_hash(target), **meta)


def _qfa_chart(dest, post_window):
    """只认本工程唯一的残差窗口，不能用其他监测图或数据文件替代。"""
    names = [n for n in _qfa_cmd.getChartWindowNames()
             if n.strip().casefold() in ("residual", "residuals", "残差", "残差曲线")]
    _qfa_require(len(names) == 1, "未找到唯一的残差窗口，请在 TF-QFLUX 打开 Residual")
    target = dest / "residual.png"
    p = _qfa_cmd.ChartWindowImageExportParameter()
    p.WindowName, p.FilePath, p.Overwrite = names[0], str(target), False
    p.Width = p.Height = 0
    # 新求解从未显示过的标签可能只有 100×30 的空白控件。先让 UI 创建并布局，
    # 原尺寸导出后切回本次后处理窗口；不重建曲线、不读数列绘图。
    try:
        _qfa_cmd.ICmdOpenChartWindow(names[0])
        _qfa_cmd.ICmdExportChartWindowImage(p)
        return _qfa_png(target, "ICmdExportChartWindowImage", window=names[0])
    finally:
        _qfa_cmd.ICmdOpenPostWindow(post_window)


def _qfa_window_png(target, window_id):
    """导出已打开的后处理控件，使用控件原始大小。"""
    _qfa_require(not target.exists(), "拒绝覆盖已导出的窗口图片")
    p = _qfa_cmd.PostImageExportParameter()
    p.FilePath, p.WindowId = str(target), window_id
    p.ResolutionMode = p.CustomWidth = p.CustomHeight = 0
    p.UseOriginalScale = True
    _qfa_cmd.ICmdExportPostImage(p)
    return _qfa_png(target, "ICmdExportPostImage", window=window_id)


def _qfa_viewport():
    """先确认原生控件能导出，再建切片，避免无窗口时改动工程。"""
    original = _qfa_cmd.getPostCamera(-1)
    window = original.WindowId
    # 原尺寸导出一次测量当前控件宽高比，不按固定屏幕比例裁切。
    with tempfile.TemporaryDirectory(prefix="qfa-view-") as tmp:
        size = _qfa_window_png(Path(tmp) / "viewport.png", window)
    return original, size


def _qfa_window_fields(model, face, requested, available, index, center, sizes, dest, viewport):
    """在同一个 UI 窗口里正对切片，临时隐藏遮挡面。失败时也恢复视角和原有显隐。"""
    original, size = viewport
    window = original.WindowId
    wide, up = sorted([i for i in range(3) if i != index], key=lambda k: -sizes[k])
    view = center.copy()
    view[index] += max(sizes) * 2
    cam = _qfa_cmd.PostCameraParameter()
    cam.WindowId, cam.Position, cam.FocalPoint = window, view, center
    cam.Projection, cam.ViewUp = 1, [float(i == up) for i in range(3)]
    cam.ParallelScale = max(sizes[up], sizes[wide] * size["height"] / size["width"]) * .79
    hide = []
    for mgr in (model.zoneFaceMng, model.sliceFaceMng, model.isoFaceMng,
                model.thresholdFaceMng, model.turbFaceMng):
        for i in range(len(mgr)):
            other = mgr[i]
            if other.name != face.name and other.attribute.visible:
                hide.append(other.name)
    results = []
    try:
        if hide:
            _qfa_cmd.ICmdSetPostVisible(hide, False)
        _qfa_cmd.ICmdSetPostCamera(cam)
        for key in requested:
            scalar = available[key]
            _qfa_cmd.ICmdSetPostFaceResultScalar([face.name], scalar.id)
            face.attribute.highlight = False
            face.buildField()
            _qfa_require(face.attribute.scalarParamId == scalar.id and face.attribute.visible,
                         "切片标量或可见性不匹配")
            path = dest / ("speed.png" if key == "U.mag" else "pressure.png")
            item = _qfa_window_png(path, window)
            item["field"] = key
            _qfa_require(not any(prev["sha256"] == item["sha256"] for prev in results),
                         "切换变量后窗口画面未更新，不采用重复图片")
            results.append(item)
    finally:
        try:
            if hide:
                _qfa_cmd.ICmdSetPostVisible(hide, True)
        finally:
            _qfa_cmd.ICmdSetPostCamera(original)
    return results


def _qfa_slice(a, model):
    """绑定当前工程与验收末场；仅从 TF-QFLUX 原生窗口导出，不补画缺图。"""
    from qfxPyApi.qxmod.post import txSliceUIParam
    _qfa_require(_qfa_path(model.currentResult, a["dat"]) and _qfa_hash(Path(a["dat"])) == a["digest"],
                 "当前窗口末场与验收文件不一致，请重新核验")
    requested = {"speed": ["U.mag"], "pressure": ["p"], "both": ["U.mag", "p"]}[a.get("field", "both")]
    available = {model.scalarMng[i].fieldName: model.scalarMng[i] for i in range(len(model.scalarMng))}
    _qfa_require(all(name in available for name in requested), "缺少目标标量，请 inspect")
    index = "xyz".index(a["axis"])
    normal = [float(i == index) for i in range(3)]
    boxes = [list(model.qxZoneMng[i].aabb) for i in range(len(model.qxZoneMng))]
    low = [min(box[i*2] for box in boxes) for i in range(3)]
    high = [max(box[i*2+1] for box in boxes) for i in range(3)]
    center = [(x+y)/2 for x,y in zip(low,high)]
    pos = a.get("position_m", center[index])
    _qfa_require(low[index] < pos < high[index], "切片坐标超出流体域内部，请检查米制范围")
    center[index] = pos
    sizes = [high[i] - low[i] for i in range(3)]
    dest = Path(a["dest"])
    label = "qfa-" + hashlib.sha256(a["operation_id"].encode()).hexdigest()[:12]
    _qfa_require(not model.sliceFaceMng.find(label) and not dest.exists(), "已有同名切片或输出，请读取原操作记录")
    viewport = _qfa_viewport()
    dest.mkdir(exist_ok=False, parents=True)
    param = txSliceUIParam()
    param.name, param.sliceType, param.normal, param.position = label, 0, normal, pos
    _qfa_cmd.ICmdAddSliceFace(param)
    face = model.sliceFaceMng.find(label)
    _qfa_require(face is not None and math.isclose(face.position, pos, rel_tol=1e-6, abs_tol=1e-9)
                 and list(face.normal) == normal, "切片创建后回读位置或法向不匹配")
    images = _qfa_window_fields(model, face, requested, available, index, center, sizes, dest, viewport)
    # 曲线窗口关闭时保留已经成功的原生云图，并向报告明确返回缺图状态。
    chart, note = None, ""
    try:
        chart = _qfa_chart(dest, viewport[0].WindowId)
    except Exception as exc:
        note = "残差窗口未导出，未重绘：" + str(exc)[:180]
    active = _qfa_active(a)
    _qfa_require(_qfa_path(active.currentResult, a["dat"]), "导图期间切换了末场，拒绝使用")
    return dict(source="qflux_ui_v1", slice=label, axis=a["axis"], position_m=pos,
                qfx=a["qfx"], qfx_sha256=_qfa_hash(Path(a["qfx"])),
                dat=a["dat"], dat_sha256=a["digest"], images=images, chart=chart, chart_note=note)


def _qfa_action(a):
    action = a["action"]
    model = _qfa_runtime.getActiveModel()
    if action == "solver_status":
        return _qfa_status()
    if action == "inspect":
        return _qfa_inspect(model)
    if action == "cancel_solver":
        # 只对刚刚回读且仍在运行的同一工程、同一个原生任务发出取消请求。
        _qfa_active(a)
        status = _qfa_status()
        _qfa_require(status["task"] == a["task_id"] and status["state"] in ("submitted", "running"),
                     "任务已结束或任务号变化，未请求取消")
        return dict(task=status["task"], cancel_requested=bool(_qfa_cmd.cancelSolverRun(status["task"])),
                    next="solver_status")
    _qfa_require(_qfa_status()["state"] not in ("submitted", "running", "unknown"), "求解中或状态未知，请先查 solver_status")
    if action == "import_mesh":
        _qfa_require(not model.currentCase and not model.currentResult and not len(model.qxZoneMng), "只向空白工程导入")
        mesh = Path(a["mesh"])
        _qfa_require(_qfa_hash(mesh) == a["digest"], "源 CGNS 已变化")
        _qfa_cmd.ICmdImportMesh([str(mesh)])
        model = _qfa_runtime.getActiveModel()
        count = sum(model.qxZoneMng[i].cellCount for i in range(len(model.qxZoneMng)))
        _qfa_require(count == a["cells"], "导入单元数与 setup 不一致，暂停并核验")
        return _qfa_inspect(model)
    if action == "open_project":
        path = Path(a["qfx"])
        if model.currentCase:
            _qfa_active(a)
        else:
            _qfa_require(not model.currentResult and not len(model.qxZoneMng), "当前窗口有未保存内容，不自动切换")
            op = _qfa_cmd.ICmdOpenCaseParameter()
            op.caseFile, op.onlyLoadCase = str(path), True
            _qfa_cmd.ICmdOpenCase(op)
        return _qfa_inspect(_qfa_active(a))
    if action == "set_boundary":
        return _qfa_boundary(a, _qfa_active(a))
    if action == "export_slice":
        return _qfa_slice(a, _qfa_active(a))
    raise ValueError("未知的 GUI 动作")
