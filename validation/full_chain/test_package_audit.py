"""离线迁移防护的普通 CI 用例；实包完整性另由 check_migration.py 在隔离副本复核。"""
from pathlib import Path
import importlib.util
import tempfile
import unittest

SCRIPT = Path(__file__).resolve().parents[1] / "pipeline/audit_package.py"
SPEC = importlib.util.spec_from_file_location("package_audit", SCRIPT)
audit = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(audit)


class PackageAudit(unittest.TestCase):
    def test_path_is_not_a_basename_search(self):
        self.assertEqual(audit.historical(r"C:\old\02_mesh\x.cgns", "C:/old"), "02_mesh/x.cgns")
        for value in ("../x", "C:/older/02_mesh/x.cgns", "C:/old/../x", r"\\server\share\x", "name:stream"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                audit.historical(value, "C:/old")

    def test_field_uses_signed_step_not_benchmark_iteration(self):
        for name, step in (("duct_demo-00086.dat", 86), ("zone-1-87.dat", 87), ("pipe-00089.dat", 89)):
            self.assertEqual(audit.signed_field(name, step), "03_project/" + name)
        for name, step in (("case-00000.dat", 0), ("case-00087.dat", 86), ("case-00087_0.dat", 87),
                           ("nested/pipe-89.dat", 89), ("../pipe-89.dat", 89), ("case-1.dat", True),
                           ("case-1.dat", 1.0), ("case-1.dat", -1), ("fluid-Residual.dat", 1)):
            with self.subTest(name=name, step=step), self.assertRaises(ValueError):
                audit.signed_field(name, step)

    def test_hash_binds_name_content_and_set(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            file = root / "data"
            file.write_bytes(b"123")
            _, anchor = audit.inventory(root)
            file.write_bytes(b"321")
            self.assertNotEqual(anchor, audit.inventory(root)[1])
            file.write_bytes(b"123")
            self.assertEqual(anchor, audit.inventory(root)[1])
            file.rename(root / "other")
            self.assertNotEqual(anchor, audit.inventory(root)[1])
            with self.assertRaises(ValueError):
                audit.audit(root, anchor)
