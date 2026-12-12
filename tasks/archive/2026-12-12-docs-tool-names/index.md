---
id: docs-tool-names
status: done
base: f6e818b
revision: 1
requests: [R1, R2]
evaluation: not-needed
related: []
---

# Interpretation (current)

Scope: Deduplicate the named guides, correct stale viewer naming, and update affected references.
Out of scope: Code, behavior, file moves, restoring deleted files.
Assumptions: REPOMAP.md is the map named in the request.
Done when: The two canonical descriptions stand, unique technical material is retained, and stale naming and touched relative links are checked.

# Plan

- [x] G1 (R1,R2): Deduplicate tool definitions and fix viewer naming | tests: docs 3 checks pass (local)
  - [x] S1: Edit the named guides and convert deleted references to historical citations.
  - [x] S2: Check naming, links, and the documentation diff.

# Close-out

- Outcome: Done-when met.
- Verified: Stale-name search, touched link targets, and patch whitespace (local).
- Not verified: GitHub rendering and runtime behavior.
- Deviations: The map is named REPOMAP.md in the working tree and required no edits.
- Left over: None; user accepted on 2026-12-12.
