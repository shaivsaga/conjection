# 1. Cold checks and statement parity

## Status
Accepted

## Context
An edit can weaken the goal while preserving a successful exit.

## Decision
Treat the toolchain and pinned imports as immutable. Start fresh Lean
processes, compare printed types and selected definitions, and inspect
axioms for each required declaration.

## Positive consequences
A reviewer can identify goal drift independently of editor state.

## Negative consequences
Cold imports cost time. Equivalent types may print differently, and
each supported header shape needs a reviewed extractor.
