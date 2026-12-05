#!/usr/bin/env python3
"""Measure wall time and peak child RSS for a command, N runs, report median.
Peak RSS via resource.getrusage(RUSAGE_CHILDREN).ru_maxrss (KiB on Linux).
Usage: measure_startup.py <runs> <cmd...>  (writes one JSON line per run to stdout)
"""
import subprocess, sys, time, resource, statistics, json

def main():
    runs = int(sys.argv[1])
    cmd = sys.argv[2:]
    times = []
    rss = []
    for i in range(runs):
        t0 = time.perf_counter()
        p = subprocess.run(cmd, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        t1 = time.perf_counter()
        ru = resource.getrusage(resource.RUSAGE_CHILDREN)
        times.append((t1 - t0) * 1000.0)  # ms
        rss.append(ru.ru_maxrss)  # KiB (max over all children so far; monotonic)
    # ru_maxrss is cumulative-max, so per-run RSS is not isolated; instead
    # report the max RSS observed (the peak child) and the median wall time.
    print(json.dumps({
        "cmd": cmd, "runs": runs,
        "wall_ms_median": round(statistics.median(times), 2),
        "wall_ms_min": round(min(times), 2),
        "wall_ms_max": round(max(times), 2),
        "peak_rss_kib_max": max(rss),
        "peak_rss_mib_max": round(max(rss) / 1024.0, 2),
    }))

if __name__ == "__main__":
    main()
