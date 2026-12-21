"""v0.1.69 桌面交互冒烟测试：真实 egui 窗口 + 内置本地模型/宿主桩，无外部依赖。"""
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


def check(exe: Path, output: Path) -> None:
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
            call("click", id=key)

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
            call("resize", w=880, h=720)
            _, keys = state("chat")
            assert keys[COMPOSER]["value"] == typed
            click(NAV + "workbench")
            state("workbench")
            click(NAV + "chat")
            _, keys = state("chat")
            assert keys[COMPOSER]["value"] == typed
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
    opts = parser.parse_args()
    check(opts.exe.resolve(strict=True), opts.out.resolve())
