#!/usr/bin/env python3
"""Diagnostic checks for arbitrary staged Formal Conjectures bundles. Accepts nothing since v0.4.1."""
from __future__ import annotations
import argparse, fcntl, hashlib, json, os, re, shlex, subprocess, sys, tempfile, time, shutil
from pathlib import Path
from contracts import ALLOWED_AXIOMS

ALLOW = ALLOWED_AXIOMS
FLAGS = ['-j1','-M8192','-DwarningAsError=true']
_blocked = ('sor'+'ry','sorryAx','ad'+'mit','ax'+'iom','native_'+'decide','ofReduce'+'Bool','ofReduce'+'Nat','bv_'+'decide','uns'+'afe','implemented_'+'by','ex'+'tern','run_'+'cmd','run_'+'tac','e'+'lab','mac'+'ro','initial'+'ize')
FORBIDDEN = re.compile(r'\b(?:' + '|'.join(map(re.escape, _blocked)) + r')\b|(?m:^\s*axioms\b)')
# Lean module names may contain guillemet-quoted identifiers such as
# `Arxiv.«2607.08366»`.  Keep the token intact and parse qualified names with
# the helpers below instead of splitting on the last dot blindly.
IMPORT = re.compile(r'^(?:public\s+)?import\s+([\w.«»]+)\s*$', re.M)
# The conjection binary refuses a grader.py or receipt_pack.py that lacks this name.
ACCEPTANCE_WITHDRAWN = ('acceptance withdrawn in v0.4.1: the checks finished, but grade no longer decides '
                        'whether a theorem is proved; use `lake comparator` (Lean v4.35.0 or later)')
ROOT = Path(__file__).resolve().parents[1]
# Compatibility names for adjacent tooling. Runtime grading always uses the
# explicit --fc-pin argument and derives revisions from that checkout.
PIN = Path(os.environ.get('CONJECTION_FC_PIN', '')).resolve() if os.environ.get('CONJECTION_FC_PIN') else Path('.')
TC = os.environ.get('CONJECTION_TOOLCHAIN', '')
FC = os.environ.get('CONJECTION_FC_REV', '')
ML = os.environ.get('CONJECTION_MATHLIB_REV', '')

def sha(b): return hashlib.sha256(b).hexdigest()
def fail(msg): raise ValueError(msg)
def req(c,msg):
    if not c: fail(msg)

def split_lean_name(name: str) -> list[str]:
    parts, buf, quoted = [], [], False
    for ch in name:
        if ch == '«': quoted = True
        elif ch == '»': quoted = False
        if ch == '.' and not quoted:
            parts.append(''.join(buf)); buf=[]
        else: buf.append(ch)
    if buf: parts.append(''.join(buf))
    return parts

def parent_name(name: str, count: int = 1) -> str:
    parts = split_lean_name(name)
    req(len(parts) > count, 'invalid qualified declaration '+name)
    return '.'.join(parts[:-count])

def lean_name_expr(name: str) -> str:
    expr = 'Name.anonymous'
    for part in split_lean_name(name):
        if part.startswith('«') and part.endswith('»'): part = part[1:-1]
        expr = f"Name.str ({expr}) {json.dumps(part, ensure_ascii=False)}"
    return expr

def anti_gaming_check(source: str, target: str, corpus_dir: Path | None, allow_trivial: bool):
    if allow_trivial:
        return
    if re.search(r"\b(?:Wave2Shift\w*|Shift\d+)\b", source) or re.search(r"\b(?:Wave2Shift\w*|Shift\d+)\b", target):
        fail("anti-gaming synthetic run namespace")
    # Reject one-line wrappers that merely restate a Mathlib theorem.
    body = re.search(r"(?ms)^\s*(?:theorem|lemma)\s+[^:]+:.*?:=\s*by\s+exact\s+([A-Za-z_][\w.]*)", source)
    if body and body.group(1).startswith(("Mathlib.", "Finset.", "Set.", "Nat.", "List.")):
        fail("anti-gaming trivial Mathlib alias wrapper")
    if corpus_dir and corpus_dir.is_dir():
        candidate = re.sub(r"(?:\b\d+\b|[A-Za-z_]*\d+[A-Za-z_]*)", "N", source)
        for prior in corpus_dir.rglob("*.lean"):
            try: old = prior.read_text()
            except OSError: continue
            if old == source: continue
            old_norm = re.sub(r"(?:\b\d+\b|[A-Za-z_]*\d+[A-Za-z_]*)", "N", old)
            if candidate == old_norm:
                fail("anti-gaming fixed-n singleton clone: " + str(prior))


def frozen_reference(source: str, target: str) -> str:
    """Turn an upstream theorem with a proof hole into a type-only gate."""
    name = split_lean_name(target)[-1]
    m = re.search(r"(?ms)^\s*(?:theorem|lemma)\s+" + re.escape(name) + r"\b(.*?)\s*:=\s*by\b", source)
    if not m:
        # Some bundles provide a complete Challenge.lean. Keep it intact.
        return source
    body = m.group(1)
    depth = 0; colon = -1
    for i, ch in enumerate(body):
        if ch in '([{': depth += 1
        elif ch in ')]}': depth = max(0, depth - 1)
        elif ch == ':' and depth == 0: colon = i
    req(colon >= 0, 'declaration has no result type')
    result = body[colon + 1:].strip()
    binder_text = body[:colon]
    binders = re.findall(r'(\([^()]*\)|\{[^{}]*\}|\[[^\[\]]*\])', binder_text)
    statement = result
    for binder in reversed(binders):
        inner = binder[1:-1].strip()
        quant = '∀ ' + inner + ', '
        if binder[0] == '{': quant = '∀ {' + inner + '}, '
        elif binder[0] == '[': quant = '∀ [' + inner + '], '
        statement = quant + statement
    prefix = source[:m.start()]
    # Keep imports and namespace declarations, while dropping unrelated declarations.
    prefix = re.sub(r"(?ms)(?:/\-.*?\-/|--.*?$)", "", prefix)
    return prefix + "\nset_option linter.unusedVariables false in\ntheorem gateReference : (" + statement + ") → True := fun _ => True.intro\n"

def main_grade(a, out, work):
    pin=a.fc_pin.resolve(); bundle=a.bundle_dir.resolve()
    req(pin.is_dir(),'missing fc-pin'); req(bundle.is_dir(),'missing bundle')
    target=a.target_decl
    meta={}
    if (bundle/'target.json').exists(): meta=json.loads((bundle/'target.json').read_text())
    target=target or meta.get('target'); req(target,'target declaration required')
    upstream=a.reference_file or meta.get('path')
    if a.reference_mode == 'upstream':
        req(upstream,'reference/upstream file required')
        up=Path(upstream); up = up if up.is_absolute() else pin/up
        req(up.is_file() and up.resolve().is_relative_to(pin),'reference outside fc-pin')
    inputs={}
    def read(p):
        p=Path(p); b=p.read_bytes(); inputs[str(p)]=sha(b); return b.decode()
    # Pin identity and dependency purity.
    fc_rev=subprocess.check_output(['git','-C',str(pin),'rev-parse','HEAD'],text=True).strip()
    req(not subprocess.check_output(['git','-C',str(pin),'status','--porcelain'],text=True).strip(),'dirty fc-pin')
    toolchain=read(pin/'lean-toolchain').strip()
    if a.expect_fc_rev: req(fc_rev==a.expect_fc_rev,'wrong fc-pin revision')
    if a.expect_toolchain: req(toolchain==a.expect_toolchain,'wrong toolchain')
    manifest=json.loads(read(pin/'lake-manifest.json'))
    paths=[str(work), str(pin)]
    for pkg in manifest.get('packages',[]):
        base=pin/'.lake/packages'/pkg['name']; req(base.is_dir(),'missing package '+pkg['name'])
        req(subprocess.check_output(['git','-C',str(base),'rev-parse','HEAD'],text=True).strip()==pkg['rev'],'dependency drift '+pkg['name'])
        req(not subprocess.check_output(['git','-C',str(base),'status','--porcelain','-uno'],text=True).strip(),'dirty dependency '+pkg['name'])
        paths.append(str(base/'.lake/build/lib/lean'))
    sol=read(bundle/'Solution.lean'); anti_gaming_check(sol, target, a.corpus_dir, a.allow_trivial); bad=FORBIDDEN.search(sol); req(not bad, 'forbidden token '+(bad.group(0).strip() if bad else ''))
    imports=IMPORT.findall(sol)
    req(len(imports)==len(re.findall(r'\bimport\b',sol)),'unsupported import syntax')
    if meta.get('imports'): req(imports==meta['imports'],'imports differ from target metadata')
    (work/'Solution.lean').write_text(sol)
    # Frozen statement is Challenge.lean when supplied by the staging format. Otherwise use upstream.
    if a.reference_mode == 'standalone':
        req((bundle/'Challenge.lean').is_file(), 'standalone reference requires Challenge.lean')
        refsrc=frozen_reference(read(bundle/'Challenge.lean'), target)
        reference_mode='standalone_challenge'
    else:
        if (bundle/'Challenge.lean').exists():
            # A bundle must never be able to replace the pinned upstream
            # reference in the default mode.
            receipt_warning='ignored bundle Challenge.lean in upstream mode'
        upstream_source=read(up)
        leaf=re.escape(split_lean_name(target)[-1])
        req(re.search(r'(?m)^\s*(?:theorem|lemma)\s+'+leaf+r'\b', upstream_source),
            'target declaration missing from fc-pin reference: '+target)
        refsrc=frozen_reference(upstream_source, target)
        reference_mode='upstream'
    # Freeze the upstream declaration while using the candidate's reviewed
    # import closure. Upstream files often import project-wide linter roots
    # that are irrelevant to the theorem and unavailable as compiled objects.
    refsrc = re.sub(r'(?m)^\s*(?:public\s+)?import\s+[\w.«»]+\s*\n', '', refsrc)
    refsrc = ''.join('import ' + mod + '\n' for mod in IMPORT.findall(sol)) + refsrc
    bad=FORBIDDEN.search(refsrc); req(not bad,'forbidden token in reference '+bad.group(0).strip() if bad else 'forbidden token in reference')
    (work/'Reference.lean').write_text(refsrc)
    # Materialize only the pinned FormalConjecturesForMathlib source imports
    # needed by the frozen statement or solution.  This avoids a full lake
    # build while keeping the isolated compiler hermetic.
    seen_modules=set()
    def materialize(mod):
        if mod in seen_modules or (mod == 'Mathlib' or mod.startswith(('Mathlib.', 'Batteries.', 'Std.'))):
            return
        seen_modules.add(mod)
        rel=Path(*split_lean_name(mod)).with_suffix('.lean')
        srcpath=pin/rel
        if not srcpath.is_file():
            # Package modules are supplied by LEAN_PATH.
            return
        req(srcpath.is_file(), 'missing pinned source '+mod)
        dest=work/rel
        dest.parent.mkdir(parents=True, exist_ok=True)
        text=read(srcpath)
        dest.write_text(text)
        for child in IMPORT.findall(text):
            materialize(child)
    for text in (sol, refsrc):
        for mod in IMPORT.findall(text):
            materialize(mod)
    (work/'lakefile.toml').write_text('name = "generic_gate"\n')
    tc=toolchain; sysroot=Path.home()/'.elan/toolchains'/tc.replace('/','--').replace(':','---')
    env=dict(os.environ,HOME=str(work),TMPDIR=str(work),PATH=str(sysroot/'bin')+':/usr/bin:/bin',LEAN_SYSROOT=str(sysroot),LEAN_PATH=':'.join(paths),LANG='C.UTF-8')
    receipt={'fc_pin':fc_rev,'toolchain':tc,'target':target,'inputs':inputs,'imports':imports,'commands':[],
             'reference_mode': 'standalone_challenge' if a.reference_mode == 'standalone' else 'upstream'}
    receipt['mathlib'] = next((x['rev'] for x in manifest.get('packages',[]) if x['name']=='mathlib'), None)
    receipt['materialized_modules'] = sorted(seen_modules)
    def run(*args):
        cmd=['/usr/bin/time','-f','%M','-o','rss','timeout','900','bwrap','--die-with-parent','--unshare-net','--ro-bind','/','/','--dev','/dev','--proc','/proc','--bind',str(work),str(work),'--chdir',str(work),'lake','env','lean',*FLAGS,*args]; t=time.monotonic()
        p=subprocess.run(cmd,cwd=work,env=env,capture_output=True)
        rss=int((work/'rss').read_text().strip().splitlines()[-1]) if (work/'rss').exists() else 0
        receipt['commands'].append({'argv':cmd,'exit':p.returncode,'wall_seconds':round(time.monotonic()-t,3),'peak_rss_kib':rss,'stdout_sha256':sha(p.stdout),'stderr_sha256':sha(p.stderr)})
        if p.returncode: fail('Lean failed: '+(p.stdout+p.stderr).decode(errors='replace')[-3000:])
        return p.stdout.decode()
    v=run('--version'); req(v.startswith('Lean (version 4.34.1'),'wrong Lean version '+v.strip()); receipt['lean_version']=v.strip()
    built_fc=set()
    def build_fc(mod):
        if mod in built_fc or (mod == 'Mathlib' or mod.startswith(('Mathlib.', 'Batteries.', 'Std.'))):
            return
        rel=Path(*split_lean_name(mod)).with_suffix('.lean')
        src=(work/rel)
        req(src.is_file(),'unmaterialized source '+mod)
        for child in IMPORT.findall(src.read_text()):
            build_fc(child)
        run('-o',str(src.with_suffix('.olean')),str(src))
        built_fc.add(mod)
    for mod in list(seen_modules):
        build_fc(mod)
    # Compile each file, serialized by caller's flock.
    run('-o','Reference.olean','Reference.lean'); run('-o','Solution.olean','Solution.lean')
    # Probe target pp.all, reference gateReference binding domain, axioms, and optional definition values.
    defs=meta.get('defs',[])
    def mkprobe(mod, decl, isref):
        gate_name=parent_name(target, 1)+'.gateReference'
        decl_expr=lean_name_expr(decl)
        q = f"""import {mod}
import Lean
open Lean Elab Command Meta
set_option pp.all true in
run_cmd do
  let .thmInfo info ← getConstInfo ({decl_expr}) | throwError "missing declaration"
  liftTermElabM do
"""
        if isref:
            q=q.replace('let .thmInfo info ← getConstInfo', 'let .thmInfo _info ← getConstInfo')
            gate_name=parent_name(target, 1)+'.gateReference'
            q += f'    let .thmInfo gate ← getConstInfo ({lean_name_expr(gate_name)}) | throwError \"missing gateReference\"\n    IO.FS.writeFile \"Reference.pp\" ((← ppExpr gate.type.bindingDomain!).pretty 100 ++ \"\\n\")\n'
        else:
            q += f'    IO.FS.writeFile "Solution.pp" ((← ppExpr info.type).pretty 100 ++ "\\n")\n'
        for i,d in enumerate(defs):
            q += f'    let .defnInfo di{i} ← getConstInfo ({lean_name_expr(d)}) | throwError "missing definition"\n    IO.FS.writeFile "Def{i}.txt" ((← ppExpr di{i}.type).pretty 100 ++ "\\n" ++ (← ppExpr di{i}.value).pretty 100)\n'
        q += f'#print axioms {decl}\n'
        if isref: q += f'#print axioms {parent_name(target, 1)}.gateReference\n'
        return q
    (work/'ProbeReference.lean').write_text(mkprobe('Reference',parent_name(target,1)+'.gateReference',True)); pout_ref=run('ProbeReference.lean')
    defs_ref={i:(work/f'Def{i}.txt').read_bytes() for i,_ in enumerate(defs)}
    (work/'ProbeSolution.lean').write_text(mkprobe('Solution',target,False)); pout_sol=run('ProbeSolution.lean')
    pout=pout_ref+'\n'+pout_sol
    rp=(work/'Reference.pp').read_bytes(); sp=(work/'Solution.pp').read_bytes(); req(rp==sp,'pp.all mismatch ref='+rp.decode(errors='replace')+' sol='+sp.decode(errors='replace'))
    receipt.update({'Reference_sha256':sha(rp),'Solution_sha256':sha(sp),'Reference_pp_all':rp.decode(),'Solution_pp_all':sp.decode()})
    for i,d in enumerate(defs):
        b=(work/f'Def{i}.txt').read_bytes(); receipt.setdefault('definition_hashes',{})[d]=sha(b)
        req(b == defs_ref[i], 'definition mismatch: '+d)
    # Parse target axiom line. Both target and gateReference should be allowlisted.
    lines=pout.splitlines(); ax={}
    for name in (target,):
        hit=next((x for x in lines if x.startswith("'"+name+"' ")),None)
        req(hit is not None,'missing axiom evidence '+name)
        m=re.search(r'\[([^]]*)\]',hit); vals=[] if not m else sorted(x.strip() for x in m.group(1).split(',') if x.strip())
        req(set(vals)<=ALLOW,'unexpected axioms '+str(vals)); ax[name]=vals
    receipt['axioms']=ax[target]; receipt['declaration_axioms']=ax
    receipt['inputs']=inputs
    req(all(sha(Path(p).read_bytes())==h for p,h in inputs.items()),'changed inputs')
    receipt['reference_mode']=reference_mode
    if a.reference_mode == 'standalone': receipt['reference_mode']='standalone_challenge'
    if 'receipt_warning' in locals(): receipt['warning']=receipt_warning
    return receipt

def cli():
    p=argparse.ArgumentParser(description='Diagnostic checks only. Since v0.4.1 every run reports FAIL and exits 1; use `lake comparator` to accept a proof.'); p.add_argument('--bundle-dir',required=True,type=Path); p.add_argument('--fc-pin',required=True,type=Path); p.add_argument('--target-decl',required=True); p.add_argument('--reference-file','--upstream-file',dest='reference_file'); p.add_argument('--reference-mode',choices=('upstream','standalone'),default='upstream'); p.add_argument('--expect-fc-rev'); p.add_argument('--expect-toolchain'); p.add_argument('--corpus-dir',type=Path); p.add_argument('--allow-trivial',action='store_true'); p.add_argument('--anti-gaming',action='store_true',default=True); p.add_argument('--out',required=True,type=Path)
    a=p.parse_args(); a.out.parent.mkdir(parents=True,exist_ok=True); r={'status':'FAIL','grader_sha256':sha(Path(__file__).read_bytes()),'started_utc':time.strftime('%FT%TZ',time.gmtime()),'replay':shlex.join(['python3','-B','grader.py',*sys.argv[1:]])}
    try:
        with tempfile.TemporaryDirectory(dir=ROOT) as td, open('/tmp/conjection-lean.lock','a') as lk:
            deadline=time.monotonic()+30
            while True:
                try: fcntl.flock(lk,fcntl.LOCK_EX|fcntl.LOCK_NB); break
                except BlockingIOError:
                    if time.monotonic() >= deadline: fail('lean lock busy: bounded timeout')
                    time.sleep(.05)
            r.update(main_grade(a,r,Path(td))); r['reason']=ACCEPTANCE_WITHDRAWN
    except Exception as e: r['reason']=str(e) or repr(e)
    a.out.write_text(json.dumps(r,indent=2,ensure_ascii=False)+'\n'); print(a.target_decl,r['status'],r['reason'],flush=True); return 1
if __name__=='__main__': sys.exit(cli())
