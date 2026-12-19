"""Targeted Lean verifier. Trust pinned package caches and the local Lean installation."""
import argparse
import fcntl
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import tempfile
import time

ROOT = Path(os.environ.get('ACI_WORKSPACE', '.')).resolve()
PIN = Path(os.environ.get('FC_ROOT', '.')).resolve()
FC = os.environ.get('FC_REV')
ML = os.environ.get('MATHLIB_REV')
TC = 'leanprover/lean4:v4.34.1'
ALLOW = {'propext', 'Classical.choice', 'Quot.sound'}
FLAGS = ['-j1', '-M8192', '-DwarningAsError=true']
BLOCK = re.compile(r'\b(?:sorry|sorryAx|admit|axiom|native_decide|ofReduceBool|ofReduceNat|unsafe|implemented_by|extern|run_cmd|run_tac|elab|macro|initialize|syntax|notation3)\b' + r'|(?m:^\s*axioms\b)')
IMPORT = re.compile(r'^(?:public )?import ([\w.]+)\s*$', re.M)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def reference(rel, src, target, imports, read):
    # Extract the pinned header only. No proof hole or candidate body enters this module.
    if rel == 'FormalConjectures/ErdosProblems/256.lean':
        ns, name = 'Erdos256', 'erdos_256.variants.bourgain_chang'
        ctx = 'open Polynomial Metric Filter Real\nopen scoped Asymptotics\n'
        notation = read(PIN/'FormalConjecturesForMathlib/Analysis/Asymptotics/Basic.lean')
        ctx += 'local ' + next(s for s in notation.splitlines() if s.startswith('notation g " ≪ "')) + '\n'
        defs = ['supNorm', 'fStar']
    else:
        n = re.fullmatch(r'FormalConjectures/WrittenOnTheWallII/GraphConjecture(181|422a|58|327|103)\.lean', rel)[1]
        ns, name = 'WrittenOnTheWallII.GraphConjecture' + n, 'conjecture' + n
        ctx = re.search(r'^open SimpleGraph.*$', src, re.M)[0] + '\n'
        defs = ['squarePeripheryAverage'] if n == '181' else []
    require(target == ns + '.' + name, 'wrong target')
    ctx += 'namespace ' + ns + '\n'
    for d in defs:
        ctx += src[src.index('noncomputable def ' + d):].split('\n\n')[0] + '\n'
    header = src.split('\ntheorem ' + name + ' ', 1)[1].split(' := by\n', 1)[0]
    require(header.startswith(': ' ) or header.startswith(':\n'), 'unsupported header')
    code = ''.join('import ' + i + '\n' for i in imports)
    code += ctx + 'theorem gateReference : (' + header[1:] + ') → True := fun _ => True.intro\nend ' + ns + '\n'
    return code, ns + '.gateReference', [ns + '.' + d for d in defs]


TRUSTED_IMPORTS = {
    'bourgain_chang': [
        'Mathlib',
    ],
    'conjecture181': [
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.Eccentricity',
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.Induced',
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.SpanningTree',
        'Mathlib.Combinatorics.SimpleGraph.Clique',
        'Mathlib.Data.Finset.Sum',
        'Mathlib.Tactic.Linarith',
        'Mathlib.Tactic.NormNum',
    ],
    'conjecture422a': [
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.Domination',
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.Independence',
        'Mathlib.Data.Fintype.Pi',
        'Mathlib.Data.Fintype.Sum',
    ],
    'conjecture58': [
        'Mathlib',
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.Induced',
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.Independence',
    ],
    'conjecture327': [
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.Domination',
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.WellTotallyDominated',
        'Mathlib.Algebra.Order.BigOperators.Group.Finset',
        'Mathlib.Order.Preorder.Finite',
    ],
    'conjecture103': [
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.Eccentricity',
        'FormalConjecturesForMathlib.Combinatorics.SimpleGraph.Induced',
        'Mathlib.Combinatorics.SimpleGraph.Clique',
        'Mathlib.Analysis.Complex.ExponentialBounds',
        'Mathlib.Analysis.SpecialFunctions.Log.Basic',
        'Mathlib.Tactic.Linarith',
        'Mathlib.Tactic.NormNum',
        'Mathlib.Tactic.Positivity',
    ],
}

EXTRA = {
    'bourgain_chang': ['exists_strict_exponents','log_fStar_isBigO_sqrt'],
    'conjecture181': ['conjecture181_order12','Twelve.exact_values'],
    'conjecture422a': ['conjecture422a_order31','conjecture422a_order32'],
    'conjecture58': ['exists_counterexample_order_N','exists_counterexample_order_26'],
    'conjecture327': ['least_counterexample_order'],
    'conjecture103': ['least_counterexample_order','inequality_of_small_order_or_large_gap'],
}


def extras(name):
    ns = name.split('.erdos_256.')[0] if name.startswith('Erdos256.') else name.rsplit('.',1)[0]
    return [ns+'.'+d for d in EXTRA[name.split('.')[-1]]]


def probe(module, name, defs, actual):
    field = 'type' if actual else 'type.bindingDomain!'
    code = f"""import {module}
import Lean
open Lean Elab Command Meta
set_option pp.all true in
run_cmd do
  let .thmInfo info ← getConstInfo ``{name} | throwError "wrong declaration kind"
  let env ← getEnv
  unless env.getModuleIdxFor? info.name == env.getModuleIdx? `{module} do
    throwError "wrong defining module"
  liftTermElabM do
    IO.FS.writeFile "{module}.pp" ((← ppExpr info.{field}).pretty 100 ++ "\\n")
"""
    for d in defs:
        code += f'''    let .defnInfo di ← getConstInfo ``{d} | throwError "missing definition"
    IO.FS.writeFile "{module}.{d}" ((← ppExpr di.type).pretty 100 ++ "\\n" ++ (← ppExpr di.value).pretty 100)
'''
    if actual:
        if name.endswith('.conjecture181'):
            code = 'import Exact\n' + code
        for decl in [name, *extras(name)]:
            code += f'#print axioms {decl}\n'
    return code


def grade(a, r, work):
    require(FC and ML and os.environ.get('FC_ROOT') and a.fc_pin.resolve() == PIN, 'wrong pin')
    inputs = r['inputs'] = {}
    def read(path):
        data = path.read_bytes()
        inputs[str(path)] = sha(data)
        return data.decode()
    def git(path, *args):
        return subprocess.check_output(['git', '--no-optional-locks', '-C', path, *args], text=True).strip()
    require(git(PIN, 'rev-parse', 'HEAD') == FC and not git(PIN, 'status', '--porcelain'), 'dirty or wrong FC')
    require(read(PIN/'lean-toolchain').strip() == TC, 'wrong toolchain')
    packages = json.loads(read(PIN/'lake-manifest.json'))['packages']
    require(any(p['name'] == 'mathlib' for p in packages), 'missing mathlib')
    paths = [str(work)]
    for pkg in packages:
        base = PIN/'.lake/packages'/pkg['name']
        require(git(base, 'rev-parse', 'HEAD') == pkg['rev'] and not git(base,'status','--porcelain','-uno'), 'dependency drift ' + pkg['name'])
        if pkg['name'] == 'mathlib':
            require(pkg['rev'] == ML, 'wrong mathlib')
        paths.append(str(base/'.lake/build/lib/lean'))
    r.update(fc_pin=FC, mathlib=ML, toolchain=TC, target=a.target_decl)
    bundle = a.bundle_dir.resolve()
    sources = ['Solution.lean']
    if a.target_decl.endswith('.conjecture181') or (bundle/'Exact.lean').exists():
        sources.append('Exact.lean')
    for file in sources:
        src = read(bundle/file)
        bad = BLOCK.search(src)
        if bad:
            raise ValueError('forbidden token ' + bad[0].strip())
        (work/file).write_text(src)
    solution = (work/'Solution.lean').read_text()
    imports = IMPORT.findall(solution)
    require(len(imports) == len(re.findall(r'\bimport\b',solution)), 'unsupported imports')
    if len(sources)>1:
        exact = (work/'Exact.lean').read_text()
        require(IMPORT.findall(exact)==['Solution'] and exact.count('import')==1, 'unapproved Exact imports')
    require(imports == TRUSTED_IMPORTS[a.target_decl.split('.')[-1]], 'unapproved imports')
    upstream = (PIN/a.upstream_file).resolve()
    require(upstream.is_relative_to(PIN), 'outside pin')
    ref, refname, defs = reference(a.upstream_file, read(upstream), a.target_decl, imports, read)
    (work/'Reference.lean').write_text(ref)
    (work/'lakefile.toml').write_text('name = "gate"\n')
    (work/'lean-toolchain').write_text(TC+'\n')
    sysroot = Path.home()/'.elan/toolchains'/TC.replace('/', '--').replace(':','---')
    env = dict(HOME=str(work), TMPDIR=str(work), PATH=str(sysroot/'bin')+':/usr/bin:/bin',
               LEAN_SYSROOT=str(sysroot), LEAN_PATH=':'.join(paths), LANG='C.UTF-8')
    r.update(environment=env, commands=[], generated={}, imports=imports)
    r['reference_source'] = ref
    r['probe_sources'] = {}
    for binary in ['lean','lake']:
        path = sysroot/'bin'/binary
        inputs[str(path)] = sha(path.read_bytes())

    def run(*args):
        cmd = ['/usr/bin/time','-o','rss','-f','%M','timeout','900','bwrap','--die-with-parent',
               '--unshare-net','--ro-bind','/','/','--dev','/dev','--proc','/proc',
               '--bind',str(work),str(work),'--chdir',str(work),'lake','env','lean',*FLAGS,*args]
        start = time.monotonic()
        proc = subprocess.run(cmd, cwd=work, env=env, capture_output=True)
        log = dict(argv=cmd, exit=proc.returncode, wall_seconds=round(time.monotonic()-start,3),
                   peak_rss_kib=int((work/'rss').read_text().splitlines()[-1]),
                   stdout_sha256=sha(proc.stdout), stderr_sha256=sha(proc.stderr))
        r['commands'].append(log)
        if proc.returncode:
            raise ValueError(f'{args[-1]} exit {proc.returncode}: '+(proc.stdout+proc.stderr).decode(errors='replace')[-2000:])
        return proc.stdout.decode()

    version = run('--version').strip()
    require(re.match(r'^Lean \(version 4\.34\.1,', version), 'wrong version '+version)
    r['lean_version'] = version
    built = set()
    def build(mod):
        if mod in built:
            return
        file = Path(mod.replace('.','/')).with_suffix('.lean')
        if mod.startswith('FormalConjecturesForMathlib.'):
            (work/file).parent.mkdir(parents=True, exist_ok=True)
            (work/file).write_text(read(PIN/file))
        for dep in IMPORT.findall((work/file).read_text()):
            if dep.startswith('FormalConjecturesForMathlib.'):
                build(dep)
        r['generated'][str(file)] = sha((work/file).read_bytes())
        run('-o', str(file.with_suffix('.olean')), str(file))
        built.add(mod)

    for mod, name in [('Reference',refname), ('Solution',a.target_decl)]:
        build(mod)
        if mod == 'Solution' and len(sources)>1:
            build('Exact')
        check = 'Probe'+mod+'.lean'
        (work/check).write_text(probe(mod, name, defs, mod=='Solution'))
        r['probe_sources'][check] = (work/check).read_text()
        output = run(check)
        dump = (work/(mod+'.pp')).read_bytes()
        require(dump.strip(), 'empty dump')
        r[mod+'_pp_all'] = dump.decode()
        r[mod+'_sha256'] = sha(dump)
    for file in work.rglob('*.lean'):
        r['generated'][str(file.relative_to(work))] = sha(file.read_bytes())
    r['declaration_axioms'] = {}
    for decl in [a.target_decl, *extras(a.target_decl)]:
        reports = re.findall(r"^'"+re.escape(decl)+r"' (?:depends on axioms: \[([^\]]*)\]|does not depend on any axioms)$", output, re.M)
        require(len(reports)==1, 'missing axiom evidence '+decl+' '+output[-700:])
        axioms = sorted(x.strip() for x in reports[0].split(',') if x.strip())
        require(set(axioms) <= ALLOW, 'unexpected axioms '+decl)
        r['declaration_axioms'][decl] = axioms
    r['axioms'] = r['declaration_axioms'][a.target_decl]
    for d in defs:
        left, right = [(work/(mod+'.'+d)).read_bytes() for mod in ('Reference','Solution')]
        require(left == right, 'definition mismatch '+d)
        r.setdefault('definition_hashes',{})[d] = sha(left)
    require(r['Reference_pp_all']==r['Solution_pp_all'], 'pp.all mismatch')
    require(all(sha(Path(p).read_bytes())==h for p,h in inputs.items()), 'changed inputs')


def main():
    p = argparse.ArgumentParser()
    for key in ('bundle-dir','fc-pin','target-decl','upstream-file','out'):
        p.add_argument('--'+key, required=True, type=Path if key in ('bundle-dir','fc-pin','out') else str)
    a = p.parse_args()
    os.umask(0o077)
    require(a.out.resolve().is_relative_to(ROOT), 'receipt outside workspace')
    replay = ['python3', str(Path(__file__).resolve()), '--bundle-dir', str(a.bundle_dir.resolve()),
              '--fc-pin', str(PIN), '--target-decl', a.target_decl,
              '--upstream-file', a.upstream_file, '--out', str(a.out.resolve())+'.replay']
    r = dict(status='FAIL', replay=shlex.join(replay),
             grader_sha256=sha(Path(__file__).read_bytes()), started_utc=time.strftime('%FT%TZ',time.gmtime()))
    try:
        with open('/tmp/conjection-lean.lock','a') as lock, tempfile.TemporaryDirectory(dir=ROOT) as tmp:
            fcntl.flock(lock,fcntl.LOCK_EX)
            grade(a,r,Path(tmp))
        r['status']='PASS'
    except Exception as exc:
        r['reason']=str(exc) or repr(exc)
    a.out.write_text(json.dumps(r,indent=2,ensure_ascii=False)+'\n')
    print(a.target_decl,r['status'],r.get('reason',''),flush=True)
    return int(r['status']!='PASS')


if __name__=='__main__':
    sys.exit(main())
