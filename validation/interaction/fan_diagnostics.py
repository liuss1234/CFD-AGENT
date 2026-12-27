"""Black-box checks for --list-tasks. Synthetic files only; no vendor processes."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile


def digest(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def dump(p, data):
    p.write_text(json.dumps(data), encoding='utf-8')


def fixture(root, change):
    d = root / '03_project/qflux_runs/job-test'
    d.mkdir(parents=True)
    q, field = d / 'x.qfx', d / 'x-00020.dat'
    q.write_bytes(b'input for tests'); field.write_bytes(b'field for tests')
    policy = dict(kind='steady_fan_v1', source_sha256=digest(q), region='region-01',
                  inlet_total='Pt1', outlet_total='Pt2', moment='Mx', axis='x',
                  inlet_mass='Flow1', outlet_mass='Flow2', density_kg_m3=2,
                  fixed_outlet_m3_s=0.5, max_iterations=20, residual_limit=1e-4,
                  window=10, pressure_span_pct=2, torque_span_pct=2, flow_span_pct=1,
                  mass_error_pct=0.1)
    if change == 'alias':
        policy['inlet_mass'] = 'FLOW2'
    if change == 'foreign':
        policy['source_sha256'] = '0' * 64
    pol = d / 'fan-policy.json'
    dump(pol, policy)
    hashes = {}
    specs = {'Pt1': ('total_p', 12), 'Pt2': ('total_p', 22), 'Mx': ('Total.x', -0.25),
             'Flow1': ('massFlowRate', -1), 'Flow2': ('massFlowRate', 1),
             'Residual': ('continuity U.x U.y U.z epsilon k walltime lefttime', '1e-5 0 0 0 0 0 999 0')}
    for name, (header, value) in specs.items():
        path = d / f'region-01-{name}.dat'
        if name == 'Pt1' and change == 'static':
            header = 'p'
        lines = [f'#iter {header}']
        for i in range(1, 21):
            v = value
            if name == 'Residual' and change == 'residual' and i == 20:
                v = '0 0 0 0 0 .001 999 0'
            if name == 'Pt2' and change == 'drift' and i <= 10:
                v = 21
            if name == 'Pt2' and change == 'zero':
                v = 12
            if name == 'Flow1' and change == 'leak':
                v = -0.99
            if name == 'Flow1' and change == 'oscillation' and i % 2:
                v = -0.96
            if name == 'Mx' and change == 'torque' and i == 20:
                v = -0.28
            if name == 'Mx' and change == 'missing' and i == 14:
                continue
            if name == 'Mx' and change == 'nan' and i == 20:
                v = 'nan'
            if name == 'Pt1' and change == 'late' and i == 20:
                break
            lines.append(f'{i} {v}')
        path.write_text('\n'.join(lines)+'\n', encoding='utf-8')
        hashes[name] = digest(path)
        if name == 'Pt2' and change == 'edited':
            path.write_bytes(path.read_bytes()+b'\n')
    state = dict(state='finished', job_id='test', directory=str(d), iteration=20,
                 qfx=str(q), qfx_sha=digest(q), field=str(field), field_sha=digest(field),
                 source_sha=digest(q), exit=0, fan_policy_sha256=digest(pol), fan_monitor_sha256=hashes)
    if change == 'policy':
        pol.write_bytes(pol.read_bytes() + b' ')
    if change == 'field':
        field.write_bytes(b'other field')
    dump(d / 'state.json', state)


def main(exe):
    for change, expected in {
        'clean': 'stable', 'drift': 'unstable', 'torque': 'unstable', 'leak': 'unstable',
        'oscillation': 'unstable', 'residual': 'residual_not_met', 'zero': 'indeterminate',
        'alias': 'invalid_evidence', 'static': 'invalid_evidence', 'missing': 'invalid_evidence',
        'nan': 'invalid_evidence', 'late': 'invalid_evidence', 'edited': 'invalid_evidence',
        'policy': 'invalid_evidence', 'foreign': 'invalid_evidence', 'field': 'invalid_evidence',
    }.items():
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp).resolve()
            fixture(root, change)
            before = {p: digest(p) for p in root.rglob('*') if p.is_file()}
            data = subprocess.check_output([exe, '--list-tasks', str(root)], timeout=30)
            assert before == {p: digest(p) for p in root.rglob('*') if p.is_file()}
            task, = json.loads(data)['tasks']
            result = task.get('fan_diagnosis', {})
            assert result.get('status') == expected, (change, result, task['acceptance'])
            if change == 'clean':
                assert result['metrics']['pressure_rise_pa']['last'] == 10
                assert result['metrics']['inlet_m3_s']['last'] == 0.5
                assert result['metrics']['torque_nm']['last'] == -0.25
                assert result['metrics']['max_residual'] == 1e-5
            assert result['action'] and 'verified_metrics' not in task
            print(change, expected)


if __name__ == '__main__':
    main(sys.argv[1])
