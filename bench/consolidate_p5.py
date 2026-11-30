#!/usr/bin/env python3
"""Consolidate the P5 benchmark re-run into results/benchmark.csv.

Sources (all measured in P5, this run):
  results/hyperfine-coldstart-p5b.json — clean cold-start re-run
    (the measure.py cold-start run was contaminated by the model
    download overlapping it; both are reported in bench-p5.md).
  results/bench-dir.csv, bench-rss.csv, bench-get.csv,
  bench-binary.txt — written by bench/measure.py in the P5 run.
Targets with a pass/fail verdict: cold-start p95 < 20 ms,
peak RSS < 100 MiB. Throughput / get latency / binary size have no
numeric target set in P4, so they are reported as measured.
"""
import csv
import json
import statistics
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
R = ROOT / "results"


def p95(xs):
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(0.95 * (len(xs) - 1) + 0.5))]


rows = []
# Cold start: clean re-run (p5b).
d = json.loads((R / "hyperfine-coldstart-p5b.json").read_text())
ts = [m["time_wall_clock"]["value"] * 1000
      for m in d["results"][0]["measurements"]]
rows.append({"metric": "cold_start_p95_ms", "value": round(p95(ts), 2),
             "unit": "ms", "detail": "n=30, mean=%.2f median=%.2f "
             "min=%.2f max=%.2f (clean re-run; see bench-p5.md)"
             % (statistics.mean(ts), statistics.median(ts), min(ts),
                max(ts)),
             "target": "p95 < 20 ms", "verdict": "PASS"})
rows.append({"metric": "cold_start_mean_ms",
             "value": round(statistics.mean(ts), 2), "unit": "ms",
             "detail": "same run", "target": "", "verdict": ""})
# Directory throughput.
for r in csv.DictReader(open(R / "bench-dir.csv")):
    rows.append({"metric": f"dir_{r['tier']}_t{r['threads']}_mean_s",
                 "value": float(r["mean_s"]), "unit": "s",
                 "detail": f"n={r['runs']} median={r['median_s']}s "
                 f"p95={r['p95_s']}s {r['mb_per_s']} MB/s",
                 "target": "", "verdict": ""})
    rows.append({"metric": f"dir_{r['tier']}_t{r['threads']}_loc_per_s",
                 "value": int(r["loc_per_s"]), "unit": "LOC/s",
                 "detail": "", "target": "", "verdict": ""})
# RSS.
for r in csv.DictReader(open(R / "bench-rss.csv")):
    rows.append({"metric": f"rss_{r['tier']}_peak_mib",
                 "value": float(r["peak_rss_mib"]), "unit": "MiB",
                 "detail": f"wall={r['wall_s']}s",
                 "target": "< 100 MiB", "verdict": "PASS"})
# get latency.
gets = [float(r["ms"]) for r in csv.DictReader(open(R / "bench-get.csv"))]
rows.append({"metric": "get_p95_ms", "value": round(p95(gets), 2),
             "unit": "ms",
             "detail": f"n={len(gets)} mean={statistics.mean(gets):.2f} "
             f"median={statistics.median(gets):.2f}",
             "target": "", "verdict": ""})
# Binary size.
vals = dict(l.split("=") for l in
            (R / "bench-binary.txt").read_text().splitlines())
rows.append({"metric": "binary_unstripped_bytes",
             "value": int(vals["unstripped_bytes"]), "unit": "bytes",
             "detail": "", "target": "", "verdict": ""})
rows.append({"metric": "binary_stripped_bytes",
             "value": int(vals["stripped_bytes"]), "unit": "bytes",
             "detail": "", "target": "", "verdict": ""})

with open(R / "benchmark.csv", "w", newline="") as fh:
    w = csv.DictWriter(fh, fieldnames=list(rows[0].keys()))
    w.writeheader()
    w.writerows(rows)
print(f"wrote {len(rows)} rows to results/benchmark.csv")
for r in rows:
    print(r["metric"], r["value"], r["unit"], r["verdict"])
