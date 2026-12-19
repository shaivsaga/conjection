# Repair cost smoke test

One local session compared raw input with the packet workflow. The primary
billable token count was `I-C+O` per verified result, where I counts input,
C counts cached input and O counts output.

| Repair | Raw | Packet | Change | Decision |
| --- | ---: | ---: | ---: | --- |
| Bounded | 884 | 540 | -38.91% | PASS |
| Live dependent | 955 | 1,141 | +19.48% | Auto-disabled by the futility gate |

The percentages are relative to raw cost. The evaluator disables an arm
when cost rises, coverage differs between task sets, baseline evidence
is absent or a baseline success disappears. Callers must honor that
decision. These two observations support no general savings claim.
Provider prices, variance and longer sessions remain unmeasured.

Each arm verified one result per fixture. The totals include inspection
and repair. The first bounded raw inspection used 597 uncached input
tokens. Counting only the repair step reverses that comparison (247 raw
versus 401 with packets). The live repair step used 807 versus 998.
Shared history and cache hits make an independent replication important.
