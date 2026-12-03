# Benchmarks — P4 (2026-11-30)

Hardware (honest): 1.5-core shared cell, 6 GiB memory cap,
`nproc` reports 4 (shared CPUs, not dedicated cores), no GPU,
138 GB disk free. Toolchain: stable cargo/rustc 1.100.0.
Method: `bench/measure.py` — hyperfine, fresh process per
iteration, warmup + runs, p95 computed from the exported JSON
times (never single-run timings). Peak RSS via a Python
`wait4`/`ru_maxrss` wrapper (`/usr/bin/time` is not installed).
Corpus: flask + preact from `eval/corpus/` as actually walked by
`rrg` — **503 files, 102,765 lines, 3.21 MB**.
Raw data: `results/bench-coldstart.csv`, `results/bench-dir.csv`,
`results/bench-get.csv`, `results/bench-rss.csv`,
`results/bench-binary.txt`, `results/hyperfine-*.json`.

## Results (after the lazy-profile fix)

- Cold start, single 1,000-line file (`bench/data/file1000.py`):
  n=30, mean **13.85 ms**, median 12.89 ms, **p95 17.53 ms**,
  min 12.41 ms, max 27.97 ms — **PASS** vs target p95 < 20 ms.
  (Before the fix: mean 25.97 ms, median 24.27 ms, p95 34.83 ms —
  FAIL. The fix cut ~12 ms; see Hotspots.)
- 100k LOC directory, wall time / throughput (n=10 each):

  | tier | threads=1 | threads=2 | threads=4 |
  |---|---|---|---|
  | treesitter | 0.855 s, 3.76 MB/s, 120,257 LOC/s | 0.636 s, 5.06 MB/s, 161,676 LOC/s | 0.650 s, 4.94 MB/s, 157,991 LOC/s |
  | profile | 0.223 s, 14.39 MB/s, 460,128 LOC/s | 0.168 s, 19.11 MB/s, 610,904 LOC/s | 0.191 s, 16.84 MB/s, 538,187 LOC/s |
  | generic | 0.196 s, 16.37 MB/s, 523,448 LOC/s | 0.157 s, 20.50 MB/s, 655,219 LOC/s | 0.150 s, 21.47 MB/s, 686,328 LOC/s |

  Before-fix numbers for the same runs: treesitter
  0.865/0.601/0.666 s; profile 0.214/0.155/0.166 s; generic
  0.200/0.144/0.146 s. The differences are run-to-run noise on
  the shared cell (a 10 ms profile load is invisible against
  150–900 ms runs); the fix targets cold start, not directory
  throughput. 2 threads beat 4 on this shared cell (contention);
  no dedicated-core scaling is claimed — only the 1/2/4 counts
  actually measured.
- Peak RSS: treesitter **32.5 MiB**, profile **19.9 MiB**,
  generic **28.7 MiB** — all **PASS** vs target < 100 MiB
  (before: 32.1 / 19.6 / 28.5 MiB).
- `rrg get` latency: n=30, mean **12.17 ms**, median 12.11 ms,
  p95 **13.15 ms** (before: mean 22.66 ms, p95 29.70 ms — the
  same lazy-profile fix; `get` also loaded profiles eagerly).
- Binary size: unstripped 42,686,784 bytes (42.69 MB), stripped
  41,187,056 bytes (41.19 MB). Stripping saves only ~1.5 MB.

## Hotspots (manual timing spans; samply/perf unavailable)

`RRG_TIMING=1` spans, aggregated per name over the corpus runs.
samply is installed but cannot run here (`perf_event_paranoid`
is 4, `/proc` read-only; per the parent steer no system setting
may be touched, so perf is unavailable and the gap is recorded
honestly). Span times are wall time per file and include
thread-descheduling on the shared cell; summed spans overstate
CPU time under rayon parallelism — wall times (`run-outline`,
`outline-all`) are the ground truth.

Top 3, treesitter corpus run (wall ~1.0 s, `outline-all` 0.86 s):

1. `t1-parse` (tree-sitter C parse): ~1,165 ms summed over 503
   files, ~54% of tier time — library code, not fixable in `rrg`.
2. `t1-walk` (candidate collection): ~447 ms summed — one `Vec`
   allocation per tree node (`children().collect()`); a reusable
   buffer could shave this, left for a later phase.
3. `load`: 680 ms summed — **contention noise, not a hotspot**:
   the same files cost 17 ms summed on the generic run, and a
   single-file steady-state `load` is ~0.08 ms (one 14 ms outlier
   was first-touch page-cache warmup after a rebuild).

Generic corpus run (wall 0.28 s): `t3-finalize` ~52 ms summed
is the largest tier-3 span; `render-text` ~33 ms summed.

**Fixed: eager profile loading.** `load_all_profiles` cost
~10 ms on every run (parse 18 embedded TOML profiles + compile
every declaration regex), nearly half of a ~22 ms cold start,
even for runs that never touch a profile. `LazyProfiles`
(`src/tier2.rs`, `OnceLock<ProfileSet>`) defers the load until
a profile is actually consulted; `outline_loaded` resolves the
profile inside `try_profile`, and detection short-circuits on
`has_grammar` for grammar languages. Before/after, cold start
(hyperfine n=30): mean 25.97 → **13.85 ms**, median 24.27 →
**12.89 ms**, p95 34.83 → **17.53 ms** — target flipped from
FAIL to PASS. `rrg get`: mean 22.66 → **12.17 ms**, p95 29.70 →
**13.15 ms**. Deliberate observable change: malformed-profile
notices now print on first profile use instead of at startup;
runs that never need a profile stay silent about profiles they
never read (ASSUMPTIONS.md 61).

## Interpretation

The 20 ms cold-start target is judged on this shared 1.5-core
cell; the spread across runs is reported, not hidden. Thread
scaling is reported only for the counts actually measured; no
dedicated-core scaling is claimed.
