# SE3-D1

**Done through the local D1 gate.** Added opt-in asynchronous AiLogger storage with private creation, bounded producer encoding, redaction before enqueue, ordered sidecars and deadline-limited close. Synchronous logging and host defaults remain in place. No D2, production shell or gevh changes.

Windows and Linux passed the D1 tests and native regressions. The Windows release grew from 9,455,616 to 9,639,424 bytes (+1.94%). Windows AI required a controlled environment and clean build directory. A Windows CLI credential fixture failed once and passed on both reruns. Three Linux component-update tests passed at the preceding checkpoint and were excluded from the final rerun.

Scoped Unix CI remains pending. No full CI or merge.

Agent Codex
Started 2026-12-24T01:15:47.4351305+08:00

## Original prompt
```
Implement SE3-D1. Follow Flowork.

Branch: `feat/se3-d-recording`
Integration baseline: `a7688de`

Use `docs/SE3-D-IMPLEMENTATION-PLAN.md` as the primary implementation plan. Initially read Decision and scope, D1, and Decisions for review and handoff. Consult later sections only when necessary to establish interfaces.

Complete D1 only:
- 1.Embedded asynchronous AiLogger storage mode.
- 2.Bounded reservations, producer encoding and writer ownership.
- 3.Private destination and sidecar creation.
- 4.Redaction before queue admission.
- 5.Ordered publication, explicit degradation and bounded closure.
- 6.Deterministic failure-isolation tests and required native verification.

Preserve synchronous daemon/editor logging, existing public compatibility and all accepted A/B invariants.

Do not enable new logging defaults, begin D2, modify gevh, attach production shell execution or dispatch full CI.

Verify, archive, commit after complete each major step and push at the end. Stop at the D1 completion gate.
```

## Checkpoints
- [x] Embedded asynchronous AiLogger storage mode
- [x] Bounded reservations, producer encoding and writer ownership
- [x] Private destination and sidecar creation
- [x] Redaction before queue admission
- [x] Ordered publication, explicit degradation and bounded closure
- [x] Deterministic failure-isolation tests and required native verification

Windows gev-ai lib ailog passed 24. Storage split and isolated thread transport are private pending wiring. Entry clock read after initial branch and workflow check. Baseline 13e790e contained only the two planning commits above a7688de.

Windows gev-ai lib ailog passed 25 including exact ledger limits and queued discard. Charged single buffers include both alternatives and stay owned through flush.

Windows gev-ai lib embedded passed 3 including exclusive creation and simultaneous reading. Wdk_Foundation and Wdk_Storage_FileSystem enable handle-relative NtCreateFile and NtQuerySecurityObject. No new package.

Windows gev-ai lib embedded passed 4. Inspected pre-admission bytes for raw and escaped overlapping keys, digest basis and unsafe dynamic keys. Linux ext4 gev-ai lib embedded passed 3 at c645adf.

Windows gev-ai lib ailog passed 28, including both shell capability settings, independent sidecar hashes, late totals, sealing with live references and legacy compatibility. Repeated after resuming.

## Follow-ups
```
usage out, let's pause for a moment.
```
```
you can continue and finish the task now
```

Windows gev-ai lib embedded passed 14, including the gated operation matrix, stalled writer child, real ACL, junction, hard link and concurrent reader tests. The byte-only compatibility parser now runs inside encoder admission and rejects excess containers. Windows and Linux broad verification follows from this checkpoint.

Windows gev-ai lib embedded passed 18. Verified sidecar failures after seal update the footer, deduplication keeps scrubbed fingerprints only, racing claims retain a single winner across seal, and 56 ordinary plus six lifecycle slots still leave both footers available. Rejecting turn overflow leaves an older pending end claim intact.

## Native verification

Implementation revision `be7ef6b`. Both packages ran with `cargo test --locked --manifest-path <package>/Cargo.toml --all-targets --no-fail-fast` and the default parallel harness. Values below give passing tests by target. A dash means the target ran with zero tests on that platform. The collector performance measurement and two CLI release-bundle tests are repository-ignored. No live provider was requested or exercised.

| Package | Target | Windows MSVC | Linux WSL ext4 |
|---|---|---:|---:|
| gev-ai | `lib` | 677 | 494 |
| gev-ai | `ai_client` | 11 | 12 |
| gev-ai | `ai_host_proof` | 5 | 5 |
| gev-ai | `ai_real_provider` | 2 | 2 |
| gev-ai | `ai_session` | 16 | 16 |
| gev-ai | `ai_stored` | 3 | 3 |
| gev-ai | `c1_downgrade_gate` | 1 | 1 |
| gev-ai | `se1_collector_memory` | 1 | 1 |
| gev-ai | `se1_collector_perf` | 0 + 1 ignored | 0 + 1 ignored |
| gev-ai | `se1_shell` | 52 | 50 |
| gev-ai | `se2a1_unix` | — | 17 |
| gev-ai | `se2a1_unix_probes` | — | 5 |
| gev-ai | `se2a1_unix_reclamation` | — | 5 |
| gev-ai | `se2a2_unix` | — | 18 |
| gev-ai | `se2a3_unix` | — | 51 |
| gev-ai | `se2b3_windows` | 4 | — |
| gev-ai | `se2h2_unix` | — | 7 |
| gev-ai | `se2h3a_macos_probes` | — | — |
| gev-ai | `se2h3b_linux` | — | 11 |
| gev-ai | `se2h3b_macos` | — | — |
| gev-ai | `se3_a_admission` | 4 | 3 |
| gev-cli | `main` | 176 + 2 ignored | 174 + 2 ignored + 3 filtered |
| gev-cli | `cli_ask` | 14 | 14 |
| gev-cli | `cli_command` | 11 | 13 |
| gev-cli | `cli_delegate` | 26 | 27 |
| gev-cli | `cli_model` | 4 | 4 |
| gev-cli | `cli_pipes` | 49 | 68 |
| gev-cli | `cli_recovery` | 1 | 1 |
| gev-cli | `cli_setup` | 3 | 3 |
| gev-cli | `se3_embedded` | 12 | 12 |

The full Linux CLI binary target at `389ca29` passed 177 with two ignored. The final run filtered `update::tests::component_update` (installed set, absent editor, missing component). The ext4 worktrees used the native Cargo target. The persistent checkout had unrelated changes in custody.rs and unix.rs, left intact.

The original Windows AI run at `389ca29` failed six inherited-environment fixtures and three console probe compiles (OS error 206). An explicit toolchain environment with Git Bash and pwsh first in PATH, plus a clean task-owned target, passed the full suite at both checkpoints. No validator or host environment changes. Windows CLI `a8e_model_add_stored_provider_completes_and_answers` saw a missing fixture key once under load. The cause is unconfirmed. Both the parallel binary target and the full suite passed again.

Windows production build without test-support used `cargo build --locked --release --manifest-path cli/Cargo.toml` before and after. Linux production CLI bins passed locked cargo check. The launcher detector passed with 25 reviewed and 37 path-based test-only findings.

## Bounds and handoff

- The fixed FIFO holds 64 units. A ledger counts construction, queued and in-flight storage through flush. Limits are 4 MiB total, 56 ordinary units and 3 MiB ordinary, with two 8 KiB footers allocated at startup. The simultaneous escape fixture measured two ordinary buffers between 1,536 and 1,538 KiB. Separate exact byte and slot tests reached the ceilings and refused the next allocation.
- At most two encoders snapshot 32 KiB each including indices, raw strings and escaped capacity. Text streams into the charged buffer. Traversal stops at depth 32, input and work limits. The byte-only compatibility path only parses canonical objects up to 1 KiB and 32 structural markers. Session uses its existing typed request and exact wire bytes. Large or unsafe projections lose optional evidence or count a dropped event.
- Logical state holds at most nine turns, 24 requests and 17 execution claims per turn, a monotonic watermark, two 32-byte metadata digests and fixed aggregates. These, channel slots, path inputs (4,096 encoded bytes, 128 components), allocator overhead and existing Session, wire, collector and credential storage are separate from the encoded budget. The host supplies bootstrap metadata. The writer requests a 1 MiB stack, streams from charged slices and uses an 8 KiB Windows ACL query buffer. It holds no producer, Session or credential reference.
- Private creation rejects unsupported roots, including non-NTFS Windows storage and unrecognized Linux filesystems. Readiness and close each cap waiting at 100 ms. Close accepts the host's earlier deadline. A timed-out writer retains its sole permit until return and may lose the suffix at process exit. The receipt does not assert media durability.
- The scoped Unix lane covers Unix regressions and gev-ai unit tests on Ubuntu and both macOS architectures. Full milestone acceptance, host policy and defaults, production attachment and the C-owned inherited-environment issue remain outside D1.

Completed 2026-12-24T10:14:55.2459120+08:00
