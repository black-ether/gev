"""Shared helpers for the rrg P5 evaluation harness (eval/*.py).

All rrg invocations go through the release binary. JSON output is the
machine-readable route (one JSON object per file, JSONL); text output
is used where the consumer-facing rendering itself is the measurand
(E5 token counts).
"""
import json
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = ROOT / "target" / "release" / "rrg"
CORPUS = ROOT / "eval" / "corpus"
RESULTS = ROOT / "results"
RESULTS.mkdir(parents=True, exist_ok=True)

# Languages with BOTH a tree-sitter grammar and a TOML profile in this
# build (the E1 comparison set). java/cpp have no files in the corpus;
# they are listed for completeness and simply yield zero files.
PROFILE_LANGS = ["rust", "python", "javascript", "typescript", "go",
                 "c", "cpp", "java", "ruby", "shell"]

# Definition-like section kinds (vs filler kinds: code/text/comment/
# heading/header/minified/imports). Used for the definitions-only
# variant of E1 and the rrg side of E2.
DEF_KINDS = {"fn", "class", "struct", "method", "impl", "trait",
             "enum", "interface", "namespace", "type", "mod",
             "function", "macro", "test", "package", "var", "const"}


def run_rrg(args, env_extra=None):
    """Run the release binary; return CompletedProcess (text)."""
    import os
    env = dict(os.environ)
    if env_extra:
        env.update(env_extra)
    return subprocess.run([str(BIN)] + args, capture_output=True,
                          text=True, env=env)


def rrg_json(paths, depth=1, tier="auto", extra=None):
    """Outline paths as JSON; return list of per-file dicts."""
    args = ["--json", "-d", str(depth), "--tier", tier]
    if extra:
        args += extra
    args += [str(p) for p in paths]
    r = run_rrg(args)
    out = []
    for line in r.stdout.splitlines():
        line = line.strip()
        if line.startswith("{"):
            out.append(json.loads(line))
    return out, r


def rrg_text(paths, depth=1, tier="auto", extra=None):
    """Outline paths as text; return (stdout, stderr, returncode)."""
    args = ["-d", str(depth), "--tier", tier]
    if extra:
        args += extra
    args += [str(p) for p in paths]
    r = run_rrg(args)
    return r.stdout, r.stderr, r.returncode


def flatten(sections, max_depth=99, depth=1, out=None):
    """Flatten nested sections to (depth, section) pairs, pre-order."""
    if out is None:
        out = []
    for s in sections:
        if depth > max_depth:
            continue
        out.append((depth, s))
        flatten(s.get("children", []), max_depth, depth + 1, out)
    return out


def tokens_proxy(text):
    """Token estimate used throughout P5: chars / 4."""
    return len(text) / 4.0


def iter_corpus_files(skip_git=True):
    """All files under eval/corpus, skipping .git dirs and the _extras
    README (kept) — binary files are left in; callers filter by what
    rrg actually outlines."""
    for p in sorted(CORPUS.rglob("*")):
        if not p.is_file():
            continue
        if skip_git and ".git" in p.parts:
            continue
        yield p


def corpus_files_by_ext(exts):
    """Files whose suffix (lowercased) is in exts."""
    exts = {e.lower() for e in exts}
    return [p for p in iter_corpus_files() if p.suffix.lower() in exts]


def p95(xs):
    if not xs:
        return float("nan")
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(0.95 * (len(xs) - 1) + 0.5))]


def f1(precision, recall):
    if precision + recall == 0:
        return 0.0
    return 2 * precision * recall / (precision + recall)
