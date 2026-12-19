# 3. Bound context and measure repair cost

## Status
Accepted

## Context
Short packets can omit dependencies and force repeated reads.

## Decision
Cap packet source at 3000 UTF-8 bytes, expose omissions and retain raw
diagnostics. Evaluate bounded and live edits separately. Disable an arm
on missing baseline evidence, task mismatch, lost successes or higher
billable tokens per verified result.

## Positive consequences
A cheap bounded edit cannot hide a regression on live dependent edits.

## Negative consequences
Conservative defaults can disable useful edits on small samples.
Callers must enforce the returned decision.
