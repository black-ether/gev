# A9 plan — packaging and distribution (preparation, A9.0)

**Status** · Prepared 2026-12-09 after the A8j consolidation and the
repository rename `black-ether/rrg` → **`black-ether/gev`** (done by
Jojo, 2026-12-09); amended the same day with Jojo's six A9.0
decisions (modular artifacts, explicit compatibility, separated
stable/dev installations, gev-managed-only updater with journal
recovery, GitHub Releases primary with crates.io deferred, license
and notices in packaging). **A9.0 is complete and accepted** (rename sweep +
license verification + these amendments). **A9.1a is complete**
(local installation and development workflow), accepted at
`cf08c06`. A9.1b verification and acceptance are tracked in
[CURRENT.md](archive/CURRENT.md). Later slices start only on assignment.

## Resolved decisions

- **Update command**: the user-facing form is **`gev --update`**
  (a leading flag on the `gev` CLI, consistent with `--log`).
  No `gev update` subcommand.
- **Distribution infrastructure stays minimal**: GitHub Releases +
  one tag-driven workflow. No separate update server, no package
  registry accounts beyond crates.io. Existing dependencies are
  preferred — the CLI's existing HTTP stack in `gev-ai` is the
  default for the updater — but justified, established
  dependencies for security-sensitive packaging and updater
  operations (checksum/signature verification, archive handling)
  are permitted when the standard library or the current tree
  cannot do the job safely (amended 2026-12-09).
- **Contracts frozen**: the A8j extension contract, the registry
  layout and the config/state/credential identity do not change.
  `gev` stays lightweight; update logic lives in `gev-cli` and
  shells out to no editor/rrg code.
- **Architecture preserved in distribution** (amended 2026-12-09):
  release artifacts distinguish the three roles — the **`gev` core
  binary**, the **installable `gev-editor` extension package**, and
  the **standalone `rrg` companion**. A complete distribution may
  bundle all three, but the registered editor is the copy inside
  the extension registry (`~/.config/gev/extensions/gev-editor/…`),
  installed through the extension mechanism: replacing a sibling
  `gev-editor` binary next to `gev` does **not** update the
  registered editor, and neither the installer nor the updater may
  pretend otherwise. Editor updates go through the registry
  (install-over / reinstall path), never raw file replacement.
- **Compatibility is explicit**: every release states the core and
  editor versions it pairs. Coordinated versions (one version
  number for the whole set) are acceptable initially and are the
  default until a measured need for independent versioning appears;
  the extension contract version remains the hard compatibility
  gate between core and any registered extension.
- **Licensing in packaging**: every release archive includes the
  project's `LICENSE-APACHE` and a generated third-party notices
  file covering the full dependency set of the shipped binaries.

## Repository rename — reference inventory (A9.0 sweep)

Active references to `black-ether/rrg` found 2026-12-09 (historical
records under `docs/archive/` and checkpoint documents are **not**
rewritten; GitHub redirects the old URL, including CI-run links):

| Location | Reference | Action |
| --- | --- | --- |
| `Cargo.toml`, `ai/Cargo.toml`, `cli/Cargo.toml`, `tui/Cargo.toml` | `repository = "https://github.com/black-ether/rrg"` | Update to `…/gev` |
| `ai/src/client.rs` (2 places) | `HTTP-Referer: https://github.com/black-ether/rrg` (OpenRouter attribution) | Update to `…/gev` |
| `tui/README.md` | link to the repo | Update to `…/gev` |
| `docs/CURRENT.md` | CI-run evidence link under the old name | Leave (historical evidence; redirect works) or update opportunistically |
| `.github/workflows/test.yml` | no repo URL | None |

Local clones: the shared `origin` remote already points at
`https://github.com/black-ether/gev.git`; other clones update with
`git remote set-url origin https://github.com/black-ether/gev.git`.

## crates.io investigation (checked 2026-12-09, sparse index)

Name availability — **all currently unclaimed** (HTTP 404 = no
published crate): `gev`, `rrg`, `gev-ai`, `gev-cli`, `gev-editor`,
`gevai`. Availability is as-of-checking; a name is only secured by
publishing.

Current package/binary map:

| Package | Binary | Depends on (internal) |
| --- | --- | --- |
| `rrg` (root) | `rrg` | — |
| `gev-ai` (`ai/`) | — (library) | — |
| `gev-cli` (`cli/`) | `gev` | `gev-ai` |
| `gev` (`tui/`) | `gev-editor` | `rrg`, `gev-ai` |

Two structural facts drive the strategy:

1. **crates.io publishing is dependency-ordered**: a package can
   only be published once every path dependency is itself published
   with a version requirement. Order would be `gev-ai` → `rrg` →
   `gev-cli` → `gev`.
2. **`gev-ai` is an internal library** (AGENTS.md: not a product;
   no third-party product may depend on it). Publishing it as a
   plain implementation dependency — present on crates.io only so
   that `cargo install gev` can build — is **not ruled out**
   (amended 2026-12-09); it is deferred until Jojo authorizes it,
   and it would not make `gev-ai` a supported public API.

**Recommended naming strategy** (decision for Jojo at A9.3):

- **GitHub Releases is the primary distribution channel.**
  Prepare **`rrg`** for eventual crates.io publication (metadata,
  dry-run, clean install check) but **defer actual publication
  until Jojo authorizes it**. `rrg` has no internal dependencies,
  its name is free, and `cargo install rrg` is a complete, honest
  offer when authorized.
- For the gev family, binary distribution is primary. If the
  family is published later, rename packages to match the binaries
  users install: package **`gev`** = the CLI (today's `gev-cli`),
  package **`gev-editor`** = the editor (today's `gev`), so
  `cargo install gev` installs the `gev` binary, with `gev-ai`
  published only as its internal implementation dependency. That
  rename is a metadata change, not a code change, but it must
  happen before first publish — published names are permanent.
- Cargo-managed installs stay supported regardless (see A9.2).

## Bounded slices

### A9.0 — Rename sweep + this plan (accepted)
The inventory above is swept (Cargo `repository` fields, the two
`HTTP-Referer` headers, `tui/README.md` — all now
`black-ether/gev`), the Apache-2.0-only license change is verified
(all four manifests, `LICENSE-APACHE` present, no `LICENSE-MIT`),
this plan carries the 2026-12-09 amendments, and CURRENT.md is
refreshed. No behaviour change; the full four-platform gate must
stay green. Exit: Jojo accepts.

### A9.1a — Local installation and development workflow (accepted)
Implemented 2026-12-09:

- **Explicit configuration root**: `GEV_CONFIG_DIR` is honoured at
  the head of the shared `gev-ai` paths chain, so the `gev` CLI
  and the editor resolve the same root — configuration, extension
  registry and the file credential store all follow it.
- **Credential isolation, verified not assumed**: the native
  credential store is per-user-account, not per-directory, so the
  keyring backend now derives its service namespace from the
  configuration directory (`gevcard` for the default root —
  existing credentials stay reachable — and `gevcard-<hash>` for
  any other). A unit test proves two namespaces over one physical
  store are fully isolated; the derivation is used by both the
  resolver (`installed_store`) and the setup flow.
- **Installers**: `scripts/install/install.sh` (Linux/macOS) and
  `scripts/install/install.ps1` (Windows) install a local build
  into the channel directory (stable `~/.local/gev/bin` /
  `%LOCALAPPDATA%\gev\bin`; dev `~/.local/gev-dev/bin` /
  `%LOCALAPPDATA%\gev-dev\bin`), write **`gev-install.toml`** —
  the managed-installation contract the A9.2 updater will key on
  (channel, version, target, config root, managed files, editor
  package) — and register the editor through the extension
  mechanism with a correct single-target manifest. The dev
  channel adds a **`gev-dev` launcher script** (`.cmd` on
  Windows) that sets `GEV_CONFIG_DIR` and runs the dev `gev`:
  no second compiled core exists.
- **Refresh preserves**: re-running an installer replaces
  binaries and re-registers the editor (remove + install, which
  preserves extension data under `<config-root>/extension-data/`);
  configuration, credentials and extension data are untouched.
- **Verified** from outside the repository under a sandboxed
  HOME: both channels installed and invoked from PATH, separate
  registries proven (removing the dev editor left the stable
  registration intact), registered-editor dump byte-identical to
  the direct editor binary, refresh preservation proven with
  planted markers in the dev config, credential-store file and
  editor data directory. Docs: `docs/INSTALL.md`. Windows script
  verification is Jojo's hands-on gate, as with prior checkpoints.
- One non-reproducing failure was observed in `cli_delegate`
  during a combined four-suite local run (26/27); the suite
  passed cleanly in three subsequent runs. Recorded here rather
  than silently dropped.

**A9.1a follow-up (installer hardening, 2026-12-09)** — source
review found edge cases in the first installer cut; fixed in both
installers, same behaviour: the development binaries moved to a
`libexec` directory that is never a PATH entry (only the
`gev-dev` launcher directory is), so bare `gev` always resolves
to the stable installation regardless of installation order;
editor registration always runs with `GEV_CONFIG_DIR` explicitly
set to the channel's own root, and the caller's previous value
(or unset state) is restored on exit; editor removal happens
only when registered and its failure aborts; on registration
failure the previous binaries and editor registration are
restored from an installer backup and **`gev-install.toml` is
written only after registration succeeds**; path values in the
manifest are serialized as properly escaped TOML strings and the
generated launchers quote paths safely (non-ASCII included).
Automated smoke tests (`scripts/install/smoke-test.sh` /
`.ps1`) cover both installation orders, PATH layout, environment
preservation, refresh preservation, and failed registration with
rollback, and run natively in a new four-platform CI `installer`
job — including native Windows execution of the PowerShell
installer. That job caught three real defects on its first runs,
each fixed in the installers: symlinked `/var` paths rejected by
the extension installer's checked walk on macOS (physical paths
now resolved), the PowerShell config root taken from the
automatic `$HOME` variable instead of the `HOME` environment
variable gev itself honours, and PowerShell 5.1
`NativeCommandError` termination from redirected-stderr probes
under `$ErrorActionPreference='Stop'`. Final gate: CI run
48312233537, all twelve jobs green. The A9.2 updater and its
transaction infrastructure remain out of scope.

### A9.1b — Tag-driven release pipeline
One new workflow, `release.yml`, triggered by pushing a version tag
`vX.Y.Z` (prerelease suffix `-dev.N` allowed). It reuses the
existing four-platform matrix (windows-latest, ubuntu-latest,
macos-15, macos-15-intel), builds the three release binaries per
platform, and publishes a GitHub Release with:

- Three artifact kinds per platform, reflecting the architecture:
  the `gev` core binary; the `gev-editor` **extension package**
  (the editor binary plus its `extension.toml`, laid out for the
  extension installer); and the standalone `rrg` companion binary.
  A complete archive `gev-<version>-<target>.zip` / `.tar.gz` may
  bundle all three, but the editor component is installed from it
  through the extension mechanism (A9.2), not by placing a sibling
  binary.
- Every archive contains `LICENSE-APACHE` and a generated
  `THIRD-PARTY-NOTICES` file for its binaries' dependency set.
- A `SHA256SUMS` file covering every archive.
- Release notes generated from the tag annotation, stating the
  coordinated core/editor/rrg version set explicitly.

Version source of truth: the tag. The four `Cargo.toml` versions
are bumped in the same commit the tag points at; the workflow fails
if tag and manifests disagree. Stable vs development separation:
a plain `vX.Y.Z` tag is a **stable** release; a `-dev.N` tag is a
**prerelease** and is marked as such on GitHub, so the stable
channel (below) never sees it. Separation is physical, not just
labelling: stable and development installations use **separate
install directories, separate extension registries and separate
configuration roots** (the development root is selected by an
explicit environment override documented for testers, e.g.
`GEV_CONFIG_DIR`), so a dev build can never register into,
overwrite, or read the stable installation's extensions or
credentials. Development builds must not require publishing
releases: a dev installation is produced from CI artifacts or a
local build and is managed exactly like a release install of the
dev channel, just never via the Releases page.

#### Implemented artifact contract

`.github/workflows/release.yml` builds the four supported native
targets. A manual dispatch uploads CI artifacts for the chosen
installation channel (default `dev`). Only a tag push can enter
the publication job. An annotated tag must match all four Cargo
manifests and resolve to the checked-out commit.

| Filename stem before `-<version>-<target>` | Kind | Payload |
|---|---|---|
| `gev-core` | `gev` | `bin/gev[.exe]` |
| `gev-editor` | `gev-editor` | `extensions/gev-editor/` with the executable and its single-target `extension.toml` |
| `rrg` | `rrg` | `bin/rrg[.exe]` |
| `gev` | `bundle` | All three payloads and the native install script |

Use ZIP for Windows and tar.gz for Unix. Members are relative
regular files with portable slash-separated names, no enclosing
directory, and explicit executable modes. Every archive carries
`LICENSE-APACHE`, `THIRD-PARTY-NOTICES`, the Rust toolchain's
standard-library copyright and license files, and `release.toml`.
Notices are generated from the locked Cargo build's actual
compiler-artifact package IDs, including build dependencies.
The editor notices include the embedded syntax definitions. The
checked-in texts under `scripts/release/licenses/` cover pinned
crates that omit their own license text and the vendored syntax
sources. Each text names its upstream revision.

Schema 1 of `release.toml` gives the archive kind, coordinated
version, channel, target, source revision, extension contract and
the explicit `[compatibility]` versions for `gev`, `gev-editor`
and `rrg`. The existing `gev-install.toml` still describes
the installed state. Windows PowerShell 5.1 writes that local
manifest with a UTF-8 BOM. The bundle installer binds channel
and target to the archive metadata and registers the provided editor package
through the existing extension mechanism. Archive metadata contains
no installation paths, registry state or user configuration.

The assemble job rechecks each archive against its matrix job's
checksums after download. It emits one `SHA256SUMS` with the
SHA-256 and filename of every archive and adds the coordinated
versions to the release notes. A9.2 can select the coordinated
bundle by filename, verify the checksum before extraction into
staging, and check compatibility and expected file paths before
changing the installation. Updater-side parsing, validation,
transactions and recovery are part of A9.2.

### A9.2 — `gev --update` (safe self-update, gev-managed installs only)

#### A9.2a — discovery and verified staging

`gev --update` is an explicit preview in this slice. It verifies
`gev-install.toml` beside the running executable, including its
version, target, inventory, and channel configuration root. The
configuration root is bound to the recorded channel under the
physical home directory. The preview acquires the install's
`.gev-update.lock` and creates a private scratch directory under
the install directory to establish writability before contacting
GitHub. It holds the lock through staging and cleanup.

A separate public GitHub Releases client uses system-configured
HTTP proxies and HTTPS. It takes no provider inputs and sends no
provider authentication. It selects the greatest supported SemVer
in the recorded channel across the paginated published release
list. Stable tags are `vX.Y.Z`, and dev tags are `vX.Y.Z-dev.N`.
A candidate must be strictly newer than the running version.
Downloads use the repository's canonical release asset URLs and
allow only HTTPS redirects to GitHub's release-asset hosts.

The preview requires the exact native bundle and `SHA256SUMS`,
checks the advertised sizes and SHA-256, and only then extracts
into the private directory. It accepts schema-defined relative
regular files and the generated Rust license files, rejects
duplicates, special file types and incompatible executables, and
compares `release.toml` and the editor manifest to the selected
version and target. It discards the stage on exit. It neither
invokes the bundled installer nor touches existing executables,
the managed marker, or the channel registry.

Rust archive readers are platform-specific: Windows uses
dependency-free `rawzip`; Linux and macOS use `tar` with default
features disabled. They parse entries while the CLI controls the
paths and permissions written. The pinned HTTPS, DEFLATE,
SHA-256 and SemVer crates were already in the CLI lockfile.

#### A9.2b — installation, rollback and recovery

A9.2a was accepted at `69c4762`. Hold the installation sidecar lock
from discovery through apply and acquire the existing registry
lock second, before changing the selected channel's official
editor registration. The A9.2a stage belongs to the lock-holding
invocation. An apply path must revalidate if it cannot prove
that the checked stage is still the one it will install.

Choose a recovery entry that can run with the normal executable
missing before introducing the first destructive operation.
Exercise interruption and recovery at every executable move,
registry replacement, journal transition, and managed-marker
publication boundary, including replacement of a running
Windows executable. Preserve third-party extensions and all
configuration, credentials, and extension data.

**A9.2b.1 — locking and journal foundation.** The installation lock
wraps the existing `.gev-update.lock` and is already shared by
update discovery and the recovery entry. Journal transitions in
`cli/src/update/transaction.rs` use the existing persistence
machinery. The journal binds a unique transaction ID to the native
target, channel, configuration root and before/after versions.
`prepared` permits no live mutations. Publish any registry claim and
persist `applying` before the first destructive move. `restoring`
selects the reverse direction. `committed` and `restored` permit
cleanup. Clear the registry claim and then the terminal journal.

The registry uses its existing lock for both extension operations
and transaction access. Its `.gev-managed-update` claim records the
installation root and transaction ID, survives process exit and
prevents other registry callers from acting on a partially replaced
registration. Ordinary startup checks for the journal and reports
the recovery command. The `--recover` route already works from a
separate `gev-recover[.exe]` image. At this checkpoint it cancels
`prepared` transactions, repeats terminal cleanup safely, and
refuses later phases. Production provisioning of that image and
generation of live-update journals belong to the replacement slice.

**Replacement checkpoint.** Before writing intent, make a separate
recovery executable available and prepare private, hash-verified
snapshots of the managed files and any editor registration selected
for replacement. Bind the snapshots to the journal. Keep durable
sources for both directions so recovery can revalidate staged and
backup bytes after the live path disappears. Move each old
executable by native same-volume rename and publish its verified
replacement. Reconcile completed moves from journal phase and
validated file identity instead of assuming a rename and a journal
write complete together. Publish the installation manifest last.
Keep one indexed previous generation. On Windows retain displaced
executables that are still mapped and retry their cleanup after
the handles close.

**A9.2b.2 — staged file identities and native rename verification.**
`cli/src/update/seal.rs` captures byte lengths and SHA-256 for
release metadata, both managed executables, and the staged editor
manifest and executable. The preview rechecks that seal and the
compatibility metadata from the private stage. The seal has a
serializable representation for the journal. The live transaction
must persist and compare the seal before changing installed files
and when recovering, and add equivalent identities for the old
installation and any registry snapshots.

The focused native rename fixture starts a real executable image
from a temporary directory, verifies exclusive publication, moves
the running image aside and publishes new bytes at its old name.
On Windows it also opens a handle without delete sharing, checks
that the rename is refused while that handle is held, and retries
after releasing it. This verifies the native primitive before
wiring it into the live transaction.

**A9.2b.3 — binary reconciliation.** The image engine lives in
`cli/src/update/transaction/images.rs`. It derives a private workspace
`.gev-transaction-<id>` beside the installation and accepts only the
fixed `before` and `after` inventories for the core, companion and
managed marker. It verifies both snapshots before forwarding,
compares the active bytes before each move, publishes the marker
atomically after both executables, and persists `restoring` before
using the prior snapshot. Sibling retirements derive from the same
transaction ID and role. A missing active path can be reconciled
when one of those retirements matches the journal. The focused
fixtures actually terminate the worker around the binary moves,
marker publication and terminal state. The updater preview and
installers still do not activate this engine. Editor transactions,
the previous-generation index and cleanup of retired images will
join it in subsequent checkpoints.

**A9.2b.4 — coordinated editor reconciliation.** The registry-side
image plan in `cli/src/update/transaction/editor.rs` keeps snapshots
on the registry filesystem, validates their package files and exact
environment permission, and moves the registered directory under
the existing registry lock and durable claim. The coordinator
publishes the managed marker after the editor is reconciled. Its
fixtures terminate the worker at editor moves in both directions
and exercise failed registry publication, absent editors, and
preservation of unrelated state. Selecting and staging the editor
for a production install or update remains part of live activation.

**A9.2b.5 — live activation and installer refresh.** Both installers
invoke `--managed-install` on their source `gev` binary. That route
and `--update` use the same installation and registry lock order.
The production coordinator stages the official editor if its current
registration qualifies and retains the existing environment grant.
The installed `gev-recover` copy can run `--recover` independently
of the normal executable. Registry snapshots stay on the registry
filesystem. Extension data and unrelated packages stay in place.

**A9.2b.6 — retained generation.** The journal ID identifies the
private `backup/<version>-<id>` snapshot. The terminal phase is
durable before the previous-generation index is published. Rollback
revalidates the retained image and stages it through the same
coordinator. It preserves the active editor's registration choice
and grant. Superseded native images have transaction-owned names,
and an on-disk marker allows a later invocation to retry cleanup
after a Windows process releases its image.

**Final verification checkpoint.** Use actual packaged builds of
two versions with local release fixtures on all four native
platforms. Terminate the updater at each destructive boundary,
recover using the independent executable, retry recovery, and
exercise rollback, tampering, registry failures, installer and
updater contention, and Windows handles that prevent a rename.
Measure the shipped core archives and run the final regression gate.

#### A9.2c — hardening from the A9.4 independent verification

The A9.4 black-box verification of A9.2b (Linux leg) confirmed three
defects, fixed in this bounded checkpoint before A9.3:

- **D1 — recovery helper integrity.** `gev-recover` is no longer
  retained forever on a header-only check. Before a transaction
  publishes its journal, `ensure_recovery` seal-compares the helper
  against the running core (the transaction engine) and repairs a
  missing, corrupted, substituted or outdated helper from a staged,
  seal-verified copy of that exact executable, displacing the old
  file under a retired name the pending-cleanup retry recognises.
  Provisioning failure aborts the transaction before intent is
  published, with the live installation untouched.
- **D2 — redundant editor retention.** A committed transaction no
  longer keeps a third editor copy: the directory displaced during
  registry reconciliation is removed at finalize when it
  seal-matches the recorded before/after registration. The verified
  previous-generation backup (`before/`) is preserved as the
  rollback source; a deletion failure (locked/mapped image on
  Windows) is deferred to the next transaction's workspace pruning
  and never invalidates rollback, and a displaced directory matching
  neither recorded side is left alone.
- **D3 — abandoned staging.** Private staging was `Drop`-only, so a
  killed process stranded it permanently. A sweep now runs where
  the serialising locks are already held (managed-install open,
  transaction apply, recovery) and removes a directory only when
  its name matches the exact `.{operation}-{pid}-{nonce}` shape for
  a known operation of that root, it is a real directory, and the
  embedded pid is neither the sweeping process nor alive. Journals,
  workspaces, retained backups, retired images and unknown files
  are never touched, so repeated interruptions cannot accumulate.

**Recovery compatibility contract (C1).** The helper provisioned
for a transaction is a byte copy of the executable that creates
that transaction's journal, and it is replaced only while the
installation lock is held and no journal is unresolved — a helper
an interrupted transaction still depends on is never replaced, and
ordinary startup refuses and names that helper while a journal is
pending. It follows that a journal is only ever recovered by its
creator's copy, or not at all. The formats that copy must parse are
therefore frozen **per journal**, not per installation: journal
schema 1 and its fields (`deny_unknown_fields` throughout), the
phase set, the image and editor plan formats, the registry claim
format, the retained-generation index format, the configuration-root
derivation for a channel, the backup/workspace/retired-image naming,
and the install-before-registry lock order. A future format change
is safe under exactly one migration path, which D1 now provides:
the new engine first resolves or refuses any pending old-format
journal (recovery is performed by the retained old helper), and
only then — idle, under the lock — replaces the helper with itself
before publishing the first new-format journal. No release may
write a journal format that the helper it leaves behind cannot
read, and no release may replace the helper while a journal it
cannot read is unresolved. The helper is journal recovery only:
with no journal present it reports that there is nothing to
recover, and a `gev` deleted outside an interrupted transaction is
repaired by reinstalling, not by the helper.

**D4 — black-box `--update` verification (retained procedure).**
Production `run()` keeps its hardcoded HTTPS GitHub endpoint,
`https_only(true)` and release-origin validation; there is no
fixture endpoint in production code, and none was added. The
accepted black-box procedure, as executed by the A9.4 verification,
is: package genuine bundles with `scripts/release/package.py` and
`scripts/release/build-transition-fixture.py`; install into an
isolated sandbox HOME with the bundled installer; drive the
installed `--update` with a throwaway-worktree build whose only
changes are the release list/download constants pointed at a local
loopback server speaking GitHub-release shape (plus
`https_only(false)` for that build only) — discovery parsing,
asset-URL validation, checksum, staging, journal and publication
all remain the shipped code; run the genuine binary against the
real GitHub endpoint as the negative leg; and run the kill leg by
terminating the installed binary mid-displacement (journal at
`applying`, live core missing) and completing it with the retained
`gev-recover`. The residual is stated plainly: the starting core of
the endpoint-patched leg is not byte-identical to the accepted
build, which is unavoidable until a real release exists to test
against.

The full update behaviour remains explicit and user-invoked:

1. **Eligibility is by explicit marker, never by path guessing.**
   The installer (and the updater itself) writes an install
   manifest (`gev-install.toml`, beside the binaries) recording
   channel, version, target and the file set it manages. `--update`
   operates **only** when that manifest exists and matches the
   running binary's location. An installation without a manifest —
   Cargo-managed (`~/.cargo/bin` is one example, not the
   detection rule), package-manager-managed, or manually copied —
   is refused with an explanation naming the likely manager and
   the correct update route for it. A read-only install directory
   is likewise refused.
2. Query the GitHub Releases API for the latest release **in the
   install's recorded channel** (stable installs see only
   non-prerelease releases; dev installs track prereleases).
   Compare with the running version; if current, say so, exit 0.
3. **Integrity and authenticity policy**: download the archive for
   the running target triple plus `SHA256SUMS` over the same
   authenticated GitHub connection; the checksum must verify
   before anything is staged — mismatch or download failure =
   abort, installation untouched. Checksums are the integrity
   floor; release signing (e.g. minisign) is a recorded future
   hardening, not an A9 blocker, and the plan does not claim
   signature-level authenticity until it exists.
4. **Staged swap with a journal.** New files are extracted to a
   staging directory inside the install root; an update journal
   (`update-in-progress.toml`) records the phase and the backup
   location before the first replacement. The transaction keeps a
   verified snapshot in `backup/<old-version>-<id>/`, publishes the
   replacements, and rewrites the install manifest **last**. It
   persists the terminal phase, updates the one-generation backup
   index and clears the journal. If startup finds a journal, it
   reports the interruption and names the independent `gev-recover
   --recover` invocation. Recovery completes a verified swap or
   restores the prior snapshot. The helper resides beside the
   installed `gev` and can run while that path is unavailable.
5. **Windows replacement**: a running executable cannot be
   overwritten on Windows, but it can be renamed. The swap renames
   the running `gev.exe` to a temporary name in the same directory,
   moves the new binary into place, and deletes the renamed old
   binary after the process exits. The `.gev-pending-cleanup` marker
   lets a later invocation retry deletion while the file is locked. The same
   rename-based path is used for `rrg.exe`; the editor is never
   file-swapped (see 6).
6. **Editor and compatibility handling**: the `gev-editor`
   extension package from the new archive is installed through the
   extension mechanism into the registry of the install's channel,
   replacing the previously registered official editor package —
   the sibling binary in the install directory is only the package
   source, never the registered copy. Before swapping, the updater
   checks the new editor package's contract version against the
   new core and the recorded compatibility statement of the
   release; an incompatible set aborts the whole update (core,
   editor and `rrg` move as one coordinated set or not at all).
   `rrg` is swapped as a companion binary in the same transaction.
   Third-party extensions are never touched by the updater.

First install is the documented manual counterpart: extract the
archive, run the bundled install step that writes the manifest and
registers the bundled editor package through the extension
mechanism. Nothing about the A8j registration contract changes.

#### Release residuals — Hana's A9.4 source audit (recorded 2026-12-10)

A9.2c is accepted with the following deferred findings from Hana's
independent source audit of the checkpoint. They are recorded here
once, as the release residual list; A9.2c is not reopened for them.

**Must be fixed before any public release:** (all three addressed
by A9.3b, whose gate carries them — see the A9.3b section)

- Invalid PID range handling in the staging sweep (a recorded pid
  outside the valid process-id range must not be treated as a live
  or dead process on a guess).
- Windows process liveness must fail closed: when liveness cannot
  be determined with certainty, the staging is treated as active
  and left in place.
- Documentation overclaims identified by the audit must be
  corrected to match the implemented behaviour.

**Deferred robustness (not release-blocking):**

- Symlink handling for the recovery helper.
- A persistent retry for editor cleanup after finalize.
- A staging sweep for extension operations.
- Cleanup of pre-journal workspace orphans.
- The remaining test gaps named by the audit.

**Future compatibility requirement:**

- The retained index and the retained editor plan must remain
  compatible across schema changes and rollback generations; a
  format change must ship with the migration path the recovery
  compatibility contract (A9.2c, C1) prescribes.

### A9.3 — crates.io (preparation now, publication decision-gated)
Prepare `rrg` for eventual publication (metadata complete after
A9.0, `cargo publish --dry-run` clean, clean-registry
`cargo install rrg` verified against a local registry or with
`--index` staging where possible) but **publish nothing until
Jojo authorizes it**. At that later decision point the gev family
question is decided on its merits: publish in dependency order
(`gev-ai` as internal implementation dependency, then `rrg`, then
`gev`, then `gev-editor`, with the package renames above), or
record binary-only distribution for the family as the final
strategy. Neither outcome is pre-judged by A9.

**Preparation outcome (2026-12-10).** `rrg` is publication-ready
pending Jojo's authorization: the crate is limited by an `include`
list to rrg's own files (134 entries, 909.0 KiB / 234.2 KiB
compressed; previously the whole repository infrastructure would
have shipped), `cargo publish --dry-run --locked` is clean, and
the packaged crate was verified standalone — unpacked into a
clean directory with a fresh `CARGO_HOME`, its full suite passes
(259 tests) and `cargo install --locked` from it produces a
`rrg 0.1.0` whose output matches the repository build. The yanked
serde 1.0.229 pin moved to 1.0.230 in all four packages: the
first A9.3 gate run (48505744382, all jobs) failed because the
editor's dependency graph unifies rrg's and gev-ai's exact serde
pins by path, so a split pin is unresolvable — alignment was
forced by the shared graph, not optional. Name
availability re-checked 2026-12-10: `rrg`, `gev`, `gev-ai`,
`gev-cli` and `gev-editor` are all still unclaimed (HTTP 404);
names are secured only by publishing, which remains unauthorized.

**Owner decisions outstanding (the gev family).** Nothing below
was done; each needs Jojo's explicit authorization:

1. **Publish `gev-ai` at all.** AGENTS.md records it as strictly
   internal, never to be published; the A9 plan amendment allows
   publishing it solely as an implementation dependency of the
   CLI, without making it a supported public API. crates.io
   publishing is dependency-ordered, so the family cannot be
   published in any form until this is decided.
2. **The package renames** (before any first publish; published
   names are permanent): package `gev-cli` → `gev` (so
   `cargo install gev` installs the `gev` binary) and package
   `gev` (the editor) → `gev-editor`.
3. **Family metadata gaps the renames would land with:**
   `gev-cli`'s `gev-ai` path dependency carries no version
   requirement (unpublishable as-is), `gev-cli` lacks
   keywords/categories, and `ai/` and `cli/` carry no `LICENSE`
   file of their own (the editor package and the root package
   do).
4. **Or record binary-only distribution** for the gev family as
   the final strategy, leaving GitHub Releases as its only
   channel.

### A9.3b — Modular managed installation and distribution

**Outcome (2026-12-10).** Implemented as planned below and
complete at `5fd5a77`; four-platform gate
[run 48520300665](https://github.com/black-ether/gev/actions/runs/48520300665)
green, 12/12 jobs (the first run, 48517649274, failed the
Windows installer job on PowerShell's unquoted-list binding —
fixed — and the macos-15 test job on a runner network outage).
The set is encoded in the existing manifest fields, retained
generations are set-scoped through the retained journal and its
before image, and A9.2-format compatibility is fixture-verified.
Steady-state footprints: core 32.1 MB, full set 228.7 MB.
Detail in `docs/CURRENT.md`. **Hana's independent design review
was then accepted by Jojo (2026-12-10), with amendments that
supersede parts of the design below — see the amendment
subsection. The amended implementation is complete at
`e758425`; its four-platform gate,
[run 48527889575](https://github.com/black-ether/gev/actions/runs/48527889575),
is green, 12/12 jobs (the first amended run, 48526011535,
failed only the Windows installer job — PowerShell turned the
stderr invalidation notice of a successful install into a
terminating error; install.ps1 now judges the call by exit
code). Awaiting independent acceptance of the amended slice.**

Approved 2026-12-10 for the initial release, on the component-set
approach. Product contract: **gev is the only mandatory
component**; gev-editor remains an optional registered extension;
rrg remains an optional standalone companion; a core-only managed
installation is a first-class path; the complete bundle remains
available as a convenience, not a requirement. The existing
transaction machinery is reused — no second installation system,
no marketplace, no independent release schedules, no delta
updates, no new distribution infrastructure. Nothing is published
by this slice.

**Configurations.** All four sets are supported: core only,
core + editor, core + rrg, and all three.

**Design (minimum changes to the existing contracts).**

1. *Manifest as component set.* `gev-install.toml`'s `files`
   records the binaries actually installed; editor membership is
   the existing registration state, not a manifest assumption.
   `ManagedInstall::open` validates consistency with the running
   binary and the recorded set instead of equality with
   `[gev, rrg]` plus a mandatory editor. No new manifest fields:
   the set is encoded in existing fields so the format stays
   within the C1 compatibility contract.
2. *Image plan admits subsets.* The companion seal becomes
   optional in the image plan (present in the plan exactly when
   the component is in the set, so full-set journals keep the
   A9.2c byte format); the editor plan is already optional.
   Snapshots, backups and reconciliation cover exactly the
   installed set plus the manifest itself. Set-atomicity replaces
   pair-atomicity: the installed set changes completely or not
   at all.
3. *Updater selects by set.* `gev --update` downloads and
   validates only the archives for components in the installed
   set (the per-component archives packaging already produces;
   the bundle remains acceptable input). Compatibility is
   checked per selected component against the one release
   version; any failure aborts the whole update. An update never
   adds or removes a component.
4. *Installer selects components.* The installers accept the
   component archives and `--from` layouts in any set containing
   gev, write the manifest to match what was installed, and
   register the editor only when it is in the set.
5. *Membership changes are installer operations,* taken under
   the install lock with no unresolved journal. **[The
   retained-generation and editor clauses of this point as first
   written — wholesale set-restoring rollback, and seal-based
   claims about externally managed binaries — are superseded by
   the amendment below.]** Editor registration stays
   user-controlled: nothing in the updater registers or
   unregisters an editor; adding the editor goes through the
   installer's normal extension registration, removing it
   unregisters through the same mechanism and preserves
   extension data.
6. *Compatibility, verified not assumed.* Golden artifacts from
   the A9.2c formats (manifest, journal, image plan, retained
   index) must parse and validate under the new code; new
   full-set artifacts must remain readable by A9.2c readers.
   Restoring the previous manifest is one part of rollback
   compatibility, not the whole of it: retained-index entries
   written before a membership change, and a journal left
   unresolved across one, are explicit test cases (a membership
   change refuses while a journal is unresolved, so the latter
   reduces to the retained-index and manifest cases plus the
   recovery helper's journal, which the C1 contract already
   freezes).
7. *Safety corrections in the final gate* (from the release
   residual list): the staging sweep validates the recorded pid
   range (a pid outside the platform's valid range is never
   classified live or dead — the staging is left in place), and
   Windows process liveness fails closed (any uncertainty,
   including a failed exit-code query, treats the staging as
   active). Documentation claims about update and recovery
   behaviour are checked against the code and corrected.

**Amendment — Hana's A9.3b design review (accepted 2026-12-10).**
The following decisions govern where they differ from the
design above; everything else in the design stands.

1. *Membership and rollback.* Version updates preserve the
   managed binary set. A **successful** membership change
   invalidates an incompatible retained rollback generation,
   with explicit user notice: finalization removes the retained
   index *before* pruning its workspace (interruption-safe, and
   idempotent on recovery re-runs), and the membership
   transaction itself is never retained — rollback must not
   silently undo a component-selection decision. Interrupted
   membership changes remain recoverable through the journal
   like any other transaction. A failed (restored) membership
   change leaves the prior retained generation valid. Combined
   version + membership changes follow the membership policy.
   Rollback additionally refuses, with a named reason, when the
   retained generation's set differs from the installed set.
2. *Editor ownership.* The existing extension-registration
   semantics are preserved exactly: absent stays absent,
   alternative (user) registrations are untouched, environment
   grants and extension data survive. Editor registration
   changes never invalidate core rollback. Rollback does **not**
   restore historical editor membership: it stages the retained
   editor *version* through the ordinary path (no installing
   intent), so a registration the user removed stays removed
   and one the user added stays. Version skew is permitted only
   where the existing extension compatibility contract
   (per-target executable seal agreement) supports it.
3. *Managed file ownership.* The manifest's declared files are
   the managed set; a file outside it is never touched merely
   because its name matches, and a non-member file never blocks
   or enters a transaction. A managed binary's identity between
   transactions is established by the retained record: the
   retained journal's after image holds the seals of the state
   the last completed transaction produced, and a later
   transaction refuses — naming the file — when a live managed
   binary differs from that record. Adding a component over a
   previously unmanaged file, or adopting a replaced managed
   binary, requires explicit takeover (installer flag): an
   unmanaged file is moved aside to `<name>.unmanaged`, never
   deleted, and a replaced managed binary is adopted only under
   the same flag. No detection is claimed beyond this mechanism.
   (Superseded in part by the corrective pass below: automatic
   displacement of an unmanaged file is removed — refusal only —
   and `--take-over` covers managed replacement adoption only.)
4. *Compatibility.* Component membership is derived from the
   existing persisted fields only (manifest `files` /
   `editor_package`; the journal's image seals) — no new
   retained-index fields. Snapshot manifests and image seals
   must agree (marker validation cross-checks them). Update,
   recovery and rollback are verified by execution, not only by
   golden-format parsing. An older engine refuses a subset
   installation without modifying it (its manifest validation
   requires the full set; the legacy invocation form cannot
   express a set). Safe migration from A9.2c installations is
   preserved; no indefinite compatibility is owed to unpublished
   development revisions of A9.3b itself — a retained index left
   by such a revision across a membership change is refused by
   the rollback set check, not supported forever.
5. *Distribution.* One release identity is pinned for all
   selected component archives: version, channel and target are
   cross-checked per archive, and all parts must share one
   revision. All selected archives are verified before any
   transaction intent is published. Archive schemas stay exact
   per kind. Non-member components are skipped entirely —
   no download, no staging, no image entry. The gev-core
   archive remains the documented, functional core-only
   installation entry point, and the complete bundle remains an
   optional convenience.

**Verification.** Parameterized over the four component sets:
install, update, interrupted update at the destructive
boundaries with recovery by the retained helper, rollback,
membership add and remove, and the compatibility fixtures of
(6). Installed footprints are measured per set. The slice ends
at the four-platform gate (test, lifecycle and installer jobs
extended to the subsets; the full-set path must stay
behaviour-identical) for independent acceptance.

**Corrective pass — Hana's final acceptance audit (2026-12-10).**
Acceptance of the amended implementation (`e758425`) was
withheld; the audit's findings are accepted and corrected in
one bounded pass. Where this record differs from the amendment
above, this record governs.

- *B1 — recovery idempotence.* The amendment's claim that
  finalization was idempotent did not hold: membership was
  classified from marker manifests inside the workspace being
  pruned, so an interruption after index removal made recovery
  fail outright ("previous generation index changed outside the
  transaction"), and an interruption after workspace pruning
  misclassified the change and could leave a dangling retained
  index. Classification now comes from the journal's image plan
  (companion seal presence — durable across every interruption),
  index invalidation is re-entrant, and the invalidation notice
  is derived from the journal's previous-generation reference
  so recovery preserves it. Kill-point fixtures cover membership
  changes with and without a prior retained generation,
  including repeated recovery interruptions.
- *B2 — takeover simplified.* The amendment's move-aside flow
  displaced an unmanaged `rrg` *before* transaction intent was
  published; a failed or killed install stranded it as
  `<name>.unmanaged` outside any journal. Automatic displacement
  is removed: adding a component over an unmanaged file is
  refused, naming its path, and the file is left untouched —
  moving it is the user's explicit act. Amendment point 3's
  move-aside sentence is superseded. `--take-over` retains one
  narrow meaning: adopting a replaced *managed* binary against
  the retained record.
- *B3 — editor overlay.* Binary membership comparison excludes
  editor registration (the B1 classification above). An
  editor-only change (same version, identical binary seals, and
  a change confined to the marker's editor package or the
  registration) preserves the retained core generation instead
  of displacing it; a transaction that changes nothing at all
  is an ordinary refresh and retains normally. Rollback refuses
  on binary membership only and preserves the current editor
  claim when the overlay diverged. The retained-record check
  tolerates exactly an editor-package-only marker divergence,
  reconstructed from the record journal's own fields; every
  other divergence still refuses by name. The installer refuses
  to claim managed editor membership over an existing
  non-managed registration, and the updater no longer downloads
  the editor payload when no managed editor is registered.
  Deferred editor workspace cleanup remains a known
  non-blocking limitation.
- *B4 — compatibility by execution.* Verified with real A9.2c
  binaries built from `b054fa0` on Linux (23 checks): the old
  engine installs, refreshes and rolls back the full set; the
  corrected engine migrates that installation forward and rolls
  back to the A9.2c binary byte-for-byte; the A9.2c engine then
  rolls back a full-set generation the corrected engine wrote;
  a genuine mid-transaction SIGKILL is recovered by the A9.2c
  `gev-recover`. **Downgrade boundary:** older-engine operation
  is supported on full-set installations only; the A9.2c engine
  refuses a subset installation (naming `gev-install.toml`) and
  modifies nothing — there is no supported downgrade path for
  subset installations.

### A9.4 — Clean-machine verification
Repeat the A8j lifecycle pattern on clean machines (CI runners with
no Rust toolchain and no prior config, one per platform):
install from the release archives, run `gev --help` / a stubbed ask,
register the bundled editor **through the extension mechanism** and
confirm the registered copy (not a sibling binary) is what runs,
run `gev --update` across a staged version bump (a `-dev` pair on a
fork or a draft release), force a checksum failure and confirm the
installation is untouched, kill an update mid-swap and confirm the
journal recovery path restores or completes it, roll back from the
backup, and confirm a stable and a dev installation coexist with
separate registries and configuration. Results recorded in
CURRENT.md like previous checkpoints. Exit: Jojo accepts; A9 closes.

**A9.4 executed 2026-12-10/11** (detail in `docs/CURRENT.md`).
Pre-verification corrections directed by Jojo: the membership
interruption fixture's prior retained generation is genuine
(real snapshots, own image plan, prerequisite asserted before
each kill), and INSTALL.md distinguishes binary membership
changes from editor-only changes. Local verification against
the packaged Linux distribution passed 33/33 (four
configurations, provider setup and stubbed ask, extension
registration, rollback, SIGKILL recovery via the packaged
gev-recover, stable/dev isolation); the CI release workflow
verified packaging and the simulated-transport update and
transition tests on Linux, Windows and macOS-x86_64, with the
macOS-ARM packaging leg cancelled by the runner platform
(the same tree's four-platform test gate is green 12/12,
ARM included). One finding: a stale rollback-refusal wording
expectation in the transition test, dating from the A9.3b
rework and unnoticed because the release workflow had not run
since the A9.2 era — behaviour verified correct, expectation
corrected. Remaining limitations, recorded for the acceptance
gate: genuine GitHub release transport was not executed end
to end — the verification VM's egress blocks the client's
direct API access, the repository has zero published
releases (confirmed via `gh`), and the one step that would
exercise it, a controlled prerelease publication via a
`v0.1.0-dev.N` tag, requires the owner's explicit
authorization and has not been taken; Windows hands-on
acceptance is Jojo's, against the delivered dev-channel set;
the deferred editor workspace cleanup remains a known
non-blocking limitation. The crates.io publication decisions
recorded under A9.3 (gev-ai publication above all) remain
unresolved and the owner's.

## Out of scope for A9

Repository rename of the `rrg` package/binary (product name, not
repo name); code signing / notarization (revisit if Gatekeeper or
SmartScreen friction is measured); delta updates; auto-update
checks on startup; any change to extension contracts, provider
behaviour, or the editor.
