"""defs_scan.py -- extract classes, functions, variables, constants
and imports.

Scans a file or a directory (recursive walk) and prints, per file,
the defined names in five parts. Default is the comma-separated
view, one line per part:

    <filepath>:
    imports(2): os, sys
    classes(2): Animal, Dog
    functions(3): bark, fetch, main
    variables(1): timeout
    constants(1): MAX_RETRIES

`--numbered` keeps the numbered-list view instead:

    functions(3):
    1. bark
    2. fetch
    3. main

`--json` prints a JSON array, one object per file, each with the
shown non-empty parts as name arrays:

    [{"path": "file.py", "imports": ["os", "sys"],
      "classes": ["Animal", "Dog"],
      "functions": ["bark", "fetch", "main"],
      "variables": ["timeout"], "constants": ["MAX_RETRIES"]}]

Each part can be hidden with a flag: --no-imports, --no-classes,
--no-functions, --no-variables, --no-constants. A part with no
names is omitted. A file with no visible definitions is skipped.
--json takes precedence over --numbered when both are given.

Compare two or more files by their key components, not line by
line:

    python3 defs_scan.py same <file1> <file2> [...]
    python3 defs_scan.py diff <file1> <file2> [...]

`same` lists what all the files share, per part; `diff` lists,
per file, what is only in that file (in none of the others).
Both scan at the current depth (full by default, `--depth N` to
limit it), and honour --no-*, --numbered and --json. JSON is
`{"files": [...], "shared": {...}}` for same and
`{"files": [...], "only_in": {<file>: {...}}}` for diff. Use it
to find the connection between files, or what changed between
two versions of one.

Find where one definition lives, so an agent (or a human) can
read its code afterwards:

    python3 defs_scan.py locate <file> <name>

`locate` prints the definition's line range, range-first, in the
same style as comment_scan, followed by the source lines in that
range -- one call, no separate fetch step:

    10-15 | function Add-Bookmark
    10 | function Add-Bookmark {
    11 |     param(
    ...
    15 | }

Functions and classes get their full block range (Python: ast
`end_lineno`; the brace languages: the matching `}`); a
variable, constant or import is one line. The range is expanded
by `--context N` lines above and below (default 2), so the two
lines above a function -- usually its comment or decorator --
come along; `--context 0` gives the exact range. `--json`
prints `{"file": ..., "name": ..., "kind": ..., "start": N,
"end": N, "lines": [...]}` (the expanded range, with the source
lines). The first definition wins when a name is defined more
than once; a name that is not defined in the file reports
`not defined` on stderr, exit 1. `locate` is the second step
after `same`/`diff`: the scan is cheap names-only, and `locate`
only pays for the names actually investigated -- the same
outline-then-fetch pattern as codecore/codegos. (grep finds the
line too, but returns every mention including similarly-named
definitions, and never the end line.)

By default the scan is full: every definition at every level --
top-level bindings, nested and local ones (Go `:=`, Rust `let`,
Python locals inside function bodies, lambdas and
comprehensions, JS class methods, nested types). `--depth N`
limits it: 0 = top level only (module / package / file scope),
1 = one level in, and so on; `--depth all` is the default.
Depth is the number of enclosing scopes: for Python, enclosing
classes/functions/lambdas/comprehensions (via ast); for the
regex languages, the brace depth before the line. Note that
`--depth 0` is strictly top-level, so methods and class
attributes (depth 1) are not listed there. That is stricter
than the earlier default, which listed all functions but only
top-level variables; the earlier full scan is now the default.

Imports are what the file depends on: Python `import`/`from`
(via ast, exact), Go `import` (single-line and block form),
Rust `use`, JS/TS `import`/`require`/`export ... from`,
PowerShell `Import-Module` / `using module` / `#requires -Module`.
Constants are the immutable bindings, split from variables: Go
`const`, Rust `const`/`static`, JS/TS `const` (non-function),
Python UPPER_CASE names (PEP 8 convention). PowerShell has no
constant keyword, so all its assignments stay variables.

Approach (Jo, 2026-12-01): accuracy without a new dependency.
Python uses the `ast` module (stdlib, exact -- the language's own
parser, strictly better than tree-sitter here). Other languages
use anchored regexes, the same style as flag_scan / command_scan:
Go, Rust, JavaScript/TypeScript, PowerShell. tree-sitter would be
more accurate for Go/Rust/JS, but it needs a grammar installed per
language and has no PowerShell grammar at all, so it cannot cover
pp.ps1; the extractors are one function per language, so a
tree-sitter extractor can replace any of them later without
touching the rest. Scope: the default scan is full (every level);
`--depth N` limits it. Known limits: regex matches are on raw
lines (a `func` inside a string or comment can match); Go
`var (...)` blocks and Rust `let` tuple destructuring beyond the
first names are not expanded; JS methods are found by brace
tracking inside class bodies (object-literal methods are not
captured, and a `{` inside a string or comment can throw the
tracking off); a definition on the same line as an opening brace
(e.g. a one-line function body) is counted at the depth before
that line; a multi-line Rust `use` lists the module path, not
the individual imported names; `#requires -Module A, B` lists only
the first module; PowerShell `param(...)` entries are flags, not
variables (see flag_scan).

Usage:
    python3 defs_scan.py [--no-imports] [--no-classes]
                         [--no-functions] [--no-variables]
                         [--no-constants] [--numbered] [--json]
                         [--depth N|all] [--include-tests] [path]
    python3 defs_scan.py same|diff [--depth N|all] [--no-*]
                         [--numbered] [--json]
                         <file1> <file2> [...]
    python3 defs_scan.py locate [--context N] [--json]
                         <file> <name>

`path` is a file or a directory; default is the current directory.
An explicitly passed file is always scanned, whatever it is.
"""

import ast
import json
import os
import re
import sys

MAX_BYTES = 1_000_000

SKIP_DIRS = {
    ".git", ".hg", ".svn", "__pycache__", ".venv", "venv", "node_modules",
    "target", "dist", "build", "out", ".idea", ".vscode", ".mypy_cache",
    ".pytest_cache",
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
    base = os.path.basename(name)
    low = base.lower()
    return (
        low.startswith("test_")
        or "_test." in low
        or ".test." in low
        or ".spec." in low
    )


def dedupe(names):
    """Names in first-occurrence order, duplicates removed."""
    seen = set()
    out = []
    for n in names:
        if n not in seen:
            seen.add(n)
            out.append(n)
    return out


def _split_names(text):
    """Identifiers in a comma-separated binding list, e.g. `a, b`."""
    return [p.strip() for p in text.split(",") if p.strip()]


# ---------------------------------------------------------------- Python

def extract_python(lines, max_depth=None):
    """Classes, functions, variables, constants, imports from
    Python source, via `ast`.

    Classes and functions: every ClassDef / FunctionDef /
    AsyncFunctionDef in the tree, including methods and nested defs.
    Imports: every `import x` / `from x import y` (module name,
    exact). Variables: plain names bound by assign, annotated
    assign, augmented assign, for-target, with-as, walrus;
    UPPER_CASE ones are constants (PEP 8 convention) and listed
    separately. Depth is the number of enclosing scopes (class,
    function, lambda, comprehension): a top-level definition is
    depth 0, a method or class attribute is depth 1, a local
    inside a function is depth 1, deeper nesting is depth 2+.
    `max_depth` (None = all) keeps only definitions at that depth
    or shallower. Imports are not variables.
    """
    src = "\n".join(lines)
    try:
        tree = ast.parse(src)
    except SyntaxError:
        return {"classes": [], "functions": [], "variables": [],
                "constants": [], "imports": []}
    # (depth, lineno, kind, name)
    found = []

    def visit(node, depth):
        if isinstance(node, ast.ClassDef):
            found.append((depth, node.lineno, "classes", node.name))
            for child in ast.iter_child_nodes(node):
                visit(child, depth + 1)
            return
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            found.append((depth, node.lineno, "functions", node.name))
            for child in ast.iter_child_nodes(node):
                visit(child, depth + 1)
            return
        if isinstance(node, ast.Import):
            for alias in node.names:
                found.append((depth, node.lineno, "imports", alias.name))
            return
        if isinstance(node, ast.ImportFrom):
            dots = "." * node.level
            mod = dots + (node.module or "")
            if mod:
                found.append((depth, node.lineno, "imports", mod))
            return
        if isinstance(node, ast.Lambda):
            for child in ast.iter_child_nodes(node):
                visit(child, depth + 1)
            return
        if isinstance(node, ast.comprehension):
            for child in ast.iter_child_nodes(node):
                visit(child, depth + 1)
            return
        if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Store):
            found.append((depth, node.lineno, "variables", node.id))
            return
        for child in ast.iter_child_nodes(node):
            visit(child, depth)

    visit(tree, 0)
    if max_depth is not None:
        found = [f for f in found if f[0] <= max_depth]
    # Source order.
    found.sort(key=lambda t: t[1])
    classes = [n for _, _, k, n in found if k == "classes"]
    functions = [n for _, _, k, n in found if k == "functions"]
    imports = [n for _, _, k, n in found if k == "imports"]
    variables = [n for _, _, k, n in found if k == "variables"]
    # Constants are the UPPER_CASE names (PEP 8 convention); the
    # rest are variables.
    constants = [n for n in variables if n.isupper()]
    variables = [n for n in variables if not n.isupper()]
    return {"classes": dedupe(classes),
            "functions": dedupe(functions),
            "variables": dedupe(variables),
            "constants": dedupe(constants),
            "imports": dedupe(imports)}


# ---------------------------------------------------------------- regexes

IDENT = r"[A-Za-z_][A-Za-z0-9_]*"
IDENT_DOLLAR = r"[A-Za-z_$][A-Za-z0-9_$]*"

GO_FUNC_RE = re.compile(
    r"^\s*func\s+(?:\([^)]*\)\s*)?(" + IDENT + r")\s*\("
)
# `var` / `const` / `type` at any indent; `:=` is always local
# (Go forbids it at package level). Depth filtering (brace depth)
# decides what counts, not the column.
GO_VAR_RE = re.compile(
    r"^\s*var\s+(" + IDENT + r"(?:\s*,\s*" + IDENT + r")*)"
)
GO_CONST_RE = re.compile(
    r"^\s*const\s+(" + IDENT + r"(?:\s*,\s*" + IDENT + r")*)"
)
GO_TYPE_RE = re.compile(
    r"^\s*type\s+(" + IDENT + r")\s+(?:struct|interface)\b"
)
GO_SHORT_RE = re.compile(
    r"^\s*(" + IDENT + r"(?:\s*,\s*" + IDENT + r")*)\s*:="
)

RUST_FN_RE = re.compile(
    r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+(" + IDENT + r")\s*[\(<]"
)
# `const` / `static` are constants; `let` is always local (inside
# a function body). Destructuring (`let (a, b) = ...`,
# `let Some(x) = ...`) is not captured -- only a plain name right
# after `let` / `let mut`. Depth filtering decides what counts.
RUST_CONST_RE = re.compile(r"^\s*const\s+(" + IDENT + r")\b")
RUST_STATIC_RE = re.compile(
    r"^\s*static\s+(?:mut\s+)?(" + IDENT + r")\b"
)
RUST_LET_RE = re.compile(
    r"^\s*let\s+(?:mut\s+)?(" + IDENT + r")\b"
)
RUST_TYPE_RE = re.compile(
    r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:struct|enum|trait)\s+("
    + IDENT + r")\b"
)
# Imports: `use a::b::C;` -- captures the path, stopping before
# `::{...}`, ` as ...` or `::*`. Multi-line `use` lists nothing.
RUST_USE_RE = re.compile(
    r"^\s*use\s+([A-Za-z_][\w]*(?:::[A-Za-z_][\w]*)*)"
)

JS_CLASS_RE = re.compile(
    r"^\s*(?:export\s+)?(?:default\s+)?class\s+(" + IDENT_DOLLAR + r")\b"
)
JS_FUNC_RE = re.compile(
    r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s+("
    + IDENT_DOLLAR + r")\s*\("
)
JS_ARROW_RE = re.compile(
    r"^\s*(?:const|let|var)\s+(" + IDENT_DOLLAR + r")\s*=\s*(?:async\s+)?"
    r"(?:\(|function\b|[A-Za-z_$][\w$]*\s*=>)"
)
# Constants are `const` (non-function -- the arrow check above
# already took the function-valued ones); `let`/`var` are variables.
# Depth filtering decides what counts, not the column.
JS_CONST_RE = re.compile(r"^\s*const\s+(" + IDENT_DOLLAR + r")\b")
JS_LET_VAR_RE = re.compile(
    r"^\s*(?:let|var)\s+(" + IDENT_DOLLAR + r")\b"
)
# Imports: `import ... from "mod"`, side-effect `import "mod"`,
# `export ... from "mod"`, and CommonJS `require("mod")`.
JS_IMPORT_RE = re.compile(
    r"""^\s*import\s+[^'"]*["']([^"']+)["']"""
)
JS_EXPORT_FROM_RE = re.compile(
    r"""^\s*export\s+[^'"]*from\s+["']([^"']+)["']"""
)
JS_REQUIRE_RE = re.compile(
    r"""require\s*\(\s*["']([^"']+)["']"""
)

PS_CLASS_RE = re.compile(r"^\s*class\s+(" + IDENT + r")\b")
PS_FUNC_RE = re.compile(r"^\s*function\s+([A-Za-z_][A-Za-z0-9_-]*)\b")
# Assignment at any indent; depth filtering decides what counts.
PS_VAR_RE = re.compile(
    r"^\s*\$(?:[A-Za-z_]+:)?(" + IDENT + r")\s*(?:\+|-|\*|/|%)?="
)
# Imports: Import-Module / using module / #requires -Module.
# `#requires -Module A, B` lists only the first name. The name
# must start with a letter, `_`, `$` or `.` -- a leading `(` means
# the module path is computed (e.g. `Import-Module -Name
# (Join-Path ...)`), and there is no literal name to list.
PS_IMPORT_RE = re.compile(
    r"""^\s*Import-Module\s+(?:-Name\s+)?["']?([A-Za-z_$.][^\s"']*)"""
)
PS_USING_RE = re.compile(
    r"""^\s*using\s+module\s+["']?([A-Za-z_$.][^\s"']*)"""
)
PS_REQUIRES_RE = re.compile(
    r"""^\s*#requires\s+.*-Module\s+["']?([A-Za-z_$.][^\s"',]*)"""
)


def _regex_extract(lines, func_res, var_res, class_res,
                   const_res=None, arrow_re=None, import_res=None,
                   max_depth=None, line_comment="//"):
    """Run anchored regexes over lines; returns a dict of name lists.

    `const_res` fills "constants" (immutable bindings) instead of
    "variables"; `import_res` fills "imports". An arrow-function
    line is a function, not a variable or constant. Depth is the
    brace depth before the line: a top-level definition is depth 0,
    inside one block is depth 1, deeper nesting is depth 2+.
    `max_depth` (None = all) keeps only lines at that depth or
    shallower.
    """
    out = {"classes": [], "functions": [], "variables": [],
           "constants": [], "imports": []}
    depths = _brace_depths(lines, line_comment)
    for i, line in enumerate(lines):
        if max_depth is not None and depths[i] > max_depth:
            continue
        for rx in class_res:
            m = rx.search(line)
            if m:
                out["classes"].append(m.group(1))
        for rx in func_res:
            m = rx.search(line)
            if m:
                out["functions"].append(m.group(1))
        if arrow_re is not None:
            m = arrow_re.search(line)
            if m:
                # A const/let/var holding a function is a function,
                # not a variable or constant.
                out["functions"].append(m.group(1))
                continue
        for rx in var_res:
            m = rx.search(line)
            if m:
                out["variables"].extend(_split_names(m.group(1)))
        for rx in (const_res or []):
            m = rx.search(line)
            if m:
                out["constants"].extend(_split_names(m.group(1)))
        for rx in (import_res or []):
            m = rx.search(line)
            if m:
                out["imports"].append(m.group(1))
    for key in out:
        out[key] = dedupe(out[key])
    return out


def _brace_depths(lines, line_comment="//"):
    """Brace depth before each line, ignoring strings and the
    line comment. A `{` inside a /* */ block comment or a
    multi-line string can still throw the count off; a stray `}`
    never drives the depth below 0."""
    depths = []
    depth = 0
    for line in lines:
        depths.append(depth)
        clean = _strip_code_line(line, line_comment)
        depth += clean.count("{") - clean.count("}")
        if depth < 0:
            depth = 0
    return depths


def _block_end(lines, start_idx, line_comment="//"):
    """0-based end line of the block starting at start_idx.

    The block opens at the first `{` at or after start_idx and
    closes where the brace depth returns to the depth before
    start_idx. A bodyless declaration -- a trait method
    (`fn draw(&self);`), a Go interface method -- never opens a
    block: the enclosing block's `}` closes first, and the end is
    the start line itself. A one-line definition is its own end.
    An unclosed block ends at the last line.
    """
    depths = _brace_depths(lines, line_comment)
    base = depths[start_idx]
    depth = base
    opened = False
    for idx in range(start_idx, len(lines)):
        clean = _strip_code_line(lines[idx], line_comment)
        depth += clean.count("{") - clean.count("}")
        if depth > base:
            opened = True
        elif opened and depth <= base:
            return idx
        elif not opened and depth < base:
            # The enclosing block closed before this definition
            # opened one: a declaration with no body.
            return start_idx
    return len(lines) - 1 if opened else start_idx


def extract_go_imports(lines):
    """Go import paths: single-line `import "x"` and block form.

    Block entries are one quoted path per line (optionally with an
    alias, `_` or `.`); a one-line `import ("a")` is also handled.
    """
    imports = []
    in_block = False
    for line in lines:
        stripped = line.strip()
        if in_block:
            if stripped.startswith(")"):
                in_block = False
                continue
            m = re.search(r'"([^"]+)"', line)
            if m:
                imports.append(m.group(1))
            continue
        if re.match(r"^\s*import\s*\(\s*$", line):
            in_block = True
            continue
        if re.match(r"^\s*import\s", line):
            m = re.search(r'"([^"]+)"', line)
            if m:
                imports.append(m.group(1))
    return dedupe(imports)


JS_KEYWORDS = {
    "if", "for", "while", "switch", "catch", "function", "class",
    "return", "typeof", "new", "delete", "void", "in", "of", "do",
    "else", "try", "finally", "throw", "yield", "await", "import",
    "export", "from", "extends", "super", "this", "var", "let",
    "const",
}
JS_CLASS_ANY_RE = re.compile(
    r"^\s*(?:export\s+)?(?:default\s+)?class\s+(" + IDENT_DOLLAR + r")"
)
JS_METHOD_RE = re.compile(
    r"^\s*(?:async\s+)?(?:static\s+|get\s+|set\s+)?\*?\s*("
    + IDENT_DOLLAR + r")\s*\([^)]*\)\s*\{"
)


def _strip_code_line(line, line_comment="//"):
    """Remove string literals and line comments, for brace counting.

    `line_comment` is the line-comment marker ("//" or "#").
    A `#` inside a string is not a comment; a `//` inside a
    string is not one either.
    """
    out = []
    i = 0
    quote = None
    while i < len(line):
        ch = line[i]
        if quote is not None:
            if ch == "\\":
                i += 2
                continue
            if ch == quote:
                quote = None
            i += 1
            continue
        if ch in ("'", '"', "`"):
            quote = ch
            i += 1
            continue
        if line.startswith(line_comment, i):
            break
        out.append(ch)
        i += 1
    return "".join(out)


def extract_js_methods(lines, max_depth=None):
    """Method names defined inside class bodies, as
    (name, line_idx) pairs, line_idx 0-based.

    Finds each `class Name { ... }` block by brace depth, then
    matches `name(...) {` (with optional async/static/get/set/*)
    on lines at the class body's own depth, so lines inside a
    method body are not mistaken for methods. A method's depth is
    its class body's depth (1 for a top-level class), so
    `max_depth` keeps only methods at that depth or shallower.
    Object-literal methods are not captured. A `{` inside a /* */
    block comment or a multi-line template literal can still throw
    the depth off; `//` comments and single-line strings are
    stripped first.
    """
    depths = _brace_depths(lines, "//")
    class_stack = []  # (body_depth, start_line)
    blocks = []  # (start_line, end_line, body_depth)
    depth = 0
    for idx, line in enumerate(lines):
        clean = _strip_code_line(line, "//")
        class_here = JS_CLASS_ANY_RE.search(line) and "{" in clean
        before = depth
        depth += clean.count("{") - clean.count("}")
        if depth < 0:
            depth = 0
        if class_here:
            class_stack.append((before + 1, idx))
        while class_stack and depth < class_stack[-1][0]:
            body_depth, start = class_stack.pop()
            blocks.append((start, idx, body_depth))
    while class_stack:
        body_depth, start = class_stack.pop()
        blocks.append((start, len(lines) - 1, body_depth))
    methods = []
    for start, end, body_depth in blocks:
        if max_depth is not None and body_depth > max_depth:
            continue
        for idx in range(start + 1, end + 1):
            if idx >= len(lines) or idx >= len(depths):
                continue
            if depths[idx] != body_depth:
                continue
            m = JS_METHOD_RE.match(lines[idx])
            if m and m.group(1) not in JS_KEYWORDS:
                methods.append((m.group(1), idx))
    seen = set()
    out = []
    for name, idx in methods:
        if name not in seen:
            seen.add(name)
            out.append((name, idx))
    return out


def extract_go(lines, max_depth=None):
    out = _regex_extract(
        lines,
        func_res=[GO_FUNC_RE],
        var_res=[GO_VAR_RE, GO_SHORT_RE],
        class_res=[GO_TYPE_RE],
        const_res=[GO_CONST_RE],
        max_depth=max_depth,
    )
    out["imports"] = extract_go_imports(lines)
    return out


def extract_rust(lines, max_depth=None):
    return _regex_extract(
        lines,
        func_res=[RUST_FN_RE],
        var_res=[RUST_LET_RE],
        class_res=[RUST_TYPE_RE],
        const_res=[RUST_CONST_RE, RUST_STATIC_RE],
        import_res=[RUST_USE_RE],
        max_depth=max_depth,
    )


def extract_js(lines, max_depth=None):
    out = _regex_extract(
        lines,
        func_res=[JS_FUNC_RE],
        var_res=[JS_LET_VAR_RE],
        class_res=[JS_CLASS_RE],
        const_res=[JS_CONST_RE],
        arrow_re=JS_ARROW_RE,
        import_res=[JS_IMPORT_RE, JS_EXPORT_FROM_RE, JS_REQUIRE_RE],
        max_depth=max_depth,
    )
    # Class methods (constructor, render, ...) are functions too.
    methods = extract_js_methods(lines, max_depth=max_depth)
    for m, _idx in methods:
        if m not in out["functions"]:
            out["functions"].append(m)
    return out


def extract_powershell(lines, max_depth=None):
    return _regex_extract(
        lines,
        func_res=[PS_FUNC_RE],
        var_res=[PS_VAR_RE],
        class_res=[PS_CLASS_RE],
        import_res=[PS_IMPORT_RE, PS_USING_RE, PS_REQUIRES_RE],
        max_depth=max_depth,
        line_comment="#",
    )


EXTRACTORS = {
    ".py": extract_python,
    ".go": extract_go,
    ".rs": extract_rust,
    ".js": extract_js,
    ".jsx": extract_js,
    ".ts": extract_js,
    ".tsx": extract_js,
    ".ps1": extract_powershell,
    ".psm1": extract_powershell,
    ".psd1": extract_powershell,
}


# ---------------------------------------------------------------- locate

def locate_python(lines, name):
    """(kind, start, end) of `name`'s definition in Python source,
    lines 1-based, or None if not defined.

    Classes/functions: ast `lineno` to `end_lineno` (the full
    block, decorators excluded -- `--context` catches them).
    Variables/constants/imports: the single line (a multi-line
    import spans to its `end_lineno`). The first definition in
    source order wins.
    """
    src = "\n".join(lines)
    try:
        tree = ast.parse(src)
    except SyntaxError:
        return None
    # (lineno, kind, name, end_lineno), in source order.
    found = []

    def visit(node):
        if isinstance(node, ast.ClassDef):
            found.append((node.lineno, "classes", node.name,
                          getattr(node, "end_lineno", node.lineno)))
            for child in ast.iter_child_nodes(node):
                visit(child)
            return
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef)):
            found.append((node.lineno, "functions", node.name,
                          getattr(node, "end_lineno", node.lineno)))
            for child in ast.iter_child_nodes(node):
                visit(child)
            return
        if isinstance(node, ast.Import):
            for alias in node.names:
                found.append((node.lineno, "imports", alias.name,
                              getattr(node, "end_lineno", node.lineno)))
            return
        if isinstance(node, ast.ImportFrom):
            dots = "." * node.level
            mod = dots + (node.module or "")
            if mod:
                found.append((node.lineno, "imports", mod,
                              getattr(node, "end_lineno", node.lineno)))
            return
        if isinstance(node, ast.Name) and isinstance(node.ctx, ast.Store):
            kind = "constants" if node.id.isupper() else "variables"
            found.append((node.lineno, kind, node.id, node.lineno))
            return
        for child in ast.iter_child_nodes(node):
            visit(child)

    visit(tree)
    found.sort(key=lambda t: t[0])
    for lineno, kind, n, end in found:
        if n == name:
            return (kind, lineno, end)
    return None


def _regex_locate(lines, name, func_res, var_res, class_res,
                  const_res=None, arrow_re=None, import_res=None,
                  line_comment="//", methods=None):
    """(kind, start, end) of `name`'s definition, lines 1-based,
    or None if not defined. Same regexes and per-line priority as
    `_regex_extract` (class, function, arrow-function, variable,
    constant, import); the first matching line in source order
    wins. Functions and classes get their block end from
    `_block_end`; variables, constants and imports are one line.
    `methods` is the (name, line_idx) list from
    `extract_js_methods`, for JS class methods.
    """
    for i, line in enumerate(lines):
        for rx in class_res:
            m = rx.search(line)
            if m and m.group(1) == name:
                end = _block_end(lines, i, line_comment)
                return ("classes", i + 1, end + 1)
        for rx in func_res:
            m = rx.search(line)
            if m and m.group(1) == name:
                end = _block_end(lines, i, line_comment)
                return ("functions", i + 1, end + 1)
        if arrow_re is not None:
            m = arrow_re.search(line)
            if m and m.group(1) == name:
                end = _block_end(lines, i, line_comment)
                return ("functions", i + 1, end + 1)
        for rx in var_res:
            m = rx.search(line)
            if m and name in _split_names(m.group(1)):
                return ("variables", i + 1, i + 1)
        for rx in (const_res or []):
            m = rx.search(line)
            if m and name in _split_names(m.group(1)):
                return ("constants", i + 1, i + 1)
        for rx in (import_res or []):
            m = rx.search(line)
            if m and m.group(1) == name:
                return ("imports", i + 1, i + 1)
    if methods:
        for mname, idx in methods:
            if mname == name:
                end = _block_end(lines, idx, line_comment)
                return ("functions", idx + 1, end + 1)
    return None


def locate_file(path, name):
    """(kind, start, end) of `name`'s definition in `path`,
    lines 1-based, or None if the file has no extractor or the
    name is not defined there."""
    ext = os.path.splitext(path)[1].lower()
    lines = read_lines(path)
    if lines is None:
        return None
    if ext == ".py":
        return locate_python(lines, name)
    if ext == ".go":
        return _regex_locate(lines, name, func_res=[GO_FUNC_RE],
                             var_res=[GO_VAR_RE, GO_SHORT_RE],
                             class_res=[GO_TYPE_RE],
                             const_res=[GO_CONST_RE])
    if ext == ".rs":
        return _regex_locate(lines, name, func_res=[RUST_FN_RE],
                             var_res=[RUST_LET_RE],
                             class_res=[RUST_TYPE_RE],
                             const_res=[RUST_CONST_RE, RUST_STATIC_RE],
                             import_res=[RUST_USE_RE])
    if ext in (".js", ".jsx", ".ts", ".tsx"):
        methods = extract_js_methods(lines)
        return _regex_locate(
            lines, name, func_res=[JS_FUNC_RE],
            var_res=[JS_LET_VAR_RE], class_res=[JS_CLASS_RE],
            const_res=[JS_CONST_RE], arrow_re=JS_ARROW_RE,
            import_res=[JS_IMPORT_RE, JS_EXPORT_FROM_RE,
                        JS_REQUIRE_RE],
            methods=methods)
    if ext in (".ps1", ".psm1", ".psd1"):
        return _regex_locate(lines, name, func_res=[PS_FUNC_RE],
                             var_res=[PS_VAR_RE],
                             class_res=[PS_CLASS_RE],
                             import_res=[PS_IMPORT_RE, PS_USING_RE,
                                       PS_REQUIRES_RE],
                             line_comment="#")
    return None


def cmd_locate(path, name, context, json_out):
    """`locate <file> <name>`: print the definition's line range
    and the source lines in it.

    The range is expanded by `context` lines above and below
    (default 2), clamped to the file; the printed lines are
    exactly that expanded range, so no second fetch call is
    needed. Returns 0 on a hit, 1 when the name is not defined
    in the file, 2 on a bad path.
    """
    if not os.path.isfile(path):
        print(f"defs_scan: not a file: {path}", file=sys.stderr)
        return 2
    found = locate_file(path, name)
    if found is None:
        print(f"defs_scan: {name!r} is not defined in {path}",
              file=sys.stderr)
        return 1
    kind, start, end = found
    lines = read_lines(path)
    total = len(lines) if lines is not None else end
    start = max(1, start - context)
    end = min(total, end + context)
    shown = lines[start - 1:end] if lines is not None else []
    if json_out:
        print(json.dumps({"file": path, "name": name, "kind": kind,
                          "start": start, "end": end,
                          "lines": shown}, indent=2))
        return 0
    singular = {"classes": "class", "functions": "function",
                "variables": "variable", "constants": "constant",
                "imports": "import"}[kind]
    out = [f"{start}-{end} | {singular} {name}"]
    out.extend(f"{n} | {text}" for n, text in
               zip(range(start, end + 1), shown))
    print("\n".join(out))
    return 0


# ---------------------------------------------------------------- scanning

def read_lines(path):
    try:
        if os.path.getsize(path) > MAX_BYTES:
            return None
        with open(path, "r", encoding="utf-8") as f:
            return f.read().splitlines()
    except (OSError, UnicodeDecodeError):
        return None


def parse_depth(value):
    """A --depth value: None (all) or a non-negative int.

    Accepts "all" (also "-1") or a number. Returns ("bad",) on
    anything else, so the caller can report it.
    """
    if value in ("all", "ALL", "-1"):
        return None
    try:
        n = int(value)
    except ValueError:
        return "bad"
    if n < 0:
        return "bad"
    return n


def scan_file(path, max_depth=None):
    """Dict of name lists for `path`, or an empty dict of lists."""
    ext = os.path.splitext(path)[1].lower()
    extractor = EXTRACTORS.get(ext)
    if extractor is None:
        return {"classes": [], "functions": [], "variables": [],
                "constants": [], "imports": []}
    lines = read_lines(path)
    if lines is None:
        return {"classes": [], "functions": [], "variables": [],
                "constants": [], "imports": []}
    return extractor(lines, max_depth=max_depth)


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


PARTS = ("imports", "classes", "functions", "variables", "constants")


def compare_files(paths, max_depth=None):
    """(shared, only_by_file) dicts of name lists per part, for
    two or more files.

    shared: names present in every file, in the first file's
    order. only_by_file: one dict per file, names present in that
    file but in no other file, in that file's order.
    """
    found = [scan_file(p, max_depth=max_depth) for p in paths]
    shared = {}
    only_by_file = [{} for _ in paths]
    for part in PARTS:
        sets = [set(f[part]) for f in found]
        inter = set.intersection(*sets) if sets else set()
        if inter:
            shared[part] = [n for n in found[0][part] if n in inter]
        for idx, f in enumerate(found):
            others = set()
            for j, s in enumerate(sets):
                if j != idx:
                    others |= s
            only = [n for n in f[part] if n not in others]
            if only:
                only_by_file[idx][part] = only
    return shared, only_by_file


def _render_parts(names_by_part, numbered):
    """Text lines for a {part: [names]} dict, in PARTS order."""
    lines = []
    for part in PARTS:
        names = names_by_part.get(part)
        if not names:
            continue
        if numbered:
            lines.append(f"{part}({len(names)}):")
            lines.extend(
                f"{n}. {name}" for n, name in enumerate(names, 1)
            )
        else:
            lines.append(f"{part}({len(names)}): " + ", ".join(names))
    return lines


def cmd_compare(mode, paths, max_depth, show, numbered, json_out):
    """`same` / `diff` between two or more files. Returns an exit
    code. `same` lists what all files share; `diff` lists, per
    file, what is only in that file (in no other file)."""
    for p in paths:
        if not os.path.isfile(p):
            print(f"defs_scan: not a file: {p}", file=sys.stderr)
            return 2
    shared, only_by_file = compare_files(paths, max_depth)
    # Apply the --no-* filters.
    for part in PARTS:
        if not show[part]:
            shared.pop(part, None)
            for only in only_by_file:
                only.pop(part, None)
    if mode == "same":
        if json_out:
            print(json.dumps({"files": paths, "shared": shared},
                             indent=2))
            return 0
        if not shared:
            print("no shared definitions between "
                  + ", ".join(paths), file=sys.stderr)
            return 0
        lines = ["shared between " + ", ".join(paths) + ":"]
        lines.extend(_render_parts(shared, numbered))
        print("\n".join(lines))
        return 0
    # diff
    if json_out:
        only_in = {p: only for p, only in zip(paths, only_by_file)
                   if only}
        print(json.dumps({"files": paths, "only_in": only_in},
                         indent=2))
        return 0
    if not any(only_by_file):
        print("no differences between " + ", ".join(paths),
              file=sys.stderr)
        return 0
    sections = []
    for p, only in zip(paths, only_by_file):
        if only:
            sections.append("only in {}:\n{}".format(
                p, "\n".join(_render_parts(only, numbered))))
    print("\n\n".join(sections))
    return 0


def main(argv):
    show = {part: True for part in PARTS}
    numbered = False
    json_out = False
    max_depth = None  # default: all levels
    include_tests = False
    context = 2  # --context N for locate: lines above/below
    positional = []
    i = 0
    rest = argv[1:]
    while i < len(rest):
        a = rest[i]
        if a in ("-h", "--help"):
            print(__doc__.strip().split("\n\n")[0])
            print()
            print("Usage: python3 defs_scan.py [--no-imports] "
                  "[--no-classes] [--no-functions] [--no-variables] "
                  "[--no-constants] [--numbered] [--json] "
                  "[--depth N|all] [--include-tests] [path]")
            print("  python3 defs_scan.py same|diff [--depth N|all] "
                  "[--no-*] [--numbered] [--json] "
                  "<file1> <file2> [...]")
            print("  python3 defs_scan.py locate [--context N] "
                  "[--json] <file> <name>")
            print("  path: dir or file; default: .")
            print("  --no-imports / --no-classes / --no-functions / "
                  "--no-variables / --no-constants: hide that part")
            print("  --numbered: numbered-list view instead of the "
                  "default comma-separated view")
            print("  --json: JSON array (scan) or object (same/diff), "
                  "takes precedence over --numbered")
            print("  --depth N|all: how deep to scan; 0 = top level "
                  "only, 1 = one level in, all = everything "
                  "(the default)")
            print("  --context N: for locate, lines above and below "
                  "the definition to include (default 2, 0 = exact)")
            print("  --include-tests: also scan test dirs/files "
                  "(testdata, *_test.go, ...)")
            return 0
        elif a == "--no-imports":
            show["imports"] = False
        elif a == "--no-classes":
            show["classes"] = False
        elif a == "--no-functions":
            show["functions"] = False
        elif a == "--no-variables":
            show["variables"] = False
        elif a == "--no-constants":
            show["constants"] = False
        elif a == "--numbered":
            numbered = True
        elif a == "--json":
            json_out = True
        elif a == "--all":
            print("defs_scan: --all is gone -- the full scan is now "
                  "the default; use --depth N to limit it "
                  "(--depth 0 = top level only)", file=sys.stderr)
            return 2
        elif a == "--depth" or a.startswith("--depth="):
            if a.startswith("--depth="):
                value = a[len("--depth="):]
            else:
                i += 1
                if i >= len(rest):
                    print("defs_scan: --depth needs a value "
                          "(N or all)", file=sys.stderr)
                    return 2
                value = rest[i]
            parsed = parse_depth(value)
            if parsed == "bad":
                print(f"defs_scan: bad --depth value: {value} "
                      f"(use N or all)", file=sys.stderr)
                return 2
            max_depth = parsed
        elif a == "--context" or a.startswith("--context="):
            if a.startswith("--context="):
                value = a[len("--context="):]
            else:
                i += 1
                if i >= len(rest):
                    print("defs_scan: --context needs a value (N)",
                          file=sys.stderr)
                    return 2
                value = rest[i]
            try:
                context = int(value)
            except ValueError:
                print(f"defs_scan: bad --context value: {value} "
                      f"(use a number)", file=sys.stderr)
                return 2
            if context < 0:
                print(f"defs_scan: bad --context value: {value} "
                      f"(use 0 or more)", file=sys.stderr)
                return 2
        elif a == "--include-tests":
            include_tests = True
        else:
            positional.append(a)
        i += 1
    if positional and positional[0] in ("same", "diff"):
        if len(positional) == 1:
            pass  # a file literally named same/diff; scan it below
        elif len(positional) >= 3:
            return cmd_compare(positional[0], positional[1:],
                               max_depth, show, numbered, json_out)
        else:
            print(f"defs_scan: {positional[0]} needs at least two "
                  f"files: {positional[0]} <file1> <file2> [...]",
                  file=sys.stderr)
            return 2
    if positional and positional[0] == "locate":
        if len(positional) == 3:
            return cmd_locate(positional[1], positional[2],
                              context, json_out)
        if len(positional) == 1:
            pass  # a file literally named locate; scan it below
        else:
            print("defs_scan: locate needs a file and a name: "
                  "locate <file> <name>", file=sys.stderr)
            return 2
    root = positional[0] if positional else "."
    if not os.path.exists(root):
        print(f"defs_scan: no such path: {root}", file=sys.stderr)
        return 2
    is_dir = os.path.isdir(root)
    results = []
    for path in iter_files(root, include_tests):
        found = scan_file(path, max_depth=max_depth)
        entry = {"path": os.path.relpath(path, root) if is_dir else path}
        if show["imports"] and found["imports"]:
            entry["imports"] = found["imports"]
        if show["classes"] and found["classes"]:
            entry["classes"] = found["classes"]
        if show["functions"] and found["functions"]:
            entry["functions"] = found["functions"]
        if show["variables"] and found["variables"]:
            entry["variables"] = found["variables"]
        if show["constants"] and found["constants"]:
            entry["constants"] = found["constants"]
        if len(entry) > 1:
            results.append(entry)
    if not results:
        if json_out:
            print("[]")
        else:
            print("no definitions found", file=sys.stderr)
        return 0
    if json_out:
        print(json.dumps(results, indent=2))
        return 0
    blocks = []
    for entry in results:
        lines = [entry["path"] + ":"]
        for key, label in (("imports", "imports"),
                           ("classes", "classes"),
                           ("functions", "functions"),
                           ("variables", "variables"),
                           ("constants", "constants")):
            names = entry.get(key)
            if not names:
                continue
            if numbered:
                lines.append(f"{label}({len(names)}):")
                lines.extend(
                    f"{n}. {name}" for n, name in enumerate(names, 1)
                )
            else:
                lines.append(f"{label}({len(names)}): " + ", ".join(names))
        blocks.append("\n".join(lines))
    print("\n\n".join(blocks))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
