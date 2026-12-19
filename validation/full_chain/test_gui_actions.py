# -*- coding: utf-8 -*-
"""离线校验固定动作的边界与求解状态规则；不连接 GUI，不提交计算。"""
import importlib.util
import json
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace as NS
import unittest
from unittest.mock import patch

MODULE = Path(__file__).resolve().parents[2] / "src/tools/solver/gui_actions.py"


class ActionsTest(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name)
        path = self.folder / "duct.qfx"
        path.write_bytes(b"fixture")
        self.args = {"qfx": str(path)}
        self.status = NS(State=3, TaskId=1, CurrentStep=-1, ExitCode=0)
        self.model = NS(currentCase=str(path), currentResult="", qxZoneMng=[1], regionMng=[1],
                        solverSet=NS(iteration=NS(folder=str(self.folder), name="duct")))
        self.cmd = NS(getSolverRunStatus=lambda: self.status)
        runtime = NS(getActiveModel=lambda: self.model)
        spec = importlib.util.spec_from_file_location("actions", MODULE)
        self.actions = importlib.util.module_from_spec(spec)
        with patch.dict(sys.modules, {"qfxPyApi": NS(qxcmd=self.cmd), "qfxPyApi.qxmod": NS(runtime=runtime)}):
            spec.loader.exec_module(self.actions)

    def test_previous_success_is_not_a_new_result(self):
        status = self.actions._qfa_status()
        self.assertIsNone(status["step"])
        self.assertNotEqual(status["next"], "qflux_verify")
        self.actions._qfa_prepare_start(self.args)
        (self.folder / "duct_data").mkdir()
        (self.folder / "duct_data/solver.log").write_text("previous job")
        with self.assertRaises(RuntimeError):
            self.actions._qfa_prepare_start(self.args)

    def test_running_failed_unknown_or_existing_data_refused(self):
        for state in [1, 2, 4, 99]:
            self.status.State = state
            with self.assertRaises(RuntimeError):
                self.actions._qfa_prepare_start(self.args)
        self.status.State = 0
        (self.folder / "duct-00001.dat").write_bytes(b"test")
        with self.assertRaises(RuntimeError):
            self.actions._qfa_prepare_start(self.args)

    def test_boundary_readback_rollback_and_unit_guard(self):
        condition = type("CBCVeloInlet", (), {})()
        self.model.boundaryMng = [NS(name="inlet", bCondition=condition)]
        field = {"type": 0, "unitType": 2304, "const": [0.01]}
        doc = {"region": [{"bc": [{"name": "inlet", "publicData": {
            "momentum": {"defineDirection": 1, "velocity": field}}}]}]}
        writes = []
        def record(path):
            writes.append(Path(path).name)
        self.cmd.ICmdExportCaseJson = lambda path: Path(path).write_text(json.dumps(doc), encoding="utf8")
        self.cmd.ICmdImportCaseJson = record
        data = dict(self.args, action="set_boundary", boundary="inlet", speed_m_s=0.01)
        self.assertFalse(self.actions._qfa_action(data)["changed"])
        self.assertFalse(writes)
        data["speed_m_s"] = 0.02
        with self.assertRaisesRegex(RuntimeError, "回读不匹配"):
            self.actions._qfa_action(data)
        self.assertEqual(writes, ["edit.json", "before.json"])
        field["unitType"] = 123
        with self.assertRaisesRegex(RuntimeError, "常量"):
            self.actions._qfa_action(data)
        self.assertEqual(len(writes), 2)

    def test_foreign_project_and_nonempty_mesh_refused(self):
        foreign = self.folder / "foreign.qfx"
        foreign.write_bytes(b"foreign")
        with self.assertRaises(RuntimeError):
            self.actions._qfa_action(dict(action="open_project", qfx=str(foreign)))
        with self.assertRaises(RuntimeError):
            self.actions._qfa_action(dict(action="import_mesh"))


if __name__ == "__main__":
    unittest.main(verbosity=2)
