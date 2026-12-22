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

The cockpit server has no login. Any local user can read its snapshot.
