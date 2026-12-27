"""Lossless volume topology bridge: QFX native SI zones -> Fluent legacy ASCII (17 digits; STAR 2510 mixed-face reader)."""

import json
import re

import h5py
import numpy as np


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def export(source, target):
    with h5py.File(source, "r") as h, target.open("xb") as out:
        mesh = h["meshes/mesh-01.json"]
        meta = json.loads(mesh.attrs["context"])
        zones = meta["zone"]
        names = []

        def line(text):
            out.write((text + "\n").encode("ascii"))

        def name(kind, label):
            require(re.fullmatch("[A-Za-z][A-Za-z0-9_]*", label), "unsafe mesh label")
            names.append((kind, label))
            return len(names) + 1

        def count(key):
            return sum(z[key] for z in zones)

        line("(2 3)")
        line(f'(10 (0 1 {count("point"):x} 0 3))')
        line(f'(12 (0 1 {count("cell"):x} 0))')
        line(f'(13 (0 1 {count("face"):x} 0))')
        line(f'(10 (1 1 {count("point"):x} 1 3)(')
        for z in zones:
            points = mesh[f'zones/{z["id"]}/points'][:]
            require(points.size == 3 * z["point"] and np.isfinite(points).all(), "invalid coordinates")
            np.savetxt(out, points.reshape(-1, 3), "%.17g")
            del points
        line("\n))")
        cell = 1
        for z in zones:
            uid = name("fluid", z["name"])
            line(f'(12 ({uid:x} {cell:x} {cell+z["cell"]-1:x} 1 7))')
            cell += z["cell"]

        def faces(kind, label, a, b, block):
            face, cell, node, start, idx, left, right = block
            uid = name(kind, label)
            interior = kind == "interior"
            line(f"(13 ({uid:x} {face+a:x} {face+b-1:x} {2 if interior else 3} 0)(")
            for i in range(a, b, 150000):
                end = min(i + 150000, b)
                p = start[i : end + 1] - start[i]
                size = np.diff(p)
                offsets = p + 3 * np.arange(len(p))
                buf = np.empty(offsets[-1], dtype="<i4")
                buf[offsets[:-1]] = size
                buf[offsets[1:] - 2] = left[i:end] + cell
                buf[offsets[1:] - 1] = right[i:end] + cell if interior else 0
                # QFX face loops point out of the left cell, Fluent into c0.
                pos = np.arange(p[-1])
                buf[pos + np.repeat(1 + 3 * np.arange(end - i), size)] = (
                    node + idx[start[i] + np.repeat(p[1:] + p[:-1] - 1, size) - pos]
                )
                out.write((" ".join(map("{:x}".format, buf.tolist())) + "\n").encode("ascii"))
            line("\n))")

        cell = node = face = 1
        for z in zones:
            g = mesh[f'zones/{z["id"]}']
            start = g["faceStart"][:].astype("i8")
            idx = g["faceIndex"][:]
            left, right = g["faceLeft"][:], g["faceRight"][:]
            require(
                len(start) == z["face"] + 1
                and start[0] == 0
                and start[-1] == len(idx)
                and len(left) == z["face"]
                and len(right) == z["innerFace"]
                and max(left.max(), right.max()) < z["cell"]
                and idx.max() < z["point"]
                and np.diff(start).min() >= 3,
                "invalid connectivity",
            )

            block = face, cell, node, start, idx, left, right
            cursor = z["innerFace"]
            faces("interior", "Interior_" + z["name"], 0, cursor, block)
            for patch in sorted(
                (x for x in meta["bc"] if x["zone"] == z["id"]), key=lambda x: x["start"]
            ):
                require(cursor == patch["start"] and patch["count"] > 0, "boundary coverage")
                faces("wall", patch["name"], cursor, cursor + patch["count"], block)
                cursor += patch["count"]
            require(cursor == z["face"], "missing face zone")
            cell += z["cell"]
            face += z["face"]
            node += z["point"]
        for uid, (kind, label) in enumerate(names, 2):
            line(f"(45 ({uid} {kind} {label})())")
        return meta
