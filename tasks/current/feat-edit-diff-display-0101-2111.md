Agent: Pi
Start time: 2027-01-01T21:10:54+08:00
End time:

- Outcome:

## Requirements checklist

- [x] Add `edit_diff` profile setting (`off` | `summary` | `full`, default `summary`) through the shared registry/store, config list/set and config page.
- [x] Carry A3 direct-edit evidence (unified hunks, counts, omission/redaction status) to the CLI live display without re-reading the file or worktree; leave shell-observed rows unchanged.
- [x] Render inline direct-edit diffs in the shared plain/live renderer respecting `--quiet`, `NO_COLOR`, non-TTY and truncation bounds; show omission reason instead of anything unscubbed.
- [x] Verify setting resolution default/override, full hunks, off row only and omitted-diff reason in Windows-native named suites.

## What changed

- Added the profile-scope `edit_diff` setting (`off`, `summary`, `full`; default `summary`) with typed `EditDiff` resolution, profile parse/render/capture/edit/reset, shared registry defaults/state, and display options for `config list`, `config set`, and the interactive config page.
- Direct-edit A3 evidence now prepares a scrubbed unified-diff preview (or a content-free redacted/size/unsafe omission variant) and carries it on the direct-edit `FileChanges` outcome. Shell-observed outcomes carry none and render unchanged.
- The shared CLI plain/live renderer draws direct-edit hunk headers in `summary` and bounded coloured unified hunks in `full`; `off` keeps the existing row only. `--quiet` omits display, `NO_COLOR`/non-TTY use the plain path, and redacted/omitted diffs show only the row plus reason.

## How

- Reused `AppliedEdit::evidence` unified hunks and counts; the session scrubs the preview through the existing registered-secret scrubbing and 1 MiB ceiling, withholding the whole diff on any redaction so no raw content reaches an outcome.
- Rendering stays in `TurnDisplay::file_rows` on the path shared by plain output and `LiveRenderer`; full diffs cap at 120 rendered lines and append a truncation note.
- Added focused tests for setting default/override/validation/resolution, full coloured/plain hunk rendering, off row-only rendering, and redacted/omitted reason rendering.

## Verification

## Left over

## Original prompt

Follow Flowork. Branch feat/edit-native-cli at cdc68b5 (A3 ACCEPT). Add inline diff rendering for direct edits in CLI live display, as a profile setting.

Setting: `edit_diff` in profile, values off | summary | full, default summary.
- off: current Direct edit row only.
- summary: row + hunk headers with +/- counts per file.
- full: row + unified diff hunks inline, coloured +/- lines, bounded (cap lines shown, note truncation).
Wire through shared settings registry/store so it appears in config list/set and config page like other profile settings. Default applies when profile omits it.

Data source: A3 direct-edit evidence (before/after, unified hunks, added/removed counts). Do not re-read file or recompute from worktree. Shell-observed changes unchanged — no diff for those.

Display: same live renderer path as shell rows and Direct edit row; respect --quiet, NO_COLOR, non-TTY (plain, no colour codes). Redacted/omitted diff (secret scrubbing, 1 MiB cap) shows row + omission reason, never raw content.

Tests: only necessary — setting resolution default/override, full renders hunks, off renders row only, omitted diff shows reason. Windows-native named suites once, no WSL/Linux. Cover every test target you touch.

Report: commits, files, test counts per suite, example terminal output for summary and full.
