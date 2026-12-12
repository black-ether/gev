---
id: shared-harness-runtime
status: active
base: df78400
revision: 1
requests: [R1]
evaluation: not-yet
related: [cli-daemon]
---

# Interpretation (current)

Scope: A boundary assessment for the next step toward one shared gev harness runtime (CLI, editor, gevh; embedded and daemon adapters), plus proposed implementation groups. Investigation and documentation only.
Out of scope: Production code changes, editor migration, gevh integration, scheduling, sub-agent orchestration, a new crate for symmetry.
Assumptions: The accepted CLI daemon G1 tree (with the reconciled MAP.md and the Flowork AGENTS.md) is the baseline; Hana's G1 evaluation findings in tasks/archive/2026-12-12-cli-daemon/evaluation.md are primary evidence; the earlier shared-runtime evidence notes are background, re-verified against this tree where relied on.
Done when: A standalone assessment in this folder answers R1 points 1–6 with source evidence, states the ownership and minimum-interface conclusions, accounts for the named G1 evaluation findings, decides the consolidation-vs-persistent-sessions grouping question with reasons, and proposes concrete implementation groups with done-when and evidence requirements; the task then stops at awaiting-evaluation.

# Plan

- [ ] G1 (R1): Produce the shared harness runtime boundary assessment and proposed implementation groups
  - [ ] S1: Read Hana's G1 evaluation findings and the daemon/driver sources against the six R1 questions.
  - [ ] S2: Analyse the client-side configuration and proxy duplication and the persistent-session question.
  - [ ] S3: Write the assessment with the grouping decision and proposed implementation groups, fill the close-out, and set awaiting-evaluation.

# Close-out
