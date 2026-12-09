# Current development checkpoint

**Branch** · `main`. A9.1b was accepted at `f7de976`. Its four-platform
[packaging run](https://github.com/black-ether/gev/actions/runs/48321386939)
verified the 16 release archives, and its [regression gate](https://github.com/black-ether/gev/actions/runs/48327967460)
passed all twelve jobs. The archive and install contracts are in
[A9-PLAN.md](A9-PLAN.md) and [INSTALL.md](INSTALL.md).

## A9.2a — discovery and verified staging

Implementation commit `136bccf`.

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
- The local Windows CLI suite passed with 168 tests. The ten updater
  checks passed when run with the A9.1b stable bundle. The
  [stable CI packaging run](https://github.com/black-ether/gev/actions/runs/48335350705)
  passed native updater staging from the packaged bundles on all four
  platforms. The downloaded [release set](https://github.com/black-ether/gev/actions/runs/48335350705/artifacts/16302311518)
  matched all 16 SHA-256 entries and release metadata. The publication
  job was skipped. The same ten updater checks passed in Debian WSL
  using the downloaded Linux CI bundle. Verification commands are
  in [scripts/README.md](../scripts/README.md).

[Regression run 48335320874](https://github.com/black-ether/gev/actions/runs/48335320874)
passed all twelve jobs. GitHub cancelled the first Apple Silicon
lifecycle job before assigning a runner. That job passed on rerun.
The four Cargo jobs passed both dependency-boundary checks.

| Package | Windows | Linux | Apple Silicon macOS | Intel macOS |
|---|---:|---:|---:|---:|
| `rrg` | 259 | 259 | 259 | 259 |
| `gev-ai` | 309 | 312 | 310 | 310 |
| `gev-cli` | 168 | 172 | 172 | 172 |
| `gev-editor` | 612 | 612 | 612 | 612 |

### Shipped core binary sizes

Uncompressed executable bytes from the A9.1b and A9.2a CI core archives.

| Target | A9.1b | A9.2a | Change |
|---|---:|---:|---:|
| Windows x64 | 5,640,192 | 6,047,232 | +407,040 (7.2%) |
| Linux x64 | 9,720,544 | 10,188,696 | +468,152 (4.8%) |
| Apple Silicon macOS | 4,536,048 | 4,922,576 | +386,528 (8.5%) |
| Intel macOS | 4,770,104 | 5,194,024 | +423,920 (8.9%) |

Windows resolves one new crate, `rawzip`. Linux and macOS resolve
`tar` and its `filetime` dependency. The HTTPS, SHA-256, SemVer
and DEFLATE crates reuse existing pins.

**Next** · A9.2a is ready for acceptance. A9.2b begins after
acceptance and owns the journal, native swaps, registry
replacement, rollback, and recovery with the normal executable
unavailable.
