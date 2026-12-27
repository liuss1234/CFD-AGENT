"""Geometry contracts and counterexamples. Native desktop runs are checked separately."""

import runpy
import tempfile
import unittest
from pathlib import Path

import gmsh

LIB = runpy.run_path(
    str(Path(__file__).resolve().parents[2] / "src/flow/mission/geometry.py")
)


class GeometryTest(unittest.TestCase):
    def setUp(self):
        gmsh.initialize([], readConfigFiles=False)
        self.addCleanup(gmsh.finalize)
        gmsh.option.setNumber("General.Terminal", 0)
        gmsh.option.setNumber("General.NumThreads", 1)
        self.model = gmsh.model
        self.occ = gmsh.model.occ

    def survey(self):
        self.occ.synchronize()
        with tempfile.TemporaryDirectory() as tmp:
            src = Path(tmp) / "arbitrary.step"
            gmsh.write(str(src))
            gmsh.clear()
            return LIB["survey"](src)

    def test_cannot_guess_one_volume_from_assembly(self):
        self.occ.addBox(0, 0, 0, 1, 1, 1)
        self.occ.addBox(3, 0, 0, 1, 1, 1)
        with self.assertRaisesRegex(ValueError, "single_fluid_only"):
            self.survey()

    def test_external_body_is_not_a_solid_gap(self):
        env = self.occ.addBox(0, 0, 0, 60, 40, 30)
        inner = self.occ.addBox(10, 15, 2, 30, 10, 1)
        self.occ.cut([(3, env)], [(3, inner)])
        facts = self.survey()
        self.assertTrue(facts["gap_risk"])
        self.assertAlmostEqual(facts["clearance_mm"], 2, places=5)
        self.assertEqual(facts["shells"], 2)
        with self.assertRaisesRegex(ValueError, "domain"):
            LIB["groups"](facts, {"direction": "+x", "domain": "internal"})
        roles = LIB["groups"](facts, {"direction": "+x", "domain": "external"})
        self.assertEqual(len(roles["Wall"]), 6)
        self.assertEqual(len(roles["symmetry"]), 3)
        self.assertEqual(roles["ground"], [facts["ports"]["-z"]])

    def test_opposite_flow_and_spanwise_symmetry(self):
        self.occ.addBox(1, 2, 3, 8, 5, 4)
        facts = self.survey()
        roles = LIB["groups"](facts, {"direction": "-y", "domain": "planar"})
        self.assertEqual(roles["inlet"], [facts["ports"]["+y"]])
        self.assertEqual(roles["outlet"], [facts["ports"]["-y"]])
        self.assertEqual(len(roles["symmetry"]), 2)
        self.assertEqual(len(roles["Wall"]), 2)

    def test_tetra_coverage_and_metre_conversion(self):
        self.occ.addBox(0, 0, 0, 30, 10, 10)
        f = self.survey()
        roles = LIB["groups"](f, {"direction": "+x", "domain": "internal"})
        LIB["generate"](f, roles, "baseline")
        _, cells, patches, volume, q = LIB["connectivity"](roles)
        self.assertGreater(q, 0)
        self.assertEqual(cells.shape[1], 4)
        self.assertEqual(patches["Wall"].shape[1], 3)
        self.assertAlmostEqual(volume, 3e-6, places=12)
        roles["Wall"].append(roles["inlet"][0])
        with self.assertRaisesRegex(ValueError, "boundary_coverage"):
            LIB["connectivity"](roles)

    def test_gap_fix_recomputed_not_transferred_as_length(self):
        f = {"gap_risk": True, "coarse_mm": 6, "volume_mm3": 30000, "clearance_mm": 3}
        self.assertEqual(LIB["size"](f, "local_refine"), (6, 1))
        f["clearance_mm"] = 1.5
        self.assertEqual(LIB["size"](f, "local_refine"), (6, 0.5))
        with self.assertRaisesRegex(ValueError, "mesh_budget"):
            LIB["size"](f, "global_refine")
        with self.assertRaisesRegex(ValueError, "gap_unresolved"):
            LIB["size"](f, "baseline")

    def test_unknown_repair_blocked(self):
        with self.assertRaisesRegex(ValueError, "recipe"):
            LIB["size"]({"coarse_mm": 1}, "run_external_tool")

    def test_concentric_flow_gap_recomputed(self):
        outer = self.occ.addCylinder(0, 0, 0, 50, 0, 0, 10)
        inner = self.occ.addCylinder(0, 0, 0, 50, 0, 0, 9)
        self.occ.cut([(3, outer)], [(3, inner)])
        f = self.survey()
        self.assertTrue(f["gap_risk"])
        self.assertAlmostEqual(f["clearance_mm"], 1)
        self.assertEqual(len(f["targets"]), 1)
        self.assertAlmostEqual(LIB["size"](f, "local_refine")[1], 1 / 3)

    def test_eccentric_bore_not_misreported_as_annular(self):
        outer = self.occ.addCylinder(0, 0, 0, 50, 0, 0, 10)
        inner = self.occ.addCylinder(0, 0.4, 0, 50, 0, 0, 9)
        self.occ.cut([(3, outer)], [(3, inner)])
        self.assertIsNone(self.survey()["clearance_mm"])
