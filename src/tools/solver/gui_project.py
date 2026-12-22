# -*- coding: utf-8 -*-
"""由 recipe.rs 仅为四个建工程动作加载；共用 gui_actions.py 的宿主、状态和路径检查。"""
# 只处理新导入的单区等温液体。热物性仅用于补全材料库字段，不开启能量方程。
_QFA_DEFAULT_STEPS = 300
_QFA_DEFAULT_LIMIT = 1e-6
_QFA_SAVE_INTERVAL = 10


def _qfa_export_settings():
    with tempfile.TemporaryDirectory(prefix="qfa-read-") as d:
        path = Path(d) / "case.json"
        _qfa_cmd.ICmdExportCaseJson(str(path))
        return _qfa_read(path)


def _qfa_publish(path, obj, new=False):
    """同目录临时文件；新文件采用独占发布，不替换已有工程清单。"""
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf8", dir=str(path.parent),
                                     prefix=".qfa-", delete=False) as f:
        temp = Path(f.name)
        try:
            json.dump(obj, f, ensure_ascii=False, allow_nan=False, indent=2)
            f.flush()
            os.fsync(f.fileno())
        except Exception:
            f.close()
            temp.unlink()
            raise
    try:
        if new:
            os.link(str(temp), str(path))
        else:
            os.replace(str(temp), str(path))
    finally:
        if temp.exists():
            temp.unlink()


def _qfa_zone(model, a):
    """防止同一窗口切换到其他案例后继续修改。"""
    _qfa_require(not model.currentCase and not model.currentResult, "仅支持未保存的新工程，不能修改已有工程")
    _qfa_require(len(model.regionMng) == 1 and len(model.qxZoneMng) == 1, "仅支持一个流体区域和一个网格区")
    z, wanted = model.qxZoneMng[0], a["zone"]
    _qfa_require((z.name, z.cellCount, z.pointCount) ==
                 (wanted["name"], wanted["cells"], wanted["nodes"]), "网格名称或单元、节点数不匹配")
    box = list(z.aabb)
    _qfa_require(len(box) == len(wanted["bbox"]) == 6 and
                 all(math.isclose(x, y, rel_tol=1e-6, abs_tol=1e-10)
                     for x, y in zip(box, wanted["bbox"])), "网格范围与米制验收记录不符")
    names = [model.boundaryMng[i].name for i in range(len(model.boundaryMng))]
    _qfa_require(len(names) == 3 and set(names) == set(a["roles"].values()), "边界名称或数量不符")
    return z


def _qfa_init(a, model):
    from qfxPyApi.qxmod import region, physics
    _qfa_require(not model.currentCase and not model.currentResult and not len(model.qxZoneMng),
                 "初始化仅限空白窗口；不关闭或覆盖当前内容")
    _qfa_cmd.ICmdImportMesh([a["input"]])
    model = _qfa_runtime.getActiveModel()
    z = _qfa_zone(model, a)
    # 随机区域名是持久的窗口内标记；不能只凭相同单元数认定是本案例。
    tag = "fluid_" + os.urandom(6).hex()
    _qfa_cmd.ICmdSetRegionName(model.regionMng[0].id, tag)
    _qfa_cmd.ICmdSetRegionZone(tag, [z.id])
    _qfa_cmd.ICmdSetTimeMode(region.txSolverPatternESTType.Steady)
    lam = physics.CTurbulenceModel.Create(physics.CTurbulenceModelTurbulenceMethod.Laminar)
    _qfa_cmd.ICmdSetTurbulence(tag, lam)
    _qfa_cmd.ICmdSetEnergy(tag, False)
    _qfa_check_model(_qfa_export_settings(), tag)
    steps = a.get("max_iterations", _QFA_DEFAULT_STEPS)
    return dict(pid=os.getpid(), region=tag, input=a["input"], digest=a["digest"], roles=a["roles"],
                solver=dict(cores=a.get("cores", 1), max_iterations=steps,
                            save_interval=min(steps, _QFA_SAVE_INTERVAL),
                            residual_limit=a.get("residual_limit", _QFA_DEFAULT_LIMIT)),
                next="set_material")


def _qfa_check_model(doc, tag):
    r, = doc["region"]
    s = r["solver"]
    _qfa_require(r["name"] == tag and s["time"] == 1 and not s["energy"]
                 and s["turbModel"]["type"] == 1 and not r["operationCondition"]["gravity"]["on"],
                 "当前区域不是本动作初始化的稳态无重力等温层流")
    return r


def _qfa_const(v, unit, value):
    _qfa_require(v["type"] == 0 and v["unitType"] == unit and len(v["const"]) == 1 and
                 math.isclose(v["const"][0], value, rel_tol=1e-9, abs_tol=0.0),
                 "常量或 SI 单位回读不匹配：期望 {}，实际 {}".format(value, v.get("const")))


def _qfa_check_material(doc, state):
    r = _qfa_check_model(doc, state["region"])
    mat, = [m for m in doc["material"] if m["id"] == r["material"]]
    _qfa_const(mat["density"], 1280, state["density_kg_m3"])
    _qfa_const(mat["viscosity"], 11520, state["viscosity_pa_s"])
    return r


def _qfa_material(a, state):
    from qfxPyApi.qxmod import material
    liquid = material.material.Create(material.materialTypeEnum.Liquid)
    liquid.name = "liquid_" + state["region"]
    props = {"Density": a["density_kg_m3"], "Viscosity": a["viscosity_pa_s"],
             "SpecialHeat": 4180.0, "ThermalConduct": 0.6}
    for key, value in props.items():
        _qfa_require(math.isfinite(value) and value > 0, "恒定液体物性必须是正的有限值")
        prop = liquid.getProperty(getattr(material.matPropertyBase, key))
        prop.method = 1
        prop.value.value = value
    _qfa_cmd.ICmdAddProjectMaterial(liquid)
    _qfa_cmd.ICmdSetRegionMaterial(state["region"], liquid.name)
    state.update(density_kg_m3=props["Density"], viscosity_pa_s=props["Viscosity"], next="convert_boundary")
    _qfa_check_material(_qfa_export_settings(), state)


def _qfa_momenta(r, roles):
    by_name = {b["name"]: b["publicData"]["momentum"] for b in r["bc"]}
    return [by_name[roles[key]] for key in ("inlet", "outlet", "wall")]


def _qfa_check_boundaries(doc, state):
    r = _qfa_check_material(doc, state)
    roles = state["roles"]
    expected = {roles["inlet"]: 2, roles["outlet"]: 6, roles["wall"]: 1}
    _qfa_require({b["name"]: b["type"] for b in r["bc"]} == expected, "入口/出口/壁面类型回读不符")
    inlet, outlet, wall = _qfa_momenta(r, roles)
    _qfa_require(inlet["defineDirection"] == 1 and wall["slip"] == 0, "应为法向入口及无滑移壁面")
    _qfa_const(inlet["velocity"], 2304, state["speed_m_s"])
    _qfa_const(outlet["staticP"], 3328, state["gauge_pa"])
    return r


def _qfa_convert(a, state, model):
    from qfxPyApi.qxmod import boundary
    roles = state["roles"]
    saved = _qfa_export_settings()
    _qfa_check_material(saved, state)
    speed, pressure = a["speed_m_s"], a["gauge_pa"]
    _qfa_require(math.isfinite(speed) and speed >= 0 and math.isfinite(pressure), "无效入口速度或出口表压")
    with tempfile.TemporaryDirectory(prefix="qfa-convert-") as d:
        original, edit = Path(d) / "before.json", Path(d) / "edit.json"
        original.write_text(json.dumps(saved, ensure_ascii=False), encoding="utf8")
        try:
            for role, kind in (("inlet", "VelocityInlet"), ("outlet", "PressureOutlet"), ("wall", "Wall")):
                name = roles[role]
                typ = getattr(boundary.CBConditionBaseBoundaryType, kind)
                condition = model.boundaryMng.find(name).create_condition(typ)
                _qfa_cmd.ICmdSetBoundaryCondition(name, condition)
            doc = _qfa_export_settings()
            inlet, outlet, wall = _qfa_momenta(doc["region"][0], roles)
            # 厂商 Python 对部分 variant 的直接写入不会生效，用导出结构回填，并重新导出核对。
            inlet["defineDirection"] = 1
            for field, unit, value in [(inlet["velocity"], 2304, speed), (outlet["staticP"], 3328, pressure)]:
                _qfa_require(field["type"] == 0 and field["unitType"] == unit, "不修改非恒定或非 SI 边界")
                field.update(const=[value], initValue=value)
            wall["slip"] = 0
            edit.write_text(json.dumps(doc, ensure_ascii=False, allow_nan=False), encoding="utf8")
            _qfa_cmd.ICmdImportCaseJson(str(edit))
            state.update(speed_m_s=speed, gauge_pa=pressure, next="save_project")
            _qfa_check_boundaries(_qfa_export_settings(), state)
        except Exception:
            _qfa_cmd.ICmdImportCaseJson(str(original))
            raise


def _qfa_controls(model, state, project):
    from qfxPyApi.qxmod import monitor, solverset
    from qfxPyApi.qxmod.numerics import momentumDiscreteOption
    solver = state["solver"]
    num = model.regionMng[0].numMethod
    num.discreteScheme.discreteFormat.momentum.convection = int(momentumDiscreteOption.momentumTypeEnum.FirstUpwind)
    _qfa_cmd.ICmdSetFluidNumMethod(state["region"], num)
    for i in range(len(model.monitorMng)):
        mon = model.monitorMng[i]
        if isinstance(mon, monitor.txMonitorResidual):
            lim = mon.criterion
            lim.flag = lim.continuityOn = lim.momentumOn = True
            lim.continuity = lim.momentum = solver["residual_limit"]
            _qfa_cmd.ICmdSetMonitorProperty(mon.name, mon)
    # 为后处理保留质量流量和面积平均静压，不将两个面流量相加作为压降。
    methods = monitor.txMonitorFaceMethod
    names = {model.monitorMng[i].name for i in range(len(model.monitorMng))}
    for role in ("inlet", "outlet"):
        patch = state["roles"][role]
        for label, method, key in (("mass", methods.MassFlowRate, "rho"), ("pressure", methods.AreaWeighted, "p")):
            name = label + "_" + role
            if name in names:
                continue
            mon = monitor.txMonitorBase.Create(monitor.txMonitorType.Face)
            mon.name, mon.regions = name, [model.regionMng[0].id]
            face = mon.faceDefinition
            face.ids = [model.boundaryMng.find(patch).id]
            mon.method, mon.precision = int(method), 10
            for v in mon.variable:
                v.state = int(v.innerName == key)
            _qfa_cmd.ICmdAddMonitor(mon)
    parallel = solverset.txMPIParallel()
    parallel.flagMPI = solver["cores"] > 1
    parallel.numCoreMPI = solver["cores"]
    _qfa_cmd.ICmdSetMPIParallel(parallel)
    it = model.solverSet.iteration
    it.iterations, it.autoSaveIteration = solver["max_iterations"], solver["save_interval"]
    it.folder, it.name = str(project.parent), project.stem
    _qfa_cmd.ICmdSetIterationControl(it)


def _qfa_verify_controls(model, doc, solver, project):
    it, mpi = model.solverSet.iteration, model.solverSet.mpiOption
    _qfa_require(it.iterations == solver["max_iterations"] and it.autoSaveIteration == solver["save_interval"]
                 and _qfa_path(it.folder, project.parent) and it.name == project.stem
                 and mpi.numCoreMPI == solver["cores"] and bool(mpi.flagMPI) == (solver["cores"] > 1),
                 "求解迭代、输出路径或并行核数回读不符")
    residual, = [m["criterion"] for m in doc["monitor"] if "criterion" in m and "continuity" in m["criterion"]]
    for k in ("continuity", "momentum"):
        _qfa_require(residual[k]["on"] and math.isclose(residual[k]["delta"], solver["residual_limit"]),
                     "残差阈值回读不符")


def _qfa_boundary_monitors(doc, state):
    """回读面号、统计方法和变量；仅记录真实监测定义，不预填质量流量。"""
    ids = {b["name"]: b["id"] for b in doc["region"][0]["bc"]}
    records = {}
    for role in ("inlet", "outlet"):
        surface = state["roles"][role]
        for label, method, key in (("mass", 6, "rho"), ("pressure", 0, "p")):
            name = label + "_" + role
            mon, = [m for m in doc["monitor"] if m["name"] == name]
            _qfa_require(mon["method"] == method and len(mon["surfaces"]) == 1 and
                         mon["surfaces"][0]["bc"] == ids[surface] and
                         any(v["state"] and v["innerName"] == key for v in mon["vars"]),
                         "监测面、方法或变量回读不匹配：" + name)
            records[name] = dict(boundary=surface, variable=key, method=method)
    return records


def _qfa_save(a, state, model, project):
    _qfa_check_boundaries(_qfa_export_settings(), state)
    _qfa_controls(model, state, project)
    doc = _qfa_export_settings()
    r = _qfa_check_boundaries(doc, state)
    _qfa_verify_controls(model, doc, state["solver"], project)
    # measurement 专指独立圆形检测面，已有边界上的监测器没有额外半径。
    monitors = _qfa_boundary_monitors(doc, state)
    _qfa_require(r["numericMethod"]["discreteAlgorithm"]["spatial"]["momentum"]["convection"] == 1,
                 "动量对流格式回读不符")
    # 清单以本机实际初始化温度与参考压力为准，不填未写入 GUI 的假设值。
    temp = r["initialize"]["global"]["publicData"]["temperature"]
    ref = r["operationCondition"]["pressure"]
    _qfa_require(temp["unit"] == 3072 and ref["unit"] == 3328 and temp["value"] > 0 and ref["value"] > 0,
                 "缺少正的 K 温度或 Pa 参考压力")
    physics = dict(density_kg_m3=state["density_kg_m3"], viscosity_Pa_s=state["viscosity_pa_s"],
                   temperature_K=temp["value"], reference_pressure_Pa=ref["value"],
                   energy=False, gravity=False, turbulence="Laminar", inlet_velocity=state["speed_m_s"],
                   outlet_gauge_pressure_Pa=state["gauge_pa"], wall="no-slip", momentum_scheme="FirstUpwind")
    z = a["zone"]
    names = [s["name"] for s in z["surfaces"]]
    mesh = dict(source_cgns="02_mesh/" + Path(a["input"]).name, sha256=a["digest"],
                cells=z["cells"], zone_cells={z["name"]: z["cells"]})
    if a.get("mesh_type"):
        mesh["artifact_type"] = a["mesh_type"]
    setup = dict(schema=1, naming_version=a["naming_version"], name=project.stem, model="steady_laminar", status="setup_only",
                 mesh=mesh, files={"QFlux": "03_project/" + project.name}, physics=physics,
                 solver=state["solver"], boundary_monitors=monitors, boundaries=names, boundary_zones={z["name"]: names},
                 roles=state["roles"], interfaces=[], counts={s["name"]: s["faces"] for s in z["surfaces"]},
                 bbox_m=[z["bbox"][::2], z["bbox"][1::2]])
    dest = project.with_suffix(".setup.json")
    save = _qfa_cmd.ICmdSaveCaseParameter()
    save.fileType = 1
    save.persistence = _qfa_cmd.ESaveCasePersistence.ProjectFile
    save.caseFile = str(project)
    _qfa_require(not os.path.lexists(str(project)) and not os.path.lexists(str(dest)), "目标已存在，拒绝覆盖")
    _qfa_cmd.ICmdSaveCase(save)
    _qfa_require(project.is_file() and project.stat().st_size > 0 and
                 _qfa_path(_qfa_runtime.getActiveModel().currentCase, project), "未确认原生工程保存成功")
    _qfa_publish(dest, setup, new=True)
    return dict(qfx=str(project), setup=str(dest), sha256=_qfa_hash(project), saved=True,
                expected=a["expected"], next="qflux_validate(input=已存 QFX,expected=原清单)，然后 qflux_precheck")


def _qfa_project(a):
    action = a["action"]
    draft, path = Path(a["draft"]), Path(a["qfx"])
    _qfa_require(_qfa_status()["state"] in ("idle", "succeeded"), "求解器非空闲，暂停写入")
    _qfa_require(not any(path.parent.glob("*.qfx")) and not any(path.parent.glob("*.setup.json"))
                 and not any(path.parent.glob("*.dat")) and not (path.parent / (path.stem + "_data")).exists(),
                 "仅允许新工程，目标目录已有工程、清单或求解数据")
    _qfa_require(_qfa_hash(Path(a["input"])) == a["digest"], "源 CGNS 在验收后发生变化")
    model = _qfa_runtime.getActiveModel()
    if action == "init_project":
        _qfa_require(not draft.exists(), "已有初始化草稿，请使用原 operation_id 读取回执")
        state = _qfa_init(a, model)
        # 只暂存模型按用户要求给出的后续参数，不在初始化步骤应用或标记为已验收。
        state["suggested"] = {k: a[k] for k in ("density_kg_m3", "viscosity_pa_s", "speed_m_s", "gauge_pa")
                              if k in a}
    else:
        state = _qfa_read(draft)
        _qfa_require(state["next"] == action, "请按顺序执行 " + state["next"])
        _qfa_require(state["pid"] == os.getpid() and len(model.regionMng) == 1
                     and state["region"] == model.regionMng[0].name
                     and all(state[k] == a[k] for k in ("input", "roles", "digest")),
                     "初始化窗口、区域或来源不匹配，未继续写入")
        _qfa_zone(model, a)
        if action == "set_material":
            _qfa_material(a, state)
        elif action == "convert_boundary":
            _qfa_convert(a, state, model)
        elif action == "save_project":
            return _qfa_save(a, state, model, path)
        else:
            raise ValueError("未知工程动作")
    _qfa_publish(draft, state, new=action == "init_project")
    required = {"set_material": ["density_kg_m3", "viscosity_pa_s"],
                "convert_boundary": ["speed_m_s", "gauge_pa"], "save_project": []}
    return dict(action=action, next=state["next"], required=["operation_id"] + required[state["next"]],
                saved=False, zone=a["zone"]["name"], cells=a["zone"]["cells"], solver=state["solver"],
                **{k: state[k] for k in ("density_kg_m3", "viscosity_pa_s", "speed_m_s", "gauge_pa") if k in state})
