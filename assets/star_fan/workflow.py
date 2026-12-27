"""Local04: explicit local serial build, bounded local solve and independent readback."""

import json
import shutil
import subprocess
import sys
import time
from pathlib import Path

from contract import describe, digest, read, reference, render, write
from mesh import export, require
from review import MESH_SHA, check_live, review
from stages import observe, route


def template(name):
    if "TEMPLATES" in globals():
        return globals()["TEMPLATES"][name]
    return (Path(__file__).resolve().parent / name).read_text(encoding="utf-8-sig")


def phase(star, work, macro, source, cores=1):
    args = [star, "-locale", "en:US", "-noretry"]
    if cores > 1:
        args.extend(["-np", str(cores)])
    args.extend(["-batch", macro + ".java", source])
    with (work / "native.log").open("xb") as log:
        start = time.monotonic()
        p = subprocess.Popen(
            args,
            cwd=work,
            stdout=log,
            stderr=subprocess.STDOUT,
            stdin=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
        write(
            work / "started.json",
            {
                "pid": p.pid,
                "start": time.time(),
                "cores": cores,
                "macro": digest(work / (macro + ".java")),
            },
        )
        print(work.name, p.pid, file=sys.stderr, flush=True)
        rc = p.wait()
        write(work / "exit.json", {"code": rc, "seconds": time.monotonic() - start})
    require(rc == 0, "NATIVE_FAILED: " + work.name)


def prepare(star, root, run):
    source, baseline, policy = reference(root)
    run.mkdir()
    work = run / "build"
    work.mkdir()
    copy = work / "input.qfx"
    shutil.copyfile(source, copy)
    require(digest(copy) == baseline["hashes"]["input"], "SOURCE_CHANGED")
    d = describe(copy)
    write(run / "contract.json", d)
    write(run / "reference.json", baseline)
    write(run / "policy.json", policy)
    text = render(template("BuildFan.java"), d)
    (work / "BuildFan.java").write_text(text, encoding="ascii")
    mesh = work / "fan.msh"
    require(export(copy, mesh) == d["mesh"] and digest(copy) == d["source_sha256"], "MESH_DRIFT")
    before = digest(mesh)
    require(before == MESH_SHA, "MESH_ROUNDTRIP: unexpected connectivity or precision")
    phase(star, work, "BuildFan", "-new")
    require(
        digest(mesh) == before and "L04 prepared" in (work / "native.log").read_text(errors="replace"),
        "BUILD_INCOMPLETE",
    )
    write(
        work / "verified.json",
        {
            "mesh": before,
            "prepared": digest(work / "prepared.sim"),
            "contract": digest(run / "contract.json"),
        },
    )


def compute(star, run):
    work = run / "solve"
    work.mkdir()
    build = run / "build"
    receipt = read(build / "verified.json")
    require(digest(run / "contract.json") == receipt["contract"], "CONTRACT_DRIFT")
    shutil.copyfile(build / "prepared.sim", work / "start.sim")
    require(digest(work / "start.sim") == receipt["prepared"], "PREPARED_DRIFT")
    macro = template("FanField.java")
    (work / "FanField.java").write_text(macro.replace("LIMIT = 0;", "LIMIT = 360;"), encoding="ascii")
    phase(star, work, "FanField", "start.sim", 4)
    terminal = work / "terminal.sim"
    fingerprint = digest(terminal)
    require((work / "evidence.tsv").is_file(), "MISSING_LIVE_EVIDENCE")
    check_live(work, read(run / "contract.json"), read(run / "policy.json"))
    fresh = run / "reopen"
    fresh.mkdir()
    shutil.copyfile(terminal, fresh / "saved.sim")
    require(digest(fresh / "saved.sim") == fingerprint, "TERMINAL_COPY")
    (fresh / "FanField.java").write_text(macro, encoding="ascii")
    phase(star, fresh, "FanField", "saved.sim")
    require(digest(terminal) == digest(fresh / "saved.sim") == fingerprint, "TERMINAL_DRIFT")
    write(
        run / "field.json",
        {
            "terminal": fingerprint,
            "live": digest(work / "evidence.tsv"),
            "reopen": digest(fresh / "evidence.tsv"),
        },
    )


def preflight(root, run):
    require(
        not run.exists() and run.parent.is_dir() and not run.is_relative_to(root),
        "NEW_OUTPUT: 请在旧案之外指定全新的目录，先核查已有任务，勿重投。",
    )
    require(shutil.disk_usage(run.parent).free >= 10 * 1024**3, "DISK: 输出盘至少预留 10 GiB。")


def progress(run):
    """Best effort observations only. Never infer liveness from a stale PID or log."""
    from math import isfinite

    result = observe(run)
    log = run / "solve/native.log"
    if log.is_file():
        with log.open("rb") as stream:
            stream.seek(max(0, log.stat().st_size - 65536))
            lines = stream.read(65536).splitlines(keepends=True)
        for line in reversed(lines):
            parts = line.split()
            if len(parts) != 14 or not parts[0].isdigit() or not line.endswith(b"\n"):
                continue
            try:
                row = list(map(float, parts))
            except ValueError:
                continue
            if not all(map(isfinite, row)):
                break
            peak = max(row[1:7])
            balance = 100 * abs(row[9] + row[12]) / max(abs(row[9]), abs(row[12]), 1e-15)
            result.update(
                iteration=int(row[0]),
                peak=peak,
                dp_pa=row[11] - row[8],
                mz_nm=row[13],
                balance_pct=balance,
            )
            if result["status"] == "unverified" and result.get("stage") == "solve":
                if row[9] >= 0 or row[12] <= 0:
                    result["next"] = "观察到流向异常，核对外法向和出口质量流量符号，勿重投。"
                elif balance > 0.1:
                    result["next"] = "末步两端质量不平衡超过 0.1%，暂不比较性能，勿重投。"
                elif peak > 1e-4:
                    result["next"] = "残差未过线；即使流量平衡也不能签收，核对后续监控，不重复提交。"
            break
    return result


def publish(run, result):
    """Persist only a fresh review. A retry can finish reporting, never restart a solver."""
    import os
    import tempfile

    target = run / "comparison.json"
    with tempfile.NamedTemporaryFile(mode="w", encoding="utf-8", dir=run, delete=False) as temp:
        path = Path(temp.name)
        try:
            json.dump(result, temp, ensure_ascii=False, indent=2, allow_nan=False)
            temp.flush()
            os.fsync(temp.fileno())
            temp.close()
            try:
                os.link(path, target)  # atomic create-only; never replace another report
            except FileExistsError:
                require(not target.is_symlink() and read(target) == result, "REPORT_CONFLICT")
                return "unchanged"
            return "created"
        finally:
            temp.close()
            path.unlink()


def plan(root):
    source, base, _ = reference(root)
    d = describe(source)
    render(template("BuildFan.java"), d)
    return dict(
        route(
            "reference",
            "ready",
            "request_confirmation",
            "基准已核对。须操作者确认后才可启动一次本机计算。",
        ),
        status="eligible",
        read_only=True,
        cells=sum(z["cell"] for z in d["mesh"]["zone"]),
        fixed_m3_s=d["fixed_m3_s"],
        reference_iteration=base["final"]["n"],
        cores=4,
        cap=360,
        license_tested=False,
    )


def verified(root, run):
    result = review(root, run, template)
    diagnostic = result["status"] == "diagnostic_only"
    result.update(
        route(
            "compare",
            "completed",
            "inspect_findings" if diagnostic else "review_physics",
            (
                "流程已完成。查看诊断项，保留原场，不自动续算。"
                if diagnostic
                else "复核物理假设与实验依据。"
            ),
            verified=True,
        )
    )
    return result


def inspect(root, run):
    # Discovery is deliberately separate from the executing entry point. Even a
    # missing result directory is NOT authority to start or repeat a calculation.
    stage = "reference"
    try:
        if not run.exists():
            preflight(root, run)
            return plan(root)
        observed = progress(run)
        if observed["action"] != "verify_evidence":
            return observed
        stage = "compare"
        return dict(verified(root, run), read_only=True)
    except (KeyError, ValueError, TypeError, IndexError, OSError) as exc:
        # Never hand user paths, native logs or Python tracebacks to a model.
        import re

        key = str(exc).split(":", 1)[0]
        issue = key if re.fullmatch("[A-Z_]{2,60}", key) else "INCOMPLETE_EVIDENCE"
        action = "check_reference" if stage == "reference" else "check_evidence"
        hint = (
            "核查基准原件、空间和目录。" if stage == "reference" else "核查原件、宏、末场与重开证据。"
        )
        return dict(
            route(stage, "blocked", action, f"{issue}：{hint}勿重投。"),
            status="failed",
            read_only=True,
            issue=issue,
        )


def dispatch(mode, root, run=None, star=None):
    root = Path(root).resolve(strict=True)
    if mode == "plan":
        return plan(root)
    run = Path(run).resolve(strict=mode not in ("run", "inspect"))
    if mode == "status":
        return progress(run)
    if mode == "inspect":
        return inspect(root, run)
    require(mode in ("review", "run", "finalize"), "INVALID_MODE")
    if mode == "run":
        preflight(root, run)
        prepare(Path(star), root, run)
        compute(Path(star), run)
    result = verified(root, run)
    if mode == "review":
        return dict(result, read_only=True)
    require(not run.is_relative_to(root), "OUTPUT_OVERLAP")
    return dict(result, read_only=False, publication=publish(run, result))


def main():
    try:
        print(json.dumps(dispatch(*sys.argv[1:]), allow_nan=False))
    except (OSError, ValueError, KeyError, IndexError, TypeError, RuntimeError) as error:
        print(json.dumps({"error": str(error)[:240], "auto_resubmit": False, "field_verified": False}))
        return 2
    return 0


if __name__ == "__main__":
    sys.exit(main())
