---
id: shared-harness-runtime
status: done
base: df78400
revision: 2
requests: [R1, R2]
evaluation: accept
related: [cli-daemon]
---

# Interpretation (current)

Scope: A boundary assessment for the next step toward one shared gev harness runtime (CLI, editor, gevh; embedded and daemon adapters), plus proposed implementation groups. Investigation and documentation only.
Out of scope: Production code changes, editor migration, gevh integration, scheduling, sub-agent orchestration, a new crate for symmetry.
Assumptions: The accepted CLI daemon G1 tree (with the reconciled MAP.md and the Flowork AGENTS.md) is the baseline; Hana's G1 evaluation findings in tasks/archive/2026-12-12-cli-daemon/evaluation.md are primary evidence; the earlier shared-runtime evidence notes are background, re-verified against this tree where relied on.
Revision 2 (R2): The assessment's direction is accepted; its proposed design is amended before any implementation authorization — PG2's ownership and behavior-change framing, PG3's identity/state model and cancellation prerequisite, and the persistent-conversation vs connection-independent-execution distinction. PG1 stays behavior-preserving and narrow; persistent sessions stay a separate task.
Done when: A standalone assessment in this folder answers R1 points 1–6 with source evidence, states the ownership and minimum-interface conclusions, accounts for the named G1 evaluation findings, decides the consolidation-vs-persistent-sessions grouping question with reasons, and proposes concrete implementation groups with done-when and evidence requirements; the task then stops at awaiting-evaluation.

# Plan

- [x] G1 (R1): Produce the shared harness runtime boundary assessment and proposed implementation groups | tests: none — assessment only, no code changed (local)
  - [x] S1: Read Hana's G1 evaluation findings and the daemon/driver sources against the six R1 questions.
  - [x] S2: Analyse the client-side configuration and proxy duplication and the persistent-session question.
  - [x] S3: Write the assessment with the grouping decision and proposed implementation groups, fill the close-out, and set awaiting-evaluation.
- [x] G2 (R2): Amend the assessment's proposed design per R2 points 1–5 and record the CI outcome | tests: none — amendment only, no code changed (local)
  - [x] S1: Resolve PG2's assembly ownership (policy-dependent assembly moves to the executing runtime; host keeps document acquisition) and separate sole authority from freshness; keep server-side proxy enforcement.
  - [x] S2: Strengthen PG3's identity/state model and cancellation prerequisite; split persistent conversations from connection-independent execution in the future plan.
  - [x] S3: Record CI run 48946543693 (12/12) and the intermittent macOS failure as an unresolved test-reliability finding; update the close-out and return to awaiting-evaluation.

# Close-out

- Outcome: Done-when met, as amended by R2. `assessment.md` answers R1 points 1–6 with source evidence, gives the ownership table and the minimum common interface, decides the grouping question (consolidation and persistent sessions separate), and incorporates R2's five amendments: PG2's assembly move and behavior-changing contract framing, admission-plus-server-side proxy enforcement, PG3's five-part identity/completion model with responsive cancellation as a prerequisite, and the PG4/PG5 split (persistent conversations vs connection-independent execution). PG1–PG5 proposed, none authorized.
- Verified: Source inspection against the df78400 tree (gev-ai session/retrieval/context/client/ailog, CLI main/session_driver/daemon, editor ai.rs/ai_panel.rs); Hana's G1 evaluation read as a primary source, including the two-session-ids correlation gap verified directly in `cli/src/daemon.rs` and `ai/src/ailog.rs`. No package tests run: no code changed. CI: run 48946543693 for the G1 revision 442155f passed all 12 jobs (CI).
- Not verified: CI for the G2 amendment commits (submitted on push, not waited on, per the remote verification rule); Windows/macOS runtime behavior — the assessment is source-based and Hana's probes were Linux-only, as her evaluation records.
- Deviations: None. No production code modified; editor migration, gevh, scheduling, and orchestration untouched, as instructed.
- Left over: PG1–PG5 are proposals for future tasks and need Jojo's go; PG2 additionally needs his acceptance of the stated contract change, PG4 his decision on the statelessness-contract wording. Known deferred items from Hana's E1 (serve-path robustness, message wording) are mapped in assessment §7.4, not fixed. Test-reliability finding (intermittent, unresolved): run 48943567372 at d9b024a failed test (macos-15) in daemon_refuses_concurrent_asks_and_cancels_on_client_exit ("Invalid argument (os error 22)", timeout unwrap); the same test passed in the two following runs on identical production/test code and in run 48946543693, but no root cause was established — it remains open as a reliability finding, not a settled flake.
- Acceptance: Jojo accepted the amended assessment on 2026-12-12 and recorded the orchestration constraint now in assessment §10 (session ownership vs information visibility; independent session logs with future cross-session references and runtime coordination records — not to be implemented now, and PG1 not to be expanded for it). PG1 was authorized to begin as its own task; PG2 and later remain unauthorized.
