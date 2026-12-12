---
id: pg1-harness-consolidation
status: awaiting-evaluation
base: ac6da6f
revision: 2
requests: [R1]
evaluation: not-yet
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
- [x] G2 (E1): Restore create-first logger initialization in both hosts (E1 blocking finding) | tests: gev-ai 319 pass, gev-cli 146 pass + 2 ignored, gev-editor 626 pass (local)
  - [x] S1: Change gev-ai's bootstrap_logger to take a closure producing (secrets, session_start record), invoked only after AiLogger::create succeeds; unit tests pin the uninvoked-closure failure path and the success-path redaction.
  - [x] S2: CLI attach_cli_logger resolves the key inside the closure; regression test with a counting credential store pins zero resolutions on the creation-failure path and one on success, with redaction intact.
  - [x] S3: Editor ai_log_ensure resolves all keys inside the closure; regression test with a counting store pins zero resolutions on the creation-failure path and a working, redacting logger on success.
  - [x] S4: Correct the TMPDIR diagnosis in this task's record per E1 (the sensitive variable is TMPDIR parent accessibility, not root); run targeted tests, re-run the fixture harness, push, submit CI, and return to awaiting-evaluation.

# Close-out

- Outcome: Done-when met. gev-ai's ailog now provides bootstrap_logger + session_start_record (+ standard_request_params), and session provides AnswerSink, the shared disposition reducer. All three hosts use them: CLI attach_cli_logger and session_driver Output (embedded and daemon share the driver), editor ai_log_ensure and the panel's per-turn sink (reset at dispatch, fed every outcome, proposal text taken from its committed answer). No protocol, gate, wording, or contract change; no new crate or dependency (no Cargo.toml/lock changes in the diff).
- Verified: gev-ai 318 pass in the first full run (lib 296 incl. 5 new PG1 tests, integration 6+5+2+6+3 — corrected 2026-12-12, see notes); a second full run showed one unrelated failure — gevcard::tests::foreign_owner_and_denied_directory_as_nobody, in code PG1 does not touch. E1 diagnosed the mechanism: with TMPDIR on the home disk the test's `nobody` copy of the test binary sits under mode-2770 parents it cannot traverse; with the default /tmp it passes on both revisions (see the G2 correction note in notes.md, which supersedes the earlier root-based explanation). gev-cli 144 pass + 2 ignored (bin, --all-targets, all targets green); gev-editor 625 pass (600 + 25 integration) (all local, with TMPDIR on the home disk — see notes for the /tmp finding). Equivalence: scripts/measure-cli-daemon.py run against release binaries built before and after the change, modes embedded/cold/warm, samples 2 — provider request fingerprints (3 context policies × bare/pipe/file) and log event-kind sequences byte-identical in all three modes; the script's own assertions (stdout exactly "fixture answer", session_end last in all 9 logged sessions per run) held in every run.
- Not verified: CI for the G2 revision — run 48961065043 for head 1fafbdf was queued at submission (the G1 revision's CI, run 48953539769, passed 12/12 per E1); Windows/macOS behavior (all runs Linux); the editor's interactive A8i auto-land path beyond its test suite (no hands-on session).
- Deviations: None from the interpretation. One ordering change was originally recorded here as behavior-neutral (key resolution before logger creation); E1 showed it was not — stored-auth resolution can read the credential store and prompt on the keyring backend — and G2 (E1) restored create-first ordering in both hosts. See the G2 addendum under Left over.
- Left over: PG2 is not authorized and not started, per R1 — this task stops at awaiting-evaluation. The pre-existing /tmp payload-space failure mode in the gev-cli update tests (notes, 2026-12-12) is an environment finding for whoever runs the suite on this VM, not a defect in this change.
- G2 (E1) addendum: The E1 blocking finding is fixed — bootstrap_logger takes a produce-closure invoked only after AiLogger::create succeeds, and both hosts resolve credentials inside it, restoring the pre-PG1 create-first ordering while keeping the shared helper. Regression evidence (local): gev-ai uninvoked-closure test; CLI counting-store tests (0 resolutions on creation failure, exactly 1 on success, session_start redaction intact); editor comparative counting-store test (failure adds 0 over the panel open's own 3-resolution baseline, success adds the bootstrap's, session_start redacted). Full targeted suites after the fix: gev-ai 319 pass (default TMPDIR — the gevcard nobody test passes there, per the corrected diagnosis), gev-cli 146 pass + 2 ignored (bin; all targets green), gev-editor 626 pass. Fixture harness re-run against the pre-PG1 binary: provider fingerprints and log event sequences still identical in embedded/cold/warm. The close-out's earlier ordering note is superseded: the reordering was not behavior-neutral (E1), which is why this group exists. CI for the G2 revision is submitted on push and not waited on; re-evaluation covers only this delta.
