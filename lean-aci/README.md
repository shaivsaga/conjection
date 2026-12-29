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

From a checkout, `conjection grade`, `conjection receipt` and `conjection packet`
run `grader.py`, `receipt_pack.py` and `packet.py` with the same arguments. See
the [CLI reference](../docs/cli-reference.md#grade-receipt-packet).

## Configure a trusted workspace

`grader.py` no longer accepts proofs: every run reports FAIL and exits 1. Its
checks are diagnostic. Use `lake comparator` for a verdict.

For these checks, use an isolated host with Git, GNU time and timeout,
Bubblewrap, an elan installation of Lean v4.34.1, and a clean Formal
Conjectures checkout with matching prebuilt package caches. Supply
independently reviewed full Git revisions. Use the same variables on replay.

```sh
export CONJECTION_ALLOWED_ROOT="$(mktemp -d)"
export CONJECTION_FC_PIN=/path/to/checkout
export CONJECTION_FC_REV="${REVIEWED_FC_REV:?}"
export CONJECTION_MATHLIB_REV="${REVIEWED_MATHLIB_REV:?}"
export CONJECTION_TOOLCHAIN=leanprover/lean4:v4.34.1
```

Keep inputs trusted and paths absolute. See [security](../SECURITY.md).
Put Solution.lean, with the target and any auxiliary declarations, in a
bundle directory. The grader takes its pins from flags.

```sh
python3 -B grader.py --bundle-dir "$CONJECTION_ALLOWED_ROOT/bundle" --fc-pin "$CONJECTION_FC_PIN" \
  --expect-fc-rev "$CONJECTION_FC_REV" --expect-toolchain "$CONJECTION_TOOLCHAIN" \
  --target-decl WrittenOnTheWallII.GraphConjecture327.conjecture327 \
  --upstream-file FormalConjectures/WrittenOnTheWallII/GraphConjecture327.lean \
  --out "$CONJECTION_ALLOWED_ROOT/grade.json"
```

## Reference

Each tool lists its flags under `--help`. [contracts.py](contracts.py) defines
the receipt, prior-art and token-row fields and rejects anything else.

* No tool here accepts a proof. `grader.py` reports what it found in `reason`.
  Use `--allow-trivial` only for isolated unit tests.
* `packet.py` assumes simple line-oriented declarations. Review the span
  before calling `packet.apply(data, replacement_bytes)` on a scratch copy.
  Live mode signals that required context exceeded the byte budget.
* `lean_check.py` returns grouped diagnostics. A checked status is diagnostic only.
  Recover original bytes with `--expand HANDLE`.
* `receipt_pack.py` is withdrawn and always fails.
* `token_eval.py` compares arms. It refuses rows marked `verified`. See [measurements](BENCHMARKS.md).
