Agent: gev agent
Start time: 2027-01-02 15:47 +0800
End time: 2027-01-02 16:16 +0800

- Outcome: done — multiline paste on Windows now inserts newlines into the buffer without submitting. The Windows prompt input path leaves raw-mode key records behind: it enables `ENABLE_VIRTUAL_TERMINAL_INPUT`, requests win32-input-mode (`ESC[?9001h`), reads console input records and decodes the VT/win32-input byte stream itself (including `ESC[200~ … ESC[201~` bracketed paste); keys keep working, including Shift+Enter distinctness via win32-input-mode. Pushed to `feat/longer-line-editor`, not merged. Physical Windows Terminal paste remains for Jojo's manual check.

## Requirements checklist

- [x] Fix bracketed paste of multiline text on Windows in the line editor (`feat/longer-line-editor` @ `e2d30a3`): pasting multiline text inserts newlines into the buffer without submitting
- [x] Approach 1 taken: `ENABLE_VIRTUAL_TERMINAL_INPUT` enabled on the console input handle while the prompt is active (full mode saved/restored via `SetConsoleMode`, as `RawPrompt` already did), DECSET 2004 stays enabled, and the incoming VT byte stream is parsed for `ESC[200~ … ESC[201~` and fed as `Action::Paste`
- [x] Keys keep working: Shift+Enter still inserts a newline from a win32-input-mode record, plain Enter still submits; both encodings handled (legacy VT sequences/control bytes and win32-input-mode `ESC[Vk;Sc;Uc;Kd;Cs;Rc_` records), both covered by parser tests and the ConPTY smoke
- [x] Approach 2 (paste-burst heuristic) not needed and not implemented
- [x] Unit tests for the new parser (`VtInput`)
- [x] ConPTY harness driving the real binary with WT-faithful input (win32-input-mode key records for paste content, wrapped in the `ESC[200~ … ESC[201~` markers the console asks for) and with raw-text paste; input forms reported below
- [x] Git Bash/mintty fallback behaviour unchanged (piped stdin and stderr-redirect checks pass with isolated config)
- [x] Smoke runs used isolated config (`GEV_CONFIG_DIR` under scratch), `GEV_AI_LOG_DIR` (private dir, removed after), `GEV_TMP_DIR`, `HOME`/`USERPROFILE` and a local 127.0.0.1 stub provider; `--no-sfx` was never used (`sfx = "off"` in the isolated ai.toml only)
- [x] Report tip sha, approach and why, tests, harness input form, unverified items; pushed to the same branch, not merged

## What changed

- `cli/src/line_editor.rs` only (no other production file, no manifest change):
  - New `InputEvent` (`Key`, `Paste`, `Resize`) as the platform-neutral input item.
  - New pure byte decoder `VtInput`: decodes legacy VT sequences (arrows/Home/End/Delete/PgUp/PgDn, `ESC O` forms, xterm modifier params, `ESC + key` chords, `ESC CR` Alt+Enter, control bytes), win32-input-mode key records (`ESC[Vk;Sc;Uc;Kd;Cs;Rc_`, press/release/repeat, control-key state bits), UTF-8 text, and `ESC[200~ … ESC[201~` bracketed paste (raw text or win32 key records inside the markers); buffers partial sequences across reads; ignores terminal replies (DA/status/focus); `lone_escape`/`flush_escape` resolve the Esc-vs-Alt-chord ambiguity.
  - `RawPrompt::enter` on Windows additionally sets `ENABLE_VIRTUAL_TERMINAL_INPUT` on the saved console input handle (rolls back and returns `None` if the console refuses, before anything is drawn) and writes `ESC[?9001h` (win32-input-mode) beside `EnableBracketedPaste`; `restore` writes `ESC[?9001l` and restores the complete saved console mode. On Unix nothing changed.
  - Platform `Source`: on Unix, crossterm's event reader as before; on Windows, `WaitForSingleObject` + `ReadConsoleInputW` (draining every queued record, handling `WINDOW_BUFFER_SIZE_EVENT` as resize, reassembling UTF-16 surrogate pairs, feeding UTF-8 bytes into `VtInput`), with decoded-but-unprocessed events carried to the next prompt (`carried()`), so type-ahead is not lost.
  - Editing loop now consumes `InputEvent` from `Source`; apply/submit/interrupt/EOF logic unchanged.
  - 8 new parser tests (`vt_input_decodes_win32_key_records`, `vt_input_win32_records_map_to_editor_actions`, `vt_input_decodes_legacy_sequences`, `vt_input_decodes_bracketed_paste_text`, `vt_input_paste_handles_win32_records_inside_markers`, `vt_input_buffers_split_sequences`, `vt_input_lone_escape_flushes_to_esc_key`, `vt_input_ignores_unknown_sequences`).

## How

Verified root cause first with a scratch crossterm probe and a ConPTY probe: crossterm 0.29's Windows reader only consumes `INPUT_RECORD`s and never emits `Event::Paste` (only the Unix parser handles `ESC[200~`), so enabling bracketed paste alone does nothing on that path; a paste there arrives as key events whose newline is an Enter.

Approach 1 was implemented on Windows with the following measured console behaviour (ConPTY probe):
- With `ENABLE_VIRTUAL_TERMINAL_INPUT` **and** `ESC[?9001h` written to output, the Windows Terminal side (win32-input-mode) records reach the client verbatim: `ESC[13;28;13;1;16;1_` for Shift+Enter, `ESC[74;36;10;1;8;1_` for Ctrl+J, etc. — modifier distinctness (Shift+Enter) is preserved.
- Without `?9001h`, conhost re-serialised keys to legacy VT (`\r` for Shift+Enter), losing the modifier — hence the explicit win32-input-mode request.
- Bracketed paste arrives as `ESC[200~` + text + `ESC[201~`; conhost converts control characters inside the paste into win32 key records (LF → Ctrl+Enter record with `Uc=0x0A`, CR → Enter record with `Uc=0x0D`, with modifier press/release records around them), so the decoder treats Enter records inside a paste as newline text and ignores modifier-only records; CR+LF normalises to one newline via the existing `sanitize_paste`.
- In VT input mode the console input records are `KEY_EVENT` records carrying one VT stream character each (UTF-16, `vk=0`) plus `WINDOW_BUFFER_SIZE_EVENT` resize records. A blocking `ReadFile` on the handle was tried first and rejected: a resize queues a non-key record that signals `WaitForSingleObject` while `ReadFile` in VT mode then blocks waiting for VT bytes (the editor stalled until the next key). `ReadConsoleInputW` returns the queued records (and the resize record) immediately, so the driver waits with a 100 ms timeout, drains all queued records via `PeekConsoleInputW`/`ReadConsoleInputW`, turns `WINDOW_BUFFER_SIZE_EVENT` into `InputEvent::Resize`, and keeps the 100 ms size check as a fallback.
- Draining the whole queued burst is also what fixes a leak found in the smoke: one key press spans several records (a win32 press and release sequence is ~37 character records for Enter), and a single capped read left the release tail in the console queue where the next prompt rendered it as text (`> 1_`). Any decoded events beyond the one that submitted are now carried to the next prompt instead of being dropped.

Unix path unchanged: crossterm's reader already reports `Event::Paste`, so `Source` just maps `Event::{Key, Paste, Resize}` to `InputEvent`.

## Verification

- `cargo test --manifest-path cli/Cargo.toml --bin gev line_editor::` — 29 passed, 0 failed (21 existing + 8 new parser tests; the editor tests are unchanged).
- `cargo test --manifest-path cli/Cargo.toml --bin gev` — 363 passed, 3 ignored, 0 failed.
- `cargo check --manifest-path cli/Cargo.toml --all-targets` — clean.
- `cargo clippy --manifest-path cli/Cargo.toml --all-targets` — exits 101 only on the pre-existing `clippy::never_loop` deny in untouched `cli/src/daemon.rs:2816`; no diagnostics in `line_editor.rs`.
- `rustfmt --edition 2021 --check cli/src/line_editor.rs` — clean.
- Cross-target check `cargo check --target x86_64-unknown-linux-gnu --all-targets` — could not run: a dependency's build script needs `x86_64-linux-gnu-gcc`, which is not installed here (the Unix `Source` arm and the `#[cfg(not(windows))]` paths were reviewed by eye only; the cross-platform decoder is compiled and tested on Windows).
- Smoke (`../scratch/gev/longer-line-editor-fix/smoke2.py`, pywinpty 3.1.2 ConPTY = Windows Terminal's engine, isolated dirs + local HTTP stub provider `STUB-OK`, all passed):
  - `editor`: prompt, typing, legacy VT `ESC[D` left twice, mid-line insert, Home/End, Ctrl+A/E, Backspace, Home+Delete, Ctrl+U, Alt+B/Alt+F, Ctrl+W, Shift+Enter newline, Ctrl+J newline, Alt+Enter newline, Up column keeping, Ctrl+C clear (stays), Ctrl+C on empty exits 0.
  - `paste_records` (WT-faithful): `ESC[200~` + win32-input-mode key records for `line1`, a win32 Enter record (VK 0x0D, Uc 0x0D), win32 records for `line2`, `ESC[201~` → two buffer lines, no turn, no stub request; Ctrl+C clears; Ctrl+C exits 0.
  - `paste_text`: `ESC[200~line1\nline2 ESC[201~` (conhost turns the LF into a win32 Ctrl+Enter record) → two buffer lines, no submit; `ESC[200~aa\r\nbb ESC[201~` → one newline; Ctrl+C exit 0.
  - `submit`: pasted `first`/`second` (win32 records inside the markers), Enter submitted exactly one turn (one stub request, one `turn_start` with `question == "first\nsecond"` in the isolated session `events.jsonl`, `STUB-OK` rendered, prompt returned, Ctrl+C exits 0).
  - `eof`: Ctrl+D (win32 record) on empty exits 0.
  - `resize`: 12 CJK characters at 80 columns (cursor col 26); resize to 20 columns redrew `> 中文中文中文中文中` / `文中文`; resize to 40 redrew one unwrapped row; Ctrl+C exit 0.
- Fallback checks (`../scratch/gev/longer-line-editor-fix/fallback.py`, isolated env, all passed): one-shot ask records a session in the isolated logs dir; `printf '' | gev session resume <id>` exits 0 with the plain `> ` prompt and no escape bytes; `gev --longer` with stdin a ConPTY terminal and stderr redirected to a file writes the plain `> ` prompt (no ANSI) to the file and `STUB-OK` to stdout.
- Harness input form detail: keys are delivered as win32-input-mode records (`ESC[Vk;Sc;Uc;Kd;Cs;Rc_` with press and release) for chords and as legacy VT sequences (`ESC[D`) or raw text for plain typing; paste is delivered both as win32 key records wrapped in `ESC[200~ … ESC[201~` (`paste_records`, the form a win32-input-mode terminal would produce for content) and as raw text inside the markers (`paste_text`, the form that reaches a VT-input console where conhost converts the control characters to win32 records). Both forms arrive at the app as the raw console VT/win32 record stream in VT input mode.

## Left over

- Jojo's physical Windows Terminal paste test is still the gate: paste multiline text, confirm no submit, Enter submits one turn, Shift+Enter still inserts a newline (win32-input-mode was verified via records in the ConPTY harness, not physical keys).
- Git Bash/mintty physical run: unchanged fallback was verified through the piped-stdin and stderr-redirect checks (mintty has no Windows console handle, so `GetConsoleMode` fails and the plain path runs); no physical mintty run was performed.
- A cross-target (Linux) compile was not verified locally: the cross build stops in a dependency's build script (`x86_64-linux-gnu-gcc` missing); the `cfg(not(windows))` source arm is a thin map over crossterm's reader and was reviewed manually. Linux CI/suite is handled separately per the brief.
- Private recording roots require a user-private ACL: the smoke's session log dir had to be a fresh private directory (`~/.gev`-inherited ACL, removed after the run); `GEV_AI_LOG_DIR` pointing at an ordinary scratch directory makes the CLI decline to record ("the private research log could not be created"). This is pre-existing behaviour, untouched.
- Scratch retained at `../scratch/gev/longer-line-editor-fix/` (`smoke2.py`, `fallback.py`, `gepty.py`, `env/` isolated config/tmp) plus the earlier `../scratch/gev/longer-line-editor/` (probe crate, `pylibs/`); none is part of the repository.
- Pre-existing untracked `.gev/` in the repository root left untouched.

## Original prompt
