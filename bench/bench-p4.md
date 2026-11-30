# Benchmarks — P4 (2026-11-30)

Hardware (honest): 1.5-core shared cell, 6 GiB memory cap,
`nproc` reports 4 (shared CPUs, not dedicated cores), no GPU,
138 GB disk free. Toolchain: stable cargo/rustc 1.100.0.
Method: `bench/measure.py` — hyperfine, fresh process per
iteration, warmup + runs, p95 computed from the exported JSON
times (never single-run timings). Peak RSS via a Python
`wait4`/`ru_maxrss` wrapper (`/usr/bin/time` is not installed).
Corpus: flask + preact from `eval/corpus/` as actually walked by
`rrg` (files from the output headers; bytes/lines stat'ed from
those paths).

## Results

(TODO: fill from results/*.csv after the run.)

- Cold start, single 1,000-line file (`bench/data/file1000.py`):
  n=30, mean / median / p95 — target p95 < 20 ms.
- 100k LOC directory per tier (treesitter/profile/generic) and
  thread scaling (RAYON_NUM_THREADS=1/2/4).
- Peak RSS per tier — target < 100 MiB.
- `rrg get` latency, p95.
- Binary size: stripped / unstripped.

## Hotspots (samply profile of the 100k LOC run)

(TODO: top 3 + the one fixed, with before/after numbers.)

## Interpretation

The 20 ms cold-start target is judged on this shared 1.5-core
cell; the spread across runs is reported, not hidden. Thread
scaling is reported only for the counts actually measured; no
dedicated-core scaling is claimed.
