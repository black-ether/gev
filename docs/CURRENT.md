# Current development checkpoint

**Branch** · `development/a8j`. Last accepted checkpoint: **A8j.3b** (`27259bd`). This commit completes **A8j.3c** for acceptance. The active specification is [A8J.md](extensions/A8J.md). The unrelated root `build.rs` edit remains outside the checkpoint commits.

## Completed

- Manifest dispatch, aliases and explicit inheritance grants are in place. The editor uses the generic launcher, with direct editor invocation and independent `rrg` behavior preserved.
- `gev ext install <directory> [--inherit-env]` validates and privately stages a local package, then publishes the payload and any approved grant atomically without replacing an existing ID.
- `gev ext remove <id>` resolves the validated directory even if its manifest is damaged. It renames the registration into private `.remove-…` staging and then cleans up that directory. A failed rename leaves the registration in place. A cleanup error reports the staging location and the successful unregistration. Data, aliases and other configuration stay in place.
- `gev ext list` prints every valid-ID registration in ID order, one line per entry on stdout: the ID, the manifest's package version and contract, the declared commands, and launchability. Launchability reuses the exact manifest validation and pre-spawn checks dispatch performs; a damaged registration prints its diagnostic collapsed to its line and the listing still returns 0. Only a registry that cannot be enumerated returns 1. An absent registry is an empty list and creates nothing; the lock sidecar and `.install-…` / `.remove-…` staging names never appear. Listing never spawns a child and never creates a data directory.
- Public help is complete: `gev ext --help` lists all four lifecycle forms, bare or malformed `gev ext` forms return 2 with that usage, and the top-level `gev --help` points at `gev ext --help` within its existing line budget.
- The user-facing lifecycle, diagnostics and migration documentation lives in [docs/extensions/README.md](extensions/README.md): registry layout, install/list/run/remove, reading each `list` diagnostic, the environment-inheritance trust policy, what removal preserves, and the step-by-step migration of the editor from sibling discovery to a registration. README and `docs/ARCHITECTURE.md` (§6.5) link and summarise it.

## Active work

**A8j.3d** is the next bounded assignment after acceptance. It owns the independent end-to-end smoke test and full regression gate. Do not begin it in this checkpoint.

## Source and verification

- `cli/src/extensions.rs` owns `run`, `resolve_registry`, `registration_path`, `Manifest::read`, `Manifest::parse`, `load_manifest`, `launch_check`, `list` and `dispatch_at`. `load_manifest` and `launch_check` are the single validation path shared by dispatch and `list`, so a listing can never disagree with a launch about the same package. Dispatch takes the registry lock before resolving the installation, holds it through native `spawn`, and drops it before waiting; `list` holds the same lock only while enumerating. The alias and editor routes use the same dispatch path.
- `cli/src/extensions/install.rs` owns `registry_path`, `registry_lock`, `Staging`, `unregister` and `cleanup_removed`. The stable sidecar is `extensions/.registry.lock`. Removal locks through the rename and cleans up after releasing the lock. The registry assumes a user-controlled configuration hierarchy. Interrupted or failed cleanup can leave a staging directory under an invalid ID prefix.
- The manifest now retains the validated `version` and `contract` fields for display; validation itself is unchanged.
- From `cli/`, `cargo test --locked --offline --all` passed on Linux: 88 unit tests in the `gev` binary plus 75 integration tests (`cli_ask` 11, `cli_command` 13, `cli_delegate` 27, `cli_model` 4, `cli_pipes` 17, `cli_setup` 3) — 163 in total, decomposed per the standing rule. The five new `cli_delegate` tests cover the empty/absent registry, healthy and broken entries in ID order with staging and lock exclusion, the unenumerable-registry failure, the held-lock refusal, and the complete `ext` help surface with malformed forms. The `gev-cli` dependency-boundary check (no `rrg`, editor, ratatui, syntect or tree-sitter crates in the resolved closure) passes. A manual smoke against a staged registry showed a broken entry's collapsed one-line diagnostic and a healthy entry's full line, exit 0.
- One intermittent failure was observed in this sandbox only: a process-spawn `Text file busy` (ETXTBSY) error in a `cli_delegate` test under full parallel load, passing on re-run — the transient spawn flake already recorded in `docs/HANDOFF.md`, never seen on CI. Windows verification of A8j.3c is still pending; it is Jojo's gate, as with earlier checkpoints.

## Next action and open checks

A8j.3d: install, list, invoke and remove an independently built package using the same `gev` binary under an isolated home with no AI provider, verify AI and standalone `rrg` after removal, and run the full cross-platform regression gate.
