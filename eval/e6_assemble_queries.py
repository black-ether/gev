#!/usr/bin/env python3
"""E6: resolve the hand-written "how does X work" queries to ground
truth (file + rrg section id at depth <= 2) and assemble
eval/e6-queries.json from the selected "where" candidates plus the
"how" queries. Fails loudly if a GT function is not found in the
outline. Distractors for "how" queries use the same rule as the
"where" builder (9 same-language files, same repo, seed 42).
"""
import json
import random
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import CORPUS, flatten, rrg_json

EVAL = Path(__file__).resolve().parent
FILES = [p for p in sorted(CORPUS.rglob("*"))
         if p.is_file() and ".git" not in p.parts]
outlines, _ = rrg_json(FILES, depth=2, tier="auto")
by_file = {o["path"]: o for o in outlines}
by_repo_lang = defaultdict(list)
for o in outlines:
    repo = Path(o["path"]).relative_to(CORPUS).parts[0]
    by_repo_lang[(repo, o["lang"])].append(o["path"])
rng = random.Random(42)

# (query, repo, file suffix, function name, split, line_hint)
HOW = [
    ("How does Flask dispatch a request URL to a view function?",
     "flask", "src/flask/app.py", "full_dispatch_request", "dev", None),
    ("How does Redis pick a victim key when memory is full?",
     "redis", "src/evict.c", "performEvictions", "dev", None),
    ("How does Preact update the real DOM to match a new virtual DOM tree?",
     "preact", "src/diff/index.js", "diff", "dev", None),
    ("How does Flask register a URL route on the app?",
     "flask", "src/flask/sansio/scaffold.py", "add_url_rule", "test", None),
    ("How does Flask load configuration values from a Python object?",
     "flask", "src/flask/config.py", "from_object", "test", None),
    ("How does ripgrep print a match as JSON?",
     "ripgrep", "crates/printer/src/json.rs", "sink", "test", None),
    ("How does ripgrep decide whether a path matches a gitignore rule?",
     "ripgrep", "crates/ignore/src/gitignore.rs", "matched", "test", None),
    ("How does Task resolve a variable reference like {{.VAR}} in a task?",
     "task", "internal/templater/templater.go", "ResolveRef", "test", None),
    ("How does Redis rewrite the append-only file in the background?",
     "redis", "src/aof.c", "rewriteAppendOnlyFileBackground", "test", None),
    ("How does Flask open a session from the session cookie?",
     "flask", "src/flask/sessions.py", "open_session", "test", 323),
    ("How does Preact implement the useState hook?",
     "preact", "hooks/src/index.js", "useState", "test", None),
    ("How does a Redis cluster node process a gossip packet from a peer?",
     "redis", "src/cluster_legacy.c", "clusterProcessPacket", "test", None),
    ("How does Redis save an RDB snapshot in the background?",
     "redis", "src/rdb.c", "rdbSaveBackground", "test", None),
]

queries = []
# Selected "where" candidates (indices into e6-where-candidates.json).
WHERE_DEV = [30, 70, 2, 98, 13, 103, 95]
WHERE_TEST = [0, 8, 12, 19, 27, 31, 40, 46, 50, 58, 66,
              5, 42, 61, 115, 51, 114, 16, 37, 62, 90, 20]
where = json.loads((EVAL / "e6-where-candidates.json").read_text())
for idx, split in ([(i, "dev") for i in WHERE_DEV] +
                   [(i, "test") for i in WHERE_TEST]):
    c = dict(where[idx])
    c["split"] = split
    queries.append(c)

for q, repo, suffix, fname, split, line_hint in HOW:
    fpath = str(CORPUS / repo / suffix)
    o = by_file.get(fpath)
    assert o is not None, f"file not outlined: {fpath}"
    flat = flatten(o["sections"], max_depth=2)
    cands = [(d, s) for d, s in flat if fname in s["description"]]
    assert cands, f"GT function {fname} not in outline of {fpath}"
    # Prefer a def-kind section; take the deepest.
    defs = [(d, s) for d, s in cands if s["kind"] in
            {"fn", "method", "class", "function"}]
    pool_c = defs or cands
    if line_hint is not None:
        pool_c = sorted(pool_c,
                        key=lambda ds: abs(ds[1]["start_line"] - line_hint))
        d, s = pool_c[0]
    else:
        d, s = max(pool_c, key=lambda ds: ds[0])
    pool = [p for p in by_repo_lang[(repo, o["lang"])] if p != fpath]
    rng.shuffle(pool)
    queries.append({"type": "how", "query": q, "symbol": fname,
                    "repo": repo, "gt_file": fpath,
                    "gt_section_id": s["id"], "gt_kind": s["kind"],
                    "gt_start": s["start_line"], "gt_end": s["end_line"],
                    "gt_description": s["description"],
                    "distractors": pool[:9], "split": split})
    print(f"how ok {fname} -> {suffix}#{s['id']} ({s['kind']})")

queries.sort(key=lambda q: (q["split"], q["type"], q["symbol"]))
for i, q in enumerate(queries):
    q["qid"] = f"e6-{i+1:02d}"
(EVAL / "e6-queries.json").write_text(json.dumps(queries, indent=1))
n_dev = sum(1 for q in queries if q["split"] == "dev")
n_test = sum(1 for q in queries if q["split"] == "test")
print(f"wrote {len(queries)} queries ({n_dev} dev, {n_test} test)")
for q in queries:
    print(q["qid"], q["split"], q["type"], q["symbol"], "->",
          Path(q["gt_file"]).name + "#" + str(q["gt_section_id"]))
