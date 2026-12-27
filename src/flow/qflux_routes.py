"""Read the persisted HDF5 routes. The vendor's JSON export masks runtimeFile."""

import hashlib
import json
import re
import sys
from pathlib import Path


def require(condition):
    if not condition:
        raise ValueError("unsafe native output route")


def monitor_count(doc, project):
    save = doc["couplingSolver"]["save"]
    require(Path(save["path"]) == project.parent and save["name"] == project.stem)
    require(not save["csr"]["csrExport"] and save["dataRestart"]["type"] == 0)
    monitors = doc["monitor"]
    require(1 <= len(monitors) <= 512)
    target = project.parent / "model_data" / "monitor"
    seen = set()
    residuals = 0
    for monitor in monitors:
        # Never stat or follow a path supplied by an untrusted receipt.
        path = Path(monitor["runtimeFile"])
        require(path.is_absolute() and path.parent == target)
        require(re.fullmatch(r"[A-Za-z0-9_-]+-[A-Za-z0-9_-]+\.dat", path.name))
        name = path.name.lower()
        require(name not in seen)
        seen.add(name)
        if monitor["type"] == 1 and monitor["on"]:
            require(name.endswith("-residual.dat"))
            residuals += 1
    require(residuals == 1)
    return len(seen)


def document(project):
    import h5py

    with h5py.File(project, "r") as h:
        node = h
        for name in ("cases", "case-01.json"):
            require(isinstance(node.get(name, getlink=True), h5py.HardLink))
            node = node[name]
            if name == "cases":
                require([k for k in node if k.startswith("case-")] == ["case-01.json"])
        raw = node.attrs["context"]
        require(isinstance(raw, (str, bytes)) and len(raw) <= 16 * 1024 * 1024)
        return json.loads(raw)


def digest(path):
    with path.open("rb") as f:
        return hashlib.file_digest(f, "sha256").hexdigest()


def verify(root):
    project = root / "03_project" / "model.qfx"
    folder = root / "00_agent" / "flow"
    before = digest(project)
    count = monitor_count(document(project), project)
    require(digest(project) == before)
    proof = {
        "schema": 1,
        "source": digest(folder / "prepare" / "model.qfx"),
        "execution": before,
        "monitors": count,
    }
    with (folder / "routing.json").open("x", encoding="utf-8") as out:
        json.dump(proof, out)


if __name__ == "__main__":
    verify(Path(sys.argv[1]))
