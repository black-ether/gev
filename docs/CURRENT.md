# Current development checkpoint

**Branch** · `main`. A9.3b (modular managed installation and
distribution) is implemented, amended per Hana's accepted
design review, and corrected in one bounded pass after Hana's
final acceptance audit withheld acceptance of the amended
implementation (see the corrective pass in `docs/A9-PLAN.md`).
It stops here for independent acceptance. **Nothing has
been published and no release created.** A9.3 (crates.io
preparation) is complete and its gate is green; its family
publication decisions remain Jojo's, untaken (see
`docs/A9-PLAN.md` under A9.3).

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
  installer adds it through an explicit installing path and
  removes it through a removal plan that unregisters only the
  managed official editor; user packages are left exactly as
  they are. Rollback stages the retained editor *version*
  through the ordinary path only — editor membership is the
  user's current registration state and is never restored from
  a retained generation. An editor-only change (same version,
  identical binaries, only the registration or the marker's
  editor package changes) preserves the retained core
  generation rather than displacing it, the installer refuses
  to claim managed membership over an existing non-managed
  registration, and the updater downloads the editor payload
  only when a managed editor is registered to update
  (corrective pass).
- **Membership changes are installer operations**
  (`--components` / `-Components`), taken through the same
  journaled transaction under the install lock. Per the design
  review amendment, a successful membership change is never
  retained and invalidates the generation retained before it:
  finalization removes the retained index before pruning any
  workspace and prints an explicit notice. Membership is
  classified from the journal's own image plan (companion seal
  presence), which is what makes finalization idempotent at
  every boundary — the amended build classified from marker
  manifests inside the pruned workspace and was not idempotent;
  the corrective pass fixed that and covers it with kill-point
  fixtures (with and without a prior retained generation,
  repeated recovery interruptions included). A failed membership change leaves
  the prior generation valid, an interrupted one recovers
  through the journal, and rollback refuses a retained
  generation whose set differs from the installed set. The
  installers always pass their resolved set explicitly (a
  gev-core package's core-only default is not the raw command's
  legacy full-set default; caught by a packaged-archive install,
  fixed, and covered by the smoke tests).
- **Managed-file ownership.** The manifest's declared files are
  the managed set; a file outside it is never touched merely
  because its name matches, and a first install claims only its
  own set's files. A managed binary's identity between
  transactions is the retained record (the retained journal's
  after image): a transaction refuses, naming the file, when a
  live managed binary differs from it; the one tolerated
  divergence is the marker's editor package after an editor-only
  change, reconstructed from the record itself. Adding a
  component over an unmanaged file is refused, naming its path
  — the installer never moves a file it does not own (the
  amendment's move-aside flow was removed by the corrective
  pass). `--take-over` / `-TakeOver` only adopts a replaced
  managed binary. Detection exists only while a generation is
  retained; `docs/INSTALL.md` states the no-record window
  plainly.
- **Updater selects by set.** When a release ships the
  per-component archives, `gev --update` downloads and validates
  exactly the installed set's parts (gev-core always; rrg and
  gev-editor only when installed); a missing selected part
  aborts before any payload download. All selected archives are
  verified against one release identity — version, channel and
  target per archive, and one shared revision across parts —
  before any transaction intent is published. Bundle-only
  releases keep the whole-bundle path. SHA256SUMS is fetched
  once and verifies every part; whole-set atomicity is
  unchanged.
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

- gev-cli: **215 passed** (bin 139 passed / 2 ignored,
  integration 76 passed). Coverage: all four sets open as
  managed installs; per-set component updates download exactly
  the set's archives and land exactly its payloads;
  missing-component abort; A9.2 format fixtures (journal,
  retained index, manifest, image plan); core-only kill-point
  matrix (applying, core moved/published, marker, terminal);
  and for the amendment — a production membership-change
  fixture lands the new set and leaves no retained index or
  workspace, the retained record names a replaced managed
  binary and makes no claim across sets, and a mirrored A9.2c
  open predicate refuses every subset manifest. The corrective
  pass adds: membership-finalization kill points (backup-index,
  backup-pruned, retired-marker, retired-cleanup) with and
  without a prior retained generation plus repeated recovery
  interruptions; editor-only fixtures proving the retained core
  generation, its index and its workspace survive an editor
  addition and an editor removal; and a component-update test
  proving the editor payload is not downloaded when no managed
  editor is registered.
- Installer smoke tests (shell, local): **91 checks pass**,
  including the amended component lifecycle — core-only
  install, set-preserving refresh, same-set rollback, membership
  addition and removal with retained-generation invalidation
  (notice asserted), rollback unavailable across a set change —
  the corrected ownership flow (an unmanaged `rrg` is refused
  with and without `--take-over` and is never moved; after the
  user moves it, the addition proceeds; a replaced managed
  binary is refused, then adopted under `--take-over`), and
  the editor-only lifecycle (addition and removal preserve the
  retained generation and its index; rollback succeeds after
  each and preserves the current registration decision).
  PowerShell mirrors are parse-checked locally and run
  natively in CI.
- Compatibility by execution (corrective pass B4, Linux):
  **23 checks pass** against real A9.2c binaries built from
  `b054fa0` — old-engine full-set install/refresh/rollback;
  forward migration to the corrected engine with rollback to
  the A9.2c binary byte-for-byte; the A9.2c engine rolling back
  a full-set generation the corrected engine wrote; a genuine
  mid-transaction SIGKILL recovered by the A9.2c `gev-recover`;
  and the A9.2c engine refusing a core-only subset installation
  without modifying it (the recorded downgrade boundary:
  older-engine operation is supported on full-set installations
  only).
- Release packaging: `package.py` + `verify.py` pass on the
  native target (4 archives verified) on the amended tree; a
  core-only install from the packaged gev-core archive was
  exercised directly (bin holds gev + gev-recover only; manifest
  `files = ["gev"]`, `editor_package = ""`).
- Installed footprints (release binaries, steady state after a
  same-version refresh, install root + editor registry):
  core **32,100,665 B**; core + editor **139,499,004 B**;
  core + rrg **121,266,396 B**; full set **228,664,735 B**
  (vs A9.2c's measured 228,604,565 B for the full set; the
  difference is this slice's code growth in gev). A core-only
  installation is ~86% smaller than the full set at steady
  state.
- Four-platform gate: the pre-amendment A9.3b implementation
  passed at
  [run 48520300665](https://github.com/black-ether/gev/actions/runs/48520300665)
  (12/12 jobs; its first run, 48517649274, failed the Windows
  installer on PowerShell's unquoted-list binding — fixed — and
  the macos-15 test job on a runner network outage). The
  amended implementation's first gate run (48526011535) failed
  only the Windows installer job: the invalidation notice is
  written to stderr by a *successful* `--managed-install`, and
  PowerShell's `ErrorActionPreference Stop` turned it into a
  terminating NativeCommandError after the transaction had
  committed; install.ps1 now judges the call by its exit code.
  The re-run,
  [run 48527889575](https://github.com/black-ether/gev/actions/runs/48527889575),
  is green, 12/12 jobs. The amended implementation is complete
  at `e758425`. The corrective pass's first gate run
  (48551999025) failed the three Unix test jobs: a test-fixture
  correction (the registered-editor fixture's executable needs
  its execute bit for validation on Unix) was present in every
  local run but had never been staged, so the pushed tree lacked
  it; Windows, where executability is by extension, passed.
  The fixture fix is committed at `abbb47a`, and the re-run,
  [run 48553939527](https://github.com/black-ether/gev/actions/runs/48553939527),
  is green, 12/12 jobs. The corrective pass is complete at
  `abbb47a` (code tip `4e97ceb`) and awaits independent
  acceptance.

## Still outstanding

- A9.3's owner decisions (gev-ai publication above all) —
  flagged, not taken; nothing published.
- Release residuals beyond A9.3b's scope remain as recorded in
  `docs/A9-PLAN.md` (deferred robustness items; the retained
  compatibility requirement is now covered by fixtures for the
  A9.2 formats).
- A9.4 clean-machine verification, when assigned.
