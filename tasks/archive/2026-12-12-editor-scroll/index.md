---
id: editor-scroll
status: done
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
- [x] G2 (R2): Show scrollbars and provide keyboard paging for both panes | tests: gev-editor 621 pass (local)
  - [x] S1: Render independent scrollbars and reserve their columns without copying track glyphs.
  - [x] S2: Wire pane-specific page shortcuts and document their bindings.
  - [x] S3: Verify both panes move independently and run the editor suite.

# Close-out

- Outcome: Done-when met.
- Verified: gev-editor 621 tests passed on Windows (local), including rendered-frame coverage for wheel bounds, resize, independent scrolling, and scrollbar position.
- Not verified: Physical terminal shortcut delivery and non-Windows platforms.
- Deviations: None.
- Left over: None; user accepted on 2026-12-12.
