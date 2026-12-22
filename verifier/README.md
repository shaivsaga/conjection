# Check a Lean module on Linux

This crate is the sandbox library behind `conjection verify`. It uses only the
standard library and has no binary of its own.

Use an unprivileged account on a disposable Linux host. Install non-setuid
Bubblewrap at `/usr/bin/bwrap` with user namespaces, cgroup namespaces,
`--disable-userns`, `--ro-bind-data` and `--size`. Delegate an empty cgroup v2
domain with cpu, memory and pids enabled for children. Run the supervisor
in a sibling leaf with permission to migrate the child. The kernel must
support group OOM handling, swap limits, local memory events and cgroup.kill.

Pass absolute paths to that domain and an immutable Lean distribution
containing bin/lean and lib/lean/Init.olean. Replace both examples below.

```sh
conjection verify --cgroup /sys/fs/cgroup/checks --lean-root /opt/lean \
  --memory-mib 6144 --timeout-ms 60000 <<'LEAN'
module
example : (2 : Nat) + 2 = 4 := rfl
LEAN
```

The [CLI reference](../docs/cli-reference.md#verify) lists input rules, ranges,
outcomes and exit codes. The deadline starts after input and cgroup setup. Only
bundled libraries are available.

Child output is discarded. Confirm a valid run before testing a false
equality. Inspect the subtree after any interruption. A zero exit alone
establishes neither statement identity nor acceptable axioms.

See [security assumptions](../SECURITY.md) before running submissions.
Licensed under MIT OR Apache-2.0.
