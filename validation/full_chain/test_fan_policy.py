"""Synthetic setting fixtures for the no-write fan planner, not CFD solutions."""
import importlib.util
from pathlib import Path
import unittest

path = Path(__file__).resolve().parents[2]/'assets/skills/freecad-gmsh-qflux/scripts/fan_policy.py'
spec = importlib.util.spec_from_file_location('fan_policy', path)
planner = importlib.util.module_from_spec(spec)
spec.loader.exec_module(planner)


def sample():
    criterion = {k: dict(on=True,delta=1e-4) for k in ('continuity','momentum','turbulence')}
    def mon(name,t,var,**kwargs):
        return dict(name=name,type=t,on=1,regions=[1],vars=[dict(state=1,innerName=var)],**kwargs)
    rot = dict(axis=[0,0,-1],velocity=dict(type=0,const=[100]))
    body = dict(custom=dict(rotate=dict(axisAngleVelocity=rot)))
    out = dict(flowType=1,volumeRate=dict(type=0,const=[0.3]))
    region = dict(name='region-01', id=1, material=3,
                  solver=dict(time=1,energy=False,turbModel=dict(type=2,RANS=dict(type=2))),
                  motion=[dict(rigidBodySystem=dict(rigidBody=[body]))],
                  bc=[dict(name='Entrance',id=11,type=5),dict(name='Rotor',id=15,type=1),
                      dict(name='Exhaust',id=21,type=3,publicData=dict(momentum=out))])
    return dict(region=[region],UDF={},material=[dict(id=3,density=dict(type=0,const=[1.2]))],
                couplingSolver=dict(steady=dict(iters=200)),monitor=[
                mon('Residual',1,'continuity',criterion=criterion),
                mon('shaft',3,'total.z',ids=[15],center=dict(value=[0,0,0])),
                mon('Pressure',5,'p',method=0,surfaces=[dict(type=0,bc=11)]),
                mon('Pt2',5,'total_p',method=0,surfaces=[dict(type=0,bc=21)])])


class FanPlan(unittest.TestCase):
    def test_static_not_total_and_no_fabricated_flow(self):
        s=sample(); p=planner.describe(s,'a'*64)
        self.assertEqual([(m['patch'],m['variable'],m['method']) for m in p['missing']],
                         [(11,'total_p',0),(11,'rho',6),(21,'rho',6)])
        self.assertIsNone(p['policy'])
        self.assertFalse(p['auto_submit'])
        self.assertEqual(s,sample())
        for m in p['missing']:
            s['monitor'].append(dict(type=5,on=1,name=m['name'],method=m['method'],regions=[1],
                surfaces=[dict(type=0,bc=m['patch'])],vars=[dict(state=1,innerName=m['variable'])]))
        pol=planner.describe(s,'a'*64)['policy']
        self.assertEqual((pol['moment'],pol['outlet_total'],pol['axis']),('shaft','Pt2','z'))

    def test_guard_changed_physics_and_multiple_surfaces(self):
        for mutate in (lambda s:s['region'].append(s['region'][0]),
                       lambda s:s['monitor'][1].update(ids=[21]),
                       lambda s:s['monitor'][0]['criterion']['turbulence'].update(on=False),
                       lambda s:s['region'][0]['solver'].update(energy=True),
                       lambda s:s['material'][0]['density'].update(type=1),
                       lambda s:s['UDF'].update(udfDll=['external']),
                       lambda s:s['monitor'][3].update(name='../escape')):
            s=sample();mutate(s)
            with self.assertRaises(ValueError):
                planner.describe(s,'a'*64)

    def test_save_roundoff_does_not_allow_physics_or_variable_changes(self):
        self.assertTrue(planner.same_setting(0.029445984902781174,0.029445984902781178))
        self.assertFalse(planner.same_setting(True,1))
        self.assertFalse(planner.same_setting(0.,1e-20))
        self.assertFalse(planner.same_setting(0.0283,0.02830001))
        m=sample()['monitor'][3]
        before=planner.monitor_signature(m)
        m['runtimeFile']='reopened-directory'
        m['vars'].append(dict(state=-1,innerName='T'))
        m['vars'][0]['name']='Total-Pressure'
        self.assertEqual(before,planner.monitor_signature(m))
        m['vars'][0]['innerName']='p'
        self.assertNotEqual(before,planner.monitor_signature(m))
