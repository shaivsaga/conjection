"""Stop the batch at the first unexpected control outcome."""
import json
from pathlib import Path
import subprocess
import tempfile

import os
from grader import ROOT, PIN
def integration():
    BUNDLE = Path(os.environ['ACI_TEST_BUNDLE']).resolve()
    original = (BUNDLE/'Solution.lean').read_text()
    altered = original.replace('theorem conjecture327 :','theorem conjecture327 : True →').replace('  intro h\n  exact Witness.not_', '  intro _ h\n  exact Witness.not_')
    controls = [('positive',original,None), ('altered',altered,'pp.all mismatch'),
                ('run_cmd',original+'\nexample : True := by run_cmd\n','forbidden token run_cmd'),
                ('axiom',original+'\naxiom injected : False\n','forbidden token axiom')]
    out = ROOT/'controls'
    out.mkdir(exist_ok=True)
    for label, src, reason in controls:
        with tempfile.TemporaryDirectory(dir=ROOT) as tmp:
            bundle = Path(tmp) if reason else BUNDLE
            if reason:
                (bundle/'Solution.lean').write_text(src)
            receipt = out/(label+'.json')
            proc = subprocess.run(['python3',Path(__file__).with_name('grader.py').resolve(),'--bundle-dir',bundle,
                '--fc-pin',PIN,
                '--target-decl','WrittenOnTheWallII.GraphConjecture327.conjecture327',
                '--upstream-file','FormalConjectures/WrittenOnTheWallII/GraphConjecture327.lean',
                '--out',receipt],cwd=ROOT)
            result = json.loads(receipt.read_text())
            if (proc.returncode, result['status'], result.get('reason')) != (
                    int(bool(reason)), 'FAIL' if reason else 'PASS', reason):
                raise SystemExit('STOP unexpected control result: '+label)
            print('PASS',label,'exit',proc.returncode,flush=True)


import unittest
from unittest.mock import patch
import grader
import lean_check
import packet
import receipt_pack
import token_eval


class Controls(unittest.TestCase):
    def test_source_policy(self):
        for word in grader.BLOCK.pattern.split('(?:',1)[1].split(')',1)[0].split('|'):
            self.assertTrue(grader.BLOCK.search('example : True := by ' + word))
        self.assertFalse(grader.BLOCK.search('example : True := by trivial'))

    def test_statement(self):
        target = 'WrittenOnTheWallII.GraphConjecture327.conjecture327'
        path = 'FormalConjectures/WrittenOnTheWallII/GraphConjecture327.lean'
        src = 'open SimpleGraph\ntheorem conjecture327 : True := by\n  trivial'
        code, _, _ = grader.reference(path, src, target, [], None)
        self.assertIn('( True) → True', code)
        self.assertNotIn('trivial', code)
        with self.assertRaises(ValueError):
            grader.reference(path, src, target+'x', [], None)

    @patch('packet.environment', return_value={})
    def test_packet(self, env):
        with tempfile.TemporaryDirectory() as tmp, patch.object(packet, 'ROOT', Path(tmp)):
            p = Path(tmp)/'scratch'/'A.lean'
            p.parent.mkdir()
            p.write_text('theorem α : True := by trivial')
            self.assertEqual(packet.make(p,'α',limit=1)['mode'],'live')
            data = packet.make(p,'α')
            packet.apply(data,b' True.intro')
            self.assertEqual(p.read_text(),'theorem α : True := True.intro')
            with self.assertRaises(ValueError):
                packet.apply(data,b'')

    def test_diagnostics(self):
        line = b'{"severity":"error","data":"bad"}\n'
        groups, errors = lean_check.cluster(line*2+b'?', '')
        self.assertEqual(len(groups[0]['ranges']),2)
        self.assertEqual(errors,[[len(line)*2,len(line)*2+1]])
        self.assertEqual(lean_check.status(124,b'',b'',[]),'timeout')

    def test_cost(self):
        row = dict(delta_id='d',mode='live',arm='raw',task='t',attempt=1,I=9,C=3,O=1)
        result = token_eval.evaluate([row,row])
        self.assertEqual(result['arms']['live/raw']['I-C+O'],7)
        self.assertEqual(result['decision']['live'],'DISABLE_LIVE_V1B')
        with self.assertRaises(ValueError):
            token_eval.evaluate([row,dict(row,O=2)])

    def test_failed_receipt(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(receipt_pack,'ROOT',Path(tmp)):
            p = Path(tmp)/'result.json'
            p.write_text('{"status":"FAIL"}')
            with self.assertRaisesRegex(ValueError,'unsuccessful'):
                receipt_pack.pack(p,p,'new-bound',Path(tmp))


if __name__ == '__main__':
    unittest.main()
