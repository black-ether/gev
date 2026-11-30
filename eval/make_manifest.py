#!/usr/bin/env python3
"""Build corpus-manifest.json from corpus-stats.json + git SHAs. Re-run after any corpus change."""
import json, os, subprocess

EVAL = os.path.expanduser("~/workspace/rrg/eval")
CORPUS = os.path.join(EVAL, "corpus")
URLS = {
    "task": "https://github.com/go-task/task",
    "ripgrep": "https://github.com/BurntSushi/ripgrep",
    "flask": "https://github.com/pallets/flask",
    "preact": "https://github.com/preactjs/preact",
    "redis": "https://github.com/redis/redis",
}
stats = json.load(open(os.path.join(EVAL, "corpus-stats.json")))
repos = []
for name in sorted(URLS):
    sha = subprocess.check_output(
        ["git", "-C", os.path.join(CORPUS, name), "rev-parse", "HEAD"],
        text=True).strip()
    date = subprocess.check_output(
        ["git", "-C", os.path.join(CORPUS, name), "log", "-1", "--format=%ci"],
        text=True).strip()
    v = stats["repos"][name]
    size = subprocess.check_output(["du", "-sb", os.path.join(CORPUS, name)],
                                   text=True).split()[0]
    repos.append({
        "repo": name,
        "url": URLS[name],
        "sha": sha,
        "commit_date": date,
        "languages": v["languages"],
        "file_count": v["files"],
        "loc": v["loc"],
        "size_bytes": int(size),
    })
manifest = {
    "generated": "2026-11-30",
    "total_files": stats["total_files"],
    "total_loc": stats["total_loc"],
    "repos": repos,
    "extras": [{
        "path": "corpus/_extras/minified/lodash.min.js",
        "source": "https://cdn.jsdelivr.net/npm/lodash@4.17.21/lodash.min.js",
        "note": "Single minified file; no cloned repo checks in a minified JS build.",
    }],
}
with open(os.path.join(EVAL, "corpus-manifest.json"), "w") as f:
    json.dump(manifest, f, indent=2)
print(json.dumps({r["repo"]: (r["sha"][:12], r["file_count"], r["loc"]) for r in repos}, indent=2))
print("total:", stats["total_files"], "files,", stats["total_loc"], "LOC")
