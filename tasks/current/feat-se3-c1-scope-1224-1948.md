# SE3-C1

Agent: Codex
Started: 2026-12-24T19:48:50.1313106+08:00

## Original prompt

The SE3-C plan is accepted "C:\Users\ncode\scripts\gev\docs\SE3-C-IMPLEMENTATION-PLAN.md"

Implement Step 1 as SE3-C1. Follow Flowork.

Preserve the source-grounded launch audit, checked credential exclusion coverage, Windows shell-only pseudo-environment filtering, pinned scope and final freshness requirements.

Do not weaken accepted safety invariants to make a configuration eligible. Identify configurations that cannot yet be safely attached.

Run affected tests and required local native verification. Archive, commit and push. Stop at the C1 implementation checkpoint before beginning C2.

Do not dispatch full CI, modify gevh, add progress rendering or introduce unrelated refactoring.

## Requirements

- [ ] Audit reachable launches, locked dependencies and credential policies on the four targets.
- [ ] Implement checked scope preparation and final freshness validation at the ordinary embedded ask boundary.
- [ ] Verify affected tests, native hosts and launcher detector positive control.
- [ ] Archive, commit and push the C1 checkpoint.
