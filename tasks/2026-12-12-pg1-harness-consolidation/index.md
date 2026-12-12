---
id: pg1-harness-consolidation
status: active
base: ac6da6f
revision: 1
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

- [ ] G1 (R1): Implement PG1 — shared logger bootstrap and outcome-disposition reducer in gev-ai, adopted by CLI, daemon, and editor
  - [ ] S1: Add the logger bootstrap helper and shared session_start record builder to gev-ai (ailog), with unit tests.
  - [ ] S2: Add the AnswerSink outcome-disposition reducer to gev-ai (session), with unit tests pinning the disposition table.
  - [ ] S3: Adopt both in the CLI: attach_cli_logger via the helper, session_driver Output over AnswerSink (covers embedded and daemon, which share the driver).
  - [ ] S4: Adopt both in the editor: ai_log_ensure via the helper; the panel feeds outcomes to AnswerSink and takes the Final answer text for proposals from it, keeping its own event loop and transcript bookkeeping.
  - [ ] S5: Verify equivalence: per-package test suites, then the fixture harness across embedded / daemon-cold / daemon-warm comparing provider request bytes, log event sequences, and stdout/stderr; record counts and close out at awaiting-evaluation.

# Close-out
