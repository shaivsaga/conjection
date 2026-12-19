"""Reversible diagnostic capture. Successful diagnostics never constitute a grade."""
import argparse
import fcntl
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import grader as _grader
ROOT = getattr(_grader, 'ROOT', Path(__file__).resolve().parents[1])
FLAGS = getattr(_grader, 'FLAGS', ['-j1','-M8192','-DwarningAsError=true'])
IMPORT = getattr(_grader, 'IMPORT', re.compile(r'^(?:public )?import ([\\w.«»]+)\\s*$', re.M))
sha = _grader.sha
require = getattr(_grader, 'require', lambda ok, reason: (_ for _ in ()).throw(ValueError(reason)) if not ok else None)
from packet import DECL, environment, resolve_config

BASE=Path(os.environ.get('CONJECTION_CHECK_ROOT', str(ROOT/'checks'))).resolve()

def cluster(raw,src):
    groups={}
    spans=[]
    errors=[]
    pos=0
    decls=[(src.count('\n',0,m.start())+1,m[1]) for m in DECL.finditer(src)]
    for line in raw.splitlines(True):
        begin=pos
        pos+=len(line)
        try:
            x=json.loads(line)
            if not isinstance(x,dict) or not isinstance(x.get('data'),str) or not x.get('severity'):raise ValueError()
            row=x.get('pos',{}).get('line',0)
            decl=next((n for start,n in reversed(decls) if start<=row),'<module>')
            msg=x['data']
            norm=re.sub(r'\?m\.\d+\b','?m.#',msg)
            goal=sha(msg.encode()) if '⊢' in msg or 'expected' in msg else None
            key=(decl,x['severity'],x.get('kind') or x.get('caption') or msg.splitlines()[0][:80],norm,goal)
            group=groups.setdefault(key,dict(id=len(groups),decl=decl,severity=x['severity'],kind=key[2],
                   goal_fingerprint=goal,example=msg,ranges=[],spans=[]))
            group['ranges'].append([begin,pos])
            group['spans'].append([x.get('pos'),x.get('endPos')])
        except (ValueError,TypeError,KeyError,IndexError,AttributeError):errors.append([begin,pos])
    return sorted(groups.values(),key=lambda g:g['severity']!='error'),errors

def expand(handle,stream='stdout',group=None,interval=None):
    require(re.fullmatch('run-[a-z0-9_]+',handle),'bad handle')
    root=BASE/handle
    meta=json.loads((root/'record.json').read_bytes())
    require(stream in meta['hashes'] and '/' not in stream,'bad stream')
    raw=(root/stream).read_bytes()
    require(sha(raw)==meta['hashes'][stream],'corrupt stream')
    if group is not None:
        require(stream=='stdout' and interval is None,'incompatible selection')
        selected=next(x for x in meta['groups'] if x['id']==group)
        return b''.join(raw[i:j] for i,j in selected['ranges'])
    if interval is None:return raw
    i,j=interval
    require(0<=i<=j<=len(raw),'invalid byte range')
    return raw[i:j]

def status(rc,out,err,errors):
    if rc==124:return 'timeout'
    if rc in (137,-9) or re.search(b'out of memory|memory limit|bad_alloc|excessive memory',out+err,re.I):return 'oom_or_kill' if rc in (137,-9) else 'oom'
    if errors:return 'parse_failure'
    if rc:return 'lean_error'
    return 'checked'

def check(path,timeout=300,fc_pin=None,allowed_root=None):
    os.umask(0o077)
    BASE.mkdir(parents=True,exist_ok=True)
    run=Path(tempfile.mkdtemp(dir=BASE,prefix='run-'))
    rec=dict(handle=run.name,commands=[],hashes={},inputs={},groups=[],parse_errors=[],status='setup_error')
    try:
        with open('/tmp/conjection-lean.lock','a') as lock,tempfile.TemporaryDirectory(dir=BASE) as tmp:
            fcntl.flock(lock,fcntl.LOCK_EX)
            pin, root, tc, _, _ = resolve_config(fc_pin, allowed_root)
            require(path.resolve().is_relative_to(root), 'file outside allowed root')
            rec['environment']=environment(pin)
            w=Path(tmp)
            sysroot=Path.home()/'.elan/toolchains'/tc.replace('/','--').replace(':','---')
            packages=json.loads((pin/'lake-manifest.json').read_text())['packages']
            paths=[w]+[pin/'.lake/packages'/x['name']/'.lake/build/lib/lean' for x in packages]
            env=dict(HOME=tmp,TMPDIR=tmp,PATH=str(sysroot/'bin')+':/usr/bin:/bin',LEAN_SYSROOT=str(sysroot),
                     LANG='C.UTF-8',LEAN_PATH=':'.join(map(str,paths)))
            (w/'lakefile.toml').write_text('name = "check"\n')
            (w/'lean-toolchain').write_text(tc+'\n')
            def invoke(prefix,args):
                argv=['timeout','-k','5',str(timeout),'bwrap','--die-with-parent','--unshare-net',
                      '--ro-bind','/','/','--dev','/dev','--proc','/proc','--bind',tmp,tmp,'--chdir',tmp,
                      'lake','env','lean',*FLAGS,*args]
                start=time.monotonic()
                files=[run/(prefix+x) for x in ['stdout','stderr']]
                with files[0].open('xb') as o,files[1].open('xb') as e:
                    rc=subprocess.run(argv,cwd=w,env=env,stdout=o,stderr=e).returncode
                rec['commands'].append(dict(argv=argv,exit=rc,seconds=time.monotonic()-start))
                for f in files:rec['hashes'][f.name]=sha(f.read_bytes())
                return rc,files[0].read_bytes(),files[1].read_bytes()
            for prefix,flag,match in [('version.','--version',b'Lean (version 4.34.1,'),('help.','--help',b'--json')]:
                rc,out,err=invoke(prefix,[flag])
                if rc:rec['status']=status(rc,out,err,[])
                require(rc==0 and match in out,'version/flag check failed')
            seen=set()
            pending=set()
            def build(file,rel,main=False):
                require(file.resolve().is_relative_to(path.parent.resolve()) or file.resolve().is_relative_to(pin),'bad dependency')
                if rel in seen:return
                require(rel not in pending,'cyclic dependency')
                pending.add(rel)
                raw=file.read_bytes()
                rec['inputs'][str(file.resolve())]=sha(raw)
                (w/rel).parent.mkdir(parents=True,exist_ok=True)
                (w/rel).write_bytes(raw)
                for dep in IMPORT.findall(raw.decode()):
                    if _grader.split_lean_name(dep)[0] in ('Mathlib','Lean','Init','Std','Batteries'):continue
                    f=Path(*_grader.split_lean_name(dep)).with_suffix('.lean')
                    base=pin if dep.startswith('FormalConjecturesForMathlib.') else path.parent
                    build(base/f,f)
                args=['--json']+([] if main else ['-o',str(rel.with_suffix('.olean'))])+[str(rel)]
                prefix='' if main else f'dep{len(seen)}.'
                rc,out,err=invoke(prefix,args)
                if main or rc:
                    if not main:
                        for x in ('stdout','stderr'):
                            (run/x).write_bytes((run/(prefix+x)).read_bytes())
                            rec['hashes'][x]=rec['hashes'][prefix+x]
                    rec['module']=str(rel)
                    rec['groups'],rec['parse_errors']=cluster(out,raw.decode())
                    rec['status']=status(rc,out,err,rec['parse_errors'])
                    if rc:raise ValueError('elaboration failed')
                seen.add(rel)
            build(path,Path(path.name),True)
    except Exception as exc:
        rec['detail']=str(exc)
    (run/'record.json').write_text(json.dumps(rec,ensure_ascii=False,indent=2))
    groups=rec['groups']
    summary={k:rec[k] for k in ('handle','status','hashes','module','detail') if k in rec}
    summary.update(groups=[dict(id=g['id'],declaration=g['decl'],severity=g['severity'],kind=g['kind'],
                    count=len(g['ranges']),span=g['spans'][0],example=g['example'][:1200],
                    truncated=len(g['example'])>1200) for g in groups[:5]],omitted=max(0,len(groups)-5),
                    malformed=len(rec['parse_errors']))
    return summary

if __name__=='__main__':
    p=argparse.ArgumentParser()
    p.add_argument('file',nargs='?',type=Path)
    p.add_argument('--timeout',type=int,default=300)
    p.add_argument('--fc-pin',type=Path)
    p.add_argument('--allowed-root',type=Path)
    p.add_argument('--expand')
    p.add_argument('--stream',default='stdout')
    p.add_argument('--group',type=int)
    p.add_argument('--range',type=int,nargs=2)
    a=p.parse_args()
    if a.expand:sys.stdout.buffer.write(expand(a.expand,a.stream,a.group,a.range))
    else:
        result=check(a.file,a.timeout,a.fc_pin,a.allowed_root)
        print(json.dumps(result,ensure_ascii=False))
        sys.exit(int(result['status']!='checked'))
