# Security policy

Report vulnerabilities privately through GitHub's **Report a vulnerability**
option if enabled. Otherwise request a private contact channel from the
maintainer without posting exploit details. Include the release, affected
component, host configuration and a minimal redacted reproduction.
Security fixes target the latest 0.x release.

Run unfamiliar submissions only inside a disposable isolated host with
no secrets. Protect the toolchain, library mounts, package caches, paths,
arguments and delegation manager. The Rust worker shares the kernel,
has no seccomp filter and relies on an external supervisor for recovery.

The Python tools bind the host root read-only inside Bubblewrap and expose
a writable working directory. They can read host files. Use trusted inputs
and a dedicated workspace. Never execute replay strings from an untrusted
receipt. Review generated files for paths, source, diagnostics and
attribution before distribution. Checksums detect changes relative to a
trusted copy of the manifest. They do not authenticate its author.

## Cockpit server

`conjection ui` listens on 127.0.0.1 only, answers GET and HEAD, checks the
`Host` header and runs no commands. It has no login and no TLS. Any local user
can read its snapshot. Do not forward the port to a network.

## Tools directory

`grade`, `receipt` and `packet` run Python files from the tools directory with
your privileges. `--tools-dir`, `CONJECTION_HOME`, the config file and the
directories next to the executable all select code. Point them only at a
checkout you trust and that untrusted agents cannot write.

## Agent files

`init` writes into the project directory you name: a Claude skill, a Cursor rule
and a marked block in `AGENTS.md`. Review them with `--dry-run`. Instructions to
an agent are guidance, not enforcement.

## Interrupted runs

Release builds abort on panic. After a panic, a kill or a power loss, a cgroup
leaf can remain under the delegated parent with processes in it. Inspect the
parent, write `1` to the leaf's `cgroup.kill` and remove the empty directory.
