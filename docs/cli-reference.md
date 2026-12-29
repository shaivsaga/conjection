# CLI reference

```text
conjection [--no-color] <command> [arguments]
conjection --help | -h | help [command] | <command> --help
conjection --version | -V
```

A flag value follows as the next argument or after `=`. An unknown flag, a repeat
or a missing value is a usage error. `grade`, `receipt` and `packet` are the
exception: apart from `--tools-dir` and `--json` they pass every argument to the
Python tool, `--help` included.

Color is used only when stdout is a terminal, `--no-color` is absent and
`NO_COLOR` is unset or empty. A closed output pipe ends the program quietly.

## Exit codes

| Code | Meaning |
| ---: | --- |
| 0 | Pass |
| 1 | A check failed |
| 2 | Usage, configuration or I/O error |
| 3 | A required dependency is missing |

## JSON output

With `--json`, stdout holds exactly one object and a newline, errors included.
Without it, errors go to stderr as `conjection: <message>`.

Every object starts with these fields.

| Field | Value |
| --- | --- |
| `schema_version` | `"1.0"` |
| `command` | Command name |
| `status` | `"pass"`, `"fail"` or `"error"` |
| `exit_code` | The process exit code |

An error object adds `error` with `code` and `message`. `USAGE`, `CONFIG` and
`IO` exit 2. `MISSING_DEPENDENCY` exits 3.

## doctor

```sh
conjection doctor [--json]
```

Checks the host in this order. It never runs Lean, Lake or elan.

| Name | Required | Passes when |
| --- | --- | --- |
| `kernel` | yes | Linux 5.14 or later |
| `cgroup-v2` | yes | Unified mount with memory, pids and cpu |
| `bwrap` | yes | `/usr/bin/bwrap` is executable and not setuid |
| `flock` | yes | `flock` is present |
| `python3` | yes | Python 3.10 or later |
| `lean` | no | A toolchain is found under `ELAN_HOME`, `~/.elan` or on `PATH` |
| `tmp` | no | Warns when a tmpfs holding temporary files is more than 85 % full |

A missing required check gives `"fail"` and exit 3. A missing `lean` does not
change the exit code.

JSON adds `version`, `checks` and `paths`. Each check has `name`, `status`
(`ok`, `warn` or `missing`), `required`, `detail` and `hint` (a suggested fix
or null). `paths` has `config`, `state` and `cache`.

## verify

```sh
conjection verify [FILE|-] [--cgroup DIR] [--lean-root DIR] \
  [--memory-mib N] [--timeout-ms N] [--json]
```

Runs one module in the sandbox. `FILE` defaults to stdin. The first line must
be `module`; input is UTF-8, at most 1 MiB, with no NUL bytes.

| Flag | Fallback | Range and default |
| --- | --- | --- |
| `--cgroup` | `CONJECTION_CGROUP`, then config `cgroup` | Absolute path, required |
| `--lean-root` | `CONJECTION_LEAN_ROOT`, then config `lean_root` | Absolute path, required |
| `--memory-mib` | | 64 to 65536, default 6144 |
| `--timeout-ms` | | 1 to 600000, default 60000 |

Outcome `exited_zero` exits 0. `failed`, `timeout` and `oom_kill` exit 1. A
missing or unsuitable bwrap, toolchain or cgroup exits 3, as does running as
root. A supervisor I/O error
exits 2.

JSON adds `outcome`, `elapsed_ms`, `oom_kills`, `input_sha256`, `input_bytes`,
`memory_mib`, `timeout_ms` and `scope`. `scope` reads "process outcome only; run
lake comparator to accept a proof". No local paths are included.

Exit 0 says the process succeeded. It says nothing about the statement or the
axioms.

## ui

```sh
conjection ui [--demo | --snapshot FILE] [--host 127.0.0.1] [--port 8765] [--json]
```

Serves the read-only cockpit on loopback. `127.0.0.1` is the only accepted host.
`--port 0` picks a free port. Without `--demo` or `--snapshot` it reads
`snapshot.json` in the state directory. The file follows
[this schema](../dashboard/schema/cockpit_snapshot.v1.schema.json) and is read
again on each request.

It prints `cockpit: http://127.0.0.1:PORT/`. With `--json` it prints one object
with `status` `"pass"` and `url`. A busy port exits 2.

| Path | Response |
| --- | --- |
| `/api/snapshot` | 200 with the document, or 503 with an error code |
| `/api/health` | 200 with `status` (`ok` or `degraded`) and `snapshot_error` |

Error codes are `SNAPSHOT_MISSING`, `SNAPSHOT_UNREADABLE`, `SNAPSHOT_TOO_LARGE`
(over 2 MiB), `SNAPSHOT_INVALID_JSON` and `SNAPSHOT_INVALID_SCHEMA`.

## audit

```sh
conjection audit [PATH] [--json]
```

Scans the git work tree that holds `PATH` (default `.`) for leaks, dependency
and documentation drift and stale checksums. Human output is one finding per
line or `audit: ok`, the same as `lean-aci/audit_tree.py`.

JSON adds `files`, `bytes` and `findings`. Findings exit 1. A directory outside
a git work tree exits 2. A missing git exits 3.

## grade, receipt, packet

```sh
conjection grade [--tools-dir DIR] [--json] ARGS...
conjection receipt [--tools-dir DIR] [--json] ARGS...
conjection packet [--tools-dir DIR] [--json] ARGS...
```

They run `grader.py`, `receipt_pack.py` and `packet.py` with `python3`. Run
`conjection grade --help` and so on for their flags, and see the
[tool guide](../lean-aci/README.md).

Since v0.4.1 `grade` is diagnostic: it always writes `"status": "FAIL"` and
exits 1, or 2 for bad arguments. `receipt` always fails. Tools from an older
checkout exit 3. See [security](../SECURITY.md#grade-does-not-accept-proofs).

The tools directory is the first of these:

1. `--tools-dir`
2. `$CONJECTION_HOME/lean-aci`
3. config `tools_dir`
4. relative to the resolved executable: `../lean-aci`, `../../lean-aci`,
   `../share/conjection/lean-aci`

A location you name that does not hold the tools exits 3 and is not skipped.
The child's exit 0, 1 or 2 is returned unchanged; any other code or a signal
becomes 1. With `--json` the output is captured into `tool`, `stdout` and
`stderr`, and a tool exit of 2 adds `error` with code `USAGE`. After a `--`
argument, everything goes to the tool.

## init

```sh
conjection init [--agent claude|codex|opencode|cursor|all] [--dir DIR] [--dry-run] [--json]
```

Writes agent instructions under `DIR` (default `.`); `--agent` defaults to
`all`. See [agent integration](agent-integration.md).

JSON adds `dry_run` and `files`, each with a relative `path` and an `action`
(`create`, `update` or `unchanged`).

## completions

```sh
conjection completions bash   # also zsh or fish
```

The script goes to stdout. Save it where your shell loads completions, for
example `~/.config/fish/completions/conjection.fish`.

## Static binary

A normal build links the C library of the host. For one file that runs on any
x86-64 Linux, build in a checkout with

```sh
RUSTFLAGS="-C target-feature=+crt-static" cargo build --release --offline --locked
```

## Configuration

`$XDG_CONFIG_HOME/conjection/config.json` is optional. It may hold only these
keys, each an absolute path string.

```json
{ "cgroup": "/sys/fs/cgroup/checks", "lean_root": "/opt/lean", "tools_dir": "/opt/conjection/lean-aci" }
```

An unknown key or invalid JSON exits 2 with code `CONFIG`, only for commands
that read the file.

## Directories

An unset, empty or relative XDG variable falls back to the default.

| Use | Variable | Default |
| --- | --- | --- |
| Configuration | `XDG_CONFIG_HOME` | `~/.config` |
| Cockpit snapshot | `XDG_STATE_HOME` | `~/.local/state` |
| Python bytecode cache | `XDG_CACHE_HOME` | `~/.cache` |

Each uses a `conjection` subdirectory. The Python tools run with
`PYTHONPYCACHEPREFIX` set to `conjection/pycache` under the cache directory.

## Environment variables

| Variable | Used by |
| --- | --- |
| `CONJECTION_CGROUP` | `verify` |
| `CONJECTION_LEAN_ROOT` | `verify` |
| `CONJECTION_HOME` | `grade`, `receipt`, `packet` |
| `NO_COLOR` | All human output |
| `ELAN_HOME` | `doctor` |

The Python tools read more variables; see the
[tool guide](../lean-aci/README.md).
