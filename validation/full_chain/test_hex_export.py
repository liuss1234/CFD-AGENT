# -*- coding: utf-8 -*-
"""用真实 Gmsh 生成单区 HEX8，验证命名、单位和 CGNS 导出边界。"""
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import gmsh
import h5py
import numpy as np

SKILL = Path(__file__).resolve().parents[2] / "assets/skills/freecad-gmsh-qflux"
SCRIPT = SKILL / "scripts/export_hex_cgns.py"
BIN = os.environ.get("QFA_FREECAD_BIN")
SPEC = importlib.util.spec_from_file_location("hex_export", SCRIPT)
EXPORT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(EXPORT)


class HexExport(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        """刻意改变模板细分数，防止导出脚本写死默认节点数和面数。"""
        cls.tmp = tempfile.TemporaryDirectory()
        cls.addClassCleanup(cls.tmp.cleanup)
        cls.root = Path(cls.tmp.name)
        cls.source = cls.root / "02_mesh/short.msh"
        cls.source.parent.mkdir()
        geo = cls.source.with_suffix(".geo")
        template = (SKILL / "assets/pipe_ogrid.geo").read_text(encoding="utf-8")
        geo.write_text(template.replace("nx = 40;", "nx = 3;"), encoding="utf-8")
        gmsh.initialize([])
        try:
            gmsh.option.setNumber("General.Terminal", 0)
            gmsh.open(str(geo))
            gmsh.model.mesh.generate(3)
            gmsh.write(str(cls.source))
        finally:
            gmsh.finalize()

    def test_units_and_faces(self):
        """按实际输入单位缩放一次；从外表面而不是体单元编号推算边界。"""
        name, points, hexes, patches = EXPORT.read_mesh(self.source, "m")
        self.assertEqual(name, "fluid_main")
        self.assertEqual(hexes.shape, (396, 8))
        self.assertEqual({k: len(v) for k, v in patches.items()},
                         {"Wall": 72, "inlet": 132, "outlet": 132})
        mm = EXPORT.read_mesh(self.source, "mm")[1]
        np.testing.assert_allclose(mm, points * 0.001)

    def test_duplicate_and_missing_boundary_rejected(self):
        """体单元数正确也不能掩盖边界组重复和漏标。"""
        _, _, hexes, patches = EXPORT.read_mesh(self.source, "m")
        with self.assertRaisesRegex(ValueError, "重复"):
            EXPORT.named_faces(hexes, dict(patches, outlet=patches["inlet"]))
        with self.assertRaisesRegex(ValueError, "未命名"):
            EXPORT.named_faces(hexes, dict(patches, Wall=patches["Wall"][:-1]))

    @unittest.skipUnless(os.name == "nt" and BIN, "指定 QFA_FREECAD_BIN 后验证本机 VTK CGNS")
    def test_native_export_and_no_overwrite(self):
        """执行真实 CLI、读回字节及清单，并确认同名导出不覆盖旧文件。"""
        command = [sys.executable, str(SCRIPT), "02_mesh/short.msh", "--units", "m", "--freecad-bin", BIN]
        result = subprocess.run(command, cwd=self.root, capture_output=True, timeout=60)
        self.assertEqual(result.returncode, 0, result.stderr)
        paths = json.loads(result.stdout)
        dest = self.root / paths["input"]
        report = json.loads((self.root / paths["expected"]).read_text(encoding="utf-8"))
        digest = hashlib.sha256(dest.read_bytes()).hexdigest()
        self.assertEqual(report["sha256"], digest)
        self.assertEqual(report["exporter"]["python"]["version"], sys.version.split()[0])
        self.assertEqual(Path(report["exporter"]["python"]["executable"]).resolve(), Path(sys.executable).resolve())
        self.assertEqual(report["exporter"]["gmsh_api"], gmsh.__version__)
        self.assertEqual(report["artifact_type"], "file:mesh.cgns.single_hex8_m.v1")
        self.assertEqual(report["source_sha256"], hashlib.sha256(dest.with_suffix(".msh").read_bytes()).hexdigest())
        self.assertEqual(report["regions"]["fluid_main"]["cells"], 396)
        with h5py.File(dest, "r") as f:
            z = f["Flow/fluid_main"]
            self.assertEqual(set(z["ZoneBC"]), {"inlet", "outlet", "Wall"})
            self.assertEqual(z["fluid_cells/ data"][0], 17)
            self.assertEqual(z["Wall/ data"][0], 7)
            self.assertEqual(z["GridCoordinates/CoordinateX/ data"][()].max(), 0.12)
        retry = subprocess.run(command, cwd=self.root, capture_output=True, timeout=60)
        self.assertNotEqual(retry.returncode, 0)
        self.assertIn(b"FileExistsError", retry.stderr)
        self.assertEqual(hashlib.sha256(dest.read_bytes()).hexdigest(), digest)


if __name__ == "__main__":
    unittest.main(verbosity=2)
