"""桌面交互冒烟测试：真实 egui 窗口 + 内置本地模型/宿主桩，无外部依赖。"""
import argparse
import json
import os
from pathlib import Path
import queue
import subprocess
import tempfile
import threading
import time

TIMEOUT = 45
FRAMES = 5
COMPOSER = "h:chat.composer.input"
NAV = "h:widgets.nav."
WINDOW = "h:widgets.window."


# 中等尺寸切换记录实际逻辑点、DPI 和控件范围。仅诊断主动最小化时调用 Win32。
SPLIT_SIZE = (880, 720)
TOLERANCE = 2.0


def probe_minimized(pid, click):
    """只识别本脚本子进程的可见主窗口，主动最小化并还原，不操作其他窗口。"""
    import ctypes as c
    from ctypes import wintypes as w
    api = c.WinDLL("user32", use_last_error=True)
    api.SetThreadDpiAwarenessContext(c.c_void_p(-4))
    handles = []
    callback = c.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)
    api.GetWindowThreadProcessId.argtypes = (w.HWND, c.POINTER(w.DWORD))
    for function in (api.IsWindowVisible, api.IsIconic, api.GetDpiForWindow):
        function.argtypes = (w.HWND,)
    api.GetClientRect.argtypes = (w.HWND, c.POINTER(w.RECT))
    api.ShowWindowAsync.argtypes = (w.HWND, c.c_int)

    @callback
    def find(hwnd, _):
        owner = w.DWORD()
        api.GetWindowThreadProcessId(hwnd, c.byref(owner))
        if owner.value == pid and api.IsWindowVisible(hwnd):
            rect = w.RECT()
            factor = api.GetDpiForWindow(hwnd) / 96
            if api.GetClientRect(hwnd, c.byref(rect)) and abs(rect.right-SPLIT_SIZE[0]*factor) <= 3 and abs(rect.bottom-SPLIT_SIZE[1]*factor) <= 3:
                handles.append(hwnd)
        return True

    api.EnumWindows(find, 0)
    assert len(handles) == 1, handles
    hwnd, = handles
    dpi = api.GetDpiForWindow(hwnd)
    click("h:widgets.window_icon.minimize")
    try:
        for _ in range(40):
            time.sleep(0.05)
            if api.IsIconic(hwnd):
                break
        assert api.IsIconic(hwnd), "没有进入系统最小化状态"
        time.sleep(0.35)
        rect = w.RECT()
        assert api.GetClientRect(hwnd, c.byref(rect))
        print("PROBE", json.dumps(dict(iconic=True, dpi=dpi, client_px=[rect.right, rect.bottom],
              system_min_px=[api.GetSystemMetricsForDpi(k, dpi) for k in (57, 58)],
              logical=[v * 96 / dpi for v in (rect.right, rect.bottom)])), flush=True)
    finally:
        api.ShowWindowAsync(hwnd, 9)
        time.sleep(0.6)


def check_tasks(session: Path, pid, cycles, draft, state, click, call):
    """只在 --profile ui 创建的临时根目录放入模拟记录，绝不恢复用户案例。"""
    jobs = "h:chat.results.jobs."
    for _ in range(cycles):
        click(NAV + "results")
        _, keys = state("results")
        assert keys[jobs + "open_readonly"]["enabled"]
        assert not keys[jobs + "refresh"]["enabled"]
        click(NAV + "chat")
        _, keys = state("chat")
        assert keys[COMPOSER]["value"] == draft
    print("PASS: read-only entry without history, draft preserved", cycles, flush=True)

    # 与 main.rs 的隔离工作区约定一致。纯文本模型桩不会自行创建案例。
    case = session / "qflux-harness" / str(pid) / "工作台任务核查示例"
    agent = case / "00_agent"
    agent.mkdir(parents=True)
    history = agent / "session.jsonl"
    history.write_text(json.dumps({"role": "user", "text": "测试记录"}) + "\n", encoding="utf-8")
    (agent / "case_state.json").write_text(
        json.dumps({"updated_at": "2026-01-01 10:00:00", "stage_label": "求解计算"}), encoding="utf-8")
    runs = case / "03_project" / "qflux_runs"
    examples = {"demo-101": "finished", "demo-102": "failed", "demo-103": None}
    for job_id, status in examples.items():
        path = runs / ("job-" + job_id)
        path.mkdir(parents=True)
        record = {"job_id": job_id, "directory": str(path), "state": status}
        (path / "state.json").write_text(json.dumps(record) if status else "{", encoding="utf-8")

    def evidence():
        return {p: (p.read_bytes(), p.stat().st_mtime_ns) for p in runs.rglob("*") if p.is_file()}

    before = evidence()
    click(NAV + "history")
    state("history")
    click("h:projects.tools")
    state("history")
    click("h:projects.cases")
    _, keys = state("history")
    opener, = [k for k in keys if k.startswith("h:chat.history.case.") and k.endswith(".open")]
    assert keys[opener]["label"] == case.name
    click(opener)
    state("history")
    click("h:chat.history.continue")
    state("chat")
    click(NAV + "results")

    def expect_rows(expected):
        deadline = time.monotonic() + TIMEOUT
        prefix = jobs + "item."
        while True:
            _, nodes = state("results")
            rows = {k[len(prefix):] for k in nodes if k.startswith(prefix)}
            if jobs + "query" in nodes and nodes[jobs + "refresh"]["enabled"] and rows == expected:
                return
            if time.monotonic() >= deadline:
                raise AssertionError(("unexpected task rows", rows, expected, list(nodes)))
            time.sleep(0.1)

    expect_rows(set(examples))
    click(jobs + "filter.results")
    expect_rows(set())
    click(jobs + "filter.inspect")
    expect_rows(set(examples))
    click(jobs + "query")
    state("results")
    call("type", id=jobs + "query", text="DEMO-103")
    expect_rows({"demo-103"})
    click(jobs + "refresh")
    expect_rows({"demo-103"})
    assert evidence() == before
    print("PASS: history, filters, search and refresh; job records unchanged", flush=True)

    click(NAV + "chat")
    _, keys = state("chat")
    if not keys[COMPOSER]["value"]:
        click(COMPOSER)
        state("chat")
        call("type", id=COMPOSER, text="请确认已收到本次测试消息。")
        state("chat")
    click("h:chat.composer.send")
    deadline = time.monotonic() + TIMEOUT
    while time.monotonic() < deadline:
        time.sleep(0.25)
        s, keys = state("chat")
        if not s["busy"] and not keys[COMPOSER]["value"]:
            messages = [json.loads(line) for line in history.read_text(encoding="utf-8").splitlines()]
            if any(m.get("role") == "assistant" and "测试桩回放" in m.get("text", "") for m in messages):
                break
    else:
        raise RuntimeError("临时案例没有收到本机模型桩的回复")
    click(NAV + "results")
    _, keys = state("results")
    assert jobs + "open_readonly" in keys and evidence() == before
    print("PASS: mock reply recorded in test history, no solver job changes", flush=True)


def check_flow(session, state, click, call, result):
    """Hidden desktop only. Inspect a real receipt or a disposable candidate; never submit."""
    call("resize", w=1330, h=940)
    state("chat")
    click("h:flow.open")
    state()
    source = session / "intake"
    source.mkdir()
    project = source / "renamed.QFX"
    project.write_bytes(b"not a native project")
    out = session / "new-result"

    def fill(key, text):
        key = "h:flow." + key
        click(key)
        state()
        call("type", id=key, text=str(text))
        return state()[1]

    def inspect():
        click("h:flow.check")
        deadline = time.monotonic() + 60
        while time.monotonic() < deadline:
            time.sleep(0.35)
            _, nodes = state("chat")
            if "h:flow.status" in nodes and nodes["h:flow.check"]["enabled"]:
                return nodes["h:flow.status"]["label"], nodes
        raise TimeoutError("case flow")

    if not result:
        click("h:mission.open")
        nodes = state()[1]
        assert "h:mission.demand" in nodes and "h:mission.target" in nodes
        assert not nodes["h:mission.plan"]["enabled"]
        click("h:mission.open")
        state()
    fill("source", result or source)
    text, nodes = inspect()
    if result:
        assert "已完成" in text and "单元" in text and "h:flow.submit" not in nodes, text
        if (result / "authorization.json").is_file():
            assert "h:mission.report" in nodes and "计划指纹" in text, text
            def snap(name):
                call("screenshot", path=str(session.parent / (name + ".png")))
            def expect(*ids):
                _, current = state("chat")
                assert all(key in current for key in ids), (ids, sorted(current))
                return current
            assert all(f"h:studio.tab.{i}" in nodes for i in range(5))
            assert "h:studio.warning" in nodes and "h:studio.decision.5" in nodes
            snap("overview")
            click("h:studio.tab.1")
            if (result / "plan.json").is_file() and json.loads((result / "plan.json").read_text(encoding="utf8"))["kind"] == "step":
                expect("h:studio.mesh.0", "h:studio.mesh.1", "h:studio.mesh.2")
                click("h:studio.mesh.2")
                expect("h:studio.mesh.2")
                snap("section")
                click("h:studio.mesh.0")
            for page, title in [(2, "conditions"), (3, "monitor"), (4, "report")]:
                click(f"h:studio.tab.{page}")
                now = expect("h:mission.report")
                assert "h:flow.submit" not in now
                if page == 3:
                    sample = now["h:studio.samples"]["label"]
                    assert ("仅有末步" in sample) == ("STAR-CCM+" in text), sample
                snap(title)
            click("h:studio.chat")
            expect(COMPOSER)
            click("h:studio.decisions")
            expect("h:studio.decision.2")
            click("h:studio.theme")
            expect("h:studio.decision.4")
            snap("dark")
            click(NAV + "history")
            _, project = state("history")
            assert all("h:projects." + k in project for k in ["tools", "filter", "all", "attention", "running"])
            assert NAV + "results" not in project and NAV + "library" not in project
            click("h:projects.running")
            state("history")
            click("h:projects.all")
            state("history")
            click("h:widgets.nav.library")
            _, entries = state("library")
            if "h:studio.filter.1" in entries:
                click("h:studio.filter.1")
                state("library")
                snap("library")
            click("h:widgets.nav.workbench")
            expect("h:mission.report")
            print("PASS: Local09 navigation, graph truth, decisions, chat, theme, library")
        print("PASS: native case read-only", text)
        return
    assert "QFlux" in text and "待确认" in text and not nodes["h:flow.submit"]["enabled"], text
    nodes = fill("output", out)
    assert nodes["h:flow.confirm"]["enabled"] and not nodes["h:flow.submit"]["enabled"]
    click("h:flow.confirm")
    assert state()[1]["h:flow.submit"]["enabled"]
    nodes = fill("output", "2")
    assert not nodes["h:flow.submit"]["enabled"]
    (source / "second.sim").write_bytes(b"another test input")
    text, nodes = inspect()
    assert "2 个候选" in text and "h:flow.submit" not in nodes, text
    assert not out.exists() and not (session / "new-result2").exists()
    print("PASS: single input, consent reset, ambiguity, no launch")


def check_star(session, state, click, call):
    """Hidden mock desktop only. Never press submit or start a vendor process."""
    call("resize", w=1280, h=840)
    _, nodes = state("chat")
    assert "h:star.open" in nodes
    click("h:star.open")
    _, nodes = state()
    assert not nodes["h:star.submit"]["enabled"]
    def fill(name, text):
        key = "h:star." + name
        click(key)
        state()
        call("type", id=key, text=text)
        return state()[1]
    fill("exe", str(session / "starccm+.exe"))
    fill("input", str(session / "mock.sim"))
    fill("root", str(session))
    nodes = fill("job", "review")
    assert nodes["h:star.confirm"]["enabled"] and not nodes["h:star.submit"]["enabled"]
    click("h:star.confirm")
    _, nodes = state()
    assert nodes["h:star.submit"]["enabled"]
    nodes = fill("job", "2")
    assert not nodes["h:star.submit"]["enabled"] and not (session / "03_project").exists()
    print("PASS: STAR form, consent cleared on change, no action")


def check_fan(expected, state, click, call):
    """Inspect the configured workflow. No submit call, even for a ready plan."""
    call("resize", w=1280, h=870)
    _, nodes = state("chat")
    assert "h:star.fan" in nodes and "h:star.fan.run" not in nodes
    click("h:star.fan")
    deadline = time.monotonic() + 300
    while time.monotonic() < deadline:
        time.sleep(1)
        _, nodes = state("chat")
        if nodes["h:star.fan"]["enabled"] and "h:star.fan.result" in nodes:
            break
    else:
        raise TimeoutError("AxialFan review")
    text = nodes["h:star.fan.result"]["label"]
    if expected == "ready":
        assert "等待确认" in text and not nodes["h:star.fan.run"]["enabled"]
        click("h:star.fan.confirm")
        _, nodes = state("chat")
        assert nodes["h:star.fan.run"]["enabled"]
        click("h:star.fan.confirm")
        _, nodes = state("chat")
        assert not nodes["h:star.fan.run"]["enabled"]
        assert not Path(os.environ["QAGENT_FAN_RESULT"]).exists()
    else:
        assert "h:star.fan.run" not in nodes and "h:star.fan.confirm" not in nodes
        if expected == "completed":
            assert all(k in text for k in ("流程完成", "末场重开", "总压升", "扭矩")), text
        else:
            assert "未核验" in text and "勿重投" in text, text
    print("PASS: AxialFan", expected, text, flush=True)


def check(exe: Path, output: Path, cycles=1, probe=False, scale=None, tasks_only=False, star_only=False, fan_expect=None, flow_only=False, flow_result=None) -> None:
    output.mkdir(parents=True, exist_ok=True)
    # 隔离当前用户配置、临时工作区及示例方案；不接触真实模型、原工程和求解器。
    session = Path(tempfile.mkdtemp(prefix="ui-", dir=output))
    profile = session / "QFluxAgent"
    profile.mkdir()
    (profile / "config.json").write_text(
        json.dumps({"theme": "qflux" if flow_only else "dark", "workspace": str(session / "cases"),
                    "always_on_top": False, "llm": {"base_url": "http://127.0.0.1:1/v1"}}), encoding="utf-8")
    env = dict(os.environ, APPDATA=str(session), TMP=str(session),
               TEMP=str(session), TMPDIR=str(session), XDG_CONFIG_HOME=str(session))
    replies = queue.Queue()
    args = [str(exe), "--test-harness", "--profile", "ui", "--scenario", "text"]
    if flow_only:
        env["QAGENT_QFLUX_HOME"] = str(session / "missing-qflux")
        env.pop("QAGENT_FLOW_EXAMPLE", None)
    if not probe:
        args.append("--hidden")
    if fan_expect:
        # A mock install path gives us a second guard against native execution.
        env["QAGENT_STAR_HOME"] = str(session / "nonexistent-star")
    else:
        for key in ("QAGENT_FAN_PYTHON", "QAGENT_FAN_REFERENCE", "QAGENT_FAN_RESULT"):
            env.pop(key, None)
    if tasks_only or star_only:
        env.pop("QAGENT_STAR_HOME", None)
    with (session / "stderr.log").open("wb") as log, subprocess.Popen(
        args, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log
    ) as app:
        def pump():
            for line in app.stdout:
                replies.put(line)
            replies.put(None)

        threading.Thread(target=pump, daemon=True).start()
        request_id = 0

        def call(tool, **args):
            nonlocal request_id
            request_id += 1
            message = dict(jsonrpc="2.0", id=request_id, method="tools/call",
                           params=dict(name="harness_" + tool, arguments=args))
            app.stdin.write((json.dumps(message) + "\n").encode())
            app.stdin.flush()
            response = replies.get(timeout=TIMEOUT)
            if not response:
                raise RuntimeError(f"窗口已退出，请查阅 {session / 'stderr.log'}")
            body = json.loads(response)["result"]
            content = body["content"][0]["text"]
            if body["isError"]:
                raise RuntimeError(f"{tool}: {content}")
            return json.loads(content)

        def state(expected=None):
            s = call("wait", frames=FRAMES)
            keys = {n["id"]: n for n in s["nodes"]}
            print(s["view"], s["window"], "busy:", s["busy"], "collapsed:", s["collapsed"], flush=True)
            assert not s["duplicate_ids"], s["duplicate_ids"]
            assert s["mock_model"] == "harness"
            if expected:
                assert s["view"] == expected, list(keys)
            return s, keys

        def click(key):
            if key in [NAV+"results", NAV+"library"]:
                _, entries = state()
                if "h:projects.tools" not in entries:
                    click(NAV+"history")
                    _, entries=state("history")
                if key not in entries:
                    click("h:projects.tools")
                    state("history")
            hit = call("click", id=key)
            print("CLICK", key, hit.get("pos"), flush=True)

        def await_window(matches):
            # Windows can deliver WM_SIZE after the harness returns its first
            # frames, especially on a loaded machine. Check the real viewport.
            end = time.monotonic() + TIMEOUT
            while True:
                s, keys = state()
                if matches(s["window"]):
                    return s, keys
                if time.monotonic() >= end:
                    raise TimeoutError(s["window"])
                time.sleep(0.1)

        def shot(name):
            call("screenshot", path=str(output / (name + ".png")))

        try:
            _, keys = state("chat")
            assert COMPOSER in keys
            if flow_only:
                check_flow(session, state, click, call, flow_result)
                return
            if fan_expect:
                check_fan(fan_expect, state, click, call)
                return
            if star_only:
                check_star(session, state, click, call)
                return
            # 从用户可见的网格示例填入，不依赖前台输入法和剪贴板。
            click("h:chat.examples.mesh")
            _, keys = state("chat")
            typed = keys[COMPOSER]["value"]
            assert "网格" in typed, typed
            if tasks_only:
                check_tasks(session, app.pid, cycles, typed, state, click, call)
                return
            call("resize", w=1280, h=800)
            await_window(lambda w: abs(w["w"]-1280) <= TOLERANCE)
            _, keys = state("chat")
            assert keys[COMPOSER]["value"] == typed
            assert "h:plans.new" in keys
            # A rejected capture must clear the pending reply and leave the next frame usable.
            invalid = session / "outside.png"
            try:
                call("screenshot", path=str(invalid), crop=[0, 0, 100000, 100000])
            except RuntimeError as exc:
                if "裁剪区域越界" not in str(exc):
                    raise
            else:
                raise AssertionError("越界截图应被拒绝")
            assert not invalid.exists()
            shot("native-home")
            print("PASS: rejected out-of-bounds capture, next screenshot succeeded", flush=True)
            click("h:workbench.hide_advisor")
            _, keys = state("workbench")
            assert COMPOSER not in keys
            click(NAV + "chat")
            _, keys = state("chat")
            assert keys[COMPOSER]["value"] == typed
            click("h:plans.new")
            _, keys = state("plans")
            for target in ["Qflux", "Fluent", "Star", "Foam"]:
                assert "h:plans.target." + target in keys
            for target in ["Fluent", "Star", "Foam"]:
                click("h:plans.target." + target)
                _, keys = state("plans")
                assert "h:plans.save" in keys and COMPOSER not in keys
            shot("native-plan")
            click("h:plans.save")
            s, keys = state("plans")
            assert "h:plans.save" not in keys and not s["busy"]
            files = list(session.rglob("solver-plans/*.json"))
            assert len(files) == 1, files
            data = json.loads(files[0].read_text(encoding="utf-8"))
            assert data["executable"] is False
            assert data["target"]["backend"] == "OpenFOAM" and data["target"]["mode"] == "batch"
            for view in ["settings", "history", "results"]:
                click(NAV + view)
                state(view)
            click(NAV + "workbench")
            _, keys = state("chat")
            assert keys[COMPOSER]["value"] == typed
            def verify_split(view):
                s, active = state(view)
                win = s["window"]
                assert not s["collapsed"] and not win.get("minimized") and not win.get("layout_suspended"), win
                assert abs(win["w"] - SPLIT_SIZE[0]) <= TOLERANCE and abs(win["h"] - SPLIT_SIZE[1]) <= TOLERANCE, win
                if scale is not None:
                    assert abs(win["scale"] - scale) < 0.01, win
                required = [NAV + "chat", NAV + "workbench", WINDOW + "float", "h:plans.new"]
                if view == "chat":
                    required += [COMPOSER, "h:chat.composer.send", "h:chat.welcome.logo"]
                    required += ["h:chat.examples." + key for key in ("geometry", "mesh", "solve_post", "full_flow")]
                    # 窗口内不等于可见：标志和任务卡也必须完整位于阶段条、输入区之间。
                    top = active["h:chat.welcome.logo"]["rect"][1]
                    _, last_y, _, last_h = active["h:chat.examples.full_flow"]["rect"]
                    bottom = active[COMPOSER]["rect"][1] - 42
                    assert top >= 100 and last_y + last_h <= bottom, (top, last_y, last_h, bottom)
                    print("VISIBLE", top, last_y + last_h, bottom, flush=True)
                    assert active[COMPOSER]["value"] == typed
                for key in required:
                    x, y, w, h = active[key]["rect"]
                    assert min(w, h) > 0 and min(x, y) >= -1 and x+w <= win["w"]+1 and y+h <= win["h"]+1, (key, x, y, w, h)
                print("FRAME", s["frame"], "checked:", len(required), flush=True)

            call("resize", w=SPLIT_SIZE[0], h=SPLIT_SIZE[1])
            await_window(lambda w: abs(w["w"]-SPLIT_SIZE[0]) <= TOLERANCE and abs(w["h"]-SPLIT_SIZE[1]) <= TOLERANCE)
            verify_split("chat")
            if probe:
                click(NAV + "workbench")
                verify_split("workbench")
                probe_minimized(app.pid, click)
                verify_split("workbench")
                click(NAV + "chat")
                verify_split("chat")
            for n in range(cycles):
                click(NAV + "workbench")
                verify_split("workbench")
                if n == cycles - 1:
                    shot("native-split-workbench")
                click(NAV + "chat")
                verify_split("chat")
                if n == cycles - 1:
                    shot("native-split-chat")
                print("ROUNDTRIP", n+1, "PASS", flush=True)
            click(WINDOW + "float")
            await_window(lambda w: w["w"] < 760)
            s, keys = state("chat")
            assert s["window"]["w"] < 760
            call("resize", w=440, h=600)
            await_window(lambda w: abs(w["w"]-440) <= TOLERANCE)
            s, keys = state("chat")
            assert keys[COMPOSER]["value"] == typed
            assert abs(s["window"]["w"] - 440) <= 2
            shot("native-compact")
            click(WINDOW + "collapse")
            s, keys = state()
            assert s["collapsed"] and not s["busy"]
            expand = next(n["id"] for n in s["nodes"] if n["label"] == "展开")
            shot("native-mini")
            print("展开按钮", keys[expand]["rect"], flush=True)
            click(expand)
            s, keys = state("chat")
            assert not s["collapsed"] and keys[COMPOSER]["value"] == typed
            click(WINDOW + "workbench")
            await_window(lambda w: w["w"] >= 760)
            s, keys = state()
            assert s["window"]["w"] >= 760
            click(WINDOW + "float")
            await_window(lambda w: w["w"] < 760)
            s, keys = state("chat")
            assert s["window"]["w"] < 760 and keys[COMPOSER]["value"] == typed
            click("h:chat.composer.send")
            # 帧数并不对应毫秒数，高刷新率窗口不能用固定帧数判定任务超时。
            deadline = time.monotonic() + TIMEOUT
            while time.monotonic() < deadline:
                time.sleep(0.35)
                s, keys = state("chat")
                if not s["busy"] and not keys[COMPOSER]["value"]:
                    break
            else:
                raise RuntimeError("本机测试桩对话没有正常结束")
            shot("native-chat")
            print("PASS: native workbench, draft isolation, compact mode and mock chat")
        finally:
            # 只终止本脚本创建的测试桩窗口，不按进程名操作。
            if app.poll() is None:
                app.terminate()
                app.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path, help="本次构建生成的 qflux-agent 可执行文件")
    parser.add_argument("--out", type=Path, default=Path(tempfile.gettempdir()) / "qfa-ui-check")
    parser.add_argument("--cycles", type=int, default=1, help="880×720 工作台和对话往返次数")
    parser.add_argument("--scale", type=float, help="核验系统缩放比例，如 1.25")
    parser.add_argument("--probe-minimized", action="store_true", help="Windows 独立执行最小化诊断，不计入往返次数")
    parser.add_argument("--tasks-only", action="store_true", help="隐藏窗口，仅检查模拟历史、任务筛选、刷新和对话")
    parser.add_argument("--star-only", action="store_true", help="隐藏窗口，仅检查 STAR 表单与确认撤销，不提交")
    parser.add_argument("--fan-expect", choices=("ready", "completed", "blocked"), help="隐藏窗口，只读检查指定的 AxialFan 预设")
    parser.add_argument("--flow-only", action="store_true", help="通用本机表单、撤销确认及歧义检查，不提交")
    parser.add_argument("--flow-result", type=Path, help="仅配合 --flow-only，检查已完成的真实目录")
    opts = parser.parse_args()
    if opts.flow_result and not opts.flow_only:
        parser.error("须指定 --flow-only")
    if opts.flow_only and (opts.fan_expect or opts.star_only or opts.tasks_only or opts.probe_minimized or opts.scale is not None):
        parser.error("通用流程需单独运行")
    if opts.fan_expect and (opts.star_only or opts.tasks_only or opts.probe_minimized or opts.scale is not None):
        parser.error("AxialFan 模式需单独运行")
    if opts.star_only and (opts.tasks_only or opts.probe_minimized or opts.scale is not None):
        parser.error("STAR 模式需单独运行")
    if opts.tasks_only and (opts.probe_minimized or opts.scale is not None):
        parser.error("任务模式不执行原生窗口最小化或缩放检查")
    if opts.cycles < 1 or (opts.probe_minimized and os.name != "nt"):
        parser.error("往返至少 1 次，最小化诊断仅支持 Windows")
    check(opts.exe.resolve(strict=True), opts.out.resolve(), opts.cycles, opts.probe_minimized, opts.scale, opts.tasks_only, opts.star_only, opts.fan_expect, opts.flow_only, opts.flow_result)
