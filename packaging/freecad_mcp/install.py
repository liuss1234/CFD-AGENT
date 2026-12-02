"""离线安装 MCP、FreeCAD 插件并合并 Agent 配置；不改动其他模型和工具设置。"""
import argparse
import ctypes
import getpass
import hashlib
import json
import os
from pathlib import Path
import shutil
import tempfile
import time

ROOT = Path(__file__).resolve().parent
COMPONENTS = ROOT / "components"
ENCODING = "utf-8"
MAX_BACKUPS = 3


def verify():
    """安装前核对每个发布文件的 SHA256，损坏时停止。"""
    manifest = json.loads((ROOT / "manifest.json").read_text(encoding=ENCODING))
    for relative, expected in manifest["files"].items():
        path = ROOT / relative
        if not path.is_file() or hashlib.sha256(path.read_bytes()).hexdigest() != expected:
            raise RuntimeError("发布文件缺失或校验失败：" + relative)
    return hashlib.sha256((ROOT / "manifest.json").read_bytes()).hexdigest()[:12]


def atomic_json(path, value):
    """UTF-8 原子替换；保留三份原文件备份，包含未知字段。"""
    path.parent.mkdir(parents=True, exist_ok=True)
    if path.exists():
        shutil.copy2(path, path.with_name(path.name + ".bak-" + str(time.time_ns())))
    temporary = None
    try:
        with tempfile.NamedTemporaryFile(mode="w", encoding=ENCODING, dir=path.parent, delete=False) as stream:
            temporary = Path(stream.name)
            json.dump(value, stream, ensure_ascii=False, indent=2)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, path)
        temporary = None
    finally:
        if temporary:
            temporary.unlink(missing_ok=True)
    backups = sorted(path.parent.glob(path.name + ".bak-*"), key=lambda p: p.stat().st_mtime_ns, reverse=True)
    for backup in backups[MAX_BACKUPS:]:
        backup.unlink()


def store_token(name, token, target):
    """使用当前 Windows 用户的 DPAPI 加密 Token，配置文件只保存启动命令。"""
    from ctypes import wintypes

    class Blob(ctypes.Structure):
        _fields_ = [("size", wintypes.DWORD), ("data", ctypes.POINTER(ctypes.c_ubyte))]

    raw = token.encode(ENCODING)
    buffer = ctypes.create_string_buffer(raw)
    source = Blob(len(raw), ctypes.cast(buffer, ctypes.POINTER(ctypes.c_ubyte)))
    output = Blob()
    if not ctypes.windll.crypt32.CryptProtectData(ctypes.byref(source), None, None, None, None, 0, ctypes.byref(output)):
        raise OSError("无法保护 MCP Token")
    try:
        target.mkdir(parents=True, exist_ok=True)
        blob = ctypes.string_at(output.data, output.size)
        destination = target / (name + ".dpapi")
        with tempfile.NamedTemporaryFile(dir=target, delete=False) as stream:
            temp_path = Path(stream.name)
            stream.write(blob)
        os.replace(temp_path, destination)
    finally:
        ctypes.windll.kernel32.LocalFree.argtypes = [ctypes.c_void_p]
        ctypes.windll.kernel32.LocalFree(output.data)


def install_plugin(source, destination, backup_root):
    """先准备新插件，再将旧插件移到 Mod 之外备份，失败时恢复旧插件。"""
    destination.parent.mkdir(parents=True, exist_ok=True)
    staging = Path(tempfile.mkdtemp(prefix="agent-plugin-", dir=destination.parent.parent))
    new_plugin = staging / destination.name
    backup = None
    try:
        shutil.copytree(source, new_plugin)
        if destination.exists():
            backup_root.mkdir(parents=True, exist_ok=True)
            backup = backup_root / (destination.name + "-" + str(time.time_ns()))
            shutil.move(str(destination), str(backup))
        try:
            shutil.move(str(new_plugin), str(destination))
        except Exception:
            if backup:
                shutil.move(str(backup), str(destination))
            raise
    finally:
        shutil.rmtree(staging, ignore_errors=True)


def main():
    """默认启用 Python MCP；Bridge 单独切换，防止重复暴露工具。"""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bridge", action="store_true", help="切换到 Bridge 并输入本机 Token")
    parser.add_argument("--set-rpc-token", action="store_true", help="RPC 插件配置了认证时录入同一 Token")
    parser.add_argument("--verify-only", action="store_true", help="只核对发布文件，不安装")
    parser.add_argument("--profile-root", type=Path, help="安装验收用的独立用户目录")
    args = parser.parse_args()
    digest = verify()
    if args.verify_only:
        print("发布文件 SHA256 全部通过")
        return
    appdata = args.profile_root / "Roaming" if args.profile_root else Path(os.environ["APPDATA"])
    localdata = args.profile_root / "Local" if args.profile_root else Path(os.environ["LOCALAPPDATA"])
    config_path = appdata / "QFluxAgent" / "config.json"
    # 先解析并校验配置结构；解析失败时不安装、不回退默认值、不覆盖原文件。
    cfg = json.loads(config_path.read_text(encoding="utf-8-sig")) if config_path.exists() else {}
    if not isinstance(cfg, dict) or not isinstance(cfg.get("mcp_servers", []), list):
        raise ValueError("Agent 配置结构无效，请先修复原配置")
    servers = cfg.get("mcp_servers", [])
    if any(not isinstance(server, dict) for server in servers):
        raise ValueError("mcp_servers 含有无效条目")
    enabled_skills = cfg.get("enabled_skills", [])
    if not isinstance(enabled_skills, list) or any(not isinstance(name, str) for name in enabled_skills):
        raise ValueError("enabled_skills 格式无效")
    token = None
    if args.bridge or args.set_rpc_token:
        token = getpass.getpass("请输入当前 FreeCAD 插件中的 Token（隐藏输入）：").strip()
        if not token:
            raise ValueError("Token 为空，未安装或修改配置")
    destination = localdata / "QFluxAgent" / "components" / ("FreeCAD-MCP-" + digest)
    if not destination.exists():
        destination.parent.mkdir(parents=True, exist_ok=True)
        temp_root = Path(tempfile.mkdtemp(prefix="mcp-stage-", dir=destination.parent))
        try:
            shutil.copytree(COMPONENTS, temp_root / "payload")
            os.replace(temp_root / "payload", destination)
        finally:
            shutil.rmtree(temp_root, ignore_errors=True)
    mod = appdata / "FreeCAD" / "Mod"
    backup_root = appdata / "QFluxAgent" / "plugin-backups"
    install_plugin(destination / "freecad-mcp" / "addon" / "FreeCADMCP", mod / "FreeCADMCP", backup_root)
    install_plugin(destination / "bridge-addon", mod / "freecad-mcp-bridge", backup_root)
    install_plugin(destination / "skills" / "freecad-gmsh-qflux",
                   appdata / "QFluxAgent" / "skills" / "freecad-gmsh-qflux",
                   appdata / "QFluxAgent" / "skill-backups")
    if token:
        store_token("bridge" if args.bridge else "freecad", token, localdata / "QFluxAgent" / "mcp-credentials")
    command = str(destination / "python" / "python.exe")
    launcher = str(destination / "launch.py")
    # 仅替换这两个 MCP 条目；原模型、Key 引用、案例路径和其他 MCP 全部保留。
    for name, bridge in (("freecad", False), ("freecad-bridge", True)):
        entry = {"name": name, "command": command, "args": [launcher] + (["--bridge"] if bridge else []),
                 "env": [], "enabled": args.bridge == bridge}
        index = next((i for i, item in enumerate(servers) if item.get("name") == name), None)
        if index is None:
            servers.append(entry)
        else:
            servers[index] = entry
    cfg["mcp_servers"] = servers
    if "freecad-gmsh-qflux" not in enabled_skills:
        enabled_skills.append("freecad-gmsh-qflux")
    cfg["enabled_skills"] = enabled_skills
    atomic_json(config_path, cfg)
    print("安装完成：" + str(destination))
    print("Agent 配置：" + str(config_path))
    print("已启用：" + ("freecad-bridge" if args.bridge else "freecad"))
    print("请重启 FreeCAD 和 Agent。Python MCP：切到 MCP Addon 工作台，点击 Start RPC Server。")
    print("Bridge：在 FreeCAD 设置中配置本机 Token 并打开 MCP Bridge。默认 Ask 模式的授权需在 FreeCAD 中操作。")


if __name__ == "__main__":
    try:
        main()
    except Exception as exc:
        print("安装未完成：" + str(exc), file=__import__("sys").stderr)
        raise SystemExit(1)
