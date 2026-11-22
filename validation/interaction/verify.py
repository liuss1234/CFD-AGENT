# -*- coding: utf-8 -*-
"""复核交互版的真实工具证据；不运行求解器，不把窗口进程证据当截图验收。"""
from pathlib import Path
import argparse
import hashlib
import importlib.util
import json

DEFAULT_ROOT = Path(r'C:\Users\liuss\QFluxCases\AgentInteraction20261121')
NEGATIVE = {'V_error_freecad', 'V_error_gmsh', 'V_cancel_freecad', 'V_cancel_gmsh',
            'V_launch_error', 'V_final_error_gmsh', 'V_release_error_gmsh'}
REUSED_FIXTURE_FAILURES = {'V_release_export', 'V_release_setup-basic', 'V_release_inspect'}
OBSERVATIONS = ['observations-native.jsonl', 'observations-native-final.jsonl', 'observations-release.jsonl', 'observations-release-clean.jsonl']
REQUIRED_BOUNDARIES = {'inlet', 'outlet', 'wall_duct', 'fluid_main'}


def read(path):
    return json.loads(path.read_text(encoding='utf-8'))


def digest(path):
    value = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            value.update(block)
    return value.hexdigest()


def main(root):
    records = [json.loads(line) for name in OBSERVATIONS
               for line in (root / name).read_text(encoding='utf-8').splitlines()]
    assert len(records) == len({row['id'] for row in records})
    assert NEGATIVE <= {row['id'] for row in records}
    for row in records:
        assert row['tool_ok'] is (row['id'] not in NEGATIVE | REUSED_FIXTURE_FAILURES), row['id']
        if row['id'].startswith('V_cancel_'):
            assert '已取消' in row['content']
            assert not row['workflow']['solve_done']
            assert row['elapsed_s'] < 10
    # 复用已审阅的流式散列/监测读取逻辑，不改变原报告与验收阈值。
    module_path = Path(__file__).parents[1] / 'repair' / 'verify.py'
    spec = importlib.util.spec_from_file_location('repair_verify', module_path)
    helper = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(helper)
    mesh = {}
    for name in ['background', '可视化直管', '发布版直管', 'plane']:
        case = root / 'cases' / name
        reports = sorted((case / '00_agent/validation').glob('*/check.result.json'), key=lambda path: path.stat().st_mtime_ns)
        reports = [read(path) for path in reports]
        report = [value for value in reports if value.get('kind') == 'mesh' and value.get('valid')][-1]
        assert report['input_sha256'] == digest(case / '02_mesh' / 'mesh.msh')
        assert report['cells'] > 0 and report['min_sicn'] > 0
        if name != 'plane':
            assert {item['name'] for item in report['physical_groups']} >= REQUIRED_BOUNDARIES
            assert report['bbox'] == [[0.0, 0.0, 0.0], [0.12, 0.01, 0.01]]
        else:
            assert report['dimension'] == 2
        mesh[name] = report
    case = root / 'cases' / '发布版直管'
    active = read(case / '03_project/active_run.json')
    assert active['source_sha256'] == digest(Path(active['source'])) == digest(Path(active['input']))
    assert active['memory_sha256'] == digest(Path(active['memory']))
    metrics = helper.run_metrics(Path(active['directory']))
    assert sum(zone['cells'] for zone in metrics['field']['zones']) == mesh['发布版直管']['cells']
    latest = read(case / '04_results/latest.json')
    archived = case / '04_results' / latest['directory']
    assert latest == read(archived / 'manifest.json')
    assert latest['source_directory'] == active['directory']
    for item in latest['files']:
        assert digest(archived / item['name']) == item['sha256'] == digest(Path(item['source']))
    result = dict(status='passed', observations=len(records), expected_rejections=len(NEGATIVE),
                  normal_tool_steps=len(records) - len(NEGATIVE) - len(REUSED_FIXTURE_FAILURES),
                  reused_fixture_failures=sorted(REUSED_FIXTURE_FAILURES), meshes=mesh, solver=metrics,
                  latest_archive=str(archived), native_visual_acceptance=False,
                  visual_limit='computer-use list_windows 在重试和重置后仍超时；进程和文件证据不替代截图视觉确认。')
    (root / 'verification.json').write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding='utf-8')
    print(json.dumps({key: value for key, value in result.items() if key not in {'meshes', 'solver'}}, ensure_ascii=False))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=DEFAULT_ROOT)
    try:
        main(parser.parse_args().root)
    except (OSError, ValueError, KeyError, IndexError, AssertionError) as error:
        raise SystemExit(f'交互版证据核验失败：{error}') from error
