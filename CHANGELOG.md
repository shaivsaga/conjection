# Changelog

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
