# -*- coding: utf-8 -*-
"""末场 VTU 解码回归。只需要 Python 标准库，不加载厂商或 VTK 运行时。"""
import base64
import importlib.util
import struct
import tempfile
import unittest
import zlib
from pathlib import Path
from unittest.mock import patch

VALIDATOR = Path(__file__).resolve().parents[2] / "src/validators/field.py"
SPEC = importlib.util.spec_from_file_location("field_validator", VALIDATOR)
field = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(field)


def packed(values, word="I", endian="<", dtype="d", block=13):
    """按 VTK 约定分别编码头和数据；刻意使压缩块跨越浮点及 Base64 边界。"""
    raw = struct.pack(endian + dtype * len(values), *values)
    chunks = [zlib.compress(raw[i:i+block]) for i in range(0, len(raw), block)]
    sizes = [len(chunks), block, len(raw) % block, *map(len, chunks)]
    header = struct.pack(endian + word * len(sizes), *sizes)
    return base64.b64encode(header) + base64.b64encode(b"".join(chunks))


def vtu(values, *, wide=False, single=False):
    """两个压缩数组共享附加段，第二个字段使用非零编码偏移。"""
    fmt = dict(word="Q" if wide else "I", endian=">" if wide else "<",
               dtype="f" if single else "d")
    pressure = packed(values, **fmt)
    velocity = packed([0.125] * len(values), **fmt)
    order = "BigEndian" if wide else "LittleEndian"
    header = "UInt64" if wide else "UInt32"
    dtype = "Float32" if single else "Float64"
    return (f'<VTKFile type="UnstructuredGrid" byte_order="{order}" header_type="{header}" '
            f'compressor="vtkZLibDataCompressor"><UnstructuredGrid><Piece NumberOfCells="{len(values)}">'
            f'<CellData><DataArray Name="Pressure" type="{dtype}" format="appended" offset="0"/>'
            f'<DataArray Name="Velocity-Magnitude" type="{dtype}" format="appended" offset="{len(pressure)}"/>'
            '</CellData></Piece></UnstructuredGrid><AppendedData encoding="base64">\n_').encode() + (
                pressure + velocity + b"\n</AppendedData>\n</VTKFile>")


class FieldTest(unittest.TestCase):
    def read(self, payload, cells=5):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory, "field.vtu")
            path.write_bytes(payload)
            return field.read_xml(path, cells)

    def test_ascii(self):
        payload = (b'<VTKFile><UnstructuredGrid><Piece NumberOfCells="2"><CellData>'
                   b'<DataArray Name="p">-1.5 2.5</DataArray>'
                   b'</CellData></Piece></UnstructuredGrid></VTKFile>')
        self.assertEqual(self.read(payload, 2)["p"], dict(min=-1.5, max=2.5, count=2))

    def test_multiblock_compression(self):
        for wide in (False, True):
            for single in (False, True):
                result = self.read(vtu([-1, 2, 3, 4, 0.5], wide=wide, single=single))
                self.assertEqual(result["pressure"], dict(min=-1, max=4, count=5))
                self.assertEqual(result["velocitymagnitude"], dict(min=0.125, max=0.125, count=5))

    def test_without_pyexpat(self):
        with patch.object(field.ET, "fromstring", side_effect=ImportError("pyexpat")):
            result = self.read(vtu([1, 2, 3, 4, 5]))
            self.assertEqual(result["pressure"]["max"], 5)
            with self.assertRaises(ValueError):
                self.read(vtu([1, 2, 3, 4, 5]).replace(b"</Piece>", b"</Grid>"))

    def test_non_finite(self):
        for number in (float("nan"), float("inf"), -float("inf")):
            with self.assertRaisesRegex(ValueError, "NaN/Inf"):
                self.read(vtu([1, 2, number, 4, 5]))

    def test_invalid_offsets_or_size(self):
        data = vtu(range(5))
        for damaged in [data[:-8], data.replace(b'offset="0"', b'offset="-1"'),
                        data.replace(b"Velocity-Magnitude", b"Pressure"),
                        data.replace(b'Name="Pressure"', b'Name="Pressure" NumberOfComponents="3"')]:
            with self.assertRaises(ValueError):
                self.read(damaged)
        with self.assertRaises(ValueError):
            self.read(data, cells=4)

    def test_corrupted_compressed_payload(self):
        data = vtu(range(5))
        i = data.index(b"\n</AppendedData>") - 6
        damaged = data[:i] + (b"B" if data[i:i+1] == b"A" else b"A") + data[i+1:]
        with self.assertRaises((ValueError, zlib.error)):
            self.read(damaged)


if __name__ == "__main__":
    unittest.main(verbosity=2)
