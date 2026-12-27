"""在单独临时目录构造反例，不更改原始案例或 ZIP。"""
from pathlib import Path
import argparse
import shutil
import tempfile
import sys
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
from audit_package import audit, inventory, historical, LEGACY_TREE, require


def refused(action, name):
    try:
        action()
    except (OSError, ValueError, KeyError):
        print("REJECT", name)
        return
    raise RuntimeError("未拒绝：" + name)


def exercise(source, anchor):
    files, digest = inventory(source)
    require(digest == anchor, "原始副本必须先满足独立摘要")
    with tempfile.TemporaryDirectory(prefix="qfa-audit-") as temp:
        root = Path(temp) / "移动目录"
        shutil.copytree(source, root)
        original = Path.open

        def guarded(path, *a, **kw):
            if not path.is_relative_to(root):
                raise AssertionError("请求读取包外文件")
            return original(path, *a, **kw)

        with patch.object(Path, "open", guarded):
            result = audit(root, anchor)
        require(result["iteration"] > 0 and result["images"] == 3, "证据不完整")
        require(inventory(root) == (files, digest), "复核改动了原件")
        print("PASS: moved, read only, no access outside package, members:", len(files))
        for raw in ["C:/old/../x", "D:/other/02_mesh/pipe.cgns", "//server/test", "C:/old/x:stream"]:
            refused(lambda: historical(raw, "C:/old"), raw)
        # 只操作 audit 已核对的案例内普通文件，不能按某次基准算例的固定步号选场。
        dat = root / result["field"]
        saved = dat.read_bytes()
        dat.unlink()
        refused(lambda: audit(root, anchor), "missing DAT")
        dat.write_bytes(bytes([saved[0] ^ 1]) + saved[1:])
        refused(lambda: audit(root, anchor), "same name and size, replaced DAT")
        dat.write_bytes(saved)
        check = next(root.glob("00_agent/checks/cgns-*.json"))
        import json
        record = json.loads(check.read_text(encoding="utf-8"))
        record["expected"] = "C:/foreign/02_mesh/pipe.expected.json"
        check.write_text(json.dumps(record), encoding="utf-8")
        # 即使测试夹具自己重算树摘要，也不可接受指向包外的历史路径。
        refused(lambda: audit(root, inventory(root)[1]), "foreign expected.json")
    require(inventory(source) == (files, digest), "源文件变化")
    print("PASS: source unchanged")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--sha256", default=LEGACY_TREE)
    opts = parser.parse_args()
    exercise(opts.directory, opts.sha256)
