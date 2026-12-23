# Current development checkpoint

> Historical snapshot. Consult [MAP.md](../../MAP.md) and
> [ENGINEERING.md](../ENGINEERING.md) for current architecture and contracts.

**Branch** · `main`. A9.3b (modular managed installation and
distribution) is implemented, amended per Hana's accepted
design review, corrected in one bounded pass after Hana's
final acceptance audit, and **accepted by Jojo 2026-12-10**
following Hana's final independent audit of the corrective
pass. A9.4 (final release verification) is executed and stops
at the final release acceptance gate (see the A9.4 section
below). A post-A9.4 Ollama profile slice (Jojo, 2026-12-11)
is implemented and pushed, awaiting his review — he has tied
A9.4's acceptance to it (see the Ollama section below). The
launcher-shim shell-detection fix (A9.4 finding #1) is
implemented, pushed and closed — CI gate green 12/12, and
Jojo waived his Windows hands-on for it.
**Nothing has been published and no release
created.** A9.3 (crates.io preparation) is complete and its
gate is green; its family publication decisions remain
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

## A9.4 — final release verification (2026-12-10/11)

Pre-verification corrections, both directed by Jojo: the
membership kill-point fixture's prior generation is now
genuine (real before/after snapshots in its own workspace, an
image plan captured from them; both interruption tests assert
the retained prerequisite before triggering the kill), and
INSTALL.md distinguishes binary membership changes (retained
generation discarded) from editor-only changes (preserved) in
the component-set, rollback and ownership passages.

Executed against the packaged distribution:

- **Local, packaged Linux set** (built by `package.py` for
  both snapshot channels, `verify.py` clean): 33/33 checks —
  all four component configurations installed from the bundle
  with correct manifests; provider setup (`gev model use`) and
  a loopback-stubbed ask returning exactly the stub's answer on
  stdout; rollback byte-exact with swap-back; extension
  registration from the packaged editor archive, with the
  registered copy used after the source package was moved
  away; a genuine mid-transaction SIGKILL during a membership
  change recovered by the packaged `gev-recover --recover`,
  landing the new set (manifest `gev rrg` + editor), no
  journal left; stable/dev installations coexisting with
  separate configuration roots and registries.
- **CI release workflow** (simulated transport: local release
  fixtures on the runners): the stable dispatch
  [run 48584401889](https://github.com/black-ether/gev/actions/runs/48584401889)
  packaged and verified Linux, Windows and macOS-x86_64,
  including the two artifact tests (updater staging against a
  local fixture release; two-version activation, tamper
  refusal and rollback). The macOS-ARM packaging leg was
  cancelled by the runner platform in both dispatches and a
  re-run was queued at the time of writing; the four-platform
  test gate for the same tree
  ([run 48584401356](https://github.com/black-ether/gev/actions/runs/48584401356))
  is green, 12/12, macOS-ARM included. The dev dispatch
  (48578428154) packaged Linux, Windows and macOS-x86_64; its
  Windows dev-channel artifacts were downloaded, checksum-
  verified and delivered to Jojo with manual testing
  instructions.
- **Finding.** The transition test expected the A9.2-era
  rollback refusal wording ("snapshots changed"); the A9.3b
  rollback rework refuses a tampered retained marker with
  "snapshotted install marker disagrees with the journal".
  The refusal behaviour is unchanged and correct — the same
  assertion already failed at `e758425`; the release
  workflow's artifact tests had not run since the A9.2 era,
  so the drift surfaced only now. The test's expectation was
  corrected at `f465479`; both artifact tests pass.

Transport, stated plainly: everything above used **simulated**
release transport (local fixtures and stub servers) except
the zero-release fact itself. `gev --update` against genuine
GitHub transport could not be executed from this VM (its
egress blocks the client's direct api.github.com access; the
failure is the transport, verified as such), and `gh`
independently confirms the repository has **zero published
releases**. A genuine end-to-end update requires a controlled
prerelease publication — pushing a `v0.1.0-dev.N` tag, which
makes the release workflow publish a marked prerelease — and
that step is **owner-gated and has not been taken**.

## Ollama profile (2026-12-11, post-A9.4 slice)

Directed by Jojo during his A9.4 Windows hands-on: keyed
providers onboard by entering a key, but Ollama has no key —
its URL comes first and its auth is `none`, which no add flow
could express (the CLI add creates Stored only; the editor's
presets were OpenRouter + Custom). The profile is now in the
core:

- **gev-ai**: `Provider::default_ollama()` — name `Ollama`,
  `auth = none` (no credential, no env var, `wants_key()`
  false, so no key prompt can ever fire for it), model empty
  (discovery or a manual pick chooses one), endpoint default
  `OLLAMA_BASE_URL` = `http://localhost:11434/v1`.
- **Editor**: Ollama joins the preset table. Presets now carry
  their starting auth and whether their endpoint is the
  user's own: Ollama's setup page leads with an editable Base
  URL row (prefilled with the default) and Auth — no key row —
  and its edit form keeps the Base URL row, the one preset
  whose confirm writes the endpoint. OpenRouter's behaviour
  is unchanged. (The preset-menu tests' Custom… drives gained
  one Down step for the new row; the menu-composition
  assertions now expect both presets.)
- **CLI**: first run accepts `ollama` (URL prompt, Enter
  takes the local default; no key step), and `gev model add`
  naming the profile (any case) canonicalises to `Ollama` and
  takes the same keyless path, model step included.
- The `InsecureDestination` refusal guards stored
  credentials only, so a keyless Ollama provider may also
  point at a LAN `http://` endpoint; nothing about the
  stored-auth rules changed.

Tests (Linux, this VM): gev-ai 291 passed / 0 failed,
gev-cli 220 passed / 0 failed (2 ignored artifact tests),
gev-editor 614 passed / 0 failed, rrg 259 passed / 0 failed —
including new end-to-end pins: a first-run Ollama ask against
the stub answers with no Authorization header sent, and
`model add` with the default URL never asks a key. The local
Windows-target check could not run on this VM (no Windows
SDK headers for ring's C build); the four-platform CI gate
(run 48613720334) is the Windows authority for this slice, as
before — it finished 12/12 green after its macOS-ARM
lifecycle leg, runner-cancelled in the first attempt, passed
on re-run.

## Launcher-shim shell detection fix (2026-12-11)

A9.4 acceptance finding #1, fixed on Jojo's instruction. The
dev channel's `.cmd` launcher interposes cmd.exe between the
user's shell and gev, so `gev-dev -c` in pwsh detected cmd
and generated the wrong dialect. The parent-process layer of
the `-c` shell precedence now takes exactly one extra step
when — and only when — the immediate parent is cmd: if cmd's
own parent is a recognised shell (pwsh, powershell, bash,
…), that shell is the user's; if cmd's parent is a terminal,
Explorer or another cmd, the answer stays cmd. Everything
else about the precedence (explicit `--shell` first, then
the parent layer, then env detection, then the fallback) is
unchanged, and the platform probes now return the two-name
parent chain from the same single snapshot (Windows) or
/proc reads (Linux) as before. Pinned by
`a_cmd_parent_steps_once_to_the_shell_that_launched_it`
over the chain shapes, launcher case included. Tests
(Linux): gev-cli 221 passed / 0 failed (2 ignored) — the
other packages are untouched by this change. CI gate run
48697616761 green 12/12 (all four platforms). Jojo waived
his own Windows hands-on for this fix (2026-12-11),
accepting the CI verification — finding #1 is closed.

## Targeted editor fix — outline scrolls under the open AI panel (2026-12-11)

First of the three editor UI items Jojo noted on 2026-12-10
(parked in his local-model notes; he raised them on
2026-12-11, one at a time, his Windows hands-on as the gate
for each): while the AI panel was open it owned the mouse
entirely, so the wheel scrolled the transcript wherever the
pointer was and the code/outline view above the panel could
not be scrolled at all. The wheel is now routed by pointer
position: over the outline it scrolls the outline
(`scroll_by`, cursor and selection untouched, as with the
panel-closed wheel), over the panel it scrolls the
transcript as before. No other panel mouse behaviour
changed — clicks still reach only the panel's own hit
targets. Pinned by
`wheel_over_the_outline_scrolls_it_while_the_ai_panel_is_open`
(drawn-frame assertions: a panel wheel moves the transcript
and not the outline; an outline wheel moves the outline's
visible rows and leaves the transcript frame byte-identical).

**Boundary correction (same day, Jojo's Windows hands-on):**
the first cut computed the outline/panel boundary from the
terminal size and the panel-height formula; on Jojo's
terminal that boundary landed well above the drawn panel,
so only the outline's top slice scrolled and a wheel at the
bottom of the code view was routed to the transcript —
which sat at its bottom, so nothing visibly moved. The
routing now follows the panel's **drawn** top row
(`ai.outer_rect`, recorded by the last draw — the same
ground truth the thinking-header hit test uses), with the
computed top kept only as the pre-first-draw fallback.
Pinned by `…_framed` (the default theme's geometry) and
`wheel_routing_follows_the_drawn_panel_top_not_the_computed_one`
(the formula's inputs are corrupted after the draw; row 12
— outline by formula, panel on screen — must scroll the
transcript, not the outline). Tests (Linux): gev-editor 617
passed / 0 failed (592 lib + 7 bin + 5 + 2 + 9 + 2
integration; +3 over the Ollama slice's 614, the three new
pins); the other packages are untouched by this change.
**Verified on Jojo's Windows machine the same day** via a
temporary `GEV_MOUSE_DEBUG` event log (added and removed
the same day): with the panel drawn at rows 20..33 and the
outline on rows 7..19, every wheel event inside the outline
routed to it and scrolled (0→16 and back, clamped at the
end); every event at row 20 or below routed to the panel,
as designed — which reads as "nothing moves" while the
transcript is empty, the source of the remaining
"no difference" impression.
Remaining items, in Jojo's order: a shortcut to maximize the
AI panel, and Ctrl+Backspace deleting the whole word in text
inputs.

## Dependency boundary amended — ratatui split crates allowed in gev-cli (2026-12-11)

Jojo's decision, from the session-wall design discussion
(VISION.md §2; the wall is a much-later mode, nothing is
implemented): gev-cli may depend on **`ratatui-core` and
`ratatui-crossterm`** — the split crates the ratatui facade
itself is built from — while the **facade and
`ratatui-widgets` remain banned**, as does every other
`ratatui-*` crate. Rationale on record in
`docs/ENGINEERING.md` ("gev (the CLI) stays lightweight"):
the boundary's stated reason was always weight and release
independence, and a scratch investigation measured the
allowance at +27 crates and +89,288 bytes (+0.83%) on the
Linux release binary, with the facade's re-exports making a
ratatui-core widget render through the editor's full ratatui
unchanged — so one future wall widget can serve both
binaries. Amended in this commit: `docs/ENGINEERING.md`,
`docs/ARCHITECTURE.md`, `AGENTS.md`, the `cli/Cargo.toml`
manifest comment, and the CI boundary step in
`.github/workflows/test.yml` (the gev-ai step is unchanged —
gev-ai still forbids every ratatui-family crate and
crossterm). The new grep logic was verified locally against
the real tree (passes) and fabricated trees (facade,
widgets and termina fail; core and crossterm pass). The
crates themselves join `cli/Cargo.toml` when the wall mode
lands — no unused dependencies are linked today.

## Still outstanding

- A9.4's final release acceptance (Jojo) — his Windows
  hands-on against the delivered dev-channel set is done
  with no blocking issues (one finding carried forward: the
  editor extension's `--inherit-env` requirement; finding #1,
  the launcher-shim shell misdetection, is fixed above);
  Jojo has tied acceptance to the Ollama slice landing.
- The controlled prerelease publication above, if Jojo
  authorizes it; without it, genuine-transport update remains
  verified only up to the zero-release state.
- A9.3's owner decisions (gev-ai publication above all) —
  flagged, not taken; nothing published.
- Release residuals beyond A9.3b's scope remain as recorded in
  `docs/A9-PLAN.md` (deferred robustness items; the retained
  compatibility requirement is now covered by fixtures for the
  A9.2 formats).
