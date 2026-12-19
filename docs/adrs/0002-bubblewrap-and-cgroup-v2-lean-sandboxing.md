# 2. Limit the whole worker group

## Status
Accepted

## Context
Elaboration can create descendants that outlive a timed command.

## Decision
Place the Rust supervisor's worker in a delegated cgroup v2 leaf before
launching Bubblewrap. Check limits and kill the group during cleanup.

## Positive consequences
Descendants share a budget and local OOM events survive worker exit.

## Negative consequences
Delegation and user namespaces limit portability. The host kernel is
shared and interrupted supervisors may leave work for the operator.
