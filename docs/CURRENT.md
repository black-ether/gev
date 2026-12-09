# Current development checkpoint

**Branch** · `main`. A9.2a was accepted at `69c4762`. Its
[four-platform artifact run](https://github.com/black-ether/gev/actions/runs/48335350705)
and [twelve-job regression gate](https://github.com/black-ether/gev/actions/runs/48335320874)
passed. The updater still performs the verified staging preview.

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

## Remaining A9.2b work

1. Provision the independent recovery executable before writing an
   update journal. Implement journal-bound, verified before/after
   snapshots and a common installer backend under the installation
   and registry locks. Route both installer scripts through it.
2. Apply native executable and editor registration replacements.
   Preserve removed editors and existing environment grants. Drive
   restart and rollback from validated snapshots, publish the
   managed marker last, and retain one previous generation. Prove
   running and externally locked executable behavior on Windows.
3. Add process-termination fixtures at every live replacement and
   journal boundary. Verify packaged version transitions on all four
   platforms, repeated recovery, rollback and concurrency. Record
   final footprints, dependencies and the complete regression gate.

Transaction ordering and recovery rules are in [A9-PLAN.md](A9-PLAN.md).
A9.2b.1 and A9.2b.2 add no dependencies. The focused
`cargo test --locked --manifest-path cli/Cargo.toml --bin gev update::transaction::tests`
and `cargo test --locked --manifest-path cli/Cargo.toml --test cli_recovery`
passed on Windows and Debian WSL in A9.2b.1. Intermediate commits
skip the push-triggered full suite. The final integration gate
remains pending.
