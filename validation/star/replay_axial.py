"""Offline integration check: replay native outputs at the subprocess boundary, never launch STAR.

Requires the verified AxialFan reference, an archived complete STAR run and 10 GiB of
scratch space. No replayed evidence is published into either source directory.
"""

import argparse
import json
import re
import shutil
import sys
import tempfile
from pathlib import Path
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "assets/star_fan"))
import workflow
from contract import digest, read


def replay(base, archive, scratch):
    assert not any(scratch.is_relative_to(p) for p in (base, archive))
    original = workflow.dispatch("review", base, archive)
    calls = []
    expected = [
        ("build", "BuildFan", "-new", 1),
        ("solve", "FanField", "start.sim", 4),
        ("reopen", "FanField", "saved.sim", 1),
    ]

    def native(_, work, macro, source, cores=1):
        # Only consume the outputs of the corresponding original vendor process.
        item = (work.name, macro, source, cores)
        assert item == expected[len(calls)]
        calls.append(item)
        prior = archive / work.name
        inputs = [macro + ".java", "fan.msh" if source == "-new" else source]
        assert all(digest(work / n) == digest(prior / n) for n in inputs)
        for name in ("started.json", "exit.json"):
            workflow.write(work / name, dict(read(prior / name), replay_only=True))
        for name in {
            "build": ["prepared.sim"],
            "solve": ["terminal.sim", "evidence.tsv"],
            "reopen": ["evidence.tsv"],
        }[work.name]:
            shutil.copyfile(prior / name, work / name)
        keep = re.compile(
            r"^(L04 prepared$|L04 residual gate |Interface_\d+ .*intersection faces|Wall distance limited )"
        )
        lines = (prior / "native.log").read_text(errors="replace").splitlines()
        (work / "native.log").write_text("\n".join(row for row in lines if keep.match(row)) + "\n")
        print("replayed native boundary:", work.name, flush=True)

    with tempfile.TemporaryDirectory(prefix="offline-replay-", dir=scratch) as tmp:
        temp = Path(tmp).resolve(strict=True)
        assert temp.parent == scratch and temp.name.startswith("offline-replay-")
        out = temp / "replay-only"
        with patch.object(
            workflow.subprocess, "Popen", side_effect=AssertionError("no vendor launch")
        ), patch.object(workflow, "phase", side_effect=native):
            actual = workflow.dispatch("run", base, out, "NEVER-LAUNCH")
            assert actual["publication"] == "created" and calls == expected
            assert read(out / "comparison.json") == {
                k: v for k, v in original.items() if k != "read_only"
            }
            # Leave the saved success report in place, then damage the disposable reopen.
            with (out / "reopen/evidence.tsv").open("ab") as stream:
                stream.write(b"bad")
            blocked = workflow.dispatch("inspect", base, out)
            assert blocked["workflow_state"] == "blocked" and blocked["issue"] == "EVIDENCE_DRIFT"
            assert not blocked["field_verified"] and not blocked["auto_resubmit"] and calls == expected
            return {
                "mode": "offline_replay",
                "native_invocations": 0,
                "replayed": [c[0] for c in calls],
                "mesh_sha256": read(out / "build/verified.json")["mesh"],
                "matches_original": True,
                "damaged_reopen": blocked["issue"],
                "status": actual["status"],
            }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("reference", "archive", "scratch"):
        parser.add_argument(key, type=Path)
    opts = parser.parse_args()
    print(
        json.dumps(
            replay(*(p.resolve(strict=True) for p in (opts.reference, opts.archive, opts.scratch)))
        )
    )
