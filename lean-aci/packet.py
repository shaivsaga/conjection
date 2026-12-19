"""Conservative, single-dispatch Lean source packets for ordinary line-oriented declarations."""
import argparse
import json
import os
import re
import subprocess
from pathlib import Path
from grader import PIN, TC, FC, ML, ROOT, sha, require

DECL = re.compile(r'^(?:@\[.*?\] )?(?:(?:private|protected|noncomputable|public) )*(?:theorem|lemma|def|abbrev|instance|structure|class)\s+([\w.\'₀-₉]+)',re.M)
COMMAND = re.compile(r'^(?:\S)',re.M)
CTX = re.compile(r'^(?:namespace|section|noncomputable section|end|variable[s]?|open|(?:local |scoped )?(?:notation|infix\w*|instance)|(?:public )?import)\b')
def environment():
    require(os.environ.get('FC_ROOT') and FC and ML, 'missing pins')
    paths=[PIN,PIN/'.lake/packages/mathlib']
    for p,commit in zip(paths,[FC,ML]):
        require(subprocess.check_output(['git','--no-optional-locks','-C',p,'rev-parse','HEAD'],text=True).strip()==commit,'pin drift')
        require(not subprocess.check_output(['git','--no-optional-locks','-C',p,'status','--porcelain','-uno']),'dirty pin')
    require((PIN/'lean-toolchain').read_text().strip()==TC,'toolchain drift')
    return dict(fc=FC,mathlib=ML,toolchain=TC,manifest=sha((PIN/'lake-manifest.json').read_bytes()))

def blocks(s):
    # Mask nested comments without moving offsets.
    masked=list(s)
    depth=0
    i=0
    while i<len(s):
        if s[i:i+2]=='/-':
            depth+=1
            masked[i:i+2]='  '
            i+=2
        elif depth and s[i:i+2]=='-/':
            depth-=1
            masked[i:i+2]='  '
            i+=2
        elif depth:
            if s[i]!='\n':masked[i]=' '
            i+=1
        elif s[i:i+2]=='--':
            j=s.find('\n',i)
            if j<0:j=len(s)
            masked[i:j]=' '*(j-i)
            i=j
        else:i+=1
    require(not depth,'unterminated comment')
    view=''.join(masked)
    starts=[m.start() for m in COMMAND.finditer(view)]+[len(s)]
    for i,j in zip(starts,starts[1:]):
        end=i+len(view[i:j].rstrip())
        yield i,end,s[i:end]

def make(path,name,math=(),limit=3000):
    raw=path.read_bytes()
    src=raw.decode()
    env=environment()
    entries=[]
    ctx=[]
    stack=[]
    for i,j,b in blocks(src):
        m=DECL.match(b)
        if m:
            ns='.'.join(x[0] for x in stack if x[0])
            entries.append((i,j,b,m[1],(ns+'.'+m[1]).strip('.'),ctx.copy()))
        if b.startswith(('namespace ','section','noncomputable section','public section','@[expose] public section')):
            stack.append((b.split()[1] if b.startswith('namespace ') else '',len(ctx)))
            ctx.append(b)
        elif b=='end' or b.startswith('end '):
            if stack:ctx=ctx[:stack.pop()[1]]
        elif CTX.match(b):ctx.append(b.split(':=',1)[0].rstrip())
    hits=[e for e in entries if name in e[3:5]]
    require(len(hits)==1,'ambiguous or unsupported declaration, inspect live')
    i,j,b,short,full,ctx=hits[0]
    hit=re.search(r':=\s*(?:by\b|(?=\S))',b)
    require(hit,'no editable body')
    def offset(x):return len(src[:x].encode())
    data=dict(path=str(path.resolve()),sha256=sha(raw),environment=env,decl=full,
              span=[offset(i),offset(j)],hole=[offset(i+hit.start()+2),offset(j)])
    required='\n'.join(dict.fromkeys(ctx+[b]))
    omitted=[]
    more=[]
    if len(required.encode())>min(limit,3000):
        data.update(mode='live',reason='required context exceeds conservative byte budget',source='',omissions=['required context'],tokens=0,required_bytes=len(required.encode()))
        return data
    for x,y,block,n,qual,_ in sorted(entries,key=lambda e:abs(e[0]-i)):
        if x<i and re.search(r'(?<!\w)'+re.escape(n)+r'(?!\w)',b):
            more.append((qual,block if re.search(r'\b(?:def|abbrev) ',block) else block.split(':=',1)[0].rstrip()))
    mathfiles={}
    for k,spec in enumerate(dict.fromkeys(math)):
        rel,decl=spec.split(':',1)
        p=(PIN/'.lake/packages/mathlib'/rel).resolve()
        require(p.is_relative_to(PIN/'.lake/packages/mathlib/Mathlib'),'outside Mathlib')
        ms=p.read_bytes()
        mathfiles[str(p)]=sha(ms)
        found=[v for _,_,v in blocks(ms.decode()) if (m:=DECL.match(v)) and m[1]==decl]
        if k>=5 or len(found)!=1 or decl.split('.')[-1] not in b:omitted.append(spec)
        else:more.append((spec,found[0].split(':=',1)[0].rstrip()))
    for label,sig in more:
        if sig in required:continue
        if len((required+'\n'+sig).encode())<=min(limit,3000):required+='\n'+sig
        else:omitted.append(label)
    data.update(mode='bounded',source=required,tokens=len(required.encode()),estimate='UTF-8 bytes, upper bound for byte BPE',mathfiles=mathfiles,omissions=omitted)
    return data

def apply(data,replacement):
    path=Path(data['path'])
    raw=path.read_bytes()
    require(path.resolve().is_relative_to(ROOT/'scratch'),'outside scratch')
    require(data['mode']=='bounded' and data['environment']==environment() and sha(raw)==data['sha256'],'stale packet')
    require(all(sha(Path(p).read_bytes())==h for p,h in data['mathfiles'].items()),'stale signatures')
    i,j=data['hole']
    require(make(path,data['decl'])['hole']==[i,j],'changed span')
    path.write_bytes(raw[:i]+replacement+raw[j:])

if __name__=='__main__':
    p=argparse.ArgumentParser()
    p.add_argument('file',type=Path)
    p.add_argument('decl')
    p.add_argument('--math',action='append',default=[])
    p.add_argument('--dispatch',type=Path)
    a=p.parse_args()
    d=make(a.file,a.decl,a.math)
    print(json.dumps({k:v for k,v in d.items() if k!='source'}),flush=True)
    if a.dispatch:
        require(a.dispatch.resolve().is_relative_to(ROOT/'scratch'),'outside scratch')
        with a.dispatch.open('x') as f:json.dump(d,f,ensure_ascii=False)
