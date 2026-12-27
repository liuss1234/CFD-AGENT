"""Build a new project inside the mission only, no external scripts or case defaults."""

import json
import os
from pathlib import Path

from qfxPyApi import qxcmd as cmd
from qfxPyApi.qxmod import (
    boundary,
    material,
    monitor,
    physics,
    region,
    runtime,
    solverset,
)

# The vendor wrapper does not own every nested property until SaveCase.
KEEP = []


def observe(model, name, patch, method, key):
    item = monitor.txMonitorBase.Create(monitor.txMonitorType.Face)
    item.name = name + "_" + patch
    item.regions = [model.regionMng[0].id]
    target = item.faceDefinition
    target.ids = [b.id for b in model.boundaryMng if b.name == patch]
    if len(target.ids) != 1:
        raise ValueError("monitor")
    item.method = int(method)
    item.precision = 10
    for field in item.variable:
        field.state = int(field.innerName == key)
    cmd.ICmdAddMonitor(item)
    KEEP.extend([target, item])


def air():
    gas = material.material.Create(material.materialTypeEnum.Gas)
    gas.name = "Air_steady"
    for k, v in [
        ("Density", 1.2),
        ("Viscosity", 1.8e-5),
        ("SpecialHeat", 1006.0),
        ("ThermalConduct", 0.0263),
    ]:
        prop = gas.getProperty(getattr(material.matPropertyBase, k))
        prop.method = 1
        prop.value.value = v
        KEEP.append(prop)
    cmd.ICmdAddProjectMaterial(gas)
    cmd.ICmdSetRegionMaterial("air", gas.name)
    KEEP.append(gas)


def create(root):
    intent = json.loads((root / "plan.json").read_text(encoding="utf-8"))["intent"]
    mesh = json.loads((root / "mesh.json").read_text())
    case = root / "prepared.qfx"
    if case.exists() or runtime.getActiveModel().currentCase:
        raise ValueError("busy")
    cmd.ICmdImportMesh([str(root / "grid.cgns")])
    model = runtime.getActiveModel()
    (zone,) = list(model.qxZoneMng)
    (domain,) = list(model.regionMng)
    faces = {
        zone.surface(i).name: zone.surface(i).count for i in range(zone.surfaceCount)
    }
    if (
        zone.cellCount != mesh["cells"]
        or zone.pointCount != mesh["nodes"]
        or faces != mesh["faces"]
    ):
        raise ValueError("mesh_roundtrip")
    cmd.ICmdSetRegionName(domain.id, "air")
    cmd.ICmdSetRegionZone("air", [zone.id])
    cmd.ICmdSetTimeMode(region.txSolverPatternESTType.Steady)
    laminar = physics.CTurbulenceModel.Create(
        physics.CTurbulenceModelTurbulenceMethod.Laminar
    )
    cmd.ICmdSetTurbulence("air", laminar)
    cmd.ICmdSetEnergy("air", False)
    KEEP.append(laminar)
    air()
    kind = boundary.CBConditionBaseBoundaryType
    for name in faces:
        create_bc = model.boundaryMng.find(name).create_condition
        if name == "inlet":
            bc = create_bc(kind.VelocityInlet)
            bc.pri.defineDirection = 1
        elif name == "outlet":
            bc = create_bc(kind.PressureOutlet)

        elif name == "symmetry":
            bc = create_bc(kind.SymmetricBoundary)
        elif name in ("Wall", "ground"):
            bc = create_bc(kind.Wall)
        else:
            raise ValueError("unknown_role")
        cmd.ICmdSetBoundaryCondition(name, bc)
        KEEP.append(bc)
    for patch in ("inlet", "outlet"):
        observe(model, "mass", patch, monitor.txMonitorFaceMethod.MassFlowRate, "rho")
        observe(model, "pressure", patch, monitor.txMonitorFaceMethod.AreaWeighted, "p")
    par = solverset.txMPIParallel()
    cores = int(os.environ["QAGENT_FLOW_CORES"])
    par.flagMPI = cores > 1
    par.numCoreMPI = cores
    cmd.ICmdSetMPIParallel(par)
    it = model.solverSet.iteration
    it.iterations = int(intent["steps"])
    it.autoSaveIteration = int(intent["steps"])
    it.folder = str(root)
    it.name = case.stem
    cmd.ICmdSetIterationControl(it)
    # pyQFlux offline does not reliably expose variant subobjects. Change constants
    # only in a freshly exported, vendor-built setup and independently reopen QFX.
    settings = root / "generated.json"
    cmd.ICmdExportCaseJson(str(settings))
    doc = json.loads(settings.read_text(encoding="utf-8-sig"))
    by_name = {
        b["name"]: b["publicData"]["momentum"]
        for b in doc["region"][0]["bc"]
        if b["name"] in ("inlet", "outlet")
    }
    for patch, key, v in [
        ("inlet", "velocity", intent["speed"]),
        ("outlet", "staticP", 0.0),
    ]:
        entry = by_name[patch][key]
        if (
            entry["type"] != 0
            or entry["unitType"] != {"velocity": 2304, "staticP": 3328}[key]
            or len(entry["const"]) != 1
        ):
            raise ValueError("not_constant")
        entry.update(const=[float(v)], initValue=float(v))
    updated = root / "applied.json"
    with updated.open("x", encoding="utf-8") as out:
        json.dump(doc, out, ensure_ascii=False, allow_nan=False)
    cmd.ICmdImportCaseJson(str(updated))
    save = cmd.ICmdSaveCaseParameter()
    save.fileType = 1
    save.persistence = cmd.ESaveCasePersistence.ProjectFile
    save.caseFile = str(case)
    cmd.ICmdSaveCase(save)
    if not case.is_file():
        raise ValueError("not_saved")


if __name__ == "__main__":
    create(Path(os.environ["QAGENT_FLOW_DIR"]))
    os._exit(0)
