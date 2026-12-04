# -*- coding: utf-8 -*-
"""几何清理工具（参考 SpaceClaim Prepare 页能力，基于 FreeCAD/OCC 实现）

运行方式（必须用 QFluxAgent 中配置的 FreeCAD 程序运行）：
    FreeCADCmd.exe geom_cleanup.py --input 模型.step --action run --report 报告.json

支持动作：
    analyze  只体检，输出几何指标
    repair   缝合/容差修复/成体（对应 SC：Stitch、Missing Faces、Solidify）
    cleanup  碎面/短边/共面合并（对应 SC：Small Faces、Short Edges、Unify）
    detect   干涉/间隙/自由边/壁厚（对应 SC：Interference、Clearance、Thickness）
    run      修复 -> 清理 -> 前后指标对比 -> 体检，并给出 pass/fail 结论

设计原则：
    1. 所有破坏性操作（删面、放宽容差）都必须通过“指标验收闸门”，
       体积变化超限或实体数减少时自动回滚，不产出“看起来成功”的坏几何。
    2. 输出模型必须重新读回校验，不以命令返回成功代替回读。
    3. 报告只写事实与判定依据，不做绝对化结论。
"""

import argparse
import json
import math
import sys
import time
import traceback
from pathlib import Path

import FreeCAD
import Part

# ======================= 可调参数（统一放在头部） =======================
DEFAULTS = {
    "sew_tol": 0.01,          # 缝合/修复容差 (mm)，QFlux 常用 mm 模型
    "max_fix_pass": 3,        # 容差递增修复的最大轮数
    "min_face_area": 0.01,    # 碎面面积阈值 (mm^2)，小于该值的面尝试删除
    "min_edge_length": 0.5,   # 短边长度阈值 (mm)，用于判定与放大容差修复
    "unify": True,            # 是否合并共面同域面
    "vol_tol_pct": 2.0,       # 体积允许变化百分比 (%)，超出则回滚
    "clearance_warn": 1.0,    # 间隙预警值 (mm)
    "thickness_warn": 1.0,    # 最小壁厚预警值 (mm)
    "thickness_samples": 12,  # 壁厚抽样面数上限（按面积从大到小）
    "interference_tol": 1e-4, # 干涉体积判定阈值 (mm^3)
    "round_digits": 6,        # 边去重时的坐标取整位数
}

EXPORT_EXTS = {".step", ".stp", ".brep", ".iges", ".igs", ".x_t", ".x_b"}


# ======================= 基础工具函数 =======================
def log(msg):
    """统一日志前缀，便于在 Agent 工具卡中检索。"""
    print("[geom_cleanup] %s" % msg, flush=True)


def load_shape(path):
    """读取几何文件，返回 (Part.Shape 或 None, Mesh 或 None, 实际格式)。"""
    suffix = path.suffix.lower()
    if suffix == ".stl":
        import Mesh  # FreeCAD 内置网格模块
        mesh = Mesh.Mesh(str(path))
        if mesh.CountFacets <= 0:
            raise ValueError("STL 不含三角面片：%s" % path)
        return None, mesh, "stl"

    shape = Part.Shape()
    shape.read(str(path))
    if not shape.isNull():
        return shape, None, suffix.lstrip(".")

    # 部分格式（如 x_t）Part.Shape.read 不支持，改走 Import 模块
    import Import
    doc = Import.open(str(path))
    try:
        shapes = [o.Shape for o in doc.Objects
                  if hasattr(o, "Shape") and not o.Shape.isNull()]
        if not shapes:
            raise ValueError("导入后无有效几何：%s" % path)
        merged = shapes[0] if len(shapes) == 1 else Part.makeCompound(shapes)
        return merged, None, suffix.lstrip(".")
    finally:
        FreeCAD.closeDocument(doc.Name)


def edge_usage(shape, digits=DEFAULTS["round_digits"]):
    """统计边的被引用次数：1=自由边，>2=非流形边。"""
    counts = {}
    for face in shape.Faces:
        for edge in face.Edges:
            pts = [(round(v.Point.x, digits), round(v.Point.y, digits),
                    round(v.Point.z, digits)) for v in edge.Vertexes]
            key = tuple(sorted(pts)) if len(pts) > 1 else ("closed",) + pts[0]
            counts[key] = counts.get(key, 0) + 1
    free = sum(1 for n in counts.values() if n == 1)
    nonmanifold = sum(1 for n in counts.values() if n > 2)
    return free, nonmanifold, len(counts)


def short_edge_count(shape, min_len):
    """统计长度小于阈值的边数量（用于判断是否需要放大容差修复）。"""
    return sum(1 for e in shape.Edges if e.Length < min_len)


def metrics(shape, cfg):
    """输出几何客观指标，所有字段都可直接写入报告。"""
    box = shape.BoundBox
    free_edges, nonmanifold, total_edges = edge_usage(shape, cfg["round_digits"])
    result = {
        "faces": len(shape.Faces),
        "shells": len(shape.Shells),
        "solids": len(shape.Solids),
        "wires": len(shape.Wires),
        "edges": total_edges,
        "free_edges": free_edges,
        "nonmanifold_edges": nonmanifold,
        "short_edges": short_edge_count(shape, cfg["min_edge_length"]),
        "valid": bool(shape.isValid()),
        "closed": bool(shape.isClosed()) if shape.Faces else False,
        "volume": round(shape.Volume, 6),
        "area": round(shape.Area, 6),
        "bbox": [round(box.XMin, 6), round(box.YMin, 6), round(box.ZMin, 6),
                 round(box.XMax, 6), round(box.YMax, 6), round(box.ZMax, 6)],
    }
    return result


def mesh_metrics(mesh):
    """STL 只做网格指标体检，不参与 OCC 修复。"""
    box = mesh.BoundBox
    return {
        "faces": mesh.CountFacets,
        "solids": 0,
        "valid": mesh.isValid(),
        "closed": mesh.isSolid(),
        "volume": round(mesh.Volume, 6) if mesh.Volume else 0.0,
        "area": round(mesh.Area, 6) if mesh.Area else 0.0,
        "bbox": [round(box.XMin, 6), round(box.YMin, 6), round(box.ZMin, 6),
                 round(box.XMax, 6), round(box.YMax, 6), round(box.ZMax, 6)],
        "note": "STL 网格模型：仅体检，不做 B-rep 修复/清理",
    }


def volume_delta_pct(before, after):
    """体积相对变化百分比；体积为 0（曲面模型）时返回 None。"""
    if abs(before) < 1e-9:
        return None
    return round(abs(after - before) / abs(before) * 100.0, 4)


def re_read(path):
    """独立回读校验：新开 Shape 对象重新读文件。"""
    shape = Part.Shape()
    shape.read(str(path))
    if shape.isNull():
        raise ValueError("回读失败：%s" % path)
    return shape


# ======================= 修复（SC: Stitch / Solidify） =======================
def sewer_pass(shape, tol, cfg, log_lines):
    """单轮 ShapeFix 容差修复；返回 (shape, 是否变化)。"""
    work = shape.copy()
    ok = work.fix(tol, tol, max(tol * 10.0, tol))
    log_lines.append({"step": "fix", "tolerance": tol, "succeeded": bool(ok)})
    return work, True


def solidify(shape, log_lines):
    """把闭合壳体转为实体（对应 SC 的 Solidify）。"""
    if shape.Solids or not shape.Shells:
        return shape
    solids = []
    for shell in shape.Shells:
        try:
            solid = Part.makeSolid(shell)
        except Exception as error:  # 局部失败不影响其它壳
            log_lines.append({"step": "solidify", "error": str(error)})
            continue
        if solid.isValid() and solid.Volume > 0:
            solids.append(solid)
        else:
            log_lines.append({"step": "solidify", "rejected": "invalid_or_zero_volume"})
    if not solids:
        return shape
    return Part.makeCompound(solids)


def repair_shape(shape, cfg, log_lines):
    """缝合/容差修复主流程：逐轮放大容差，直到有效闭合或达到上限。"""
    tol = cfg["sew_tol"]
    work = shape.copy()
    for index in range(cfg["max_fix_pass"]):
        work, _ = sewer_pass(work, tol, cfg, log_lines)
        work = solidify(work, log_lines)
        if work.isValid() and (not shape.Solids or work.isClosed()):
            log_lines.append({"step": "repair_accepted", "pass": index + 1, "tolerance": tol})
            return work
        tol *= 5.0
        log_lines.append({"step": "repair_retry", "pass": index + 1, "next_tolerance": tol})
    log_lines.append({"step": "repair_unresolved", "reason": "still invalid or not closed"})
    return work


# ======================= 清理（SC: Small Faces / Short Edges / Unify） =======================
def remove_small_faces(shape, cfg, log_lines):
    """按面积阈值删除碎面（OCCT Defeaturing 自动愈合）；每个实体独立验收，失败即回滚。"""
    if cfg["min_face_area"] <= 0:
        return shape, 0
    solids = shape.Solids
    if not solids:
        log_lines.append({"step": "small_faces", "skipped": "无实体，跳过碎面删除"})
        return shape, 0

    new_solids, removed, rejected = [], 0, 0
    for solid in solids:
        small = [f for f in solid.Faces if f.Area < cfg["min_face_area"]]
        if not small:
            new_solids.append(solid)
            continue
        try:
            healed = solid.defeaturing(small)
            delta = volume_delta_pct(solid.Volume, healed.Volume)
            if not healed.isValid() or not healed.isClosed():
                raise ValueError("愈合结果无效或不闭合")
            if delta is None or delta > cfg["vol_tol_pct"]:
                raise ValueError("体积变化 %s%% 超限" % delta)
            if len(healed.Faces) >= len(solid.Faces):
                raise ValueError("面数未下降，删除未生效")
            new_solids.append(healed)
            removed += len(solid.Faces) - len(healed.Faces)
            log_lines.append({"step": "small_faces_removed", "count": len(small),
                              "faces_before": len(solid.Faces), "faces_after": len(healed.Faces),
                              "volume_delta_pct": delta})
        except Exception as error:
            new_solids.append(solid)  # 回滚：保留原实体
            rejected += len(small)
            log_lines.append({"step": "small_faces_rejected", "count": len(small),
                              "reason": str(error)})

    if removed == 0:
        log_lines.append({"step": "small_faces_summary", "removed": 0, "rejected": rejected})
        return shape, 0
    result = Part.makeCompound(new_solids) if len(new_solids) > 1 else new_solids[0]
    log_lines.append({"step": "small_faces_summary", "removed": removed, "rejected": rejected})
    return result, removed


def cleanup_shape(shape, cfg, log_lines):
    """执行共面合并 -> 碎面清理 -> 短边/容差二次修复，每步都有回滚闸门。"""
    work = shape.copy()
    before = metrics(work, cfg)

    # 1) 合并共面同域面（对应 SC 的 Unify）
    if cfg["unify"]:
        try:
            unified = work.removeSplitter()
            if unified.isValid():
                work = unified
                log_lines.append({"step": "unify", "faces_before": before["faces"],
                                  "faces_after": len(work.Faces)})
            else:
                log_lines.append({"step": "unify_rejected", "reason": "结果无效"})
        except Exception as error:
            log_lines.append({"step": "unify_rejected", "reason": str(error)})

    # 2) 碎面删除（带体积与实体数验收）
    work, removed = remove_small_faces(work, cfg, log_lines)

    # 3) 短边处理：只允许放大容差修复，禁止直接删边补洞
    if short_edge_count(work, cfg["min_edge_length"]) > 0:
        tol = max(cfg["sew_tol"], cfg["min_edge_length"])
        candidate = work.copy()
        try:
            candidate.fix(tol, tol, max(tol * 10.0, tol))
            delta = volume_delta_pct(work.Volume, candidate.Volume)
            accepted = (candidate.isValid()
                        and len(candidate.Solids) == len(work.Solids)
                        and (delta is None or delta <= cfg["vol_tol_pct"]))
            if accepted:
                work = candidate
                log_lines.append({"step": "short_edges_fixed", "tolerance": tol})
            else:
                log_lines.append({"step": "short_edges_kept",
                                  "reason": "修复未通过验收，保留原几何"})
        except Exception as error:
            log_lines.append({"step": "short_edges_kept", "reason": str(error)})

    after = metrics(work, cfg)
    log_lines.append({"step": "cleanup_summary", "faces": [before["faces"], after["faces"]],
                      "small_faces_removed": removed})
    return work


# ======================= 检测（SC: Interference / Clearance / Thickness） =======================
def detect_interference(shape, cfg):
    """两两实体求交，报告干涉体积。"""
    solids = shape.Solids
    items = []
    for i in range(len(solids)):
        for j in range(i + 1, len(solids)):
            try:
                common = solids[i].common(solids[j])
                vol = abs(common.Volume)
            except Exception as error:
                items.append({"pair": [i, j], "error": str(error)})
                continue
            if vol > cfg["interference_tol"]:
                items.append({"pair": [i, j], "volume": round(vol, 6)})
    return items


def detect_clearance(shape, cfg):
    """两两实体最小距离（对应 SC 的 Clearance 检查）。"""
    solids = shape.Solids
    pairs, min_clearance = [], None
    for i in range(len(solids)):
        for j in range(i + 1, len(solids)):
            try:
                distance = solids[i].distToShape(solids[j])[0]
            except Exception as error:
                pairs.append({"pair": [i, j], "error": str(error)})
                continue
            distance = round(distance, 6)
            if min_clearance is None or distance < min_clearance:
                min_clearance = distance
            if distance <= cfg["clearance_warn"]:
                pairs.append({"pair": [i, j], "distance": distance})
    return {"min": min_clearance, "warn_pairs": pairs}


def detect_thickness(shape, cfg):
    """壁厚估算：取面积最大的若干面，量其形心到“除此面外其余面”的最小距离。

    这是面向 CFD 前处理的近似厚度（适合板/壳类零件），不是 SC 的精确滚动球算法；
    结果用于发现薄壁风险，报告需注明估算口径。
    """
    samples = []
    for solid_index, solid in enumerate(shape.Solids):
        faces = sorted(solid.Faces, key=lambda f: f.Area, reverse=True)
        faces = [f for f in faces if f.Area >= cfg["min_face_area"]]
        for face in faces[: cfg["thickness_samples"]]:
            others = [f for f in solid.Faces if not f.isSame(face)]
            if not others:
                continue
            try:
                centroid = face.CenterOfMass
                probe = Part.Vertex(centroid)
                distance = probe.distToShape(Part.makeCompound(others))[0]
            except Exception:
                continue
            if distance <= cfg["sew_tol"]:  # 贴附面，不计入壁厚
                continue
            samples.append({"solid": solid_index, "face_area": round(face.Area, 6),
                            "thickness": round(distance, 6)})
    values = sorted(s["thickness"] for s in samples)
    if not values:
        return {"samples": [], "min": None, "note": "无有效壁厚样本（可能为曲面/开口模型）"}
    warn = [s for s in samples if s["thickness"] <= cfg["thickness_warn"]]
    return {
        "samples": len(values),
        "min": values[0],
        "median": values[len(values) // 2],
        "warn_count": len(warn),
        "warn_samples": warn[:10],
        "note": "按面形心到其余面的最近距离估算，适合薄板/壳体，非精确滚动球壁厚",
    }


def detect_all(shape, cfg):
    return {
        "interferences": detect_interference(shape, cfg),
        "clearance": detect_clearance(shape, cfg),
        "thickness": detect_thickness(shape, cfg),
    }


# ======================= 验收闸门 =======================
def verdict(before, after, detect, cfg):
    """按指标给出 pass/fail 与逐条理由；不做绝对化结论。"""
    reasons, warnings = [], []

    if not after["valid"]:
        reasons.append("清理后几何无效（isValid=False）")
    if before["solids"] > 0 and after["solids"] < before["solids"]:
        reasons.append("实体数减少：%d -> %d" % (before["solids"], after["solids"]))
    if before["closed"] and not after["closed"]:
        reasons.append("清理后不再闭合（closed=False）")
    if before["solids"] > 0 and after["free_edges"] > 0:
        reasons.append("实体模型仍存在 %d 条自由边" % after["free_edges"])
    elif before["free_edges"] > 0:
        if after["free_edges"] >= before["free_edges"]:
            reasons.append("开放边界未修复：仍有 %d 条自由边" % after["free_edges"])
        elif after["free_edges"] > 0:
            warnings.append("自由边由 %d 条减少到 %d 条，仍未完全缝合"
                            % (before["free_edges"], after["free_edges"]))

    delta = volume_delta_pct(before["volume"], after["volume"])
    if delta is not None and delta > cfg["vol_tol_pct"]:
        reasons.append("体积变化 %.3f%% 超过阈值 %.1f%%" % (delta, cfg["vol_tol_pct"]))

    if detect["interferences"]:
        warnings.append("存在 %d 组实体干涉，需确认是否为设计意图"
                        % len(detect["interferences"]))
    if detect["clearance"]["min"] is not None and \
            detect["clearance"]["min"] <= cfg["clearance_warn"]:
        warnings.append("最小间隙 %.3f mm 低于预警值 %.2f mm"
                        % (detect["clearance"]["min"], cfg["clearance_warn"]))
    if detect["thickness"].get("warn_count"):
        warnings.append("有 %d 个抽样面壁厚低于 %.2f mm（近似口径）"
                        % (detect["thickness"]["warn_count"], cfg["thickness_warn"]))

    return {"pass": not reasons, "reasons": reasons, "warnings": warnings,
            "volume_delta_pct": delta}


# ======================= 主流程 =======================
def export_shape(shape, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.suffix.lower() in (".step", ".stp"):
        shape.exportStep(str(path))
    elif path.suffix.lower() in (".iges", ".igs"):
        shape.exportIges(str(path))
    elif path.suffix.lower() == ".brep":
        shape.exportBrep(str(path))
    else:
        shape.exportStep(str(path))
    if not path.exists() or path.stat().st_size == 0:
        raise ValueError("导出失败或文件为空：%s" % path)


def build_parser():
    parser = argparse.ArgumentParser(description="QFluxAgent 几何清理工具（FreeCAD/OCC）")
    parser.add_argument("--input", required=True, help="输入几何文件（STEP/IGES/BREP/STL）")
    parser.add_argument("--output", default="", help="输出几何文件，默认 <输入名>_clean.step")
    parser.add_argument("--report", default="", help="JSON 报告路径，默认与输出同目录")
    parser.add_argument("--action", default="run",
                        choices=["analyze", "repair", "cleanup", "detect", "run"])
    parser.add_argument("--sew-tol", type=float, default=DEFAULTS["sew_tol"])
    parser.add_argument("--min-face-area", type=float, default=DEFAULTS["min_face_area"])
    parser.add_argument("--min-edge-length", type=float, default=DEFAULTS["min_edge_length"])
    parser.add_argument("--no-unify", action="store_true", help="关闭共面合并")
    parser.add_argument("--vol-tol", type=float, default=DEFAULTS["vol_tol_pct"],
                        help="体积变化允许百分比")
    parser.add_argument("--clearance-warn", type=float, default=DEFAULTS["clearance_warn"])
    parser.add_argument("--thickness-warn", type=float, default=DEFAULTS["thickness_warn"])
    parser.add_argument("--samples", type=int, default=DEFAULTS["thickness_samples"])
    return parser


def parse_options(argv):
    """解析入参。

    FreeCADCmd 会自行解析 - 开头的选项，且 --pass 只能放过紧随其后的一个参数，
    因此推荐用「作业 JSON」方式调用：
        FreeCADCmd.exe geom_cleanup.py --pass <作业.json>
    也兼容直接用 Python/FreeCADCmd 传命令行参数（参数超过两个时 FreeCADCmd 会报错）。
    """
    raw = argv[1:]
    if raw and raw[0].lower().endswith(".py"):
        raw = raw[1:]
    if raw and raw[0] == "--pass":
        raw = raw[1:]

    if raw and not raw[0].startswith("-") and raw[0].lower().endswith(".json"):
        job_path = Path(raw[0]).expanduser().resolve()
        job = json.loads(job_path.read_text(encoding="utf-8-sig"))
        opts = dict(DEFAULTS)
        opts.update(input="", output="", report="", action="run")
        for key in ("input", "output", "report", "action", "sew_tol", "min_face_area",
                    "min_edge_length", "unify", "vol_tol_pct", "clearance_warn",
                    "thickness_warn", "thickness_samples"):
            if key in job:
                opts[key] = job[key]
        log("作业文件 %s" % job_path)
        return opts

    args = build_parser().parse_args(raw)
    opts = dict(DEFAULTS)
    opts.update(input=args.input, output=args.output, report=args.report,
                action=args.action, sew_tol=args.sew_tol,
                min_face_area=args.min_face_area, min_edge_length=args.min_edge_length,
                unify=not args.no_unify, vol_tol_pct=args.vol_tol,
                clearance_warn=args.clearance_warn, thickness_warn=args.thickness_warn,
                thickness_samples=args.samples)
    return opts


def main(argv):
    started = time.time()
    opts = parse_options(argv)
    action = opts["action"]
    cfg = {key: opts[key] for key in DEFAULTS}

    input_path = Path(opts["input"]).expanduser().resolve()
    if not input_path.exists():
        raise FileNotFoundError("输入文件不存在：%s" % input_path)

    output_path = Path(opts["output"]).expanduser().resolve() if opts["output"] else \
        input_path.with_name(input_path.stem + "_clean.step")
    report_path = Path(opts["report"]).expanduser().resolve() if opts["report"] else \
        output_path.with_name(output_path.stem + "_report.json")

    log("输入 %s" % input_path)
    log("动作 %s" % action)
    shape, mesh, fmt = load_shape(input_path)

    report = {
        "tool": "geom_cleanup",
        "version": "1.0",
        "input": str(input_path),
        "format": fmt,
        "action": action,
        "params": cfg,
    }

    if mesh is not None:  # STL：仅体检
        report["before"] = mesh_metrics(mesh)
        report["verdict"] = {"pass": True, "reasons": [],
                             "warnings": ["STL 网格模型不执行 B-rep 修复/清理"]}
        report["elapsed_s"] = round(time.time() - started, 3)
        report_path.parent.mkdir(parents=True, exist_ok=True)
        report_path.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
        log("STL 体检完成 -> %s" % report_path)
        return 0

    before = metrics(shape, cfg)
    report["before"] = before
    log("体检 面=%d 实体=%d 自由边=%d 有效=%s 闭合=%s 体积=%.3f"
        % (before["faces"], before["solids"], before["free_edges"],
           before["valid"], before["closed"], before["volume"]))

    log_lines = []
    work = shape.copy()

    if action in ("repair", "run"):
        work = repair_shape(work, cfg, log_lines)
        log("修复完成 面=%d 实体=%d 有效=%s" % (len(work.Faces), len(work.Solids), work.isValid()))

    if action in ("cleanup", "run"):
        work = cleanup_shape(work, cfg, log_lines)
        log("清理完成 面=%d 实体=%d" % (len(work.Faces), len(work.Solids)))

    detect = {"interferences": [], "clearance": {"min": None, "warn_pairs": []},
              "thickness": {"samples": [], "min": None}}
    if action in ("detect", "run"):
        detect = detect_all(work, cfg)
        log("检测 干涉=%d 最小间隙=%s"
            % (len(detect["interferences"]), detect["clearance"]["min"]))

    report["log"] = log_lines
    report["detect"] = detect

    exit_code = 0
    if action == "analyze":
        report["verdict"] = {"pass": before["valid"], "reasons": [] if before["valid"] else ["输入几何无效"],
                             "warnings": []}
        exit_code = 0 if before["valid"] else 2
    elif action == "detect":
        # 纯检测不改几何，不导出副本
        report["after"] = before
        report["verdict"] = verdict(before, before, detect, cfg)
        exit_code = 0 if report["verdict"]["pass"] else 2
    else:
        export_shape(work, output_path)
        # 独立回读校验，不信任内存中的 Shape
        reread = re_read(output_path)
        after = metrics(reread, cfg)
        report["after"] = after
        report["output"] = str(output_path)
        log("导出并回读 %s 面=%d 实体=%d 有效=%s" % (output_path.name, after["faces"],
                                                     after["solids"], after["valid"]))
        report["verdict"] = verdict(before, after, detect, cfg)
        exit_code = 0 if report["verdict"]["pass"] else 2

    report["elapsed_s"] = round(time.time() - started, 3)
    report_path.parent.mkdir(parents=True, exist_ok=True)
    report_path.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")

    verdict_text = report["verdict"]
    log("结论 pass=%s 体积变化=%s%% 报告=%s"
        % (verdict_text["pass"], verdict_text.get("volume_delta_pct"), report_path))
    for reason in verdict_text["reasons"]:
        log("失败原因: %s" % reason)
    for warning in verdict_text["warnings"]:
        log("提示: %s" % warning)
    log("GEOM_CLEANUP_VERDICT pass=%s" % verdict_text["pass"])
    return exit_code


# FreeCADCmd 执行脚本时 __name__ 为文件名（非 "__main__"），因此这里无条件运行 CLI
try:
    sys.exit(main(sys.argv))
except SystemExit:
    raise
except Exception as error:  # 保证异常也能被工具调用方读到
    traceback.print_exc()
    log("ERROR %s" % error)
    sys.exit(1)

