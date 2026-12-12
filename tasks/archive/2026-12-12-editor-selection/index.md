---
id: editor-selection
status: done
base: c349d5a
revision: 1
requests: [R1, R2]
evaluation: accept
related: [editor-scroll]
---

# Interpretation (current)

Scope: Make cursor movement distinct from explicit line and section selection, and let those selections start an undoable deletion from view mode.
Out of scope: AI navigation and provider shortcuts, changing the save guard or on-disk file format.
Assumptions: Fold gutters remain clickable. Double-click selects a source line or the section represented by a title. View-mode deletion opens an editable draft and uses the existing explicit save flow. Ctrl+Backspace deletes a word at the edit cursor.
Done when: Open, click, and plain arrows show a cursor without selecting content; folding remains available; double-click, Shift+click, Shift+arrows, and Ctrl+A select their intended content; Backspace and Delete stage removal from view; Ctrl+Backspace works in the edit buffer.

# Plan

- [x] G1 (R1,R2): Separate outline focus and selection and support deletion | tests: gev-editor 625 pass (local)
  - [x] S1: Wire selection gestures and render the cursor and selected ranges.
  - [x] S2: Route deletion through an undoable, explicitly saved edit buffer.
  - [x] S3: Update help and verify editor interactions and the package suite.

# Close-out
- Outcome: Done-when met.
- Verified: gev-editor 625 tests passed on Windows (local), including cursor rendering, folding, section range selection, deletion drafts, undo, and the changed-on-disk save guard.
- Not verified: Physical terminal key and mouse delivery and non-Windows platforms.
- Deviations: None.
- Left over: None; E1 accepted and user accepted on 2026-12-12. Evaluation platform and terminal limitations remain recorded in evaluation.md.
