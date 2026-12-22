# Contributing

Run the offline checks from the root of a clean checkout on Linux with
current stable Rust and Python 3.10+. They need no Lean. The library and binary
also build with Rust 1.83; the tests do not.

```sh
python3 -B lean-aci/audit_tree.py
CARGO_BUILD_JOBS=2 cargo test --workspace --offline --locked
(cd lean-aci && python3 -B -m unittest -v)
(cd dashboard && python3 -B -m unittest -v)
```

The audit enforces the dependency, leak, documentation, checksum and
commit-subject rules. No external crate is accepted.
Add a regression test for each behavior change and describe the trust
assumptions it affects. For a boundary change, include a decision record
under docs/adrs. Contributions use MIT OR Apache-2.0.
