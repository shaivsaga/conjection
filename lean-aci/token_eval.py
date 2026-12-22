"""Each JSONL row contains a unique provider delta id, never a cumulative counter."""
import argparse
import json
from collections import defaultdict
from pathlib import Path
from contracts import GradeReceipt, TokenRow, load_json

def evaluate(rows):
    seen={}
    totals=defaultdict(lambda:dict(C=0,I=0,O=0,reads=0,repeats=0,checks=0,expansions=0,calls=0))
    accepted=defaultdict(set)
    starts=defaultdict(set)
    tasks=defaultdict(set)
    for raw in rows:
        row=TokenRow.parse(raw)
        if row.delta_id in seen:
            if seen[row.delta_id]!=row:raise ValueError('conflicting delta')
            continue
        seen[row.delta_id]=row
        k=row.mode+'/'+row.arm
        t=totals[k]
        starts[k].add((row.task,row.attempt))
        tasks[k].add(row.task)
        for key in t:t[key]+=getattr(row,key)
        if row.verified:
            from grader import sha, FC
            r=GradeReceipt.parse(load_json(Path(row.receipt).read_bytes()))
            if not (r['fc_pin']==FC and r['Solution_sha256']==r['Reference_sha256']==sha(r['Solution_pp_all'].encode()) and r['target']==row.target):raise ValueError('unverified receipt')
            accepted[k].add((row.task,row.target))
    for k,t in totals.items():
        n=len(accepted[k])
        t.update({'I-C':t['I']-t['C'],'I+O':t['I']+t['O'],'I-C+O':t['I']-t['C']+t['O']})
        t['per_verified']={x:t[x]/n if n else None for x in ['C','I-C','O','I+O','I-C+O']}
        t.update(verified=n,attempts=len(starts[k]),repeat_rate=t['repeats']/t['reads'] if t['reads'] else None,
                 expansion_rate=t['expansions']/t['checks'] if t['checks'] else None)
    decisions={}
    for mode in ('live','bounded'):
        a,b=mode+'/raw',mode+'/v1b'
        if not accepted[a] or tasks[a]!=tasks[b] or not accepted[a]<=accepted[b]:
            decisions[mode]='DISABLE_'+mode.upper()+'_V1B'
        else:
            diff=totals[b]['per_verified']['I-C+O']-totals[a]['per_verified']['I-C+O']
            decisions[mode]='DISABLE_'+mode.upper()+'_V1B' if diff>0 else 'NO_PRIMARY_REGRESSION'
    return dict(arms=dict(totals),decision=decisions)

if __name__=='__main__':
    p=argparse.ArgumentParser(description='Compare billable tokens per verified result. Rows follow contracts.TokenRow.')
    p.add_argument('jsonl',type=Path)
    a=p.parse_args()
    print(json.dumps(evaluate(load_json(line) for line in a.jsonl.read_text().splitlines()),indent=2))
