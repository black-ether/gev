---
id: cli-daemon
status: awaiting-evaluation
base: a629e28
revision: 1
requests: [R1, R2]
evaluation: pending
related: []
---

# Interpretation (current)

Scope: CLI-only opt-in local daemon hosted by gev, using the same gev-ai Session driver as embedded execution.
Out of scope: Editor migration, gevh, scheduling, authenticated daemon turns, automatic startup, and logging redesign.
Assumptions: One configured keyless provider and one active daemon session. CLI assembly is transitional.
Done when: A pre-edit embedded baseline and comparable post-change measurements are recorded, sequential clients reuse one daemon with isolated sessions, provider inputs and logs match embedded behavior, and cancellation, refusal, and native transport checks pass.

# Plan

- [x] G1 (R1,R2): Run one-shot CLI asks through embedded or local daemon sessions | tests: gev-cli 219 pass (local), gev-ai 310 pass (local), gev-editor 625 pass (local)
  - [x] S1: Capture the embedded release baseline before editing production code.
  - [x] S2: Extract the shared driver and wire explicit selection, session identities, local IPC, and lifecycle.
  - [x] S3: Verify equivalence and lifecycle locally, measure process modes, and submit to the native CI matrix.

# Close-out

- Outcome: Implemented the optional CLI daemon with one execution slot, fresh sessions, and ordered session events. Both modes run the shared driver and provider/logging engines.
- Verified: Windows full package suites passed with the counts above; two existing CLI tests were ignored. Debian WSL passed all four CLI daemon binary tests. Windows release benchmarks matched the baseline's exact provider-body fingerprints and log sequences.
- Not verified locally: macOS. The benchmark measures process-to-provider and process-to-exit timing, and working set at outbound requests. It does not measure delivery time for the first internal stream event, OS-cache-cold startup, or the memory of the rrg child. The binary tests cover structural retrieval with a stand-in rrg.
- Deviations: Embedded remains the default after the measurement. The opt-in daemon requires the same config root and proxy environment as its client, a configured keyless provider with a model, and a free execution slot.
- Left over: Native CI and independent evaluation. Editor, gevh, scheduling, and authenticated daemon execution remain outside this group.
