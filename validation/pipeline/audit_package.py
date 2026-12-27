"""离线审阅已解压的标准工程。只从包内读取字节，绝不运行包内脚本、查询原宿主或修复历史回执。"""
import argparse
import base64
import hashlib
import json
import math
import os
from pathlib import Path, PureWindowsPath
import re
import stat
import sys

# 由原始交付 ZIP 中 90 份文件的规范化相对文件名和内容摘要生成。新版使用包外的可信树摘要。
LEGACY_TREE = "02b072e44a77e7393e172f823175840e81f9b0d243ff34825c5f071dca972d5d"
MAX_FILES = 30000
MAX_JSON = 8 << 20
MAX_DEPTH = 30
CHUNK = 1 << 20


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def safe_name(name):
    """在所有平台都按 Windows 路径限制处理，拒绝盘符、流、重定向和目录穿越。"""
    require(isinstance(name, str) and name and "\\" not in name, "非规范相对路径")
    for part in name.split("/"):
        require(part not in ("", ".", "..") and ":" not in part and not part.endswith((" ", "."))
                and "\0" not in part and not PureWindowsPath(part).is_reserved(), "越界或保留文件名：" + name)
    return name


def signed_field(dat, step):
    """票据只能指向当前工程目录中的一个非零步末场；不猜测工程名、位数或步数。"""
    safe_name(dat)
    match = re.fullmatch(r"[^/]+-([0-9]+)\.dat", dat)
    require(match and type(step) is int and step > 0 and int(match[1]) == step,
            "初始化场、文件名或末步不符")
    return "03_project/" + dat


def historical(raw, prefix):
    """旧绝对路径仅作字符串比较，不 resolve、不 stat，也不在另一个目录查找同名文件。"""
    text = raw.replace("\\", "/")
    if text.startswith(prefix + "/"):
        text = text[len(prefix) + 1:]
    return safe_name(text)


def ordinary(path, directory=False):
    meta = path.lstat()
    require(not (getattr(meta, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT),
            "不接受重解析点：" + path.name)
    if directory:
        require(stat.S_ISDIR(meta.st_mode), "根目录不是普通目录")
    else:
        require(stat.S_ISREG(meta.st_mode) and meta.st_nlink == 1, "拒绝链接及特殊文件：" + path.name)


def inventory(root):
    """不跟随目录链接；独立核对每一个成员，既防同名替换，也防删减和夹带。"""
    digests, seen = {}, set()

    def walk(directory, depth):
        require(depth <= MAX_DEPTH, "目录层级超过上限")
        ordinary(directory, True)
        for entry in directory.iterdir():
            rel = safe_name(entry.relative_to(root).as_posix())
            require(rel.casefold() not in seen and len(seen) < MAX_FILES, "路径重名或成员过多")
            seen.add(rel.casefold())
            if stat.S_ISDIR(entry.lstat().st_mode):
                walk(entry, depth + 1)
            else:
                ordinary(entry)
                h = hashlib.sha256()
                with entry.open("rb") as stream:
                    for chunk in iter(lambda: stream.read(CHUNK), b""):
                        h.update(chunk)
                digests[rel] = h.hexdigest()

    walk(root, 0)
    material = json.dumps(digests, sort_keys=True, separators=(",", ":")).encode("ascii")
    return digests, hashlib.sha256(material).hexdigest()


def audit(root, anchor):
    files, tree = inventory(root)
    require(re.fullmatch("[0-9a-f]{64}", anchor) and tree == anchor, "与包外可信摘要不符：缺件、改名或内容变化")

    def data(name, limit=MAX_JSON):
        require(safe_name(name) in files, "缺少包内文件：" + name)
        file = root / name
        ordinary(file)
        require(file.stat().st_size <= limit, "回执过大")
        raw = file.read_bytes()
        require(hashlib.sha256(raw).hexdigest() == files[name], "读取期间文件变化")
        return raw

    def doc(name):
        return json.loads(data(name).decode("utf-8-sig"))

    def one(prefix, suffix):
        matches = [p for p in files if p.startswith(prefix) and p.endswith(suffix)]
        require(len(matches) == 1, "证据不唯一或缺失：" + suffix)
        return matches[0]

    base = doc("00_agent/case_state.json")["case_dir"].replace("\\", "/").rstrip("/")
    require(PureWindowsPath(base).is_absolute() and ".." not in base.split("/"), "历史案例根无效")
    job = doc("00_agent/pipeline/solve.json")
    status = doc("00_agent/pipeline/status.json")
    result = doc("00_agent/pipeline/result.json")
    native = doc("00_agent/pipeline/native.json")
    state = status["native"]
    require(job == result["run"] and job["run_id"] == status["run_id"] == native["run_id"]
            and job["host"] == native["host"] and state["task"] == result["native_task"]
            and state["state"] == "succeeded" and state["exit_code"] == 0, "任务不一致或未结束")
    qfx = safe_name(job["qfx"])
    dat = signed_field(result["dat"], result["monitors"]["iteration"])
    require(historical(state["project"], base) == qfx and historical(state["current_result"], base) == dat,
            "原生工程或末场位置不符")
    for name, key in [(dat, "dat_sha256"), (qfx, "qfx_sha256")]:
        require(files[name] == result[key] == native[key], "错误工程或末场")
        if job.get("dispatch_protocol") or key in status:
            require(status[key] == files[name], "与终态指纹不符")
    for key in ("geometry", "msh"):
        require(files[safe_name(job["sources"][key])] == job["sources"][key + "_sha256"], "几何或网格已变化")
    stamp = doc("00_agent/checks/cgns-" + job["mesh_sha256"] + ".json")
    for field, key in (("expected", "expected_sha256"), ("input", "mesh_sha256")):
        rel = historical(stamp[field], base)
        require(rel.startswith("02_mesh/") and files[rel] == job[key], "网格交接有误")
    setup = str(PureWindowsPath(qfx).with_suffix(".setup.json")).replace("\\", "/")
    require(files[setup] == job["setup_sha256"], "工况变化")
    field = doc(one("03_project/00_agent/validation/", "/check.result.json"))
    require(field["valid"] and field["kind"] == "field" and field["input_sha256"] == files[dat]
            and field["qfx_sha256"] == files[qfx] and historical(field["current_result"], base) == dat,
            "独立末场证据错配")
    m = result["monitors"]
    step = m["iteration"]
    for name, keys in (("mass_inlet", ["mass_in"]), ("mass_outlet", ["mass_out"]),
                       ("pressure_inlet", ["pressure_in"]), ("pressure_outlet", ["pressure_out"]),
                       ("Residual", ["continuity", "U.x", "U.y", "U.z"])):
        row = data(one("03_project/", "/monitor/" + m["region"] + "-" + name + ".dat")).strip().splitlines()[-1].split()
        values = m["residuals"] if name == "Residual" else m
        require(int(row[0]) == step and all(math.isclose(float(row[i + 1]), values[k], rel_tol=1e-12)
                                            for i, k in enumerate(keys)), "监测表末步或数值不符")
    require(math.isclose(abs(m["mass_in"] + m["mass_out"]) / abs(m["mass_in"]) * 100, m["imbalance_pct"])
            and math.isclose(m["pressure_in"] - m["pressure_out"], m["pressure_drop"]), "监测量计算有误")
    report = one("04_results/reports/", ".html")
    card = doc(report[:-5] + ".card.json")
    require(card["checks"]["execution"] == result and card["checks"]["native"] == native
            and card["run_id"] == job["run_id"], "复现卡不属于当前执行记录")
    page = data(report, 100 << 20)
    require({v["file"] for v in native["files"]} == {"speed.png", "pressure.png", "residual.png"}
            and len(native["files"]) == page.count(b"data:image/png;base64,") == 3, "原图不完整")
    for item in native["files"]:
        name = safe_name("04_results/slices/" + native["job_id"] + "/" + item["file"])
        require(files[name] == item["sha256"] and page.count(base64.b64encode(data(name, 32 << 20))) == 1,
                "原生图或 HTML 不符")
    missing = list(card.get("missing", []))
    if card["agent_version"] == "0.1.70":
        missing.append("旧卡未分别记录建网 CLI 和 Python 版本；只验原件，不以当前环境补写")
    return dict(status="verified", executable=False, files=len(files), tree_sha256=tree, version=card["agent_version"],
                iteration=step, field=dat, images=3, missing=missing, monitors=m)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="已解压案例根，不是旧机器上的绝对路径")
    parser.add_argument("--sha256", default=LEGACY_TREE, help="发布方独立保存的文件树摘要；默认上一版原始交付包")
    args = parser.parse_args()
    try:
        print(json.dumps(audit(args.directory, args.sha256), ensure_ascii=False))
    except (ValueError, OSError, ArithmeticError, KeyError, TypeError, IndexError, AttributeError) as exc:
        print(json.dumps(dict(status="invalid", executable=False, reason=str(exc)), ensure_ascii=False))
        sys.exit(2)
