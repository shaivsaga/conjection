"""Conservative, single-dispatch Lean source packets for ordinary line-oriented declarations."""
import argparse
import json
import os
import re
import subprocess
from pathlib import Path
import grader as _grader
DEFAULT_PIN = getattr(_grader, 'PIN', Path('.'))
DEFAULT_TC = getattr(_grader, 'TC', '') or 'leanprover/lean4:v4.34.1'
DEFAULT_FC = getattr(_grader, 'FC', '')
DEFAULT_ML = getattr(_grader, 'ML', '')
ROOT = getattr(_grader, 'ROOT', Path(__file__).resolve().parents[1])
sha = _grader.sha
require = getattr(_grader, 'require', lambda ok, reason: (_ for _ in ()).throw(ValueError(reason)) if not ok else None)

def resolve_config(fc_pin=None, allowed_root=None):
    """Resolve runtime paths from CLI or environment, retaining safe local defaults."""
    pin = Path(fc_pin or os.environ.get('CONJECTION_FC_PIN', DEFAULT_PIN)).resolve()
    root = Path(allowed_root or os.environ.get('CONJECTION_ALLOWED_ROOT', ROOT)).resolve()
    tc = os.environ.get('CONJECTION_TOOLCHAIN', DEFAULT_TC)
    fc = os.environ.get('CONJECTION_FC_REV')
    ml = os.environ.get('CONJECTION_MATHLIB_REV')
    manifest = pin / 'lake-manifest.json'
    if manifest.exists():
        try:
            data = json.loads(manifest.read_text())
            ml = ml or next((x.get('rev') for x in data.get('packages', []) if x.get('name') == 'mathlib'), None)
        except (OSError, ValueError, TypeError):
            pass
    fc = fc or subprocess.check_output(['git','--no-optional-locks','-C',str(pin),'rev-parse','HEAD'], text=True).strip()
    return pin, root, tc, fc, ml

DECL = re.compile(r'^(?:@\[.*?\] )?(?:(?:private|protected|noncomputable|public) )*(?:theorem|lemma|def|abbrev|instance|structure|class)\s+([\w.«»\'₀-₉]+)',re.M)
COMMAND = re.compile(r'^(?:\S)',re.M)
CTX = re.compile(r'^(?:namespace|section|noncomputable section|end|variable[s]?|open|(?:local |scoped )?(?:notation|infix\w*|instance)|(?:public )?import)\b')
def environment(fc_pin=None):
    pin, _, tc, fc, ml = resolve_config(fc_pin)
    paths=[pin,pin/'.lake/packages/mathlib']
    for p,commit in zip(paths,[fc,ml]):
        if not commit: continue
        require(subprocess.check_output(['git','--no-optional-locks','-C',p,'rev-parse','HEAD'],text=True).strip()==commit,'pin drift')
        require(not subprocess.check_output(['git','--no-optional-locks','-C',p,'status','--porcelain','-uno']),'dirty pin')
    require((pin/'lean-toolchain').read_text().strip()==tc,'toolchain drift')
    return dict(fc=fc,mathlib=ml,toolchain=tc,manifest=sha((pin/'lake-manifest.json').read_bytes()))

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

def make(path,name,math=(),limit=3000,fc_pin=None,allowed_root=None):
    raw=path.read_bytes()
    src=raw.decode()
    pin, root, tc, fc, ml = resolve_config(fc_pin, allowed_root)
    env=environment(pin)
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
        p=(pin/'.lake/packages/mathlib'/rel).resolve()
        require(p.is_relative_to(pin/'.lake/packages/mathlib/Mathlib'),'outside Mathlib')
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
    allowed = Path(os.environ.get('CONJECTION_ALLOWED_ROOT', ROOT)).resolve()
    require(path.resolve().is_relative_to(allowed),'outside allowed root')
    require(data['mode']=='bounded' and data['environment']==environment(os.environ.get('CONJECTION_FC_PIN')) and sha(raw)==data['sha256'],'stale packet')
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
    p.add_argument('--fc-pin',type=Path,default=None)
    p.add_argument('--allowed-root',type=Path,default=None)
    a=p.parse_args()
    d=make(a.file,a.decl,a.math,fc_pin=a.fc_pin,allowed_root=a.allowed_root)
    print(json.dumps({k:v for k,v in d.items() if k!='source'}),flush=True)
    if a.dispatch:
        allowed = (a.allowed_root or Path(os.environ.get('CONJECTION_ALLOWED_ROOT', ROOT))).resolve()
        require(a.dispatch.resolve().is_relative_to(allowed),'outside allowed root')
        with a.dispatch.open('x') as f:json.dump(d,f,ensure_ascii=False)
