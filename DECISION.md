# DECISION.md — rrg P0 (crate foundation)

Date: 2026-11-30. Hardware (honest): 1.5-core shared cell, 6 GiB memory cap,
`nproc` reports 4 (shared CPUs, not dedicated cores), 138 GB disk free.
Toolchain: cargo/rustc 1.100.0 at `~/.cargo/bin` (persistent home path;
every cargo invocation prefixes `export PATH="$HOME/.cargo/bin:$PATH"`).
gcc/cc present; git 2.43.0; Python 3.12.3 (eval only). No hyperfine/perf.

## Crate choices (all pinned exactly, `=x.y.z`, in Cargo.toml; Cargo.lock committed)

| Crate | Pinned version | Why |
|---|---|---|
| `tree-sitter` | 0.27.2 | Core parser. Latest at time of writing; see compatibility note below. |
| `tree-sitter-rust` | 0.24.2 | First grammar (Rust). Latest. |
| `tree-sitter-language` (transitive) | 0.1.9 | Shared ABI type between core 0.27 and the Rust grammar — this is what makes the pairing work. |
| `clap` (+ derive) | 4.6.10 (derive 4.6.9) | CLI parsing, matches spec shape (`rrg [OPTIONS] <PATH>... [DEPTH]`, `rrg get ...`). |
| `serde` (+ derive) | 1.0.229 | JSON output (`--json`), model serialization. |
| `serde_json` | 1.0.154 | JSON rendering. |
| `rayon` | 1.12.0 | Parallel multi-file outlining (P1). |
| `ignore` | 0.4.35 | Gitignore-respecting directory walk. |
| `toml` | 1.2.3 | Tier 2 profile parsing (P1). |
| `memchr` | 2.8.3 | Fast line/byte scanning for tier 3 + hashing. |
| `memmap2` | 0.9.12 | Memory-mapped reads for large files (P1). |
| `anyhow` | 1.0.105 | Error plumbing. Not in the spec's expected list; added — small, standard, keeps `main`/`run` error handling uniform. |
| `cc` (transitive, via grammar build) | 1.12.0 | Compiles the tree-sitter C grammar. |

Total: 66 packages in Cargo.lock.

## Grammar/core compatibility — verified by building, not guessed

- **No conflict found.** `tree-sitter 0.27.2` + `tree-sitter-rust 0.24.2`
  build and run together cleanly. The grammar crate depends on
  `tree-sitter-language 0.1.9`, which is the same ABI type core 0.27 uses,
  so the pairing holds despite the version-number gap (grammar 0.24.x vs
  core 0.27.x). The smoke test parses the fixture with zero ERROR nodes.
- `cargo fetch` pulled real crates from crates.io through the egress proxy
  (crates.io API needs a User-Agent header — bare curl gets 403; cargo
  itself is unaffected). Nothing was vendored; no offline fallback needed.
- Build times on this cell: debug build ~44 s, release build ~1 m 30 s,
  `cargo test` ~1 s after build. `cargo fetch` ~12 s.

## Grammar strategy (standing rule for P1+)

1. Add grammars **one at a time**, starting from Rust (done). Target ~25
   languages for Tier 1.
2. **15-minute time-box per grammar**: if a grammar crate does not build
   against the pinned core within 15 minutes of effort, drop it — do not
   downgrade the core or fork the grammar to make it fit. The language
   falls back to a Tier 2 TOML profile instead, and the drop is recorded
   here with the reason.
3. **Pin exactly, commit Cargo.lock.** A grammar bump is a deliberate
   change: update the pin, rebuild, re-run the grammar smoke test, record
   the new version here.
4. Each grammar gets a fixture under `fixtures/<lang>/` and a smoke test
   in `tier1.rs` asserting: root node kind, zero ERROR nodes on the
   fixture, presence of the language's key node kinds, and no panic on
   garbage/empty input.
5. Never expose a grammar's raw node kinds in output — all tiers produce
   the common section model in `src/model.rs`.

## What was tried and dropped

- Nothing dropped in P0. No alternative crate was trialled and rejected;
  the expected-needs list from the spec built as-is on first attempt
  (plus `anyhow`, added deliberately — see table).
- `tree-sitter-loader` (runtime grammar loading) was considered and NOT
  added: P0/P1 link grammars statically for a self-contained binary.
  Revisit only if binary size or grammar count forces it.

## Build notes

- Release profile is `opt-level = 2` (not 3): rrg is called on every
  query so startup matters, but on a 1.5-core cell the marginal gain of
  level 3 is not worth the build-time cost. Revisit with benchmarks in
  the eval phase.
- P0 leaves 5 "unused dependency" warnings (`ignore`, `memmap2`, `rayon`,
  `serde_json`, `toml`): expected — those crates are foundation for P1
  and intentionally not silenced.
- tree-sitter cursor borrow quirk: a `node.children(&mut cursor).any(...)`
  result used as a tail expression trips E0597 (temporary outlives the
  cursor). Bind the result to a local first, then return it
  (`src/tier1.rs`, `contains_named_kind`).
- `cargo test` initially failed on that E0597 while `cargo build` had
  passed on the same code — the test-profile compile caught it. Lesson:
  always gate on `cargo test`, not just `cargo build`.

## Persistence (Jo's rule, 2026-11-30)

Everything lives under `~/workspace/rrg/` (source, `target/`, fixtures,
docs). The toolchain is in home (`~/.cargo`, `~/.rustup`) and persistent.
Nothing was placed in `/tmp` or any system directory during P0. Local
git commits only; no remote, no push.
