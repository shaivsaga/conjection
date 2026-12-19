"""Unit and mutation controls for the unified open-closed grader."""
import json, os, subprocess, tempfile, unittest
from pathlib import Path
import grader

class GraderControls(unittest.TestCase):
    def test_forbidden_tokens(self):
        for token in ('sor'+'ry','ad'+'mit','ax'+'iom','native_'+'decide','uns'+'afe','run_'+'cmd'):
            self.assertIsNotNone(grader.FORBIDDEN.search('example := by '+token))
        self.assertIsNone(grader.FORBIDDEN.search('example := by trivial'))

    def test_anti_gaming(self):
        with self.assertRaises(ValueError):
            grader.anti_gaming_check('namespace Wave2Shift2\ntheorem x : True := by trivial\nend Wave2Shift2','x',None,False)
        with self.assertRaises(ValueError):
            grader.anti_gaming_check('theorem x : True := by exact Mathlib.foo','x',None,False)

    def test_allow_trivial(self):
        grader.anti_gaming_check('namespace Wave2Shift2\ntheorem x : True := by trivial\nend Wave2Shift2','x',None,True)

    def test_guillemet_name_split(self):
        self.assertEqual(grader.split_lean_name('Arxiv.«2607.08366».minModulus_pos'),
                         ['Arxiv', '«2607.08366»', 'minModulus_pos'])
        self.assertEqual(grader.parent_name('Arxiv.«2606.03696».Bondy', 1),
                         'Arxiv.«2606.03696»')

    def test_frozen_reference_accepts_lemma_and_binders(self):
        src = '''namespace Arxiv.«2607.08366»\nlemma minModulus_pos (x : Nat)\n    (h : x = x) : x = x := by\n  exact h\nend Arxiv.«2607.08366»\n'''
        frozen = grader.frozen_reference(src, 'Arxiv.«2607.08366».minModulus_pos')
        self.assertIn('theorem gateReference', frozen)
        self.assertIn('∀ x : Nat', frozen)


def integration():
    bundle = Path(os.environ['ACI_TEST_BUNDLE']).resolve()
    pin = Path(os.environ['ACI_TEST_FC_PIN']).resolve()
    target = os.environ['ACI_TEST_TARGET']
    reference = os.environ['ACI_TEST_REFERENCE']
    original = (bundle/'Solution.lean').read_text()
    cases=[('positive',original,None),('mismatch',original.replace('theorem ', 'theorem changed_'), 'pp.all mismatch'),
           ('blocked1',original+'\nexample : True := by '+'sor'+'ry\n','forbidden token '+'sor'+'ry'),
           ('blocked2',original+'\n'+'ax'+'iom injected : False\n','forbidden token '+'ax'+'iom'),
           ('anti', 'namespace Wave2Shift2\n'+original+'\nend Wave2Shift2\n','anti-gaming synthetic run namespace')]
    for label,src,reason in cases:
        with tempfile.TemporaryDirectory() as td:
            b=Path(td); (b/'Solution.lean').write_text(src)
            out=b/'receipt.json'
            cmd=['python3',str(Path(__file__).with_name('grader.py')),'--bundle-dir',str(b),'--fc-pin',str(pin),'--target-decl',target,'--reference-file',reference,'--out',str(out)]
            p=subprocess.run(cmd)
            r=json.loads(out.read_text())
            if (p.returncode, r['status'], r.get('reason')) != (0,'PASS',None) if reason is None else (p.returncode,r['status'],r.get('reason')) != (1,'FAIL',reason):
                raise SystemExit(f'control failed {label}: {r}')
