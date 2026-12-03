#!/usr/bin/env python3
"""flag_scan.py -- prototype: detect flag-definition sections in code.

Standalone test script, separate from rrg. Scans a directory (or a single
file; defaults to the current directory) for *defined* flags -- the flags a
script defines for its own CLI -- and prints, per file, the line range of
each flag section plus the flags in it:

    <filepath>:
    flag (N) [L:start-end]
    <flag1>, <flag2>, ...

Usage:
    python3 flag_scan.py [path]

Detectors (regex-based, prototype-grade). Defined flags only; flags and
commands a script *calls* are raw strings with no clean meaning and are
not detected.
  PowerShell (.ps1/.psm1/.psd1): param(...) block, [type]$Name entries.
    Range is the whole block; flags are the $Names.
  Python (.py): argparse add_argument(...) and click @click.option(...).
    Flags are the string literals starting with '-' on the call line.
  Go (.go): flag.String/Bool/Int/...("name", ...) and the Var forms,
    on the package (flag./pflag.) and on a FlagSet variable created by
    flag.NewFlagSet / pflag.NewFlagSet (any variable name, not just `fs`).
    FlagSet variables are collected in a first pass, so a file that only
    uses `fs.String(...)` still finds its flags. Hand-rolled parsing is
    also covered: a `switch` on an argument whose `case` labels are
    "--flag" string literals (codegos's parseArgs does this instead of
    using the flag package). A case label starting with "-" is a flag;
    a plain word (case "go":) is a subcommand, left for command_scan.
  JS/TS (.js/.ts/.mjs/.cjs): commander/yargs .option('...', ...).
  Rust (.rs): clap builder Arg::new("name") and derive #[arg(...)] fields
    in a #[derive(... Parser|Args)] struct (long = `long = "..."` or the
    kebab-cased field name; short = `short = 'x'` or the field's first
    letter for a bare `short`). Subcommand/flatten fields are skipped.

A section is a run of flag lines with gaps of at most GAP lines between
them (blank lines and comments inside a section are fine). Files with no
flag section are skipped silently. Binary/unreadable/oversized files are
skipped. Hidden directories and common build/dependency dirs are not
walked.

Known prototype limits (documented, not bugs to chase here):
  - Flags built dynamically (variables, loops, string concatenation)
    and hand-rolled parsing ($1, sys.argv by hand, getopts) have no
    declarative shape to match, so they are missed.
  - Multi-line calls only contribute the flags on the opening line.
    (The flag name is on the opening line in the files tested so far;
    a call split as `fs.String(\n "name", ...)` is still missed.)
  - Go: a FlagSet stored in a struct field (cmd.Flags = NewFlagSet)
    is not tracked -- only local variables and package-level calls.
    A FlagSet variable defined in another file is not visible either.
  - The PowerShell paren matcher counts '(' / ')' textually, so a
    paren inside a string literal inside param(...) can shift the
    closing line.
  - Subcommands (argparse subparsers, clap Subcommand enums) are not
    extracted; this prototype covers flags only.
"""

import os
import re
import sys

GAP = 8                    # max lines between flag lines in one section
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

EXT_DETECTORS = {
    ".ps1": "powershell", ".psm1": "powershell", ".psd1": "powershell",
    ".py": "python",
    ".go": "go",
    ".js": "js", ".ts": "js", ".mjs": "js", ".cjs": "js",
    ".rs": "rust",
}


# ---------------------------------------------------------------- helpers

def group_matches(matches, gap=GAP):
    """Group (lineno, [tokens]) matches into sections.

    A new section starts when the gap to the previous flag line exceeds
    `gap`. Returns [(start, end, [tokens in order, deduplicated])].
    """
    sections = []
    cur = None
    for lineno, toks in sorted(matches):
        if cur is None or lineno - cur[1] > gap:
            if cur is not None:
                sections.append(cur)
            cur = (lineno, lineno, list(toks))
        else:
            merged = cur[2] + [t for t in toks if t not in cur[2]]
            cur = (cur[0], lineno, merged)
    if cur is not None:
        sections.append(cur)
    return sections


def kebab(name):
    return name.replace("_", "-")


# ---------------------------------------------------------------- PowerShell

PS_PARAM_RE = re.compile(r"^\s*param\s*\(", re.IGNORECASE)
PS_DECL_RE = re.compile(r"\[([A-Za-z]+(?:\[\])?)\]\s*\$([A-Za-z_]\w*)")


def detect_powershell(lines):
    sections = []
    i = 0
    while i < len(lines):
        if not PS_PARAM_RE.match(lines[i]):
            i += 1
            continue
        depth = 0
        j = i
        while j < len(lines):
            depth += lines[j].count("(") - lines[j].count(")")
            if depth <= 0:
                break
            j += 1
        end = min(j, len(lines) - 1)
        toks = []
        for k in range(i, end + 1):
            for m in PS_DECL_RE.finditer(lines[k]):
                tok = "$" + m.group(2)
                if tok not in toks:
                    toks.append(tok)
        if toks:
            sections.append((i + 1, end + 1, toks))
        i = end + 1
    return sections


# ---------------------------------------------------------------- Python

PY_FLAG_STR = re.compile(r"""(['"])(--?[A-Za-z0-9][A-Za-z0-9_-]*)\1""")


def detect_python(lines):
    matches = []
    for idx, line in enumerate(lines):
        if "add_argument(" in line or "option(" in line:
            toks = [m.group(2) for m in PY_FLAG_STR.finditer(line)]
            if toks:
                matches.append((idx + 1, toks))
    return group_matches(matches)


# ---------------------------------------------------------------- Go

GO_FLAG_TYPES = (
    r"String|Bool|Int|Int64|Uint|Uint64|Float64|Duration|Text|Var|Func"
)
# A FlagSet variable is created by flag.NewFlagSet / pflag.NewFlagSet.
# Any variable name works (fs, defaultCmd, handleCmd, ...), not just `fs`.
GO_FLAGSET_RE = re.compile(
    r"(?:^|\s)([A-Za-z_]\w*)\s*:?=\s*(?:flag|pflag)\.NewFlagSet\s*\("
)
GO_FLAGSET_VAR_RE = re.compile(
    r"^\s*var\s+([A-Za-z_]\w*)\b[^=]*=\s*(?:flag|pflag)\.NewFlagSet\s*\("
)
# Hand-rolled flag dispatch: case labels that are string literals,
# e.g. case "--full": / case "--plain", "--json":. Only labels
# starting with "-" are flags; a plain word is a subcommand.
GO_CASE_RE = re.compile(r'\bcase\s+((?:"[^"]*"\s*,?\s*)+):')


def detect_go(lines):
    # Pass 1: collect FlagSet variable names from NewFlagSet assignments.
    flagsets = set()
    for line in lines:
        for m in GO_FLAGSET_RE.finditer(line):
            flagsets.add(m.group(1))
        m = GO_FLAGSET_VAR_RE.match(line)
        if m:
            flagsets.add(m.group(1))
    # Pass 2: flag-defining calls. Receivers: the flag/pflag packages,
    # flag.CommandLine, and any collected FlagSet variable. The optional
    # first argument covers the Var forms (StringVar(&v, "name", ...) and
    # Var(value, "name", ...)), where the name is the second argument;
    # for the plain forms (String("name", ...), Func("name", ...)) the
    # name is the first string literal and the optional group skips
    # nothing. A receiver that is not a known FlagSet is deliberately
    # not matched, so slog.String("key", "value") is not a false flag.
    receivers = ["flag", "pflag", "flag.CommandLine", "pflag.CommandLine"]
    receivers.extend(sorted(flagsets))
    recv_re = "(?:" + "|".join(re.escape(r) for r in receivers) + ")"
    call_re = re.compile(
        r"\b" + recv_re + r"\.(?:" + GO_FLAG_TYPES + r")(?:Var)?"
        r"\s*\(\s*(?:[^,\"]+,\s*)?\"([^\"]+)\""
    )
    matches = []
    for idx, line in enumerate(lines):
        toks = ["-" + m.group(1) for m in call_re.finditer(line)]
        if toks:
            matches.append((idx + 1, toks))
    # Hand-rolled parsing: case labels that are "--flag" string
    # literals in a switch on an argument (codegos's parseArgs).
    # The literal is kept as written (--full), since hand-rolled code
    # matches the exact string; the flag package accepts -name and
    # --name interchangeably, so those are normalised to -name above.
    for idx, line in enumerate(lines):
        for m in GO_CASE_RE.finditer(line):
            toks = []
            for lit in re.findall(r'"([^"]*)"', m.group(1)):
                if lit.startswith("-") and lit not in toks:
                    toks.append(lit)
            if toks:
                matches.append((idx + 1, toks))
    return group_matches(matches)


# ---------------------------------------------------------------- JS / TS

JS_OPT_RE = re.compile(r"""\.option\(\s*(['"])([^'"]+)\1""")


def _js_tokens(s):
    out = []
    for part in s.split(","):
        part = part.strip()
        if not part:
            continue
        # '--port <n>' -> '--port'; the placeholder is not the flag.
        token = part.split()[0]
        if token.startswith("-"):
            out.append(token)
        elif re.match(r"^[A-Za-z0-9][A-Za-z0-9_-]*$", token):
            out.append("--" + token)
    return out


def detect_js(lines):
    matches = []
    for idx, line in enumerate(lines):
        toks = []
        for m in JS_OPT_RE.finditer(line):
            toks.extend(_js_tokens(m.group(2)))
        if toks:
            matches.append((idx + 1, toks))
    return group_matches(matches)


# ---------------------------------------------------------------- Rust

RS_ARG_NEW_RE = re.compile(r"""Arg::new\("([^"]+)"\)""")
RS_DERIVE_RE = re.compile(r"#\[derive\([^)]*\b(?:Parser|Args)\b")
RS_ARG_ATTR_RE = re.compile(r"#\[arg\(([^)]*)\)\]")
RS_FIELD_RE = re.compile(r"^\s*(?:pub\s+)?([a-z_][a-z0-9_]*)\s*:")
RS_LONG_RE = re.compile(r'\blong\s*=\s*"([^"]+)"')
RS_SHORT_RE = re.compile(r"\bshort\s*=\s*'([^'])'")


def _clap_field_tokens(attr_text, field_name):
    """Tokens for one clap derive field: short (if any) then long."""
    if "subcommand" in attr_text or "flatten" in attr_text:
        return []
    long_m = RS_LONG_RE.search(attr_text)
    long = "--" + (long_m.group(1) if long_m else kebab(field_name))
    toks = []
    short_m = RS_SHORT_RE.search(attr_text)
    if short_m:
        toks.append("-" + short_m.group(1))
    elif re.search(r"\bshort\b", attr_text):
        toks.append("-" + field_name[0])
    toks.append(long)
    return toks


def detect_rust_derive(lines):
    sections = []
    i = 0
    while i < len(lines):
        if not RS_DERIVE_RE.search(lines[i]):
            i += 1
            continue
        # Find the struct opening within the next few lines.
        j = i
        struct_line = None
        while j < min(i + 5, len(lines)):
            if re.search(r"\bstruct\s+\w+\s*\{", lines[j]):
                struct_line = j
                break
            j += 1
        if struct_line is None:
            i += 1
            continue
        depth = 0
        matches = []
        pending_attr = ""
        k = struct_line
        while k < len(lines):
            depth += lines[k].count("{") - lines[k].count("}")
            attr_m = RS_ARG_ATTR_RE.search(lines[k])
            if attr_m:
                pending_attr = attr_m.group(1)
            else:
                field_m = RS_FIELD_RE.match(lines[k])
                if field_m and pending_attr:
                    toks = _clap_field_tokens(pending_attr, field_m.group(1))
                    if toks:
                        matches.append((k + 1, toks))
                    pending_attr = ""
                elif field_m:
                    pending_attr = ""
            if depth <= 0 and k > struct_line:
                break
            k += 1
        if matches:
            # One section per struct: the struct itself is the flag
            # section, so use its full span (derive line to closing
            # brace) rather than grouping by line gaps between fields.
            toks = []
            for _, t in matches:
                toks.extend(x for x in t if x not in toks)
            sections.append((i + 1, k + 1, toks))
        i = k + 1
    return sections


def detect_rust(lines):
    matches = []
    for idx, line in enumerate(lines):
        toks = ["--" + m.group(1) for m in RS_ARG_NEW_RE.finditer(line)]
        if toks:
            matches.append((idx + 1, toks))
    sections = group_matches(matches)
    sections.extend(detect_rust_derive(lines))
    sections.sort(key=lambda s: s[0])
    return sections


# ---------------------------------------------------------------- scanning

DETECTORS = {
    "powershell": detect_powershell,
    "python": detect_python,
    "go": detect_go,
    "js": detect_js,
    "rust": detect_rust,
}


def read_lines(path):
    try:
        if os.path.getsize(path) > MAX_BYTES:
            return None
        with open(path, "r", encoding="utf-8") as f:
            return f.read().splitlines()
    except (OSError, UnicodeDecodeError):
        return None


def scan_file(path):
    ext = os.path.splitext(path)[1].lower()
    kind = EXT_DETECTORS.get(ext)
    if kind is None:
        return []
    lines = read_lines(path)
    if lines is None:
        return []
    return DETECTORS[kind](lines)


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
    args = [a for a in argv[1:] if a != "--include-tests"]
    include_tests = len(args) != len(argv) - 1
    if args and args[0] in ("-h", "--help"):
        print(__doc__.strip().split("\n\n")[0])
        print()
        print("Usage: python3 flag_scan.py [--include-tests] [path]")
        print("  path: dir or file; default: .")
        print("  --include-tests: also scan test dirs/files (testdata, *_test.go, ...)")
        return 0
    root = args[0] if args else "."
    if not os.path.exists(root):
        print(f"flag_scan: no such path: {root}", file=sys.stderr)
        return 2
    is_dir = os.path.isdir(root)
    blocks = []
    for path in iter_files(root, include_tests):
        sections = scan_file(path)
        if not sections:
            continue
        display = os.path.relpath(path, root) if is_dir else path
        block = [display + ":"]
        for start, end, toks in sections:
            block.append(f"flag ({len(toks)}) [L:{start}-{end}]")
            block.append(", ".join(toks))
        blocks.append("\n".join(block))
    if blocks:
        print("\n\n".join(blocks))
    else:
        print("no flag sections found", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
