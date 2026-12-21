#!/usr/bin/env python3
"""Reproducible mechanical-equivalence check for SE2-D2 (Windows native decomposition).

Compares every non-import top-level item in ai/src/exec/windows.rs at the D1
baseline revision against the D2 module files plus the reduced windows.rs.
Only approved transformations are normalized:

  * added `pub(super) ` visibility tokens (preserving effective visibility
    within the Windows module tree);
  * `crate::exec::custody` -> `super::custody` qualified-path adjustment;
  * module wiring: top-level `use` imports and module declarations.

Everything else (bodies, attributes, cfg gates, doc/safety comments, constants,
literals, field/declaration order, Drop/catch_unwind/lock structure) must be
byte-identical.  The script also prints per-file canonical item digests and
every visibility/path adjustment for review.
"""

from __future__ import annotations

import argparse
import difflib
import hashlib
import re
import subprocess
import sys
from pathlib import Path

BASE_REV = "9589cac566ebee38e1ee0e318d34b7520a285535"
BASE_PATH = "ai/src/exec/windows.rs"
D2_MODULES = [
    "handle.rs",
    "lease.rs",
    "registry.rs",
    "acquisition.rs",
    "native.rs",
    "spec.rs",
    "supervision.rs",
]
EXPECTED_NEW_MODULES = {
    "handle",
    "lease",
    "registry",
    "acquisition",
    "native",
    "spec",
    "supervision",
}


def scan_lines(text: str):
    """Return per-line (start_state, start_depth, end_depth, last_code_char).

    Handles line comments, block comments, normal strings (including escaped
    newlines), char literals, and raw strings across the whole file.
    """
    lines = text.splitlines(keepends=True)
    result = []
    i = 0
    n = len(text)
    line_no = 0
    depth = 0
    # states: normal, line_comment, block_comment, string, char, raw_string
    state = "normal"
    block_depth = 0
    raw_hashes = 0
    last_code_char = ""
    # compute boundaries of each line by character offsets
    offsets = []
    pos = 0
    for line in lines:
        offsets.append(pos)
        pos += len(line)
    offsets.append(pos)

    # We'll scan per line with carry-over state.
    for idx, line in enumerate(lines):
        start_state = state
        start_depth = depth
        last_char = ""
        j = 0
        while j < len(line):
            c = line[j]
            if state == "normal":
                if c == "/" and j + 1 < len(line) and line[j + 1] == "/":
                    state = "line_comment"
                    j += 2
                    continue
                if c == "/" and j + 1 < len(line) and line[j + 1] == "*":
                    state = "block_comment"
                    block_depth = 1
                    j += 2
                    continue
                if c == "r" and j + 1 < len(line) and (line[j + 1] == "#" or line[j + 1] == '"'):
                    k = j + 1
                    hashes = 0
                    while k < len(line) and line[k] == "#":
                        hashes += 1
                        k += 1
                    if k < len(line) and line[k] == '"':
                        state = "raw_string"
                        raw_hashes = hashes
                        j = k + 1
                        continue
                if c == '"':
                    state = "string"
                    j += 1
                    continue
                if c == "'":
                    # char literal vs lifetime: only consume real char literal
                    if j + 2 < len(line) and line[j + 1] != "\\" and line[j + 2] == "'":
                        last_code_char = "'"
                        j += 3
                        continue
                    if j + 3 < len(line) and line[j + 1] == "\\" and line[j + 3] == "'":
                        last_code_char = "'"
                        j += 4
                        continue
                if c in "([{":
                    depth += 1
                    last_char = c
                elif c in ")]}":
                    depth -= 1
                    last_char = c
                elif not c.isspace():
                    last_char = c
                    last_code_char = c
                j += 1
                continue
            if state == "line_comment":
                j = len(line)
                state = "normal"
                continue
            if state == "block_comment":
                if c == "/" and j + 1 < len(line) and line[j + 1] == "*":
                    block_depth += 1
                    j += 2
                    continue
                if c == "*" and j + 1 < len(line) and line[j + 1] == "/":
                    block_depth -= 1
                    j += 2
                    if block_depth == 0:
                        state = "normal"
                    continue
                j += 1
                continue
            if state == "string":
                if c == "\\":
                    if j + 1 < len(line):
                        j += 2
                    else:
                        # escaped newline: stay in string across line
                        j += 1
                    continue
                if c == '"':
                    state = "normal"
                    j += 1
                    continue
                j += 1
                continue
            if state == "char":
                if c == "\\":
                    j += 2
                    continue
                if c == "'":
                    state = "normal"
                j += 1
                continue
            if state == "raw_string":
                if c == '"' and line[j + 1 : j + 1 + raw_hashes] == "#" * raw_hashes:
                    state = "normal"
                    j += 1 + raw_hashes
                    continue
                j += 1
                continue
        if state == "line_comment":
            state = "normal"
        result.append((start_state, start_depth, depth, last_char, line))
    return result


def parse_file(text: str):
    """Return (header_text, items[(start_line, end_line, text)])."""
    scanned = scan_lines(text)
    lines = [x[4] for x in scanned]
    header_lines = []
    idx = 0
    # Header: leading blank lines, inner attributes and inner doc comments.
    while idx < len(lines):
        s = lines[idx].strip()
        if s == "":
            if header_lines:
                header_lines.append(lines[idx])
            idx += 1
            continue
        if s.startswith("#![") or s.startswith("//!"):
            header_lines.append(lines[idx])
            idx += 1
            continue
        break
    header = "".join(header_lines).rstrip("\n")
    items = []
    pending_start = None
    item_start = None
    n = len(lines)
    while idx < n:
        line = lines[idx]
        s = line.strip()
        start_state, start_depth, end_depth, last_char, _ = scanned[idx]
        if item_start is None:
            if s == "":
                idx += 1
                continue
            if start_depth != 0 or start_state != "normal":
                raise RuntimeError(f"unexpected non-top-level state at line {idx+1}")
            if s.startswith("//") or s.startswith("#["):
                if pending_start is None:
                    pending_start = idx
                idx += 1
                continue
            item_start = pending_start if pending_start is not None else idx
            pending_start = None
        # scan item until depth returns 0 and line terminator is ; or }
        if end_depth == 0 and last_char in ";}" and idx >= item_start:
            # ensure line's last code char was terminator at top level
            items.append((item_start + 1, idx + 1, "".join(lines[item_start : idx + 1]).rstrip("\n")))
            item_start = None
        idx += 1
    if item_start is not None:
        raise RuntimeError(f"unclosed top-level item at line {item_start+1}")
    if pending_start is not None:
        raise RuntimeError(f"dangling top-level comment/attribute at line {pending_start+1}")
    return header, items


def strip_leading_meta(item_text: str) -> str:
    """Return first code line after leading comments/attributes."""
    lines = item_text.splitlines()
    i = 0
    while i < len(lines):
        s = lines[i].strip()
        if not s or s.startswith("//") or s.startswith("#["):
            i += 1
            continue
        return s
    return ""


def keyword(item_text: str) -> str:
    s = strip_leading_meta(item_text)
    s = re.sub(r"^(pub(\([^)]*\))?\s+|unsafe\s+|const\s+|async\s+)*", "", s)
    return s.split()[0] if s else ""


def is_import(item_text: str) -> bool:
    return keyword(item_text) == "use"


def is_mod_decl(item_text: str) -> bool:
    return keyword(item_text) == "mod"


def first_code_line(item_text: str) -> str:
    return strip_leading_meta(item_text)


def normalize_dest_item(text: str, path_stats: dict):
    """Apply only approved visibility and qualified-path normalization."""
    # Path adjustments inside moved bodies.
    n_path = text.count("crate::exec::custody")
    if n_path:
        path_stats["count"] += n_path
        text = text.replace("crate::exec::custody", "super::custody")
    # Added pub(super) visibility tokens; baseline had no pub(super).
    n_vis = text.count("pub(super) ")
    if n_vis:
        path_stats.setdefault("vis_by_item", []).append((n_vis, text))
        text = text.replace("pub(super) ", "")
    return text


def sha(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", default=".")
    ap.add_argument("--base-rev", default=BASE_REV)
    ap.add_argument("--base-path", default=BASE_PATH)
    args = ap.parse_args()

    root = Path(args.root).resolve()
    base_text = subprocess.check_output(
        ["git", "-C", str(root), "show", f"{args.base_rev}:{args.base_path}"], text=True
    )
    base_header, base_items = parse_file(base_text)
    base_norm = base_text.replace("\r\n", "\n")

    # Destination production files: windows.rs plus any existing D2 modules.
    wdir = root / "ai/src/exec/windows"
    dest_files = [root / "ai/src/exec/windows.rs"]
    for name in D2_MODULES:
        p = wdir / name
        if p.exists():
            dest_files.append(p)

    dest_header, dest_items = parse_file(dest_files[0].read_text(encoding="utf-8"))
    if dest_header != base_header:
        print("FAIL: windows.rs module header/inner attribute changed", file=sys.stderr)
        sys.exit(1)

    # Baseline item pool excludes imports (module wiring accounted separately).
    base_pool = {}
    baseline_imports = []
    for start, end, text in base_items:
        if is_import(text):
            baseline_imports.append((start, end))
            continue
        base_pool.setdefault(text, []).append((start, end))

    matched = {}
    wiring_imports = {}
    wiring_mods = {}
    unmatched = []
    vis_log = []
    path_count = 0

    for path in dest_files:
        rel = path.relative_to(root).as_posix()
        if path == dest_files[0]:
            _, items = dest_header, dest_items
        else:
            header, items = parse_file(path.read_text(encoding="utf-8"))
            if header:
                print(f"FAIL: unexpected header in {rel}: {header[:80]!r}", file=sys.stderr)
                sys.exit(1)
        matched_here = []
        imports_here = []
        mods_here = []
        for start, end, text in items:
            if is_import(text):
                imports_here.append((start, end, text))
                continue
            if is_mod_decl(text):
                # Existing baseline declarations (tests/test_seams/test_fixtures)
                # match the baseline pool; new module wiring is listed below.
                if text in base_pool and base_pool[text]:
                    base_pool[text].pop(0)
                    matched_here.append((start, end, text, text))
                    continue
                # new module declaration - verify expected name
                code = first_code_line(text)
                m = re.search(r"\bmod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;", code)
                if not m or m.group(1) not in EXPECTED_NEW_MODULES:
                    unmatched.append((rel, start, end, text, "unexpected mod declaration"))
                else:
                    mods_here.append((start, end, text))
                continue
            stats = {"count": 0}
            norm = normalize_dest_item(text, stats)
            path_count += stats["count"]
            if stats.get("vis_by_item"):
                vis_log.append((rel, first_code_line(text), stats["vis_by_item"][0][0]))
            if base_pool.get(norm):
                base_pool[norm].pop(0)
                matched_here.append((start, end, text, norm))
            else:
                unmatched.append((rel, start, end, text, "no baseline item match after normalization"))
        matched[rel] = matched_here
        wiring_imports[rel] = imports_here
        wiring_mods[rel] = mods_here

    leftovers = [(text, locs) for text, locs in base_pool.items() if locs]
    if unmatched or leftovers:
        for rel, start, end, text, reason in unmatched:
            print(f"FAIL unmatched dest item {rel}:{start}-{end}: {reason}")
            print("\n".join(text.splitlines()[:12]))
            print("---")
        for text, locs in leftovers:
            print(f"FAIL missing baseline item (baseline lines {locs}):")
            print("\n".join(text.splitlines()[:12]))
            print("---")
        sys.exit(1)

    print("PASS: every baseline non-import item matched exactly once after approved normalization")
    print(f"Baseline non-import items matched: {sum(len(v) for v in matched.values())}")
    print()
    print("Per-file matched-item digests (sha256 of each normalized item, concatenated):")
    total = 0
    for rel, entries in matched.items():
        if not entries:
            continue
        hashes = [sha(norm) for _, _, _, norm in entries]
        aggregate = sha("".join(hashes))
        names = [first_code_line(norm).split("{")[0].strip()[:70] for _, _, _, norm in entries]
        print(f"  {rel}: {len(entries)} items, aggregate={aggregate}")
        for (start, end, text, norm) in entries:
            first = first_code_line(norm).split("{")[0].strip()[:90]
            print(f"    {sha(norm)[:16]} {first}")
        total += len(entries)
    print(f"Total matched non-import items: {total}")
    print()
    print("Wiring imports (non-move changes):")
    for rel, entries in wiring_imports.items():
        if not entries:
            continue
        print(f"  {rel}:")
        for start, end, text in entries:
            print(f"    lines {start}-{end}: {text.splitlines()[0].strip()} ...")
    print()
    print("New module declarations:")
    for rel, entries in wiring_mods.items():
        for start, end, text in entries:
            print(f"  {rel}:{start}-{end}: {first_code_line(text)}")
    print()
    print("Visibility additions (approved pub(super), within windows module):")
    vis_total = 0
    for rel, item, cnt in vis_log:
        print(f"  {rel}: {cnt} token(s) added in item `{item[:90]}`")
        vis_total += cnt
    print(f"  total pub(super) tokens added: {vis_total}")
    print()
    print(f"Approved qualified-path adjustments (crate::exec::custody -> super::custody): {path_count}")
    if path_count != 2:
        print("FAIL: expected exactly 2 approved qualified-path adjustments in moved bodies")
        sys.exit(1)


if __name__ == "__main__":
    main()
