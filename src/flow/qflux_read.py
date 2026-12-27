"""Built-in pyQFlux probe. Only open private copies; resave to a new isolated target before solving."""

import json
import math
import os
import re
from pathlib import Path


def require(condition, code):
    if not condition:
        raise ValueError(code)


def constant(obj):
    require(
        obj["type"] == 0
        and not obj.get("isReferenceParameter")
        and len(obj["const"]) == 1,
        "variable_property",
    )
    value = float(obj["const"][0])
    require(math.isfinite(value), "variable_property")
    return value


def contract(s, zones, surfaces, cores):
    """Map native types to canonical roles; names are evidence, never type hints."""
    require(
        not s["UDF"]["udfDll"] and not s["UDF"]["udfRecord"]["srcFile"], "external_code"
    )
    require(len(zones) == len(s["region"]) == 1, "regions")
    r, z = s["region"][0], zones[0]
    eq = r["solver"]
    op = r["operationCondition"]
    require(eq["time"] == 1, "transient")
    require(
        not eq["energy"]
        and eq["turbModel"]["type"] == 1
        and not op["gravity"]["on"]
        and not r["motion"]
        and r["type"] == 0,
        "physics",
    )
    require(z["cells"] > 0 and z["nodes"] > 0 and r["zone"] == [z["id"]], "mesh")
    (material,) = [m for m in s["material"] if m["id"] == r["material"]]
    props = {
        "density_kg_m3": constant(material["density"]),
        "viscosity_Pa_s": constant(material["viscosity"]),
        "temperature_K": r["initialize"]["global"]["publicData"]["temperature"][
            "value"
        ],
        "reference_pressure_Pa": op["pressure"]["value"],
        "energy": False,
        "gravity": False,
        "turbulence": "Laminar",
    }
    bc = {b["name"]: b.get("publicData", {}).get("momentum", {}) for b in r["bc"]}
    require(
        len(bc) == len(r["bc"]) == len(surfaces) == len(z["faces"])
        and set(bc) == set(z["faces"]) == {f[0] for f in surfaces},
        "boundary",
    )
    roles = {"inlet": [], "outlet": [], "Wall": []}
    symmetry = []
    for name, zone, kind in surfaces:
        require(zone == z["id"] and z["faces"][name] > 0, "boundary")
        data = bc[name]
        if kind == "CBCVeloInlet" and data["defineDirection"] == 1:
            props["inlet_velocity"] = constant(data["velocity"])
            roles["inlet"].append(name)
        elif kind == "CBCPressOutlet":
            props["outlet_gauge_pressure_Pa"] = constant(data["staticP"])
            roles["outlet"].append(name)
        elif kind == "CBCWall" and not data["moving"]["on"] and data["slip"] == 0:
            roles["Wall"].append(name)
        elif kind == "CBCSymmetricBoundary":
            symmetry.append(name)
        else:
            raise ValueError("boundary")
    require(
        len(roles["inlet"]) == len(roles["outlet"]) == 1 and roles["Wall"], "boundary"
    )
    roles["Wall"].sort()
    n = s["couplingSolver"]["steady"]["iters"]
    require(type(n) is int and 1 <= n <= 10000 and 1 <= cores <= 8, "budget")
    return {
        "schema": 1,
        "model": "steady_laminar",
        "naming_version": "v0.1.59",
        "physics": props,
        "mesh": {"cells": z["cells"], "zone_cells": {z["name"]: z["cells"]}},
        "native_zone": z,
        "native_roles": roles,
        "native_symmetry": sorted(symmetry),
        "boundaries": list(roles),
        "files": {"QFlux": "03_project/model.qfx"},
        "interfaces": [],
        "solver": {"cores": cores, "max_iterations": n},
    }


def isolate(cmd, model, doc, dest):
    # Opening a copied QFX rebases the displayed folder, not persisted monitor
    # targets. Only the vendor's Save As updates all runtimeFile attributes.
    require(not dest.exists() and dest.parent.resolve() == dest.parent, "routes")
    require(not model.currentResult, "routes")
    labels = [r["name"] for r in doc["region"]] + [m["name"] for m in doc["monitor"]]
    require(all(re.fullmatch(r"[A-Za-z0-9_-]{1,96}", n) for n in labels), "routes")
    it = model.solverSet.iteration
    it.folder, it.name = str(dest.parent), dest.stem
    cmd.ICmdSetIterationControl(it)
    save = cmd.ICmdSaveCaseParameter()
    save.fileType = 1
    save.persistence = cmd.ESaveCasePersistence.ProjectFile
    save.caseFile = str(dest)
    cmd.ICmdSaveCase(save)
    require(dest.is_file() and Path(model.currentCase).resolve() == dest, "routes")


def read_copy(root):
    from qfxPyApi import qxcmd as cmd
    from qfxPyApi.qxmod import runtime

    require(not str(runtime.getActiveModel().currentCase), "busy")
    project = root / "model.qfx"
    op = cmd.ICmdOpenCaseParameter()
    op.caseFile, op.onlyLoadCase = str(project), False
    cmd.ICmdOpenCase(op)
    m = runtime.getActiveModel()
    require(Path(m.currentCase).resolve() == project.resolve(), "project")
    settings = root / "settings.json"
    cmd.ICmdExportCaseJson(str(settings))
    zones = []
    for z in m.qxZoneMng:
        faces = {z.surface(i).name: z.surface(i).count for i in range(z.surfaceCount)}
        require(len(faces) == z.surfaceCount, "boundary")
        zones.append(
            {
                "id": z.id,
                "name": z.name,
                "cells": z.cellCount,
                "nodes": z.pointCount,
                "faces": faces,
            }
        )
    surfaces = [(b.name, b.zoneId, type(b.bCondition).__name__) for b in m.boundaryMng]
    doc = json.loads(settings.read_text(encoding="utf-8-sig"))
    setup = contract(
        doc,
        zones,
        surfaces,
        int(os.environ["QAGENT_FLOW_CORES"]),
    )
    result = {"setup": setup}
    if root.name == "prepare":
        isolate(cmd, m, doc, root.parents[2] / "03_project" / "model.qfx")
    elif root.name == "reopen":
        field = root / "result.dat"
        load = cmd.ICmdOpenDataParameter()
        load.dataFile = str(field)
        cmd.ICmdOpenData(load)
        m = runtime.getActiveModel()
        require(Path(m.currentResult).resolve() == field.resolve(), "field")
        sm = m.scalarMng
        names = {sm[i].fieldName: sm[i] for i in range(len(sm))}
        ranges = {}
        for key in ["p", "U.x", "U.y", "U.z", "U.mag"]:
            require(key in names, "field")
            pair = list(sm.GetScalarCellRange(names[key], True))
            require(
                len(pair) == 2 and all(map(math.isfinite, pair)) and pair[0] <= pair[1],
                "field",
            )
            ranges[key] = pair
        result["ranges"] = ranges
    return result


def main():
    root = Path(os.environ["QAGENT_FLOW_DIR"])
    try:
        result = read_copy(root)
    except ValueError as exc:
        result = {"issue": str(exc)[:40]}
    except Exception:  # noqa: BLE001 - redact vendor exceptions at the process boundary
        result = {"issue": "native_read"}
    with (root / "probe.json").open("x", encoding="utf-8") as f:
        json.dump(result, f, allow_nan=False, sort_keys=True)
    os._exit(1 if "issue" in result else 0)


if __name__ == "__main__":
    main()
