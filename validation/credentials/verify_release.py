# -*- coding: utf-8 -*-
"""分发前凭证检查：只输出是否命中，不输出 Key；依赖 Python 3 标准库。"""
from pathlib import Path
import argparse
import hashlib
import json
import os
import re
import subprocess
import time
import zipfile

# 可调参数：支持的凭证字段、通用 Key 特征、测试超时和独立凭证接口。
REPO = Path(__file__).resolve().parents[2]
SECRET_FIELDS = re.compile(r'api_?key|access_?token|secret|password', re.I)
KEY_PATTERN = re.compile(rb'sk-[A-Za-z0-9_-]{20,}')
CHECK_TIMEOUT_SECONDS = 20
TEST_KEY = 'synthetic-distribution-test-value'


def private_values(path):
    """仅读取用于本地比对的秘密值，不在结果或命令参数中返回原文。"""
    if not path.is_file():
        return []
    values = []

    def walk(value):
        if isinstance(value, dict):
            for name, item in value.items():
                if SECRET_FIELDS.fullmatch(name) and isinstance(item, str) and len(item) >= 12:
                    values.append(item)
                else:
                    walk(item)
        elif isinstance(value, list):
            for item in value:
                walk(item)

    walk(json.loads(path.read_text(encoding='utf-8-sig')))
    return values


def scan(blob, secrets):
    """同时检查 ASCII/UTF-16 私有值与高置信度 Key 特征，结果不含匹配字符串。"""
    return dict(
        private_value_present=any(value.encode() in blob or value.encode('utf-16le') in blob for value in secrets),
        key_pattern_count=len(set(KEY_PATTERN.findall(blob))),
    )


def check_startup(binary, evidence):
    """复制同一个已构建 EXE，在两个新配置环境中运行真实发布版启动入口。"""
    root = evidence / f'profiles-{time.time_ns()}'
    root.mkdir(parents=True, exist_ok=False)
    executable = root / 'Agent.exe'
    executable.write_bytes(binary.read_bytes())
    observations = {}
    for mode in ['fresh', 'copied-legacy-config']:
        profile = root / mode
        profile.mkdir()
        config = profile / 'QFluxAgent/config.json'
        if mode == 'copied-legacy-config':
            config.parent.mkdir()
            config.write_text(json.dumps({'llm': {'api_key': TEST_KEY,
                'base_url': f'https://qflux-release-audit.invalid/{root.name}'},
                'workspace': str(root / 'unused-cases')}), encoding='utf-8')
        environment = dict(os.environ, APPDATA=str(profile))
        result = subprocess.run([str(executable), '--check-config'], env=environment,
            cwd=root, capture_output=True, timeout=CHECK_TIMEOUT_SECONDS)
        if result.returncode:
            raise RuntimeError(f'发布版配置检查退出码 {result.returncode}，未输出原始日志')
        try:
            output = json.loads(result.stdout.decode('utf-8-sig'))
        except (ValueError, UnicodeError) as error:
            raise RuntimeError('发布版未返回有效配置状态，未输出原始日志') from error
        if output.get('api_key_present') is not False:
            raise AssertionError(f'{mode} 启动时不应继承 API Key')
        if TEST_KEY.encode() in result.stdout or TEST_KEY.encode() in result.stderr:
            raise AssertionError('启动检查输出包含合成测试凭证')
        observation = {'api_key_present': False, 'warning_present': bool(output.get('warning'))}
        if mode == 'copied-legacy-config':
            value = json.loads(config.read_text(encoding='utf-8-sig'))
            assert 'api_key' not in value['llm'], '未清理旧配置明文 Key'
            observation['legacy_plaintext_removed'] = True
        observations[mode] = observation
    return observations


def main():
    """核验当前源码、程序和可选 ZIP；仅在全部检查通过后写入通过状态。"""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--binary', type=Path, required=True)
    parser.add_argument('--evidence', type=Path, required=True)
    parser.add_argument('--zip', type=Path)
    parser.add_argument('--private-config', type=Path, default=Path(os.environ.get('APPDATA', '.')) / 'QFluxAgent/config.json')
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    args.evidence.mkdir(parents=True, exist_ok=True)
    secrets = private_values(args.private_config)
    metadata = dict(binary=str(binary), sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
        private_fields_checked=len(secrets), binary_scan=scan(binary.read_bytes(), secrets))
    assert not metadata['binary_scan']['private_value_present']
    assert not metadata['binary_scan']['key_pattern_count']
    names = subprocess.check_output(['git', 'ls-files', '-z', '--cached', '--others', '--exclude-standard'], cwd=REPO).decode().split('\0')
    findings = []
    for name in filter(None, names):
        path = REPO / name
        if not path.is_file():
            continue
        result = scan(path.read_bytes(), secrets)
        if result['private_value_present'] or result['key_pattern_count']:
            findings.append({'file': name, **result})
    metadata['source_scan_findings'] = findings
    assert not findings, '源码包含可疑凭证，请只查看脱敏状态定位'
    if args.zip:
        with zipfile.ZipFile(args.zip) as archive:
            assert archive.testzip() is None, 'ZIP CRC 校验失败'
            assert hashlib.sha256(archive.read('Agent.exe')).hexdigest() == metadata['sha256']
            for name in archive.namelist():
                assert Path(name).name.lower() not in {'config.json', '.env', 'credentials.json'}, '包中包含运行配置'
                result = scan(archive.read(name), secrets)
                assert not result['private_value_present'] and not result['key_pattern_count'], '包内包含可疑凭证'
        metadata['archive_checked'] = str(args.zip.resolve())
    metadata['startup'] = check_startup(binary, args.evidence.resolve())
    metadata['status'] = 'passed'
    output = args.evidence / 'credential-release-check.json'
    output.write_text(json.dumps(metadata, ensure_ascii=False, indent=2), encoding='utf-8')
    print(json.dumps(metadata, ensure_ascii=False, indent=2))


if __name__ == '__main__':
    main()
