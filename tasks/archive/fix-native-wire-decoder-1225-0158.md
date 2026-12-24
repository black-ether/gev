# fix — NT1 Step 1 decoder corrections (B1–B4)

## Report

- Outcome: **done locally; committed and pushed for targeted re-evaluation**.
  Corrective scope only — B1–B4; no Step 2 work started.
- What changed:
  - **B1** (`ai/src/client/transport.rs`): `process_native_chunk` records
    whether a finish reason existed before the current chunk; later
    non-empty deltas (`content`, `reasoning`, `reasoning_content`,
    non-empty `reasoning_details`/`tool_calls`, or `function_call`) block
    the batch. Same-chunk final fragment + finish reason remains accepted;
    usage-only trailers, empty deltas and identical repeated finish
    reasons remain legal.
  - **B2** (`ai/src/client/transport.rs`): native SSE frames run the
    existing `exec::reject_duplicate_json_fields` checker before
    `serde_json::Value` parsing, blocking duplicate keys in call identity,
    finish reason and other frame fields. Legacy path unchanged.
  - **B3** (`ai/src/client/transport.rs`): the native stream strips one
    leading UTF-8 BOM from the first line's raw bytes, including when the
    BOM is split across chunks. Legacy path unchanged.
  - **B4** (`ai/src/client/transport.rs`): the consumed choice's `index`
    must be absent or integer `0`; non-zero or non-integer indices block
    the batch.
  - **Regression fixtures** (`ai/tests/ai_native_wire.rs`): four new
    blocking-socket tests covering post-finish call/content/reasoning
    deltas plus same-chunk/legal-trailer positives, duplicate frame keys
    (identity and finish reason), BOM text/call frames with split BOM
    writes, and non-zero/non-integer vs zero choice index.
  - **Plan** (`docs/NT1-NATIVE-SHELL-IMPLEMENTATION-PLAN-CODEX.md`):
    carried the Step 1 evaluation integration risks into the revised
    ordering — Step 3 native cutover (empty/garbage 200 handling, explicit
    advertised-tool seam/trace/facts, replay provenance, metadata bounds,
    argument/cwd layering, history invariants, decoder fixture gaps),
    Step 4 overflow extension without admission/custody dependency, and
    Step 5 strict endpoint shape verification/legacy gevh readability.
- How: localized changes in the native decoder only; reused existing
  duplicate-JSON checker and transport/collector infrastructure. No new
  dependencies or abstractions.
- Verification:
  - `cargo test --manifest-path ai/Cargo.toml --test ai_native_wire
    --test ai_client`: `ai_native_wire` **17 passed / 0 failed**;
    `ai_client` **13 passed / 0 failed**.
  - `cargo check --manifest-path ai/Cargo.toml --all-targets`: passed
    (only pre-existing `exec/windows.rs` unused-import warnings).
  - `rustfmt --check` clean for `ai/tests/ai_native_wire.rs` and
    `ai/src/client/protocol.rs`; `git diff --check` clean.
  - Tool-free request compatibility and existing production behavior
    preserved; new tests include tool-free byte-equivalence and B1–B4
    regression coverage.
- Left over: targeted re-evaluation; Step 2 not started. Implementation
  revision `54a953576cf396960b170eef72d16bb9dd4317d2`; task record archive
  commit and branch push follow. No unrelated production or NT1 Step 2
  changes.

- Agent: Pi
- Started: 2026-12-25 01:58:29 +0800 CST
- Completed: 2026-12-25 02:01:27 +0800 CST
- Baseline: branch `feat/agent-cli-usability` at `4a74cfb` (evaluation
  input implementation `a767019e0d00fd97fa490fb6fcc1e9aa187ee7d4` plus
  tracked specs/plan revision). Evaluation source:
  `C:\Users\ncode\Downloads\NT1-STEP1-EVALUATION.md`.

## Original prompt

Ether completed the independent evaluation of NT1 Step 1. Verdict: NOT-YET, with four localized decoder defects.

Read `NT1-STEP1-EVALUATION.md` and implement the B1–B4 corrections under Flowork.

Add regression fixtures for each demonstrated defect and rerun the affected native wire and client tests.

Carry the integration risks into the appropriate steps of the revised NT1 plan without expanding the current corrective scope. Account for the revised ordering, where native cutover is Step 3 and overflow storage is Step 4.

Preserve tool-free request compatibility and existing production behavior.

Commit and push the corrections and task record to the current branch. Submit for targeted re-evaluation before starting Step 2.

## Requirements checklist

- [x] Read `NT1-STEP1-EVALUATION.md` and implement B1–B4 corrections only.
- [x] Add regression fixtures for each demonstrated defect.
- [x] Rerun affected native wire and client tests.
- [x] Carry integration risks into the revised NT1 plan for Steps 3/4/5.
- [x] Preserve tool-free request compatibility and existing production behavior.
- [x] Commit and push corrections and task record; submit for targeted
      re-evaluation before Step 2.
