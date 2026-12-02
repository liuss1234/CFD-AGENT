"""使用已核对的上游归档构建 Windows x64 离线发布目录。"""
import argparse
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import zipfile

SOURCE_ROOT = Path(__file__).resolve().parent
REPO = SOURCE_ROOT.parents[1]
PACKAGE_NAME = "Agent-v0.1.15-20261127-FreeCAD-MCP"


def extract_prefix(archive, prefix, destination):
    """仅取白名单目录，并校验 ZIP 中的相对路径。"""
    with zipfile.ZipFile(archive) as bundle:
        for info in bundle.infolist():
            if not info.filename.startswith(prefix) or info.is_dir():
                continue
            relative = Path(info.filename[len(prefix):])
            if relative.is_absolute() or ".." in relative.parts:
                raise ValueError("无效 ZIP 路径")
            if "__pycache__" in relative.parts or relative.suffix == ".pyc":
                continue
            path = destination / relative
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(bundle.read(info))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--downloads", type=Path, required=True)
    parser.add_argument("--runtime-downloads", type=Path, required=True)
    parser.add_argument("--wheelhouse", type=Path, required=True)
    parser.add_argument("--skill", type=Path, required=True, help="待分发技能目录")
    args = parser.parse_args()
    output = REPO / "dist" / PACKAGE_NAME
    if output.exists():
        raise FileExistsError("输出目录已存在，请先核对后改用新目录：" + str(output))
    components = output / "components"
    runtime = components / "python"
    runtime.mkdir(parents=True)
    extract_prefix(args.runtime_downloads / "python-3.12.10-embed-amd64.zip", "", runtime)
    (runtime / "python312._pth").write_text("python312.zip\n.\nLib/site-packages\nimport site\n", encoding="utf-8")
    subprocess.run([sys.executable, "-m", "pip", "install", "--no-index", "--find-links", str(args.wheelhouse),
                    "--target", str(runtime / "Lib" / "site-packages"), "--platform", "win_amd64",
                    "--python-version", "3.12", "--implementation", "cp", "--abi", "cp312",
                    "--only-binary=:all:", "--no-compile", "mcp[cli]>=1.28.1,<3", "anyio>=4.14.2",
                    "certifi>=2026.10.19", "pyjwt>=2.15.0", "pydantic>=2.11,<3", "validators>=0.34.0"], check=True)
    original = args.downloads / "freecad-mcp-main.zip"
    project = components / "freecad-mcp"
    for prefix in ("src/", "addon/FreeCADMCP/"):
        extract_prefix(original, "freecad-mcp-main/" + prefix, project / prefix)
    with zipfile.ZipFile(original) as bundle:
        for name in ("LICENSE", "README.md", "pyproject.toml"):
            (project / name).write_bytes(bundle.read("freecad-mcp-main/" + name))
    bridge_zip = args.downloads / "freecad-mcp-bridge-v0.1.30.zip"
    extract_prefix(bridge_zip, "freecad-mcp-bridge-0.1.30/", components / "bridge-addon")
    extract_prefix(bridge_zip, "freecad-mcp-bridge-0.1.30/mcp-stdio-shim/", components / "bridge-shim")
    node = components / "node"
    node.mkdir()
    with zipfile.ZipFile(args.runtime_downloads / "node-v24.11.1-win-x64.zip") as bundle:
        for name in ("node.exe", "LICENSE", "README.md"):
            (node / name).write_bytes(bundle.read("node-v24.11.1-win-x64/" + name))
    shutil.copy2(REPO / "target" / "release" / "qflux-agent.exe", output / "Agent.exe")
    shutil.copy2(SOURCE_ROOT / "launch.py", components / "launch.py")
    if not (args.skill / "SKILL.md").is_file():
        raise FileNotFoundError("技能缺少 SKILL.md")
    shutil.copytree(args.skill, components / "skills" / "freecad-gmsh-qflux",
                    ignore=shutil.ignore_patterns("__pycache__", "*.pyc", ".git", "*.log", "*.dpapi"))
    shutil.copy2(SOURCE_ROOT / "install.py", output / "install.py")
    shutil.copy2(SOURCE_ROOT / "README.md", output / "README.md")
    for name, flags in (("Install-FreeCAD-MCP.cmd", ""), ("Configure-Bridge.cmd", "--bridge"),
                        ("Configure-RPC-Token.cmd", "--set-rpc-token"), ("Verify-Package.cmd", "--verify-only")):
        (output / name).write_text('@echo off\r\ncd /d "%~dp0"\r\n"%~dp0components\\python\\python.exe" "%~dp0install.py" '
                                  + flags + '\r\nif errorlevel 1 (echo Failed. See the error above.)\r\npause\r\n', encoding="ascii")
    manifest = {"package": PACKAGE_NAME, "platform": "Windows x64", "components": {
        "freecad-mcp": {"version": "0.1.32", "source": "https://github.com/neka-nat/freecad-mcp", "license": "MIT"},
        "freecad-mcp-bridge": {"version": "0.1.30", "source": "https://github.com/CREATeNG/freecad-mcp-bridge", "license": "MIT"},
        "python": "3.12.10", "node": "24.11.1", "freecad-gmsh-qflux-skill": "1.1.0"},
        "source_archives": {path.name: hashlib.sha256(path.read_bytes()).hexdigest() for path in
                            (original, bridge_zip, args.runtime_downloads / "python-3.12.10-embed-amd64.zip",
                             args.runtime_downloads / "node-v24.11.1-win-x64.zip")},
        "files": {str(p.relative_to(output)).replace("\\", "/"): hashlib.sha256(p.read_bytes()).hexdigest()
                  for p in sorted(output.rglob("*")) if p.is_file()}}
    (output / "manifest.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2), encoding="utf-8")
    print("PACKAGE_DIRECTORY=" + str(output))


if __name__ == "__main__":
    main()
