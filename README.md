<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/wordmark-dark.svg">
    <img alt="conjection" src="assets/brand/wordmark-light.svg" height="72">
  </picture>
</h1>

<div align="center">

**Check Lean 4 proofs from agents you do not trust.**

One local binary. A clean exit is never mistaken for a proof.

[Quickstart](#quickstart) · [Agents](#point-any-agent-at-it-zero-mcp) · [CLI](docs/cli-reference.md) · [Architecture](docs/architecture.md) · [Security](SECURITY.md)

| 0.7 ms | 0.77 MiB | 0 | 0 |
| :---: | :---: | :---: | :---: |
| warm start | binary | external crates | lines of `unsafe` |

<sub>**v0.4.1 · active 0.x development** · Linux · MIT OR Apache-2.0 · receipts are hashed, not signed</sub>

</div>

> **`grade` no longer accepts proofs.** v0.4.1 withdraws its PASS verdict because
> a source audit found defects in how it accepts a proof. Use `lake comparator`
> (Lean v4.35.0 or later) and check earlier PASS results again. See
> [security](SECURITY.md#grade-does-not-accept-proofs).

Conjection keeps three questions apart. Did the process finish within budget?
Did it prove the requested statement? Can a reviewer reconstruct the check?

## Quickstart

Needs Linux and Rust 1.83 or later.

```sh
cargo install --locked --git https://github.com/shaivsaga/conjection
conjection doctor      # what this host has and what is missing
conjection ui --demo   # read-only cockpit with example data
```

The installed binary carries `verify`, `ui`, `audit`, `doctor` and `init`.
`grade`, `receipt` and `packet` run the Python tools from a checkout, which you
point to with `CONJECTION_HOME`:

```sh
git clone https://github.com/shaivsaga/conjection
export CONJECTION_HOME="$PWD/conjection"
```

`verify` also needs a delegated cgroup and a Lean distribution. See
[host setup](verifier/README.md). `grade` needs a trusted workspace, described
in the [Python tools](lean-aci/README.md).

## Point any agent at it (zero MCP)

```sh
conjection init                 # Claude, Codex, OpenCode and Cursor
conjection init --dry-run       # show the files first
```

`init` writes a short instruction file that each agent already reads. The agent
then calls the CLI like any other shell command. See
[agent integration](docs/agent-integration.md).

## How a check works

![An untrusted agent calls the conjection CLI. Candidate code runs in a sandbox, a cold Lean process checks the statement and axioms, and the result is a hashed diagnostic record, not a verdict.](assets/brand/architecture.svg)

A zero exit from `verify` means a process finished. It is not a proof. `grade`
is diagnostic and always reports FAIL. Use `lake comparator` to accept a proof. The
[architecture](docs/architecture.md) states the trust assumptions.

## Benchmarks

| Median of 50 runs | Warm | Cold page cache |
| --- | ---: | ---: |
| `conjection --help` | 0.7 ms | 8.5 ms |
| `conjection doctor --json` | 2.1 ms | 21.0 ms |
| `conjection audit --json` on this tree | 10.2 ms | 43.4 ms |
| Python audit on this tree | 199.1 ms | 301.7 ms |

On a generated tree of 4,000 files and 48 MB the native audit takes
0.6 s and the Python audit 10.1 s, with identical output. The release binary is
0.77 MiB, or 1.84 MiB linked statically.

One 4-vCPU cloud host; yours will differ. `scripts/bench.py` repeats the
measurements, and `BENCHMARKS.json` holds every sample.

Token cost of the repair packet, one observation each: the bounded repair
changed by -38.91 %, the live dependent repair by +19.48 % and was disabled
automatically. This supports no general savings claim.
[Method and numbers](lean-aci/BENCHMARKS.md).

## Public receipts

These records document mathematical work and upstream links. They do
not certify this software release or establish priority.

| Subject | Formal Conjectures | Palomar |
| --- | --- | --- |
| Erdős 886, Rosenfeld variants | [#9930](https://github.com/google-deepmind/formal-conjectures/pull/9930) merged | [PALOMAR-2026-12-09-000029](https://palomar-registry.org/entry.html?id=PALOMAR-2026-12-09-000029&version=1) |
| OEIS A363102 | [#10111](https://github.com/google-deepmind/formal-conjectures/pull/10111) merged | [PALOMAR-2026-12-09-000050](https://palomar-registry.org/entry.html?id=PALOMAR-2026-12-09-000050&version=1) |
| Kourovka 16.22, Suslin variant | [#10518](https://github.com/google-deepmind/formal-conjectures/pull/10518) merged | [PALOMAR-2026-12-19-000147](https://palomar-registry.org/entry.html?id=PALOMAR-2026-12-19-000147&version=1) |
| Green's open problem 14, van der Waerden lower bounds | [#10519](https://github.com/google-deepmind/formal-conjectures/pull/10519) merged | same entry |
| WOWII 184, counterexample | [#10520](https://github.com/google-deepmind/formal-conjectures/pull/10520) merged | same entry |
| Finiteness results | | [PALOMAR-2026-12-16-000019](https://palomar-registry.org/entry.html?id=PALOMAR-2026-12-16-000019&version=1) |
| Registry entry | | [PALOMAR-2026-12-21-000081](https://palomar-registry.org/entry.html?id=PALOMAR-2026-12-21-000081&version=1) |

Also public: [formal-math-shelf](https://github.com/shaivsaga/formal-math-shelf)
(concept DOI [10.5281/zenodo.25416057](https://doi.org/10.5281/zenodo.25416057))
and the [proof index](https://github.com/shaivsaga/formal-conjectures-proofs).
[PR #10816](https://github.com/google-deepmind/formal-conjectures/pull/10816) is
still open.

## Documentation

- [CLI reference](docs/cli-reference.md): commands, flags, exit codes, JSON
- [Agent integration](docs/agent-integration.md)
- [Architecture](docs/architecture.md) and [security](SECURITY.md)
- [Changelog](CHANGELOG.md) and [contributing](CONTRIBUTING.md)

## Limits and roadmap

The grader accepts arbitrary bundle paths, target declarations and pinned
reference files. Textual checks can miss elaboration behavior. Receipts are
unsigned and may include local paths. Read [security](SECURITY.md) before use.

In January 2027 we plan monthly 0.x reviews of replay fixtures, sandbox
portability and repair costs. Interfaces may change between minor releases.
