"""Contract mutations and golden masters. Lean and git are faked; no process starts."""
import argparse
import json
import os
import re
import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
import contracts
import grader
import packet
import receipt_pack
import token_eval

REV = 'a' * 40
MATHLIB = 'b' * 40
ROW = dict(delta_id='d', mode='live', arm='raw', task='t', attempt=1, I=9, C=3, O=1)
SOLUTION = 'import Mathlib\nnamespace Demo\ntheorem goal (n : Nat) : n = n := by\n  rfl\nend Demo\n'
UPSTREAM = 'import Mathlib\nnamespace Demo\n/-- doc -/\ntheorem goal (n : Nat) : n = n := by\n  trivial\nend Demo\n'
TYPE = '∀ (n : Nat), @Eq.{1} Nat n n\n'


def mutate(base, **changes):
    out = {**base, **changes}
    return {k: v for k, v in out.items() if v is not ...}


class FakeLean:
    """Answers the exact command lines main_grade builds."""

    def __init__(self, work, solution_type=TYPE, axioms='[propext]', dirty='', exit_code=0):
        self.work, self.solution_type, self.axioms = work, solution_type, axioms
        self.dirty, self.exit_code, self.calls = dirty, exit_code, []

    def git(self, argv, text=False, **_):
        if 'status' in argv:
            return self.dirty
        return (MATHLIB if 'mathlib' in argv[2] else REV) + '\n'

    def run(self, argv, **_):
        args = argv[argv.index('lean') + 1 + len(grader.FLAGS):]
        self.calls.append(args)
        (self.work/'rss').write_text('1024\n')
        out = ''
        if args == ['--version']:
            out = 'Lean (version 4.34.1, fake)\n'
        elif args == ['ProbeReference.lean']:
            (self.work/'Reference.pp').write_text(TYPE)
        elif args == ['ProbeSolution.lean']:
            (self.work/'Solution.pp').write_text(self.solution_type)
            out = f"'Demo.goal' depends on axioms: {self.axioms}\n"
        return subprocess.CompletedProcess(argv, self.exit_code, out.encode(), b'')


class Grading(unittest.TestCase):
    def setUp(self):
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.root = Path(folder.name).resolve()
        self.pin, self.bundle, self.work = (self.root/x for x in ('pin', 'bundle', 'work'))
        for path in (self.pin/'.lake/packages/mathlib', self.bundle, self.work):
            path.mkdir(parents=True)
        (self.pin/'lean-toolchain').write_text('leanprover/lean4:v4.34.1\n')
        (self.pin/'lake-manifest.json').write_text(json.dumps(dict(packages=[dict(name='mathlib', rev=MATHLIB)])))
        (self.pin/'Up.lean').write_text(UPSTREAM)
        (self.bundle/'Solution.lean').write_text(SOLUTION)

    def grade(self, fake=None, **args):
        self.fake = fake or FakeLean(self.work)
        options = dict(fc_pin=self.pin, bundle_dir=self.bundle, target_decl='Demo.goal', reference_file='Up.lean',
                       reference_mode='upstream', expect_fc_rev=None, expect_toolchain=None, corpus_dir=None,
                       allow_trivial=False)
        with patch.object(grader.subprocess, 'run', self.fake.run), \
                patch.object(grader.subprocess, 'check_output', self.fake.git):
            return grader.main_grade(argparse.Namespace(**{**options, **args}), {}, self.work)

    def receipt(self):
        """What cli() writes for a PASS, without its lock."""
        return dict(status='PASS', grader_sha256=grader.sha(Path(grader.__file__).read_bytes()),
                    started_utc='2026-01-01T00:00:00Z', replay='python3 -B grader.py', **self.grade())

    def test_golden_receipt_and_command_sequence(self):
        got = self.grade()
        self.assertEqual(self.fake.calls, [
            ['--version'], ['-o', 'Reference.olean', 'Reference.lean'], ['-o', 'Solution.olean', 'Solution.lean'],
            ['ProbeReference.lean'], ['ProbeSolution.lean']])
        first = got['commands'][0]['argv']
        self.assertEqual(first[first.index('bwrap'):first.index('--bind')],
                         ['bwrap', '--die-with-parent', '--unshare-net', '--ro-bind', '/', '/',
                          '--dev', '/dev', '--proc', '/proc'])
        stable = {k: v for k, v in got.items() if k not in ('commands', 'inputs')}
        pp = grader.sha(TYPE.encode())
        self.assertEqual(stable, dict(
            fc_pin=REV, mathlib=MATHLIB, toolchain='leanprover/lean4:v4.34.1', target='Demo.goal',
            imports=['Mathlib'], reference_mode='upstream', materialized_modules=[],
            lean_version='Lean (version 4.34.1, fake)', Reference_sha256=pp, Solution_sha256=pp,
            Reference_pp_all=TYPE, Solution_pp_all=TYPE, axioms=['propext'],
            declaration_axioms={'Demo.goal': ['propext']}))
        self.assertEqual(sorted(Path(p).name for p in got['inputs']),
                         ['Solution.lean', 'Up.lean', 'lake-manifest.json', 'lean-toolchain'])

    def test_golden_frozen_reference(self):
        self.assertEqual(
            grader.frozen_reference(UPSTREAM, 'Demo.goal'),
            'import Mathlib\nnamespace Demo\n\n\nset_option linter.unusedVariables false in\n'
            'theorem gateReference : (∀ n : Nat, n = n) → True := fun _ => True.intro\n')

    def test_grading_negative_controls(self):
        for reason, fake, args in [
            ('pp.all mismatch', dict(solution_type='True\n'), {}),
            ('unexpected axioms', dict(axioms='[propext, extraAxiom]'), {}),
            ('dirty fc-pin', dict(dirty=' M x'), {}),
            ('Lean failed', dict(exit_code=1), {}),
            ('wrong fc-pin revision', {}, dict(expect_fc_rev='c' * 40)),
            ('wrong toolchain', {}, dict(expect_toolchain='other')),
            ('reference outside fc-pin', {}, dict(reference_file='/etc/hostname')),
            ('target declaration missing', {}, dict(target_decl='Demo.other')),
        ]:
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, re.escape(reason)):
                self.grade(FakeLean(self.work, **fake), **args)

    def test_every_receipt_mutation_is_rejected(self):
        good = self.receipt()
        contracts.GradeReceipt.parse(json.loads(json.dumps(good)))
        for key in good:
            with self.subTest(missing=key), self.assertRaises(contracts.ContractError):
                contracts.GradeReceipt.parse(mutate(good, **{key: ...}))
            with self.subTest(null=key), self.assertRaises(contracts.ContractError):
                contracts.GradeReceipt.parse(mutate(good, **{key: None}))
        bad_command = [mutate(good['commands'][0], exit=1)]
        for label, change in [
            ('status', dict(status='FAIL')), ('unknown', dict(satus='PASS')), ('short pin', dict(fc_pin='abc')),
            ('no commands', dict(commands=[])), ('failed command', dict(commands=bad_command)),
            ('bool exit', dict(commands=[mutate(good['commands'][0], exit=False)])),
            ('axiom', dict(axioms=['x'], declaration_axioms={'Demo.goal': ['x']})),
            ('axiom drift', dict(axioms=[])), ('no solution', dict(inputs={})),
        ]:
            with self.subTest(label=label), self.assertRaises(contracts.ContractError):
                contracts.GradeReceipt.parse(mutate(good, **change))

    def test_grader_output_packs_end_to_end(self):
        receipt, audit, out = (self.root/x for x in ('grade.json', 'prior.json', 'out'))
        receipt.write_text(json.dumps(self.receipt()))
        prior = dict(target='Demo.goal', claim_scope='new-bound', receipt_sha256=grader.sha(receipt.read_bytes()),
                     credit='Nobody', challenge_declarations=['Demo.goal'],
                     challenge_lean_note='theorem goal (n : Nat) : n = n := by',
                     prior_art_ledger=dict.fromkeys(contracts.LEDGER_FIELDS, 'none found'))

        def pack(**changes):
            audit.write_text(json.dumps(mutate(prior, **changes)))
            receipt_pack.pack(receipt, audit, 'new-bound', out, allowed_root=self.root)
        pack()
        self.assertEqual(sorted(p.name for p in out.iterdir()), ['RECEIPT.md', 'attestation.json', 'lean-credit.md'])
        self.assertEqual(json.loads((out/'attestation.json').read_text())['verification_evidence']['mathlib'], MATHLIB)
        ledger = prior['prior_art_ledger']
        for reason, change in [
            ('stale audit', dict(receipt_sha256='0' * 64)), ('missing credit', dict(credit=...)),
            ('unknown field', dict(decison='GO')), ('invalid decision', dict(decision='MAYBE')),
            ('audit binding', dict(target='Demo.other')), ('missing palomar', dict(prior_art_ledger=mutate(ledger, palomar=...))),
            ('invalid palomar', dict(prior_art_ledger=mutate(ledger, palomar=' '))),
            ('evidence', dict(prior_art_ledger=mutate(ledger, evidence={'a': {'url': 'x'}}))),
            ('missing declaration axioms', dict(challenge_declarations=['Demo.aux'])),
            ('challenge', dict(challenge_lean_note='theorem goal : False := by')),
        ]:
            with self.subTest(reason=reason), self.assertRaisesRegex(ValueError, reason):
                pack(**change)


class Records(unittest.TestCase):
    def test_token_rows(self):
        result = token_eval.evaluate([ROW, dict(ROW)])
        self.assertEqual(result['arms']['live/raw']['I-C+O'], 7)
        self.assertEqual(result['decision'], dict(live='DISABLE_LIVE_V1B', bounded='DISABLE_BOUNDED_V1B'))
        for label, change in [
            ('missing', dict(task=...)), ('unknown', dict(verifed=True)), ('string count', dict(I='9')),
            ('bool count', dict(O=True)), ('negative', dict(O=-1)), ('cache', dict(C=10)),
            ('mode', dict(mode='warm')), ('arm', dict(arm='v2')), ('attempt', dict(attempt='1')),
            ('truthy verified', dict(verified='yes')), ('verified without receipt', dict(verified=True)),
        ]:
            with self.subTest(label=label), self.assertRaises(ValueError):
                token_eval.evaluate([mutate(ROW, **change)])
        with self.assertRaisesRegex(ValueError, 'conflicting'):
            token_eval.evaluate([ROW, mutate(ROW, O=2)])

    def test_json_boundary(self):
        for raw in ('{"a":1,"a":2}', '{"a":NaN}', '{', b'\xff'):
            with self.subTest(raw=raw), self.assertRaises(contracts.ContractError):
                contracts.load_json(raw)

    def test_packet_edits_only_a_fresh_scratch_copy(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(packet, 'environment', return_value={}), \
                patch.object(packet, 'resolve_config', return_value=(Path(tmp), Path(tmp), '', '', '')), \
                patch.dict(os.environ, CONJECTION_ALLOWED_ROOT=tmp):
            path = Path(tmp).resolve()/'A.lean'
            path.write_text('theorem α : True := by trivial')
            live = packet.make(path, 'α', limit=1)
            self.assertEqual((live['mode'], live['source']), ('live', ''))
            data = packet.make(path, 'α')
            self.assertEqual((data['mode'], data['span'], data['hole'], data['omissions']),
                             ('bounded', [0, 31], [20, 31], []))
            packet.apply(data, b' True.intro')
            self.assertEqual(path.read_text(), 'theorem α : True := True.intro')
            with self.assertRaisesRegex(ValueError, 'stale packet'):
                packet.apply(data, b'')
            with patch.dict(os.environ, CONJECTION_ALLOWED_ROOT=tmp + '/elsewhere'), \
                    self.assertRaisesRegex(ValueError, 'outside allowed root'):
                packet.apply(data, b'')

    def test_packet_default_toolchain_when_grader_tc_empty(self):
        import importlib
        env = {k: v for k, v in os.environ.items() if k != 'CONJECTION_TOOLCHAIN'}
        with patch.dict(os.environ, env, clear=True), patch.object(grader, 'TC', ''):
            reloaded = importlib.reload(packet)
            self.assertEqual(reloaded.DEFAULT_TC, 'leanprover/lean4:v4.34.1')
            with tempfile.TemporaryDirectory() as tmp:
                with patch.object(reloaded.subprocess, 'check_output', return_value=REV + '\n'):
                    _, _, resolved_tc, _, _ = reloaded.resolve_config(fc_pin=tmp, allowed_root=tmp)
                    self.assertEqual(resolved_tc, 'leanprover/lean4:v4.34.1')
        importlib.reload(packet)


if __name__ == '__main__':
    unittest.main()
