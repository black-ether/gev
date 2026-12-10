# Current development checkpoint

**Branch** · `main`. A9.2b is ready for acceptance at `223b6b0`
with the verification recorded below. A9.2a was accepted at `69c4762`. Its
[four-platform artifact run](https://github.com/black-ether/gev/actions/runs/48335350705)
and [twelve-job regression gate](https://github.com/black-ether/gev/actions/runs/48335320874)
passed.

## A9.2b.1 — locking and journal foundation

Pushed at `75952eb`.

- `cli/src/update/transaction.rs` owns the installation sidecar lock,
  journal schema, durable phase transitions, normal-startup journal
  check and prepared-only recovery. Discovery and recovery share
  the lock. Startup performs a local journal check.
- `cli/src/extensions/install.rs` checks the durable registry claim
  under the existing extension registry lock. A different
  installation or extension operation cannot take over the claim.
- `cli/tests/cli_recovery.rs` exercises startup refusal, registry
  interlock and repeated recovery from a separate executable when
  the normal executable is absent. The transaction module also tests
  state transitions, lock ownership and refusal to clean an applying
  journal.

## A9.2b.2 — staged file identities and native rename verification

Pushed at `9eee5e4`.

- `cli/src/update/seal.rs` computes a serializable SHA-256 seal
  over the bundle payload and metadata. The preview revalidates it
  and the compatibility metadata immediately before disposing of
  the stage. Live transaction code still needs to persist the seal.
- The focused fixture in `seal.rs` tests a same-length staged-file
  mutation and the existing native rename primitive with an actual
  running image. Its Windows branch checks refusal when an external
  handle omits delete sharing.
- The seal and native rename tests passed on Windows and Debian WSL.
  The ignored artifact test passed on both with a stable CI bundle
  supplied through `GEV_TEST_RELEASE_DIR`. Repeat with
  `cargo test --locked --manifest-path cli/Cargo.toml --bin gev update::seal::tests`
  and `cargo test --locked --manifest-path cli/Cargo.toml --bin gev update::tests::release_artifact -- --ignored --exact`.

## A9.2b.3 — binary reconciliation

Pushed at `16ef50d`.

- `cli/src/update/transaction/images.rs` reconciles the managed
  executable pair under the install lock from verified before/after
  snapshots. It recognizes a completed displacement when a live
  path is missing, publishes the managed marker last, and falls
  back to the validated prior image when forward staging is invalid.
- The focused process tests terminate the transaction worker before
  and after each binary move pair, after marker publication and
  after terminal journal persistence. They exercise repeated
  recovery and rollback when the target snapshot is changed after
  the core was displaced. The preview and installer routes still
  do not launch live transactions.
- On Windows and Debian WSL, the six focused transaction tests and
  independent recovery integration test passed. Windows also passed
  the mapped-image rename with the durable move flag. The fixture
  covers terminations in both directions and verifies that a corrupt
  prior snapshot blocks replacement.

## A9.2b.4 — coordinated editor reconciliation

- `cli/src/update/transaction/editor.rs` seals the editor package,
  executable and environment grant on the registry filesystem.
  The transaction keeps its registry claim through executable and
  editor reconciliation, then publishes the managed marker.
- Process fixtures exercise editor displacement and publication in
  both directions, a registry move failure after binaries were
  published, a deliberately absent editor, and inherited and
  restricted registrations. They compare unrelated extensions,
  configuration, credential markers and extension data after recovery.
- The nine transaction tests and independent recovery integration
  test passed on Windows and Debian WSL. Run the transaction tests
  with `cargo test --locked --manifest-path cli/Cargo.toml --bin gev update::transaction`.

## A9.2b.5 — live activation and installer refresh

- `cli/src/update/transaction/live.rs` builds production inventories,
  revalidates downloaded copies against the verified bundle and provisions
  `gev-recover` beside the managed executable before persisting intent.
  The first install uses an absent native before-image.
- Both `scripts/install/install.*` enter the same transaction backend
  as `gev --update`. The backend acquires the installation lock before
  the registry lock and keeps the registry claim through publication.
- `scripts/install/smoke-test.*` exercise fresh stable and dev installs,
  refreshes, preserved restricted and absent editors, and blocked
  registries. The Windows installer smoke and the nine focused
  transaction tests passed. The smoke scripts take `GEV_FROM` for a
  directory containing the three freshly built executables.

## A9.2b.6 — previous generation and explicit rollback

- `cli/src/update/transaction/retained.rs` atomically indexes one prior
  generation in `backup/previous.toml` before cleaning the journal.
  On Windows, startup retries displaced executable cleanup only
  when the previous transaction left a cleanup marker.
- `gev --rollback` and `gev-dev --rollback` revalidate the retained
  inventory and use the same lock order and journal as `--update`.
  A rollback retains the superseded version for a subsequent rollback.
- The Windows installer smoke scripts passed rollback with restricted
  and deliberately removed editors and asserted one retained native
  generation after repeated refreshes. The smoke also passed on Debian
  WSL. These fixtures use the same version for refresh and rollback.

## A9.2b.7 — packaged transitions and final gate

- `cli/src/update/transaction/images.rs` terminates and recovers at
  claim publication, applying, backup indexing and pruning, retired
  image cleanup, claim release and journal removal. The Windows
  focused updater run passed 22 tests. Two artifact tests are opt-in.
- `cli/src/update/tests.rs::transition_artifacts` exercises activation
  and rollback with two native bundles and loopback release discovery.
  Windows passed with `0.1.0 → 0.1.1 → 0.1.0`, including a locked
  companion, rejected backup tampering, and updater and installer
  contention. `scripts/release/build-transition-fixture.py` builds the
  second version in a disposable worktree for the manual stable
  `release.yml` workflow. Both versions are CI artifacts.
- The [stable artifact workflow](https://github.com/black-ether/gev/actions/runs/48447571466)
  and [twelve-job regression gate](https://github.com/black-ether/gev/actions/runs/48447559524)
  verify `223b6b0`. All twelve regression jobs passed, including the
  dependency boundaries and installer and extension lifecycle checks.
  The artifact workflow passed activation and rollback of `0.1.0 →
  0.1.1 → 0.1.0` on all four native platforms and verified the assembled
  release set. The publication job was skipped. Cargo manifests and
  lockfiles are unchanged.

| Platform | `rrg` tests | `gev-ai` tests | `gev-cli` tests | Editor tests |
| --- | ---: | ---: | ---: | ---: |
| Windows x64 | 259 | 309 | 182 | 612 |
| Linux x64 | 259 | 312 | 187 | 612 |
| macOS Apple Silicon | 259 | 310 | 187 | 612 |
| macOS Intel | 259 | 310 | 187 | 612 |

Uncompressed executable bytes from the verified CI archives. The `gev`
delta compares with the accepted A9.2a artifacts. The companion and
editor sizes match that baseline on every platform.

| Platform | `gev` | `gev` delta | `rrg` | `gev-editor` |
| --- | ---: | ---: | ---: | ---: |
| Windows x64 | 6,492,672 | +445,440 (7.37%) | 42,626,560 | 46,491,648 |
| Linux x64 | 10,663,296 | +474,600 (4.66%) | 44,740,920 | 53,883,256 |
| macOS Apple Silicon | 5,311,376 | +388,800 (7.90%) | 43,836,896 | 47,850,976 |
| macOS Intel | 5,612,792 | +418,768 (8.06%) | 43,483,360 | 47,702,912 |

The installed recovery helper is a copy of the core executable. Managed
activation keeps one previous generation on disk. A displaced editor
directory can remain until a later transaction prunes its workspace.
No release or crate was published. Wait for A9.2b acceptance before
starting the next A9 slice.

Transaction ordering and recovery rules are in [A9-PLAN.md](A9-PLAN.md).
A9.2b.1 through A9.2b.6 add no dependencies. The focused
`cargo test --locked --manifest-path cli/Cargo.toml --bin gev update::transaction::tests`
and `cargo test --locked --manifest-path cli/Cargo.toml --test cli_recovery`
passed on Windows and Debian WSL in A9.2b.1. The final focused transaction
run passed eleven tests on Debian WSL, including executable permission
tampering during recovery.
