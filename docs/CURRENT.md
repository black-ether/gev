# Current development checkpoint

**Branch** · `main`. A9.1b was accepted at `f7de976`. Its four-platform
[packaging run](https://github.com/black-ether/gev/actions/runs/48321386939)
verified the 16 release archives, and its [regression gate](https://github.com/black-ether/gev/actions/runs/48327967460)
passed all twelve jobs. The archive and install contracts are in
[A9-PLAN.md](A9-PLAN.md) and [INSTALL.md](INSTALL.md).

## A9.2a — discovery and verified staging

- `gev --update` is a staging preview for explicitly managed installs.
  It checks the running executable against its local manifest and
  binds the install to its recorded channel and config root.
- The public GitHub Releases client is independent of provider setup.
  It selects a strictly newer release in the recorded channel, verifies
  the selected bundle against `SHA256SUMS`, and checks the archive paths,
  executable targets, release metadata, and editor extension contract.
- The preview holds the installation sidecar lock and uses private
  staging under the install root. It drops the stage after preview.
  The live binaries, manifest, registry, and data stay in place.
- Windows local fixtures verified the accepted stable bundle and the
  rejection paths. The stable manual release workflow exercises the
  same updater fixture on all four native targets and uploads CI
  artifacts. Verification commands are in [scripts/README.md](../scripts/README.md).

**Next** · Finish CI verification, record native binary sizes, and
stop at A9.2a for acceptance. A9.2b owns the journal, native swaps,
registry replacement, rollback, and recovery with the normal
executable unavailable.
