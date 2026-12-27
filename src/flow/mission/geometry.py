"""Read a private STEP, inventory plausible ports, then execute a bounded mesh recipe.
No case names, scripts, paths or face IDs are supplied by the language model.
"""

import json
import math
import runpy
import sys
from pathlib import Path

import gmsh
import numpy as np

M = gmsh.model
OCC = M.occ
BOUNDARIES = {"inlet": 9, "outlet": 13, "Wall": 20, "ground": 20, "symmetry": 16}


class GateError(ValueError):
    """Only our own constant fault identifiers cross the reader boundary."""


def require(ok, msg):
    if not ok:
        raise GateError(msg)


def ports(box, faces):
    eps = 1e-6 * np.max(box[1] - box[0])
    result = {}
    for a, axis in enumerate("xyz"):
        for i, sign in enumerate("-+"):
            tags = [
                tag
                for tag, bounds in faces.items()
                if np.max(abs(bounds[:, a] - box[i, a])) <= eps
                and M.getType(2, tag) == "Plane"
            ]
            if len(tags) == 1:
                result[sign + axis] = tags[0]
    return result


def annular_gaps(solid, faces, eps):
    """Concentric full cylinders aligned with a principal axis, not just similar boxes.

    Check circle witnesses on both trimmed faces and fluid between them. A hollow
    insert or a disconnected pair of coaxial bores is not a flow clearance.
    """
    cylinders = [(t, b) for t, b in faces.items() if M.getType(2, t) == "Cylinder"]
    for a in range(3):
        u, v = [d for d in range(3) if d != a]
        for i, b in cylinders:
            r = np.ptp(b[:, u]) / 2
            for j, c in cylinders:
                R = np.ptp(c[:, u]) / 2
                if R - r <= eps or R - r >= r:
                    continue
                if any(
                    abs(np.ptp(box[:, u]) - np.ptp(box[:, v])) > eps for box in (b, c)
                ):
                    continue
                lo, hi = max(b[0, a], c[0, a]), min(b[1, a], c[1, a])
                mid = b.mean(axis=0)
                if (
                    hi - lo <= eps
                    or np.linalg.norm((mid - c.mean(axis=0))[[u, v]]) > eps
                ):
                    continue
                mid[a] = (lo + hi) / 2
                rays = [sign * np.eye(3)[d] for d in (u, v) for sign in (-1, 1)]
                if all(
                    all(
                        np.linalg.norm(
                            M.getClosestPoint(2, t, mid + ray * radius)[0]
                            - (mid + ray * radius)
                        )
                        < eps
                        for t, radius in ((i, r), (j, R))
                    )
                    and all(
                        M.isInside(3, solid, mid + ray * (r + (R - r) * f))
                        for f in (0.1, 0.5, 0.9)
                    )
                    for ray in rays
                ):
                    yield R - r, min((i, j), key=lambda t: OCC.getMass(2, t))


def clearance(solid, planes, box, faces=None):
    """Parallel planes must overlap in projection AND enclose fluid, not a fin or a body."""
    eps = 1e-6 * np.max(box[1] - box[0])
    candidates = list(annular_gaps(solid, faces or {}, eps))
    for a in range(3):
        flat = {k: b for k, b in planes.items() if np.ptp(b[:, a]) < eps}
        for i, b in flat.items():
            for j, c in flat.items():
                gap = c[0, a] - b[0, a]
                if not eps < gap < np.min(box[1] - box[0]) * 0.8:
                    continue
                lo, hi = np.maximum(b[0], c[0]), np.minimum(b[1], c[1])
                if min(np.delete(hi - lo, a)) <= eps:
                    continue
                center = (lo + hi) * 0.5
                if not M.isInside(3, solid, center):
                    continue
                # Trimmed planes need a second test: bbox overlap is not enough.
                if all(
                    np.linalg.norm(M.getClosestPoint(2, t, center)[0] - center)
                    <= gap / 2 + eps
                    for t in (i, j)
                ):
                    candidates.append(
                        (gap, min((i, j), key=lambda k: OCC.getMass(2, k)))
                    )
    if not candidates:
        return None, []
    gap = min(candidates)[0]
    return round(gap, 6), sorted({int(t) for d, t in candidates if d < 1.15 * gap})


def survey(step):
    OCC.importShapes(str(step))
    OCC.synchronize()
    solids = M.getEntities(3)
    require(len(solids) == 1, "single_fluid_only")
    solid = solids[0][1]
    box = np.array(OCC.getBoundingBox(3, solid)).reshape(2, 3)
    spans = box[1] - box[0]
    require(
        min(spans) > 0.05 and max(spans) < 1e5 and max(spans) / min(spans) < 100,
        "check_units",
    )
    items = M.getEntities(2)
    require(
        4 <= len(items) <= 128
        and set(items) == set(M.getBoundary(solids, oriented=False)),
        "ambiguous_faces",
    )
    faces = {
        tag: np.array(OCC.getBoundingBox(2, tag)).reshape(2, 3) for _, tag in items
    }
    flat = {t: b for t, b in faces.items() if M.getType(2, t) == "Plane"}
    sides = ports(box, flat)
    shells = len(OCC.getSurfaceLoops(solid)[0])
    axes = [a for a in "xyz" if "-" + a in sides and "+" + a in sides]
    require(axes and 1 <= shells <= 8, "ports_or_shells")
    gap, targets = clearance(solid, flat, box, faces)
    volume = OCC.getMass(3, solid)
    require(volume > 0 and math.isfinite(volume), "volume")
    h = round(min(spans) / 4, 6)
    return {
        "axes": axes,
        "ports": sides,
        "faces": sorted(faces),
        "shells": shells,
        "bbox_mm": box.tolist(),
        "volume_mm3": volume,
        "coarse_mm": h,
        "clearance_mm": gap,
        "targets": targets,
        "gap_risk": bool(gap and gap / h < 2.5),
        "curved": len(flat) < len(faces),
    }


def groups(facts, plan):
    direction = plan["direction"]
    axis = direction[1]
    s = facts["ports"]
    a, b = s["-" + axis], s["+" + axis]
    if direction[0] == "-":
        a, b = b, a
    roles = {"inlet": [a], "outlet": [b]}
    if plan["domain"] == "external":
        require(
            axis != "z" and facts["shells"] > 1 and len(s) == 6, "external_envelope"
        )
        roles["ground"] = [s["-z"]]
        roles["symmetry"] = [v for k, v in s.items() if k[1] != axis and k != "-z"]
    elif plan["domain"] == "planar":
        require(axis != "z" and facts["shells"] == 1, "span")
        roles["symmetry"] = [s["-z"], s["+z"]]
    else:
        require(plan["domain"] == "internal" and facts["shells"] == 1, "domain")
    used = [tag for tags in roles.values() for tag in tags]
    roles["Wall"] = sorted(set(facts["faces"]) - set(used))
    require(roles["Wall"] and len(used) == len(set(used)), "coverage")
    return roles


def size(facts, recipe):
    h = facts["coarse_mm"]
    near = h
    if recipe in ("local_refine", "global_refine"):
        near = min(h, facts["clearance_mm"] / 3)
        if recipe == "global_refine":
            h = near
    elif recipe == "curve_refine":
        require(facts["curved"] and not facts["gap_risk"], "curve_recipe")
        h *= 0.5
        near = h * 0.5
    else:
        require(recipe == "baseline", "recipe")
    require(
        not facts["gap_risk"] or facts["clearance_mm"] / near >= 2.5, "gap_unresolved"
    )
    # Coarse estimate before meshing; a separate exact bound is checked afterwards.
    require(
        7 * facts["volume_mm3"] / h**3 < 180000 and h / near <= 24 and near > 0,
        "mesh_budget",
    )
    return h, near


def generate(facts, roles, recipe):
    h, near = size(facts, recipe)
    for key, value in [
        ("MeshSizeMin", near),
        ("MeshSizeMax", h),
        ("MeshSizeExtendFromBoundary", 0),
        ("MeshSizeFromPoints", 0),
        ("MeshSizeFromCurvature", 32),
        ("ElementOrder", 1),
        ("Optimize", 1),
    ]:
        gmsh.option.setNumber("Mesh." + key, value)
    if near < h and facts["targets"]:
        f = M.mesh.field
        d = f.add("Distance")
        f.setNumbers(d, "FacesList", facts["targets"])
        f.setNumber(d, "Sampling", 50)
        t = f.add("Threshold")
        for k, v in [
            ("InField", d),
            ("SizeMin", near),
            ("SizeMax", h),
            ("DistMin", near * 1.6),
            ("DistMax", h * 1.25 + near),
        ]:
            f.setNumber(t, k, v)
        f.setAsBackgroundMesh(t)
    for name, tags in roles.items():
        M.addPhysicalGroup(2, tags, name=name)
    M.addPhysicalGroup(3, [M.getEntities(3)[0][1]], name="fluid")
    M.mesh.generate(3)
    return h, near


def connectivity(roles):
    node, xyz, _ = M.mesh.getNodes()
    order = np.argsort(node)
    pts = xyz.reshape(-1, 3)[order] * 0.001
    keys = node[order]

    def elements(dim, t, kind, width):
        types, ids, conn = M.mesh.getElements(dim, t)
        require(list(types) == [kind] and len(ids[0]) > 0, "element_type")
        idx = np.searchsorted(keys, conn[0])
        require(np.array_equal(keys[idx], conn[0]), "unknown_node")
        return idx.reshape(-1, width), ids[0]

    cells, ids = elements(3, -1, 4, 4)
    require(0 < len(ids) <= 180000, "cell_budget")
    quality = M.mesh.getElementQualities(ids, "minSICN")
    det = np.linalg.det(pts[cells[:, 1:]] - pts[cells[:, :1]])
    require(
        np.isfinite(det).all() and np.min(det) > 0 and np.min(quality) > 0,
        "invalid_tetra",
    )
    # Orient boundary triangles from the adjacent positive tetra, not STEP face orientation.
    faces = cells[:, [[1, 2, 3], [0, 3, 2], [0, 1, 3], [0, 2, 1]]].reshape(-1, 3)

    def packed(tri):
        a, b, c = np.sort(tri, axis=1).astype(np.int64).T
        return (a * len(pts) + b) * len(pts) + c

    k, idx, counts = np.unique(packed(faces), return_index=True, return_counts=True)
    require(counts.max() <= 2, "nonmanifold")
    outer = k[counts == 1]
    skin = faces[idx[counts == 1]]
    patches = {}
    for name, tags in roles.items():
        triangles = np.vstack([elements(2, t, 2, 3)[0] for t in tags])
        ids = packed(triangles)
        loc = np.searchsorted(outer, ids)
        require(np.array_equal(outer[loc], ids), "not_on_skin")
        patches[name] = skin[loc] + 1
    require(
        np.array_equal(np.sort(packed(np.vstack(list(patches.values())) - 1)), outer),
        "boundary_coverage",
    )
    return pts, cells + 1, patches, float(np.sum(det) / 6), float(np.min(quality))


def mesh(root, facts, plan, recipe, lib):
    roles = groups(facts, plan)
    h, near = generate(facts, roles, recipe)
    points, cells, patches, vol, q = connectivity(roles)
    relative = abs(vol * 1e9 / facts["volume_mm3"] - 1)
    if relative > 0.025:
        with (root / ("rejected-" + recipe + ".json")).open("x") as out:
            json.dump(
                {
                    "issue": "volume_mismatch",
                    "volume_relative_error": relative,
                    "cells": len(cells),
                    "recipe": recipe,
                },
                out,
                allow_nan=False,
            )
        return None
    edges = []
    for face in facts["targets"]:
        tags, _, _ = M.mesh.getNodes(2, face, includeBoundary=True)
        require(len(tags) >= 3, "missing_feature")
        coords = M.mesh.getElements(2, face)[2][0].reshape(-1, 3)
        # Physical triangles on the selected clearance faces, not requested mesh sizes.
        labels, xyz, _ = M.mesh.getNodes()
        order = np.argsort(labels)
        p = xyz.reshape(-1, 3)[order[np.searchsorted(labels[order], coords)]]
        edges.extend(np.linalg.norm(p - np.roll(p, 1, axis=1), axis=2).ravel())
    observed = float(np.median(edges)) if edges else None
    require(
        not facts["gap_risk"] or facts["clearance_mm"] / observed >= 2,
        "resolution_unverified",
    )
    tri = points[patches["inlet"] - 1]
    area = float(
        np.linalg.norm(
            np.cross(tri[:, 1] - tri[:, 0], tri[:, 2] - tri[:, 0]), axis=1
        ).sum()
        / 2
    )
    require(math.isfinite(area) and area > 0, "invalid_inlet")
    writer = runpy.run_path(str(root / "writer.py"))
    args = (root / "grid.cgns", "fluid", points, cells, patches)
    writer["write_cgns"](args[0], lib, *args[1:], kinds=(10, 5), bc_types=BOUNDARIES)
    writer["verify"](*args, kinds=(10, 5))
    return {
        "units": "m",
        "cells": len(cells),
        "nodes": len(points),
        "volume_m3": vol,
        "inlet_area_m2": area,
        "volume_relative_error": relative,
        "min_sicn": q,
        "faces": {k: len(v) for k, v in patches.items()},
        "groups": roles,
        "global_mm": h,
        "local_mm": near,
        "feature_median_edge_mm": observed,
        "recipe": recipe,
    }


def main():
    root = Path(__file__).resolve().parent
    phase = sys.argv[1]
    gmsh.initialize([], readConfigFiles=False)
    try:
        gmsh.option.setNumber("General.Terminal", 0)
        gmsh.option.setNumber("General.NumThreads", 1)
        gmsh.option.setString("Geometry.OCCTargetUnit", "MM")
        facts = survey(root / "source.step")
        if phase == "survey":
            value = facts
        elif phase == "mesh":
            require(
                facts == json.loads((root / "survey.json").read_text()), "changed_cad"
            )
            task = json.loads((root / sys.argv[3]).read_text(encoding="utf-8"))
            value = mesh(root, facts, task["intent"], task["recipe"], Path(sys.argv[2]))
        else:
            raise ValueError("unknown_action")
        if value is None:
            return
        with (root / (phase + ".json")).open("x") as out:
            json.dump(value, out, allow_nan=False)
    except GateError as error:
        with (root / "geometry-issue.json").open("x") as out:
            json.dump({"stage": phase, "issue": str(error)}, out)
        raise
    finally:
        gmsh.finalize()


if __name__ == "__main__":
    main()
