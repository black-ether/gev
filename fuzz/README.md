# Fuzzing (P4)

Coverage-guided fuzzing with `cargo-fuzz` on nightly; property
tests in `tests/property.rs` (proptest, stable) cover the same
invariants deterministically on every `cargo test` run.

## Setup

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo install cargo-fuzz            # binary, ~/.cargo/bin (persists)
rustup toolchain list               # nightly must be present
cargo +nightly --version            # 1.102.0-nightly (installed 2026-11-30)
```

`cargo fuzz init` was NOT run as-is: the `fuzz/` layout here was
created to match what it generates (`fuzz/Cargo.toml` with
`[package.metadata] cargo-fuzz = true`, `libfuzzer-sys`, the
`[[bin]]` target entry), so `cargo fuzz` picks it up directly.
The fuzz crate depends on the library target (`rrg = { path = ".." }`),
which is why P4 added `[lib]` to the root `Cargo.toml`.

## Run (bounded)

```sh
cargo +nightly fuzz run outline -- -max_total_time=120 -max_len=4096
```

- `-max_total_time=120`: two minutes per run; record the wall time
  and the fuzzer's "execs" count in the report, do not run unbounded.
- `-max_len=4096`: inputs stay small; the tree-sitter tier has a 5 s
  parse timeout, but tiny inputs keep the run fast.
- Seed corpus: `fuzz/corpus/outline/` — the per-language fixtures
  (truncated to 4 KiB). Add crashing inputs to `fuzz/corpus/outline/`
  when the fuzzer finds one, after fixing the bug.

## What it checks

Same invariants as `tests/property.rs`: never panic; range +
partition invariants (`verify_tree`); at least one section for
non-empty text; text/JSON renderers do not panic and JSON parses.
An assertion failure is a libFuzzer crash; the reproducer lands in
`fuzz/artifacts/outline/` (gitignored).
