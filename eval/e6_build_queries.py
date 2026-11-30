#!/usr/bin/env python3
"""E6 query builder: propose "where is X defined" queries.

For each candidate symbol (ctags function/class/struct tag), the
ground truth is the rrg section in the same file whose range contains
the tag line and whose description contains the symbol name (def
kinds preferred). A query is accepted only if the symbol name occurs
in exactly ONE file of its 10-file candidate set (ground-truth file
+ 9 same-language distractors from the same repo, seed 42), so the
answer is unambiguous. Output: eval/e6-where-candidates.json for
hand selection into eval/e6-queries.json.
"""
import json
import random
import subprocess
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import CORPUS, DEF_KINDS, flatten, rrg_json

CTAGS = Path.home() / ".local" / "bin" / "ctags"
REPOS = {"flask": "flask", "preact": "preact", "redis": "redis",
         "ripgrep": "ripgrep", "task": "task"}
rng = random.Random(42)

FILES = [p for p in sorted(CORPUS.rglob("*"))
         if p.is_file() and ".git" not in p.parts]
outlines, _ = rrg_json(FILES, depth=2, tier="auto")
by_file = {o["path"]: o for o in outlines}
by_repo_lang = defaultdict(list)
for o in outlines:
    repo = Path(o["path"]).relative_to(CORPUS).parts[0]
    by_repo_lang[(repo, o["lang"])].append(o["path"])

r = subprocess.run([str(CTAGS), "--excmd=number", "--fields=+n+l",
                    "--sort=no", "-f", "-"] + [str(p) for p in FILES],
                   capture_output=True, text=True)
tags = []
for line in r.stdout.splitlines():
    parts = line.split("\t")
    if len(parts) < 4:
        continue
    tags.append({"name": parts[0], "file": parts[1],
                 "line": int(parts[2].rstrip(';"')), "kind": parts[3]})
# Only definition-like ctags kinds, names of length >= 4.
tags = [t for t in tags if t["kind"] in "fcmst" and len(t["name"]) >= 4
        and t["file"] in by_file]
rng.shuffle(tags)

candidates = []
seen_names = set()
for t in tags:
    if len(candidates) >= 120:
        break
    if t["name"] in seen_names:
        continue
    o = by_file[t["file"]]
    repo = Path(t["file"]).relative_to(CORPUS).parts[0]
    # Ground-truth section: smallest def section containing the line
    # whose description contains the name.
    flat = flatten(o["sections"], max_depth=2)
    cands = [(d, s) for d, s in flat
             if s["start_line"] <= t["line"] <= s["end_line"]
             and t["name"] in s["description"]]
    defs = [(d, s) for d, s in cands if s["kind"] in DEF_KINDS]
    pick = defs or cands
    if not pick:
        continue
    d, s = max(pick, key=lambda ds: ds[0])
    # Candidate set: GT file + 9 same-lang distractors, same repo.
    pool = [p for p in by_repo_lang[(repo, o["lang"])]
            if p != t["file"]]
    rng.shuffle(pool)
    distractors = pool[:9]
    cand_files = [t["file"]] + distractors
    # Uniqueness: symbol name appears in exactly one candidate file's
    # outline text (descriptions + comments).
    hits = 0
    for f in cand_files:
        oo = by_file[f]
        text = " ".join(x["description"] + " " + (x["comment"] or "")
                        for _, x in flatten(oo["sections"], max_depth=2))
        if t["name"] in text:
            hits += 1
    if hits != 1:
        continue
    seen_names.add(t["name"])
    candidates.append({
        "type": "where", "query": f"Where is {t['name']} defined?",
        "symbol": t["name"], "repo": repo, "gt_file": t["file"],
        "gt_section_id": s["id"], "gt_kind": s["kind"],
        "gt_start": s["start_line"], "gt_end": s["end_line"],
        "gt_description": s["description"],
        "distractors": distractors})
    print(f"ok {t['name']} ({o['lang']}, {repo}) -> "
          f"{Path(t['file']).name}#{s['id']}")

out = Path(__file__).resolve().parent / "e6-where-candidates.json"
out.write_text(json.dumps(candidates, indent=1))
print(f"wrote {len(candidates)} candidates to {out}")
