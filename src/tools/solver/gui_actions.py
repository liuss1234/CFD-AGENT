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
    return bool(value) and Path(value).resolve(strict=True) == Path(expected).resolve(strict=True)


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


def _qfa_slice(a, model):
    """按真实包围盒创建切片。取 GUI 当前结果，按目标切片过滤场景，用厂商离屏命令导图。"""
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
    # 让较长的尺寸沿图像水平方向显示，视口上下左右预留图例空间。
    sizes = [high[i]-low[i] for i in range(3)]
    wide, up = sorted([i for i in range(3) if i != index], key=lambda k: -sizes[k])
    view = center.copy()
    view[index] += max(sizes) * 2
    width, height = 1600, 850
    scale = max(sizes[up], sizes[wide]*height/width) * .79
    dest = Path(a["dest"])
    label = "qfa-" + hashlib.sha256(a["operation_id"].encode()).hexdigest()[:12]
    _qfa_require(not model.sliceFaceMng.find(label) and not dest.exists(), "已有同名切片或输出，请读取原操作记录")
    dest.mkdir(exist_ok=False, parents=True)
    param = txSliceUIParam()
    param.name, param.sliceType, param.normal, param.position = label, 0, normal, pos
    _qfa_cmd.ICmdAddSliceFace(param)
    face = model.sliceFaceMng.find(label)
    _qfa_require(face is not None, "切片创建后无法回读")
    results = []
    for key in requested:
        scalar = available[key]
        _qfa_cmd.ICmdSetPostFaceResultScalar([label], scalar.id)
        face.attribute.highlight = False
        face.buildField()
        _qfa_require(face.attribute.scalarParamId == scalar.id and face.attribute.visible, "切片标量或可见性不匹配")
        filename, title = ("speed", "Speed [m/s]") if key == "U.mag" else ("pressure", "Pressure [Pa]")
        target = dest / (filename + ".png")
        with tempfile.TemporaryDirectory(prefix="qfa-render-") as tmp:
            scene_path = Path(tmp) / "source.json"
            _qfa_cmd.ICmdGetPostSceneJsonOffscreen(str(scene_path), -1)
            scene = _qfa_read(scene_path)
            pick = [x for x in scene["qflux_object_map"] if x.get("object_name") == label]
            _qfa_require(len(pick)==1 and pick[0]["scalar_id"]==scalar.id, "场景与切片来源不符")
            meta = pick[0]
            item = scene["inputs"][meta["input_index"]]
            asset = (Path(scene["workdir"]) / item["file"]).resolve()
            _qfa_require(Path(tmp).resolve() in asset.parents, "切片资产不在本次场景目录")
            values = _qfa_read(asset)["scalars"]
            _qfa_require(values and all(math.isfinite(v) for v in values), "切片无有效数据")
            limits = [min(values), max(values)]
            scene["inputs"] = [item]
            for entry in ("points", "lines", "qflux_object_map"):
                scene.pop(entry, None)
            scene.setdefault("legend", {}).update(visible=True, title=title, range=limits,
                color_map=meta["legend_color_map"], number_of_labels=5)
            scene["camera"] = dict(mode="custom", position=view, focal_point=center, projection="parallel",
                parallel_scale=scale, view_up=[float(i==up) for i in range(3)])
            filtered = Path(tmp) / "slice.json"
            filtered.write_text(json.dumps(scene, ensure_ascii=False, allow_nan=False), encoding="utf8")
            _qfa_cmd.ICmdExportPostImageOffScreen(str(target), str(filtered), width, height, -1)
        with target.open("rb") as stream:
            header = stream.read(24)
        _qfa_require(header[:8] == b"\x89PNG\r\n\x1a\n" and struct.unpack(">II", header[16:24]) == (width,height),
                     "原生图片类型或分辨率异常")
        results.append(dict(path=str(target), field=key, range=limits, points=len(values), sha256=_qfa_hash(target)))
    return dict(slice=label, axis=a["axis"], position_m=pos, dat_sha256=a["digest"], images=results)


def _qfa_action(a):
    action = a["action"]
    model = _qfa_runtime.getActiveModel()
    if action == "solver_status":
        return _qfa_status()
    if action == "inspect":
        return _qfa_inspect(model)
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
