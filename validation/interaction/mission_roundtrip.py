"""Opt-in real inference / local QFlux or STAR-CCM+ test. One explicit manifest item, one new root.

Plan creates the job directory; execute needs the operator-reviewed plan digest.
Verification is independent of model/network and never runs a solver.
"""

import argparse
import hashlib
import json
import subprocess
from pathlib import Path


def sha(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def load(path):
    return json.loads(path.read_text(encoding="utf-8-sig"))


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def invoke(exe, *args, code=0):
    proc = subprocess.run(
        [exe, "--flow", *args],
        check=False,
        capture_output=True,
        stdin=subprocess.DEVNULL,
        creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0),
        timeout=3300,
    )
    result = json.loads(proc.stdout.decode("utf-8-sig"))
    require(
        proc.returncode == code,
        (result.get("stage"), result.get("error"), result.get("next")),
    )
    return result


def validate_plan(task, spec, src):
    p = load(task / "plan.json")
    require(p["input_sha256"] == sha(src) == sha(task / "source.step"), "changed STEP")
    require(p["request"] == spec["text"] and p["kind"] == "step", "request binding")
    require(
        p["model"]["input_tokens"] > 0 and p["model"]["output_tokens"] > 0,
        "no real usage",
    )
    for k, v in spec["expected"].items():
        require(p["intent"][k] == v, ("unexpected intent", k, p["intent"][k]))
    require(
        set(p["intent"]["tasks"][6:-1]) == set(spec["metrics"]), "unexpected analyses"
    )
    require(
        p["mesh"]["cells"] <= spec["max_cells"] and p["mesh"]["min_sicn"] > 0,
        "mesh budget",
    )
    require(p["mesh"]["volume_relative_error"] <= 0.025, "mesh geometry")
    if "adaptive" in p:
        a = p["adaptive"]
        require(p["solver"] in a["eligible"], "selection not supported")
        if len(a["eligible"]) > 1:
            require(
                a["selected_by"] == "model" and a["decision"]["output_tokens"] > 0,
                "no model choice",
            )
        require(a["mesh_trace"][-1] == "check_mesh", "no mesh gate")
    return p


def verify(exe, task, spec, src):
    p = validate_plan(task, spec, src)
    v = invoke(exe, "verify", task)
    require(
        v["workflow_state"] == "completed"
        and v["field_verified"]
        and not v["convergence_verified"]
        and not v["auto_resubmit"],
        "incorrect acceptance",
    )
    require(
        v["plan_sha256"] == sha(task / "plan.json")
        and v["cells"] == p["mesh"]["cells"],
        "unbound result",
    )
    require(
        v["diagnosis"]["triage"]["source"] == "model",
        "offline post-triage, report retained",
    )
    case = task / "case"
    require(
        invoke(exe, "inspect", case)["workflow_state"] == "completed",
        "native verification",
    )
    require(
        invoke(exe, "inspect", task)["workflow_state"] == "completed",
        "mission inspection",
    )
    require(
        (task / "report.html").is_file()
        and sha(task / "verified.json") == sha(task / "summary.json"),
        "report projection",
    )
    require(
        set(v["analysis"]["metrics"]) - {"inlet_reference"} == set(spec["metrics"]),
        "missing analysis",
    )
    qjobs = list((case / "03_project/qflux_runs").glob("job-*"))
    sjobs = list((case / "03_project/star_runs").glob("job-*"))
    require(len(qjobs) + len(sjobs) == 1, "job count")
    if p["solver"] == "star":
        (job,) = sjobs
        require(
            v["iteration"] == p["intent"]["steps"]
            and sha(task / "prepared.sim") == sha(job / "source.sim"),
            "STAR identity",
        )
        require(
            sha(job / "terminal.sim") == sha(job / "reopen/terminal.sim"), "saved SIM"
        )
        require(
            (task / "built.txt").read_bytes() == (task / "confirmed.txt").read_bytes(),
            "setup reopen",
        )
        for rel in ("solve.tsv", "reopen/readback.tsv"):
            lines = (job / rel).read_text(encoding="utf8").splitlines()
            fields = lines[0].split("\t")
            require(
                int(fields[2]) == v["iteration"]
                and int(fields[4]) == v["cells"]
                and lines[-1] == "complete",
                "invalid STAR receipt",
            )
            names = {l.split("\t")[2] for l in lines if l.startswith("report\t")}
            require(
                {
                    "MissionMassIn",
                    "MissionMassOut",
                    "MissionPressureIn",
                    "MissionPressureOut",
                }
                <= names,
                "native surfaces",
            )
    else:
        (job,) = qjobs
        state = load(job / "state.json")
        require(
            state["exit"] == 0
            and state["state"] == "finished"
            and state["iteration"] == v["iteration"]
            and state["iteration"] <= p["intent"]["steps"],
            "job receipt",
        )
        require(
            sha(Path(state["field"]))
            == state["field_sha"]
            == sha(case / "00_agent/flow/reopen/result.dat"),
            "terminal data",
        )
        require(
            load(case / "00_agent/flow/precheck.json")["gate"]["waived"] == [],
            "waived precheck",
        )
    for name, digest in v["analysis"]["monitor_sha256"].items():
        monitor = job / name
        require(sha(monitor) == digest, "monitor digest")
        if p["solver"] == "qflux":
            require(
                int(monitor.read_text().strip().splitlines()[-1].split()[0])
                == v["iteration"],
                "stale monitor",
            )
    print(
        "VERIFIED",
        spec["id"],
        v["cells"],
        v["iteration"],
        v["finish_reason"],
        v["diagnosis"]["triage"]["order"],
        v["analysis"]["metrics"],
    )


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("action", choices=["plan", "execute", "verify"])
    ap.add_argument("exe", type=Path)
    ap.add_argument("manifest", type=Path)
    ap.add_argument("name")
    ap.add_argument("task", type=Path)
    ap.add_argument("--approve-local", metavar="PLAN_SHA256")
    ap.add_argument("--install", type=Path)
    ap.add_argument("--cores", type=int, choices=[1, 2], default=2)
    a = ap.parse_args()
    (spec,) = [s for s in load(a.manifest) if s["id"] == a.name]
    src = Path(spec["input"])
    require(
        src.is_file()
        and a.task.is_absolute()
        and not a.task.is_relative_to(src.parent),
        "paths",
    )
    before = (sha(src), src.stat().st_mtime_ns)
    if a.action == "plan":
        require(not a.task.exists(), "new root required")
        v = invoke(a.exe, "plan", src, a.task, spec["text"])
        p = validate_plan(a.task, spec, src)
        require(
            not (a.task / "case").exists() and v["action"] == "authorize_mission",
            "unexpected launch",
        )
        print(
            "PLAN",
            spec["id"],
            p["intent"],
            p["mesh"]["cells"],
            p["remedy"],
            v["plan_sha256"],
        )
    elif a.action == "execute":
        require(
            a.install and a.approve_local == sha(a.task / "plan.json"),
            "approve reviewed plan only",
        )
        require(
            not (a.task / "authorization.json").exists(),
            "already attempted, inspect instead",
        )
        p = validate_plan(a.task, spec, src)
        limit = p["intent"]["steps"] if p["solver"] == "star" else a.cores
        v = invoke(a.exe, "execute", a.task, a.install, str(limit), a.approve_local)
        require(v["workflow_state"] == "completed", "see mission records, no retry")
        verify(a.exe, a.task, spec, src)
    else:
        verify(a.exe, a.task, spec, src)
    require(before == (sha(src), src.stat().st_mtime_ns), "source was modified")


if __name__ == "__main__":
    main()
