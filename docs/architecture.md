# What a Lean check establishes

An editor can show useful diagnostics while a proof is still changing.
Acceptance needs a separate run against a fixed reference. Otherwise a
successful edit to the theorem statement could look like a proof repair.

## From source to evidence

One binary, `conjection`, fronts the parts. `verify` calls the supervisor,
`ui` serves the cockpit and `grade` starts the Python grader. None of them hands
its result to the next. See [decision 5](adrs/0005-single-binary-with-embedded-cockpit.md).

![Trust boundary and check flow](../assets/brand/architecture.svg)

The Rust supervisor validates a module header, places a waiting child
in a fresh resource group and checks membership before releasing it.
Bubblewrap supplies an isolated filesystem view and network namespace.
On shutdown the supervisor drains the group and inspects local memory
events. This gives the caller a process outcome even when the worker dies.

The Python grader starts fresh Lean processes. It builds a reference
from a supported upstream header and compares the fully printed type
with the candidate declaration. For selected definitions it compares
both type and value. It checks the defining module, reviews reported
axioms against a fixed set and hashes inputs again after the run.
A change of printer or toolchain can invalidate this comparison.
Since v0.4.1 these checks are diagnostic and never accept a proof. See
[security](../SECURITY.md#grade-does-not-accept-proofs).

The trusted computing base (TCB) includes the kernel and the trusted
environment that supplies imports, tools and probes. The operator must
protect these inputs. An unsigned receipt records what a run observed.
A reviewer can replay the source and examine attribution separately.

## What the measurements cover

An earlier local module-mode experiment measured a **46.3–49.6%**
drop in cold peak resident set size (RSS). Module imports expose public
interfaces and can reduce retained declarations. The experiment changed
several settings together, so it cannot isolate one cause.

A warm worker reused imports and discarded editor metadata. Warm p95
was **668 ms over 9 timed turns**. That percentile selected the slowest
timed turn. The released supervisor starts a fresh worker per invocation.

A deliberate memory exhaustion test recorded **91–131 ms** to OOM kill
with **0 orphans observed**. Scheduling and kernel configuration affect
cleanup. These observations give no latency guarantee for another host.

## Decisions

1. [Cold checks and statement parity](adrs/0001-immutable-cold-tcb-and-statement-parity.md)
2. [Isolation and limits](adrs/0002-bubblewrap-and-cgroup-v2-lean-sandboxing.md)
3. [Repair budgets](adrs/0003-bounded-lean-aci-and-live-edit-futility-gate.md)
4. [Evidence and outcomes](adrs/0004-outcome-vs-verification-evidence-separation.md)
5. [One binary and an embedded cockpit](adrs/0005-single-binary-with-embedded-cockpit.md)
