"""Build a private, unsigned attribution and replay packet from fresh evidence."""
import argparse
import json
import os
from pathlib import Path
import re
import sys

sys.dont_write_bytecode = True
import grader as _grader
from contracts import LEDGER_FIELDS, SCOPES, GradeReceipt, PriorArt, load_json
ROOT = getattr(_grader, 'ROOT', Path(__file__).resolve().parents[1])
sha = _grader.sha
require = getattr(_grader, 'require', lambda ok, reason: (_ for _ in ()).throw(ValueError(reason)) if not ok else None)

FIELDS = LEDGER_FIELDS

def declaration_leaf(name):
    return _grader.split_lean_name(name)[-1] if hasattr(_grader, 'split_lean_name') else name.rsplit('.', 1)[-1]

def extract_header(source, decl):
    """Extract a complete indented theorem/lemma header through `:= by`."""
    leaf = re.escape(declaration_leaf(decl))
    m = re.search(r'(?ms)^\s*(?:theorem|lemma)\s+' + leaf + r'\b.*?\s*:=\s*by\b', source)
    return m.group(0).strip() if m else None


def pack(receipt, audit, scope, out, extra_decls=(), allowed_root=None):
    root = Path(allowed_root or os.environ.get('CONJECTION_ALLOWED_ROOT', ROOT)).resolve()
    require(out.resolve().is_relative_to(root), 'output outside workspace')
    g = GradeReceipt.parse(load_json(receipt.read_bytes()))
    a = PriorArt.parse(load_json(audit.read_bytes()))
    grader_path = Path(os.environ.get('CONJECTION_GRADER', Path(__file__).with_name('grader.py'))).resolve()
    require(g['grader_sha256']==sha(grader_path.read_bytes()), 'different grader')
    digest = sha(g['Solution_pp_all'].encode())
    require(g['Solution_pp_all']==g['Reference_pp_all']
            and digest==g['Reference_sha256']==g['Solution_sha256'], 'parity evidence')
    target = g['target']
    require(target==a.target and scope==a.claim_scope, 'audit binding')
    require(a.receipt_sha256==sha(receipt.read_bytes()), 'stale audit')
    challenge_decls = list(a.challenge_declarations or extra_decls)
    require(all(d in g['declaration_axioms'] for d in challenge_decls), 'missing declaration axioms')
    subjects=[]
    for path, h in g['inputs'].items():
        require(sha(Path(path).read_bytes())==h, 'stale '+path)
        subjects.append(dict(path=path,sha256=h))
    for path in [receipt,audit]:
        subjects.append(dict(path=str(path.resolve()),sha256=sha(path.read_bytes())))
    note = a.challenge_lean_note
    ledger = a.prior_art_ledger
    src = next(Path(p).read_text() for p in g['inputs'] if p.endswith('/Solution.lean'))
    headers = []
    for d in challenge_decls:
        header = extract_header(src, d)
        require(header and header in note, 'missing exact challenge wording')
        headers.append(header)
    require(headers and note == '\n\n'.join(headers), 'challenge mismatch')
    if scope=='record-improvement':
        require(all(re.search(r'Fintype\.card [^\n]+? = \d+|Fin \d+|\d+ ≤ N', h) for h in headers),
                'explicit order required')
    if scope=='exact-minimum':
        require(re.search(r'IsLeast .*?\} \d+',note,re.S), 'explicit least order required')
    evidence = {k:g[k] for k in ('target','lean_version','fc_pin','mathlib','axioms',
                                 'declaration_axioms','replay','grader_sha256')}
    evidence.update(pp_all_sha256=digest, v4_35_comparator_done=False,
                    reference_mode=g['reference_mode'])
    decision, lane, context = a.decision, a.lane, a.challenge_context
    record = dict(decision=decision,lane=lane,reference_mode=g['reference_mode'],challenge_context=context,subjects=subjects,claim_scope=scope,challenge_lean_note=note,
                  verification_evidence=evidence,prior_art_ledger=ledger,credit=a.credit)
    labels = ['Formal Conjectures main','Open PRs','Palomar','OMA and Left to Solve','Literature and UHD','Coverage limits']
    lines = '\n'.join(f'- **{label}** — {ledger[key]}' for label,key in zip(labels,FIELDS))
    files = '\n'.join(f"- `{item['sha256']}`  `{item['path']}`" for item in subjects)
    urls = dict.fromkeys(x['url'] for x in ledger.get('evidence',{}).values() if x['status']==200)
    links = '\n'.join('- <'+url+'>' for url in urls if '&cursor=' not in url)
    heading = decision if decision==lane else decision+' · '+lane
    credit = f"""# Lean credit for {target}

{a.credit}

## Prior art and coverage

{lines}

This ledger supports a scoped comparison only. It does not establish priority.

## Sources checked

{links}
"""
    human = f"""# {target}

**{heading} · {scope}** · Internal review only · Lean 4.35 comparator pending

The upstream type comparison covers `{target}`. The following declarations compiled
in the same bundle and have separate axiom reports. Preserve these headers in
Challenge.lean with their source imports, namespace, local definitions and binders.

{context}

```lean
{note}
```

{g['lean_version']}

- FC `{g['fc_pin']}`
- Mathlib `{g['mathlib']}`
- pp.all SHA-256 `{digest}`
- Target axioms {', '.join(g['axioms']) or 'none'}

## Local replay

```sh
{g['replay']}
```

## Subjects

{files}

{credit}
"""
    out.mkdir(parents=True,exist_ok=True)
    for filename,content in [('RECEIPT.md',human),('lean-credit.md',credit),
                             ('attestation.json',json.dumps(record,ensure_ascii=False,indent=2)+'\n')]:
        (out/filename).write_text(content)


if __name__=='__main__':
    os.umask(0o077)
    p=argparse.ArgumentParser(description='Write RECEIPT.md, lean-credit.md and an unsigned attestation.json. '
                              'Inputs follow contracts.GradeReceipt and contracts.PriorArt.')
    p.add_argument('--grader-receipt', type=Path, required=True)
    p.add_argument('--prior-art', type=Path, required=True)
    p.add_argument('--claim-scope', choices=SCOPES, required=True)
    p.add_argument('--out-dir', type=Path, required=True)
    p.add_argument('--extra-decls', action='append', default=[])
    p.add_argument('--allowed-root', type=Path)
    a=p.parse_args()
    try:
        pack(a.grader_receipt,a.prior_art,a.claim_scope,a.out_dir,a.extra_decls,a.allowed_root)
    except (ValueError,KeyError,TypeError,OSError,StopIteration) as err:
        p.error(str(err))
