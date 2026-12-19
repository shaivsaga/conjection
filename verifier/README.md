# Check a Lean module on Linux

Build with Rust 1.82 or later. The crate uses only the standard library.

```sh
cargo test --offline --locked
cargo build --release --offline --locked
```

Use an unprivileged account on a disposable Linux host. Install non-setuid
Bubblewrap at `/usr/bin/bwrap` with user namespaces, cgroup namespaces,
`--disable-userns`, `--ro-bind-data` and `--size`. Delegate an empty cgroup v2
domain with cpu, memory and pids enabled for children. Run the supervisor
in a sibling leaf with permission to migrate the child. The kernel must
support group OOM handling, swap limits, local memory events and cgroup.kill.

Pass absolute paths to that domain and an immutable Lean distribution
containing bin/lean and lib/lean/Init.olean. Replace both examples below.

```sh
./target/release/lean-sandbox-verifier /sys/fs/cgroup/checks /opt/lean \
  --memory-mib 6144 --timeout-ms 60000 <<'LEAN'
module
example : (2 : Nat) + 2 = 4 := rfl
LEAN
```

The first line must be exactly `module`. Send finite UTF-8 input up to
1 MiB without NUL bytes. The deadline starts after input and cgroup setup.
Memory ranges from 64 to 65536 MiB and time from 1 to 600000 ms.
The example uses both defaults. Only bundled libraries are available.

Read `outcome`, `elapsed_ms` and `oom_kills` on stdout. Exit 0 means the
command succeeded, 1 means worker failure, 2 indicates an input or
supervisor error, 124 a timeout and 137 a recorded OOM kill.
Child output is discarded. Confirm a valid run before testing a false
equality. Inspect the subtree after any interruption. A zero exit alone
establishes neither statement identity nor acceptable axioms.

See [security assumptions](../SECURITY.md) before running submissions.
Licensed under MIT OR Apache-2.0.
