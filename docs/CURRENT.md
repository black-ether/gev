# Current development checkpoint

**Branch** · `main`. Ether's accepted A9.1a checkpoint is `cf08c06`.
The accepted baseline includes the four standalone Cargo packages,
A8j executable extensions, and the A9.1a stable/dev managed
installers. Baseline verification [48316137249](https://github.com/black-ether/gev/actions/runs/48316137249)
passed all twelve regression jobs after rerunning two cancelled
Apple Silicon jobs.

## A9.1b — release packaging

Implementation commit `71f332b`. The
[development artifact run](https://github.com/black-ether/gev/actions/runs/48321386939)
and [twelve-job regression run](https://github.com/black-ether/gev/actions/runs/48327967460)
are the verification of record.

- Specification and archive layout are in [A9-PLAN.md](A9-PLAN.md).
  [INSTALL.md](INSTALL.md) covers installation and
  [scripts/README.md](../scripts/README.md) lists reusable verification commands.
- The new release workflow builds four native targets. Each target
  contributes core, editor extension, rrg companion, and complete
  bundle archives. The assembly job verifies downloaded checksums
  and uploads [`gev-release-set`](https://github.com/black-ether/gev/actions/runs/48321386939/artifacts/16297206071).
  Publication requires a matching annotated version tag push.
- All four packaging jobs and assembly passed. Native smoke checks
  covered archive contents, modular editor registration, and
  installation and dispatch from the development bundle. All 16
  downloaded archives matched the aggregate SHA-256 list and their
  release metadata. The publication job was skipped.
- Bundle installation uses the A9.1a channel directories and registry
  operations. Archive compatibility metadata is in `release.toml`,
  separate from the local `gev-install.toml` used for eligibility
  by the future updater.
- Local Windows checks passed for both stable and development
  bundles, including modular editor registration. Isolated checks
  also covered annotated stable and prerelease tags and release
  notes, rejected mismatched and lightweight tags, and rejected a
  changed archive checksum.

All twelve regression jobs passed at documentation commit
`815466d`, which carries the same implementation and workflow.
The [first regression run](https://github.com/black-ether/gev/actions/runs/48321360031)
passed eleven jobs. GitHub cancelled its Apple Silicon installer
job before assigning a runner on both attempts. The test counts
below are from that run's passing Cargo jobs.

| Package | Windows | Linux | Apple Silicon macOS | Intel macOS |
|---|---:|---:|---:|---:|
| `rrg` | 259 | 259 | 259 | 259 |
| `gev-ai` | 309 | 312 | 310 | 310 |
| `gev-cli` | 159 | 163 | 163 | 163 |
| `gev-editor` | 612 | 612 | 612 | 612 |

**Next** · A9.1b is ready for acceptance. A9.2 starts only after
acceptance and assignment.
