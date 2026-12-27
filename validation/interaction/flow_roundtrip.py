"""Opt-in integration: one fresh local run, negative controls and derived-file recovery.

Requires a trusted, self-contained native input. Never loads a model or submits a
second solve. Only the derived projections in this test's new directory are perturbed.
"""

import argparse
import hashlib
import json
import os
import subprocess
import time
from pathlib import Path


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check(args):
    if not __debug__ or not args.authorize_local:
        raise RuntimeError("Requires assertions and --authorize-local")
    exe = args.exe.resolve(strict=True)
    src = args.input.resolve(strict=True)
    install = args.install.resolve(strict=True)
    scratch = args.scratch.absolute()
    assert (
        scratch.parent.resolve(strict=True) == scratch.parent and not scratch.exists()
    )
    assert not scratch.is_symlink() and not scratch.is_relative_to(src)
    scratch.mkdir()
    root = scratch / "case"
    project = root / "03_project"
    report = root / "04_results/report.json"
    evidence = root / "00_agent/flow/verified.json"
    flags = subprocess.CREATE_NO_WINDOW if os.name == "nt" else 0
    records = []

    def invoke(label, *argv, rc=0):
        start = time.monotonic()
        p = subprocess.Popen(
            [exe, "--flow", *map(str, argv)],
            stdin=subprocess.DEVNULL,
            cwd=scratch,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            creationflags=flags,
        )
        print(label, p.pid, flush=True)
        raw, _ = p.communicate()
        (scratch / (label + ".json")).write_bytes(raw)
        v = json.loads(raw)
        print(
            p.returncode,
            v["workflow_state"],
            v["action"],
            round(time.monotonic() - start, 2),
            flush=True,
        )
        assert p.returncode == rc, (label, v.get("error"), v.get("next"))
        assert v["auto_resubmit"] is False and v["convergence_verified"] is False
        records.append(label)
        return v

    plan = invoke("plan", "inspect", src)
    assert (
        plan["workflow_state"] == "ready"
        and plan["read_only"]
        and plan["solver"] == args.solver
    )
    original = Path(plan["input"])

    # A QFX may contain absolute runtimeFile targets in the existing GUI tree.
    # Checking just the QFX hash would miss a solver that overwrites monitors.
    def siblings():
        folder = original.with_name(original.stem + "_data") / "monitor"
        return {
            f.name: (sha(f), f.stat().st_mtime_ns)
            for f in folder.glob("*.dat")
            if f.is_file()
        }

    baseline = siblings()
    before = sha(original), original.stat().st_mtime_ns
    assert plan["input_sha256"] == before[0]
    prefix = ("run", src, root, install, args.limit)
    invoke("wrong_identity", *prefix, "invalid", rc=2)
    assert not root.exists()
    run = invoke("authorized", *prefix, before[0])
    assert (
        run["workflow_state"] == "completed"
        and run["field_verified"]
        and not run["read_only"]
    )
    assert (
        run["cells"] == args.cells
        and run["iteration"] > 0
        and run["solver"] == args.solver
    )
    assert run["input_sha256"] == before[0] and run["finish_reason"] == args.stop
    if args.solver == "star":
        assert run["iteration"] == run["sample"]["start"] + args.limit
    else:
        assert (root / "00_agent/flow/precheck.json").is_file()
        assert set(run["sample"]) == {"p", "U.x", "U.y", "U.z", "U.mag"}
        assert "resolve_field_by_receipt" in run["adjustments"]
        assert "isolate_native_outputs" in run["adjustments"]
        assert run["isolated_monitors"] >= 1
        assert run["execution_sha256"] == sha(project / "model.qfx")
        assert sha(root / "00_agent/flow/prepare/model.qfx") == before[0]
        assert siblings() == baseline

    # Every repair must leave the native worker, stage files and field byte-identical.
    sealed = json.loads(evidence.read_bytes())
    for rel, digest in sealed["evidence"].items():
        p = (root / rel).resolve(strict=True)
        assert p.is_relative_to(root) and sha(p) == digest
    slots = [report]
    if args.solver == "qflux":
        slots.append(project / "model.setup.json")

    def protected():
        return {
            str(f.relative_to(root)): (f.stat().st_mtime_ns, sha(f))
            for f in root.rglob("*")
            if f.is_file() and f not in slots
        }

    frozen = protected()
    assert invoke("review", "inspect", root)["sample"] == run["sample"]
    invoke("duplicate", *prefix, before[0], rc=2)
    assert frozen == protected()
    projections = {p: p.read_bytes() for p in slots}
    for p in slots:
        assert (
            p.resolve(strict=True) == p
            and p.is_relative_to(root)
            and p.stat().st_nlink == 1
        )
        p.unlink()
    missing = invoke("missing", "inspect", root)
    assert (
        missing["workflow_state"] == "repairable"
        and missing["action"] == "restore_derived"
    )
    assert len(missing["missing"]) == len(slots) and not any(p.exists() for p in slots)
    conflict = b'{"workflow_state":"completed","field_verified":true}'
    with report.open("xb") as f:
        f.write(conflict)
    invoke("conflict", "repair", root, rc=2)
    assert report.read_bytes() == conflict and not any(p.exists() for p in slots[1:])
    assert report.resolve(strict=True) == report and report.is_relative_to(root)
    report.unlink()
    repaired = invoke("restore", "repair", root)
    assert repaired["workflow_state"] == "completed" and not repaired["read_only"]
    assert all(
        p.read_bytes() == original_bytes for p, original_bytes in projections.items()
    )
    stamps = [p.stat().st_mtime_ns for p in slots]
    assert invoke("noop", "repair", root)["read_only"]
    assert invoke("final", "inspect", root)["finish_reason"] == args.stop
    assert stamps == [p.stat().st_mtime_ns for p in slots] and frozen == protected()
    assert before == (sha(original), original.stat().st_mtime_ns)
    assert siblings() == baseline
    receipt = {
        "binary": sha(exe),
        "input_sha256": before[0],
        "solver": run["solver"],
        "cells": run["cells"],
        "iteration": run["iteration"],
        "stop": run["finish_reason"],
        "checks": records,
        "before_after_equal": True,
        "source_monitors_checked": len(baseline),
        "recovered": len(slots),
        "seal_sha256": sha(evidence),
    }
    (scratch / "acceptance.json").write_text(
        json.dumps(receipt, indent=2), encoding="utf8"
    )
    print("PASS", json.dumps(receipt), flush=True)


if __name__ == "__main__":
    ap = argparse.ArgumentParser(description=__doc__)
    for key in ("exe", "input", "install", "scratch"):
        ap.add_argument(key, type=Path)
    ap.add_argument("--authorize-local", action="store_true")
    ap.add_argument("--solver", choices=["qflux", "star"], required=True)
    ap.add_argument(
        "--limit", type=int, required=True, help="QFlux cores, or added STAR steps"
    )
    ap.add_argument("--cells", type=int, required=True)
    ap.add_argument(
        "--stop",
        choices=[
            "solver_reported_residual",
            "requested_steps",
            "iteration_limit",
            "stop_unclassified",
        ],
        required=True,
    )
    check(ap.parse_args())
