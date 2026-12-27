"""Native-to-canonical intake contract. No vendor calls, no named example required."""

import json
import runpy
import tempfile
import unittest
from pathlib import Path

contract = runpy.run_path(
    str(Path(__file__).resolve().parents[2] / "src/flow/qflux_read.py")
)["contract"]


def const(value):
    return {"type": 0, "const": [value]}


class TestNativeIntake(unittest.TestCase):
    def setUp(self):
        self.zone = {
            "id": 17,
            "cells": 37,
            "nodes": 100,
            "name": "channel_42",
            "faces": {"exit_name": 4, "elsewhere": 5, "inlet": 8, "mirror": 3},
        }
        self.surfaces = [
            ("exit_name", 17, "CBCVeloInlet"),
            ("elsewhere", 17, "CBCPressOutlet"),
            ("inlet", 17, "CBCWall"),
            ("mirror", 17, "CBCSymmetricBoundary"),
        ]
        self.region = {
            "solver": {"time": 1, "energy": False, "turbModel": {"type": 1}},
            "operationCondition": {
                "gravity": {"on": False},
                "pressure": {"value": 99999},
            },
            "motion": [],
            "type": 0,
            "material": 3,
            "zone": [17],
            "initialize": {"global": {"publicData": {"temperature": {"value": 291.0}}}},
            "bc": [
                {"name": k, "publicData": {"momentum": v}}
                for k, v in [
                    ("exit_name", {"defineDirection": 1, "velocity": const(0.25)}),
                    ("elsewhere", {"staticP": const(-2)}),
                    ("inlet", {"moving": {"on": False}, "slip": 0}),
                ]
            ]
            + [{"name": "mirror"}],
        }
        self.model = {
            "region": [self.region],
            "UDF": {"udfDll": "", "udfRecord": {"srcFile": ""}},
            "material": [{"id": 3, "density": const(5), "viscosity": const(0.002)}],
            "couplingSolver": {"steady": {"iters": 200}},
        }

    def check(self, cores=2):
        return contract(self.model, [self.zone], self.surfaces, cores)

    def test_roles_come_from_native_types_not_labels(self):
        s = self.check()
        self.assertEqual(
            s["native_roles"],
            {"inlet": ["exit_name"], "outlet": ["elsewhere"], "Wall": ["inlet"]},
        )
        self.assertEqual(s["native_symmetry"], ["mirror"])
        self.assertEqual(s["mesh"]["zone_cells"], {"channel_42": 37})
        self.assertEqual(s["physics"]["inlet_velocity"], 0.25)
        self.assertEqual(s["physics"]["outlet_gauge_pressure_Pa"], -2)

    def test_transient_stops_before_steady_settings(self):
        self.region["solver"]["time"] = 2
        del self.model["couplingSolver"]
        with self.assertRaisesRegex(ValueError, "transient"):
            self.check()

    def test_no_external_code_or_second_region(self):
        self.model["region"].append(self.region)
        with self.assertRaisesRegex(ValueError, "regions"):
            self.check()
        self.model["UDF"]["udfRecord"]["srcFile"] = "test.c"
        with self.assertRaisesRegex(ValueError, "external_code"):
            self.check()

    def test_no_implicit_material_values(self):
        for value in (
            {"type": 3, "const": [0]},
            const(float("nan")),
            {"type": 0, "const": [1, 2]},
        ):
            with self.subTest(value=value), self.assertRaisesRegex(
                ValueError, "variable_property"
            ):
                self.model["material"][0]["density"] = value
                self.check()

    def test_unknown_or_misbound_symmetry_is_not_a_wall(self):
        for z, kind in [(3, "CBCSymmetricBoundary"), (17, "Unknown")]:
            with self.subTest(zone=z), self.assertRaisesRegex(ValueError, "boundary"):
                self.surfaces[-1] = ("mirror", z, kind)
                self.check()

    def test_bad_budgets_and_moving_wall(self):
        for n in [0, 9]:
            with self.assertRaisesRegex(ValueError, "budget"):
                self.check(n)
        self.region["bc"][2]["publicData"]["momentum"]["moving"]["on"] = True
        with self.assertRaisesRegex(ValueError, "boundary"):
            self.check()

    def test_incomplete_faces_and_physics_stop(self):
        self.zone["faces"]["mirror"] = 0
        with self.assertRaisesRegex(ValueError, "boundary"):
            self.check()
        self.region["solver"]["energy"] = True
        with self.assertRaisesRegex(ValueError, "physics"):
            self.check()


routes = runpy.run_path(
    str(Path(__file__).resolve().parents[2] / "src/flow/qflux_routes.py")
)


class TestOutputIsolation(unittest.TestCase):
    def setUp(self):
        self.project = Path(__file__).resolve().parent / "03_project/model.qfx"
        self.monitor = self.project.parent / "model_data/monitor"
        self.save = {
            "path": str(self.project.parent),
            "name": "model",
            "csr": {"csrExport": False},
            "dataRestart": {"type": 0},
        }
        self.row = {
            "type": 1,
            "on": 1,
            "runtimeFile": str(self.monitor / "r-Residual.dat"),
        }
        self.doc = {"couplingSolver": {"save": self.save}, "monitor": [self.row]}

    def count(self):
        return routes["monitor_count"](self.doc, self.project)

    def test_all_monitors_isolated_not_just_residual(self):
        self.doc["monitor"].append(
            {"type": 5, "on": 1, "runtimeFile": str(self.monitor / "r-inlet.dat")}
        )
        self.assertEqual(self.count(), 2)
        for bad in [
            "",
            "old.dat",
            str(self.project.parent / "old_data/monitor/r-inlet.dat"),
            str(self.monitor / "../r-inlet.dat"),
            str(self.monitor / "R-residual.dat"),
        ]:
            self.doc["monitor"][1]["runtimeFile"] = bad
            with self.assertRaises(ValueError):
                self.count()

    def test_export_or_restart_target_rejected(self):
        self.save["csr"]["csrExport"] = True
        with self.assertRaises(ValueError):
            self.count()
        self.save["csr"]["csrExport"] = False
        self.save["dataRestart"]["type"] = 1
        with self.assertRaises(ValueError):
            self.count()

    def test_save_folder_mismatch_and_disabled_residual(self):
        self.row["on"] = 0
        with self.assertRaises(ValueError):
            self.count()
        self.row["on"] = 1
        self.save["path"] = str(self.project.parent.parent)
        with self.assertRaises(ValueError):
            self.count()

    def test_persisted_context_not_export_or_links(self):
        import h5py

        with tempfile.TemporaryDirectory() as tmp:
            f = Path(tmp) / "raw.qfx"
            with h5py.File(f, "x") as h:
                group = h.create_group("cases/case-01.json")
                group.attrs["context"] = json.dumps(self.doc)
            self.assertEqual(routes["document"](f), self.doc)
            with h5py.File(f, "r+") as h:
                h.create_group("cases/case-02.json")
            with self.assertRaises(ValueError):
                routes["document"](f)
            linked = Path(tmp) / "ref.qfx"
            with h5py.File(linked, "x") as h:
                h["cases"] = h5py.ExternalLink(str(f), "/cases")
            with self.assertRaises(ValueError):
                routes["document"](linked)


if __name__ == "__main__":
    unittest.main()
