# Current development checkpoint

**Branch** · `main`. A9.3b (modular managed installation and
distribution) is implemented and stops here for Jojo's
independent acceptance. **Nothing has been published and no
release created.** A9.3 (crates.io preparation) is complete and
its gate is green; its family publication decisions remain
Jojo's, untaken (see `docs/A9-PLAN.md` under A9.3).

Accepted baseline: A9.2c at `b054fa0`, four-platform gate
[run 48469222830](https://github.com/black-ether/gev/actions/runs/48469222830)
green, 12/12 jobs. A9.3 gate:
[run 48508305443](https://github.com/black-ether/gev/actions/runs/48508305443),
green, 12/12 jobs (its first run, 48505744382, failed on all
twelve jobs for a split exact serde pin; the correction is
recorded in the A9.3 section of `docs/A9-PLAN.md`).

## A9.3b — modular managed installation and distribution

Product contract (approved 2026-12-10): gev is the only
mandatory component; gev-editor remains an optional registered
extension; rrg remains an optional standalone companion; a
core-only managed installation is a first-class path; the
complete bundle remains a convenience. All four sets are
supported: core, core + editor, core + rrg, all three. The
existing transaction machinery is reused throughout.

- **Manifest as component set.** The set is encoded in the
  existing manifest fields (`files` is `[gev]` or `[gev, rrg]`;
  `editor_package` is `gev-editor` or empty) — no new fields, so
  pre-A9.3b manifests parse unchanged and describe the full set.
  `ManagedInstall::open` and the installer validate exactly the
  four sets.
- **Set-scoped transactions.** The image plan's companion seal
  is optional (present exactly when rrg is in that image's set;
  full-set journals keep the A9.2 byte format). Snapshots,
  staging, backup verification and reconciliation are driven by
  the before/after sets, so one transaction can change version,
  membership, or both. A component in neither image is never
  touched: an externally managed binary in the bin directory is
  preserved, not an error.
- **Editor membership is explicit.** Updates stage the
  registered editor as before and never add or remove it. The
  installer adds it through an explicit installing path (also
  used by rollback to a generation that had it) and removes it
  through a removal plan that unregisters only the managed
  official editor; user packages are left exactly as they are.
- **Membership changes are installer operations**
  (`--components` / `-Components`), taken through the same
  journaled transaction under the install lock. Retained
  generations are set-scoped by construction: the retained
  journal and its before image record the pre-change set, and
  rollback restores that generation wholesale — binaries, editor
  state and manifest. The installers always pass their resolved
  set explicitly (a gev-core package's core-only default is not
  the raw command's legacy full-set default; caught by a
  packaged-archive install, fixed, and covered by the smoke
  tests).
- **Updater selects by set.** When a release ships the
  per-component archives, `gev --update` downloads and validates
  exactly the installed set's parts (gev-core always; rrg and
  gev-editor only when installed); a missing selected part
  aborts before any payload download. Bundle-only releases keep
  the whole-bundle path. SHA256SUMS is fetched once and verifies
  every part; whole-set atomicity is unchanged.
- **Packaging.** The gev-core archive now carries the installer,
  so core-only installs run from it directly; `verify.py`
  expects it there. The rrg and gev-editor archives carry no
  installer — the updater consumes them, or their payloads are
  merged into a gev-core / bundle directory for a membership
  change (documented in `docs/INSTALL.md`).
- **Safety corrections from the residual list.** The staging
  sweep never classifies a pid that is zero or above the signed
  32-bit range, and liveness is three-valued with only certain
  death authorising removal (a failed Windows exit-code query
  fails closed). `docs/INSTALL.md` documents the component
  contract and corrects the pre-A9.3b claims the audit flagged;
  the residual list in `docs/A9-PLAN.md` annotates all three
  pre-release items as addressed by this slice.
- **Compatibility, verified.** Hand-written A9.2-format journal
  text parses and validates unchanged as both the live journal
  and the retained index; a full-set image plan's serialization
  keeps the A9.2 shape and round-trips through a legacy-shaped
  reader with identical seals; a subset plan is refused by the
  legacy shape — the documented boundary, since a subset journal
  is recovered only by the helper its own release provisioned
  (A9.2c D1).

## Local verification (Linux, this machine)

- gev-cli: **208 passed** (bin 132 passed / 2 ignored,
  integration 76 passed). New coverage: all four sets
  open as managed installs; per-set component updates download
  exactly the set's archives and land exactly its payloads;
  missing-component abort; A9.2 format fixtures (journal,
  retained index, manifest, image plan); core-only kill-point
  matrix (applying, core moved/published, marker, terminal).
- Installer smoke tests (shell, local): **67 checks pass**,
  including the component lifecycle — core-only install,
  set-preserving refresh, membership addition, membership
  removal, rollback restoring the full set. PowerShell mirrors
  are parse-checked locally and run natively in CI.
- Release packaging: `package.py` + `verify.py` pass on the
  native target (4 archives verified); a core-only install from
  the packaged gev-core archive was exercised directly
  (bin holds gev + gev-recover only; manifest `files = ["gev"]`,
  `editor_package = ""`).
- Installed footprints (release binaries, steady state after a
  same-version refresh, install root + editor registry):
  core **32,100,665 B**; core + editor **139,499,004 B**;
  core + rrg **121,266,396 B**; full set **228,664,735 B**
  (vs A9.2c's measured 228,604,565 B for the full set; the
  difference is this slice's code growth in gev). A core-only
  installation is ~86% smaller than the full set at steady
  state.
- Four-platform gate: the first A9.3b run (48517649274) failed
  two jobs — the Windows installer (an unquoted
  `-Components core,rrg,editor` argument binds space-joined in
  PowerShell and was refused; the split now accepts commas and
  whitespace) and macos-15 test (a runner network outage: DNS to
  index.crates.io lost mid-fetch, no code cause). The re-run on
  the fixed tree,
  [run 48520300665](https://github.com/black-ether/gev/actions/runs/48520300665),
  is green, 12/12 jobs. A9.3b's implementation is complete at
  `5fd5a77`.

## Still outstanding

- A9.3's owner decisions (gev-ai publication above all) —
  flagged, not taken; nothing published.
- Release residuals beyond A9.3b's scope remain as recorded in
  `docs/A9-PLAN.md` (deferred robustness items; the retained
  compatibility requirement is now covered by fixtures for the
  A9.2 formats).
- A9.4 clean-machine verification, when assigned.
