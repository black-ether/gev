#!/usr/bin/env python3
"""E3 — coverage statistics over the whole corpus (auto tier).

One `rrg --json --stats -d 99` run over every corpus file. Per
language (rrg lang id): files, lines, non-blank lines, synthetic gap
share (pooled: gap lines / non-blank lines), section counts, median
and max section length (pooled over all sections, from the JSON
trees), splits, merges, tier distribution, error-region share
(pooled). Stats fields come from rrg's Stats; section lengths from
the section trees themselves (Stats only carries a per-file median).

Outputs: results/e3-per-file.csv, results/e3-summary.csv,
results/e3-summary.md.
"""
import csv
import statistics
import sys
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import RESULTS, CORPUS, DEF_KINDS, flatten, rrg_json

# Depth-1 sections that are not named definitions (and not the imports
# group) are "unstructured top-level code": globals, #defines, stray
# statements, prose. Their non-blank-line share is the broader
# coverage number behind the narrow synthetic-gap share.

FILES = [p for p in sorted(CORPUS.rglob("*"))
         if p.is_file() and ".git" not in p.parts]
outlines, r = rrg_json(FILES, depth=99, tier="auto")
print(f"outlined {len(outlines)} / {len(FILES)} files (rc={r.returncode})",
      file=sys.stderr)

per_file = []
agg = defaultdict(lambda: {"files": 0, "total_lines": 0, "non_blank": 0,
                           "gap_lines": 0, "sections": 0, "lengths": [],
                           "splits": 0, "merges": 0, "error_lines": 0,
                           "tiers": Counter(), "max_len": 0})
for o in outlines:
    st = o["stats"]
    lang = o["lang"]
    a = agg[lang]
    a["files"] += 1
    a["total_lines"] += st["total_lines"]
    a["non_blank"] += st["non_blank_lines"]
    a["gap_lines"] += st["synthetic_gap_lines"]
    a["sections"] += st["total_sections"]
    a["splits"] += st["splits"]
    a["merges"] += st["merges"]
    a["error_lines"] += st["error_region_lines"]
    a["tiers"][st["tier"]] += 1
    lengths = [s["end_line"] - s["start_line"] + 1
               for _, s in flatten(o["sections"], max_depth=99)]
    a["lengths"].extend(lengths)
    a["max_len"] = max(a["max_len"], max(lengths) if lengths else 0)
    # Depth-1 filler: non-blank lines in top-level sections that are
    # not named definitions or the imports group.
    src_lines = Path(o["path"]).read_text(
        errors="replace").splitlines()
    filler = 0
    for s in o["sections"]:
        if s["kind"] in DEF_KINDS or s["kind"] == "imports":
            continue
        filler += sum(1 for n in range(s["start_line"] - 1,
                                       min(s["end_line"], len(src_lines)))
                      if src_lines[n].strip())
    a["filler_lines"] = a.get("filler_lines", 0) + filler
    a["filler_files"] = a.get("filler_files", 0) + 1
    per_file.append({"file": o["path"], "lang": lang, "tier": st["tier"],
                     "total_lines": st["total_lines"],
                     "non_blank_lines": st["non_blank_lines"],
                     "sections": st["total_sections"],
                     "sections_by_depth": ",".join(
                         str(x) for x in st["sections_by_depth"]),
                     "median_section_len": st["median_section_len"],
                     "max_section_len": st["max_section_len"],
                     "synthetic_gap_lines": st["synthetic_gap_lines"],
                     "synthetic_gap_share": round(
                         st["synthetic_gap_line_share"], 4),
                     "depth1_filler_lines": filler,
                     "depth1_filler_share": round(
                         filler / st["non_blank_lines"], 4)
                     if st["non_blank_lines"] else None,
                     "splits": st["splits"], "merges": st["merges"],
                     "error_region_lines": st["error_region_lines"],
                     "error_region_share": round(
                         st["error_region_line_share"], 4),
                     "parse_time_ms": round(st["parse_time_ms"], 3)})
with open(RESULTS / "e3-per-file.csv", "w", newline="") as fh:
    w = csv.DictWriter(fh, fieldnames=list(per_file[0].keys()))
    w.writeheader()
    w.writerows(per_file)

summary = []
for lang in sorted(agg):
    a = agg[lang]
    summary.append({
        "lang": lang, "files": a["files"],
        "total_lines": a["total_lines"],
        "non_blank_lines": a["non_blank"],
        "sections": a["sections"],
        "sections_per_file": round(a["sections"] / a["files"], 2),
        "median_section_len": round(statistics.median(a["lengths"]), 1)
        if a["lengths"] else None,
        "max_section_len": a["max_len"],
        "synthetic_gap_lines": a["gap_lines"],
        "synthetic_gap_share": round(a["gap_lines"] / a["non_blank"], 4)
        if a["non_blank"] else None,
        "depth1_filler_share": round(a["filler_lines"] / a["non_blank"], 4)
        if a["non_blank"] else None,
        "splits": a["splits"], "merges": a["merges"],
        "error_region_lines": a["error_lines"],
        "error_region_share": round(a["error_lines"] / a["total_lines"], 4)
        if a["total_lines"] else None,
        "tiers": ";".join(f"{t}:{c}"
                          for t, c in sorted(a["tiers"].items()))})
with open(RESULTS / "e3-summary.csv", "w", newline="") as fh:
    w = csv.DictWriter(fh, fieldnames=list(summary[0].keys()))
    w.writeheader()
    w.writerows(summary)

tot_files = sum(a["files"] for a in agg.values())
tot_lines = sum(a["total_lines"] for a in agg.values())
tot_nb = sum(a["non_blank"] for a in agg.values())
tot_gap = sum(a["gap_lines"] for a in agg.values())
tot_sec = sum(a["sections"] for a in agg.values())
tot_err = sum(a["error_lines"] for a in agg.values())
all_lengths = [l for a in agg.values() for l in a["lengths"]]
lines = ["# E3 — coverage statistics (whole corpus, auto tier)",
         "",
         f"{tot_files} files, {tot_lines} lines "
         f"({tot_nb} non-blank), {tot_sec} sections.",
         f"Pooled synthetic gap share: {tot_gap}/{tot_nb} = "
         f"{tot_gap/tot_nb:.4f} of non-blank lines live in synthetic gap "
         "sections. Pooled error-region share: "
         f"{tot_err}/{tot_lines} = {tot_err/tot_lines:.4f}.",
         f"Pooled median section length: "
         f"{statistics.median(all_lengths)} lines; max: "
         f"{max(all_lengths)} lines.",
         "",
         "| lang | files | lines | sections | sec/file | median len | "
         "max len | gap share | filler share | splits | merges | "
         "err share | tiers |",
         "|---|---|---|---|---|---|---|---|---|---|---|---|---|"]
for s in summary:
    lines.append(f"| {s['lang']} | {s['files']} | {s['total_lines']} | "
                 f"{s['sections']} | {s['sections_per_file']} | "
                 f"{s['median_section_len']} | {s['max_section_len']} | "
                 f"{s['synthetic_gap_share']} | {s['depth1_filler_share']} | "
                 f"{s['splits']} | "
                 f"{s['merges']} | {s['error_region_share']} | "
                 f"{s['tiers']} |")
lines += ["",
          "Notes: gap share is the share of non-blank lines covered by "
          "synthetic gap sections (the narrow Stats number — holes the "
          "tiers left unfilled). Filler share is the broader number: "
          "non-blank lines in depth-1 sections that are not named "
          "definitions or the imports group (globals, `#define`s, stray "
          "statements, prose). Most inter-definition code lands in "
          "non-synthetic `code` leaves, so the gap share is small even "
          "where the filler share is large (C headers: gap 0.015, "
          "filler ~0.5). `unknown` is mostly test-data / golden files "
          "with no extension; `yaml` is mostly lockfiles. Error-region "
          "share is 0 for tiers without a parser.",
          ""]
(RESULTS / "e3-summary.md").write_text("\n".join(lines) + "\n")
print("\n".join(lines))
