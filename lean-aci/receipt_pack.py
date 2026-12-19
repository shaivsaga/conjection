"""Build a private, unsigned attribution and replay packet from fresh evidence."""
import argparse
import json
import os
from pathlib import Path
import re
import sys

sys.dont_write_bytecode = True
from grader import ALLOW, FC, ML, ROOT, extras, require, sha

SCOPES = ('record-improvement', 'exact-minimum', 'new-bound',
          'conditional-reduction', 'known-formalization')
FIELDS = ('formal_conjectures_main', 'open_prs', 'palomar', 'oma_left_to_solve',
          'literature_uhd', 'limitations')


def pack(receipt, audit, scope, out):
    require(out.resolve().is_relative_to(ROOT), 'output outside workspace')
    g = json.loads(receipt.read_bytes())
    a = json.loads(audit.read_bytes())
    require(FC and ML and g['status']=='PASS' and g['fc_pin']==FC and g['mathlib']==ML, 'unsuccessful or wrong pin')
    require(g['grader_sha256']==sha((Path(__file__).with_name('grader.py')).read_bytes()), 'different grader')
    require(g['lean_version'].startswith('Lean (version 4.34.1,'), 'wrong Lean')
    require(g['commands'] and all(c['exit']==0 and c['peak_rss_kib']>0 and c['wall_seconds']>=0
                                 for c in g['commands']), 'failed or missing commands')
    digest = sha(g['Solution_pp_all'].encode())
    require(g['Solution_pp_all'] and g['Solution_pp_all']==g['Reference_pp_all']
            and digest==g['Reference_sha256']==g['Solution_sha256'], 'parity evidence')
    target = g['target']
    require(target==a['target'] and scope==a['claim_scope'], 'audit binding')
    require(a['receipt_sha256']==sha(receipt.read_bytes()), 'stale audit')
    for d in [target,*extras(target)]:
        require(set(g['declaration_axioms'][d])<=ALLOW, 'unexpected axiom')
    require(g['axioms']==g['declaration_axioms'][target], 'inconsistent axioms')
    subjects=[]
    for path, h in g['inputs'].items():
        require(sha(Path(path).read_bytes())==h, 'stale '+path)
        subjects.append(dict(path=path,sha256=h))
    for path in [receipt,audit]:
        subjects.append(dict(path=str(path.resolve()),sha256=sha(path.read_bytes())))
    note = a['challenge_lean_note'].strip()
    ledger = a['prior_art_ledger']
    require(note and a['credit'].strip() and all(ledger[k].strip() for k in FIELDS), 'incomplete ledger')
    src = next(Path(p).read_text() for p in g['inputs'] if p.endswith('/Solution.lean'))
    headers = []
    for d in a['challenge_declarations']:
        require(d in extras(target), 'unverified challenge')
        header = re.search(r'^theorem '+re.escape(d.rsplit('.',1)[1])+r'\b.*?(?= := by\n)',src,re.M|re.S)
        require(header and header[0] in note, 'missing exact challenge wording')
        headers.append(header[0])
    require(headers and note == '\n\n'.join(headers), 'challenge mismatch')
    if scope=='record-improvement':
        require(all(re.search(r'Fintype\.card [^\n]+? = \d+|Fin \d+|\d+ ≤ N', h) for h in headers),
                'explicit order required')
    if scope=='exact-minimum':
        require(re.search(r'IsLeast .*?\} \d+',note,re.S), 'explicit least order required')
    evidence = {k:g[k] for k in ('target','lean_version','fc_pin','mathlib','axioms',
                                 'declaration_axioms','replay','grader_sha256')}
    evidence.update(pp_all_sha256=digest)
    decision = a.get('decision','HOLD')
    lane = a.get('lane','unassigned')
    context = a.get('challenge_context','')
    require(decision in ('GO','HOLD','KILL'), 'invalid decision')
    record = dict(decision=decision,lane=lane,challenge_context=context,subjects=subjects,claim_scope=scope,challenge_lean_note=note,
                  verification_evidence=evidence,prior_art_ledger=ledger,credit=a['credit'])
    labels = ['Formal Conjectures main','Open PRs','Palomar','OMA and Left to Solve','Literature and UHD','Coverage limits']
    lines = '\n'.join(f'- **{label}** — {ledger[key]}' for label,key in zip(labels,FIELDS))
    files = '\n'.join(f"- `{item['sha256']}`  `{item['path']}`" for item in subjects)
    urls = dict.fromkeys(x['url'] for x in ledger.get('evidence',{}).values() if x['status']==200)
    links = '\n'.join('- <'+url+'>' for url in urls if '&cursor=' not in url)
    heading = decision if decision==lane else decision+' · '+lane
    credit = f"""# Lean credit for {target}

{a['credit']}

## Prior art and coverage

{lines}

This ledger supports a scoped comparison only. It does not establish priority.

## Sources checked

{links}
"""
    human = f"""# {target}

**{heading} · {scope}** · Unsigned local review

The upstream type comparison covers `{target}`. The following declarations compiled
in the same bundle and have separate axiom reports. Preserve these headers in
Challenge.lean with their source imports, namespace, local definitions and binders.

{context}

```lean
{note}
```

{g['lean_version']}

- FC `{FC}`
- Mathlib `{ML}`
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
    p=argparse.ArgumentParser()
    p.add_argument('--grader-receipt', type=Path, required=True)
    p.add_argument('--prior-art', type=Path, required=True)
    p.add_argument('--claim-scope', choices=SCOPES, required=True)
    p.add_argument('--out-dir', type=Path, required=True)
    a=p.parse_args()
    try:
        pack(a.grader_receipt,a.prior_art,a.claim_scope,a.out_dir)
    except (ValueError,KeyError,TypeError,OSError,StopIteration) as err:
        p.error(str(err))
