#!/usr/bin/env python3
"""comment_scan.py -- prototype: fold code into sections delimited by comments.

Fourth piece in this folder (flag_scan.py, command_scan.py, md_fold.py),
still separate from rrg -- Jo's call was to keep the pieces standalone
until all of them are complete, then fold them into rrg together. Scans
a directory (or a single file; defaults to the current directory) and
prints, per file, the sections a file's own comments define:

    <filepath>:
    first-last | section (N)
    start-end | Comment title
    start-end | Another title
    ...

Usage:
    python3 comment_scan.py [--tree] [--depth N] [path]

`--tree` renders the same sections nested by indentation instead of
flat: a section's parent is the section containing the nearest
indentation ancestor of its title line. `--depth N` folds the tree
at depth N (0 = roots only) and implies `--tree`; a folded node shows
how many sections it hides, e.g. `(+7 hidden)`. Indentation cannot
replace the comment boundaries (a comment sits at the same indent as
the code it describes, so a pure indent scope matches the comment
sections in only 2/391 on pp.ps1), but it does give the nesting --
the param groups sit under `param(`, the field docs under their
struct.

The rule (Jo, 2026-12-01): a section is a standalone comment line (a
full-line comment, NOT a trailing comment sharing a line with code)
plus the code up to the next standalone comment. The comment is the
section's title; the code folds under it. The other approach -- sections
made of comment lines alone -- was rejected as pointless.

A section follows the pattern comment / code / comment (Jo, 2026-12-01):
comment blocks with no code between them are one section, not two --
the first block's title names the section and the later blocks are
part of its header. A block comment (/* */, <# #>, <!-- -->) is
self-contained: it is always its own section and never merges with an
adjacent block, so a file header in <# #> stays its own section even
when a `#` line follows it directly.

Titles are one sentence max: a multi-line comment block, or a single
comment line longer than one sentence, is truncated to its first
sentence (after extraction). A period after a short number (1., 1.1,
0.2, T1|0.2) is a label, not a sentence end, so `# 1. Determine the
target file` keeps its full title. A title with no letters in it (a
bare `1.` or `2.`) carries no text and is not shown -- its block is
ignored as a section marker. A block of consecutive standalone comment
lines is one block; a blank line splits a block. Separator-only
comment lines (`# -----`, `// =====`) carry no title and are ignored
as section markers, and separator lines inside a block never reach
its title; leading/trailing decoration (`-`, `=`, `*`, `_`) is
stripped from a title, so `# --- Command Parameter ---` titles its
section `Command Parameter`. A shebang line is not a comment. Region
directives: a `#region NAME` line titles its section NAME, and a
`#endregion` line is a closer, not a section marker (PowerShell/C#
style; C# `#region` lines are not detected, since .cs uses `//`
markers). Doc comments (`///`, `/** */`, `//!`) count as comment
lines; Python docstrings do not (they are string literals, not
comments).

Code before the first comment and after the last comment is NOT shown
in this prototype: folding those spans structurally, like codecore
does, is the end-stage step. The tree-sitter vs tokei experiment for
that step is decided (2026-12-01): tokei is ruled out -- it is a line
counter that returns counts only, no line numbers or ranges, so it
cannot fold anything. Tree-sitter can (measured: ~65 ms import, 2-8
ms/file in Python), but costs a grammar per language with ABI
coupling and does not cover PowerShell. Recommendation: hand-rolled
for this prototype -- extend the comment table with a generic
paragraph + indentation fold (rrg tier 3's approach), zero new
dependencies -- and rrg's existing tiers for the eventual fold-in.

Comment syntax is a small per-extension table (line markers and block
pairs), kept in step with codecore's comment table in
`~/workspace/codecore/comments.go` where the forms overlap: Ruby
`=begin`/`=end`, Julia `#=`/`=#`, Haskell `{-`/`-}`, CSS `/* */`
(block only), LaTeX `%`, and MATLAB `%` / `%{` `%}`. The `.m`
extension is shared by Objective-C and MATLAB, so it takes the
union of both forms. Headers inside strings are not tracked, so a
comment marker at the start of a line inside a multi-line string can
be misread. Nested block comments are not counted: a block ends at
its first closer.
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

_HASH_EXTS = {
    ".py", ".pyi", ".sh", ".bash", ".zsh", ".pl", ".pm", ".r",
    ".yaml", ".yml", ".toml", ".cmake",
}
_PS_EXTS = {".ps1", ".psm1", ".psd1"}
_C_EXTS = {
    ".rs", ".go", ".js", ".ts", ".mjs", ".cjs", ".jsx", ".tsx",
    ".c", ".h", ".cpp", ".cc", ".cxx", ".hpp", ".java", ".kt", ".kts",
    ".swift", ".scala", ".cs", ".dart",
}
_SEMI_EXTS = {".lisp", ".clj", ".el", ".scm"}
_HTML_EXTS = {".html", ".xml"}


def syntax_for(path):
    """(line markers, block pairs) for a file, or None if unknown."""
    ext = os.path.splitext(path)[1].lower()
    if ext in _HASH_EXTS:
        return (("#",), ())
    if ext in _PS_EXTS:
        return (("#",), (("<#", "#>"),))
    if ext in _C_EXTS:
        return (("//",), (("/*", "*/"),))
    if ext == ".php":
        return (("//", "#"), (("/*", "*/"),))
    if ext == ".rb":
        # Ruby: # line comments plus =begin/=end block comments. The
        # block markers must start at column 0 in Ruby; enforced in
        # extract_comment_blocks, not here.
        return (("#",), (("=begin", "=end"),))
    if ext == ".jl":
        # Julia: # line comments plus #= ... =# block comments.
        return (("#",), (("#=", "=#"),))
    if ext == ".hs":
        # Haskell: -- line comments plus {- ... -} block comments.
        return (("--",), (("{-", "-}"),))
    if ext == ".sql":
        return (("--",), ())
    if ext == ".css":
        # CSS has block comments only, no line comments.
        return ((), (("/*", "*/"),))
    if ext == ".tex":
        # LaTeX: % line comments only.
        return (("%",), ())
    if ext == ".m":
        # .m is shared by Objective-C (//, /* */) and MATLAB
        # (%, %{ %}); codecore routes both to the same parser and
        # notes the language cannot be told from the extension
        # alone, so this takes the union of both comment forms.
        # A standalone line starting with // is not a MATLAB
        # comment and a standalone % line is not ObjC code, so
        # the union misfires only on pathological lines.
        return (("//", "%"), (("/*", "*/"), ("%{", "%}"),))
    if ext == ".lua":
        return (("--",), (("--[[", "]]"),))
    if ext in _SEMI_EXTS:
        return ((";",), ())
    if ext in _HTML_EXTS:
        return ((), (("<!--", "-->"),))
    return None


# ---------------------------------------------------------------- titles

SENTENCE_END_RE = re.compile(r"[.!?](?=\s+[A-Z]|\s*$)")
# A token that is (or ends, after a non-alphanumeric separator, in) a
# short dotted number: 1, 1.1, 0.2, T1|0.2. A year (2024) does not
# match: it is four digits, and it does end a sentence.
NUM_TOKEN_RE = re.compile(
    r"^(?:\d{1,3}(?:\.\d{1,3})*|.*[^A-Za-z0-9]\d{1,3}\.\d{1,3})$"
)
ABBREV = {
    "mr", "mrs", "ms", "dr", "st", "vs", "etc", "fig", "no", "e.g", "i.e",
}


def first_sentence(text):
    """The first sentence of `text`.

    Abbreviations do not end one, and neither does a period after a
    short number: `1.`, `1.1`, `0.2` and `T1|0.2` are labels, not
    sentence ends. (Trade-off: a sentence genuinely ending in a bare
    small number, `There are 3.`, will not split there either.)
    """
    for m in SENTENCE_END_RE.finditer(text):
        if text[m.start()] == ".":
            before = text[:m.start()].rstrip()
            word = before.split()[-1] if before.split() else ""
            if NUM_TOKEN_RE.match(word):
                continue
        before = text[:m.start()].rstrip()
        word = before.split()[-1].lower().rstrip(".") if before.split() else ""
        if word in ABBREV:
            continue
        return text[:m.end()].strip()
    return text.strip()


# Titles longer than this are truncated with an ellipsis (Jo,
# 2026-12-01): a comment written as one long sentence otherwise
# becomes a whole paragraph as a "title".
TITLE_MAX_CHARS = 80


def _truncate_title(title):
    """Cap a title at TITLE_MAX_CHARS, with ... when it is longer.

    Cuts at a word boundary where possible, so a long word is not
    split across the cut.
    """
    if len(title) <= TITLE_MAX_CHARS:
        return title
    cut = title[:TITLE_MAX_CHARS - 3].rstrip()
    if cut and title[len(cut)] not in " \t" and " " in cut:
        cut = cut.rsplit(" ", 1)[0]
    return cut.rstrip() + "..."


def _clean_title(text):
    """First sentence of `text`, decoration stripped from its ends,
    capped at TITLE_MAX_CHARS with ... when longer."""
    return _truncate_title(
        first_sentence(text).strip().strip("-=*_").strip()
    )


# ---------------------------------------------------------------- blocks

def _strip_line_text(stripped, marker):
    if marker == "#":
        if re.match(r"^#region\b", stripped, re.IGNORECASE):
            text = stripped[len("#region"):]
        else:
            text = re.sub(r"^#+", "", stripped)
    elif marker == "//":
        if stripped.startswith("///") or stripped.startswith("//!"):
            text = stripped[3:]
        else:
            text = stripped[2:]
    elif marker == "--":
        text = stripped[2:]
    elif marker == "%":
        # MATLAB section headers use %% -- strip the whole run so
        # the title does not start with a stray %.
        text = re.sub(r"^%+", "", stripped)
    elif marker == ";":
        text = re.sub(r"^;+", "", stripped)
    else:
        text = stripped[len(marker):]
    return text.strip()


def _strip_block_text(s, strip_star):
    t = s.strip()
    if strip_star and t.startswith("*"):
        t = t[1:].strip()
    return t


def extract_comment_blocks(lines, syntax):
    """Comment blocks: [(start_idx_0based, [text lines], is_block_comment)].

    A block is a run of consecutive standalone comment lines; a blank
    line or a code line ends it. A block comment (/* */, <# #>, <!-- -->)
    spans from its start marker to its end marker as one block, and it
    is self-contained: it ends at its closer, so a `#` line directly
    after a `<# #>` block starts a new block instead of joining it.
    """
    line_markers, block_pairs = syntax
    blocks = []
    cur = None            # [start_idx, [texts], is_block_comment]
    in_block = None       # (end marker, strip leading '*'?)
    for idx, raw in enumerate(lines):
        stripped = raw.strip()
        if in_block is not None:
            end, strip_star = in_block
            # Ruby's =end must start at column 0; a line merely
            # containing it (e.g. inside a string) does not close.
            closes = (raw.startswith("=end") if end == "=end"
                      else end in raw)
            if closes:
                cur[1].append(_strip_block_text(
                    raw[:raw.index(end)], strip_star))
                in_block = None
                if cur[2]:
                    # A block comment is self-contained: close it here.
                    blocks.append(cur)
                    cur = None
            else:
                cur[1].append(_strip_block_text(raw, strip_star))
            continue
        if not stripped:
            if cur is not None:
                blocks.append(cur)
                cur = None
            continue
        if stripped.startswith("#!"):
            # Shebang: not a comment.
            if cur is not None:
                blocks.append(cur)
                cur = None
            continue
        if "#" in line_markers and re.match(
                r"^#endregion\b", stripped, re.IGNORECASE):
            # Region closer: not a comment, ends the current block.
            if cur is not None:
                blocks.append(cur)
                cur = None
            continue
        started = None
        for bs, be in block_pairs:
            # Ruby's =begin must start at column 0; an indented
            # =begin is not a block comment.
            if bs == "=begin" and not raw.startswith("=begin"):
                continue
            if stripped.startswith(bs):
                started = (bs, be)
                break
        if started is not None:
            bs, be = started
            if cur is None:
                cur = [idx, [], True]
            rest = raw[raw.index(bs) + len(bs):]
            strip_star = bs == "/*"
            if be in rest:
                cur[1].append(_strip_block_text(
                    rest[:rest.index(be)], strip_star))
                if cur[2]:
                    # One-line block comment that started this block:
                    # self-contained, close it now.
                    blocks.append(cur)
                    cur = None
            else:
                cur[1].append(_strip_block_text(rest, strip_star))
                in_block = (be, strip_star)
            continue
        marker = None
        for m in line_markers:
            if stripped.startswith(m):
                marker = m
                break
        if marker is not None:
            if cur is None:
                cur = [idx, [], False]
            cur[1].append(_strip_line_text(stripped, marker))
            continue
        if cur is not None:
            blocks.append(cur)
            cur = None
    if cur is not None:
        blocks.append(cur)
    return blocks


def _is_ignorable_line(line, syntax):
    """Blank, separator-only comment, number-only comment, or #endregion.

    Used to trim the tail of a section: a section ends at its last
    content line, not at a trailing separator, a bare `1.` step, or a
    region closer.
    """
    stripped = line.strip()
    if not stripped:
        return True
    line_markers, block_pairs = syntax
    if "#" in line_markers and re.match(
            r"^#endregion\b", stripped, re.IGNORECASE):
        return True
    for m in line_markers:
        if stripped.startswith(m):
            title = _clean_title(_strip_line_text(stripped, m))
            return not any(c.isalpha() for c in title)
    for bs, be in block_pairs:
        if stripped.startswith(bs):
            rest = stripped[len(bs):]
            if be in rest:
                rest = rest[:rest.index(be)]
            title = _clean_title(_strip_block_text(rest, bs == "/*"))
            return not any(c.isalpha() for c in title)
    if stripped.startswith("*"):
        return not any(c.isalpha() for c in stripped)
    return False


def sections_from_blocks(lines, blocks, syntax):
    """Sections: [(start_1based, end_1based, title, title_line_1based)].

    The pattern is comment / code / comment (Jo, 2026-12-01): comment
    blocks with no code between them are one section, not two. The
    section's title is the first block's title; the later blocks are
    part of its header. A block comment is self-contained and never
    merges with an adjacent block. A block whose title has no letters
    in it (a bare `1.`, a separator-only block) is ignored as a
    section marker. A section runs from its first block to the line
    before the next section's first block, with trailing blank lines,
    separator-only comment lines, number-only comment lines and
    #endregion lines trimmed. Exception (Jo, 2026-12-01): line 1
    always marks the beginning of the first section, so any code
    before the first comment block belongs to it. The title line is
    kept separate from the range start because nesting is by the
    title's indentation, which can differ from line 1's (a file
    starting with `def foo():` whose first comment is indented
    inside it).
    """
    titled = []   # (start_idx, end_idx, title, is_block_comment)
    for start, texts, is_block in blocks:
        text = re.sub(
            r"\s+", " ",
            " ".join(t for t in texts if t and any(c.isalnum() for c in t)),
        ).strip()
        title = _clean_title(text)
        if title and any(c.isalpha() for c in title):
            titled.append((start, start + len(texts) - 1, title, is_block))
    if not titled:
        return []
    # Line indices covered by any block (real or ignored), for the
    # code-between check: a line in a block is a comment line, not code.
    covered = set()
    for start, texts, _is_block in blocks:
        for i in range(start, start + len(texts)):
            covered.add(i)
    # Group real blocks into sections.
    groups = [[titled[0]]]
    for cur in titled[1:]:
        prev = groups[-1][-1]
        _prev_start, prev_end, _prev_title, prev_is_block = prev
        cur_start, _cur_end, _cur_title, cur_is_block = cur
        has_code = False
        for i in range(prev_end + 1, cur_start):
            if i in covered:
                continue
            if _is_ignorable_line(lines[i], syntax):
                continue
            has_code = True
            break
        if has_code or prev_is_block or cur_is_block:
            groups.append([cur])
        else:
            groups[-1].append(cur)
    sections = []
    for gi, group in enumerate(groups):
        title_line = group[0][0] + 1   # 1-based line of the title block
        if gi == 0:
            start = 0   # line 1 always starts the first section
        else:
            start = group[0][0]
        title = group[0][2]
        if gi + 1 < len(groups):
            end = groups[gi + 1][0][0] - 1
        else:
            end = len(lines) - 1
        while end > start and _is_ignorable_line(lines[end], syntax):
            end -= 1
        sections.append((start + 1, end + 1, title, title_line))
    return sections


# ---------------------------------------------------------------- nesting

def _indent_of(line):
    """Leading-whitespace width of `line` (tabs count as 4)."""
    exp = line.expandtabs(4)
    return len(exp) - len(exp.lstrip(' '))


def _parent_lines(lines):
    """For each non-blank line, its indentation parent.

    The parent of a line is the nearest preceding non-blank line with
    a smaller indent. Built with a stack in one pass. Returns
    {line_idx_0based: parent_idx_0based or None}.
    """
    parent = {}
    stack = []   # [(indent, idx)] with strictly increasing indents
    for i, line in enumerate(lines):
        if not line.strip():
            continue
        ind = _indent_of(line)
        while stack and stack[-1][0] >= ind:
            stack.pop()
        parent[i] = stack[-1][1] if stack else None
        stack.append((ind, i))
    return parent


def nest_sections(lines, sections):
    """Nest flat sections into a tree by indentation.

    A section's parent is the section containing the nearest
    indentation ancestor of its title line whose title indent is
    smaller than the section's own. Walking up the ancestor chain
    (instead of taking the first ancestor line) keeps a section from
    nesting under a section it is not more indented than -- a closing
    line dedented inside an earlier section does not make that section
    a parent. A parent must be at least 2 spaces less indented: a
    1-space difference is an alignment quirk, not a level (pp.ps1's
    `# --- Run Command ---` is indented 5 spaces where the other
    param groups are 4, so without this it spuriously nests under
    `List Command`). Known artifact: a block opener that falls as the
    last line of its section (pp.ps1's `'set' {` at the end of the
    `Write-Host` section) makes sections deep inside that block nest
    under the opener's section instead of the block's own first
    section -- the `Add more 'elseif...'` note nests under
    `Write-Host` rather than `SET COMMAND`. Returns a list of root
    nodes; each node is (section, [child nodes]).
    """
    parent = _parent_lines(lines)
    line_to_section = {}
    for si, (s, e, _t, _tl) in enumerate(sections):
        for i in range(s - 1, e):
            line_to_section[i] = si
    # Indent is the TITLE line's, not the range start's: the first
    # section's range starts at line 1, which may be top-level code
    # while its title comment is indented inside a block.
    section_indent = [_indent_of(lines[t - 1]) for s, e, _t, t in sections]
    nodes = [(sec, []) for sec in sections]
    roots = []
    for si, (s, e, _t, t) in enumerate(sections):
        ind = section_indent[si]
        p = parent.get(t - 1)
        parent_si = None
        while p is not None:
            cand = line_to_section.get(p)
            if cand is not None and section_indent[cand] <= ind - 2:
                parent_si = cand
                break
            p = parent.get(p)
        if parent_si is None:
            roots.append(nodes[si])
        else:
            nodes[parent_si][1].append(nodes[si])
    return roots


def _descendant_count(node):
    """Number of sections below `node` in the tree."""
    _sec, children = node
    return sum(1 + _descendant_count(c) for c in children)


def _render_tree(roots, max_depth=None):
    """Tree lines for nested sections (title + range, tree glyphs).

    `max_depth` folds the tree: a node at that depth is shown with a
    `(+N hidden)` count of the sections below it instead of its
    children. Depth 0 is the root level; None means no folding.
    """
    out = []

    def walk(node, prefix, glyph, depth):
        (s, e, title, _tl), children = node
        if max_depth is not None and depth >= max_depth:
            suffix = ""
            if children:
                suffix = f" (+{_descendant_count(node)} hidden)"
            out.append(f"{prefix}{glyph}{s}-{e} | {title}{suffix}")
            return
        out.append(f"{prefix}{glyph}{s}-{e} | {title}")
        if glyph == "":
            child_prefix = ""
        elif glyph == "└── ":
            child_prefix = prefix + "    "
        else:
            child_prefix = prefix + "│   "
        for ci, child in enumerate(children):
            walk(child, child_prefix,
                 "└── " if ci == len(children) - 1 else "├── ",
                 depth + 1)

    for root in roots:
        walk(root, "", "", 0)
    return out


# ---------------------------------------------------------------- scanning

def read_lines(path):
    try:
        if os.path.getsize(path) > MAX_BYTES:
            return None
        with open(path, "r", encoding="utf-8") as f:
            return f.read().splitlines()
    except (OSError, UnicodeDecodeError):
        return None


def scan_file(path):
    syntax = syntax_for(path)
    if syntax is None:
        return []
    lines = read_lines(path)
    if lines is None:
        return []
    blocks = extract_comment_blocks(lines, syntax)
    return sections_from_blocks(lines, blocks, syntax)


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
            yield os.path.join(dirpath, fn)


def main(argv):
    if len(argv) > 1 and argv[1] in ("-h", "--help"):
        print(__doc__.strip().split("\n\n")[0])
        print()
        print("Usage: python3 comment_scan.py [--tree] [--depth N] [--include-tests] [path]")
        print("  path: dir or file; default: .")
        print("  --include-tests: also scan test dirs/files (testdata, *_test.go, ...)")
        return 0
    tree = False
    max_depth = None
    include_tests = False
    positional = []
    i = 0
    rest = argv[1:]
    while i < len(rest):
        a = rest[i]
        if a == "--include-tests":
            include_tests = True
        elif a == "--tree":
            tree = True
        elif a == "--depth":
            if i + 1 >= len(rest):
                print("comment_scan: --depth needs a number", file=sys.stderr)
                return 2
            try:
                max_depth = int(rest[i + 1])
            except ValueError:
                print(f"comment_scan: bad depth: {rest[i + 1]}", file=sys.stderr)
                return 2
            if max_depth < 0:
                print("comment_scan: --depth must be >= 0", file=sys.stderr)
                return 2
            i += 1
        elif a.startswith("--depth="):
            try:
                max_depth = int(a[len("--depth="):])
            except ValueError:
                print(f"comment_scan: bad depth: {a}", file=sys.stderr)
                return 2
            if max_depth < 0:
                print("comment_scan: --depth must be >= 0", file=sys.stderr)
                return 2
        else:
            positional.append(a)
        i += 1
    if max_depth is not None:
        tree = True
    root = positional[0] if positional else "."
    if not os.path.exists(root):
        print(f"comment_scan: no such path: {root}", file=sys.stderr)
        return 2
    is_dir = os.path.isdir(root)
    blocks = []
    for path in iter_files(root, include_tests):
        sections = scan_file(path)
        if not sections:
            continue
        display = os.path.relpath(path, root) if is_dir else path
        block = [
            display + ":",
            f"{sections[0][0]}-{sections[-1][1]} | "
            f"section ({len(sections)})",
        ]
        if tree:
            lines = read_lines(path)
            block.extend(_render_tree(nest_sections(lines, sections),
                                      max_depth))
        else:
            for start, end, title, _tl in sections:
                block.append(f"{start}-{end} | {title}")
        blocks.append("\n".join(block))
    if blocks:
        print("\n\n".join(blocks))
    else:
        print("no sections found", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
