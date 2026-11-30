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

# P2 (2026-11-30) — tier 1: tree-sitter for 21 languages

## Grammars added (all pinned exactly, `=x.y.z`; Cargo.lock: 86 packages)

| Language | Crate | Version | Notes |
|---|---|---|---|
| python | tree-sitter-python | 0.25.0 | |
| javascript | tree-sitter-javascript | 0.25.0 | `import_statement` (not `import_declaration`) |
| typescript | tree-sitter-typescript | 0.23.2 | `LANGUAGE_TYPESCRIPT` for `.ts`; `.tsx` also maps here (`LANGUAGE_TSX` exists but is unused — see ASSUMPTIONS.md) |
| go | tree-sitter-go | 0.25.0 | |
| c | tree-sitter-c | 0.24.2 | |
| cpp | tree-sitter-cpp | 0.23.4 | |
| java | tree-sitter-java | 0.23.5 | |
| csharp | tree-sitter-c-sharp | 0.24.0 | |
| ruby | tree-sitter-ruby | 0.23.1 | |
| php | tree-sitter-php | 0.25.2 | `LANGUAGE_PHP` (not `LANGUAGE_PHP_ONLY`) |
| swift | tree-sitter-swift | 0.7.4 | |
| scala | tree-sitter-scala | 0.26.14 | |
| haskell | tree-sitter-haskell | 0.24.1 | |
| lua | tree-sitter-lua | 0.5.0 | |
| r | tree-sitter-r | 1.3.0 | |
| shell | tree-sitter-bash | 0.25.1 | lang id is `shell` |
| zig | tree-sitter-zig | 1.1.2 | |
| dart | tree-sitter-dart | 0.3.0 | root kind `source_file` (not `program`) |
| elixir | tree-sitter-elixir | 0.3.5 | root kind `source` |
| erlang | tree-sitter-erlang | 0.22.0 | |

Rust (0.24.2, P0) makes 21 linked grammars. `detect.rs` lists 24
`Grammar` languages; the 3 not linked are the drops below.

## Grammars dropped (15-minute rule; core never downgraded)

| Language | Latest tried | Reason |
|---|---|---|
| clojure | tree-sitter-clojure 0.1.0 (only version) | Requires `tree-sitter ^0.25.6`; conflicts with core 0.27.2 via `links = "tree-sitter"`. |
| kotlin | tree-sitter-kotlin 0.3.8 (0.3.7–0.2.8 also exist) | Requires `tree-sitter >=0.21, <0.23`; every version predates the 0.27 core. |
| perl | tree-sitter-perl 1.1.2 (only version) | Requires `tree-sitter ^0.26.3`; conflicts with core 0.27.2. |

All three fall back to generic now and to Tier 2 profiles in P3.
No grammar was forked or patched to fit; no core downgrade.

## Timeout mechanism

tree-sitter 0.27.2 has **no `set_timeout_micros`** — it was removed.
The 5 s parse timeout is implemented with
`Parser::parse_with_options` + `ParseOptions::progress_callback`
(the callback checks an `Instant` deadline and returns
`ControlFlow::Break(())`; a halted parse returns `None`). A timeout
falls back to generic with reason `parse-timeout-or-no-grammar`.

## Findings that shaped the mapping

- **End lines are off by one at trailing newlines.** tree-sitter
  points a node's end past a trailing newline (end row N, column 0
  means the node ends on line N, not N+1). `node_end_line` corrects
  this everywhere; without it C imports overlapped, Haskell sections
  ended past the file end, and line-comment attachment failed.
- **Wrapper nodes must not be body containers.** `is_wrapper_kind`
  matches substrings (`template`, `declar`, …), so Scala
  `template_body` counted as a wrapper and stretched a lone method
  to the whole class range (plus the class doc comment). Body
  containers (`*_body`, `*_list`, Haskell `declarations`, and the
  body-like child kinds) are now excluded from wrappers. Real
  wrappers (export statements, decorators, C++ templates, C
  declarators) still extend a single child's range.
- **A wrapper extends a range only with exactly one section-bearing
  child** (through nested wrappers, depth-capped at 16). This is what
  keeps Rust `declaration_list` from stretching every method to the
  whole `impl` body.
- **Lazy init + one parser per thread.** Only the grammar for the
  file's language is initialized (`language_for`); the parser is a
  thread-local `RefCell<Parser>` re-set to the language on every
  parse, so rayon workers reuse it. Queries are not used in P2.
- **Health check.** Share of lines covered by ERROR/MISSING nodes;
  above 0.25 the whole file falls back to generic (reason
  `error-share`). Zero candidates also falls back (`no-sections`).
  Error lines are still reported in `Stats.error_region_lines`.

# P3 (2026-11-30) — tier 2: data-driven TOML profiles

## New crates / tools

| Crate / tool | Pinned version | Why / how installed |
|---|---|---|
| `proptest` (dev-dependency) | 1.12.0 | Property tests in `tests/property.rs` (stable toolchain). Latest 2026-11-30 via crates.io API. |
| `hyperfine` (binary, `~/.cargo/bin`) | 2.0.0 | Benchmarks: `cargo install hyperfine --version 2.0.0 --locked`. |
| `samply` (binary, `~/.cargo/bin`) | 0.13.1 | Profiler (no `perf` on this box, apt unusable): `cargo install samply --version 0.13.1 --locked`. |
| `cargo-fuzz` (binary) | TBD | Coverage-guided fuzzing; requires nightly (see below). |
| nightly toolchain | 1.102.0-nightly | Installed via rustup (synced 2026-11-30) for `cargo fuzz` ONLY. Stable 1.100.0 remains the build/test toolchain; the shipped binary is built with stable. |

## Fuzzing decision

- `cargo +nightly --version` works (1.102.0-nightly, installed
  2026-11-30), so cargo-fuzz is usable — the task's preferred
  route. proptest is used as well: it runs on stable inside
  `cargo test`, so the property invariants are checked on every
  run, while the cargo-fuzz target is coverage-guided and run
  separately for bounded wall time.
- The crate gained a `[lib]` target (`src/lib.rs`, same modules)
  so the fuzz target can call `tier3`/`tier1`/`rules` directly;
  `src/main.rs` is now only the entry point. No behaviour changed.


## New crate

| Crate | Pinned version | Why |
|---|---|---|
| `regex` | 1.12.4 | Profile declaration patterns (Rust regex syntax; no look-around). Added to the uncommitted Cargo.toml at the start of P3 and kept — it is the right crate for this phase. |

## Profile mechanism

- Profiles are TOML files under `profiles/`, embedded at build time:
  `build.rs` discovers them and emits an `EMBEDDED_PROFILE_SOURCES`
  table (`include_str!` per file); `tier2.rs` parses once via
  `OnceLock<ProfileSet>`. No new runtime dependency was needed for
  embedding (no `include_dir` crate). Loading is validated; a
  malformed profile is reported and skipped, never a panic.
- `toml` (already pinned 1.2.3 for P1) parses the profiles; serde
  aliases map the singular TOML keys `[[declaration]]`/`[[string]]`
  to the plural struct fields.
- 18 profiles shipped: 10 with tree-sitter grammars (rust, python,
  javascript, typescript, go, c, cpp, java, ruby, shell) for the E1
  comparison, 8 without (perl, kotlin, clojure, julia, make,
  dockerfile, hcl, protobuf). Markdown was considered and deliberately
  not shipped (see ASSUMPTIONS.md 52). No P0/P1/P2 crate or design
  decision changed.

# P4 (2026-11-30) — robustness, fuzzing, performance

## New tools / crates

| Tool / crate | Version | How installed |
|---|---|---|
| proptest (dev-dependency) | =1.12.0 | crates.io, in `Cargo.toml` `[dev-dependencies]` |
| hyperfine | 2.0.0 | `cargo install hyperfine --version 2.0.0 --locked` → `~/.cargo/bin` |
| cargo-fuzz | 0.13.2 | `cargo install cargo-fuzz --version 0.13.2 --locked` → `~/.cargo/bin` |
| Rust nightly (fuzz only) | 1.102.0-nightly (synced 2026-11-30) | rustup; stable 1.100.0 stays the build/test toolchain |
| samply | 0.13.1 | prebuilt GitHub release tarball (SHA-256 verified `61875daa…473d9`) → `~/.cargo/bin/samply`; the `cargo install` attempt failed (cc-rs error compiling `sqlite3.c` in `libsqlite3-sys`, exit 1 — likely parallel-build memory pressure; left 433 MB residue in `/tmp`, deleted) |

## Profiler gap (honest)

samply cannot run on this box: it needs
`/proc/sys/kernel/perf_event_paranoid` ≤ 1; it is 4 and `/proc`
is read-only. Per the parent steer (2026-11-30 17:18 CST) no
kernel or system setting may be modified — including any
`/proc/sys` write — so perf is treated as unavailable and the
gap is recorded, not worked around. Profiling is by manual
timing spans instead: new module `src/timing.rs` (`RRG_TIMING=1`
prints `timing <name> <ms>` to stderr on span drop; no-op when
unset) with spans in `cli.rs` (run-outline, profiles, collect,
outline-all, render, detect, normalize, tier, stats, load),
`tier1.rs` (normalize/parse/health/walk/build/postprocess),
`tier3.rs` (normalize/headings/indents/build/finalize/postprocess)
and `output.rs` (render-text). Aggregate with
`awk '{s[$2]+=$3; n[$2]++} END {...}'` over the stderr file.

## Hotspot fixed: lazy profile loading

Spans showed the single biggest fixable cold-start cost was
eager profile loading: `load_all_profiles` cost ~10 ms on
every run (parse 18 embedded TOML profiles + compile every
declaration regex), nearly half of a ~22 ms cold start, even
for runs that never touch a profile. Fix: `LazyProfiles`
(`src/tier2.rs`, `OnceLock<ProfileSet>`) — the set loads on
first profile use only; `outline_loaded` resolves the profile
inside `try_profile`. Detection does not force the load for
grammar languages (`detect::detected` short-circuits on
`has_grammar`). Observable change, deliberate: malformed-profile
notices now print on first profile use instead of at startup;
runs that never need a profile stay silent about profiles they
never read. Before/after (cold start, hyperfine n=30): mean 25.97 →
13.85 ms, median 24.27 → 12.89 ms, p95 34.83 → 17.53 ms —
target flipped from FAIL to PASS. `rrg get`: mean 22.66 →
12.17 ms, p95 29.70 → 13.15 ms. Full numbers in
`bench/bench-p4.md`.

## Remaining hotspots (measured, not fixed)

1. `t1-parse` (tree-sitter C parse): ~1,165 ms summed over the
   503-file corpus run (~54% of tier time) — library code, not
   fixable in `rrg`.
2. `t1-walk` (candidate collection): ~447 ms summed — `Vec`
   allocation per tree node (`children().collect()`); a reusable
   buffer could shave this, left for a later phase.
3. `t3-finalize`: ~52 ms summed on the generic corpus run.
`load` looked hot in the treesitter run (680 ms summed) but is
contention noise: the same files cost 17 ms summed on the
generic run, and a single-file steady-state `load` is ~0.08 ms
(one 14 ms outlier was first-touch page-cache warmup after a
rebuild, not a real cost).
