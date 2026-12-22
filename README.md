# Conjection

**v0.3.0 · active 0.x development** · Linux · Lean 4 · MIT OR Apache-2.0

Conjection is a lab toolkit for checking proposed Lean proofs. It separates
three questions. Did the process finish within budget? Did it prove the
requested statement? Can a reviewer reconstruct the check?

```text
Untrusted synthesis
        |
        v
Sandboxed verifier  ----->  process outcome
        |
        v  independent replay of source
Cold Lean kernel (TCB) + statement and axiom checks
        |
        v
Provenance receipts  ---->  human review
```

This is the intended trust model. The [Rust supervisor](verifier/README.md)
and [Python gate](lean-aci/README.md) are separate entry points. The
Python gate launches its own Bubblewrap process and requires a trusted
workspace. There is no automatic handoff between them.

## First check

From a clean checkout on Linux with Rust 1.82+ and Python 3.10+ run

```sh
python3 -B lean-aci/audit_tree.py
(cd verifier && CARGO_BUILD_JOBS=2 cargo test --offline --locked)
(cd lean-aci && python3 -B -m unittest -v)
(cd dashboard && python3 -B -m unittest -v)
```

These tests run without Lean. Next, [check a module](verifier/README.md)
or [inspect a repair packet](lean-aci/README.md). Read the
[architecture](docs/architecture.md) for trust assumptions and
[smoke measurements](lean-aci/BENCHMARKS.md) for token accounting.

## Cockpit

The [dashboard](dashboard/index.html) shows bounds, compute, release channels,
ship checks and a round ledger. It needs Python 3.10+ and works offline.

```sh
python3 -B dashboard/serve_readonly.py --demo
python3 -B dashboard/serve_readonly.py --snapshot path/to/snapshot.json
```

Open the printed address. The server listens on loopback, answers only GET
and HEAD and runs no commands. Your own tool writes the snapshot file in the
[documented shape](dashboard/schema/cockpit_snapshot.v1.schema.json).
A missing or invalid file shows an error code instead of example values.

## Public receipts

These records document mathematical work and upstream links. They do
not certify this software release or establish priority.

| Subject | Google DeepMind Formal Conjectures | Palomar |
| --- | --- | --- |
| Erdős 886, Rosenfeld variants | [#9930](https://github.com/google-deepmind/formal-conjectures/pull/9930) merged | [PALOMAR-2026-12-09-000029](https://palomar-registry.org/entry.html?id=PALOMAR-2026-12-09-000029&version=1) |
| OEIS A363102 | [#10111](https://github.com/google-deepmind/formal-conjectures/pull/10111) merged | [PALOMAR-2026-12-09-000050](https://palomar-registry.org/entry.html?id=PALOMAR-2026-12-09-000050&version=1) |
| Finiteness results | — | [PALOMAR-2026-12-16-000019](https://palomar-registry.org/entry.html?id=PALOMAR-2026-12-16-000019) |
| Proof index | [shaivsaga/formal-conjectures-proofs](https://github.com/shaivsaga/formal-conjectures-proofs) | — |
| formal-math-shelf | Link pending release | — |

## Limits and roadmap

The grader accepts arbitrary bundle paths, target declarations and pinned
reference files. Textual checks can miss elaboration behavior. Receipts are unsigned and may include
local paths. Review [security assumptions](SECURITY.md) before use.

See live work in [formal-conjectures PR #10816](https://github.com/google-deepmind/formal-conjectures/pull/10816) and the [formal-math-shelf](https://github.com/shaivsaga/formal-math-shelf) project.

In January 2027 we plan monthly 0.x reviews of replay fixtures, sandbox
portability and repair costs. Interfaces may change between minor releases.
See the [changelog](CHANGELOG.md) and [contribution guide](CONTRIBUTING.md).
