# -*- coding: utf-8 -*-
"""从单区 HEX8 的 MSH 生成保留命名边界的米制 CGNS 和独立回读清单。"""
import argparse
from collections import Counter
import ctypes as ct
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
import sys

import gmsh
import h5py
import numpy as np

# 只适配已验证的 FreeCAD 64 位 VTK 库，不能用相同文件扩展名猜测其他库的 ABI。
LIBRARY = "vtkcgns-9.3.dll"
SCALE = {"m": 1.0, "mm": 0.001}
# CGNS BCInflow、BCOutflow、BCWall；不将未知边界静默归类为壁面。
BOUNDARIES = {"inlet": 9, "outlet": 13, "Wall": 20}
HEXA_8, QUAD_4 = 17, 7
# 正向 HEX8 的外向面序。表面物理组仅用于识别归属，不信任其法向。
FACES = np.array([[0, 3, 2, 1], [4, 5, 6, 7], [0, 1, 5, 4],
                  [1, 2, 6, 5], [2, 3, 7, 6], [3, 0, 4, 7]])


def named_faces(hexes, groups):
    """外表面与三个物理组必须一一对应；拒绝非流形、重复、内部和遗漏面。"""
    if set(groups) != set(BOUNDARIES):
        raise ValueError("需要且仅支持 inlet、outlet、Wall 三个物理面组")
    sides = hexes[:, FACES].reshape(-1, 4)
    keys = [tuple(row) for row in np.sort(sides, axis=1)]
    counts = Counter(keys)
    if any(n > 2 for n in counts.values()):
        raise ValueError("非流形体网格")
    outside = {k: f for k, f in zip(keys, sides) if counts[k] == 1}
    patches = {}
    for name, faces in groups.items():
        if not len(faces):
            raise ValueError("空物理面组：" + name)
        oriented = []
        for row in np.sort(faces, axis=1):
            face = outside.pop(tuple(row), None)
            if face is None:
                raise ValueError("物理面重复或不是体单元外表面：" + name)
            oriented.append(face)
        patches[name] = np.array(oriented, dtype=np.int64)
    if outside:
        raise ValueError(f"还有 {len(outside)} 个外表面未命名")
    return patches


def read_mesh(path, units):
    """只读 MSH；稀疏节点号映射为 CGNS 的 1 基局部编号，长度转换一次。"""
    gmsh.initialize([])
    try:
        gmsh.option.setNumber("General.Terminal", 0)
        gmsh.open(str(path))
        model, mesh = gmsh.model, gmsh.model.mesh
        volumes = model.getPhysicalGroups(3)
        if len(volumes) != 1:
            raise ValueError("仅支持一个命名体区")
        zone = model.getPhysicalName(*volumes[0])
        if not re.fullmatch(r"[A-Za-z_][A-Za-z_0-9.-]{0,31}", zone):
            raise ValueError("体区名应为 1 至 32 字节的 ASCII 标识符")
        if set(model.getEntitiesForPhysicalGroup(*volumes[0])) != {i for _, i in model.getEntities(3)}:
            raise ValueError("存在不属于该命名体区的体实体")
        tags, xyz, _ = mesh.getNodes()
        points = xyz.reshape(-1, 3) * SCALE[units]
        index = {int(t): i for i, t in enumerate(tags, 1)}
        if not np.isfinite(points).all() or len(np.unique(points, axis=0)) != len(tags):
            raise ValueError("非有限或重合节点")

        def local(ids, width):
            return np.array([index[int(t)] for t in ids], dtype=np.int64).reshape(-1, width)

        types, ids, conn = mesh.getElements(3)
        if list(types) != [5] or not len(ids[0]):
            raise ValueError("体单元必须全部为一阶 HEX8")
        hexes = local(conn[0], 8)
        if len(np.unique(hexes)) != len(points):
            raise ValueError("存在未被体单元引用的节点")
        for measure in ("volume", "minDetJac", "minSICN"):
            quality = mesh.getElementQualities(ids[0], measure)
            if len(quality) != len(hexes) or not np.isfinite(quality).all() or min(quality) <= 0:
                raise ValueError("非正或无效的网格质量：" + measure)
        groups = {}
        for group in model.getPhysicalGroups(2):
            name = model.getPhysicalName(*group)
            if name in groups:
                raise ValueError("物理组重名：" + name)
            pieces = []
            for face in model.getEntitiesForPhysicalGroup(*group):
                types, _, conn = mesh.getElements(2, face)
                if list(types) != [3]:
                    raise ValueError("边界必须全部为一阶 QUAD4：" + name)
                pieces.append(local(conn[0], 4))
            groups[name] = np.vstack(pieces)
        return zone, points, hexes, named_faces(hexes, groups)
    finally:
        gmsh.finalize()


def write_cgns(path, freecad_bin, zone, points, hexes, patches, *, kinds=(HEXA_8, QUAD_4), bc_types=BOUNDARIES):
    """调用 VTK 前缀的 CGNS C API；本适配器使用 64 位 cgsize_t、双精度坐标。"""
    dll = freecad_bin / LIBRARY
    if os.name != "nt" or ct.sizeof(ct.c_void_p) != 8 or not dll.is_file():
        raise RuntimeError(f"需要 Windows x64 FreeCAD 的 {LIBRARY}，请核实 --freecad-bin")
    with os.add_dll_directory(str(freecad_bin)):
        lib = ct.CDLL(str(dll))
        lib.vtkcgns_cg_get_error.restype = ct.c_char_p

        def call(name, *args):
            if getattr(lib, "vtkcgns_cg_" + name)(*args):
                message = lib.vtkcgns_cg_get_error() or b"unknown CGNS error"
                raise RuntimeError(name + ": " + message.decode("utf-8", "replace"))

        # 指针与 cgsize_t 标量必须显式传递，避免被 ctypes 按默认 int 截断。
        size = ct.c_int64
        file_id, base, z, idx = (ct.c_int() for _ in range(4))
        call("set_file_type", 2)  # HDF5
        call("open", str(path).encode("utf-8"), 1, ct.byref(file_id))
        try:
            call("base_write", file_id, b"Flow", 3, 3, ct.byref(base))
            call("goto", file_id, base, b"end")
            call("dataclass_write", 2)
            call("units_write", 2, 2, 2, 2, 3)  # kg, m, s, K, rad
            dims = (size * 3)(len(points), len(hexes), 0)
            call("zone_write", file_id, base, zone.encode("ascii"), dims, 3, ct.byref(z))
            for axis, label in enumerate((b"CoordinateX", b"CoordinateY", b"CoordinateZ")):
                values = np.ascontiguousarray(points[:, axis], dtype=np.float64)
                call("coord_write", file_id, base, z, 4, label, ct.c_void_p(values.ctypes.data), ct.byref(idx))
            offset = 0
            for name, cells in [("fluid_cells", hexes), *patches.items()]:
                data = np.ascontiguousarray(cells, dtype=np.int64)
                first, last = offset + 1, offset + len(cells)
                kind = kinds[0] if name == "fluid_cells" else kinds[1]
                call("section_write", file_id, base, z, name.encode(), kind, size(first), size(last),
                     0, ct.c_void_p(data.ctypes.data), ct.byref(idx))
                if kind == kinds[1]:
                    limits = (size * 2)(first, last)
                    call("boco_write", file_id, base, z, name.encode(), bc_types[name],
                         4, size(2), limits, ct.byref(idx))
                    call("boco_gridlocation_write", file_id, base, z, idx, 4)  # FaceCenter
                offset = last
        finally:
            call("close", file_id)


def verify(path, zone, points, hexes, patches, *, kinds=(HEXA_8, QUAD_4)):
    """回读实际节点与拓扑，不用写入参数冒充输出；软件兼容性仍需 qflux_validate。"""
    with h5py.File(path, "r") as h:
        root = h["Flow"][zone]
        if list(root[" data"][()].ravel()) != [len(points), len(hexes), 0]:
            raise ValueError("CGNS 区规模不符")
        if h["Flow/DimensionalUnits/ data"][1].tobytes().strip() != b"Meter":
            raise ValueError("CGNS 长度单位不是米")
        for axis, letter in enumerate("XYZ"):
            coord = root[f"GridCoordinates/Coordinate{letter}/ data"][()].ravel()
            if not np.array_equal(coord, points[:, axis]):
                raise ValueError("CGNS 节点坐标改变：" + letter)
        offset = 0
        for name, cells in [("fluid_cells", hexes), *patches.items()]:
            section = root[name]
            kind = kinds[0] if name == "fluid_cells" else kinds[1]
            limits = [offset + 1, offset + len(cells)]
            if (int(section[" data"][()].ravel()[0]) != kind
                    or list(section["ElementRange/ data"][()].ravel()) != limits
                    or not np.array_equal(section["ElementConnectivity/ data"][()].ravel(), cells.ravel())):
                raise ValueError("CGNS 单元类型、范围或连接改变：" + name)
            if kind == kinds[1]:
                bc = root["ZoneBC"][name]
                if (list(bc["PointRange/ data"][()].ravel()) != limits
                        or bc["GridLocation/ data"][()].tobytes() != b"FaceCenter"):
                    raise ValueError("CGNS 边界归属改变：" + name)
            offset += len(cells)


def export(source, units, freecad_bin):
    """只接受案例 02_mesh 中的 MSH，两个文件均核验后再发布，拒绝覆盖。"""
    root = Path.cwd().resolve()
    source = source.resolve(strict=True)
    if (source.suffix.lower() != ".msh" or source.parent != root / "02_mesh"
            or not source.is_file()):
        raise ValueError("在案例根目录运行，输入须是本案例 02_mesh 下的 .msh 文件")
    target, manifest = source.with_suffix(".cgns"), source.with_suffix(".expected.json")
    if target.exists() or manifest.exists():
        raise FileExistsError("目标已存在；请从新的 MSH 文件名导出，勿覆盖旧结果")
    # 大文件按块建立来源指纹，禁止转换中途替换 MSH。
    def digest(path):
        h = hashlib.sha256()
        with path.open("rb") as stream:
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                h.update(block)
        return h.hexdigest()

    source_hash = digest(source)
    zone, points, hexes, patches = read_mesh(source, units)
    with tempfile.TemporaryDirectory(dir=source.parent) as tmp:
        tmpfile = Path(tmp) / "mesh.cgns"
        write_cgns(tmpfile, freecad_bin.resolve(), zone, points, hexes, patches)
        verify(tmpfile, zone, points, hexes, patches)
        region = dict(cells=len(hexes), nodes=len(points),
                      bbox_m=[points.min(axis=0).tolist(), points.max(axis=0).tolist()],
                      boundaries={k: len(v) for k, v in patches.items()})
        # 已复核拓扑、边界和米制坐标后才声明端口；不能从 .cgns 后缀猜测单元类型。
        if digest(source) != source_hash:
            raise ValueError("转换期间 MSH 已变化，未发布产物")
        report = dict(units="m", regions={zone: region}, source_sha256=source_hash,
                      artifact_type="file:mesh.cgns.single_hex8_m.v1",
                      exporter={"python": {"version": sys.version.split()[0], "executable": sys.executable},
                                "gmsh_api": getattr(gmsh, "__version__", None)},
                      sha256=digest(tmpfile))
        check = Path(tmp) / "expected.json"
        check.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
        # 同卷硬链接发布：若并发流程已写入同名文件则直接报错，绝不覆盖。
        os.link(tmpfile, target)
        try:
            os.link(check, manifest)
        except OSError:
            target.unlink()
            raise
    return dict(input=str(target.relative_to(root)), expected=str(manifest.relative_to(root)), **report)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("source", type=Path, help="02_mesh 下的单区 HEX8 MSH")
    parser.add_argument("--units", required=True, choices=tuple(SCALE), help="输入坐标实际单位")
    parser.add_argument("--freecad-bin", required=True, type=Path, help="已安装的 FreeCAD bin 目录")
    args = parser.parse_args()
    print(json.dumps(export(args.source, args.units, args.freecad_bin), ensure_ascii=False))


if __name__ == "__main__":
    main()
