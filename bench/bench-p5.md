# Benchmarks — P5 (2026-11-30)

Hardware (honest): 1.5-core shared cell, 6 GiB memory cap,
`nproc` reports 4 (shared CPUs, not dedicated cores), no GPU,
138 GB disk free. Toolchain: stable cargo/rustc 1.100.0.
Method: `bench/measure.py` re-run in full (hyperfine, warmup +
runs, p95 from exported JSON; peak RSS via the Python `wait4`
wrapper), plus one extra clean cold-start re-run (see below).
Corpus: flask + preact from `eval/corpus/` as actually walked by
`rrg` — **503 files, 102,765 lines, 3.21 MB**.
Raw data: `results/bench-*.csv`, `results/hyperfine-*.json`,
consolidated `results/benchmark.csv` (the file P6 should quote).

## Cold start (single 1,000-line file, `bench/data/file1000.py`)

Two runs, and the difference matters:

- **First run (contaminated):** n=30, mean 19.60 ms, median
  17.21 ms, **p95 34.21 ms**, min 12.83 ms, max 42.87 ms — FAIL
  vs the 20 ms target. This run overlapped the E6 model download
  (a 469 MB curl through the egress proxy, first ~12 s of the
  benchmark) and is NOT a clean measurement. It is reported here
  rather than hidden.
- **Clean re-run (`results/hyperfine-coldstart-p5b.json`):** n=30,
  mean **12.95 ms**, median 12.76 ms, **p95 13.63 ms**, min
  12.46 ms, max 16.91 ms — **PASS** vs target p95 < 20 ms.
  Nothing else was running. This is the P5 cold-start number.

P4 measured mean 13.85 ms / p95 17.53 ms. The clean P5 re-run
reproduces P4 (slightly better); the contaminated run does not.
No code changed between P4 and P5, so no change was expected —
and none was found once the contamination is removed.

## 100k LOC directory, wall time / throughput (n=10 each)

| tier | threads=1 | threads=2 | threads=4 |
|---|---|---|---|
| treesitter | 0.885 s, 116,135 LOC/s | 0.593 s, 173,266 LOC/s | 0.606 s, 169,453 LOC/s |
| profile | 0.224 s, 458,422 LOC/s | 0.159 s, 646,627 LOC/s | 0.170 s, 604,390 LOC/s |
| generic | 0.205 s, 501,498 LOC/s | 0.130 s, 789,869 LOC/s | 0.140 s, 734,536 LOC/s |

P4 for comparison: treesitter 0.855/0.636/0.650 s; profile
0.223/0.168/0.191 s; generic 0.196/0.157/0.150 s. All P5
numbers are within run-to-run noise of P4 (largest move:
generic at 2 threads 0.157 → 0.130 s, inside the shared-cell
spread). 2 threads beat 4 on this shared cell (contention); no
dedicated-core scaling is claimed — only the 1/2/4 counts
actually measured. No throughput target is set, so no pass/fail
is claimed here.

## Peak RSS (100k LOC run)

| tier | peak RSS | target < 100 MiB |
|---|---|---|
| treesitter | 33.9 MiB | PASS |
| profile | 20.9 MiB | PASS |
| generic | 29.3 MiB | PASS |

P4: 32.5 / 19.9 / 28.7 MiB — reproduced within ~1.5 MiB.

## `rrg get` latency

n=30, mean 11.87 ms, median 11.82 ms, **p95 12.36 ms**
(P4: mean 12.17 ms, p95 13.15 ms — reproduced). No numeric
target is set for `get`.

## Binary size

Unstripped 42,686,784 bytes (42.69 MB), stripped 41,187,056
bytes (41.19 MB) — byte-identical to P4 (no code changed).

## Verdicts

- Cold-start p95 < 20 ms: **PASS** (13.63 ms, clean re-run).
- Peak RSS < 100 MiB: **PASS** (all tiers ≤ 33.9 MiB).
- Throughput, `get` latency, binary size: measured, no target
  set — see `results/benchmark.csv`.
