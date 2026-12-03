# Performance measurements

## Method

- Rust: the `extraction_probe` example built with
  `cargo build --release --example extraction_probe` (the crate's
  release profile, opt-level 2). Each number is the **median
  wall-clock of 15 subprocess invocations** — process start, file
  read, extraction, JSON serialization, and print are all included.
  The measured process floor (empty file) is **1.28 ms**, so
  small-file numbers are mostly that floor.
- Python: median of 15 **in-process** calls to the prototypes' own
  extract functions (no process start, no serialization).
- Machine: this VM, 1.5 shared vCPUs / 6 GiB. Absolute numbers are
  indicative, not portable.

The two columns are therefore **not like-for-like at small sizes**;
the large-file rows are the meaningful comparison.

## Results

| Input | Size | Rust (per process) | Python (in process) |
| --- | --- | --- | --- |
| Markdown fixtures (8 files) | 82–321 B | 1.28–1.52 ms | 0.00–0.03 ms |
| rrg README.md | 16,956 B | 1.38 ms | 0.29 ms |
| sample_comment.py (comments) | 697 B | 1.60 ms | 0.15 ms |
| **pp.ps1, 2,565 lines (comments)** | 205,460 B | **25.45 ms** | **10.87 ms** |
| **pp.ps1 (CLI)** | 205,460 B | **5.45 ms** | **2.54 ms** |
| sample_argparse.py (CLI) | 431 B | 7.36 ms | 0.02 ms |
| sample_flagset.go (CLI) | 753 B | 4.59 ms | 0.10 ms |
| sample_clap.rs (CLI) | 275 B | 2.52 ms | 0.01 ms |

Reading of the results, without spin:

- **Markdown and comments extraction are effectively free** at
  fixture scale: the Rust numbers sit at the process floor.
- On pp.ps1, the Rust comment extractor's 25 ms includes building
  the full fragment/block/candidate model and pretty-printing it as
  JSON (856 fragments, 459 blocks); the Python figure produces its
  section list only, in-process. The gap is output-and-harness
  weight, not a measured algorithmic deficit — but as measured, the
  Rust probe is ~2.3× the Python in-process time on this file, and
  that is the number to quote.
- **Module D pays a per-process regex-compilation cost** (the
  detectors' `LazyLock` patterns compile on first use; the Go
  detector also builds one dynamic receiver pattern per call). That
  is why a 431-byte argparse file costs 7.4 ms in a fresh process.
  In library use — the intended integration — the patterns compile
  once per process and the marginal cost per file drops to the
  sub-millisecond range the other modules show. If the module is
  ever driven one-file-per-process, pre-warming or `regex-lite`
  would be the levers; neither is needed for the library shape.

## Dependency and binary-size implications

- **No new dependencies.** `Cargo.toml` and `Cargo.lock` are
  byte-identical to the baseline (verified by diff). The modules use
  only the standard library plus the already-pinned `regex` and
  `serde` crates. Tokei was evaluated and rejected (see
  `docs/extraction/README.md`, Module C) — it would have added ~18
  crates including a template-engine build script.
- The modules are library code behind `pub mod extract;`; they add
  nothing to the `rrg` binary unless a future integration calls
  them (dead-code elimination applies). The release probe binary
  (extraction modules + JSON serialization, no tree-sitter
  pipeline) is 3.4 MB for scale.
