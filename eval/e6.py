#!/usr/bin/env python3
"""E6 — the end-task test (mock selector + baselines).

Per query the selector sees a 10-file candidate set: the ground-truth
file + 9 same-language distractors from the same repo (recorded in
eval/e6-queries.json). The candidate outline is depth 2, auto tier,
rendered as one line per section: `<relpath>#<id> <kind>
<description> L<start>-<end> [// comment]`.

Methods (all run through the same BM25 implementation):
  outline : BM25 over the outline lines (one doc per section).
  ctags   : BM25 over a flat ctags-style symbol list for the same 10
            files; each tag maps to the rrg section containing its
            line (def kinds preferred).
  first50 : BM25 over the sections overlapping the first 50 lines of
            each file, with only those lines as the doc text — what a
            selector that read just the file heads could pick.
  whole   : token cost only; hit@k = 1.0 by construction (the GT
            section is in the files), reported as the ceiling.

Metrics: section-hit@1/3/5 and mean tokens the model must read
(chars/4). Per-query traces in results/e6-traces/<qid>.json; the
exact outline each selector saw in <qid>-outline.txt.

The real-LLM leg is eval/e6_llm.py (separate: needs llama-server).
"""
import json
import math
import re
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (RESULTS, CORPUS, ROOT, DEF_KINDS, flatten,
                    rrg_json, tokens_proxy)

EVAL = ROOT / "eval"
TRACES = RESULTS / "e6-traces"
TRACES.mkdir(parents=True, exist_ok=True)
CTAGS = Path.home() / ".local" / "bin" / "ctags"

TOKEN_RE = re.compile(r"[A-Za-z0-9]+")


def tokenize(text):
    toks = []
    for w in TOKEN_RE.findall(text):
        # Split camelCase / PascalCase so `fullDispatch` matches
        # `dispatch`.
        parts = re.sub(r"(?<=[a-z0-9])(?=[A-Z])", " ", w).split()
        for p in parts:
            p = p.lower()
            if len(p) >= 2:
                toks.append(p)
    return toks


class BM25:
    def __init__(self, docs, k1=1.2, b=0.75):
        """docs: list of (key, text)."""
        self.keys = [k for k, _ in docs]
        self.doc_tokens = [tokenize(t) for _, t in docs]
        self.doc_len = [len(t) for t in self.doc_tokens]
        self.avg_len = (sum(self.doc_len) / len(self.doc_len)
                        if self.doc_len else 0)
        n = len(docs)
        df = Counter()
        for toks in self.doc_tokens:
            for t in set(toks):
                df[t] += 1
        self.idf = {t: math.log(1 + (n - d + 0.5) / (d + 0.5))
                    for t, d in df.items()}
        self.k1, self.b = k1, b

    def rank(self, query, top=5):
        qtoks = tokenize(query)
        scores = []
        for i, toks in enumerate(self.doc_tokens):
            tf = Counter(toks)
            dl = self.doc_len[i]
            s = 0.0
            for t in set(qtoks):
                if t not in self.idf:
                    continue
                f = tf.get(t, 0)
                if f == 0:
                    continue
                denom = f + self.k1 * (1 - self.b + self.b * dl /
                                       max(self.avg_len, 1))
                s += self.idf[t] * f * (self.k1 + 1) / denom
            scores.append((s, self.keys[i]))
        scores.sort(key=lambda x: -x[0])
        return [k for _, k in scores[:top]]


def relpath(p):
    return str(Path(p).relative_to(CORPUS))


def main():
    queries = json.loads((EVAL / "e6-queries.json").read_text())
    # Outlines for every file involved (depth 2, auto tier), one run.
    all_files = set()
    for q in queries:
        all_files.add(q["gt_file"])
        all_files.update(q["distractors"])
    outlines, _ = rrg_json(sorted(all_files), depth=2, tier="auto")
    by_file = {o["path"]: o for o in outlines}

    # ctags for the same files (one run).
    r = subprocess.run([str(CTAGS), "--excmd=number", "--fields=+n+l",
                        "--sort=no", "-f", "-"] + sorted(all_files),
                       capture_output=True, text=True)
    tags_by_file = defaultdict(list)
    for line in r.stdout.splitlines():
        parts = line.split("\t")
        if len(parts) < 4:
            continue
        tags_by_file[parts[1]].append(
            {"name": parts[0], "line": int(parts[2].rstrip(';"')),
             "kind": parts[3]})

    results = []
    for q in queries:
        files = [q["gt_file"]] + q["distractors"]
        gt_key = f"{relpath(q['gt_file'])}#{q['gt_section_id']}"
        # --- outline rendering ---
        outline_lines = []
        sections = {}  # key -> (depth, section)
        for f in files:
            o = by_file[f]
            for depth, s in flatten(o["sections"], max_depth=2):
                key = f"{relpath(f)}#{s['id']}"
                sections[key] = (depth, s)
                indent = "  " * (depth - 1)
                line = (f"{indent}{key} {s['kind']} {s['description']} "
                        f"L{s['start_line']}-{s['end_line']}")
                if s.get("comment"):
                    line += f" // {s['comment']}"
                outline_lines.append(line)
        outline_text = "\n".join(outline_lines) + "\n"
        (TRACES / f"{q['qid']}-outline.txt").write_text(
            f"Query: {q['query']}\n\n{outline_text}")
        outline_tokens = tokens_proxy(outline_text)

        # --- outline BM25 ---
        docs = [(k, f"{Path(k.split('#')[0]).name} {s['kind']} "
                 f"{s['description']} {s.get('comment') or ''}")
                for k, (_, s) in sections.items()]
        top_outline = BM25(docs).rank(q["query"])

        # --- ctags baseline ---
        ctags_lines, tag_docs = [], []
        tag_to_section = {}
        for f in files:
            o = by_file[f]
            flat = flatten(o["sections"], max_depth=2)
            for t in tags_by_file.get(f, []):
                cands = [(d, s) for d, s in flat
                         if s["start_line"] <= t["line"] <= s["end_line"]]
                if not cands:
                    continue
                defs = [(d, s) for d, s in cands if s["kind"] in DEF_KINDS]
                d, s = max(defs or cands, key=lambda ds: ds[0])
                key = f"{relpath(f)}#{s['id']}"
                tag_key = f"{t['name']}@{relpath(f)}:{t['line']}"
                tag_to_section[tag_key] = key
                tag_docs.append((tag_key, f"{t['name']} {t['kind']} "
                                 f"{Path(f).name}"))
                ctags_lines.append(f"{t['name']}\t{t['kind']}\t"
                                   f"{relpath(f)}:{t['line']}")
        ctags_text = "\n".join(ctags_lines) + "\n"
        ctags_tokens = tokens_proxy(ctags_text)
        top_tags = BM25(tag_docs).rank(q["query"]) if tag_docs else []
        top_ctags, seen = [], set()
        for tk in top_tags:
            sk = tag_to_section[tk]
            if sk not in seen:
                seen.add(sk)
                top_ctags.append(sk)
            if len(top_ctags) == 5:
                break

        # --- first-50-lines baseline ---
        f50_docs, f50_text_parts = [], []
        for f in files:
            lines = Path(f).read_text(errors="replace").splitlines()[:50]
            f50_text_parts.append("\n".join(lines))
            o = by_file[f]
            for depth, s in flatten(o["sections"], max_depth=2):
                if s["start_line"] > 50:
                    continue
                key = f"{relpath(f)}#{s['id']}"
                text = "\n".join(lines[s["start_line"] - 1:
                                       min(s["end_line"], 50)])
                f50_docs.append((key, text))
        f50_text = "\n".join(f50_text_parts)
        f50_tokens = tokens_proxy(f50_text)
        top_f50 = BM25(f50_docs).rank(q["query"]) if f50_docs else []

        # --- whole-file tokens ---
        whole_tokens = sum(tokens_proxy(
            Path(f).read_text(errors="replace")) for f in files)

        def hit(top, k):
            return gt_key in top[:k]

        rec = {"qid": q["qid"], "split": q["split"], "type": q["type"],
               "query": q["query"], "gt": gt_key,
               "tokens": {"outline": round(outline_tokens, 1),
                          "ctags": round(ctags_tokens, 1),
                          "first50": round(f50_tokens, 1),
                          "whole": round(whole_tokens, 1)},
               "top": {"outline": top_outline, "ctags": top_ctags,
                       "first50": top_f50},
               "hit": {m: {k: hit(top, k) for k in (1, 3, 5)}
                       for m, top in (("outline", top_outline),
                                      ("ctags", top_ctags),
                                      ("first50", top_f50))}}
        rec["hit"]["whole"] = {k: True for k in (1, 3, 5)}
        results.append(rec)
        (TRACES / f"{q['qid']}.json").write_text(json.dumps(rec, indent=1))
        print(f"{q['qid']} {q['split']:4s} outline h@1="
              f"{rec['hit']['outline'][1]} h@5="
              f"{rec['hit']['outline'][5]} ctags h@1="
              f"{rec['hit']['ctags'][1]} f50 h@1="
              f"{rec['hit']['first50'][1]} tok_outline="
              f"{rec['tokens']['outline']:.0f} tok_whole="
              f"{rec['tokens']['whole']:.0f}")

    # --- summary tables ---
    def agg(rows, method):
        n = len(rows)
        return {"n": n,
                "hit@1": round(sum(r["hit"][method][1] for r in rows) / n, 3),
                "hit@3": round(sum(r["hit"][method][3] for r in rows) / n, 3),
                "hit@5": round(sum(r["hit"][method][5] for r in rows) / n, 3),
                "mean_tokens": round(
                    sum(r["tokens"][method if method != "whole" else "whole"]
                        for r in rows) / n, 1)}

    lines = ["# E6 — end-task test (mock BM25 selector + baselines)",
             "",
             "Candidate set per query: GT file + 9 same-language "
             "distractors from the same repo (10 files, depth-2 "
             "outline). Whole-file hit@k = 1.0 by construction "
             "(ceiling); its row exists to show the token cost the "
             "outline avoids.",
             ""]
    for split in ("dev", "test", "all"):
        rows = [r for r in results
                if split == "all" or r["split"] == split]
        lines.append(f"## {split} (n={len(rows)})")
        lines.append("")
        lines.append("| method | hit@1 | hit@3 | hit@5 | mean tokens read |")
        lines.append("|---|---|---|---|---|")
        for m in ("outline", "ctags", "first50", "whole"):
            a = agg(rows, m)
            lines.append(f"| {m} | {a['hit@1']} | {a['hit@3']} | "
                         f"{a['hit@5']} | {a['mean_tokens']} |")
        lines.append("")
    lines.append("Per-query traces: results/e6-traces/<qid>.json; "
                 "outlines: <qid>-outline.txt.")
    (RESULTS / "e6-summary-mock.md").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    main()
