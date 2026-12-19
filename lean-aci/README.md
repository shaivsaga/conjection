# Lean agent–computer interface

Run from this directory with Python 3.10+ on Linux. Start offline.

```sh
python3 -B -m unittest -v
example="$(mktemp)"
printf '%s\n' '{"delta_id":"a","mode":"bounded","arm":"raw","task":"t","attempt":1,"I":9,"C":3,"O":1}' > "$example"
python3 -B token_eval.py "$example"
rm "$example"
```

Expect a cost of 7 and both arms disabled because no verified pair exists.

## Configure a trusted workspace

For real checks, use an isolated host with Git, GNU time and timeout,
Bubblewrap, an elan installation of Lean v4.34.1, and a clean Formal
Conjectures checkout with matching prebuilt package caches. Supply
independently reviewed full Git revisions. Use the same variables on replay.

```sh
export ACI_WORKSPACE="$(mktemp -d)"
mkdir "$ACI_WORKSPACE/scratch"
export FC_ROOT=/path/to/checkout
export FC_REV="${REVIEWED_FC_REV:?}"
export MATHLIB_REV="${REVIEWED_MATHLIB_REV:?}"
```

Keep inputs trusted and paths absolute. See [security](../SECURITY.md).
The unified gate accepts arbitrary upstream reference files and import graphs. It
materializes transitive local project imports and applies the same Bubblewrap
parity checks on every invocation. Anti-gaming checks are enabled by default.
Use `--allow-trivial` only for isolated unit tests.
For example, supply Solution.lean with the target and required auxiliary
declarations in the following invocation.

```sh
python3 -B grader.py --bundle-dir "$ACI_WORKSPACE/scratch" --fc-pin "$FC_ROOT" \
  --target-decl WrittenOnTheWallII.GraphConjecture327.conjecture327 \
  --upstream-file FormalConjectures/WrittenOnTheWallII/GraphConjecture327.lean \
  --out "$ACI_WORKSPACE/grade.json"
```

## CLI and JSON reference

* `grader.py` takes the five required arguments above. Exit 0 requires
  PASS. A FAIL receipt carries a reason. Success includes target, fc_pin,
  mathlib, lean_version, inputs (path to SHA-256), commands (argv, exit,
  timing and RSS), Reference_pp_all and Solution_pp_all with matching
  hashes, declaration_axioms and replay. The checker uses one thread
  and an 8192 MiB Lean allocation limit.
* `packet.py FILE DECL [--math Mathlib/Path.lean:Name] [--dispatch PATH]`
  prints JSON metadata. A new dispatch file under scratch also holds
  source. Inspect mode, omissions, sha256, environment, span and hole
  (half-open UTF-8 byte ranges). Bounded packets cap source at 3000 bytes.
  Live mode signals that required context exceeded budget. The parser
  assumes simple line-oriented declarations. Review the span before
  calling `packet.apply(data, replacement_bytes)` on a scratch copy.
* `lean_check.py FILE [--timeout SECONDS]` returns status, handle, hashes
  and grouped diagnostics. Recover original bytes with
  `lean_check.py --expand HANDLE [--stream stdout] [--group ID | --range I J]`.
  A checked status is diagnostic only.
* `receipt_pack.py --grader-receipt FILE --prior-art FILE --claim-scope SCOPE --out-dir DIR`
  writes RECEIPT.md, lean-credit.md and unsigned attestation.json.
  Prior-art JSON requires target, claim_scope, receipt_sha256, credit,
  challenge_declarations (array of checked auxiliary names),
  challenge_lean_note (exact headers separated by blank lines) and
  prior_art_ledger (nonempty text for each key in FIELDS). See
  `--help` for scopes. Review all paths and evidence before sharing.
* `token_eval.py JSONL` reads unique delta_id strings, mode (bounded or
  live), arm (raw or v1b), task, attempt and nonnegative integer I, C, O.
  Verified rows add verified=true, receipt path and target. Output maps
  arms to totals and per_verified values, and decision to each mode's
  result. Identical repeats count once. See [measurements](BENCHMARKS.md).
