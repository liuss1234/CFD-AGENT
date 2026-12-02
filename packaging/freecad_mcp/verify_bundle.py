"""隔离验收：检查安装配置保护、插件/技能部署及两个真实 MCP 服务端握手。"""
import argparse
import json
import os
from pathlib import Path
import queue
import subprocess
import tempfile
import threading


def handshake(python, launcher, bridge, environment):
    """使用真实 stdio JSON-RPC 协议；仅列出工具，不执行几何操作。"""
    command = [str(python), "-B", str(launcher)] + (["--bridge"] if bridge else [])
    process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, text=True, encoding="utf-8", env=environment)
    replies = queue.Queue()
    errors = []

    def read_stdout():
        for line in process.stdout:
            try:
                replies.put(json.loads(line))
            except json.JSONDecodeError:
                replies.put({"invalid_stdout": line})

    def read_stderr():
        errors.extend(process.stderr.readlines())

    threading.Thread(target=read_stdout, daemon=True).start()
    threading.Thread(target=read_stderr, daemon=True).start()

    def send(value):
        process.stdin.write(json.dumps(value) + "\n")
        process.stdin.flush()

    def receive(request_id):
        for _ in range(20):
            value = replies.get(timeout=20)
            if value.get("id") == request_id:
                assert "error" not in value, value
                return value["result"]
        raise RuntimeError("未收到 MCP 响应")

    try:
        send({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "Agent-bundle-check", "version": "1"}}})
        initialization = receive(1)
        send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        send({"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        tools = receive(2)["tools"]
        assert tools
        return {"server": initialization.get("serverInfo"), "tools": [tool["name"] for tool in tools]}
    except Exception as exc:
        raise RuntimeError("服务端握手失败：" + str(exc) + "\n" + "".join(errors)[-3000:]) from exc
    finally:
        process.stdin.close()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            subprocess.run(["taskkill", "/PID", str(process.pid), "/T", "/F"], capture_output=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("package", type=Path)
    parser.add_argument("--report", type=Path, required=True)
    args = parser.parse_args()
    root = args.package.resolve()
    python = root / "components" / "python" / "python.exe"
    installer = root / "install.py"
    report = {}
    with tempfile.TemporaryDirectory(prefix="agent-freecad-bundle-check-") as temporary:
        profile = Path(temporary)
        cfg_path = profile / "Roaming" / "QFluxAgent" / "config.json"
        cfg_path.parent.mkdir(parents=True)
        original = {"llm": {"model": "keep-existing-model"}, "custom_extension": {"keep": True},
                    "enabled_skills": ["existing-skill"], "mcp_servers": [{"name": "existing-mcp", "enabled": True}]}
        cfg_path.write_text(json.dumps(original), encoding="utf-8-sig")
        old_skill = profile / "Roaming" / "QFluxAgent" / "skills" / "freecad-gmsh-qflux"
        old_skill.mkdir(parents=True)
        (old_skill / "old-marker.txt").write_text("preserve old skill")
        result = subprocess.run([str(python), "-B", str(installer), "--profile-root", str(profile)],
                                capture_output=True, text=True, encoding="utf-8")
        assert result.returncode == 0, result.stderr
        cfg = json.loads(cfg_path.read_text(encoding="utf-8"))
        assert cfg["llm"] == original["llm"] and cfg["custom_extension"] == original["custom_extension"]
        assert cfg["mcp_servers"][0] == original["mcp_servers"][0]
        assert cfg["enabled_skills"] == ["existing-skill", "freecad-gmsh-qflux"]
        assert list(cfg_path.parent.glob("config.json.bak-*"))
        assert list((profile / "Roaming" / "QFluxAgent" / "skill-backups").rglob("old-marker.txt"))
        assert (old_skill / "SKILL.md").is_file()
        assert (profile / "Roaming" / "FreeCAD" / "Mod" / "FreeCADMCP" / "InitGui.py").is_file()
        assert (profile / "Roaming" / "FreeCAD" / "Mod" / "freecad-mcp-bridge" / "freecad" / "mcp_bridge" / "init_gui.py").is_file()
        report["isolated_install_bom_config_merge_plugin_skill_backup"] = "passed"
        entries = {entry["name"]: entry for entry in cfg["mcp_servers"]}
        assert entries["freecad"]["enabled"] and not entries["freecad-bridge"]["enabled"]
        environment = dict(os.environ, LOCALAPPDATA=str(profile / "Local"), APPDATA=str(profile / "Roaming"),
                           PYTHONDONTWRITEBYTECODE="1", PYTHONUTF8="1")
        for name in ("freecad", "freecad-bridge"):
            entry = entries[name]
            report[name] = handshake(Path(entry["command"]), Path(entry["args"][0]), name.endswith("bridge"), environment)
        # 损坏配置不应被恢复为默认值或部分覆盖。
        cfg_path.write_bytes(b"{invalid config")
        result = subprocess.run([str(python), "-B", str(installer), "--profile-root", str(profile)], capture_output=True)
        assert result.returncode == 1 and cfg_path.read_bytes() == b"{invalid config"
        report["invalid_config_preserved"] = "passed"
        report["live_freecad_modeling"] = "not tested; requires running FreeCAD GUI and enabled plugin"
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
