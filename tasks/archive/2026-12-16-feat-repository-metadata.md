# L4.3c.1 — Repository Metadata and Editor Repository Bar

- Agent: Coder S
- Started: 2026-12-16T15:05:00+08:00
- Completed: 2026-12-16T15:40:00+08:00
- Baseline: `cli-daemon-g1` @ `a3a2d9a` (includes concurrent C3.3B
  shortcut-grid work, preserved).

## Report

- Outcome: done — implemented, locally verified, committed locally
  on `cli-daemon-g1`. Not pushed, not merged.
- What changed:
  - New `tui/src/repo.rs` (authoritative editor-side producer):
    resolves the repository relative to the opened document's own
    directory with the system `git` executable (`git -C <file's dir>`
    upward discovery; no new dependency; commands bounded by
    `GIT_TIMEOUT = 1500 ms`, `GIT_OPTIONAL_LOCKS=0`). Captures working
    directory, absolute repository root, repository directory name,
    branch, detached flag, full HEAD commit id, and the opened file's
    Git status. File state distinguishes tracked clean (`clean`),
    unstaged modification (`modified`), staged change (`staged`),
    simultaneous staged + unstaged (`staged_modified`), `untracked`,
    `ignored`, and `unavailable`, with `staged`/`unstaged` booleans and
    raw porcelain `index`/`worktree` chars preserved. Detached HEAD
    (`branch: null`, `detached: true`), unborn branch (`branch` name,
    `head: null`), files outside repositories and unavailable Git all
    resolve cleanly (`None` -> unavailable/null).
  - `tui/src/app/repository.rs` + `Model` fields: background worker
    collection (never Git on render or keystroke; never blocks input),
    request-triggered refresh on open/save/reload (and external-tick
    polling every 2 s), result generation guard, and additive recording
    updates when the applied metadata actually changes.
  - Dedicated single-row repository bar above the footer, independent
    of the AI panel; visible when metadata exists and the preference is
    on; `name · branch · short-head · status`, with a separate
    `unsaved buffer` segment when the editor buffer is dirty (distinct
    from the Git working-tree status). Narrow widths truncate the
    presentation only; full paths/commit id stay internal. Existing
    footer hints/position, folded-view rows and AI panel chrome are
    preserved.
  - Persistent Show/Hide setting `repo_bar` in `state.toml`
    (`ViewerState`/`PersistedState`/`StateOp::SetRepoBar`), default
    shown when metadata is available; exposed as the inline settings
    row `repository bar` (Appearance; on/off; scope `editor preference
    · state.toml`). Hiding recalculates `desired_height`,
    `content_height` and the draw layout so the row is reclaimed.
  - `ai/src/ailog.rs`: additive repository recording support
    (`recorded_repository`, `session_start` seeding from a
    `repository` field, `AiLogger::repository_update`); title
    `metadata_update` semantics untouched.
  - Native session-id display abbreviation changed to the last eight
    Unicode scalar values prefixed with `…` only when the id exceeds
    eight characters; full ids and generation unchanged.
  - Tests added in `tui/src/repo.rs`, `tui/src/app/tests.rs`,
    `ai/src/ailog.rs`; one existing settings-navigation count and the
    two existing first-8 abbreviation assertions updated for the
    required changes.
- How:
  - `Model::poll_repo_metadata` drains the worker result, applies it
    (emitting `repository_update` only on a real change), and starts
    the next collection when dirty or when the 2 s external tick is
    due. Explicit open/save/reload marks bypass the throttle.
    `Model::wait_for_repo_metadata` is a test-only bounded poll helper.
    The event loop calls `poll_repo_metadata` at the loop top and on
    poll timeout; `poll_wait` wakes at 20 ms while a worker is in
    flight. No Git command runs in render/key/render paths.
  - Bar layout sits between the content/AI-panel region and the footer;
    hiding or unavailable metadata removes the row from
    `desired_height`, `content_height` and `draw`.
- Recording contract for gevh:
  - Existing envelope unchanged: every event carries `ts` (RFC3339
    UTC), `session_id` (full native session id), `kind`.
  - `session_start` (editor host) now includes `repository`:
    - object when repository metadata is available at logger start;
    - `null` when unavailable (outside a repository, Git unavailable,
      or metadata not yet collected). Older logs/clients without the
      field treat it as unavailable.
  - New event kind `repository_update` (additive, separate from the
    title `metadata_update` event) with fields `{ "repository":
    <object|null> }` plus the normal `ts`/`session_id`/`kind`
    envelope. `null` explicitly represents unavailable metadata and
    transitions out of a repository. Emitted only when the recorded
    repository value changes; seeded from `session_start.repository`
    so a logger attached after collection does not duplicate it.
    Ordering is append-only in collection-application order; there is
    no turn ordering requirement, and metadata events never alter
    title semantics or native identity.
  - Repository object fields (all full values, never abbreviated):
    - `working_dir`: absolute process working directory string or
      `null` (path separators normalised to `/`).
    - `root`: absolute repository root string.
    - `name`: repository directory name string.
    - `branch`: current branch string, or `null` on detached HEAD.
    - `detached`: boolean (`true` on detached HEAD; unborn branch has
      `branch` set and `detached: false`).
    - `head`: full HEAD commit id string, or `null` on an unborn
      branch.
    - `file_status`: object:
      - `state`: `"clean"` (tracked, no staged/unstaged changes),
        `"modified"` (unstaged modification), `"staged"` (staged only),
        `"staged_modified"` (simultaneous staged and unstaged),
        `"untracked"`, `"ignored"`, or `"unavailable"`.
      - `staged`: boolean; `unstaged`: boolean.
      - `index`: raw porcelain index char string or `null`;
        `worktree`: raw porcelain work-tree char string or `null`.
    - No diffs, file contents, remote URLs or credentials are recorded.
  - Example initial event:
    `{"ts":"...","session_id":"<native>","kind":"session_start",...,
    "repository":{"working_dir":"C:/repo","root":"C:/repo",
    "name":"repo","branch":"main","detached":false,
    "head":"<40-hex>","file_status":{"state":"clean",
    "staged":false,"unstaged":false,"index":null,"worktree":null}}}`
    followed on change only by
    `{"ts":"...","session_id":"<native>","kind":"repository_update",
    "repository":{...}}`, and on leaving a repository by
    `{"...","kind":"repository_update","repository":null}`.
  - Native session-id abbreviation for editor display: if
    `id.chars().count() > 8`, `…` (U+2026) followed by the last 8
    Unicode scalar values; shorter/equal ids unchanged. Presentation
    only; full id remains in the log/session.
- Setting name: `repo_bar` in `state.toml` (boolean; absent defaults to
  shown when repository metadata is available; hidden row is
  reclaimed). Exposed in the inline settings view as `repository bar`
  under Appearance.
- Refresh behavior: triggered on model open (lazy initial dirty mark),
  successful `save_edit`/`save_create`, `reload_from_disk`, and a
  throttled 2 s external-change poll; collection runs on a worker
  thread with a 1.5 s per-command bound; no redundant recording event
  when collected values are unchanged; unavailable metadata never
  blocks editing.
- Implementation locations: `tui/src/repo.rs`;
  `tui/src/app/repository.rs`; `tui/src/app.rs` (Model fields, layout
  height/width, poll wait); `tui/src/app/render.rs` (bar row);
  `tui/src/app/terminal.rs` (event-loop polling);
  `tui/src/app/edit_session.rs` (dirty marks on save/reload);
  `tui/src/app/prefs.rs` (attach/persist/known state);
  `tui/src/state.rs` (`repo_bar`, `SetRepoBar`);
  `tui/src/app/ai_panel.rs` (`session_start.repository`, settings row,
  new `short_session_id`); `ai/src/ailog.rs`
  (`recorded_repository`, `session_start` seeding,
  `repository_update`); `tui/src/lib.rs` (`pub mod repo`).
- Verification:
  - `cd tui && cargo test --lib` — 717 passed, 0 failed (includes 5
    new `repo::tests`, 7 new `l4c1_*` focused tests, and all existing
    regressions including C3.3A/C3.3B).
  - `cd tui && cargo test --test golden --test state_cli` — 4 passed,
    0 failed.
  - `cd ai && cargo test --lib` — 327 passed, 0 failed (includes new
    `repository_update_is_additive_seeded_and_deduplicated`).
  - `cd ai && cargo test --test ai_session` — 16 passed, 0 failed.
  - `cd cli && cargo test --test cli_ask log` — 3 passed, 0 failed.
  - `git diff --check` clean.
- Left over: nothing failed or unverified. Limitations/decisions
  recorded: repository refresh is an editor-side producer only (no
  daemon IPC or gevh changes); external detection is polling-based
  every 2 s rather than filesystem watching; `branch` is `null` on
  detached HEAD while presentation renders `detached`; unborn branch
  shows `no commit` in the bar; ignored files have their own `ignored`
  status (beyond the requested states); document switching is not an
  editor feature in this milestone, so open/save/reload cover refresh
  triggers.

## Original prompt (verbatim)

# L4.3c.1 — Repository Metadata and Editor Repository Bar

Repository: gev

Branch: `cli-daemon-g1`

Previous milestone: L4.3b.1, `1a76c77`

Follow the current AGENTS.md. Implement against current HEAD and preserve concurrent C3.3 development.

## Objective

Establish authoritative repository metadata at the source for future consumption by gevh, and provide a dedicated repository information bar in the gev editor.

## 1. Repository metadata

Obtain Git metadata for the currently opened document.

Capture:

- Working directory.
- Repository root.
- Repository directory name.
- Current branch.
- Full HEAD commit ID.
- Opened file's Git status.

Resolve the repository relative to the opened file, not merely the process working directory.

Distinguish tracked clean, unstaged modifications, staged changes, untracked files and unavailable status. Preserve simultaneous staged and unstaged states.

Handle detached HEAD, unborn branches, files outside repositories and unavailable Git gracefully.

Use the existing system Git executable unless an appropriate mechanism already exists. Do not introduce a new dependency without permission.

Keep repository metadata separate from conversation title and native session identity.

## 2. Dedicated editor repository bar

Add a compact, dedicated single-row repository bar to the editor, independent of the AI panel.

Display:

- Short repository directory name.
- Git branch.
- Abbreviated HEAD commit ID.
- Opened file's Git status.

Example:

`gev · cli-daemon-g1 · 1a76c77 · Modified`

Distinguish unsaved editor-buffer changes from Git working-tree changes.

The repository bar must remain visible when the AI panel is closed.

Add a persistent Show/Hide setting using the existing editor settings mechanism. Default to shown when repository information is available. Hiding the bar must reclaim its row.

Preserve the existing folded-view information, AI model information, keybindings and other status controls.

Handle narrow terminal widths gracefully. Retain full metadata internally.

## 3. Metadata freshness

Refresh repository information when opening or switching documents, saving, reloading, and when external repository changes are detected.

Use bounded, throttled refreshes as necessary to detect changes made by agents or other terminal processes.

Do not execute Git commands on every render or keystroke. Avoid blocking interactive input while collecting metadata.

Unavailable or failed metadata queries must not prevent normal editing.

## 4. Recording contract

Expose repository metadata through the existing append-only research recording mechanism.

Include current repository metadata in session_start when available.

Use a separate additive repository metadata update event when recorded values change. Do not overload the existing title metadata event or alter title semantics.

Record full paths and commit IDs rather than abbreviated presentation values.

Explicitly represent unavailable metadata and transitions out of a repository.

Preserve optional logging, native session identity, credential redaction and existing recording behavior.

Do not record Git diffs, file contents, remote URLs or credentials as part of repository metadata.

This milestone establishes the editor-side metadata producer. Do not introduce daemon IPC or broaden unrelated CLI interfaces.

Document exact fields, event format, null semantics and update ordering in the task report for gevh integration.

## 5. Session ID presentation adjustment

Change the native session ID abbreviation to the last eight Unicode scalar values, prefixed with `…` when the full ID exceeds eight characters.

Keep shorter IDs unchanged.

This is presentation-only. Do not change ID generation, full native IDs or recording identity.

The gevh consumer will adopt the same abbreviation in L4.3c.2.

## 6. Verification

Add focused tests for:

- Repository resolution relative to the opened file.
- Clean, modified, staged and untracked file states.
- Simultaneous staged and unstaged changes.
- Detached HEAD, unavailable Git and non-repository files.
- Metadata refresh after relevant changes.
- Initial recording metadata and subsequent updates.
- No redundant metadata events.
- Repository bar visibility without the AI panel.
- Persistent visibility setting and reclaimed layout space.
- Narrow-width rendering.
- Updated native ID abbreviation.

Use temporary local Git repositories for deterministic tests.

Run relevant regression tests and report the exact recording contract, setting name, refresh behavior and any unresolved limitations.

## Constraints

Only update the task record by default.

Do not read or modify PLAN.md. Do not modify MAP.md, README.md or other existing documentation.

No changes to gevh, daemon protocol, session identity generation, title semantics, unrelated editor features or C3.3 implementation.

Commit locally according to AGENTS.md. Do not push.

Stop after reporting.

## Requirements checklist

- [x] Repository metadata claimed from the currently opened document, resolved relative to the opened file; working dir, root, name, branch, full HEAD, file status; clean/modified/staged/staged+unstaged/untracked/unavailable; detached/unborn/outside-repo/unavailable-Git graceful; existing system Git only, no new dependency; separate from title/native identity.
- [x] Dedicated single-row repository bar independent of AI panel, visible with panel closed; displays name/branch/short HEAD/status; unsaved buffer distinguished from Git changes; persistent Show/Hide setting (`repo_bar`) default shown when available and row reclaimed when hidden; existing footer/fold/AI/keybinding controls preserved; narrow width truncation only, full metadata retained.
- [x] Throttled bounded background refresh on open/save/reload/external tick; no Git in render/keystroke; input never blocked; unavailable metadata does not block editing.
- [x] Recording: `session_start.repository` current value or null; additive `repository_update` event on change only; separate from title `metadata_update`; full paths/commit ids; explicit unavailable/out-of-repo null; optional logging/redaction/native identity preserved; no diffs/contents/URLs/credentials; contract documented above.
- [x] Native session ID abbreviation = last 8 Unicode scalar values prefixed with `…` only when longer; shorter unchanged; presentation-only.
- [x] Focused tests added for every listed area using temporary Git repos; regressions run and pass; exact recording contract, setting name and refresh behavior documented above.
- [x] Task record only; no PLAN/MAP/README/doc changes; no gevh/daemon/session-generation/title/C3.3 changes.
