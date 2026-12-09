# Current development checkpoint

**Branch** · `development/a8j`. Last accepted checkpoint: **A8j.3a** (`fc34f54`). This commit completes **A8j.3b** for acceptance. The active specification is [A8J.md](extensions/A8J.md). The unrelated root `build.rs` edit remains outside the checkpoint commits.

## Completed

- Manifest dispatch, aliases and explicit inheritance grants are in place. The editor uses the generic launcher, with direct editor invocation and independent `rrg` behavior preserved.
- `gev ext install <directory> [--inherit-env]` validates and privately stages a local package, then publishes the payload and any approved grant atomically without replacing an existing ID.
- `gev ext remove <id>` resolves the validated directory even if its manifest is damaged. It renames the registration into private `.remove-…` staging and then cleans up that directory. A failed rename leaves the registration in place. A cleanup error reports the staging location and the successful unregistration. Data, aliases and other configuration stay in place.

## Active work

**A8j.3c** is the next bounded assignment after acceptance. It covers listing, help, diagnostics and migration documentation. A8j.3d owns the independent end-to-end smoke test and full regression gate.

## Source and verification

- `cli/src/extensions.rs` owns `run`, `resolve_registry`, `registration_path`, `Manifest::read`, `Manifest::parse`, and `dispatch_at`. Dispatch takes the registry lock before resolving the installation, holds it through native `spawn`, and drops it before waiting. The alias and editor routes use the same dispatch path.
- `cli/src/extensions/install.rs` owns `registry_path`, `registry_lock`, `Staging`, `unregister` and `cleanup_removed`. The stable sidecar is `extensions/.registry.lock`. Removal locks through the rename and cleans up after releasing the lock. The registry assumes a user-controlled configuration hierarchy. Interrupted or failed cleanup can leave a staging directory under an invalid ID prefix.
- From `cli/`, `cargo test --locked --offline --test cli_delegate --quiet` passed 20 tests on Windows and 22 in Debian WSL. On Windows, `cargo test --locked --offline --bin gev extension_remove_reports_cleanup_failure_after_unregistration --quiet` passed the locked-file cleanup test. The running-child test uses a stdout ready message and a stdin release byte. It verifies Linux removal while the child runs and Windows failure with a deny-delete handle, followed by a successful retry. Use test-only runners to clear both cases of `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY`. Leave them set for Git and downloads. The Windows runs used native filesystem permissions outside the sandbox.

## Next action and open checks

First add `gev ext list` in `extensions.rs::run`. Reuse the checked registry path, stable lock and manifest validator. Retain the validated package version for display and enumerate valid ID entries in sorted order, including diagnostics for damaged entries. Exclude the lock sidecar and staging names. An absent registry should produce an empty list. Then complete help and migration documentation against the specification. Full lifecycle verification remains pending for A8j.3d.
