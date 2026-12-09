# Current development checkpoint

**Branch** · `development/a8j`. Last accepted checkpoint: **A8j.2** (`5836b33`), following A8j.1 (`364612e`). This commit completes **A8j.3a** for acceptance. The active specification is [A8J.md](extensions/A8J.md). The unrelated root `build.rs` edit predates these checkpoints and remains outside them.

## Completed

- A8j.1 established the manifest, user aliases, native dispatch and explicit inheritance grants. A8j.2 migrated `gev open` and `gev new` to the generic launcher and verified parity with direct editor invocation. Standalone `rrg` and plain-document fallback remain available.
- A8j.3a added `gev ext install <directory> [--inherit-env]`. It validates the source manifest, opens and copies only declared files, checks the staged executable for the current target, and publishes the complete installation with a same-filesystem no-replace rename. Files and the optional grant become visible together. The grant lives beside `package/` and derives from the explicit flag.

## Active work

**A8j.3b** is the next bounded assignment after acceptance. Implement local removal and synchronize it with extension launch. A8j.3c adds listing, help and documentation. A8j.3d owns the independent lifecycle smoke test and the full regression gate.

## Source and verification

- `cli/src/extensions/install.rs` owns `run`, `registry_lock`, `Staging`, and native filesystem operations. The stable sidecar is `extensions/.registry.lock`. `gev_ai::persist::acquire_open_lock_guard` reuses the existing bounded OS lock on the verified handle. Keep the sidecar in place so concurrent callers lock the same file. The installer holds the guard from the vacancy check through publication or cleanup. The lock assumes an account-controlled registry.
- `cli/src/extensions.rs` owns `Manifest::parse`, `validate_package_paths`, `check_file_type`, `dispatch_at` and `launch`. Launch currently waits inside `launch`, and launch synchronization is deferred to A8j.3b.
- A8j.3a passed the `cli_delegate` integration suite on Windows (16 tests) and Debian WSL (18 tests). Coverage includes duplicate and concurrent installers, held locks, invalid packages, failed staging and explicit grants. A Windows smoke test checked actual source and registry junction rejection and the installed directory's protected DACL. Proxy variables were cleared only for test processes. A8j.2's broader results remain in the [specification](extensions/A8J.md#checkpoints-and-acceptance).

## Next action and open checks

Split `launch` into spawn and wait on both platforms. In `dispatch_at`, take the same registry lock before resolving the installed directory, retain it through spawn, and release it before waiting. Add `gev ext remove <id>` under that lock. Resolve the directory by validated ID so a broken manifest is removable. Rename it within the registry before cleanup. Preserve user data and aliases. Exercise concurrent launch/removal and Windows sharing failures. An interrupted installer can leave an ignored `.install-…` directory, which is outside the set of registered IDs. No full lifecycle acceptance run is due until A8j.3d.
