# -*- coding: utf-8 -*-
"""离线复核修复证据、每轮来源和归档散列；不运行或替代 CFD 工具。"""
from pathlib import Path
import argparse
import hashlib
import json
import math

# 可调验收参数：与本轮统一基准保持一致，不修改原生 QFX 判据。
DEFAULT_ROOT = Path(r'C:\Users\liuss\QFluxCases\AgentRepair20261121')
RESIDUAL_LIMIT = 1e-5
MASS_BALANCE_LIMIT_PERCENT = 0.1
OBSERVATIONS = [
    'observations-repair.jsonl', 'observations-followup.jsonl',
    'observations-tool-corrupt-field.jsonl', 'observations-final-readback.jsonl',
    'observations-env-script.jsonl',
]
NEGATIVE_TOOLS = {
    'R_G_stale', 'R_G_corrupt', 'R_M_empty', 'R_E_exit', 'R_E_spawn',
    'R_P_cores', 'R_P_args', 'R_P_unknown', 'R_tool_corrupt_field',
}
NEGATIVE_READERS = {'R_field_text', 'R_field_truncated', 'R_no_sdk'}


def read_json(path):
    return json.loads(path.read_text(encoding='utf-8'))


def sha256(path):
    """流式读取，避免为了复核大型 DAT 耗尽内存。"""
    value = hashlib.sha256()
    with path.open('rb') as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b''):
            value.update(block)
    return value.hexdigest()


def table_tail(path):
    lines = [line.split() for line in path.read_text(encoding='utf-8').splitlines() if line.strip()]
    header = lines[0]
    if header[0] == '#':
        header = header[1:]
    header[0] = header[0].lstrip('#')
    assert len(header) == len(lines[-1]), str(path)
    result = dict(zip(header, map(float, lines[-1])))
    assert all(math.isfinite(value) for value in result.values()), str(path)
    return result


def run_metrics(run):
    """残差、质量守恒来自求解器真实监测文件；不把它们当作网格无关性证明。"""
    data = run / 'core/data'
    residual = table_tail(next(data.glob('*-Residual.dat')))
    values = {key: value for key, value in residual.items() if key not in {'iter', 'walltime', 'lefttime'}}
    assert values and all(0 <= value <= RESIDUAL_LIMIT for value in values.values())
    inlet = table_tail(next(data.glob('*-mass_inlet.dat')))
    outlet = table_tail(next(data.glob('*-mass_outlet.dat')))
    assert inlet['iter'] == outlet['iter'] == residual['iter']
    mass_in, mass_out = inlet['massFlowRate'], outlet['massFlowRate']
    imbalance = abs(mass_in + mass_out) / abs(mass_in) * 100
    assert imbalance <= MASS_BALANCE_LIMIT_PERCENT
    reports = [read_json(file) for file in (run / '00_agent/validation').glob('*/check.result.json')]
    reports = [report for report in reports if report.get('kind') == 'field' and report.get('valid')]
    assert reports, f'没有真实 SDK 场回读：{run}'
    field = reports[-1]
    assert field['qfx_sha256'] == sha256(run / 'input.qfx')
    assert field['input_sha256'] == sha256(Path(field['current_result']))
    for zone in field['zones']:
        assert zone['cells'] > 0 and zone['fields']
        for variable in zone['fields'].values():
            assert variable['count'] == zone['cells']
            assert math.isfinite(variable['min']) and math.isfinite(variable['max'])
    return dict(directory=str(run), iteration=int(residual['iter']), residuals=values,
                max_residual=max(values.values()), mass_inlet_kg_s=mass_in,
                mass_outlet_kg_s=mass_out, mass_imbalance_percent=imbalance,
                field=field)


def main(root):
    records = []
    for name in OBSERVATIONS:
        records.extend(json.loads(line) for line in (root / name).read_text(encoding='utf-8').splitlines())
    ids = [record['id'] for record in records]
    assert len(ids) == len(set(ids)), '证据 ID 重复，不能叠加统计'
    by_id = {record['id']: record for record in records}
    assert NEGATIVE_TOOLS | NEGATIVE_READERS <= set(ids)
    positives = 0
    for record in records:
        ident = record['id']
        if 'tool_ok' in record:
            assert record['tool_ok'] is (ident not in NEGATIVE_TOOLS), ident
            if ident not in NEGATIVE_TOOLS:
                positives += 1
        elif ident in NEGATIVE_READERS:
            assert record.get('error'), ident
        elif ident.startswith('R_V_'):
            assert record['accepted'] is False, ident
        elif ident == 'R_timeout_closed':
            assert record['outcome']['timed_out'] and not record['outcome']['success']
            assert record['elapsed_s'] < 2.5, '超时不是硬实时保证，但不应等满子进程三秒'
        elif ident == 'R_archive':
            assert record['current_destination'] == 'SYNTHETIC_NEW_RUN'
            assert record['destination'] == 'SYNTHETIC_OLD_RUN'
        elif ident == 'R_field_valid':
            assert record['validation']['valid'] is True
        else:
            raise AssertionError(f'没有定义验收预期：{ident}')
    for ident in ['R_E_spawn', 'R_tool_corrupt_field']:
        workflow = by_id[ident]['workflow']
        assert workflow['stage'] == 'Failed' and workflow['last_step']['status'] == 'Err'
        assert not workflow['solve_done']
    # 每个版本均复核文件散列；当前版本还核对实际输入与内核 CASE。
    archives, metrics = [], []
    for name in ['fine', 'serial']:
        case = root / 'cases' / name
        active = read_json(case / '03_project/active_run.json')
        for key, digest_key in [('source', 'source_sha256'), ('input', 'source_sha256'), ('memory', 'memory_sha256')]:
            assert sha256(Path(active[key])) == active[digest_key]
        latest = read_json(case / '04_results/latest.json')
        assert latest['source_directory'] == active['directory']
        for file in (case / '04_results/runs').glob('*/manifest.json'):
            manifest = read_json(file)
            assert manifest['files']
            for entry in manifest['files']:
                assert sha256(file.parent / entry['name']) == entry['sha256']
                assert sha256(Path(entry['source'])) == entry['sha256']
            archives.append(str(file))
        current = case / '04_results' / latest['directory'] / 'manifest.json'
        assert read_json(current) == latest
        # 遍历所有 ready 的真实运行，包含重复计算前的历史。
        for file in (case / '03_project/qflux_runs').glob('*/run.json'):
            state = read_json(file)
            assert state['ready']
            assert sha256(Path(state['input'])) == state['source_sha256']
            assert sha256(Path(state['memory'])) == state['memory_sha256']
            metrics.append(dict(case=name, **run_metrics(file.parent)))
        current_field = run_metrics(Path(active['directory']))['field']
        assert current_field['native_residual_limits']['fluid_main'] == {
            'continuity': 1e-4, 'U.x': 1e-5, 'U.y': 1e-5, 'U.z': 1e-5,
        }
    first = read_json(root / 'first-run.json')
    active_fine = read_json(root / 'cases/fine/03_project/active_run.json')
    assert first['directory'] != active_fine['directory']
    assert sha256(Path(first['input'])) == first['source_sha256']
    result = dict(status='passed', observation_count=len(records), successful_tool_steps=positives,
                  rejected_tool_steps=len(NEGATIVE_TOOLS), rejected_field_reads=len(NEGATIVE_READERS),
                  archives_verified=archives, runs=metrics,
                  note='反例失败是预期结果；这里不计算混合通过率。AI 文本样本另行人工评审。')
    (root / 'verification.json').write_text(json.dumps(result, ensure_ascii=False, indent=2), encoding='utf-8')
    print(json.dumps({key: value for key, value in result.items() if key not in {'runs', 'archives_verified'}}, ensure_ascii=False))


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--root', type=Path, default=DEFAULT_ROOT)
    try:
        main(parser.parse_args().root)
    except (OSError, ValueError, KeyError, AssertionError, StopIteration) as error:
        raise SystemExit(f'修复证据复核失败：{error}') from error
