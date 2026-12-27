# -*- coding: utf-8 -*-
"""圆管分块结构网格回归。独立调用本机 Gmsh，不启动大模型、MCP 或求解器。"""
from collections import Counter
import importlib.util
import json
import math
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

import gmsh
import numpy as np

ROOT = Path(__file__).resolve().parents[2]
SKILL = ROOT / "assets/skills/freecad-gmsh-qflux"
GEO = SKILL / "assets/pipe_ogrid.geo"
# 随模板的默认尺寸，长度单位为 m。网格数量按截面块拓扑计算，不使用文件名推断。
RADIUS, LENGTH = 0.005, 0.12
CORE, RADIAL, LAYERS = 6, 4, 40
SECTION = CORE**2 + 4 * CORE * RADIAL
NODES = (SECTION + 2 * CORE + 1) * (LAYERS + 1)
BOUNDARIES = {"inlet": SECTION, "outlet": SECTION, "Wall": 4 * CORE * LAYERS}
FACES = np.array([[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4],
                  [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]])


class PipeCheck(unittest.TestCase):
    def test_structured_pipe(self):
        """检查块数、几何、共形性、每个物理面及生产版独立读取器。"""
        with tempfile.TemporaryDirectory() as tmp:
            work = Path(tmp)
            mesh = work / "pipe.msh"
            gmsh.initialize()
            try:
                gmsh.option.setNumber("General.Terminal", 0)
                gmsh.open(str(GEO))
                gmsh.model.mesh.generate(3)
                gmsh.write(str(mesh))
                tags, xyz, _ = gmsh.model.mesh.getNodes()
                points = dict(zip(tags, xyz.reshape(-1, 3)))
                types, ids, connectivity = gmsh.model.mesh.getElements(3)
                self.assertEqual(list(types), [5])  # MSH 5 = 一阶八节点六面体
                self.assertEqual(len(ids[0]), SECTION * LAYERS)
                blocks = [sum(map(len, gmsh.model.mesh.getElements(3, s)[1]))
                          for _, s in gmsh.model.getEntities(3)]
                self.assertCountEqual(blocks, [CORE**2 * LAYERS] + [CORE * RADIAL * LAYERS] * 4)
                cells = connectivity[0].reshape(-1, 8)
                used = np.array([points[t] for t in np.unique(cells)])
                self.assertEqual(len(used), NODES)
                self.assertEqual(len(np.unique(used.round(11), axis=0)), NODES)
                self.assertEqual(len(np.unique(used[:, 0].round(11))), LAYERS + 1)
                volumes = gmsh.model.mesh.getElementQualities(ids[0], "volume")
                self.assertGreater(min(volumes), 0)
                self.assertGreater(min(gmsh.model.mesh.getElementQualities(ids[0], "minDetJac")), 0)
                # 一阶壁面是内接正多边形而非真圆，比较解析多边形体积。
                n = 4 * CORE
                volume = LENGTH * RADIUS**2 * n * math.sin(2 * math.pi / n) / 2
                self.assertAlmostEqual(sum(volumes), volume, delta=volume * 1e-7)
                sides = Counter(tuple(sorted(f)) for f in cells[:, FACES].reshape(-1, 4))
                self.assertEqual(set(sides.values()), {1, 2})
                outside = {k for k, v in sides.items() if v == 1}
                counts = {}
                for _, tag in gmsh.model.getPhysicalGroups(2):
                    name = gmsh.model.getPhysicalName(2, tag)
                    counts[name] = 0
                    for surface in gmsh.model.getEntitiesForPhysicalGroup(2, tag):
                        typ, _, data = gmsh.model.mesh.getElements(2, int(surface))
                        self.assertEqual(list(typ), [3])  # MSH 3 = QUAD4
                        for face in data[0].reshape(-1, 4):
                            outside.remove(tuple(sorted(face)))
                            counts[name] += 1
                            pts = np.array([points[i] for i in face])
                            if name == "Wall":
                                np.testing.assert_allclose(np.linalg.norm(pts[:, 1:], axis=1), RADIUS)
                            else:
                                np.testing.assert_allclose(pts[:, 0], {"inlet": 0, "outlet": LENGTH}[name])
                self.assertEqual(counts, BOUNDARIES)
                self.assertFalse(outside)
            finally:
                gmsh.finalize()

            checker = work / "check.py"
            report = work / "result.json"
            shutil.copyfile(ROOT / "src/validators/mesh.py", checker)
            request = dict(case_dir=tmp, input=str(mesh), dimension=3, report=str(report))
            checker.with_suffix(".json").write_text(json.dumps(request), encoding="utf-8")
            subprocess.run([sys.executable, str(checker)], cwd=work, check=True, timeout=90)
            result = json.loads(report.read_text(encoding="utf-8"))
            self.assertTrue(result["valid"], result)
            self.assertEqual(result["nodes"], NODES)
            self.assertEqual(result["element_types"], {"Hexahedron 8": SECTION * LAYERS})
            self.assertAlmostEqual(result["min_volume"], float(min(volumes)), delta=1e-19)
            self.assertGreater(result["min_det_jac"], 0)
            sections = result["circular_sections"]
            for end in ("inlet", "outlet"):
                cap = sections[end]
                self.assertEqual(cap["axis"], 0)
                self.assertEqual(cap["edges"], 4 * CORE)
                self.assertAlmostEqual(cap["radius"], RADIUS, delta=1e-9)
                self.assertAlmostEqual(cap["area"], 2*CORE*math.sin(math.pi/(2*CORE))*RADIUS**2, delta=1e-11)
                self.assertGreater(1 - cap["area"] / (math.pi * RADIUS**2), 0.011)
            self.assertNotIn("Wall", sections)
            self.assertNotIn("units", result)  # 没有 manifest，不能推断原始长度单位。

    def test_handoff_never_guesses_tetrahedra_from_cell_count(self):
        """无拓扑类型的 QFLUX 回执仅说明单元总数，且边界数量不符仍须拒绝。"""
        spec = importlib.util.spec_from_file_location("handoff", SKILL / "scripts/qflux_handoff.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        data = dict(nodes=NODES, cells=SECTION * LAYERS,
                    bbox_m=[[0, -RADIUS, -RADIUS], [LENGTH, RADIUS, RADIUS]], boundaries=BOUNDARIES)
        zone = dict(id=1, name="fluid_main", cells=data["cells"], nodes=NODES,
                    bbox=[0, LENGTH, -RADIUS, RADIUS, -RADIUS, RADIUS],
                    surfaces=[dict(name=k, faces=v) for k, v in BOUNDARIES.items()])
        report = dict(zones=[zone], boundaries=[dict(name=k, zone_id=1) for k in BOUNDARIES])
        expected = dict(units="m", regions={"fluid_main": data})
        mod.validate(report, expected)
        self.assertEqual(report["validation"]["cells"], SECTION * LAYERS)
        self.assertNotIn("tetrahedra", report["validation"])
        zone["surfaces"][0]["faces"] -= 1
        with self.assertRaises(RuntimeError):
            mod.validate(report, expected)


if __name__ == "__main__":
    unittest.main(verbosity=2)
