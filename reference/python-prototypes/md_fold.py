#!/usr/bin/env python3
"""md_fold.py -- prototype: fold a Markdown file by its top-level headers.

Third piece in this folder (flag_scan.py, command_scan.py), still separate
from rrg -- Jo's call was to keep the pieces standalone until all of them
are complete, then fold them into rrg together. Works on any Markdown
file, not just README.md. Scans a directory (or a single file; defaults
to the current directory) and prints, per file, the top-level sections
as one folded line each, with line ranges:

    <filepath>:
    section (N) [L:first-last]
    Header text [L:start-end]
    Another header [L:start-end]
    ...

Titles are shown without the `#` markers. `--tree` shows all header
levels instead of just the top one, nested under their parent with
2 spaces of indentation per level:

    <filepath>:
    section (N) [L:first-last]
    Title [L:start-end]
      Subtitle [L:start-end]
        Detail [L:start-end]
      Another [L:start-end]

Usage:
    python3 md_fold.py [--level N] [--tree] [path]

"Top level" is the shallowest header level that actually splits the
document: the lowest level number with more than one header. A README
with one H1 title and ten H2s folds by H2 (the H1 alone would compress
the whole file to one line); a file with six H1s folds by H1. If no
level has more than one header, the shallowest level present is used.
`--level N` (1-6) folds headers at exactly that level instead.

Headers recognised: ATX (`#` to `######`, up to 3 leading spaces, a
space after the hashes, non-empty title) and Setext (`===` for H1,
`---` for H2, directly under a paragraph line). Headers inside fenced
code blocks (``` / ~~~) are ignored, as are `#NoSpace` lines, thematic
breaks, and YAML front matter at the top of the file. A section runs
from its header line to the line before the next header of the same or
higher level (trailing blank lines trimmed), or to end of file.

In directory mode only `.md` / `.markdown` files are scanned. A file
passed explicitly is read as Markdown whatever its extension is (so
extensionless Markdown files work too).
"""

import os
import re
import sys

MAX_BYTES = 1_000_000      # skip files larger than this
SKIP_DIRS = {
    ".git", ".hg", ".svn", "node_modules", "target", "__pycache__",
    ".venv", "venv", "dist", "build", ".tox", ".mypy_cache",
}

# Test data: skipped in directory walks by default, so a repo scan
# shows the real source first instead of test fixtures and their
# nested copies. Use --include-tests to scan them. A file passed
# explicitly on the command line is always scanned.
TEST_DIRS = {
    "testdata", "testdb", "tests", "test", "fixtures", "examples",
    "__tests__", "vendor", "third_party",
}


def is_test_file(name):
    n = os.path.basename(name)
    return (
        n.startswith("test_")
        or "_test." in n
        or ".test." in n
        or ".spec." in n
    )

MD_EXTS = {".md", ".markdown"}

ATX_RE = re.compile(r"^ {0,3}(#{1,6})[ \t]+(.+?)[ \t]*#*[ \t]*$")
SETEXT_H1_RE = re.compile(r"^ {0,3}=+[ \t]*$")
SETEXT_H2_RE = re.compile(r"^ {0,3}-+[ \t]*$")
FENCE_RE = re.compile(r"^ {0,3}(`{3,}|~{3,})")
LIST_MARKER_RE = re.compile(r"^ {0,3}(?:[-*+]|\d+[.)])\s")


def _is_fence_close(line, fence_char, fence_len):
    m = re.match(r"^ {0,3}(`{3,}|~{3,})[ \t]*$", line)
    return bool(m) and m.group(1)[0] == fence_char and len(m.group(1)) >= fence_len


def extract_headers(lines):
    """Return [(lineno_1based, level, title)] for all headers in `lines`."""
    headers = []
    in_fence = None  # (char, length) while inside a fenced code block
    i = 0
    # YAML front matter: a leading --- block is skipped, not parsed.
    if lines and lines[0].strip() == "---":
        j = 1
        while j < len(lines) and lines[j].strip() not in ("---", "..."):
            j += 1
        i = min(j + 1, len(lines))
    while i < len(lines):
        line = lines[i]
        if in_fence is not None:
            if _is_fence_close(line, in_fence[0], in_fence[1]):
                in_fence = None
            i += 1
            continue
        fm = FENCE_RE.match(line)
        if fm:
            in_fence = (fm.group(1)[0], len(fm.group(1)))
            i += 1
            continue
        am = ATX_RE.match(line)
        if am:
            title = am.group(2).strip()
            if title:
                headers.append((i + 1, len(am.group(1)), title))
            i += 1
            continue
        # Setext: an === / --- line directly under a paragraph line.
        level = None
        if SETEXT_H1_RE.match(line):
            level = 1
        elif SETEXT_H2_RE.match(line):
            level = 2
        if level is not None and i > 0:
            prev = lines[i - 1]
            stripped = prev.strip()
            if (stripped
                    and not stripped.startswith("#")
                    and not stripped.startswith(">")
                    and not FENCE_RE.match(prev)
                    and not LIST_MARKER_RE.match(prev)):
                headers.append((i, level, stripped))
        i += 1
    return headers


def pick_level(headers, forced=None):
    """The top level: shallowest level with more than one header.

    Falls back to the shallowest level present when no level splits
    the document. `forced` overrides with an exact level (1-6).
    """
    if forced is not None:
        return forced
    counts = {}
    for _, level, _ in headers:
        counts[level] = counts.get(level, 0) + 1
    for level in sorted(counts):
        if counts[level] > 1:
            return level
    return min(counts)


def fold_sections(lines, level):
    """Fold the document at `level`: [(start, end, title)] per section.

    A section ends before the next header of the same or higher level
    (or at end of file), with trailing blank lines trimmed.
    """
    headers = extract_headers(lines)
    top = [h for h in headers if h[1] == level]
    # End boundaries come from any header at the same or higher level.
    boundaries = [h for h in headers if h[1] <= level]
    sections = []
    for start, _, title in top:
        following = [b for b in boundaries if b[0] > start]
        end = following[0][0] - 1 if following else len(lines)
        while end > start and not lines[end - 1].strip():
            end -= 1
        sections.append((start, end, title))
    return sections


def _section_end(lines, headers, idx):
    """End line for headers[idx]: before the next header of the same
    or higher level (or end of file), trailing blanks trimmed."""
    start, level, _ = headers[idx]
    following = [h for h in headers[idx + 1:] if h[1] <= level]
    end = following[0][0] - 1 if following else len(lines)
    while end > start and not lines[end - 1].strip():
        end -= 1
    return end


def fold_tree_sections(lines):
    """All headers as a nested tree (for --tree).

    Returns roots: [{start, end, level, title, children}]. A header's
    parent is the nearest preceding header with a smaller level number
    (a higher-level heading). Each node's range uses the same rule as
    fold_sections (to the next header of the same or higher level).
    """
    headers = extract_headers(lines)
    nodes = []
    for idx, (start, level, title) in enumerate(headers):
        nodes.append({
            "start": start,
            "end": _section_end(lines, headers, idx),
            "level": level,
            "title": title,
            "children": [],
        })
    roots = []
    stack = []
    for node in nodes:
        while stack and stack[-1]["level"] >= node["level"]:
            stack.pop()
        if stack:
            stack[-1]["children"].append(node)
        else:
            roots.append(node)
        stack.append(node)
    return roots


def _count_tree(nodes):
    return sum(1 + _count_tree(n["children"]) for n in nodes)


def _render_tree(nodes, depth=0, out=None):
    """Nested lines: 2 spaces per depth, title only (no # markers)."""
    if out is None:
        out = []
    for node in nodes:
        indent = "  " * depth
        out.append(
            f"{indent}{node['title']} [L:{node['start']}-{node['end']}]"
        )
        _render_tree(node["children"], depth + 1, out)
    return out


def scan_file(path, level=None):
    try:
        if os.path.getsize(path) > MAX_BYTES:
            return []
        with open(path, "r", encoding="utf-8") as f:
            lines = f.read().splitlines()
    except (OSError, UnicodeDecodeError):
        return []
    headers = extract_headers(lines)
    if not headers:
        return []
    chosen = pick_level(headers, level)
    return chosen, fold_sections(lines, chosen)


def scan_file_tree(path):
    """Tree mode: (roots, first_line, last_line) for --tree, or ([], None, None)."""
    try:
        if os.path.getsize(path) > MAX_BYTES:
            return [], None, None
        with open(path, "r", encoding="utf-8") as f:
            lines = f.read().splitlines()
    except (OSError, UnicodeDecodeError):
        return [], None, None
    roots = fold_tree_sections(lines)
    if not roots:
        return [], None, None
    first = roots[0]["start"]
    # Last end: walk the last branch to its deepest last leaf, which is
    # the last header in the document; its end is the document end.
    node = roots[-1]
    while node["children"]:
        node = node["children"][-1]
    return roots, first, node["end"]


def iter_files(root, include_tests=False):
    if os.path.isfile(root):
        yield root
        return
    for dirpath, dirnames, filenames in os.walk(root):
        dirnames[:] = [
            d for d in dirnames
            if d not in SKIP_DIRS and not d.startswith(".")
            and (include_tests or d not in TEST_DIRS)
        ]
        for fn in sorted(filenames):
            if not include_tests and is_test_file(fn):
                continue
            if os.path.splitext(fn)[1].lower() in MD_EXTS:
                yield os.path.join(dirpath, fn)


def main(argv):
    level = None
    tree = False
    include_tests = False
    args = []
    i = 1
    while i < len(argv):
        if argv[i] in ("-h", "--help"):
            print(__doc__.strip().split("\n\n")[0])
            print()
            print("Usage: python3 md_fold.py [--level N] [--tree] [--include-tests] [path]")
            print("  path: dir or file; default: .")
            print("  --tree: show all header levels nested under their parent,")
            print("          2 spaces per level (ignores --level)")
            print("  --include-tests: also scan test dirs/files (testdata, *_test.go, ...)")
            return 0
        if argv[i] == "--tree":
            tree = True
            i += 1
            continue
        if argv[i] == "--include-tests":
            include_tests = True
            i += 1
            continue
        if argv[i] == "--level" and i + 1 < len(argv):
            try:
                level = int(argv[i + 1])
            except ValueError:
                print(f"md_fold: --level needs a number 1-6, got {argv[i + 1]!r}",
                      file=sys.stderr)
                return 2
            if not 1 <= level <= 6:
                print("md_fold: --level must be 1-6", file=sys.stderr)
                return 2
            i += 2
            continue
        args.append(argv[i])
        i += 1
    root = args[0] if args else "."
    if not os.path.exists(root):
        print(f"md_fold: no such path: {root}", file=sys.stderr)
        return 2
    is_dir = os.path.isdir(root)
    blocks = []
    for path in iter_files(root, include_tests):
        display = os.path.relpath(path, root) if is_dir else path
        if tree:
            roots, first, last = scan_file_tree(path)
            if not roots:
                continue
            block = [
                display + ":",
                f"section ({_count_tree(roots)}) [L:{first}-{last}]",
            ]
            block.extend(_render_tree(roots))
            blocks.append("\n".join(block))
            continue
        result = scan_file(path, level)
        if not result:
            continue
        chosen, sections = result
        if not sections:
            continue
        block = [
            display + ":",
            f"section ({len(sections)}) "
            f"[L:{sections[0][0]}-{sections[-1][1]}]",
        ]
        for start, end, title in sections:
            block.append(f"{title} [L:{start}-{end}]")
        blocks.append("\n".join(block))
    if blocks:
        print("\n\n".join(blocks))
    else:
        print("no sections found", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
