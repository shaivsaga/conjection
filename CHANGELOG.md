# Changelog

## [0.4.1] - Unreleased

### Breaking (security)

- `grade` never reports PASS. A static source audit found soundness and
  isolation defects in its acceptance path in v0.1.0 to v0.4.0. It still runs
  its checks, then writes `"status": "FAIL"` with a `reason` and exits 1.
- `receipt` always fails, and `token_eval.py` refuses rows marked `verified`.
- The binary refuses `grade` and `receipt` tools older than v0.4.1 with exit 3.

### Migration

- Accept proofs with `lake comparator`, Lean v4.35.0 or later, on a challenge
  taken from the upstream statement. `grade` itself supports Lean v4.34.1 only.
- Check every result again that rests only on a `grade` PASS.
- Update the binary and the checkout behind `CONJECTION_HOME` together.
- Run `conjection init` again in each project: the old instructions say that a
  `grade` PASS is a proof.
- Scripts that wait for exit 0 from `grade` will now always fail. No flag
  restores the old behaviour. Acceptance returns with the v1.0 Trust Stamp.

## [0.4.0] - 2026-12-22

### Added

- A `conjection` command line: `doctor`, `verify`, `ui`, `audit`, `grade`,
  `receipt`, `packet`, `init` and `completions`, with one set of exit codes and
  `--json` output.
- `init` writes agent instructions for Claude, Codex, OpenCode and Cursor.
- The cockpit server and its assets inside the binary.
- A native tree audit that matches the Python audit.
- Brand mark, favicon and architecture diagram.

### Changed

- The verifier is a library behind `conjection verify`. Its exit codes are now
  those of the CLI: a timeout or OOM kill exits 1.
- The audit allows in-repository path dependencies, uses one fixed list of
  Python standard modules, and rejects links that leave the repository.
- The minimum Rust version is 1.83.

### Fixed

- The Python cockpit server refuses snapshot links that leave their directory and
  snapshots that are not strict UTF-8.

### Removed

- The `lean-sandbox-verifier` binary.

## [0.3.0] - Unreleased

### Added

- Typed parsers for grader receipts, prior-art records and token rows.
- A tree audit for leaks, dependencies, documentation drift and checksums.
- Golden masters and negative controls that need no Lean.
- A read-only cockpit with a versioned snapshot schema and no dependencies.

### Fixed

- Grader receipts now carry the `mathlib` and `replay` fields that
  receipt packing requires.
- The setup guide exported variables that no tool read.
- Release checksums had not been regenerated since 0.2.0.

## [0.2.0] - 2026-12-19

### Added

- Unified open–closed Lean verifier for arbitrary bundles and declarations.
- Hermetic Bubblewrap parity with network isolation, timeout, serialized Lean
  execution, peak-RSS receipts, byte-exact `pp.all` checks and axiom allowlists.
- Default anti-gaming checks for synthetic namespaces, trivial Mathlib wrappers
  and fixed-size duplicate submissions.
- Twelve-factor configuration for receipts, packets and diagnostics.

## [0.1.0] - 2026-12-19

- Initial public release with the Rust supervisor and bounded Lean ACI tools.

[0.2.0]: https://github.com/shaivsaga/conjection/tree/v0.2.0
[0.1.0]: https://github.com/shaivsaga/conjection/tree/v0.1.0
