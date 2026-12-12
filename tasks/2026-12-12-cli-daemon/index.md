---
id: cli-daemon
status: awaiting-evaluation
base: a629e28
revision: 1
requests: [R1, R2, R3]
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
- Tested implementation revision: `4dc9661cb59fd32ade61523c52e9abcc32b13184` on `cli-daemon-g1`. The handoff commit contains task documentation only.
- Verified locally: Windows full package suites passed with gev-cli 219, gev-ai 310, and gev-editor 625 tests. Two existing CLI tests were ignored. Debian WSL passed all four CLI daemon binary tests. Windows release runs in embedded, fresh-daemon, and ready-daemon modes matched the pre-edit provider-body fingerprints and log event sequences.
- CI at handoff: The exact implementation revision's Windows, Ubuntu, and Apple Silicon macOS package jobs succeeded. All installer and lifecycle jobs succeeded. The Intel macOS package job was still running. CI polling stopped at the user's direction. [GitHub Actions run 48934790243](https://github.com/black-ether/gev/actions/runs/48934790243)
- Not verified locally: macOS. The benchmark covers process-to-provider and process-to-exit timing and working set at outbound requests. First internal stream event delivery, OS-cache-cold startup, and rrg child memory remain unmeasured. Binary tests cover structural retrieval with a stand-in rrg.
- Deviations: Embedded remains the default after the measurement. The opt-in daemon requires the same config root and proxy environment as its client, a configured keyless provider with a model, and a free execution slot.
- Left over: The evaluator must verify the Intel macOS result and the full CI run for the tested implementation revision before acceptance. This task remains awaiting-evaluation.
