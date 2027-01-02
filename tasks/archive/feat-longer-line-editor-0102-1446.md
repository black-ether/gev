Agent: gev agent
Start time: 2027-01-02 14:46 +0800
End time: 2027-01-02 15:22 +0800

- Outcome: done — `--longer` / `session resume` prompt input is now a hand-rolled inline multiline editor over the existing crossterm dependency; focused unit tests, a ConPTY-driven interactive smoke (Windows Terminal's own pseudo-console engine) and the plain-path checks pass. Branch `feat/longer-line-editor` off `2240c13` pushed, not merged.

## Requirements checklist

- [x] Branch `feat/longer-line-editor` created off `feat/agent-cli-usability` @ `2240c13`; pushed, not merged
- [x] Terminal-input path of `read_terminal_line` replaced by a hand-rolled inline editor over the existing crossterm (=0.29.0) dependency; no new dependencies (crossterm and unicode-width already pinned in `cli/Cargo.toml`)
- [x] Buffer-editing logic is a pure, unit-testable type separated from terminal I/O (`Buffer`/`Action`/`action_for_key`/`apply`/`layout` vs the `Screen`/`RawPrompt` driver)
- [x] Multiline buffer with inline redraw (no alternate screen/status bar/pinned box/mouse): ←/→/↑/↓, Home/End, Ctrl+A/Ctrl+E, Alt+B/Alt+F, Ctrl+W, Backspace/Delete
- [x] Ctrl+U deletes the whole buffer
- [x] Shift+Enter inserts a newline where the terminal reports it; Alt+Enter and Ctrl+J insert a newline everywhere; plain Enter submits the whole buffer as one turn
- [x] Bracketed paste inserts pasted text (including newlines) without submitting (Unix `Event::Paste`; on Windows conhost delivers a bracketed paste as key events whose newline arrives as Enter+CONTROL, mapped to a buffer newline)
- [x] Ctrl+C at the prompt clears a non-empty buffer; on an empty buffer ends the loop via current Interrupt semantics; Ctrl+C mid-turn unchanged (latch untouched)
- [x] EOF (Ctrl+D on empty buffer) ends cleanly, current semantics
- [x] Wide characters (CJK) and wrapping at terminal width redraw correctly; resize during editing redraws without corrupting the buffer
- [x] Raw mode (and bracketed paste) entered only while reading at the prompt and always restored — submit, EOF, interrupt, read error and panic (drop guard) — so turn output rendering is untouched
- [x] Non-terminal stdin behaviour byte-identical to today (plain `read_line` path, code moved verbatim)
- [x] Out of scope untouched: no history/Tab completion//commands/steering/undo; no session/engine/provider/recording/turn-submission changes
- [x] Focused unit tests for buffer ops and key-to-action mapping, each justified, no constant-pinning tests
- [x] Verification: focused tests + compile + fmt/clippy per repo convention + interactive smoke (ConPTY engine driving `gev --longer`; real-terminal physical-key smoke not available from this environment, see Left over)
- [x] Not run: full suite, CI polling (Linux suite/acceptance handled separately)

## What changed

- `cli/src/line_editor.rs` (new):
  - Pure core: `Buffer` (text + byte cursor on char boundaries; insert/backspace/delete/left/right/up/down/line start/end/word left/word right/delete word/clear), `Action`, `action_for_key`, `apply` → `Step::{Pending,Submit,Interrupt,Eof}`, `layout` (display rows + cursor row/col at a given width), `sanitize_paste`.
  - Driver: `Screen` (inline redraw over stderr), `RawPrompt` (raw mode + bracketed paste guard), `read_terminal_line(prompt, latch) -> Option<LineRead>` over `crossterm::event::read()`.
- `cli/src/chat.rs`: `read_terminal_line` keeps its signature and `clear()`; it calls the editor only when stdin **and** stderr are terminals and raw mode could be armed, otherwise the unchanged plain body (moved verbatim to `read_plain_line`).
- `cli/src/main.rs`: `mod line_editor;`.
- No manifest change: only existing `crossterm` and `unicode-width` are used (plus the already-present Windows `windows-sys` console APIs for the full console-mode restore).

## How

- **Keys**: plain Enter submits; Shift+Enter / Alt+Enter / Ctrl+Enter / Ctrl+J insert a newline; Ctrl+A/E and Home/End are line-local; Up/Down keep the character column and clamp at shorter lines; Alt+B/F are whitespace word jumps; Ctrl+W deletes trailing whitespace plus the word; Ctrl+U clears; Ctrl+C clears non-empty and maps to `Interrupt` on empty; Ctrl+D maps to `Eof` only on empty; unbound chords, Tab, Esc and function keys are ignored (out of scope).
- **Ctrl+Enter as newline**: Windows conhost reports a delivered LF (a typed Ctrl+J without win32-input-mode, and the newline inside a bracketed paste) as `Enter` with `CONTROL`. Before this mapping, the smoke showed a pasted newline submitting the prompt.
- **Windows paste**: crossterm 0.29's Windows event source never produces `Event::Paste` (only the Unix parser does; verified in the vendored source). A bracketed paste in ConPTY/WT therefore arrives as key events, with newlines as Enter+CONTROL, which the mapping above turns into buffer newlines without submitting. `Event::Paste` (Unix) is handled as one insert with CRLF/CR normalised to LF and other control characters dropped.
- **Rendering**: `layout` measures with `unicode-width` (CJK=2, tabs to the next 8-column stop) and inserts its own row breaks at the terminal width instead of relying on terminal auto-wrap, so wrapping is exact and cursor placement unambiguous; a cursor exactly on a wrap boundary is reported at column 0 of the next row (row added if missing). `Screen::draw` moves up by the previously drawn cursor row (clamped to height-1 for scrolled regions), clears from cursor down, writes prompt + rows joined by CRLF, then moves to the computed cursor cell. `Event::Resize` re-runs the draw with the new `terminal::size()`. `Screen::finish` moves to the end of the drawn region and writes CRLF, leaving the submitted text in normal scrollback and the next output on a fresh line.
- **Raw mode**: `RawPrompt` saves the complete Win32 input console mode, calls crossterm `enable_raw_mode` and `EnableBracketedPaste`; `Drop` (also called explicitly before returning) disables bracketed paste and restores the saved mode via `SetConsoleMode` (Unix: `disable_raw_mode`), covering submit, EOF, interrupt, read error and unwind. If raw mode cannot be armed (mintty/MSYS pty, pipe stdin) `enter` returns `None` before anything is drawn and the caller uses the plain path.

## Verification

- `cargo test --manifest-path cli/Cargo.toml --bin gev line_editor::` — 21 passed, 0 failed. Covers: insert at cursor mid-line, backspace/delete at cursor and edges, word movement + Ctrl+W, multiline up/down column keeping and clamping, left/right across newlines, line-local Home/End and Ctrl+A/E, newline insert inside a multiline buffer, Ctrl+U clear, Ctrl+C clear-vs-exit, Ctrl+D empty-only, Enter submits buffer content unchanged (no trim), key mapping for Shift+Enter/Alt+Enter/Ctrl+Enter/Ctrl+J/Enter, control chords (C/U/D/A/E/W, Alt+B/F), navigation/typing keys (shifted letter is typed), ignored out-of-scope keys, paste insert with CRLF/control handling and no submit, layout wrapping at width, cursor on exact wrap boundary, CJK width wrapping and cursor column, buffer-newline rows and tab expansion, prompt wider than terminal.
- `cargo test --manifest-path cli/Cargo.toml --bin gev` — 355 passed, 3 ignored, 0 failed.
- `cargo check --manifest-path cli/Cargo.toml --all-targets` — clean.
- `cargo clippy --manifest-path cli/Cargo.toml --all-targets` — exits 101 only on the pre-existing `clippy::never_loop` deny in untouched `cli/src/daemon.rs:2816` (recorded in earlier task records); no diagnostics in `line_editor.rs`; warnings in `chat.rs` are the pre-existing `too_many_arguments`/`needless_lifetimes` ones.
- `rustfmt --edition 2021 --check cli/src/line_editor.rs` — clean (repo baseline is not rustfmt-clean; pre-existing diffs in `chat.rs`/`main.rs` left untouched).
- Interactive smoke: freshly built `target/debug/gev.exe --longer` driven in a real ConPTY (pywinpty 3.1.2 — the same pseudo-console engine Windows Terminal is built on), screen reconstructed from the output byte stream and asserted after each step (`../scratch/gev/longer-line-editor/smoke.py`):
  - editor: initial prompt `> `; typing; mid-line insert (Left Left, `X` → `helXlo`); Left/Right; Home/End; Ctrl+A/Ctrl+E; Backspace; Home+Delete; Ctrl+U; Alt+B/Alt+F; Ctrl+W; Shift+Enter newline; Ctrl+J newline (win32-input-mode VK_J record); Alt+Enter newline; Up/Down across lines keeping column; Ctrl+C clears a non-empty buffer without exiting; Ctrl+C on empty exits 0.
  - paste: `ESC[200~line1\nline2 ESC[201~` inserted two buffer lines, no turn started; Ctrl+C cleared; Ctrl+C exited 0.
  - submit: `first` Shift+Enter `second` Enter submitted exactly one turn (`TURN 2`, no `TURN 3`); session recording `events.jsonl` (`C:\Users\ncode\.gev\sessions\20270102-071753-18f6e2ba487e3894`) has exactly one new `turn_start` with `question == "first\nsecond"`; Ctrl+C on the empty prompt afterwards exited 0.
  - eof: Ctrl+D on empty buffer exited 0.
  - resize: 12 CJK characters (24 columns) single row at 80 columns with cursor at column 26; resize to 20 columns redrew `> 中文中文中文中文中` / `文中文`; resize to 40 columns redrew one unwrapped row with the buffer intact; Ctrl+C exited 0.
  - plain VT stream (no win32-input-mode): LF and `ESC CR` both inserted newlines without submitting.
- Shift+Enter delivery: in the ConPTY harness conhost requested win32-input-mode (`ESC[?9001h`) at startup and a win32 SHIFT+Enter record was delivered distinctly (inserted a newline). A plain VT stream (mintty/legacy) cannot express Shift+Enter — both Enter and Shift+Enter are `\r`, so it submits there; that is the "where the terminal reports it" case. Alt+Enter (`ESC CR` → Enter+ALT) and Ctrl+J (LF → Enter+CONTROL) inserted newlines in the plain stream too.
- Non-terminal stdin: `printf '' | gev session resume 18f6e2ba487e3894` exited 0 with stderr ending in the plain `> ` prompt and no ESC bytes (plain `read_line` path byte-identical). Note `--longer` refuses piped stdin by design.
- Both-terminals guard: `gev --longer` with stdin a ConPTY terminal and stderr redirected to a file wrote the plain `> ` prompt (no ANSI) to the file and the answer `ok` to stdout.

## Left over

- Real Windows Terminal window and Git Bash (mintty) with physical keys: **not verified** — this environment has no interactive desktop input. The smoke drives WT's own ConPTY engine and feeds the win32-input-mode key records WT sends; in Git Bash/mintty the Windows console APIs are unavailable (stdin is an MSYS pty, `GetConsoleMode` fails), so the editor falls back to the plain `read_line` path, which is covered by the non-terminal/redirect checks above. Owner check: type, Shift+Enter/Alt+Enter/Ctrl+J, paste, Ctrl+C, submit.
- Panic-path raw-mode restore is verified by RAII structure (drop guard), not by inducing a panic at a live console.
- Bracketed paste on Windows depends on the terminal wrapping pastes (Windows Terminal does); a terminal that does not enable bracketed paste delivers pasted newlines as Enter, which submits as before this change.
- Scratch harness retained at `../scratch/gev/longer-line-editor/` (`smoke.py`, `gepty.py`, `pylibs/` with pywinpty, and a throwaway crossterm event-probe crate); not part of the repository.
- Pre-existing working tree item `?? .gev/` left untouched.

## Original prompt
