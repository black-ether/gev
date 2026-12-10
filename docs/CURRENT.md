# Current development checkpoint

**Branch** · `main`. A9.2c is ready for acceptance at `4d1e62d`
(hardening from the A9.4 independent verification; D1–D3 fixes and
the D4 documentation). The
[twelve-job four-platform gate](https://github.com/black-ether/gev/actions/runs/48469222830)
for this checkpoint (run on `5b1ca5e`, the commit that added this
record) is green: test, lifecycle and installer jobs all pass on
Windows, Linux, Apple Silicon macOS and Intel macOS. It stops here
for acceptance before A9.3. Nothing is published.

Accepted baseline: A9.2b, implementation under verification at
`223b6b0`, acceptance evidence recorded at `287fb54`. Verification
of record for that tip: the
[stable artifact run](https://github.com/black-ether/gev/actions/runs/48447571466)
and the
[twelve-job regression gate](https://github.com/black-ether/gev/actions/runs/48447559524),
both green, publication skipped. The A9.4 independent verification
(Linux leg, 65 black-box checks, 25/25 focused updater tests) passed
that baseline and raised the three defects fixed here.

## D1 — the recovery helper must match the transaction engine

`gev-recover` is a byte copy of the core executable, and the
installed copy was previously trusted as long as it existed: a
truncated (128-byte) or substituted helper passed refreshes
untouched. `ensure_recovery` now runs before every transaction
under the install lock, refuses while a journal is unresolved
(`require_idle` — a helper is never replaced while an interrupted
operation depends on it), seal-compares the helper against the
running core, and repairs a missing, damaged or outdated helper
from a staged, seal-verified copy of the engine; the displaced
helper takes a retired name the pending-cleanup retry recognises,
and a failed publish attempts to restore it. Provisioning failure
aborts before any transaction intent is published. The engine seal
is read by path, not through the managed-file opener: the
installer runs from a Cargo build directory whose source binary is
hard-linked into the build cache, which the managed opener refuses
(the installer smoke test caught this; regression-tested).
`docs/A9-PLAN.md` records the recovery compatibility contract
(C1): the formats frozen per journal and the one safe migration
path a format change may take. `docs/INSTALL.md` states that the
helper is journal recovery only — a `gev` deleted outside an
interrupted operation is repaired by reinstalling, not by the
helper.

Tests: five `ensure_recovery` tests (provision, repair of the
truncated and substituted reproductions, byte-identical helper
kept — Unix inode unchanged, journal-present refusal with helper
bytes untouched, unprovisionable helper aborts) plus the
hard-linked-source regression test.

## D2 — the redundant displaced editor copy is removed at finalize

A committed transaction left three full editor copies (live,
retained previous-generation backup, and the displaced copy in the
editor workspace's `retired-apply`/`retired-restore` directory).
Finalize now removes that displaced copy when it seal-matches the
recorded before- or after-registration. The verified retained
backup is preserved. A displaced directory matching neither side
is left in place and reported, never deleted blind; a removal
failure (e.g. a Windows-locked file) is deferred to the pending
cleanup retry and never invalidates the transaction or rollback.

Tests: two unit tests (matching copy removed with `before/` kept;
unknown displaced editor preserved) and a production-fixture
end-to-end test asserting the live editor, the verified retained
backup, and the absence of both the displaced copy and the `after`
workspace after a committed transaction.

## D3 — abandoned transaction staging is swept under the locks

A rollback killed mid-publish left its `.publish-image-*` staging
directory in the bin root permanently; neither recovery nor a
later rollback removed it. A sweep now runs at managed-install
open, transaction apply, and recovery, each time under the locks
that exclude live staging owners. A directory is removed only when
its name parses exactly as a transaction staging name for that
root's operation set, it is a real directory (never a symlink),
and its recorded pid is neither this process nor a live process
(Unix `kill(pid, 0)`; Windows `OpenProcess` +
`GetExitCodeProcess`). Journals, backups, editor workspaces,
unknown names, regular files and live staging are never touched,
and a failed removal is left for the next sweep. No new crate: the
Windows liveness check is one added feature
(`Win32_System_Threading`) on the already-locked windows-sys 0.61;
`Cargo.lock` is unchanged.

Tests: the Hana reproduction on the production process fixture
(killed transaction's staging survives the kill, recovery removes
it), sweep unit tests for both roots (own-pid and live-child
staging preserved, swept after the child exits; malformed names,
files and protected directories kept), and a repeated-interruption
test (three rounds of four orphans, none accumulate).

## D4 — verification only; production transport unchanged

Production release validation is untouched: hardcoded HTTPS
GitHub endpoints, `https_only(true)`, release-origin redirect
validation. The black-box `--update` verification procedure
(genuine bundles, sandbox-HOME install, endpoint-patched throwaway
build for the positive leg, genuine binary against real GitHub as
the negative leg, kill leg completed by the retained helper) is
documented as a retained procedure in `docs/A9-PLAN.md`.

## Local verification (Linux, this machine)

- gev-cli full suite, two clean combined runs: bin unit tests 125
  passed / 2 ignored; integration — cli_ask 11, cli_command 13,
  cli_delegate 27, cli_model 4, cli_pipes 17, cli_recovery 1,
  cli_setup 3. Focused transaction tests: 25 passed.
- Installer smoke test (`scripts/install/smoke-test.sh`): all
  checks passed.
- Two `cli_delegate` failures were observed in combined runs while
  this VM's 512 MB tmpfs `/tmp` was at 100% (`StorageFull` in the
  test output); with `TMPDIR` on disk and `/tmp` clear, the suite
  passed three delegate-only runs and both combined runs above.
  This matches the non-reproducing combined-run `cli_delegate`
  failure already recorded at A9.1a. It is recorded, not dropped.
- A local Windows target check is not possible on this VM (ring's
  build script needs `lib.exe`; no clang is installed), so Windows
  and macOS evidence is the four-platform CI gate for this
  checkpoint. The other three packages are untouched by A9.2c.

## Steady-state footprint (packaged transitions, sandbox HOME)

Measured with the repository's own packaging scripts — genuine
0.1.0 bundle (`scripts/release/package.py`), 0.1.1 transition
fixture, 0.1.2 from a version-bumped worktree, installed and
refreshed through the bundled `install.sh`, apparent bytes of bin
root + config root. The A9.4 driver's scripts were not in the
repository, so the leg was recreated this way; the method matches
hers.

| Stage | Total bytes | Editor copies |
| --- | ---: | ---: |
| Clean 0.1.0 install | 119,633,542 | 1 |
| After refresh to 0.1.1 | 228,598,863 | 2 |
| After refresh to 0.1.2 | 228,603,365 | 2 |
| After rollback to 0.1.1 | 228,603,365 | 2 |
| After two further refreshes | 228,604,565 | 2 |

A9.4 measured the pre-fix steady state at 282,228,778 bytes. The
post-fix steady state is 228.6 MB — 53.6 MB smaller, exactly the
redundant editor copy D2 removed — and flat across successive
updates, a rollback and repeated refreshes. User data planted
before the transitions survived all of them. Black-box spot
checks on the final build: a `gev-recover` truncated to 128 bytes
was repaired to a byte copy of the installed `gev` by the next
refresh (D1), and orphan staging directories planted in both
roots were swept by the next refresh (D3).
