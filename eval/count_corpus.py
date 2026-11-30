#!/usr/bin/env python3
"""Count corpus files/LOC by extension, excluding .git. Usage: python3 count_corpus.py"""
import json, os, sys
from collections import Counter, defaultdict

ROOT = os.path.expanduser("~/workspace/rrg/eval/corpus")
EXT_LANG = {
    ".go": "Go", ".rs": "Rust", ".py": "Python", ".js": "JavaScript",
    ".ts": "TypeScript", ".jsx": "JSX", ".tsx": "TSX", ".c": "C", ".h": "C header",
    ".cpp": "C++", ".cc": "C++", ".hpp": "C++", ".md": "Markdown",
    ".yaml": "YAML", ".yml": "YAML", ".html": "HTML", ".htm": "HTML",
    ".css": "CSS", ".scss": "CSS", ".json": "JSON", ".toml": "TOML",
    ".sh": "Shell", ".mjs": "JavaScript", ".cjs": "JavaScript",
    ".mts": "TypeScript", ".cts": "TypeScript", ".lua": "Lua",
    ".tcl": "Tcl", ".rb": "Ruby", ".java": "Java", ".xml": "XML",
    ".txt": "Text", ".rst": "reStructuredText",
}
SKIP_DIRS = {".git", "node_modules", "__pycache__", ".venv", "target", "vendor"}

def count_lines(p):
    try:
        with open(p, "rb") as f:
            return sum(1 for _ in f)
    except Exception:
        return 0

result = {}
total_files = total_loc = 0
for repo in sorted(os.listdir(ROOT)):
    rpath = os.path.join(ROOT, repo)
    if not os.path.isdir(rpath):
        continue
    files, loc = 0, 0
    by_lang = defaultdict(lambda: {"files": 0, "loc": 0})
    largest = []
    for dirpath, dirnames, filenames in os.walk(rpath):
        dirnames[:] = [d for d in dirnames if d not in SKIP_DIRS]
        for fn in filenames:
            fp = os.path.join(dirpath, fn)
            rel = os.path.relpath(fp, rpath)
            ext = os.path.splitext(fn)[1].lower()
            lang = EXT_LANG.get(ext, "other:" + (ext or "noext"))
            n = count_lines(fp)
            files += 1; loc += n
            by_lang[lang]["files"] += 1; by_lang[lang]["loc"] += n
            largest.append((n, rel, os.path.getsize(fp)))
    largest.sort(reverse=True)
    result[repo] = {
        "files": files, "loc": loc,
        "languages": dict(sorted(by_lang.items(), key=lambda kv: -kv[1]["loc"])),
        "largest_files": [{"lines": n, "path": p, "bytes": s} for n, p, s in largest[:10]],
    }
    total_files += files; total_loc += loc

print(json.dumps({"total_files": total_files, "total_loc": total_loc, "repos": result}, indent=2))
with open(os.path.expanduser("~/workspace/rrg/eval/corpus-stats.json"), "w") as f:
    json.dump({"total_files": total_files, "total_loc": total_loc, "repos": result}, f, indent=2)
