# Current development checkpoint

**Branch** · `main`. A9.3 (crates.io preparation) is ready for
acceptance. **Nothing has been published, no release created, no
package name reserved.** It stops here for acceptance; the gev
family publication questions below are Jojo's decisions.

Accepted baseline: A9.2c at `b054fa0` (code tip `4d1e62d`),
four-platform gate
[run 48469222830](https://github.com/black-ether/gev/actions/runs/48469222830)
green, 12/12 jobs. A9.2c is closed and is not reopened by the
residuals recorded below.

## Release residuals (Hana's A9.4 source audit)

Recorded once in `docs/A9-PLAN.md` as the release residual list:
pre-release fixes (invalid PID range handling in the staging
sweep; Windows process liveness must fail closed on uncertainty;
documentation overclaims), deferred robustness (symlink helper
handling, persistent editor cleanup retry, extension-operation
staging sweep, pre-journal workspace orphan cleanup, remaining
test gaps), and the future compatibility requirement (retained
index and retained editor plan must stay compatible across schema
changes and rollback generations). None of these are A9.3 work.

## A9.3 — `rrg` is publication-ready; publication is not authorized

- **Package contents reconciled.** The package root is the
  repository root; the old exclude-only manifest would have
  shipped `docs/`, `scripts/`, `bench/`, `.github/` and
  `AGENTS.md` in the crate (216 files). An `include` list now
  limits the crate to `src/`, `tests/`, `fixtures/`, `profiles/`,
  `build.rs`, `README.md` and `LICENSE-APACHE` — 134 files,
  909.0 KiB (234.2 KiB compressed): what the build embeds and the
  tests exercise, nothing else.
- **Licensing.** `license = "Apache-2.0"` with the full
  `LICENSE-APACHE` text inside the crate; repository field points
  at `black-ether/gev` (A9.0 sweep).
- **Yanked dependency removed.** The dry run warned that serde /
  serde_core / serde_derive 1.0.229 are yanked; the pin is now
  `=1.0.230` in all four packages (lockfiles updated). Correction
  to this record's first version: it initially claimed aligning
  the other three packages was optional family-decision work.
  The first A9.3 gate run (48505744382) failed on all twelve jobs
  because the editor's graph unifies rrg's and gev-ai's exact
  serde pins by path — a split pin is unresolvable. Alignment was
  forced; the gate re-runs on the aligned tree.
- **Dry run clean.** `cargo publish --dry-run --locked`:
  packaged, verification build passed, upload aborted by the dry
  run, no warnings.
- **Clean-install verification.** The packaged crate was
  unpacked into a clean directory and built with a fresh
  `CARGO_HOME` (dependencies resolved from the real registry):
  the full suite passes standalone (259 tests), and
  `cargo install --locked` from the packaged crate installs
  `rrg 0.1.0` whose outline output matches the repository build
  byte-for-byte on a sample file. Installation behaviour is
  therefore the standard cargo one — binary `rrg` into the
  install root's `bin/`, no interaction with the managed
  stable/dev installations, which remain the GitHub Releases /
  local-installer channel.
- **Names re-checked 2026-12-10** against the crates.io API:
  `rrg`, `gev`, `gev-ai`, `gev-cli`, `gev-editor` all still
  unclaimed (HTTP 404). A name is secured only by publishing;
  none was.

## Owner decisions outstanding (flagged, not taken)

Detailed in `docs/A9-PLAN.md` under A9.3: (1) whether `gev-ai`
may be published at all, as an implementation-only dependency —
AGENTS.md records it as strictly internal, and dependency-ordered
publishing means the gev family cannot be published in any form
until this is decided; (2) the pre-publish package renames
(`gev-cli` → `gev`, editor package `gev` → `gev-editor`);
(3) the family metadata gaps (versionless `gev-ai` path
dependency in `gev-cli`, missing keywords/categories there, no
per-package `LICENSE` file in `ai/` or `cli/`, the remaining
yanked serde pins); or (4) record binary-only distribution for
the gev family as the final strategy. The lightweight CLI
dependency boundary and stable/dev separation are unchanged by
this checkpoint.

## Local verification (Linux, this machine)

- `rrg` (root package): 259 passed in the repository (195 unit +
  64 integration), and 259 passed standalone from the packaged
  crate in the fresh-`CARGO_HOME` cleanroom.
- After the serde alignment: gev-cli 201 passed (125 unit /
  2 ignored + 76 integration), gev-editor 612 passed, gev-ai
  289 passed with one environment failure
  (`foreign_owner_and_denied_directory_as_nobody` fails
  identically on the unmodified tree because this VM runs tests
  as root, which directory permissions cannot deny; CI's
  non-root runners are the evidence for that test).
- Four-platform gate: the first A9.3 run (48505744382) failed on
  all twelve jobs for the serde conflict above; the re-run on
  the aligned tree,
  [run 48508305443](https://github.com/black-ether/gev/actions/runs/48508305443),
  is green, 12/12 jobs. A9.3's implementation is complete at
  `d6c1127`; the checkpoint record and the A9.3b plan follow it.
