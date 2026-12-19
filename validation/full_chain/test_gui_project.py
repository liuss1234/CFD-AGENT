# -*- coding: utf-8 -*-
"""新工程固定动作的拒绝路径和回读验证。只读本地脚本，无需安装 QFLUX。"""
import json
import os
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace as NS
import unittest
from unittest.mock import patch

SOLVER = Path(__file__).resolve().parents[2] / "src/tools/solver"


class ProjectTest(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name)
        self.mesh = self.root / "pipe.cgns"
        self.mesh.write_bytes(b"test mesh")
        self.zone = NS(name="fluid", cellCount=8, pointCount=27, aabb=[0, 1, 0, 1, 0, 1])
        self.model = NS(currentResult="", currentCase="", regionMng=[NS(name="case_1")],
                        qxZoneMng=[self.zone], boundaryMng=[NS(name=s) for s in ("a", "b", "c")])
        runtime = NS(getActiveModel=lambda: self.model)
        self.scope = {}
        with patch.dict(sys.modules, {"qfxPyApi": NS(qxcmd=NS()), "qfxPyApi.qxmod": NS(runtime=runtime)}):
            for file in ("gui_actions.py", "gui_project.py"):
                path = SOLVER / file
                exec(compile(path.read_text(encoding="utf8"), str(path), "exec"), self.scope)
        self.scope["_qfa_status"] = lambda: {"state": "idle"}
        self.draft = self.root / "draft.json"
        self.a = dict(input=str(self.mesh), qfx=str(self.root/"pipe.qfx"), draft=str(self.draft),
                      action="set_material", roles=dict(inlet="a", outlet="b", wall="c"),
                      digest=self.scope["_qfa_hash"](self.mesh),
                      zone=dict(name="fluid", cells=8, nodes=27, bbox=self.zone.aabb))
        self.state = dict(pid=os.getpid(), region="case_1", solver=dict(cores=2), next="set_material",
                          input=str(self.mesh), digest=self.a["digest"], roles=self.a["roles"])
        self.scope["_qfa_material"] = lambda *_: self.fail("校验未通过时不应写入")
        self.run_action = self.scope["_qfa_project"]

    def save_state(self, **changes):
        self.draft.write_text(json.dumps(dict(self.state, **changes)), encoding="utf8")

    def test_init_only_remembers_known_values_until_separate_actions(self):
        self.scope["_qfa_init"] = lambda args, model: dict(self.state)
        values = dict(density_kg_m3=997, viscosity_pa_s=0.00089, speed_m_s=0.01, gauge_pa=0)
        result = self.run_action(dict(self.a, action="init_project", **values))
        draft = json.loads(self.draft.read_text(encoding="utf8"))
        self.assertEqual(draft["suggested"], values)
        self.assertEqual(result["next"], "set_material")
        self.assertFalse(result["saved"])
        for key in values:
            self.assertNotIn(key, draft)
            self.assertNotIn(key, result)

    def test_foreign_pid_region_order_and_grid_are_refused(self):
        for delta in (dict(pid=-1), dict(region="another"), dict(next="save_project"), dict(digest="other")):
            self.save_state(**delta)
            with self.assertRaises(RuntimeError):
                self.run_action(self.a)
        self.save_state()
        self.zone.aabb = [0, 120, 0, 10, 0, 10]
        with self.assertRaisesRegex(RuntimeError, "范围"):
            self.run_action(self.a)
        self.mesh.write_bytes(b"changed")
        with self.assertRaisesRegex(RuntimeError, "发生变化"):
            self.run_action(self.a)

    def test_existing_project_results_and_busy_host_are_protected(self):
        self.save_state()
        self.model.currentResult = "result.dat"
        with self.assertRaises(RuntimeError):
            self.run_action(self.a)
        self.model.currentResult = ""
        existing = Path(self.a["qfx"])
        existing.write_bytes(b"untouched")
        with self.assertRaisesRegex(RuntimeError, "仅允许新工程"):
            self.run_action(self.a)
        self.assertEqual(existing.read_bytes(), b"untouched")
        self.scope["_qfa_status"] = lambda: {"state": "running"}
        with self.assertRaisesRegex(RuntimeError, "非空闲"):
            self.run_action(self.a)

    def test_draft_only_advances_after_success_and_manifest_is_exclusive(self):
        self.save_state()
        self.scope["_qfa_material"] = lambda a, d: d.update(next="convert_boundary")
        self.assertEqual(self.run_action(self.a)["next"], "convert_boundary")
        with self.assertRaisesRegex(RuntimeError, "按顺序"):
            self.run_action(self.a)
        with self.assertRaises(FileExistsError):
            self.scope["_qfa_publish"](self.draft, {}, new=True)
        self.assertEqual(json.loads(self.draft.read_text(encoding="utf8"))["next"], "convert_boundary")

    def test_readback_checks_type_units_and_wall(self):
        def scalar(value, unit):
            return dict(type=0, unitType=unit, const=[value])
        self.state.update(density_kg_m3=997, viscosity_pa_s=.00089, speed_m_s=.01, gauge_pa=0)
        mat = dict(id=2, density=scalar(997, 1280), viscosity=scalar(.00089, 11520))
        velocity = scalar(.01, 2304)
        fields = [dict(defineDirection=1, velocity=velocity), dict(staticP=scalar(0, 3328)), dict(slip=0)]
        patches = [dict(name=n, type=k, publicData=dict(momentum=m))
                   for n, k, m in zip("abc", [2, 6, 1], fields)]
        region = dict(name="case_1", material=2, bc=patches,
                      solver=dict(time=1, energy=False, turbModel=dict(type=1)),
                      operationCondition=dict(gravity=dict(on=False)))
        doc = dict(material=[mat], region=[region])
        check = self.scope["_qfa_check_boundaries"]
        self.assertIs(check(doc, self.state), region)
        for obj, key, bad in [(fields[2], "slip", 1), (patches[0], "type", 3),
                              (velocity, "unitType", 0), (velocity, "const", [1]),
                              (mat["density"], "const", [1.225]), (mat["viscosity"], "type", 1)]:
            with patch.dict(obj, {key: bad}), self.assertRaises(RuntimeError):
                check(doc, self.state)


if __name__ == "__main__":
    unittest.main(verbosity=2)
