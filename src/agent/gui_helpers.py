"""Helpers available as qagent in the selected live GUI. No solver startup here."""
import json
import math
import os
import tempfile
import time
from pathlib import Path


def _stamp(path):
    stat = path.stat()
    return str(path), stat.st_size, stat.st_mtime_ns


def _same(value, path):
    return bool(str(value)) and Path(str(value)).resolve() == path


class QAgent:
    @staticmethod
    def capabilities():
        from qfxPyApi import qxcmd
        from qfxPyApi.qxmod import runtime
        names = ("ICmdImportCaseJson", "ICmdExportCaseJson", "ICmdSetPostLICOption",
                 "ICmdAddVectorProfile", "ChartWindowUpdateParameter", "getChartWindowData")
        result = {key: hasattr(qxcmd, key) for key in names}
        manager = getattr(runtime.getActiveModel(), "monitorMng", None)
        result["runtime_charts"] = all(hasattr(manager, key) for key in
                                      ("updateRuntimeFile", "reloadRuntimeData", "getChartRowCount"))
        return result

    @staticmethod
    def si(value, unit):
        value = float(value)
        if not math.isfinite(value):
            raise ValueError("non-finite quantity")
        return value * {"cfm": 0.028316846592 / 60, "rpm": math.pi / 30,
                        "m3/s": 1, "rad/s": 1, "pa": 1}[unit.strip().lower()]

    @staticmethod
    def open_once(case, data=None):
        """Reuse only a matching active file opened by this helper and still unchanged."""
        from qfxPyApi import qxcmd
        from qfxPyApi.qxmod import runtime
        case = Path(case).resolve(strict=True)
        data = Path(data).resolve(strict=True) if data else None
        stamp = _stamp(case)
        field = _stamp(data) if data else None
        m = runtime.getActiveModel()
        previous = getattr(runtime, "_qagent_opened", (None, None))
        times = {}
        if str(m.currentCase):
            if not _same(m.currentCase, case) or previous[0] != stamp:
                raise RuntimeError("Active project differs or was not opened by open_once")
        else:
            op = qxcmd.ICmdOpenCaseParameter()
            op.caseFile = str(case)
            op.onlyLoadCase = False
            start = time.monotonic()
            qxcmd.ICmdOpenCase(op)
            times["open"] = time.monotonic() - start
            m = runtime.getActiveModel()
            if not _same(m.currentCase, case) or _stamp(case) != stamp:
                raise RuntimeError("Case load mismatch")
            previous = runtime._qagent_opened = (stamp, None)
        if data and (not _same(m.currentResult, data) or previous[1] != field):
            op = qxcmd.ICmdOpenDataParameter()
            op.dataFile = str(data)
            start = time.monotonic()
            qxcmd.ICmdOpenData(op)
            times["load_DAT"] = time.monotonic() - start
            if not _same(runtime.getActiveModel().currentResult, data) or _stamp(data) != field:
                raise RuntimeError("Field load mismatch")
            runtime._qagent_opened = (stamp, field)
        return times

    @staticmethod
    def save_checked(path, verify, edit=None):
        """Optional JSON edit, native re-export and mandatory positive check before saving."""
        from qfxPyApi import qxcmd
        target = Path(path).resolve()
        if target.suffix.lower() != ".qfx" or target.exists():
            raise ValueError("Expected a new .qfx destination")
        times = {}
        def timed(name, fn):
            start = time.monotonic()
            result = fn()
            times[name] = time.monotonic() - start
            return result
        with tempfile.TemporaryDirectory(prefix="qagent-check-") as temp:
            def export(name):
                output = Path(temp) / (name + ".json")
                qxcmd.ICmdExportCaseJson(str(output))
                return json.loads(output.read_text(encoding="utf-8-sig"))
            if edit is not None:
                document = timed("before", lambda: export("before"))
                edit(document)
                changed = Path(temp) / "changed.json"
                changed.write_text(json.dumps(document, ensure_ascii=False, allow_nan=False), encoding="utf-8")
                timed("import", lambda: qxcmd.ICmdImportCaseJson(str(changed)))
            actual = timed("export", lambda: export("after"))
            if timed("verify", lambda: verify(actual)) is not True:
                raise ValueError("Readback verification must return True")
            save = qxcmd.ICmdSaveCaseParameter()
            save.caseFile = str(target)
            save.fileType = 1
            save.persistence = qxcmd.ESaveCasePersistence.ProjectFile
            if target.exists():
                raise FileExistsError(str(target))
            timed("save", lambda: qxcmd.ICmdSaveCase(save))
            if not target.is_file() or not target.stat().st_size:
                raise RuntimeError("QFX save did not produce a file")
        return times

    @staticmethod
    def _active_files(runtime):
        model = runtime.getActiveModel()
        saved = getattr(runtime, "_qagent_opened", (None, None))
        case, field = saved
        if not case or not field:
            raise RuntimeError("Use open_once(case, data) before batch postprocessing")
        for stamp, current in ((case, model.currentCase), (field, model.currentResult)):
            if not _same(current, Path(stamp[0])) or _stamp(Path(stamp[0])) != stamp:
                raise RuntimeError("Active case or result changed. Reopen before exporting.")
        return saved

    @staticmethod
    def cylinders(specs, draw):
        """Batch native cylindrical slices. draw(spec, name, slice) renders fresh output."""
        import hashlib
        from qfxPyApi import qxcmd
        from qfxPyApi.qxmod import runtime, post
        case, _ = QAgent._active_files(runtime)
        model = runtime.getActiveModel()
        cache = getattr(runtime, "_qagent_cylinders", {})
        if cache.get("case") != case:
            cache = runtime._qagent_cylinders = {"case": case, "items": {}}
        tasks = []
        for spec in specs:
            origin = tuple(map(float, spec["origin"]))
            axis = tuple(map(float, spec["axis"]))
            radius = float(spec["radius"])
            zones = tuple(sorted(set(spec.get("exclude_zones", ()))))
            if (len(origin) != 3 or len(axis) != 3 or not any(axis) or radius <= 0
                    or not all(math.isfinite(v) for v in (*origin, *axis, radius))
                    or any(type(z) is not int or z < 0 for z in zones)):
                raise ValueError("Invalid cylinder parameters")
            key = (origin, axis, radius, zones)
            name = "QA_" + hashlib.sha256(repr(key).encode()).hexdigest()[:16]
            tasks.append((spec, key, name))
        if not tasks:
            return []
        faces = [f.name for f in model.zoneFaceMng]
        others = [s.name for s in model.sliceFaceMng]
        if faces:
            qxcmd.setPostObjectsVisible(faces, False)
        if others:
            qxcmd.setPostObjectsVisible(others, False)
        rows, previous = [], None
        for spec, key, name in tasks:
            started = time.perf_counter()
            origin, axis, radius, zones = key
            item = model.sliceFaceMng.find(name)
            reused = item is not None
            if reused:
                if cache["items"].get(name) != (key, item.id):
                    raise RuntimeError("Existing slice is not owned by this batch: " + name)
            else:
                param = post.txSliceUIParam()
                param.name = name
                param.sliceType = 1
                param.origin, param.axis = list(origin), list(axis)
                param.radius, param.zones = radius, list(zones)
                param.axeLocatorVisible = False
                qxcmd.ICmdAddSliceFace(param)
                item = model.sliceFaceMng.find(name)
                if item is None:
                    raise RuntimeError("Slice was not created: " + name)
                cache["items"][name] = (key, item.id)
            built = time.perf_counter()
            if previous and previous != name:
                qxcmd.setPostObjectsVisible([previous], False)
            qxcmd.setPostObjectsVisible([name], True)
            previous = name
            value = draw(spec, name, item)
            rows.append(dict(name=name, reused=reused, value=value, build_s=built-started,
                             seconds=time.perf_counter()-started))
        QAgent._active_files(runtime)
        return rows

    @staticmethod
    def load_monitors(folder, sources, minimum=1):
        """Use the actual external monitor files, not embedded chart history."""
        from qfxPyApi.qxmod import runtime
        current = QAgent._active_files(runtime)
        manager = runtime.getActiveModel().monitorMng
        folder = Path(folder).resolve(strict=True)
        sources = tuple(sources)
        if not sources or minimum < 1:
            raise ValueError("Expected monitor names and a positive row count")
        stamps = tuple(_stamp(f) for f in sorted(folder.glob("region-*.dat"))
                       if any(f.name.endswith("-" + s + ".dat") for s in sources))
        for source in sources:
            if not any(path.endswith("-" + source + ".dat") for path, _, _ in stamps):
                raise ValueError("Missing monitor data for " + source)
        signature = (current, sources, stamps)
        def counts():
            return [manager.getChartRowCount(manager.find(s)) for s in sources]
        reused = getattr(runtime, "_qagent_charts", None) == signature and min(counts()) >= minimum
        if not reused:
            manager.updateRuntimeFile(str(folder))
            manager.reloadRuntimeData()
        actual = counts()
        if min(actual) < minimum or any(_stamp(Path(x[0])) != x for x in stamps):
            raise RuntimeError("Monitor data incomplete or changed during readback")
        runtime._qagent_charts = signature
        return dict(reused=reused, counts=actual)
