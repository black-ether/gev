#!/usr/bin/env python3
"""P4 benchmark harness for rrg.

Measures, with warmup + many iterations + percentiles (never
single-run timings):
  * cold start: single 1,000-line file, fresh process per iteration
    (hyperfine), p95 — target < 20 ms on this 1.5-core shared cell.
  * ~100k LOC directory outline (flask + preact from eval/corpus):
    wall time and throughput (MB/s, LOC/s) per tier, plus thread
    scaling (RAYON_NUM_THREADS=1/2/4).
  * peak RSS on the 100k LOC run (Python resource wrapper, since
    /usr/bin/time is not installed here).
  * `rrg get` latency, p95.
  * release binary size, stripped and unstripped.

Outputs: results/bench-coldstart.csv, results/bench-dir.csv,
results/bench-get.csv, results/bench-rss.csv, and a human summary
in bench/bench-p4.md (written by hand after reviewing the CSVs).

Hardware (recorded, not assumed): 1.5-core shared cell, 6 GiB cap,
nproc reports 4 shared CPUs, no GPU. Interpret the 20 ms
cold-start target accordingly: it is a target for this box, and
shared-CPU noise is reported as the spread, not hidden.

Usage: python3 bench/measure.py [--quick]
  --quick: fewer hyperfine runs (10 instead of 30/50) for a smoke run.
Requires: cargo release build, hyperfine in ~/.cargo/bin.
"""
import csv
import json
import os
import re
import resource
import shlex
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "release" / "rrg"
HYPERFINE = Path.home() / ".cargo" / "bin" / "hyperfine"
RESULTS = ROOT / "results"
BENCH = ROOT / "bench"
CORPUS = ROOT / "eval" / "corpus"
QUICK = "--quick" in sys.argv
RUNS = 10 if QUICK else 30
DIR_RUNS = 5 if QUICK else 10


def sh(cmd, env=None, cwd=None):
    e = dict(os.environ)
    if env:
        e.update(env)
    return subprocess.run(cmd, env=e, cwd=cwd, capture_output=True, text=True)


def p95(xs):
    if not xs:
        return float("nan")
    xs = sorted(xs)
    i = min(len(xs) - 1, int(0.95 * (len(xs) - 1) + 0.5))
    return xs[i]


def hyperfine_runs(cmd, runs, warmup=3, env=None, export=None):
    # hyperfine takes ONE command (string, run via sh -c); separate
    # argv items would be treated as separate benchmarks.
    command = " ".join(shlex.quote(str(c)) for c in cmd)
    args = [str(HYPERFINE), "--warmup", str(warmup), "--runs", str(runs),
            "--export-json", str(export), command]
    r = sh(args, env=env)
    if r.returncode != 0:
        raise RuntimeError(f"hyperfine failed for {cmd}: {r.stderr[:2000]}")
    data = json.loads(Path(export).read_text())
    # hyperfine 2.x export: results[0].measurements[i]
    # .time_wall_clock.value (seconds). (1.x used results[0].times.)
    meas = data["results"][0]["measurements"]
    times_ms = [m["time_wall_clock"]["value"] * 1000.0 for m in meas]
    return times_ms


def make_1000_line_file():
    """Deterministic 1,000-line Python file from flask sources."""
    data_dir = BENCH / "data"
    data_dir.mkdir(parents=True, exist_ok=True)
    out = data_dir / "file1000.py"
    if out.exists() and sum(1 for _ in out.open()) == 1000:
        return out
    lines = []
    for p in sorted((CORPUS / "flask").rglob("*.py")):
        if ".git" in p.parts:
            continue
        lines.extend(p.read_text(errors="replace").splitlines())
        if len(lines) >= 1000:
            break
    out.write_text("\n".join(lines[:1000]) + "\n")
    return out


def outlined_files_and_lines(dir_arg):
    """Files rrg actually outlines for a dir + their bytes/lines.

    Parses rrg --stats stderr (total line) for lines; headers on
    stdout give the exact file set, stat'ed here for bytes.
    """
    r = sh([str(BIN), "--stats", str(dir_arg)])
    assert r.returncode == 0, r.stderr[:500]
    # Header lines look like: <path>  <lang>  <N>L  tier=<tier>  @<hash>
    # (section lines never match: they start with an optional
    # indent plus "[id]").
    header_re = re.compile(r"^(.+?)  \S+  \d+L  tier=\S+  @[0-9a-f]+$")
    files = []
    for ln in r.stdout.splitlines():
        m = header_re.match(ln)
        if m:
            files.append(m.group(1))
    nbytes = sum(Path(f).stat().st_size for f in files)
    nlines = 0
    for f in files:
        with open(f, "rb") as fh:
            nlines += sum(1 for _ in fh)
    return files, nbytes, nlines


def measure_rss(cmd, env=None):
    """Peak RSS (MiB) of one run, via wait4 rusage (children max)."""
    e = dict(os.environ)
    if env:
        e.update(env)
    t0 = time.time()
    pid = os.fork()
    if pid == 0:
        os.execve(cmd[0], cmd, e)
    _, status, ru = os.wait4(pid, 0)
    wall = time.time() - t0
    assert os.WIFEXITED(status) and os.WEXITSTATUS(status) == 0, f"exit {status}"
    return ru.ru_maxrss / 1024.0, wall


def main():
    RESULTS.mkdir(exist_ok=True)
    assert BIN.exists(), "build first: cargo build --release"
    assert HYPERFINE.exists(), "hyperfine not installed"

    # --- cold start: single 1,000-line file -------------------------
    f1000 = make_1000_line_file()
    cold_json = RESULTS / "hyperfine-coldstart.json"
    times = hyperfine_runs([str(BIN), str(f1000)], RUNS, export=cold_json)
    with open(RESULTS / "bench-coldstart.csv", "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(["run", "ms"])
        for i, t in enumerate(times):
            w.writerow([i + 1, f"{t:.3f}"])
    print(f"cold-start 1000-line file: n={len(times)} "
          f"mean={statistics.mean(times):.2f}ms median={statistics.median(times):.2f}ms "
          f"p95={p95(times):.2f}ms min={min(times):.2f}ms max={max(times):.2f}ms "
          f"target_p95<20ms: {'PASS' if p95(times) < 20 else 'FAIL'}")

    # --- 100k LOC directory, per tier + thread scaling --------------
    dirs = [CORPUS / "flask", CORPUS / "preact"]
    files, nbytes, nlines = [], 0, 0
    for d in dirs:
        fs, b, l = outlined_files_and_lines(d)
        files += fs
        nbytes += b
        nlines += l
    print(f"corpus flask+preact: {len(files)} files, {nlines} lines, {nbytes/1e6:.2f} MB")
    dir_rows = []
    for tier in ["treesitter", "profile", "generic"]:
        for threads in [1, 2, 4]:
            j = RESULTS / f"hyperfine-dir-{tier}-t{threads}.json"
            times = hyperfine_runs(
                [str(BIN), "--tier", tier, str(CORPUS / "flask"), str(CORPUS / "preact")],
                DIR_RUNS, warmup=2,
                env={"RAYON_NUM_THREADS": str(threads)}, export=j)
            mean_s = statistics.mean(times) / 1000.0
            med_s = statistics.median(times) / 1000.0
            p95_s = p95(times) / 1000.0
            dir_rows.append([tier, threads, len(times),
                             f"{mean_s:.3f}", f"{med_s:.3f}", f"{p95_s:.3f}",
                             f"{nbytes / 1e6 / mean_s:.2f}", f"{nlines / mean_s:.0f}"])
            print(f"dir tier={tier} threads={threads}: n={len(times)} "
                  f"mean={mean_s:.3f}s median={med_s:.3f}s p95={p95_s:.3f}s "
                  f"{nbytes/1e6/mean_s:.2f} MB/s {nlines/mean_s:.0f} LOC/s")
    with open(RESULTS / "bench-dir.csv", "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(["tier", "threads", "runs", "mean_s", "median_s", "p95_s", "mb_per_s", "loc_per_s"])
        w.writerows(dir_rows)

    # --- peak RSS on the 100k LOC run (one run per tier) ------------
    rss_rows = []
    for tier in ["treesitter", "profile", "generic"]:
        rss, wall = measure_rss(
            [str(BIN), "--tier", tier, str(CORPUS / "flask"), str(CORPUS / "preact")])
        rss_rows.append([tier, f"{rss:.1f}", f"{wall:.3f}"])
        print(f"rss tier={tier}: peak={rss:.1f} MiB wall={wall:.3f}s target<100MiB: "
              f"{'PASS' if rss < 100 else 'FAIL'}")
    with open(RESULTS / "bench-rss.csv", "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(["tier", "peak_rss_mib", "wall_s"])
        w.writerows(rss_rows)

    # --- rrg get latency --------------------------------------------
    get_json = RESULTS / "hyperfine-get.json"
    times = hyperfine_runs([str(BIN), "get", str(f1000), "2"], RUNS, export=get_json)
    with open(RESULTS / "bench-get.csv", "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(["run", "ms"])
        for i, t in enumerate(times):
            w.writerow([i + 1, f"{t:.3f}"])
    print(f"rrg get: n={len(times)} mean={statistics.mean(times):.2f}ms "
          f"median={statistics.median(times):.2f}ms p95={p95(times):.2f}ms")

    # --- binary size -------------------------------------------------
    unstripped = BIN.stat().st_size
    stripped = ROOT / ".tmp" / "rrg-stripped"
    stripped.parent.mkdir(exist_ok=True)
    sh(["cp", str(BIN), str(stripped)])
    sh(["strip", str(stripped)])
    stripped_size = stripped.stat().st_size
    print(f"binary: unstripped={unstripped} bytes ({unstripped/1e6:.2f} MB), "
          f"stripped={stripped_size} bytes ({stripped_size/1e6:.2f} MB)")
    (RESULTS / "bench-binary.txt").write_text(
        f"unstripped_bytes={unstripped}\nstripped_bytes={stripped_size}\n")
    print("wrote results/*.csv + results/bench-binary.txt")


if __name__ == "__main__":
    main()
