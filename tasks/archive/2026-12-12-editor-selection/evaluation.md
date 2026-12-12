# E1 — 2026-12-12

**Verdict** `accept`

## Findings

No blocking findings. Opening the outline, clicking a row, and using plain arrows show the cursor without selecting text. Left and Right still fold and unfold. Double-click, Shift+click, Shift+Up/Down, and Ctrl+A set explicit selections. A partial mouse drag remains a rendered-text selection for copy and AI context.

Delete and Backspace open an undoable draft from a structural selection. The tests cover preserving unselected bytes in a file with a BOM and mixed endings, undoing and redoing a deletion, including folded lines in Select All, and rejecting a save after an external change. Ctrl+Backspace deletes the preceding word when the terminal reports a modified Backspace event.

## Verification

- The independent Windows rerun of `cargo test --locked --manifest-path tui/Cargo.toml --target-dir target -- --quiet` matched G1 at 625 passing tests (local). The counts were 600 library, 7 binary, 5 `ai_a7a`, 2 `golden`, 9 `highlight`, and 2 `state_cli`.
- The implementation run reported successful editor steps on Ubuntu and ARM macOS at review time. The Windows and Intel macOS editor steps were in progress. GitHub had yet to publish the completed steps' logs with their counts. [Implementation CI run](https://github.com/black-ether/gev/actions/runs/48931045900)
- The automated tests exercise the event handlers and rendered cursor position with a test backend. Native terminal mouse gestures and terminal-specific Ctrl+Backspace encodings were outside this verification.
