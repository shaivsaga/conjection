"""No command may accept a proof while acceptance is withdrawn. Lean is faked."""
import contextlib
import io
import json
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch
import grader
import token_eval

HERE = Path(__file__).parent


class Withdrawn(unittest.TestCase):
    def test_grade_fails_when_every_check_succeeds(self):
        with tempfile.TemporaryDirectory() as tmp:
            out, shown = Path(tmp)/'grade.json', io.StringIO()
            argv = ['grader.py', '--bundle-dir', tmp, '--fc-pin', tmp, '--target-decl', 'Demo.goal', '--out', str(out)]
            with patch.object(sys, 'argv', argv), patch.object(grader, 'ROOT', Path(tmp)), \
                    patch.object(grader.fcntl, 'flock'), patch.object(grader, 'main_grade', return_value={'axioms': []}), \
                    contextlib.redirect_stdout(shown):
                self.assertEqual(grader.cli(), 1)
            receipt = json.loads(out.read_text())
        self.assertEqual((receipt['status'], receipt['reason'], receipt['axioms']),
                         ('FAIL', grader.ACCEPTANCE_WITHDRAWN, []))
        self.assertNotIn('PASS', shown.getvalue() + json.dumps(receipt))

    def test_receipt_command_always_fails(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp)/'out'
            ran = subprocess.run([sys.executable, '-B', HERE/'receipt_pack.py', '--grader-receipt', 'g', '--prior-art', 'p',
                                  '--claim-scope', 'new-bound', '--out-dir', out], capture_output=True, text=True)
            self.assertEqual(ran.returncode, 1)
            self.assertIn(grader.ACCEPTANCE_WITHDRAWN, ran.stderr)
            self.assertFalse(out.exists())

    def test_verified_token_rows_are_refused(self):
        row = dict(delta_id='d', mode='live', arm='raw', task='t', attempt=1, I=9, C=3, O=1,
                   verified=True, receipt='old.json', target='Demo.goal')
        with self.assertRaisesRegex(ValueError, 'acceptance withdrawn'):
            token_eval.evaluate([row])


if __name__ == '__main__':
    unittest.main()
