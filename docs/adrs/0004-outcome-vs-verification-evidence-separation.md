# 4. Separate outcomes from verification evidence

## Status
Accepted

## Context
Successful execution says little about the intended theorem or its history.

## Decision
Report process outcomes independently. Bind a separate review packet
to a grader receipt by digest and record attribution and coverage limits.

## Positive consequences
Reviewers can distinguish resource failure, type mismatch and incomplete
attribution without repeating every step.

## Negative consequences
Receipts require storage and may expose local details. An unsigned
digest cannot establish who produced a record.
