"""comment_pct.py -- comment percentage of a file, via tokei.

Small reusable helper, kept separate so the main script can import
it later (Jo, 2026-12-01). comment_pct(path) returns the fraction of
the file's lines that are comments, as a float in [0, 1], using
tokei's counts: comments / (code + comments + blanks).

Requires the `tokei` binary: on PATH, or in ~/.cargo/bin (where
`cargo install tokei` puts it). Returns None when tokei is not
found or the file has no countable lines.

Run directly to print the ratio for one file (or directory, which
tokei aggregates):

    python3 comment_pct.py <path>
"""

import json
import os
import shutil
import subprocess
import sys


def _find_tokei():
    """Locate the tokei binary: PATH first, then ~/.cargo/bin."""
    found = shutil.which("tokei")
    if found:
        return found
    home = os.path.expanduser("~")
    for name in ("tokei", "tokei.exe"):
        cand = os.path.join(home, ".cargo", "bin", name)
        if os.path.isfile(cand) and os.access(cand, os.X_OK):
            return cand
    return None


def comment_pct(path):
    """Fraction of `path`'s lines that are comments, 0-1, via tokei.

    `path` may be a file or a directory (tokei aggregates a
    directory). Returns None when tokei is not installed or the
    path has no countable lines.
    """
    tokei = _find_tokei()
    if tokei is None:
        return None
    try:
        out = subprocess.run(
            [tokei, "--output", "json", str(path)],
            capture_output=True, text=True, check=True,
        ).stdout
        total = json.loads(out)["Total"]
    except (subprocess.CalledProcessError, OSError, KeyError, ValueError):
        return None
    n = total["code"] + total["comments"] + total["blanks"]
    if n == 0:
        return None
    return total["comments"] / n


def main(argv):
    if len(argv) != 2:
        print("usage: python3 comment_pct.py <path>", file=sys.stderr)
        return 2
    pct = comment_pct(argv[1])
    if pct is None:
        print("comment_pct: tokei not found, or no countable lines",
              file=sys.stderr)
        return 1
    print(f"{pct:.3f}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
