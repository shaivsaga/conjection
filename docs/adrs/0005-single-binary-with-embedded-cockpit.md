# 5. One binary, embedded cockpit, no external crates

## Status
Accepted

## Context
The verifier, the cockpit server and the audit were separate entry points with
separate setup. Agents and people need one command that works from a plain
`cargo install`, and every added dependency widens what a reviewer must trust.

## Decision
Ship one `conjection` binary. The verifier becomes a library behind
`conjection verify`. Cockpit assets are compiled in and never read from disk at
run time. Use only the standard library and in-tree crates, forbid unsafe code,
and build releases with `panic = "abort"`. The grader, receipt and packet tools
stay in Python and are run from a checkout.

## Positive consequences
One install and one set of exit codes. Nothing to fetch beyond this repository.
A reviewer can read all the code that runs. A served asset cannot be swapped on
disk.

## Negative consequences
The repository carries its own JSON, regular expression, SHA-256 and HTTP code,
which must be tested here. Changing the cockpit needs a rebuild. `grade`,
`receipt` and `packet` do not work from the installed binary alone. After a
panic no cleanup runs, so a cgroup leaf can remain.
