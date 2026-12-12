---
id: cli-daemon
status: done
base: a629e28
revision: 1
requests: [R1, R2, R3]
evaluation: accept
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
- Verified locally: Windows full package suites passed with gev-cli 219, gev-ai 310, and gev-editor 625 tests. Two existing CLI tests were ignored. Debian WSL passed all four CLI daemon binary tests. Windows release runs in embedded, fresh-daemon, and ready-daemon modes matched the pre-edit provider-body fingerprints and log event sequences.
- Verified CI: Hana's E1 confirmed all 12 jobs succeeded for the evaluated implementation, including Intel macOS; see evaluation.md for the exact revision and CI evidence.
- Not verified locally: macOS. The benchmark covers process-to-provider and process-to-exit timing and working set at outbound requests. First internal stream event delivery, OS-cache-cold startup, and rrg child memory remain unmeasured. Binary tests cover structural retrieval with a stand-in rrg.
- Deviations: Embedded remains the default after the measurement. The opt-in daemon requires the same config root and proxy environment as its client, a configured keyless provider with a model, and a free execution slot.
- Left over: Deferred limitations and nonblocking findings in E1 remain open for future work; no further implementation group is authorized by this acceptance.
- Native Windows verification (user, 2026-12-12): Ollama inference through the daemon, proxy mismatch refusal and subsequent recovery, file-context requests, and sequential execution passed. Five embedded and five daemon requests showed no meaningful end-to-end latency difference. The two observed gev processes were an editor invocation and one daemon, not duplicate daemons.
- Acceptance: User accepted CLI daemon G1 on 2026-12-12, incorporating Hana's E1 accept verdict. Embedded remains the default; no performance improvement is claimed.
- Deferred E1 limitations: A cancelled HTTP worker can retain the sole slot until the 600 s global timeout; Finished precedes final log completion, while next-request admission guarantees finalization. Cosmetic refusal/lock messages, resolve-to-dispatch race, accept/thread failure and panic robustness concerns, native transport coverage gaps, and benchmark methodology and unmeasured cases remain as detailed in evaluation.md.
