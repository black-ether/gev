#!/usr/bin/env python3
"""E5 — token efficiency: outline tokens / file tokens (chars/4 proxy)
at depths 1, 2 and 3, per language and overall.

Method: one text-mode `rrg -d N` run per depth over the whole corpus
(one invocation per repo dir per depth); stdout is split into
per-file chunks at the header lines (`<path>  <lang>  <N>L  tier=…
@hash`). Outline tokens = chars of the chunk (header included — the
model reads it) / 4. File tokens = chars of the file / 4 (raw bytes
decoded lossily, matching what rrg reads).

Files rrg skips (binary, over --max-file-bytes) have no chunk and are
counted as skipped, not as zero.

Outputs: results/e5-per-file.csv, results/e5-summary.csv,
results/e5-summary.md.
"""
import csv
import re
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import RESULTS, CORPUS, run_rrg, tokens_proxy

HEADER = re.compile(r"^(.+?)  (\S+)  (\d+)L  tier=\S+  @[0-9a-f]+$")
REPOS = ["flask", "preact", "redis", "ripgrep", "task", "_extras"]


def split_chunks(stdout):
    """Yield (path, lang, chunk_text) per file header."""
    chunks, cur = [], None
    for line in stdout.splitlines(keepends=True):
        m = HEADER.match(line.rstrip("\n"))
        if m:
            if cur:
                chunks.append(cur)
            cur = [m.group(1), m.group(2), line]
        elif cur is not None:
            cur[2] += line
    if cur:
        chunks.append(cur)
    return [(p, lang, txt) for p, lang, txt in chunks]


per_file = {}   # path -> {lang, file_tokens, d1, d2, d3}
skipped = defaultdict(int)
for depth in (1, 2, 3):
    for repo in REPOS:
        r = run_rrg(["-d", str(depth), str(CORPUS / repo)])
        if r.returncode != 0:
            print(f"WARN depth={depth} repo={repo} rc={r.returncode}",
                  file=sys.stderr)
        for line in r.stderr.splitlines():
            if "skipped:" in line:
                skipped[repo] += 1
        for path, lang, chunk in split_chunks(r.stdout):
            entry = per_file.setdefault(path, {"lang": lang})
            entry[f"outline_tokens_d{depth}"] = tokens_proxy(chunk)
    print(f"depth {depth} done", file=sys.stderr)

rows = []
for path, e in sorted(per_file.items()):
    fchars = Path(path).read_bytes()
    # rrg reads lossy UTF-8; chars/4 on the decoded text matches.
    ftext = fchars.decode("utf-8", errors="replace")
    ftok = tokens_proxy(ftext)
    row = {"file": path, "lang": e["lang"],
           "file_tokens": round(ftok, 1)}
    for depth in (1, 2, 3):
        otok = e.get(f"outline_tokens_d{depth}")
        row[f"outline_tokens_d{depth}"] = (round(otok, 1)
                                           if otok is not None else None)
        row[f"ratio_d{depth}"] = (round(otok / ftok, 4)
                                  if otok is not None and ftok else None)
    rows.append(row)
with open(RESULTS / "e5-per-file.csv", "w", newline="") as fh:
    w = csv.DictWriter(fh, fieldnames=list(rows[0].keys()))
    w.writeheader()
    w.writerows(rows)

agg = defaultdict(lambda: {"files": 0, "file_tokens": 0.0,
                           "d1": 0.0, "d2": 0.0, "d3": 0.0})
for row in rows:
    a = agg[row["lang"]]
    a["files"] += 1
    a["file_tokens"] += row["file_tokens"]
    for depth in (1, 2, 3):
        if row[f"outline_tokens_d{depth}"] is not None:
            a[f"d{depth}"] += row[f"outline_tokens_d{depth}"]
summary = []
for lang in sorted(agg):
    a = agg[lang]
    summary.append({"lang": lang, "files": a["files"],
                    "file_tokens": round(a["file_tokens"], 1),
                    "ratio_d1": round(a["d1"] / a["file_tokens"], 4),
                    "ratio_d2": round(a["d2"] / a["file_tokens"], 4),
                    "ratio_d3": round(a["d3"] / a["file_tokens"], 4)})
tot_ft = sum(a["file_tokens"] for a in agg.values())
tot = {f"d{d}": sum(a[f"d{d}"] for a in agg.values()) for d in (1, 2, 3)}
with open(RESULTS / "e5-summary.csv", "w", newline="") as fh:
    w = csv.DictWriter(fh, fieldnames=list(summary[0].keys()))
    w.writeheader()
    w.writerows(summary)

lines = ["# E5 — token efficiency (outline tokens / file tokens, chars/4)",
         "",
         f"Overall: depth 1 = {tot['d1']/tot_ft:.4f}, depth 2 = "
         f"{tot['d2']/tot_ft:.4f}, depth 3 = {tot['d3']/tot_ft:.4f} "
         f"({len(rows)} files, {tot_ft:,.0f} file tokens).",
         f"Skipped files (binary / oversized, no outline): "
         f"{dict(sorted(skipped.items()))}.",
         "",
         "| lang | files | file tokens | ratio d1 | ratio d2 | ratio d3 |",
         "|---|---|---|---|---|---|"]
for s in summary:
    lines.append(f"| {s['lang']} | {s['files']} | {s['file_tokens']} | "
                 f"{s['ratio_d1']} | {s['ratio_d2']} | {s['ratio_d3']} |")
lines += ["",
          "Ratios are pooled (total outline tokens / total file tokens), "
          "not means of per-file ratios. Outline tokens include the "
          "per-file header line. Depth 3 can exceed depth 2 by little "
          "because most files have no sections below depth 2.",
          "",
          "File set: 2,794 files — the directory-walk set. The 192 files "
          "E3/E2 see but E5 does not are hidden files/dirs (`.github/`, "
          "`.devcontainer/`, `.gitignore` files themselves), which rrg's "
          "directory walk skips by design; E3/E2 passed explicit file "
          "paths, which bypass that skip.",
          "",
          "Ratios above 1.0 (yaml d3 1.22, html d3 1.29, css d3 1.02, "
          "sql d2 1.07): for data files the generic tier emits one "
          "outline line per key/line, and each outline line is padded "
          "to 46 columns before the range — so a deep outline of a "
          "short-line data file is LONGER than the file. The outline "
          "only saves tokens on code; on data files it costs tokens.",
          ""]
(RESULTS / "e5-summary.md").write_text("\n".join(lines) + "\n")
print("\n".join(lines))
