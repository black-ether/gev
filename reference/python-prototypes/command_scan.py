#!/usr/bin/env python3
"""command_scan.py -- prototype: detect command/subcommand sections in code.

Companion to flag_scan.py (same folder, same output shape), still separate
from rrg -- Jo's call was to keep the pieces standalone until all of them
are complete, then fold them into rrg together. Scans a directory (or a
single file; defaults to the current directory) for the *subcommands* a
program defines, and prints, per file, the line range of each command
section plus the command names in it:

    <filepath>:
    command (N) [L:start-end]
    <name1>, <name2>, ...

Usage:
    python3 command_scan.py [path]

Detectors (regex-based, prototype-grade). Defined subcommands only; the
commands a script *calls* (shelling out, subprocess, os.system) are raw
strings with no clean meaning and are not detected.
  PowerShell (.ps1/.psm1/.psd1): a `switch (...) { ... }` block; the
    quoted case labels are the commands. Range is the whole switch;
    nested switches inside it are skipped (their cases dispatch on
    something else, e.g. a status value, not commands).
  Python (.py): argparse subparsers (`add_parser("name")`, grouped;
    the section extends up to a preceding `add_subparsers(` line) and
    click (`@click.command("name")`, `@group.command(...)`,
    `@click.group(...)`; name from the string arg or the decorated
    function; range is the decorator line to the end of the function).
  Rust (.rs): clap `#[derive(Subcommand)]` enums (variants, kebab-cased;
    range is the whole enum) and builder `.subcommand(Command::new("x"))`.
  Go (.go): cobra `Use: "name ..."` fields (first word is the name).
  JS/TS (.js/.ts/.mjs/.cjs): commander/yargs `.command('name ...')`
    (first word is the name) and the yargs object form
    `.command({ command: 'name', ... })`.
  Shell (.sh/.bash): `case ... in ... esac` dispatch, but only when the
    subject is the script's command argument -- a positional parameter
    ($1, $@, ${1:-} ...) or a command-named variable ($cmd, $command,
    $action, $arg, ...). The `name)` (or first alternative of
    `name|alias)`) patterns are the commands; names must start with a
    letter and be at least two characters, so single-letter getopts
    options (b, d, x) and numbers (0-7) are not reported. `*)` and glob
    patterns are skipped. Other case statements (platform, arch, env
    flags, booleans, staging paths) are value dispatch, not commands.

A file may have several command sections (e.g. one per click command);
each prints as its own `command (N)` block. Files with no command
section are skipped silently. Binary/unreadable/oversized files are
skipped. Hidden directories and common build/dependency dirs are not
walked.

Known prototype limits (documented, not bugs to chase here):
  - Commands built dynamically (variables, loops, string concatenation)
    and hand-rolled dispatch (`if argv[1] == ...`, `switch` on a computed
    value with non-literal cases) have no declarative shape to match.
  - A `switch`/`case` on a status or enum value looks identical to a
    command dispatch; the prototype reports it as a command section.
    (Nested switches inside a command switch are skipped, but a lone
    status switch at top level is not distinguishable.)
  - Click command aliases (`name=` on a group command) and cobra aliases
    are not extracted; only the primary name is listed.
  - Bash: only the first alternative of `name|alias)` is listed.
  - The PowerShell brace matcher counts '{' / '}' textually, so an
    unmatched brace inside a string literal inside a switch can shift
    the closing line.
"""

import os
import re
import sys

GAP = 8                    # max lines between command lines in one section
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
    ".rs": "rust",
    ".go": "go",
    ".js": "js", ".ts": "js", ".mjs": "js", ".cjs": "js",
    ".sh": "bash", ".bash": "bash",
}


# ---------------------------------------------------------------- helpers

def group_matches(matches, gap=GAP):
    """Group (lineno, [names]) matches into sections.

    A new section starts when the gap to the previous command line exceeds
    `gap`. Returns [(start, end, [names in order, deduplicated])].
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
    # snake_case and CamelCase -> kebab-case: list_notes -> list-notes,
    # RunCommand -> run-command, Get -> get.
    s = re.sub(r"(?<!^)(?=[A-Z])", "-", name).replace("_", "-")
    return s.lower()


# ---------------------------------------------------------------- PowerShell

PS_SWITCH_RE = re.compile(r"^\s*switch\s+(?:-\w+\s+)*\(.*\)\s*\{", re.IGNORECASE)
PS_CASE_RE = re.compile(r"""^\s*(['"])([^'"]+)\1\s*\{""")


def detect_powershell(lines):
    sections = []
    i = 0
    while i < len(lines):
        if not PS_SWITCH_RE.match(lines[i]):
            i += 1
            continue
        depth = 0
        j = i
        labels = []
        while j < len(lines):
            line = lines[j]
            # Check the label BEFORE updating depth: the case line's own
            # '{' opens the case body, so after the update depth is 2.
            if depth == 1 and j > i:
                m = PS_CASE_RE.match(line)
                if m and m.group(2).lower() != "default":
                    if m.group(2) not in labels:
                        labels.append(m.group(2))
            depth += line.count("{") - line.count("}")
            if depth <= 0 and j > i:
                break
            j += 1
        end = min(j, len(lines) - 1)
        if labels:
            sections.append((i + 1, end + 1, labels))
        # Skip past this switch so nested switches inside it are not
        # reported as their own command sections.
        i = end + 1
    return sections


# ---------------------------------------------------------------- Python

ADD_PARSER_RE = re.compile(r"""\.add_parser\(\s*(['"])([^'"]+)\1""")
ADD_SUBPARSERS_RE = re.compile(r"""\.add_subparsers\(""")

CLICK_NAMED_RE = re.compile(
    r"""@(?:click|\w+)\.(?:command|group)\(\s*(['"])([^'"]+)\1""")
CLICK_BARE_RE = re.compile(
    r"""@(?:click|\w+)\.(?:command|group)\(\s*\)""")
DEF_RE = re.compile(r"""^\s*def\s+([A-Za-z_]\w*)\s*\(""")


def _py_func_end(lines, def_idx):
    """0-based index of the last line of the function starting at def_idx."""
    indent = len(lines[def_idx]) - len(lines[def_idx].lstrip())
    end = def_idx
    for k in range(def_idx + 1, len(lines)):
        line = lines[k]
        if not line.strip():
            continue
        if len(line) - len(line.lstrip()) <= indent:
            break
        end = k
    return end


def _click_sections(lines):
    sections = []
    for idx, line in enumerate(lines):
        named = CLICK_NAMED_RE.search(line)
        bare = CLICK_BARE_RE.search(line) if not named else None
        if not named and not bare:
            continue
        name = named.group(2) if named else None
        # Find the decorated function. Option decorators may sit between
        # the command decorator and the def, and a decorator call may
        # span several lines, so scan up to 80 lines tracking paren
        # depth: only a `def` at depth 0 counts, and a top-level line
        # that is neither a decorator nor a def ends the search.
        def_idx = None
        def_name = None
        paren_depth = 0
        for k in range(idx + 1, min(idx + 81, len(lines))):
            line = lines[k]
            if paren_depth == 0:
                dm = DEF_RE.match(line)
                if dm:
                    def_idx = k
                    def_name = dm.group(1)
                    break
                stripped = line.strip()
                if stripped and not stripped.startswith("@"):
                    break
            paren_depth += line.count("(") - line.count(")")
        if name is None:
            name = kebab(def_name) if def_name else None
        if name is None:
            continue
        end = _py_func_end(lines, def_idx) if def_idx is not None else idx
        sections.append((idx + 1, end + 1, [name]))
    return sections


def detect_python(lines):
    matches = []
    for idx, line in enumerate(lines):
        toks = [m.group(2) for m in ADD_PARSER_RE.finditer(line)]
        if toks:
            matches.append((idx + 1, toks))
    sections = group_matches(matches)
    # Extend a section up to a preceding add_subparsers( line.
    extended = []
    for start, end, toks in sections:
        for k in range(max(0, start - 4), start - 1):
            if ADD_SUBPARSERS_RE.search(lines[k]):
                start = k + 1
                break
        extended.append((start, end, toks))
    extended.extend(_click_sections(lines))
    extended.sort(key=lambda s: s[0])
    return extended


# ---------------------------------------------------------------- Rust

RS_SUB_DERIVE_RE = re.compile(r"#\[derive\([^)]*\bSubcommand\b")
RS_ENUM_RE = re.compile(r"\benum\s+(\w+)\s*\{")
RS_VARIANT_RE = re.compile(r"^\s*([A-Z][A-Za-z0-9_]*)\s*(?:\{|,|\(|$)")
RS_BUILDER_RE = re.compile(
    r"""\.subcommand\(\s*Command::new\(\s*(['"])([^'"]+)\1""")


def _clap_enum_sections(lines):
    sections = []
    i = 0
    while i < len(lines):
        if not RS_SUB_DERIVE_RE.search(lines[i]):
            i += 1
            continue
        j = i
        enum_line = None
        while j < min(i + 5, len(lines)):
            if RS_ENUM_RE.search(lines[j]):
                enum_line = j
                break
            j += 1
        if enum_line is None:
            i += 1
            continue
        depth = 0
        names = []
        k = enum_line
        while k < len(lines):
            # Check the variant BEFORE updating depth: the variant line's
            # own '{' opens its body, so after the update depth is 2.
            if depth == 1 and k > enum_line:
                vm = RS_VARIANT_RE.match(lines[k])
                if vm:
                    name = kebab(vm.group(1))
                    if name not in names:
                        names.append(name)
            depth += lines[k].count("{") - lines[k].count("}")
            if depth <= 0 and k > enum_line:
                break
            k += 1
        if names:
            sections.append((i + 1, min(k, len(lines) - 1) + 1, names))
        i = k + 1
    return sections


def detect_rust(lines):
    matches = []
    for idx, line in enumerate(lines):
        toks = [m.group(2) for m in RS_BUILDER_RE.finditer(line)]
        if toks:
            matches.append((idx + 1, toks))
    sections = group_matches(matches)
    sections.extend(_clap_enum_sections(lines))
    sections.sort(key=lambda s: s[0])
    return sections


# ---------------------------------------------------------------- Go (cobra)

COBRA_USE_RE = re.compile(r'\bUse\s*:\s*"([^"]+)"')


def detect_go(lines):
    matches = []
    for idx, line in enumerate(lines):
        toks = []
        for m in COBRA_USE_RE.finditer(line):
            first = m.group(1).split()
            if first:
                toks.append(first[0])
        if toks:
            matches.append((idx + 1, toks))
    return group_matches(matches)


# ---------------------------------------------------------------- JS / TS

JS_COMMAND_RE = re.compile(r"""\.command\(\s*(['"])([^'"]+)\1""")
JS_COMMAND_KEY_RE = re.compile(r"""\bcommand\s*:\s*(['"])([^'"]+)\1""")


def detect_js(lines):
    matches = []
    i = 0
    while i < len(lines):
        line = lines[i]
        toks = []
        for m in JS_COMMAND_RE.finditer(line):
            first = m.group(2).split()
            if first:
                toks.append(first[0])
        if toks:
            matches.append((i + 1, toks))
        elif ".command({" in line:
            # yargs object form: the command: 'name' key follows.
            for k in range(i + 1, min(i + 6, len(lines))):
                km = JS_COMMAND_KEY_RE.search(lines[k])
                if km:
                    first = km.group(2).split()
                    if first:
                        matches.append((k + 1, [first[0]]))
                    break
        i += 1
    return group_matches(matches)


# ---------------------------------------------------------------- Shell

BASH_CASE_RE = re.compile(r"^\s*case\s+(.+?)\s+in\b")
# First alternative: a letter, then at least one more word char, so
# single-letter getopts options (b, d, x) and numbers (0-7) are not
# reported as commands.
BASH_PATTERN_RE = re.compile(
    r"""^\s*([A-Za-z][A-Za-z0-9_-]+(?:\|[A-Za-z0-9_-]+)*)\)""")
BASH_ESAC_RE = re.compile(r"^\s*esac\b")
BASH_CASE_START_RE = re.compile(r"^\s*case\b")
_BASH_SUBJECT_VAR_RE = re.compile(r"^\$\{?([A-Za-z0-9_@*]+)")


def _bash_subject_is_command(subject):
    """True if a `case` subject is the script's command argument.

    Accepts a positional parameter ($1, $@, ${1:-} ...) or a variable
    whose name says command (cmd, command, action, subcommand, arg).
    Anything else -- $PLATFORM, $TARGET, $os, $arch, an env flag, a
    staging path -- is value dispatch, not a command dispatch.
    """
    s = subject.strip().strip('"').strip("'")
    m = _BASH_SUBJECT_VAR_RE.match(s)
    if not m:
        return False
    name = m.group(1)
    if name in ("@", "*") or name.isdigit():
        return True
    low = name.lower()
    return any(k in low for k in ("cmd", "command", "action", "subcommand", "arg"))


def detect_bash(lines):
    sections = []
    i = 0
    while i < len(lines):
        cm = BASH_CASE_RE.match(lines[i])
        if not cm or not _bash_subject_is_command(cm.group(1)):
            i += 1
            continue
        depth = 1
        names = []
        j = i
        # A first pattern may sit on the case line itself, after `in`.
        tail = lines[i][cm.end():]
        pm = BASH_PATTERN_RE.match(tail)
        if pm:
            names.append(pm.group(1).split("|")[0])
        j += 1
        while j < len(lines):
            line = lines[j]
            if BASH_CASE_START_RE.match(line):
                depth += 1
            elif BASH_ESAC_RE.match(line):
                depth -= 1
                if depth == 0:
                    break
            elif depth == 1:
                pm = BASH_PATTERN_RE.match(line)
                if pm:
                    name = pm.group(1).split("|")[0]
                    if name not in names:
                        names.append(name)
            j += 1
        end = min(j, len(lines) - 1)
        if names:
            sections.append((i + 1, end + 1, names))
        i = end + 1
    return sections


# ---------------------------------------------------------------- scanning

DETECTORS = {
    "powershell": detect_powershell,
    "python": detect_python,
    "rust": detect_rust,
    "go": detect_go,
    "js": detect_js,
    "bash": detect_bash,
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
        print("Usage: python3 command_scan.py [--include-tests] [path]")
        print("  path: dir or file; default: .")
        print("  --include-tests: also scan test dirs/files (testdata, *_test.go, ...)")
        return 0
    root = args[0] if args else "."
    if not os.path.exists(root):
        print(f"command_scan: no such path: {root}", file=sys.stderr)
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
            block.append(f"command ({len(toks)}) [L:{start}-{end}]")
            block.append(", ".join(toks))
        blocks.append("\n".join(block))
    if blocks:
        print("\n\n".join(blocks))
    else:
        print("no command sections found", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
