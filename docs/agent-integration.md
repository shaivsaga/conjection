# Agent integration

Conjection needs no MCP server or plugin. An agent that can run shell commands
can use it.

## Install the instructions

```sh
conjection init --dir path/to/project --dry-run
conjection init --dir path/to/project
```

| Agent | File |
| --- | --- |
| Claude | `.claude/skills/conjection/SKILL.md` |
| Codex, OpenCode | a marked block in `AGENTS.md` |
| Cursor | `.cursor/rules/conjection.mdc` |

In `AGENTS.md` only the text between `<!-- conjection:begin -->` and
`<!-- conjection:end -->` changes. The skill and rule files are replaced whole,
so keep your own notes elsewhere. A second run changes nothing. `init` stops
with exit 2, before writing any file, if a skill or rule file exists without the
`conjection:begin` marker, the markers are unbalanced or repeated, or a target
leaves the project through a symlink.

## The four steps

1. **doctor**: `conjection doctor --json`. Stop on exit 3 and report the
   `hint` of each missing required check.
2. **verify**: `conjection verify Candidate.lean --json`, with the cgroup and
   Lean root set by [flag, variable or config](cli-reference.md#verify). A
   sandboxed compile while the proof is changing. `outcome` is `exited_zero`, `failed`, `timeout`
   or `oom_kill`. Compiler output is discarded, so get diagnostics from your
   editor or `lean_check.py`.
3. **grade**: `conjection grade --bundle-dir ... --out grade.json`. A
   diagnostic check of statement parity and axioms. It always exits 1 with
   `"status": "FAIL"`; `reason` says what it found or that acceptance is withdrawn.
4. **accept**: `lake comparator --config comparator.json`, Lean v4.35.0 or
   later. Take the challenge from upstream, never from the solver. Exit 0 is
   the only acceptance. `conjection receipt` is withdrawn.

The [tool guide](../lean-aci/README.md) lists what `grade` needs.

## Reading JSON

Read one object from stdout and branch on `exit_code`, then `status`. On
`"error"`, `error.code` says why. Do not parse the human text. For `grade` under
`--json`, the tool's own text is in `stdout` and `stderr`; the receipt is the
file named by `--out`. The [CLI reference](cli-reference.md) lists the fields.

## Rules that fail closed

- Exit 0 from `verify` is not a proof, and `grade` never accepts one.
- A `grade` PASS from v0.4.0 or earlier does not count.
- Never edit the theorem statement or the reference file to make a check pass.
- Stop on exit 2 or 3. Do not guess paths, install tools or retry blindly.
- A timeout or OOM kill is a failure.
- Do not run replay strings from a receipt you did not produce.
- A human reviews the receipt before anything is published.

## Per agent

**Claude Code.** Run `conjection init --agent claude`. The skill loads when the
task concerns Lean proofs. A `Bash(conjection:*)` permission rule removes the
prompt on each call; it also allows `ui` and `init`.

**Codex.** Run `conjection init --agent codex`. The command sandbox of the agent
may block user namespaces or cgroup writes, and then `verify` exits 3. Run the
agent on a disposable host rather than weakening checks.

**OpenCode.** Run `conjection init --agent opencode`. It shares the `AGENTS.md`
block with Codex.

**Cursor.** Run `conjection init --agent cursor`.

**Anything else.** Paste the `AGENTS.md` block into the agent's instructions.

The agent is untrusted. Keep the grader, the reference checkout and the receipts
somewhere it cannot write, or grade on a separate host.
