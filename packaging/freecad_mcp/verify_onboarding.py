"""用发布 EXE 和独立用户目录验收首次启动，不启动 GUI、MCP 或模型请求。"""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import uuid


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("--report", type=Path, required=True)
    args = parser.parse_args()
    exe = args.exe.resolve()
    report = {}
    with tempfile.TemporaryDirectory(prefix="agent-new-computer-") as temporary:
        root = Path(temporary)
        environment = dict(os.environ, APPDATA=str(root / "Roaming"), LOCALAPPDATA=str(root / "Local"),
                           USERPROFILE=str(root / "User"))
        cfg_path = root / "Roaming" / "QFluxAgent" / "config.json"
        cfg_path.parent.mkdir(parents=True)
        # 独立的虚拟接口地址使 Windows 凭据键也隔离，不读取/写入真实接口的 Key。
        config = {"llm": {"base_url": "https://onboarding-" + uuid.uuid4().hex + ".invalid/v1", "api_key": ""},
                  "enabled_skills": [], "future_extension": {"keep": True}}
        cfg_path.write_text(json.dumps(config), encoding="utf-8-sig")

        def initialize():
            result = subprocess.run([str(exe), "--initialize-bundled-skills"], env=environment,
                                    capture_output=True, encoding="utf-8", timeout=30)
            assert result.returncode == 0, result.stderr
            return json.loads(result.stdout)

        first = initialize()
        assert not first["warning"], first["warning"]
        assert first["enabled_skills"] == ["freecad-gmsh-qflux"]
        assert first["qflux_live_gui"] is True
        skill = cfg_path.parent / "skills" / "freecad-gmsh-qflux"
        files = [path for path in skill.rglob("*") if path.is_file()]
        assert len(files) == 18 and (skill / "SKILL.md").exists()
        saved = json.loads(cfg_path.read_text(encoding="utf-8"))
        assert saved["future_extension"] == config["future_extension"]
        report["fresh_profile_deploy_enable_18_files_preserve_bom_config"] = "passed"
        # 用户关闭技能并修改同名文件，重复启动须保留这两项用户选择。
        saved["enabled_skills"] = []
        saved.setdefault("qflux", {})["live_gui"] = False
        cfg_path.write_text(json.dumps(saved), encoding="utf-8")
        doc = skill / "SKILL.md"
        doc.write_text(doc.read_text(encoding="utf-8") + "\nlocal custom note\n", encoding="utf-8")
        second = initialize()
        assert second["enabled_skills"] == [] and "local custom note" in doc.read_text(encoding="utf-8")
        assert second["qflux_live_gui"] is False
        report["live_gui_default_and_explicit_offline_preference"] = "passed"
        report["repeat_start_preserves_disable_and_custom_skill"] = "passed"
        invalid_dir = root / "InvalidRoaming"
        environment["APPDATA"] = str(invalid_dir)
        invalid = invalid_dir / "QFluxAgent" / "config.json"
        invalid.parent.mkdir(parents=True)
        invalid.write_bytes(b"{invalid config")
        failed = initialize()
        assert failed["warning"] and invalid.read_bytes() == b"{invalid config"
        assert not (invalid.parent / "skills").exists()
        report["invalid_configuration_not_overwritten"] = "passed"
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(json.dumps(report, ensure_ascii=False, indent=2), encoding="utf-8")
    print(json.dumps(report, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
