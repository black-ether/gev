# Branch cleanup record — 2026-12-09

After the A8j consolidation (merge `72ff072`, main tip `384038d`, tag
`a8j-complete`), all remote branches were audited against `main`.

## Deleted as fully merged into main (35)

`development/a8j`, `development/a8j-macos`, `feature/tui-viewer`,
`fix/structural-reliability`, `refactor/app-modularization`,
`windows-w5-verify`, `experiment/ai-folded-context`,
`experiment/ai-observability`, `experiment/ai-view-context`,
`experiment/powershell-root-outline`, and all 25 `wip/*-checkpoint`
branches. Every commit on these branches is an ancestor of `main`;
deletion loses no history.

## Preserved by archive tag, then branch deleted (5)

| Branch | Tip | Archive tag |
| --- | --- | --- |
| `feature/extraction-modules` | `76f01ec` | `archive/feature-extraction-modules` |
| `experiment/binary-footprint` | `7d8d1fb` | `archive/experiment-binary-footprint` |
| `feature/comments-outline` | `4e267d5` | `archive/feature-comments-outline` |
| `scratch/markdown-render-prototype` | `d18532f` | `archive/scratch-markdown-render-prototype` |
| `scratch/param-one-section` | `a977304` | `archive/scratch-param-one-section` |

Each tag was pushed and its peeled target verified equal to the
branch tip before the branch was deleted.

## Reviewed, findings preserved here, then deleted as obsolete (11)

`ci/macos` and the ten `test/macos-*` branches existed only to probe
macOS CI behaviour. Their reusable findings, all since embodied in
the four-platform gate in `.github/workflows/test.yml` or in
`docs/ENGINEERING.md`:

1. The root-package test run does not exercise the `tui/` package,
   so a macOS job must build and smoke-test the editor explicitly
   (from `ci/macos`, 2026-12-07). The current gate tests all four
   packages on every platform and builds release binaries in the
   lifecycle job.
2. After the A8c shared target dir (`.cargo/config.toml`), CI steps
   must reference the repo-root `./target/release/…`, not
   per-package `tui/target/…` / `cli/target/…` paths (from
   `test/macos-ether-154a6a4` / `-cb0b6ff`). The current workflow
   already does this.
3. The A8j macOS feasibility questions — `renamex_np` /
   `renameatx_np` / `RENAME_EXCL` exposed through `libc`, direct
   `posix_spawn` of a Mach-O binary without a shebang, Rosetta
   availability on Apple Silicon runners (from
   `test/macos-a8j3d-feasibility`) — were answered definitively by
   the A8j.4a native probes; the production Darwin implementation
   and `scripts/probe-extension-macos.py` on `main` supersede the
   throwaway C probe.

No other unique content was found on those branches: every other
unique commit is a variant of the same macOS workflow scaffolding.

## Remaining remote branches

Only `main`. Local worktrees and local branches were not modified.
