# Current development checkpoint

**Branch** · `main`. Ether's accepted A9.1a checkpoint is `cf08c06`.
The accepted baseline includes the four standalone Cargo packages,
A8j executable extensions, and the A9.1a stable/dev managed
installers. Baseline verification [48316137249](https://github.com/black-ether/gev/actions/runs/48316137249)
passed all twelve regression jobs after rerunning two cancelled
Apple Silicon jobs.

## A9.1b — release packaging verification in progress

- Specification and archive layout are in [A9-PLAN.md](A9-PLAN.md).
  [INSTALL.md](INSTALL.md) covers installation and
  [scripts/README.md](../scripts/README.md) lists reusable verification commands.
- The new release workflow builds four native targets. Each target
  contributes core, editor extension, rrg companion, and complete
  bundle archives. The assembly job verifies downloaded checksums
  and uploads `gev-release-set`. Publication requires a matching
  annotated version tag push.
- Bundle installation uses the A9.1a channel directories and registry
  operations. Archive compatibility metadata is in `release.toml`,
  separate from the local `gev-install.toml` used for eligibility
  by the future updater.
- The native Windows development packaging check passed locally
  for all four archive kinds, including modular and bundled editor
  registration. The remaining gate is the four-platform CI
  artifact run and the twelve-job regression workflow for this change.

**Next** · Record CI evidence and stop at A9.1b for acceptance.
A9.2 starts only after acceptance and assignment. The updater and
public release publication remain outside this verification run.
