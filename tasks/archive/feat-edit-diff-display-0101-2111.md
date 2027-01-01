Agent: Pi
Start time: 2027-01-01T21:10:54+08:00
End time: 2027-01-01T21:22:33+08:00

- Outcome: `edit_diff` profile setting and inline direct-edit diff rendering are implemented and verified on native Windows. Branch `feat/edit-native-cli` stays local at the implementation commit plus this closing commit; working tree clean.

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

Native Windows MSVC named suites, each run once against commit `ae39466`:

- `cargo test --manifest-path ai/Cargo.toml --lib`: 813 passed, 0 failed (includes the new `edit_diff_setting_resolves_default_override_and_validation`).
- `cargo test --manifest-path cli/Cargo.toml --bin gev`: 332 passed, 3 ignored (existing harness ignores), 0 failed (includes the three new `embedded::live::tests::direct_edit_diff_*` tests).
- `cargo test --manifest-path ai/Cargo.toml --test ai_client`: 13 passed, 0 failed.
- `cargo test --manifest-path ai/Cargo.toml --test ai_native_wire`: 26 passed, 0 failed.
- `cargo test --manifest-path tui/Cargo.toml --lib`: 716 passed, 0 failed.
- `cargo check --manifest-path ai/Cargo.toml --all-targets`, `cargo check --manifest-path cli/Cargo.toml --all-targets` and `git diff --check` passed before commit.

Example terminal output (plain non-TTY/`NO_COLOR` text; ANSI live renderer bolds the hunk header and colours `-` lines red and `+` lines green):

Summary (default), sample direct edit:

```text
Direct edit
  modified src/lib.rs · +2 −1
  @@ -1,3 +1,4 @@
```

Full, same sample:

```text
Direct edit
  modified src/lib.rs · +2 −1
  @@ -1,3 +1,4 @@
   fn main() {
  -    old();
  +    new();
  +    more();
   }
```

Redacted or oversized/no-scrub diffs show the row plus `diff omitted · <reason>` (secret content redacted / exceeds 1 MiB cap / cannot scrub secrets safely), never raw content. Full diffs cap at 120 rendered lines and add a truncation note. No new dependency or large-feature release-size baseline was required.

## Left over

No task-owned scratch remains. Full-matrix CI and live-provider smoke were not run. cli integration suites were not rerun because this change touched no cli integration test targets; the ai integration targets whose fixtures construct `AiConfig` were covered. Final working tree is clean after the closing commit.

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
