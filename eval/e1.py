#!/usr/bin/env python3
"""E1 — heuristic (tier 2 profile / tier 3 generic) vs tree-sitter (tier 1)
boundary agreement.

Tier 1 is pseudo-ground-truth, NOT truth: hand-checking of 50 sections
is a separate step (eval/e1_handcheck.py dumps the sample;
verdicts live in results/e1-handcheck.csv).

Method: for every corpus file in a language that has both a grammar
and a profile, outline at depth 2 with --tier treesitter / profile /
generic (one invocation per tier over the whole file list), then
compare section (start_line, end_line) boundary sets at depths 1 and
2. Metrics: boundary precision, recall, F1 — exact, and with +/-1
line tolerance on both endpoints (greedy match by start line).
Two variants: all sections, and definitions-only (kind in DEF_KINDS,
non-synthetic).

Outputs: results/e1-boundaries.csv (per file), results/e1-summary.csv
(per language/depth/tier/variant), results/e1-summary.md.
"""
import csv
import sys
from collections import defaultdict
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from common import (BIN, RESULTS, PROFILE_LANGS, DEF_KINDS, flatten,
                    rrg_json, f1)

EXTS = {".rs", ".py", ".js", ".jsx", ".ts", ".tsx", ".go", ".c", ".h",
        ".cpp", ".cc", ".cxx", ".hpp", ".hh", ".java", ".rb", ".sh"}

CANDIDATES = []
for p in sorted((Path(__file__).resolve().parent / "corpus").rglob("*")):
    if p.is_file() and ".git" not in p.parts and p.suffix.lower() in EXTS:
        CANDIDATES.append(p)


def boundaries(outline, max_depth, defs_only):
    out = set()
    for depth, s in flatten(outline["sections"], max_depth=max_depth):
        if defs_only and (s["kind"] not in DEF_KINDS or s.get("synthetic")):
            continue
        out.add((s["start_line"], s["end_line"]))
    return out


def match_counts(pred, truth, tol):
    """Greedy one-to-one matching: a pred boundary matches a truth
    boundary if both endpoints are within tol lines."""
    truth_list = sorted(truth)
    used = [False] * len(truth_list)
    tp = 0
    for ps, pe in sorted(pred):
        best, best_d = None, None
        for i, (ts, te) in enumerate(truth_list):
            if used[i]:
                continue
            d = max(abs(ps - ts), abs(pe - te))
            if d <= tol and (best_d is None or d < best_d):
                best, best_d = i, d
        if best is not None:
            used[best] = True
            tp += 1
    return tp


def main():
    tiers = {}
    for tier in ("treesitter", "profile", "generic"):
        outlines, r = rrg_json(CANDIDATES, depth=2, tier=tier)
        tiers[tier] = {o["path"]: o for o in outlines}
        print(f"tier={tier}: {len(outlines)} files outlined "
              f"(rc={r.returncode}, stderr_notices={r.stderr.count(chr(10))})",
              file=sys.stderr)

    # Keep only files where each tier actually ran as forced.
    want = {"treesitter": "treesitter", "profile": "profile",
            "generic": "generic"}
    kept, dropped = [], defaultdict(int)
    for p in CANDIDATES:
        sp = str(p)
        ok = True
        for tier, expect in want.items():
            o = tiers[tier].get(sp)
            if o is None or o["tier"] != expect:
                dropped[(tier, o["tier"] if o else "missing")] += 1
                ok = False
        if ok:
            kept.append(p)
    print(f"kept {len(kept)} / {len(CANDIDATES)} files; "
          f"dropped: {dict(dropped)}", file=sys.stderr)

    rows, per_file = [], []
    agg = defaultdict(lambda: {"tp_e": 0, "tp_t": 0, "pred": 0, "truth": 0,
                               "files": 0})
    for p in kept:
        sp = str(p)
        lang = tiers["treesitter"][sp]["lang"]
        for max_depth in (1, 2):
            truth_all = boundaries(tiers["treesitter"][sp], max_depth, False)
            truth_def = boundaries(tiers["treesitter"][sp], max_depth, True)
            for tier in ("profile", "generic"):
                for defs_only, truth in (("all", truth_all),
                                         ("defs", truth_def)):
                    pred = boundaries(tiers[tier][sp], max_depth,
                                      defs_only == "defs")
                    tp_e = match_counts(pred, truth, 0)
                    tp_t = match_counts(pred, truth, 1)
                    # Empty prediction set is not precision 1.0: the
                    # tier emitted no sections of this variant at all
                    # (generic never emits definition kinds). Record
                    # as missing, not as a perfect score.
                    if not pred:
                        prec_e = prec_t = None
                        rec_e = 0.0 if truth else 1.0
                        rec_t = 0.0 if truth else 1.0
                        f1e = f1t = None
                    else:
                        prec_e = tp_e / len(pred)
                        rec_e = tp_e / len(truth) if truth else 1.0
                        prec_t = tp_t / len(pred)
                        rec_t = tp_t / len(truth) if truth else 1.0
                        f1e, f1t = f1(prec_e, rec_e), f1(prec_t, rec_t)
                    def rnd(x):
                        return None if x is None else round(x, 4)
                    per_file.append({
                        "file": sp, "lang": lang, "depth": max_depth,
                        "tier": tier, "variant": defs_only,
                        "n_pred": len(pred), "n_truth": len(truth),
                        "tp_exact": tp_e, "tp_tol1": tp_t,
                        "prec_exact": rnd(prec_e),
                        "rec_exact": rnd(rec_e),
                        "f1_exact": rnd(f1e),
                        "prec_tol1": rnd(prec_t),
                        "rec_tol1": rnd(rec_t),
                        "f1_tol1": rnd(f1t)})
                    k = (lang, max_depth, tier, defs_only)
                    a = agg[k]
                    a["tp_e"] += tp_e
                    a["tp_t"] += tp_t
                    a["pred"] += len(pred)
                    a["truth"] += len(truth)
                    a["files"] += 1

    with open(RESULTS / "e1-boundaries.csv", "w", newline="") as fh:
        w = csv.DictWriter(fh, fieldnames=list(per_file[0].keys()))
        w.writeheader()
        w.writerows(per_file)

    summary = []
    for (lang, depth, tier, variant), a in sorted(agg.items()):
        def pooled(tp, denom):
            return None if denom == 0 else tp / denom
        pe, re_ = pooled(a["tp_e"], a["pred"]), pooled(a["tp_e"], a["truth"])
        pt, rt = pooled(a["tp_t"], a["pred"]), pooled(a["tp_t"], a["truth"])
        def rnd(x):
            return None if x is None else round(x, 4)
        summary.append({"lang": lang, "depth": depth, "tier": tier,
                        "variant": variant, "files": a["files"],
                        "n_pred": a["pred"], "n_truth": a["truth"],
                        "prec_exact": rnd(pe), "rec_exact": rnd(re_),
                        "f1_exact": rnd(f1(pe, re_) if pe is not None and re_ is not None else None),
                        "prec_tol1": rnd(pt), "rec_tol1": rnd(rt),
                        "f1_tol1": rnd(f1(pt, rt) if pt is not None and rt is not None else None)})
    with open(RESULTS / "e1-summary.csv", "w", newline="") as fh:
        w = csv.DictWriter(fh, fieldnames=list(summary[0].keys()))
        w.writeheader()
        w.writerows(summary)

    def fmt(x):
        return "n/a" if x is None else str(x)
    cand_lang = defaultdict(int)
    kept_lang = defaultdict(int)
    for p in CANDIDATES:
        cand_lang[tiers["treesitter"].get(str(p), {}).get("lang", "?")] += 1
    for p in kept:
        kept_lang[tiers["treesitter"][str(p)]["lang"]] += 1
    dropped_rows = ["| lang | candidates | kept | dropped |",
                    "|---|---|---|---|"]
    for lang in sorted(cand_lang):
        dropped_rows.append(f"| {lang} | {cand_lang[lang]} | "
                            f"{kept_lang.get(lang, 0)} | "
                            f"{cand_lang[lang] - kept_lang.get(lang, 0)} |")
    lines = ["# E1 — tier 2 / tier 3 vs tier 1 boundary agreement",
             "",
             "Tier 1 (tree-sitter) is pseudo-ground-truth, not truth;",
             "see results/e1-handcheck.csv for the 50-section hand-check.",
             f"Files compared: {len(kept)} of {len(CANDIDATES)} candidates "
             "(dropped where a forced tier did not actually run).",
             "",
             "Dropped files are NOT random: they are the hard cases — "
             "mostly `.h` headers and `.jsx`/`.tsx` (tier 1 falls back "
             "via the health check: `no-sections` / error share). "
             "Per-language candidate vs kept counts:",
             ""] + dropped_rows + [
             "",
             "So the agreement numbers below describe the files where "
             "all three tiers run cleanly; the dropped files are where "
             "tier 1 itself falls back, which is itself an E1-relevant "
             "finding (see E3 error-region shares).",
             "",
             "n/a = the tier emitted no sections of that variant at all "
             "(the generic tier never emits definition kinds, so its "
             "`defs` rows are vacuous, not a score; its recall on defs "
             "is genuinely 0).",
             "",
             "| lang | depth | tier | variant | files | P exact | R exact | "
             "F1 exact | P ±1 | R ±1 | F1 ±1 |",
             "|---|---|---|---|---|---|---|---|---|---|---|---|"]
    for s in summary:
        lines.append(f"| {s['lang']} | {s['depth']} | {s['tier']} | "
                     f"{s['variant']} | {s['files']} | {fmt(s['prec_exact'])} | "
                     f"{fmt(s['rec_exact'])} | {fmt(s['f1_exact'])} | "
                     f"{fmt(s['prec_tol1'])} | {fmt(s['rec_tol1'])} | {fmt(s['f1_tol1'])} |")
    # Overall rows (micro-average over languages) per depth/tier/variant.
    lines += ["", "## Micro-average over all languages", "",
              "| depth | tier | variant | P exact | R exact | F1 exact | "
              "P ±1 | R ±1 | F1 ±1 |",
              "|---|---|---|---|---|---|---|---|"]
    tot = defaultdict(lambda: {"tp_e": 0, "tp_t": 0, "pred": 0, "truth": 0})
    for (lang, depth, tier, variant), a in agg.items():
        t = tot[(depth, tier, variant)]
        for k in ("tp_e", "tp_t", "pred", "truth"):
            t[k] += a[k]
    for (depth, tier, variant), t in sorted(tot.items()):
        if t["pred"] == 0:
            lines.append(f"| {depth} | {tier} | {variant} | n/a "
                         f"(no {variant} sections emitted) |")
            continue
        pe = t["tp_e"] / t["pred"]
        re_ = t["tp_e"] / t["truth"] if t["truth"] else 1.0
        pt = t["tp_t"] / t["pred"]
        rt = t["tp_t"] / t["truth"] if t["truth"] else 1.0
        lines.append(f"| {depth} | {tier} | {variant} | {pe:.4f} | "
                     f"{re_:.4f} | {f1(pe, re_):.4f} | {pt:.4f} | "
                     f"{rt:.4f} | {f1(pt, rt):.4f} |")
    (RESULTS / "e1-summary.md").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    main()
