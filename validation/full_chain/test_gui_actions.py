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

    def test_only_one_residual_widget_can_supply_a_chart(self):
        """窗口不明确时不猜；用既有二进制夹具验证原尺寸导出参数，不生成图形。"""
        self.assertNotIn("offscreen", MODULE.read_text(encoding="utf8").lower())
        for names in ([], ["mass_inlet"], ["Residual", "残差"]):
            self.cmd.getChartWindowNames = lambda: names
            with self.assertRaisesRegex(RuntimeError, "唯一"):
                self.actions._qfa_chart(self.folder, 2)
        self.cmd.getChartWindowNames = lambda: ["mass_inlet", "Residual"]
        trace = []
        self.cmd.ICmdOpenChartWindow = lambda name: trace.append(("activate", name))
        self.cmd.ICmdOpenPostWindow = lambda window: trace.append(("restore", window))
        self.cmd.ChartWindowImageExportParameter = NS
        fixture = (MODULE.parents[3] / "assets/user.png").read_bytes()

        def export(p):
            trace.append(("export", p.WindowName))
            self.assertEqual((p.WindowName, p.Width, p.Height, p.Overwrite),
                             ("Residual", 0, 0, False))
            Path(p.FilePath).write_bytes(fixture)

        self.cmd.ICmdExportChartWindowImage = export
        chart = self.actions._qfa_chart(self.folder, 2)
        self.assertEqual(chart["source"], "ICmdExportChartWindowImage")
        self.assertEqual(Path(chart["path"]).read_bytes(), fixture)
        self.assertEqual(trace, [("activate", "Residual"), ("export", "Residual"), ("restore", 2)])
        self.cmd.ICmdExportChartWindowImage = lambda _: (_ for _ in ()).throw(RuntimeError("故障"))
        with self.assertRaisesRegex(RuntimeError, "故障"):
            self.actions._qfa_chart(self.folder, 2)
        self.assertEqual(trace[-2:], [("activate", "Residual"), ("restore", 2)])

    def test_closed_post_window_does_not_add_a_slice(self):
        """控件不可用时在改动模型之前停止。"""
        self.cmd.getPostCamera = lambda _: NS(WindowId=3)
        self.cmd.PostImageExportParameter = NS

        def closed(p):
            self.assertEqual((p.WindowId, p.ResolutionMode, p.UseOriginalScale), (3, 0, True))
            raise RuntimeError("窗口已关闭")

        self.cmd.ICmdExportPostImage = closed
        self.cmd.ICmdAddSliceFace = lambda _: self.fail("不应创建切片")
        dat = self.folder / "duct-89.dat"
        dat.write_bytes(b"field")
        self.model.currentResult = str(dat)
        self.model.scalarMng = [NS(fieldName="p")]
        self.model.qxZoneMng = [NS(aabb=(0, 1, 0, 1, 0, 1))]
        self.model.sliceFaceMng = NS(find=lambda _: None)
        args = dict(self.args, action="export_slice", dat=str(dat),
                    digest=self.actions._qfa_hash(dat), field="pressure",
                    operation_id="test", dest=str(self.folder / "images"), axis="x")
        with patch.dict(sys.modules, {"qfxPyApi.qxmod.post": NS(txSliceUIParam=NS)}):
            with self.assertRaisesRegex(RuntimeError, "窗口已关闭"):
                self.actions._qfa_action(args)
        self.assertFalse((self.folder / "images").exists())

    def test_failed_window_export_restores_view(self):
        """第二次 UI 导出失败时仍恢复相机及可见面，不显示原本隐藏的面。"""
        original = NS(WindowId=2)
        self.cmd.PostCameraParameter = NS
        self.cmd.PostImageExportParameter = NS
        self.cmd.ICmdSetPostFaceResultScalar = lambda names, number: None
        cameras, visible = [], []
        self.cmd.ICmdSetPostCamera = cameras.append
        self.cmd.ICmdSetPostVisible = lambda names, show: visible.append((names, show))
        face = NS(name="cut", attribute=NS(visible=True, scalarParamId=9), buildField=lambda: None)
        model = NS(zoneFaceMng=[NS(name="wall", attribute=NS(visible=True)),
                                NS(name="inlet", attribute=NS(visible=False))],
                   sliceFaceMng=[face], isoFaceMng=[], thresholdFaceMng=[], turbFaceMng=[])

        def failed(p):
            raise RuntimeError("窗口导出失败")

        self.cmd.ICmdExportPostImage = failed
        with self.assertRaisesRegex(RuntimeError, "窗口导出失败"):
            self.actions._qfa_window_fields(model, face, ["p"], {"p": NS(id=9)},
                                           2, [0, 0, 0], [1, 1, 1], self.folder,
                                           (original, {"height": 800, "width": 1200}))
        self.assertEqual(visible, [(["wall"], False), (["wall"], True)])
        self.assertIs(cameras[-1], original)
        self.assertFalse((self.folder / "pressure.png").exists())

    def test_cancel_requires_same_live_task_and_project(self):
        """取消必须得到厂商回执；同窗口切换任务号、工程或已结束时不能发出。"""
        calls = []
        self.cmd.cancelSolverRun = lambda task: calls.append(task) or True
        args = dict(self.args, action="cancel_solver", task_id=1)
        with self.assertRaises(RuntimeError):
            self.actions._qfa_action(args)
        self.status.State = 2
        with self.assertRaises(RuntimeError):
            self.actions._qfa_action(dict(args, task_id=2))
        with self.assertRaises(RuntimeError):
            self.actions._qfa_action(dict(args, qfx=str(self.folder / "other.qfx")))
        self.assertEqual(calls, [])
        receipt = self.actions._qfa_action(args)
        self.assertEqual(calls, [1])
        self.assertEqual(receipt, {"task": 1, "cancel_requested": True, "next": "solver_status"})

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
