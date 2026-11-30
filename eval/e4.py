#!/usr/bin/env python3
"""E4 — self-containment: does a fetched section re-parse standalone?

Method: outline the corpus at full depth; for every file whose auto
tier is treesitter, fetch EVERY section with `rrg get --raw` (one
invocation per file), write each section's text to a temp file with
the source extension, then run `rrg --json --stats` over the temp
dir — i.e. re-parse each section with the same tree-sitter tier — and
report the share with tier==treesitter and zero error-region lines.

Excluded from the metric (recorded, not hidden): `part k/n` split
sections (fragments by construction, not complete units). Sections
whose re-parse falls back to generic/profile (e.g. a comment-only
section with no sections to find) are "not parse-checked", counted
separately — they are neither passes nor failures.

Reported by language, by depth (1 = top-level, 2+ = nested), and by
kind class (definition vs other). Nested sections carry a caveat: a
method re-parsed outside its class/impl can fail for grammatical
reasons (e.g. `&self` outside an impl in Rust), so depth-1 is the
primary self-containment number.

Outputs: results/e4-sections.csv (one row per fetched section),
results/e4-summary.csv, results/e4-summary.md. Temp section files
live in .tmp/e4-sections/ (not committed).
"""
import csv
import re
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (RESULTS, CORPUS, ROOT, DEF_KINDS, flatten,
                    rrg_json, run_rrg)

TMP = ROOT / ".tmp" / "e4-sections"
TMP.mkdir(parents=True, exist_ok=True)
SEP = re.compile(r"^--- (.+)#(\d+) L(\d+)(?:-(\d+))? ---$")  # single-line
# sections print `L5` with no `-end` part

FILES = [p for p in sorted(CORPUS.rglob("*"))
         if p.is_file() and ".git" not in p.parts]
outlines, r = rrg_json(FILES, depth=99, tier="auto")
print(f"outlined {len(outlines)} files", file=sys.stderr)

manifest = []   # rows written to e4-sections.csv
n_fetched = n_part_excluded = 0
get_failures = []
idx = 0
for o in outlines:
    if o["tier"] != "treesitter":
        continue
    src = Path(o["path"])
    flat = flatten(o["sections"], max_depth=99)
    want = [(d, s) for d, s in flat if not s["kind"].startswith("part ")]
    n_part_excluded += sum(1 for d, s in flat
                           if s["kind"].startswith("part "))
    if not want:
        continue
    ids = [str(s["id"]) for _, s in want]
    g = run_rrg(["get", "--raw", str(src)] + ids)
    if g.returncode != 0:
        get_failures.append((str(src), g.returncode, g.stderr[:200]))
    # Split stdout at separators.
    blocks = {}
    cur = None
    for line in g.stdout.splitlines():
        m = SEP.match(line)
        if m:
            cur = int(m.group(2))
            blocks[cur] = []
        elif cur is not None:
            blocks[cur].append(line)
    for depth, s in want:
        idx += 1
        text = blocks.get(s["id"])
        dest = TMP / f"{idx:06d}{src.suffix}"
        if text is None:
            manifest.append({"file": str(src), "id": s["id"],
                             "kind": s["kind"], "depth": depth,
                             "start_line": s["start_line"],
                             "end_line": s["end_line"],
                             "fetched": False, "tmp": "",
                             "reparse_tier": "", "error_region_lines": "",
                             "parses_clean": ""})
            continue
        dest.write_text("\n".join(text) + "\n")
        n_fetched += 1
        manifest.append({"file": str(src), "id": s["id"],
                         "kind": s["kind"], "depth": depth,
                         "start_line": s["start_line"],
                         "end_line": s["end_line"],
                         "fetched": True, "tmp": str(dest),
                         "reparse_tier": "", "error_region_lines": "",
                         "parses_clean": ""})
    if idx % 10000 < len(want):
        print(f"  ...{idx} sections staged", file=sys.stderr)
print(f"fetched {n_fetched} sections; part sections excluded: "
      f"{n_part_excluded}; get failures: {len(get_failures)}",
      file=sys.stderr)

# Re-parse the temp dir in one rrg run.
reparsed, rr = rrg_json([TMP], depth=1, tier="auto")
print(f"re-parsed {len(reparsed)} temp files (rc={rr.returncode})",
      file=sys.stderr)
by_tmp = {o["path"]: o for o in reparsed}
for row in manifest:
    if not row["fetched"]:
        continue
    o = by_tmp.get(row["tmp"])
    if o is None:
        row["reparse_tier"] = "missing"
        continue
    row["reparse_tier"] = o["tier"]
    row["error_region_lines"] = o["stats"]["error_region_lines"]
    row["parses_clean"] = (o["tier"] == "treesitter"
                           and o["stats"]["error_region_lines"] == 0)

with open(RESULTS / "e4-sections.csv", "w", newline="") as fh:
    w = csv.DictWriter(fh, fieldnames=list(manifest[0].keys()))
    w.writeheader()
    w.writerows(manifest)

# Aggregate: by language (rrg lang of the source file), depth class,
# kind class. Language comes from the outlines.
lang_of = {o["path"]: o["lang"] for o in outlines}
agg = defaultdict(lambda: {"n": 0, "clean": 0, "fallback": 0,
                           "missing": 0, "unfetched": 0})


def bucket(row):
    lang = lang_of.get(row["file"], "?")
    depth = "d1" if row["depth"] == 1 else "d2+"
    kclass = "def" if row["kind"] in DEF_KINDS else "other"
    return [(lang, "all"), (lang, depth), (lang, kclass),
            ("ALL", "all"), ("ALL", depth), ("ALL", kclass)]


for row in manifest:
    for key in bucket(row):
        a = agg[key]
        a["n"] += 1
        if not row["fetched"]:
            a["unfetched"] += 1
        elif row["reparse_tier"] == "missing":
            a["missing"] += 1
        elif row["reparse_tier"] != "treesitter":
            a["fallback"] += 1
        elif row["parses_clean"]:
            a["clean"] += 1

summary = []
for (lang, cls), a in sorted(agg.items()):
    checked = a["n"] - a["fallback"] - a["missing"] - a["unfetched"]
    summary.append({"lang": lang, "class": cls, "sections": a["n"],
                    "parse_checked": checked,
                    "parses_clean": a["clean"],
                    "clean_share_of_checked": round(a["clean"] / checked, 4)
                    if checked else None,
                    "fallback_not_checked": a["fallback"],
                    "unfetched": a["unfetched"],
                    "missing_reparse": a["missing"]})
with open(RESULTS / "e4-summary.csv", "w", newline="") as fh:
    w = csv.DictWriter(fh, fieldnames=list(summary[0].keys()))
    w.writeheader()
    w.writerows(summary)

lines = ["# E4 — self-containment (fetched sections re-parsed standalone)",
         "",
         f"Fetched {n_fetched} sections from treesitter-tier files; "
         f"{n_part_excluded} `part k/n` split sections excluded "
         "(fragments by construction). `rrg get` failures: "
         f"{len(get_failures)}.",
         "",
         "Share that parses clean = parses_clean / parse_checked "
         "(sections whose re-parse stayed on tier treesitter). "
         "Fallback rows are sections whose re-parse fell back to "
         "generic/profile and so were not parse-checked.",
         "",
         "| lang | class | sections | parse-checked | clean | "
         "clean share | fallback |",
         "|---|---|---|---|---|---|---|"]
for s in summary:
    lines.append(f"| {s['lang']} | {s['class']} | {s['sections']} | "
                 f"{s['parse_checked']} | {s['parses_clean']} | "
                 f"{s['clean_share_of_checked']} | "
                 f"{s['fallback_not_checked']} |")
lines += ["",
          "Caveat: depth 2+ sections are nested (methods, inner "
          "functions); re-parsing them outside their parent can fail "
          "for grammatical reasons (e.g. `&self` outside an `impl`), "
          "so depth 1 is the primary self-containment number and the "
          "d2+ rows measure fragment re-parse, not section quality.",
          ""]
(RESULTS / "e4-summary.md").write_text("\n".join(lines) + "\n")
print("\n".join(lines))
