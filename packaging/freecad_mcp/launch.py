"""使用发布包自带运行环境启动 MCP；凭证只从本机 DPAPI 文件读取。"""
import ctypes
import os
from pathlib import Path
import subprocess
import sys

ROOT = Path(__file__).resolve().parent
TOKEN_ROOT = Path(os.environ.get("LOCALAPPDATA", Path.home())) / "QFluxAgent" / "mcp-credentials"


def local_token(name):
    """解密当前 Windows 用户保存的 Token；不写入日志或命令行。"""
    path = TOKEN_ROOT / (name + ".dpapi")
    if not path.exists():
        return None
    from ctypes import wintypes

    class Blob(ctypes.Structure):
        _fields_ = [("size", wintypes.DWORD), ("data", ctypes.POINTER(ctypes.c_ubyte))]

    raw = path.read_bytes()
    buffer = ctypes.create_string_buffer(raw)
    source = Blob(len(raw), ctypes.cast(buffer, ctypes.POINTER(ctypes.c_ubyte)))
    target = Blob()
    if not ctypes.windll.crypt32.CryptUnprotectData(
        ctypes.byref(source), None, None, None, None, 0, ctypes.byref(target)
    ):
        raise OSError("MCP 凭证无法解密，请在当前 Windows 账户重新配置")
    try:
        return ctypes.string_at(target.data, target.size).decode("utf-8")
    finally:
        ctypes.windll.kernel32.LocalFree.argtypes = [ctypes.c_void_p]
        ctypes.windll.kernel32.LocalFree(target.data)


def main():
    """默认启动 Python MCP；--bridge 使用上游 stdio/HTTP 转接器。"""
    bridge = "--bridge" in sys.argv[1:]
    token = local_token("bridge" if bridge else "freecad")
    # 不继承其他软件可能设置的 MCP Token、远程地址，连接限制为本机。
    for key in ("FREECAD_MCP_TOKEN", "FREECAD_MCP_HOST", "FREECAD_MCP_PORT",
                "FREECAD_MCP_TLS_CERT_FILE", "FREECAD_MCP_TOKEN_DIR"):
        os.environ.pop(key, None)
    if token:
        os.environ["FREECAD_MCP_TOKEN"] = token
    if bridge:
        os.environ["FREECAD_MCP_HOST"] = "127.0.0.1"
        os.environ["FREECAD_MCP_PORT"] = "39280"
        result = subprocess.run([str(ROOT / "node" / "node.exe"), str(ROOT / "bridge-shim" / "index.js")])
        raise SystemExit(result.returncode)
    sys.path.insert(0, str(ROOT / "freecad-mcp" / "src"))
    sys.argv = [sys.argv[0], "--host", "127.0.0.1"]
    from freecad_mcp.server import main as server_main
    server_main()


if __name__ == "__main__":
    main()
