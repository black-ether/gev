#!/usr/bin/env python3
"""E1 hand-check sample: dump 50 tier-1 sections (5 per language) with
source context so a human can judge whether each boundary is right.

Tier 1 is pseudo-ground-truth; this sample measures its error rate.
Verdicts are recorded by hand in results/e1-handcheck.csv afterwards
(the dump lists the sample order; the CSV is the record).
"""
import random
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import RESULTS, DEF_KINDS, flatten, rrg_json

CANDIDATES = []
for p in sorted((Path(__file__).resolve().parent / "corpus").rglob("*")):
    if p.is_file() and ".git" not in p.parts and p.suffix.lower() in {
            ".rs", ".py", ".js", ".jsx", ".ts", ".tsx", ".go", ".c", ".h",
            ".cpp", ".cc", ".cxx", ".hpp", ".hh", ".java", ".rb", ".sh"}:
        CANDIDATES.append(p)

outlines, _ = rrg_json(CANDIDATES, depth=2, tier="treesitter")
by_lang = defaultdict(list)
for o in outlines:
    if o["tier"] != "treesitter":
        continue
    for depth, s in flatten(o["sections"], max_depth=2):
        if s["kind"] in DEF_KINDS and not s.get("synthetic") \
                and s["end_line"] - s["start_line"] >= 2:
            by_lang[o["lang"]].append((o["path"], s))

rng = random.Random(20261130)
sample = []
for lang in sorted(by_lang):
    pool = by_lang[lang]
    rng.shuffle(pool)
    # Prefer distinct files.
    picked, seen_files = [], set()
    for path, s in pool:
        if path in seen_files:
            continue
        picked.append((lang, path, s))
        seen_files.add(path)
        if len(picked) == 6:
            break
    if len(picked) < 6:  # small language: allow repeats
        for path, s in pool:
            if (lang, path, s) not in picked:
                picked.append((lang, path, s))
            if len(picked) == 6:
                break
    sample.extend(picked)
# Top up to 50 from the largest pools (distinct files first).
if len(sample) < 50:
    rest = []
    for lang in sorted(by_lang, key=lambda l: -len(by_lang[l])):
        for path, s in by_lang[lang]:
            if (lang, path, s) not in sample:
                rest.append((lang, path, s))
    rng.shuffle(rest)
    sample.extend(rest[:50 - len(sample)])

lines = ["E1 hand-check sample: 50 tier-1 sections (5 per language).",
         "Verdict key: ok | start-off | end-off | both-off | wrong-kind |",
         "missing-part (section omits part of the definition).",
         ""]
rows = []
for i, (lang, path, s) in enumerate(sample, 1):
    src = Path(path).read_text(errors="replace").splitlines()
    lo = max(1, s["start_line"] - 8)
    hi = min(len(src), s["end_line"] + 3)
    lines.append(f"=== [{i}] {lang} {path}  id={s['id']} kind={s['kind']} "
                 f"L{s['start_line']}-{s['end_line']} :: {s['description']}")
    for n in range(lo, hi + 1):
        mark = ">>>" if s["start_line"] <= n <= s["end_line"] else "   "
        lines.append(f"{mark} {n:6d} | {src[n-1]}")
    lines.append("")
    rows.append({"n": i, "lang": lang, "file": path, "id": s["id"],
                 "kind": s["kind"], "start_line": s["start_line"],
                 "end_line": s["end_line"],
                 "description": s["description"], "verdict": "",
                 "note": ""})
(RESULTS / "e1-handcheck.txt").write_text("\n".join(lines) + "\n")
import csv
with open(RESULTS / "e1-handcheck.csv", "w", newline="") as fh:
    w = csv.DictWriter(fh, fieldnames=list(rows[0].keys()))
    w.writeheader()
    w.writerows(rows)
print(f"sampled {len(rows)} sections across {len(by_lang)} languages")
for r in rows:
    print(r["n"], r["lang"], r["file"], r["id"], r["kind"],
          f"L{r['start_line']}-{r['end_line']}")
