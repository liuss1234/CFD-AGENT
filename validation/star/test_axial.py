"""Small synthetic safety/diagnostic controls. Never launch a native solver."""

import json
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import h5py
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "assets/star_fan"))
import mesh
import review
import workflow


def sample():
    records = ["Iteration\t200"]
    for k in review.RESIDUALS:
        records.append(f"Scale.{k}\t1")
    for k in review.FIELDS:
        records += [f"Min.{k}\t0", f"Max.{k}\t1"]
    for k, x in zip(review.REPORTS, (-6, 0, -1, 6, 12, 1, 0.0028), strict=True):
        records.append(f"{k}\t{x}")
        records.extend(f"{k}\t{i}\t{x}" for i in range(1, 201))
    for k in review.RESIDUALS:
        records.extend(f"{k}\t{i}\t1e-5" for i in range(1, 201))
    return "\n".join(records)


class Safety(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.run = self.root / "fresh"

    def test_refuse_missing_reference(self):
        with patch.object(workflow, "phase") as vendor, self.assertRaises(OSError):
            workflow.prepare("none", self.root, self.run)
        vendor.assert_not_called()
        self.assertFalse(self.run.exists())

    def test_refuse_overlap_and_existing(self):
        for folder in (self.root, self.run):
            with self.assertRaisesRegex(ValueError, "NEW_OUTPUT"):
                workflow.preflight(self.root, folder)

    def test_no_reopen_on_build_drift(self):
        (self.run / "build").mkdir(parents=True)
        (self.run / "contract.json").write_text("{}")
        (self.run / "build/verified.json").write_text('{"contract":"bad"}')
        with patch.object(workflow, "phase") as vendor, self.assertRaisesRegex(
            ValueError, "CONTRACT_DRIFT"
        ):
            workflow.compute("none", self.run)
        vendor.assert_not_called()

    def test_unverified_progress_ignores_partial_row(self):
        (self.run / "solve").mkdir(parents=True)
        (self.run / "solve/native.log").write_bytes(
            b"1 1 1 1 1 1 1 -6 0 -1 6 12 1 0.002\n2 0 0 0 0 0 0 -6 0 -1 6 12 1 0."
        )
        r = workflow.progress(self.run)
        self.assertEqual(
            (r["iteration"], r["dp_pa"], r["field_verified"], r["auto_resubmit"]), (1, 12, False, False)
        )

    def test_failed_phase_has_no_retry(self):
        (self.run / "build").mkdir(parents=True)
        (self.run / "build/exit.json").write_text('{"code":1}')
        self.assertEqual(workflow.progress(self.run)["status"], "failed")

    def test_inspect_new_path_only_plans(self):
        base = self.root / "ref"
        base.mkdir()
        with patch.object(workflow, "preflight") as check, patch.object(
            workflow, "plan", return_value={"status": "eligible"}
        ) as plan, patch.object(workflow, "phase") as vendor:
            v = workflow.dispatch("inspect", base, self.run)
            self.assertEqual(v["status"], "eligible")
            plan.assert_called_once_with(base)
            check.assert_called_once_with(base, self.run)
            vendor.assert_not_called()
        self.assertFalse(self.run.exists())

    def test_inspect_blocks_missing_or_bad_reference_without_creating_output(self):
        base = self.root / "ref"
        base.mkdir()
        with patch.object(workflow, "phase") as vendor:
            v = workflow.dispatch("inspect", base, self.run)
            self.assertEqual(v["workflow_state"], "blocked")
            self.assertNotIn(str(self.root), json.dumps(v))
            self.assertFalse(self.run.exists())
            vendor.assert_not_called()

    def phase(self, name, pid):
        folder = self.run / name
        folder.mkdir(parents=True)
        (folder / "started.json").write_text(json.dumps({"pid": pid}))
        (folder / "exit.json").write_text('{"code":0}')
        return folder

    def solved(self):
        (self.phase("build", 10) / "verified.json").touch()
        solve = self.phase("solve", 11)
        (solve / "terminal.sim").touch()
        (solve / "evidence.tsv").touch()
        return solve

    def test_ignores_cached_report_and_never_retries_missing_reopen(self):
        self.solved()
        (self.run / "comparison.json").write_text('{"field_verified":true}')
        with patch.object(workflow, "phase") as vendor, patch.object(workflow, "review") as review_fn:
            v = workflow.dispatch("inspect", self.root, self.run)
            self.assertEqual((v["stage"], v["workflow_state"]), ("reopen", "unconfirmed"))
            self.assertFalse(v["field_verified"] or v["auto_resubmit"])
            vendor.assert_not_called()
            review_fn.assert_not_called()

    def test_output_without_predecessor_cannot_promote(self):
        self.solved()
        (self.run / "field.json").touch()
        self.assertEqual(workflow.progress(self.run)["workflow_state"], "blocked")
        self.phase("reopen", 12)
        (self.run / "solve/exit.json").write_text("{")
        self.assertEqual(workflow.progress(self.run)["stage"], "solve")
        self.assertEqual(workflow.progress(self.run)["status"], "failed")

    def test_solve_exit_zero_requires_terminal_and_history(self):
        (self.phase("build", 10) / "verified.json").touch()
        self.phase("solve", 11)
        self.assertEqual(workflow.progress(self.run)["action"], "check_receipts")

    def test_full_receipts_still_require_reconciliation(self):
        self.solved()
        self.phase("reopen", 12)
        (self.run / "field.json").touch()
        self.assertEqual(workflow.progress(self.run)["action"], "verify_evidence")
        with patch.object(workflow, "review", side_effect=ValueError("TERMINAL_DRIFT: private")):
            v = workflow.dispatch("inspect", self.root, self.run)
        self.assertEqual((v["issue"], v["action"]), ("TERMINAL_DRIFT", "check_evidence"))
        self.assertNotIn("private", str(v))
        self.assertFalse(v["field_verified"])

    def test_finalize_revalidates_without_native_launch_and_never_overwrites(self):
        base = self.root / "ref"
        base.mkdir()
        self.run.mkdir()
        with patch.object(
            workflow, "review", side_effect=lambda *a: {"status": "diagnostic_only"}
        ) as verify, patch.object(workflow, "phase") as vendor:
            v = workflow.dispatch("finalize", base, self.run)
            self.assertEqual(
                (v["workflow_state"], v["publication"], v["status"]),
                ("completed", "created", "diagnostic_only"),
            )
            report = self.run / "comparison.json"
            before = report.stat().st_mtime_ns
            self.assertEqual(workflow.dispatch("finalize", base, self.run)["publication"], "unchanged")
            self.assertEqual(report.stat().st_mtime_ns, before)
            report.write_text("{}")
            with self.assertRaisesRegex(ValueError, "REPORT_CONFLICT"):
                workflow.dispatch("finalize", base, self.run)
            self.assertEqual(report.read_text(), "{}")
            self.assertEqual(list(self.run.iterdir()), [report])
            self.assertEqual(verify.call_count, 3)
            vendor.assert_not_called()

    def test_run_is_ordered_and_fails_closed(self):
        base = self.root / "ref"
        base.mkdir()
        calls = []
        with patch.object(
            workflow, "preflight", side_effect=lambda *a: calls.append("check")
        ), patch.object(
            workflow, "prepare", side_effect=lambda *a: calls.append("build")
        ), patch.object(
            workflow, "compute", side_effect=RuntimeError("failed")
        ), patch.object(
            workflow, "review"
        ) as verify, patch.object(
            workflow, "publish"
        ) as publish:
            with self.assertRaisesRegex(RuntimeError, "failed"):
                workflow.dispatch("run", base, self.run, "none")
            self.assertEqual(calls, ["check", "build"])
            verify.assert_not_called()
            publish.assert_not_called()

    def grid(self, offset=1):
        # Face stream only: prove reversal, global offsets and exterior zero sentinel.
        f = self.root / "source.qfx"
        with h5py.File(f, "w") as h:
            g = h.create_group("meshes/mesh-01.json")
            g.attrs["context"] = json.dumps(
                {
                    "zone": [
                        {"id": i, "name": z, "cell": 2, "point": 4, "face": 2, "innerFace": 1}
                        for i, z in enumerate(["A", "B"])
                    ],
                    "bc": [
                        {"name": name, "zone": i, "start": offset, "count": 1}
                        for i, name in enumerate(["Port", "Exit"])
                    ],
                }
            )
            for i in range(2):
                block = g.create_group(f"zones/{i}")
                block["points"] = np.arange(12, dtype="f8")
                block["faceLeft"] = [0, 1]
                block["faceRight"] = [1]
                block["faceStart"] = [0, 3, 7]
                block["faceIndex"] = [0, 1, 2, 0, 1, 2, 3]
        mesh.export(f, self.run)
        return self.run.read_text()

    def test_face_orientation_and_zone_offsets(self):
        t = self.grid()
        for row in ("3 3 2 1 1 2", "4 4 3 2 1 2 0", "3 7 6 5 3 4", "4 8 7 6 5 4 0"):
            self.assertIn(row, t.splitlines())

    def test_patch_gap(self):
        with self.assertRaisesRegex(ValueError, "boundary coverage"):
            self.grid(2)


class Evidence(unittest.TestCase):
    def setUp(self):
        self.text = sample()
        self.f, self.s = review.parse(self.text)
        self.policy = {
            "density_kg_m3": 1,
            "fixed_outlet_m3_s": 1,
            "window": 10,
            "mass_error_pct": 0.1,
            "pressure_span_pct": 2,
            "torque_span_pct": 2,
            "flow_span_pct": 1,
            "residual_limit": 1e-4,
        }

    def evaluate(self):
        return review.evaluate(self.f, self.s, self.policy)

    def test_complete(self):
        review.reconcile((self.f, self.s), review.parse(self.text))
        self.assertEqual(self.evaluate()["issues"], [])

    def test_corrupt_or_truncated(self):
        for old, new in [
            ("Iteration\t200", "Iteration\t201"),
            ("MassIn\t1\t", "MassIn\t2\t"),
            ("Mz\t0.0028", "Mz\t-0.0028"),
            ("1e-5", "nan"),
            ("1e-5", "-1"),
            ("Max.Pressure\t1", "Max.Pressure\t0"),
        ]:
            with self.subTest(old=old), self.assertRaises(ValueError):
                review.parse(self.text.replace(old, new, 1))

    def test_duplicate(self):
        with self.assertRaisesRegex(ValueError, "DUPLICATE"):
            review.parse(self.text + "\nIteration\t200")

    def test_reopen_drift_early_and_extrema(self):
        for group, k in [(0, "Max.Pressure"), (1, "TotalPressureIn")]:
            other = review.parse(self.text)
            if group:
                other[group][k][1] += 0.01
            else:
                other[group][k] += 0.01
            with self.assertRaisesRegex(ValueError, "READBACK"):
                review.reconcile((self.f, self.s), other)

    def test_interface_fails_closed(self):
        d = {"interfaces": [["a", "b"]], "mesh": {"bc": [{"name": k, "count": 2} for k in "ab"]}}
        log = "a 1 (bdry0=1 / bdry1=2): 2 intersection faces (conformal match)"
        review.interfaces(log, d)
        for bad in ("", log.replace(": 2", ": 1"), log.replace("conformal", "partial")):
            with self.assertRaisesRegex(ValueError, "INTERFACE_COVERAGE"):
                review.interfaces(bad, d)

    def test_wrong_direction(self):
        self.s["MassOut"][-1] = -1
        with self.assertRaisesRegex(ValueError, "FLOW_DIRECTION"):
            self.evaluate()

    def test_balanced_but_wrong_setpoint(self):
        self.s["MassOut"][-18] = 1.002
        self.s["MassIn"][-18] = -1.002
        self.assertEqual(self.evaluate()["issues"], ["FLOW_SETPOINT"])

    def test_mass_peak_not_hidden_by_last_step(self):
        self.s["MassIn"][-20] = -0.998
        self.assertEqual(self.evaluate()["issues"], ["MASS_BALANCE"])

    def test_stable_but_residual_fails(self):
        self.s["Tdr"][-1] = 0.00011
        self.assertEqual(self.evaluate()["issues"], ["RESIDUAL:Tdr"])

    def test_previous_window_unstable(self):
        self.s["TotalPressureOut"][-19] = 13
        self.assertEqual(self.evaluate()["issues"], ["UNSTABLE:dp"])

    def test_drift_between_flat_windows(self):
        self.s["Mz"][-20:-10] = [0.003] * 10
        self.assertEqual(self.evaluate()["issues"], ["UNSTABLE:mz"])

    def test_pressure_budget_includes_inlet(self):
        base = {
            "native": {
                "total_pressure_rise_pa": 13,
                "static_pressure_rise_pa": 11,
                "flux": {
                    "Inlet": {"m3_s": -1, "total_pa": 0, "static_pa": -5},
                    "Outlet": {"m3_s": 1, "total_pa": 13, "static_pa": 6},
                },
            },
            "final": {"mz": {"last": 0.0028}},
        }
        v = review.compare(self.evaluate(), base, self.f)
        self.assertEqual(
            [v[k]["delta"] for k in ("total_pa", "static_pa", "dynamic_out_pa", "dynamic_in_pa")],
            [-1, 1, -1, 1],
        )

    def test_gate_decision_cap_and_stop(self):
        d = review.decisions(self.s, "L04 residual gate 200 1e-5", 1e-4)
        self.assertEqual(d[-1]["action"], "stop_target")
        series = {k: [0.001] * 360 for k in review.RESIDUALS}
        log = "\n".join(f"L04 residual gate {i} 0.001" for i in range(200, 361, 40))
        d = review.decisions(series, log, 1e-4)
        self.assertEqual([r["action"] for r in d], ["extend"] * 4 + ["stop_cap"])
        for bad in ("", log.replace("200", "201"), log.replace("0.001", "0.02")):
            with self.assertRaisesRegex(ValueError, "GATE"):
                review.decisions(series, bad, 1e-4)
        with self.assertRaisesRegex(ValueError, "UNEXPECTED_EXTENSION"):
            review.decisions(series, log, 0.01)

    def test_torque_scope_and_precision(self):
        with tempfile.TemporaryDirectory() as tmp:
            base = Path(tmp)
            path = base / "03_project/qflux_runs/job-fan03/region-00-Mz.dat"
            path.parent.mkdir(parents=True)
            data = "#moment unit: Nm\n#iter Total.x Total.y Total.z Press.x Press.y Press.z Visc.x Visc.y Visc.z\n153 0 0 0.002828 0 0 0.0027075 0 0 0.00012049"
            path.write_text(data)

            def scan():
                return review.torque_evidence(
                    base,
                    {"final": {"n": 153}},
                    {"moment_axis": [0, 0, 1], "moment_origin": [0, 0, 0], "moment_walls": ["a"]},
                    {"moment_nm": {"star": 0.0028, "qflux": 0.002828, "delta": -0.000028}},
                    self.s,
                    10,
                )

            result = scan()
            self.assertTrue(result["same_sign"] and result["gap_exceeds_star_window"])
            self.assertFalse(result["star_components_available"])
            for bad in ("Total.z", "153", "0.00012049"):
                path.write_text(data.replace(bad, "0"))
                with self.assertRaisesRegex(ValueError, "TORQUE"):
                    scan()

    def test_near_zero_not_stable(self):
        with self.assertRaisesRegex(ValueError, "NEAR_ZERO"):
            review.stats([0] * 20, 10)


if __name__ == "__main__":
    unittest.main()
