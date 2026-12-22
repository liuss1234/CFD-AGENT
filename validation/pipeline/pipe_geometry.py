"""真机回归：用 FreeCAD 对导出的 STEP 回读，测得的尺寸交给 O 型网格模板。"""
import json
import math
from pathlib import Path
import FreeCAD as App
import Part

# 本次回归采用 mm，交接给 Gmsh 时显式换算为 m。
LENGTH_MM, RADIUS_MM = 120.0, 5.0
folder = Path(__file__).resolve().parent
doc = App.newDocument("Pipe")
fluid = doc.addObject("Part::Feature", "Fluid")
fluid.Shape = Part.makeCylinder(RADIUS_MM, LENGTH_MM, App.Vector(0, 0, 0), App.Vector(1, 0, 0))
doc.recompute()
doc.saveAs(str(folder / "pipe.FCStd"))
step = str(folder / "pipe.step")
fluid.Shape.exportStep(step)
shape = Part.read(step)
box = shape.BoundBox
if (len(shape.Solids) != 1 or not shape.isValid() or not shape.Solids[0].isClosed()
        or not math.isclose(shape.Volume, math.pi * RADIUS_MM**2 * LENGTH_MM, rel_tol=1e-7)
        or not math.isclose(box.YLength, box.ZLength, abs_tol=1e-5)):
    raise ValueError("STEP 回读为非有效直圆管实体")
with (folder / "dimensions.json").open("x", encoding="utf-8") as file:
    json.dump({"length_m": box.XLength / 1000, "radius_m": box.YLength / 2000}, file)
App.closeDocument(doc.Name)
