---
id: pg1-harness-consolidation
status: awaiting-evaluation
base: ac6da6f
revision: 1
requests: [R1]
evaluation: pending
related: [shared-harness-runtime]
---

# Interpretation (current)

Scope: PG1 from the accepted shared-harness-runtime assessment — a logger bootstrap helper and a pure outcome-disposition reducer in gev-ai, adopted by the CLI (embedded and daemon paths) and the editor. Behavior-preserving only.
Out of scope: PG2–PG5, any protocol or contract change, the freshness gate, refusal wording, cancellation/deadline policy, message assembly, editor migration to the daemon, orchestration infrastructure (the §10 constraint is recorded, not implemented), any new crate or dependency.
Assumptions: The assessment's PG1 done-when is the contract: byte-identical provider requests, log event sequences, and stdout/stderr across embedded / daemon-cold / daemon-warm via the existing fixture harness; editor drain/cancel/NEED/A8i behavior unchanged; per-package counts decomposed; no new crate in the gev-ai or gev-cli closures.
Done when: Both shared pieces exist in gev-ai with unit tests pinning them, all three hosts (CLI embedded, CLI daemon, editor) use them, the equivalence evidence above is recorded, and the task stops at awaiting-evaluation before PG2.

# Plan

- [x] G1 (R1): Implement PG1 — shared logger bootstrap and outcome-disposition reducer in gev-ai, adopted by CLI, daemon, and editor | tests: gev-ai 352 pass, gev-cli 144 pass + 2 ignored, gev-editor 625 pass (local)
  - [x] S1: Add the logger bootstrap helper and shared session_start record builder to gev-ai (ailog), with unit tests.
  - [x] S2: Add the AnswerSink outcome-disposition reducer to gev-ai (session), with unit tests pinning the disposition table.
  - [x] S3: Adopt both in the CLI: attach_cli_logger via the helper, session_driver Output over AnswerSink (covers embedded and daemon, which share the driver).
  - [x] S4: Adopt both in the editor: ai_log_ensure via the helper; the panel feeds outcomes to AnswerSink and takes the Final answer text for proposals from it, keeping its own event loop and transcript bookkeeping.
  - [x] S5: Verify equivalence: per-package test suites, then the fixture harness across embedded / daemon-cold / daemon-warm comparing provider request bytes, log event sequences, and stdout/stderr; record counts and close out at awaiting-evaluation.

# Close-out

- Outcome: Done-when met. gev-ai's ailog now provides bootstrap_logger + session_start_record (+ standard_request_params), and session provides AnswerSink, the shared disposition reducer. All three hosts use them: CLI attach_cli_logger and session_driver Output (embedded and daemon share the driver), editor ai_log_ensure and the panel's per-turn sink (reset at dispatch, fed every outcome, proposal text taken from its committed answer). No protocol, gate, wording, or contract change; no new crate or dependency (no Cargo.toml/lock changes in the diff).
- Verified: gev-ai 352 pass in the first full run (lib 296 incl. 5 new PG1 tests, integration 47+6+3); a second full run showed one unrelated failure — gevcard::tests::foreign_owner_and_denied_directory_as_nobody, environment-sensitive under this VM's root user and in code PG1 does not touch (see the 2026-12-12 correction note in notes.md). gev-cli 144 pass + 2 ignored (bin, --all-targets, all targets green); gev-editor 625 pass (600 + 25 integration) (all local, with TMPDIR on the home disk — see notes for the /tmp finding). Equivalence: scripts/measure-cli-daemon.py run against release binaries built before and after the change, modes embedded/cold/warm, samples 2 — provider request fingerprints (3 context policies × bare/pipe/file) and log event-kind sequences byte-identical in all three modes; the script's own assertions (stdout exactly "fixture answer", session_end last in all 9 logged sessions per run) held in every run.
- Not verified: CI for this task's commits (submitted on push, not waited on, per the remote verification rule); Windows/macOS behavior (all runs Linux); the editor's interactive A8i auto-land path beyond its test suite (no hands-on session).
- Deviations: None from the interpretation. One behavior-neutral ordering note: the editor's ai_log_ensure now resolves keys before creating the logger (previously after); key resolution is read-only and the produced record, secrets, and attach order are unchanged, as the log-sequence equivalence and editor tests confirm.
- Left over: PG2 is not authorized and not started, per R1 — this task stops at awaiting-evaluation. The pre-existing /tmp payload-space failure mode in the gev-cli update tests (notes, 2026-12-12) is an environment finding for whoever runs the suite on this VM, not a defect in this change.
