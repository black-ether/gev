#!/usr/bin/env python3
"""E7 — ablations, measured through E6 accuracy with the mock BM25
selector (full matrix, 42 queries, 10-file candidate sets).

Conditions:
  auto        baseline (E6 outline numbers, recomputed here)
  treesitter  --tier treesitter (forced)
  profile     --tier profile (forced)
  generic     --tier generic (forced)
  no-merge    --merge-min 1000000 (merging effectively off)
  no-split    --max-section-lines 1000000 (splitting effectively off)
  no-filler   outline-text transform: drop every section whose kind
              is not a definition or `imports` (the "no gap synthesis"
              condition — see note below)
  no-comment  outline-text transform: strip attached `// comment`
              suffixes from section docs
  name-only   outline-text transform: def-section descriptions reduced
              to the bare symbol name (signature removed)

Note on "gap synthesis": rrg has no CLI flag to disable it, and the
narrow Stats notion of a gap section (`gap=true`) is almost vacuous
(license-header leaves only; E3 gap share 0.0058). The filler that
actually fills the outline is the tier-produced `code`/`text`/
`comment` leaves. "no-filler" therefore drops ALL non-definition,
non-import sections — the strongest form of "no gap synthesis". It
is an outline-content ablation, not a tool flag; ids of the remaining
sections are unchanged. Likewise no-comment and name-only are
outline-content ablations; tiers/merging/splitting use real CLI
flags. The real LLM is run only on the most informative contrast
(see results/e6-llm-summary.md); the full matrix below is mock only.

Outputs: results/e7-summary.csv, results/e7-summary.md.
"""
import json
import re
import sys
from collections import Counter
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (RESULTS, CORPUS, ROOT, DEF_KINDS, flatten,
                    rrg_json, tokens_proxy)
from e6 import BM25, relpath

EVAL = ROOT / "eval"
NAME_RE = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
SKIP_WORDS = {"def", "class", "fn", "pub", "pub(crate)", "async",
              "function", "const", "let", "var", "static", "export",
              "impl", "trait", "struct", "enum", "interface", "type",
              "mod", "package", "func", "method"}


def extract_name(kind, desc):
    """Bare symbol name from a description, or None if not found."""
    if kind == "impl":
        m = re.search(r"\bfor\s+([A-Za-z_][A-Za-z0-9_]*)", desc)
        if m:
            return m.group(1)
    # Drop a leading `func (recv) ` receiver.
    d = re.sub(r"^func\s*\([^)]*\)\s*", "", desc)
    d = re.sub(r"^pub(\(crate\))?\s*(async\s+)?(fn\s+|struct\s+|"
               r"enum\s+|trait\s+|mod\s+|const\s+|static\s+)?", "", d)
    for w in NAME_RE.findall(d):
        if w not in SKIP_WORDS:
            return w
    return None


def doc_text(kind, desc, comment, transform):
    if transform == "name-only" and kind in DEF_KINDS:
        name = extract_name(kind, desc)
        if name:
            desc = name
    text = f"{kind} {desc}"
    if transform != "no-comment" and comment:
        text += f" {comment}"
    return text


def main():
    queries = json.loads((EVAL / "e6-queries.json").read_text())
    all_files = set()
    for q in queries:
        all_files.add(q["gt_file"])
        all_files.update(q["distractors"])
    all_files = sorted(all_files)

    runs = {}
    runs["auto"] = rrg_json(all_files, depth=2, tier="auto")[0]
    runs["treesitter"] = rrg_json(all_files, depth=2,
                                  tier="treesitter")[0]
    runs["profile"] = rrg_json(all_files, depth=2, tier="profile")[0]
    runs["generic"] = rrg_json(all_files, depth=2, tier="generic")[0]
    runs["no-merge"] = rrg_json(all_files, depth=2, tier="auto",
                                extra=["--merge-min", "1000000"])[0]
    runs["no-split"] = rrg_json(all_files, depth=2, tier="auto",
                                extra=["--max-section-lines",
                                       "1000000"])[0]
    by_cond = {}
    for cond, outlines in runs.items():
        by_cond[cond] = {o["path"]: o for o in outlines}
    # Tier actually used per forced-tier condition (fallbacks happen).
    tier_mix = {c: Counter(o["tier"] for o in outs)
                for c, outs in runs.items()}

    conditions = ["auto", "treesitter", "profile", "generic",
                  "no-merge", "no-split",
                  ("auto", "no-filler"), ("auto", "no-comment"),
                  ("auto", "name-only")]
    summary = []
    for cond in conditions:
        if isinstance(cond, tuple):
            base, transform = cond
            label = transform
        else:
            base, transform, label = cond, None, cond
        rows = []
        for q in queries:
            files = [q["gt_file"]] + q["distractors"]
            # GT key for THIS condition: section ids shift across
            # tiers and with merging/splitting, so resolve by range
            # overlap with the recorded GT range (prefer def kinds,
            # then max overlap, then deepest, then smallest range).
            # Text transforms keep auto ids, so they use the auto key.
            if transform is None and base != "auto":
                o_gt = by_cond[base][q["gt_file"]]
                flat_gt = flatten(o_gt["sections"], max_depth=2)
                cands = []
                for d, s in flat_gt:
                    ov = (min(s["end_line"], q["gt_end"])
                          - max(s["start_line"], q["gt_start"]) + 1)
                    if ov <= 0:
                        continue
                    cands.append((1 if s["kind"] in DEF_KINDS else 0,
                                  ov, d,
                                  -(s["end_line"] - s["start_line"]), s))
                cands.sort(key=lambda t: (-t[0], -t[1], -t[2], t[3]))
                gt_key = (f"{relpath(q['gt_file'])}#{cands[0][4]['id']}"
                          if cands else
                          f"{relpath(q['gt_file'])}#{q['gt_section_id']}")
            else:
                gt_key = f"{relpath(q['gt_file'])}#{q['gt_section_id']}"
            docs, ntok_chars = [], 0
            for f in files:
                o = by_cond[base][f]
                for depth, s in flatten(o["sections"], max_depth=2):
                    if transform == "no-filler" and \
                            s["kind"] not in DEF_KINDS and \
                            s["kind"] != "imports":
                        continue
                    key = f"{relpath(f)}#{s['id']}"
                    text = doc_text(s["kind"], s["description"],
                                    s.get("comment"), transform)
                    docs.append((key, f"{Path(f).name} {text}"))
                    ntok_chars += len(key) + len(text) + 12
            top = BM25(docs).rank(q["query"]) if docs else []
            rows.append({"split": q["split"], "type": q["type"],
                         "hit1": gt_key in top[:1],
                         "hit3": gt_key in top[:3],
                         "hit5": gt_key in top[:5],
                         "tokens": tokens_proxy("x" * ntok_chars)})
        def agg(sub):
            n = len(sub)
            return (round(sum(r["hit1"] for r in sub) / n, 3),
                    round(sum(r["hit3"] for r in sub) / n, 3),
                    round(sum(r["hit5"] for r in sub) / n, 3),
                    round(sum(r["tokens"] for r in sub) / n, 1), n)
        h1, h3, h5, tok, n = agg(rows)
        dh1, dh3, dh5, dtok, _ = agg([r for r in rows
                                      if r["split"] == "dev"])
        th1, th3, th5, ttok, _ = agg([r for r in rows
                                     if r["split"] == "test"])
        wh1, wh3, wh5, _, _ = agg([r for r in rows
                                   if r["type"] == "where"])
        hh1, hh3, hh5, _, _ = agg([r for r in rows
                                   if r["type"] == "how"])
        summary.append({"condition": label, "n": n,
                        "hit@1": h1, "hit@3": h3, "hit@5": h5,
                        "mean_tokens": tok,
                        "dev_hit@1": dh1, "dev_hit@5": dh5,
                        "test_hit@1": th1, "test_hit@3": th3,
                        "test_hit@5": th5,
                        "where_hit@1": wh1, "where_hit@5": wh5,
                        "how_hit@1": hh1, "how_hit@5": hh5,
                        "tier_mix": ";".join(
                            f"{t}:{c}" for t, c in
                            sorted(tier_mix[base].items())) if
                        transform is None else tier_mix["auto"] and
                        ";".join(f"{t}:{c}" for t, c in
                                 sorted(tier_mix["auto"].items()))})
    with open(RESULTS / "e7-summary.csv", "w", newline="") as fh:
        import csv
        w = csv.DictWriter(fh, fieldnames=list(summary[0].keys()))
        w.writeheader()
        w.writerows(summary)

    base = summary[0]
    lines = ["# E7 — ablations (mock BM25 selector, 42 queries)",
             "",
             "Deltas are vs the `auto` baseline row. `tier_mix` is the "
             "tier actually used across the ~420 files in the condition "
             "(forced tiers fall back: `--tier treesitter` falls back "
             "to profile then generic; `--tier profile` to generic).",
             "",
             "| condition | hit@1 | hit@3 | hit@5 | Δh@1 | Δh@5 | "
             "mean tokens | test h@1 | test h@5 | where h@1 | how h@1 |",
             "|---|---|---|---|---|---|---|---|---|---|---|"]
    for s in summary:
        lines.append(f"| {s['condition']} | {s['hit@1']} | {s['hit@3']} | "
                     f"{s['hit@5']} | {s['hit@1']-base['hit@1']:+.3f} | "
                     f"{s['hit@5']-base['hit@5']:+.3f} | "
                     f"{s['mean_tokens']} | {s['test_hit@1']} | "
                     f"{s['test_hit@5']} | {s['where_hit@1']} | "
                     f"{s['how_hit@1']} |")
    lines += ["",
              "## Tier actually used (file counts over the condition's "
              "file set)",
              ""]
    for s in summary:
        lines.append(f"- {s['condition']}: {s['tier_mix']}")
    lines += ["",
              "## Notes",
              "",
              "- no-filler / no-comment / name-only are outline-content "
              "ablations (no CLI flag exists); tiers, no-merge and "
              "no-split use real CLI flags.",
              "- Mean tokens here is the BM25 doc-text size (chars/4), "
              "not the rendered outline size from E6 — the two are not "
              "directly comparable; use the deltas within this table.",
              ""]
    (RESULTS / "e7-summary.md").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    main()
