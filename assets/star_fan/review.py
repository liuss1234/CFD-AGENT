"""Reconcile two native STAR processes; do not infer convergence from an exit code."""

import math
import re
from statistics import fmean

from contract import describe, digest, read, reference, render
from mesh import require

RESIDUALS = ("Continuity", "X-momentum", "Y-momentum", "Z-momentum", "Tke", "Tdr")
REPORTS = (
    "PressureIn",
    "TotalPressureIn",
    "MassIn",
    "PressureOut",
    "TotalPressureOut",
    "MassOut",
    "Mz",
)
FIELDS = ("Pressure", "Velocity", "TurbulentKineticEnergy", "TurbulentDissipationRate")
MESH_SHA = "391b99a66f605cb2dcec702e34d9f2468abe8fb3bbc3a4e4c0739c0d03da2292"


def close(a, b):
    return math.isclose(a, b, rel_tol=1e-9, abs_tol=1e-12)


def parse(text):
    fixed = {}
    series = {k: [] for k in RESIDUALS + REPORTS}
    for row in text.splitlines():
        key, *data = row.split("\t")
        require(len(data) in (1, 2), "TABLE_WIDTH")
        val = float(data[-1])
        require(math.isfinite(val), "NONFINITE: " + key)
        if len(data) == 1:
            require(key not in fixed, "DUPLICATE: " + key)
            fixed[key] = val
        else:
            require(key in series and float(data[0]) == len(series[key]) + 1, "STEP_GAP: " + key)
            series[key].append(val)
    n = fixed["Iteration"]
    require(n in range(200, 361, 40) and all(len(v) == n for v in series.values()), "INCOMPLETE_STEPS")
    for k in REPORTS:
        require(close(fixed[k], series[k][-1]), "REPORT_HISTORY_MISMATCH: " + k)
    for k in RESIDUALS:
        require(min(series[k]) >= 0 and fixed["Scale." + k] > 0, "INVALID_RESIDUAL: " + k)
    for k in FIELDS:
        lo, hi = fixed["Min." + k], fixed["Max." + k]
        require(lo < hi and (k == "Pressure" or lo >= 0), "FIELD_RANGE: " + k)
    return fixed, series


def reconcile(live, reopened):
    a, b = live
    c, d = reopened
    require(a.keys() == c.keys() and b.keys() == d.keys(), "READBACK_SCHEMA")
    for k, v in a.items():
        require(close(v, c[k]), "READBACK_VALUE: " + k)
    for k, v in b.items():
        require(
            len(v) == len(d[k]) and all(close(x, y) for x, y in zip(v, d[k])), "READBACK_SERIES: " + k
        )


def validate_settings(f, d):
    expected = {
        "Omega": d["omega"],
        "Density": d["density"],
        "Viscosity": d["viscosity"],
        "SetTotal": d["total_pa"],
        "SetMass": -d["density"] * d["fixed_m3_s"],
        "Interfaces": len(d["interfaces"]),
    }
    for k in ("axis", "origin"):
        expected.update({k.title() + str(i): v for i, v in enumerate(d[k])})
    for z in d["mesh"]["zone"]:
        expected["Cells." + z["name"]] = z["cell"]
        if z["name"] == d["rotor"]:
            for b in d["mesh"]["bc"]:
                n = b["name"]
                if b["zone"] == z["id"] and n in d["walls"]:
                    expected["Lab." + n] = int(d["walls"][n] == "LAB_FRAME")
    require(
        {k for k in f if k.startswith(("Cells.", "Lab."))}
        == {k for k in expected if k.startswith(("Cells.", "Lab."))},
        "TOPOLOGY",
    )
    for k, v in expected.items():
        require(close(f[k], v), "SETTING_MISMATCH: " + k)


def interfaces(log, d):
    counts = {b["name"]: b["count"] for b in d["mesh"]["bc"]}
    for a, b in d["interfaces"]:
        matches = re.findall(
            r"^" + re.escape(a) + r" .*?: (\d+) intersection faces \(conformal match\)",
            log,
            re.MULTILINE,
        )
        require(
            matches and all(int(x) == counts[a] == counts[b] for x in matches),
            "INTERFACE_COVERAGE: " + a,
        )


def stats(values, w):
    require(len(values) >= 2 * w > 0, "SHORT_HISTORY")
    a, b = values[-2 * w : -w], values[-w:]
    ma, mb = fmean(a), fmean(b)
    require(min(abs(ma), abs(mb)) > 1e-12, "NEAR_ZERO_MEAN: use absolute engineering scale")
    return {
        "last": b[-1],
        "mean": mb,
        "prev": 100 * (max(a) - min(a)) / abs(ma),
        "span": 100 * (max(b) - min(b)) / abs(mb),
        "drift": 100 * abs(ma - mb) / abs(mb),
    }


def evaluate(f, s, policy):
    w = policy["window"]
    rho, target = policy["density_kg_m3"], policy["fixed_outlet_m3_s"]
    flow = [-x / rho for x in s["MassIn"]]
    out = [x / rho for x in s["MassOut"]]
    dp = [y - x for x, y in zip(s["TotalPressureIn"], s["TotalPressureOut"], strict=True)]
    require(min(flow[-2 * w :] + out[-2 * w :]) > 0, "FLOW_DIRECTION: check signed mass outlet")
    imbalance = [
        100 * abs(x - y) / max(x, y) for x, y in zip(flow[-2 * w :], out[-2 * w :], strict=True)
    ]
    max_set = max(100 * abs(y - target) / target for y in out[-2 * w :])
    peak = max(RESIDUALS, key=lambda k: s[k][-1])
    measures = {k: stats(v, w) for k, v in [("q", flow), ("mz", s["Mz"]), ("dp", dp)]}
    issues = []
    if max_set > policy["mass_error_pct"]:
        issues.append("FLOW_SETPOINT")
    if max(imbalance) > policy["mass_error_pct"]:
        issues.append("MASS_BALANCE")
    if s[peak][-1] > policy["residual_limit"]:
        issues.append("RESIDUAL:" + peak)
    for k, gate in [("dp", "pressure_span_pct"), ("mz", "torque_span_pct"), ("q", "flow_span_pct")]:
        if max(measures[k][x] for x in ("prev", "span", "drift")) > policy[gate]:
            issues.append("UNSTABLE:" + k)
    return dict(
        n=int(f["Iteration"]),
        peak=s[peak][-1],
        equation=peak,
        mass=max(imbalance),
        last_mass=imbalance[-1],
        outlet_m3_s=out[-1],
        setpoint_error_pct=max_set,
        static_pa=f["PressureOut"] - f["PressureIn"],
        issues=issues,
        **measures,
    )


def compare(star, base, f):
    native = base["native"]
    reference_dp = native["total_pressure_rise_pa"]
    reference_static = native["static_pressure_rise_pa"]

    def metric(x, y):
        require(abs(y) > 1e-12, "ZERO_REFERENCE")
        return {"star": x, "qflux": y, "delta": x - y, "pct": 100 * (x - y) / abs(y)}

    rows = {
        "total_pa": metric(star["dp"]["last"], reference_dp),
        "static_pa": metric(star["static_pa"], reference_static),
        "moment_nm": metric(star["mz"]["last"], base["final"]["mz"]["last"]),
        "inlet_m3_s": metric(star["q"]["last"], -native["flux"]["Inlet"]["m3_s"]),
        "outlet_m3_s": metric(star["outlet_m3_s"], native["flux"]["Outlet"]["m3_s"]),
    }
    for side, patch in [("In", "Inlet"), ("Out", "Outlet")]:
        q = native["flux"][patch]
        rows["dynamic_" + side.lower() + "_pa"] = metric(
            f["TotalPressure" + side] - f["Pressure" + side], q["total_pa"] - q["static_pa"]
        )
    require(
        close(
            rows["total_pa"]["delta"],
            rows["static_pa"]["delta"]
            + rows["dynamic_out_pa"]["delta"]
            - rows["dynamic_in_pa"]["delta"],
        ),
        "PRESSURE_BUDGET",
    )
    return rows


def explain(star, rows, log):
    # Decompose the observed total-pressure difference before proposing a new solve.
    terms = {
        "静压升": rows["static_pa"]["delta"],
        "出口动压": rows["dynamic_out_pa"]["delta"],
        "入口动压（扣除）": -rows["dynamic_in_pa"]["delta"],
    }
    largest = max(terms, key=lambda x: abs(terms[x]))
    findings = [
        "同一体网格与两对共形接口已核对。固定流量不是自由送风量。",
        "总压升差分解（STAR − QFlux）："
        + "，".join(f"{k} {v:+.5f} Pa" for k, v in terms.items())
        + "。",
        "STAR 出口采用法向定质量流量，QFlux 采用定体积流量出流；标量工况一致不等于速度剖面一致。",
        "Realizable k-ε 的壁面处理和离散实现不同，残差归一化不能跨软件直接相减。",
    ]
    if star["issues"]:
        findings.insert(
            0, "未通过全部数值门槛，仅供诊断。先检查 " + ", ".join(star["issues"]) + "，不自动重投。"
        )
    if "MASS_BALANCE" in star["issues"] or "FLOW_SETPOINT" in star["issues"]:
        findings.append("先复核两端外法向净流量、密度及 60 CFM 设定，不将压升差归因于网格。")
    elif any(i.startswith("UNSTABLE:") for i in star["issues"]):
        findings.append("优先检查最近两个窗口的波动和漂移；监控未稳不应以末点给出性能结论。")
    elif abs(terms[largest]) > 1e-6:
        findings.append(
            "最大差值项是"
            + largest
            + "，这不是因果证明。"
            + (
                "下一步固定转速和流量，仅改变出口约束，比较同一上游内截面的动压与旋流。"
                if largest == "出口动压"
                else (
                    "下一步检查入口方向、压力基准与回流。"
                    if largest.startswith("入口")
                    else "下一步按入口、转子前后、出口逐段复核静压与壁面损失。"
                )
            )
        )
    if re.search("Wall distance limited", log):
        findings.append("STAR 触发壁面距离下限，先检查 Out 区近壁网格和 y+。")
    if rows["moment_nm"]["star"] * rows["moment_nm"]["qflux"] < 0:
        findings.append("扭矩反号，优先核对受力对象、旋向、正轴和五个受力面，不取绝对值掩盖差异。")
    return findings


def decisions(series, log, threshold):
    """Reconstruct the bounded controller decisions from independent monitor evidence."""
    n = len(series["Tke"])
    gates = re.findall(r"^L04 residual gate (\d+) (\S+)", log, re.MULTILINE)
    expected = list(range(200, n + 1, 40))
    require([int(i) for i, _ in gates] == expected, "GATE_HISTORY")
    trace = []
    for i, (_, raw) in zip(expected, gates, strict=True):
        equation = max(RESIDUALS, key=lambda k: series[k][i - 1])
        peak = series[equation][i - 1]
        require(close(float(raw), peak), "GATE_MISMATCH")
        action = "stop_target" if peak <= threshold else "stop_cap" if i == 360 else "extend"
        require((action == "extend") == (i < n), "UNEXPECTED_EXTENSION")
        trace.append({"step": i, "equation": equation, "peak": peak, "action": action})
    return trace


def check_live(solve, d, policy):
    log = (solve / "native.log").read_text(encoding="utf8", errors="replace")
    if re.search(
        r"(?:floating point exception|divergence detected|negative cell volume)", log, re.IGNORECASE
    ):
        raise ValueError("NATIVE_DIVERGENCE")
    interfaces(log, d)
    live = parse((solve / "evidence.tsv").read_text(encoding="utf8"))
    validate_settings(live[0], d)
    trace = decisions(live[1], log, policy["residual_limit"])
    return log, live, trace


def torque_evidence(root, base, d, rows, series, window):
    """Separate verified scope, observed evolution, and missing causal evidence."""
    path = root / "03_project/qflux_runs/job-fan03/region-00-Mz.dat"
    lines = path.read_text(encoding="ascii").splitlines()
    require(
        lines[0].strip() == "#moment unit: Nm"
        and lines[1].split()[::3] == ["#iter", "Total.z", "Press.z", "Visc.z"],
        "TORQUE_SCHEMA",
    )
    n, total, pressure, viscous = map(float, lines[-1].split()[::3])
    require(
        n == base["final"]["n"]
        and close(total, rows["moment_nm"]["qflux"])
        and math.isclose(total, pressure + viscous, abs_tol=1.1e-7, rel_tol=0),
        "TORQUE_BUDGET",
    )
    gap = rows["moment_nm"]["delta"]
    movement = max(series["Mz"][-2 * window :]) - min(series["Mz"][-2 * window :])
    return {
        "axis": d["moment_axis"],
        "origin": d["moment_origin"],
        "walls": d["moment_walls"],
        "same_sign": total * rows["moment_nm"]["star"] > 0,
        "qflux_pressure_nm": pressure,
        "qflux_viscous_nm": viscous,
        "star_components_available": False,
        "star_window_span_nm": movement,
        "gap_exceeds_star_window": abs(gap) > movement,
    }


def review(root, run, template):
    source, base, policy = reference(root)
    d = describe(source)
    require(
        read(run / "reference.json") == base
        and read(run / "policy.json") == policy
        and read(run / "contract.json") == d,
        "BASELINE_CHANGED",
    )
    build, solve, fresh = (run / n for n in ("build", "solve", "reopen"))
    before = read(build / "verified.json")
    after = read(run / "field.json")
    require(
        digest(run / "contract.json") == before["contract"]
        and digest(build / "input.qfx") == d["source_sha256"],
        "INPUT_DRIFT",
    )
    require(digest(build / "fan.msh") == before["mesh"] == MESH_SHA, "MESH_DRIFT")
    require(
        digest(build / "prepared.sim") == before["prepared"] == digest(solve / "start.sim"),
        "PREPARED_DRIFT",
    )
    require(
        digest(solve / "terminal.sim") == after["terminal"] == digest(fresh / "saved.sim"),
        "TERMINAL_DRIFT",
    )
    field = template("FanField.java")
    pids = []
    for folder, name, text, cores in [
        (build, "BuildFan.java", render(template("BuildFan.java"), d), 1),
        (solve, "FanField.java", field.replace("LIMIT = 0;", "LIMIT = 360;"), 4),
        (fresh, "FanField.java", field, 1),
    ]:
        start = read(folder / "started.json")
        pid = start["pid"]
        code = read(folder / "exit.json")["code"]
        require(
            type(pid) is int
            and pid > 0
            and type(code) is int
            and code == 0
            and type(start["cores"]) is int
            and start["cores"] == cores,
            "PROCESS_FAILED",
        )
        pids.append(pid)
        require(
            digest(folder / name) == start["macro"]
            and (folder / name).read_text(encoding="ascii") == text,
            "MACRO_DRIFT",
        )
    require(len(set(pids)) == 3, "REOPEN_NOT_INDEPENDENT")
    for key, folder in [("live", solve), ("reopen", fresh)]:
        require(digest(folder / "evidence.tsv") == after[key], "EVIDENCE_DRIFT: " + key)
    log, live, trace = check_live(solve, d, policy)
    f, s = parse((fresh / "evidence.tsv").read_text(encoding="utf8"))
    reconcile(live, (f, s))
    validate_settings(f, d)
    star = evaluate(f, s, policy)
    rows = compare(star, base, f)
    status = "diagnostic_only" if star["issues"] else "stable_operating_point"
    findings = explain(star, rows, log)
    torque = torque_evidence(root, base, d, rows, s, policy["window"])
    if not torque["same_sign"]:
        status = "diagnostic_only"
    else:
        scale = "大于" if torque["gap_exceeds_star_window"] else "不超过"
        findings.append(
            f"+Z 同向、同原点、同五个受力面。扭矩差的绝对值{scale} STAR 末两窗极差 "
            f"{torque['star_window_span_nm']:.3g} N·m。QFlux 有压力和黏性分项，STAR 仅有合力矩；"
            "先从已保存的场核对分项，不把差值归因于摩擦或盲目加步。"
        )
    return {
        "schema": "fan_compare_v1",
        "status": status,
        "field_verified": True,
        "auto_resubmit": False,
        "star": star,
        "qflux": base["final"],
        "metrics": rows,
        "probes": f,
        "findings": findings,
        "decisions": trace,
        "torque_evidence": torque,
        "pids": pids,
        "terminal_sha256": after["terminal"],
    }
