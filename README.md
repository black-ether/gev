# rrg — folded, numbered code outlines for small language models

`rrg` prints a compact outline of source files — structure, comments, line
ranges — so a small language model (0.3B–2B) can navigate code it cannot
read whole. A second command fetches a section by number.

**Status: P0 skeleton.** The CLI parses, one tree-sitter grammar (Rust)
provably works, and the crate foundation is pinned. Outlining and `get`
are stubs until P1 — running them exits 2 with "not implemented yet (P1)".

## Build

```sh
export PATH="$HOME/.cargo/bin:$PATH"   # required: non-login shells may not have cargo on PATH
cargo build --release
```

## Usage (target shape; outline/get land in P1)

```text
rrg [OPTIONS] <PATH>... [DEPTH]      # outline
rrg get [OPTIONS] <PATH> <ID>...     # fetch sections
```

What works today:

```sh
./target/release/rrg --help        # full option list
./target/release/rrg --version     # 0.1.0
```

## Test

```sh
export PATH="$HOME/.cargo/bin:$PATH"
cargo test        # 7 tests: CLI depth-shorthand (4) + tree-sitter Rust smoke tests (3)
```

The smoke tests parse `fixtures/rust/sample.rs` with tree-sitter-rust and
assert: root node is `source_file` with no ERROR nodes, the expected node
kinds (`use_declaration`, `struct_item`, `impl_item`, `function_item`)
are present (>30 named nodes), and garbage/empty input never panics.

## Layout

```text
src/
  main.rs     entry point; dispatches to cli::run
  cli.rs      clap CLI shape, DEPTH-shorthand resolution, exit codes
  model.rs    common section model (all tiers produce this tree)
  tier1.rs    tree-sitter tier — Rust grammar proof (P0) + mapping (P1)
  tier2.rs    TOML-profile tier (stub, P1)
  tier3.rs    generic fallback tier (stub, P1)
  detect.rs   language detection (stub, P1)
  output.rs   text/JSON rendering (stub, P1)
fixtures/rust/sample.rs   Rust fixture for the grammar smoke test
DECISION.md   crate choices, versions, grammar strategy
ASSUMPTIONS.md  ambiguities resolved in P0
```

## Exit codes

0 success · 1 partial success (some files failed) · 2 usage error.
Diagnostics/warnings go to stderr; outline goes to stdout.

## Hardware note

Built and tested on a 1.5-core shared cell with a 6 GiB memory cap
(`nproc` reports 4 shared CPUs), 138 GB disk free. Release build takes
~1 m 30 s on this cell.
