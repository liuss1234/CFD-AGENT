"""Offline paired pipe regression. Supply the actual PreparePipe.java working directory.
No STAR launch; compare only the controlled validation fixture, never arbitrary .sim files.
"""
import argparse
import csv
import hashlib
import json
import math
from pathlib import Path
import subprocess


def require(ok, message):
    if not ok:
        raise ValueError(message)


def sha(path):
    h = hashlib.sha256()
    with path.open('rb') as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b''):
            h.update(chunk)
    return h.hexdigest()


def row(exe, case, source, job=None):
    flags = getattr(subprocess, 'CREATE_NO_WINDOW', 0)
    result = json.loads(subprocess.check_output([exe, '--list-tasks', case], creationflags=flags, timeout=180))
    require(result['read_only'] and not result['truncated'] and not result['unreadable'], 'incomplete snapshot')
    found, = [t for t in result['tasks'] if t['key']['source'] == source and t['key'].get('job_id') == job]
    return found


def compare(exe, qflux, prepared, star, job):
    a = row(exe, qflux, 'gui')
    b = row(exe, star, 'star', job)
    require(a['acceptance'] == 'gui_result_verified' and b['acceptance'] == 'star_field_verified', 'unsigned case')
    q = a['verified_metrics']
    require(q['conditions'] == dict(cells=5280, size_m=[.12, .01, .01], density_kg_m3=997.,
            viscosity_pa_s=.00089, inlet_m_s=.01, outlet_gauge_pa=0.), 'not the reference case')
    base = star / '03_project/star_runs' / ('job-' + job)
    setup = json.loads((qflux / '03_project/pipe.setup.json').read_text(encoding='utf-8'))
    require(setup['physics']['momentum_scheme'] == 'FirstUpwind' and setup['physics']['turbulence']=='Laminar', 'settings')
    mesh = sha(qflux / '02_mesh/pipe.cgns')
    require(mesh == setup['mesh']['sha256'] == sha(prepared / 'pipe.cgns'), 'different source grid')
    require(sha(prepared / 'PreparePipe.java') == sha(Path(__file__).with_name('PreparePipe.java')), 'different fixture')
    require(sha(prepared / 'pipe.sim') == sha(base / 'source.sim'), 'different SIM')
    require(b['star_field']['cells'] == 5280 and b['star_field']['regions'] == 1 and b['star_field']['start'] == 0,
            'different mesh or restart')
    require(b['iteration'] == 220 and b['star_field']['residuals'] == 4 and 0 <= b['max_residual'] <= 1e-6,
            'STAR terminal samples outside this regression envelope')
    with (base / 'reopen/readback.tsv').open(encoding='utf-8') as f:
        reports = {(r[1], r[2], r[3]): float(r[4]) for r in csv.reader(f, delimiter='\t') if r[0] == 'report'}
    pin, pout = [reports['AreaAverageReport', 'PipePressure' + s, 'Pa'] for s in ('In', 'Out')]
    mi, mo = [reports['MassFlowReport', 'PipeMass' + s, 'kg/s'] for s in ('In', 'Out')]
    expected = 997 * .01 * 12 * .005 ** 2 * math.sin(math.pi / 12)
    require(mi < 0 < mo and abs(abs(mi) / expected - 1) < 1e-6 and abs(pout) < 1e-7, 'boundary mismatch')
    balance = abs(mi + mo) / abs(mi) * 100
    delta = ((pin - pout) / q['pressure_drop_pa'] - 1) * 100
    require(balance <= .01 and q['mass_imbalance_pct'] <= .01 and abs(delta) <= 1., 'paired regression failed')
    return dict(mesh_sha256=mesh, cells=5280, qflux_dp_pa=q['pressure_drop_pa'], star_dp_pa=pin-pout,
                star_minus_qflux_pct=delta, star_mass_balance_pct=balance, star_mass_in_kg_s=mi,
                star_mass_out_kg_s=mo, star_iteration=b['iteration'], qflux_iteration=a['iteration'],
                star_terminal_residual=b['max_residual'], physical_acceptance=False,
                scope='same input CGNS and controlled laminar pipe recipe, not fan validation')


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ('exe', 'qflux', 'prepared', 'star'):
        parser.add_argument(name, type=Path)
    parser.add_argument('job')
    print(json.dumps(compare(**vars(parser.parse_args())), indent=2))
