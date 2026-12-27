"""Derive a solver-neutral SI contract. Local04 only certifies the frozen AxialFan pair."""

import hashlib
import json

import h5py
from mesh import require

AUDIT = "5971b699d6ec07101df944f4349383178e97c38370b349d51d25a04189af2aa4"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def read(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def write(path, obj):
    with path.open("x", encoding="utf-8") as stream:
        json.dump(obj, stream, ensure_ascii=False, indent=2, allow_nan=False)


def reference(root):
    audit = root / "04_results/fan-audit.json"
    require(digest(audit) == AUDIT, "QFLUX_AUDIT: not the verified Local03 AxialFan reference")
    baseline = read(audit)
    hashes = baseline["hashes"]
    project = root / "03_project"
    source = project / "verified/AxialFan.qfx"
    job = project / "qflux_runs/job-fan03"
    state = read(job / "state.json")
    require(
        state["state"] == "finished"
        and state["exit"] == 0
        and state["iteration"] == baseline["final"]["n"] == 153,
        "QFLUX_RUN: incomplete job",
    )
    files = {
        source: hashes["input"],
        job / "AxialFan.qfx": hashes["project"],
        job / "AxialFan-00153.dat": hashes["field"],
        job / "fan-policy.json": hashes["policy"],
    }
    for key, value in hashes["monitors"].items():
        files[job / f"region-00-{key}.dat"] = value
    for path, expected in files.items():
        require(
            path.resolve().is_relative_to(root) and digest(path) == expected,
            "QFLUX_DRIFT: " + path.name,
        )
    return source, baseline, read(job / "fan-policy.json")


def describe(source):
    with h5py.File(source, "r") as h:
        meta = json.loads(h["meshes/mesh-01.json"].attrs["context"])
        case = json.loads(h["cases/case-01.json"].attrs["context"])
    (region,) = case["region"]
    (motion,) = region["motion"]
    (body,) = motion["rigidBodySystem"]["rigidBody"]
    spin = body["custom"]["rotate"]["axisAngleVelocity"]
    (fluid,) = [m for m in case["material"] if m["id"] == region["material"]]
    zones = {z["id"]: z["name"] for z in meta["zone"]}
    (rotor,) = motion["meshMotion"]["zone"]
    patches = {b["id"]: b for b in region["bc"]}
    names = {i: b["name"] for i, b in patches.items()}
    require(
        len(patches) == len(meta["bc"]) == len(set(names.values())) == 20
        and all(
            (b["name"], b["zone"]) == (names[b["id"]], patches[b["id"]]["zone"]) for b in meta["bc"]
        ),
        "PATCH_MAP",
    )
    walls = {}
    for b in patches.values():
        if b["type"] == 1:
            mom = b["publicData"]["momentum"]
            require(not mom["moving"]["on"] and not mom["slip"], "MOVING_OR_SLIP_WALL")
            walls[b["name"]] = ["LAB_FRAME", "REGION_FRAME"][mom["referenceSystem"]]
    links = [[names[x["sideA"][0]], names[x["sideB"][0]]] for x in case["interfaceGroup"]]
    (inlet,) = [b for b in patches.values() if b["type"] == 5]
    (outlet,) = [b for b in patches.values() if b["type"] == 3]
    mi, mo = [b["publicData"]["momentum"] for b in (inlet, outlet)]
    t = mi["turbulence"]
    require(
        mo["outFlow"] and mo["flowType"] == 1 and t == mo["turbulence"] and t["method"] == 0,
        "FLOW_OR_TURBULENCE",
    )
    initial = region["initialize"]["global"]["publicData"]
    (moment,) = [m for m in case["monitor"] if m["name"] == "Mz" and m["on"]]
    return {
        "schema": "axial_fan_si_v1",
        "source_sha256": digest(source),
        "mesh": meta,
        "density": fluid["density"]["const"][0],
        "viscosity": fluid["viscosity"]["const"][0],
        "p_ref": region["operationCondition"]["pressure"]["value"],
        "rotor": zones[rotor],
        "omega": spin["velocity"]["const"][0],
        "axis": spin["axis"],
        "origin": body["custom"]["massCenter"]["value"],
        "walls": walls,
        "interfaces": links,
        "inlet": inlet["name"],
        "total_pa": mi["totalP"]["const"][0],
        "outlet": outlet["name"],
        "fixed_m3_s": mo["volumeRate"]["const"][0],
        "intensity": t["intensity"]["const"][0] / 100,
        "viscosity_ratio": t["ratio"]["const"][0],
        "k": initial["k"]["value"],
        "epsilon": initial["epsilon"]["value"],
        "moment_walls": [names[i] for i in moment["ids"]],
        "moment_origin": moment["center"]["value"],
        "moment_axis": [0, 0, 1],
        "pressure": "area-average total, outlet minus inlet",
        "model": "steady MRF, Realizable k-epsilon",
        "qflux_rans": region["solver"]["turbModel"]["RANS"],
        "qflux_spatial": region["numericMethod"]["discreteAlgorithm"]["spatial"],
        "star_wall": "two-layer all y+",
        "star_outlet": "negative inlet mass flow, boundary normal",
    }


def render(text, d):
    import re

    require(
        d["axis"] == [0, 0, -1]
        and d["origin"] == d["moment_origin"] == [0, 0, 0]
        and d["omega"] > 0
        and d["fixed_m3_s"] > 0,
        "FRAME_OR_FLOW",
    )
    require(
        all(
            re.fullmatch("[A-Za-z][A-Za-z0-9_]*", x["name"])
            for x in d["mesh"]["bc"] + d["mesh"]["zone"]
        ),
        "INVALID_NAME",
    )
    checks = ['check(sim.getRegionManager().getRegions().size()==3,"REGIONS");']
    frames = []
    for z in d["mesh"]["zone"]:
        var = "z" + str(z["id"])
        checks += [
            f'Region {var} = sim.getRegionManager().getRegion("{z["name"]}");',
            f"count.getParts().setObjects({var});",
            f'check(count.getReportMonitorValue()=={z["cell"]},"CELL_COUNT_{var}");',
        ]
        for b in d["mesh"]["bc"]:
            if b["zone"] != z["id"]:
                continue
            n = b["name"]
            checks.append(f'check(patch("{n}").getRegion().equals({var}),"PATCH_{n}");')
            if n in d["walls"] and z["name"] == d["rotor"]:
                frames.append(
                    f'patch("{n}").getConditions().get(WallReferenceFrameOption.class).setSelected(ReferenceFrameOption.Type.{d["walls"][n]});'
                )
    text = text.replace("// ZONE_CHECKS", "\n        ".join(checks)).replace(
        "// FRAME_CHECKS", "\n        ".join(frames)
    )
    values = dict(
        d,
        axis=",".join(map(str, d["axis"])),
        pairs=",".join('{"' + a + '","' + b + '"}' for a, b in d["interfaces"]),
        moment=",".join(f'patch("{n}")' for n in d["moment_walls"]),
    )
    return re.sub(r"@(\w+)@", lambda m: str(values[m[1]]), text)
