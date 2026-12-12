---
id: cli-daemon
status: active
base: a629e28
revision: 1
requests: [R1, R2]
evaluation: not-needed
related: []
---

# Interpretation (current)

Scope: CLI-only opt-in local daemon hosted by gev, using the same gev-ai Session driver as embedded execution.
Out of scope: Editor migration, gevh, scheduling, authenticated daemon turns, automatic startup, and logging redesign.
Assumptions: One configured keyless provider and one active daemon session. CLI assembly is transitional.
Done when: A pre-edit embedded baseline and comparable post-change measurements are recorded, sequential clients reuse one daemon with isolated sessions, provider inputs and logs match embedded behavior, and cancellation, refusal, and native transport checks pass.

# Plan

- [ ] G1 (R1,R2): Run one-shot CLI asks through embedded or local daemon sessions
  - [ ] S1: Capture the embedded release baseline before editing production code.
  - [ ] S2: Extract the shared driver and wire explicit selection, session identities, local IPC, and lifecycle.
  - [ ] S3: Verify context and logs, refusals, cancellation, concurrency, and measurements on supported platforms.

# Close-out
