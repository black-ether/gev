---
id: editor-scroll
status: active
base: fdcce82
revision: 1
requests: [R1, R2]
evaluation: not-needed
related: []
---

# Interpretation (current)

Scope: Fix wheel hit testing, render vertical scrollbars for the code viewer and transcript, and let the keyboard scroll each viewport while the AI panel is open.
Out of scope: Mouse dragging of the scrollbars and changes to editing or selection navigation.
Assumptions: Scrollbars indicate overflow on the right. Alt+PgUp/PgDn scrolls the code viewport and PgUp/PgDn scrolls the transcript when it is open.
Done when: Wheels respect visible pane bounds after resize, both scrollbars reflect their own viewport, and the shortcuts move the intended viewport without changing the AI input or code selection.

# Plan

- [x] G1 (R1): Route wheel events within the visible panes | tests: gev-editor 620 pass (local)
  - [x] S1: Reproduce chrome and short viewport wheel failures.
  - [x] S2: Verify wheel routing and shared layout against the editor suite.
- [ ] G2 (R2): Show scrollbars and provide keyboard paging for both panes

# Close-out
