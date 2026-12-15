# C3.2 — Inline settings interface

- Agent: Ether
- Started: 2026-12-15T09:00:42+00:00
- Baseline: `cli-daemon-g1` at `62bab71` (C3.1 closure). C1, C2, C3.1 accepted and archived.

## Outcome

(to be filled at close)

- Outcome:
- What changed:
- How:
- Left over:

## Prompt (verbatim)

# C3.2 — Inline settings interface

Baseline: `cli-daemon-g1` at `62bab71`. C1, C2 and C3.1 accepted and archived.

## Checkpoint A — Compiler-warning cleanup

Address the following existing warnings observed in native Windows release builds:

- `ai/src/session.rs`: unused import `HostPromptKind`.
- `ai/src/manage.rs`: unnecessary mutable binding `take_step`.
- `cli/src/daemon.rs`: initial assignment to `send_error` never read.
- `cli/src/session_driver.rs`: unused method `session_id`.
- `tui/src/app/ai_panel.rs`: unused method `ai_dropdown_lines`.

Inspect actual usage, including conditional compilation and tests, before removing anything. Scope test-only helpers/imports appropriately.

Do not suppress warnings with broad allow attributes or compiler flags. Preserve behavior.

Keep this cleanup in a separate commit. Verify release-build diagnostics for both CLI and editor. Native Windows verification may be delegated to CI if unavailable locally.

## Checkpoint B — Source assessment

Inspect:

- C3.1 command registry and dispatch.
- Existing provider/model selectors.
- C1 profile resolution, frontend assignment, conversation binding and persistence.
- C2 capability management.
- Existing theme, compact-mode and other display preference operations.
- Existing keyboard shortcut definitions.
- The archived C3.1 standing presentation-based confirmation requirement.

Identify which settings already have supported mutation and persistence operations.

Record the implementation contracts and actual settings inventory before production changes. Do not invent configuration fields to fill out the interface.

## Checkpoint C — Command hierarchy

Extend the existing command registry with:

- `/settings`
- `/settings/ai/profile`
- `/settings/ai/provider`
- `/settings/ai/model`
- `/settings/ai/context`
- `/settings/ai/need`
- `/settings/ai/prompt`
- `/settings/ui/theme`
- `/settings/ui/compact`
- `/settings/keyboard`

Register only functional commands.

Preserve existing `/help`, `/model`, `/provider` and `/clear`.

Address C3.1's deferred registry-growth concerns:

- An explicitly highlighted suggestion must not lose to a different exact textual match on Enter.
- Malformed nested paths must not resolve or accidentally execute through discovery.
- Canonical paths and aliases must not collide or shadow one another unintentionally.

Retain deterministic search and strict execution. No fuzzy-search dependency.

## Checkpoint D — Inline settings interface

Use the existing AI panel and chat input.

`/settings` opens a lightweight settings view with three groups:

1. AI profile.
2. Appearance.
3. Keyboard shortcuts.

Interaction:

- Up/Down selects a setting.
- Left/Right changes a simple enum or boolean.
- Enter opens an existing selector or the appropriate editor.
- Esc returns to ordinary chat.
- Direct nested commands open or focus their corresponding setting.
- Display the current effective value and configuration scope.
- Provide immediate feedback on successful changes or persistence failures.

Keep the layout compact. Reuse existing UI conventions and rendering mechanisms.

No separate full-screen interface, BIOS menu, generic settings framework or replacement input component.

## Checkpoint E — Configuration ownership

### AI settings

Use the existing shared gev-ai profile and management operations.

Expose profile selection, provider, model, context policy, NEED and system prompt.

Preserve C1 and C2 contracts:

- Named profile edits affect only the intended profile.
- Shared provider definitions and credentials remain shared.
- CLI and editor profile assignments remain independent.
- Existing conversations retain their bound profile identity.
- Assignment changes take effect for the next conversation, not by silently rebinding the current one.
- Behavioral edits take effect on the next turn.
- Active turns retain their captured configuration.
- Failed persistence must not be represented as a successful saved change.
- The built-in default profile retains legacy semantics and does not acquire an implicit writable profile file.

Where existing operations do not support a particular mutation, document the limitation. Do not silently introduce a new configuration regime. In particular, default-profile NEED remains enabled under the accepted C2 contract.

Keep configuration mutation and validation in the existing shared layer. Do not add another TOML editing mechanism inside the editor.

### Appearance

Expose existing editor-owned preferences, initially theme and compact mode.

Reuse existing operations and persistence behavior.

Additional existing preferences may be included only if their semantics are straightforward and already supported.

Appearance changes must not modify AI profiles.

### Keyboard

Provide a searchable, read-only reference to actual existing shortcuts, including their interaction contexts.

Do not implement rebinding, key capture, conflict detection or new keybinding persistence. Those belong to C3.3.

## Checkpoint F — Interaction invariants

Preserve C3.1's accepted confirmation mechanism.

- One active keyboard-input owner.
- Clear entry and exit behavior for settings, selectors and chat.
- Immediate feedback visible in the active interface.
- No consequential operation authorized by an undisplayed confirmation.
- No predictive geometry-based authorization.
- No production bypass for test convenience.

Reuse existing confirmation and selector paths rather than duplicating them.

Do not reopen unrelated accepted C3.1 contracts.

## Checkpoint G — Verification

Prioritize tests of newly introduced behavior:

- Nested command discovery and deliberate selection.
- Settings navigation, changes and dismissal.
- Effective values and persistence across reopen/restart.
- Profile assignment versus existing conversation binding.
- Default versus named profile semantics.
- Next-turn capability and behavioral adoption.
- Persistence failure feedback.
- Existing selector reuse.
- Theme and compact-mode ownership.
- Accurate shortcut reference.
- Actual inline viewport rendering.
- Normal chat behavior outside settings mode.

Run the complete editor suite and relevant engine/CLI tests for warning cleanup or shared code changes.

Capture full test/build output and actual exit codes.

Submit cross-platform CI and stop at awaiting Hana's E1 evaluation.

## Scope exclusions

- No keyboard customization.
- No new appearance features.
- No generic settings framework.
- No new configuration store.
- No unrelated maintenance beyond the five warning sites.
- No new crate or dependency without a demonstrated requirement.
- No gevh integration.
- No CLI slash-command interface.
- No C4 implementation.
- No merge into main.

Use Flowork. Keep checkpoint commits coherent and independently reviewable. Proceed without an additional planning approval round unless the source assessment reveals a material conflict with the accepted configuration contracts.

## Checklist

- [x] A: warning cleanup, separate commit, release diagnostics for gev-cli + gev-editor
  - Where: the five sites listed in the Log (Checkpoint A)
  - Evidence: release builds ai/cli/tui all exit 0, zero warnings (full logs captured); Windows delegated to CI
- [ ] B: source assessment recorded (contracts + settings inventory) before production changes
- [ ] C: command hierarchy + deferred registry concerns (highlight-vs-exact, malformed nested, collisions)
- [ ] D: inline settings view in AI panel (3 groups, Up/Down, Left/Right, Enter, Esc, direct nested focus, effective value + scope, feedback)
- [ ] E: configuration ownership (shared gev-ai ops only; C1/C2 contracts; appearance editor-owned; keyboard read-only)
- [ ] F: interaction invariants (presentation-based confirmation preserved, one input owner)
- [ ] G: tests (new behavior prioritized), full editor suite + ai/cli tests, CI submitted, stop at awaiting Hana E1

## Log

### Checkpoint A — warning cleanup (done)

Inspected each site before editing:

- `ai/src/session.rs`: every `HostPromptKind` use in the file is fully
  qualified (`crate::context::HostPromptKind`); the import was dead.
  Removed it from the `super::context` import list.
- `ai/src/manage.rs`: the `take_step` closure only takes through a
  `RefCell`, so it never needed `mut`. Dropped `mut`.
- `cli/src/daemon.rs`: both `recheck` arms assign `send_error` before
  any read, so the `= None` initializer was never read. Changed to a
  deferred declaration (`let mut send_error;`) with a comment; behavior
  identical (the drive closure and the final match read it only after
  an arm assigned it).
- `cli/src/session_driver.rs`: `session_id()` had no caller anywhere
  (production or tests — grepped `.session_id()` across ai/cli/tui).
  Removed the method.
- `tui/src/app/ai_panel.rs`: `ai_dropdown_lines` is called only from
  `tui/src/app/tests.rs`; production rendering uses
  `ai_dropdown_lines_and_hits` directly. Scoped the wrapper
  `#[cfg(test)]`.

No `allow` attributes, no compiler flags. Verification (full output
captured to files, cargo's own exit codes): `cargo build --release`
for each package manifest — ai exit 0, cli exit 0, tui exit 0, zero
`warning` lines in all three logs (`/tmp/c32-a-{ai,cli,tui}.log`).
Native Windows release diagnostics are delegated to CI (Checkpoint G).
