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


def check(exe: Path, output: Path, cycles=1, probe=False, scale=None) -> None:
    output.mkdir(parents=True, exist_ok=True)
    # 隔离当前用户配置、临时工作区及示例方案；不接触真实模型、原工程和求解器。
    session = Path(tempfile.mkdtemp(prefix="ui-", dir=output))
    profile = session / "QFluxAgent"
    profile.mkdir()
    (profile / "config.json").write_text(
        json.dumps({"theme": "dark", "workspace": str(session / "cases"),
                    "always_on_top": False}), encoding="utf-8")
    env = dict(os.environ, APPDATA=str(session), TMP=str(session),
               TEMP=str(session), TMPDIR=str(session), XDG_CONFIG_HOME=str(session))
    replies = queue.Queue()
    with (session / "stderr.log").open("wb") as log, subprocess.Popen(
        [str(exe), "--test-harness", "--profile", "ui", "--scenario", "text"],
        env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log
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
            hit = call("click", id=key)
            print("CLICK", key, hit.get("pos"), flush=True)

        def shot(name):
            call("screenshot", path=str(output / (name + ".png")))

        try:
            _, keys = state("chat")
            assert COMPOSER in keys
            # 从用户可见的网格示例填入，不依赖前台输入法和剪贴板。
            click("h:chat.examples.mesh")
            _, keys = state("chat")
            typed = keys[COMPOSER]["value"]
            assert "网格" in typed, typed
            call("resize", w=1280, h=800)
            _, keys = state("chat")
            assert keys[COMPOSER]["value"] == typed
            assert "h:plans.new" in keys
            shot("native-home")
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
            s, keys = state("chat")
            assert s["window"]["w"] < 760
            call("resize", w=440, h=600)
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
            s, keys = state()
            assert s["window"]["w"] >= 760
            click(WINDOW + "float")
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
    opts = parser.parse_args()
    if opts.cycles < 1 or (opts.probe_minimized and os.name != "nt"):
        parser.error("往返至少 1 次，最小化诊断仅支持 Windows")
    check(opts.exe.resolve(strict=True), opts.out.resolve(), opts.cycles, opts.probe_minimized, opts.scale)
