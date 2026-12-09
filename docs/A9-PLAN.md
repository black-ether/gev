# A9 plan — packaging and distribution (preparation, A9.0)

**Status** · Prepared 2026-12-09 after the A8j consolidation and the
repository rename `black-ether/rrg` → **`black-ether/gev`** (done by
Jojo, 2026-12-09). Nothing in this plan is implemented yet: no
crates published, no public releases, no updater. A9.0 below is the
next bounded assignment; later slices start only on assignment,
each staged and verified like the A8 checkpoints.

## Resolved decisions

- **Update command**: the user-facing form is **`gev --update`**
  (a leading flag on the `gev` CLI, consistent with `--log`).
  No `gev update` subcommand.
- **Distribution infrastructure stays minimal**: GitHub Releases +
  one tag-driven workflow. No separate update server, no package
  registry accounts beyond crates.io, no new dependencies for the
  updater (the CLI's existing HTTP stack in `gev-ai` is reused).
- **Contracts frozen**: the A8j extension contract, the registry
  layout and the config/state/credential identity do not change.
  `gev` stays lightweight; update logic lives in `gev-cli` and
  shells out to no editor/rrg code.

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
2. **`gev-ai` is strictly internal** (AGENTS.md: never publish it).
   That rule currently makes publishing `gev-cli` and `gev`
   impossible without either lifting the rule or restructuring.

**Recommended naming strategy** (decision for Jojo at A9.3):

- Publish **`rrg`** first and alone: it has no internal
  dependencies, its name is free, and `cargo install rrg` is a
  complete, honest offer.
- For the gev family, prefer **binary distribution** (below) as the
  primary channel and keep crates.io for the family deferred until
  Jojo decides the `gev-ai` question. If the family is published,
  rename packages to match the binaries users install: package
  **`gev`** = the CLI (today's `gev-cli`), package
  **`gev-editor`** = the editor (today's `gev`), so
  `cargo install gev` installs the `gev` binary. That rename is a
  metadata change, not a code change, but it must happen before
  first publish — published names are permanent.
- Cargo-managed installs stay supported regardless (see A9.2).

## Bounded slices

### A9.0 — Rename sweep + this plan (next assignment)
Update the inventory above (Cargo `repository` fields, the two
`HTTP-Referer` headers, `tui/README.md`), land this plan and the
branch-cleanup record, and refresh CURRENT.md. No behaviour change;
the full four-platform gate must stay green. Exit: Jojo accepts.

### A9.1 — Tag-driven release pipeline
One new workflow, `release.yml`, triggered by pushing a version tag
`vX.Y.Z` (prerelease suffix `-dev.N` allowed). It reuses the
existing four-platform matrix (windows-latest, ubuntu-latest,
macos-15, macos-15-intel), builds the three release binaries per
platform, and publishes a GitHub Release with:

- Archives named `gev-<version>-<target>.zip` / `.tar.gz`
  containing `gev`, `gev-editor`, `rrg` for that platform
  (the Full set; a Lite archive with `gev` alone is a stretch goal,
  not A9.1 scope).
- A `SHA256SUMS` file covering every archive.
- Release notes generated from the tag annotation.

Version source of truth: the tag. The four `Cargo.toml` versions
are bumped in the same commit the tag points at; the workflow fails
if tag and manifests disagree. Stable vs development separation:
a plain `vX.Y.Z` tag is a **stable** release; a `-dev.N` tag is a
**prerelease** and is marked as such on GitHub, so the stable
channel (below) never sees it.

### A9.2 — `gev --update` (stable channel, safe self-update)
Behaviour, all explicit and user-invoked (no background checks, no
automatic updates):

1. Query the GitHub Releases API for the latest **stable**
   (non-prerelease) release of `black-ether/gev`.
2. Compare with the running version (`gev --version`). If current,
   say so and exit 0.
3. Download the archive for the running target triple plus
   `SHA256SUMS`; verify the checksum before touching anything.
   Mismatch or download failure = abort, installation untouched.
4. Stage the new binaries beside the current ones, then swap:
   rename the current `gev`/`gev-editor`/`rrg` to a versioned
   backup directory (`<install-dir>/backup/<old-version>/`), move
   the new set in. Any failure mid-swap restores from the backup.
   `gev --update` prints exactly what was replaced and where the
   backup lives; the backup is kept until the next successful
   update replaces it (one generation of recovery, no more).
5. **Cargo-managed installs are detected and refused**: if the
   running `gev` lives under `~/.cargo/bin`, `--update` explains
   that this install is managed by Cargo and prints the
   `cargo install …` command instead of overwriting Cargo's files.
   The same refusal applies to a read-only install directory.
6. Channel pinning: an install created from a prerelease archive
   records its channel in a small marker file next to the binaries;
   `--update` follows that channel (dev installs track prereleases,
   stable installs never do). Release-archive installs default to
   stable. Install **locations** stay separate by construction:
   the documented stable location is the user's normal bin dir;
   dev installs are directed to a separate directory (docs instruct
   `~/gev-dev/bin` or platform equivalent) so the two never share a
   directory or a backup chain.

Editor/extension distribution ties in here: `gev-editor` and `rrg`
are companions in the same archive and are updated as one set with
`gev` (one version, one swap, one backup), which keeps the A8j
editor-registration contract — the editor is still registered as
an extension from a local package; A9 adds only the documented
first-install step that registers the bundled editor package from
the extracted archive. Third-party extensions are unaffected.

### A9.3 — crates.io (decision-gated)
On Jojo's decision: publish `rrg` (ready as-is apart from the
A9.0 repository field), and either lift the `gev-ai` internal rule
with the package renames above and publish in dependency order,
or record binary-only distribution for the gev family as the final
strategy. Dry-run (`cargo publish --dry-run`) and a clean-registry
`cargo install` verification precede any real publish.

### A9.4 — Clean-machine verification
Repeat the A8j lifecycle pattern on clean machines (CI runners with
no Rust toolchain and no prior config, one per platform):
install from the release archives, run `gev --help` / a stubbed ask,
register the bundled editor, run `gev --update` across a staged
version bump (a `-dev` pair on a fork or a draft release), force a
checksum failure and confirm the installation is untouched, and
roll back from the backup. Results recorded in CURRENT.md like
previous checkpoints. Exit: Jojo accepts; A9 closes.

## Out of scope for A9

Repository rename of the `rrg` package/binary (product name, not
repo name); code signing / notarization (revisit if Gatekeeper or
SmartScreen friction is measured); delta updates; auto-update
checks on startup; any change to extension contracts, provider
behaviour, or the editor.
