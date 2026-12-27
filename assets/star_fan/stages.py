"""Read-only phase selection. Never infer process liveness or permission to launch from files."""

from contract import read

STAGES = ("reference", "build", "solve", "reopen", "compare")
HINTS = {
    "build": "核对网格分区、宏和 STAR 版本，保留建模现场。",
    "solve": "核对许可、内存、旋向、接口与求解日志，保留检查点。",
    "reopen": "保留已算末场，检查原生重开与报告定义，勿重新求解。",
}


def route(stage, state, action, next_step, *, verified=False):
    return {
        "workflow": "axial_fan_v1",
        "stages": list(STAGES),
        "stage": stage,
        "workflow_state": state,
        "action": action,
        "next": next_step,
        "field_verified": verified,
        "auto_resubmit": False,
    }


def observe(run):
    """Stop at the first broken dependency, even if a downstream file looks complete."""

    def observed(stage, state, action, text, status="unverified"):
        return dict(route(stage, state, action, text), status=status, read_only=True)

    def block(stage, text):
        return observed(stage, "blocked", "check_receipts", text + " 勿重投。", "failed")

    if not run.is_dir():
        return block("reference", "结果路径不是目录。")
    for index, name in enumerate(STAGES[1:-1], 1):
        folder = run / name
        later = (run / "field.json").exists() or any((run / k).exists() for k in STAGES[index + 1 : -1])
        try:
            if (folder / "exit.json").exists():
                code = read(folder / "exit.json")["code"]
                if type(code) is not int or code != 0:
                    return block(name, HINTS[name])
                start = read(folder / "started.json")
                if type(start["pid"]) is not int or start["pid"] <= 0:
                    return block(name, "阶段进程回执异常。")
                if name == "build" and not (folder / "verified.json").is_file():
                    if later:
                        return block(name, "缺少建模核验凭据。")
                elif name == "solve" and not all(
                    (folder / k).is_file() for k in ("terminal.sim", "evidence.tsv")
                ):
                    return block(name, "进程已退出，但缺少末场或监控。")
                elif name == "reopen":
                    if (run / "field.json").is_file():
                        return observed(
                            "compare",
                            "awaiting_review",
                            "verify_evidence",
                            "已有重开回执，请核验原件；退出码不代表验收。",
                        )
                else:
                    continue
        except (KeyError, TypeError, ValueError, OSError):
            return block(name, "回执不全或损坏。")
        if later:
            return block(name, "前置回执缺失，不能认定后续阶段有效。")
        return observed(
            name, "unconfirmed", "check_process", "核对本机进程与阶段回执，未核验末场，勿重投。"
        )
    raise RuntimeError("INVALID_STAGE")
