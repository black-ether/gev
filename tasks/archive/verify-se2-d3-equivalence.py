#!/usr/bin/env python3
"""Reproducible mechanical-equivalence check for SE2-D3 (Windows transport decomposition).

Compares every non-import top-level item in ai/src/exec/windows/transport.rs
at the D2 baseline revision against the D3 module files plus the reduced
transport.rs root. Only approved transformations are normalized:

  * added `pub(super) ` visibility tokens within the transport module tree;
  * module wiring: top-level `use` imports, `pub`/`pub(crate)` re-exports and
    module declarations.

Everything else (bodies, attributes, cfg gates, doc/safety comments, constants,
literals, field/declaration order, Drop/catch_unwind/lock structure) must be
byte-identical. The script also prints per-file canonical item digests, every
visibility adjustment, and verifies the root re-export surface and unchanged
transport/tests.rs. D2 remains independently verifiable with
verify-se2-d2-equivalence.py.
"""

from __future__ import annotations

import argparse
import hashlib
import re
import subprocess
import sys
from pathlib import Path

BASE_REV = "9e65ecd989b417790eb873563c387296755c86b7"
BASE_PATH = "ai/src/exec/windows/transport.rs"
D3_MODULES = ["resolution.rs", "encoding.rs", "executor.rs"]
EXPECTED_NEW_MODULES = {"resolution", "encoding", "executor"}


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


def normalize_dest_item(text: str):
    """Apply only approved pub(super) visibility normalization."""
    n_vis = text.count("pub(super) ")
    normalized = text.replace("pub(super) ", "")
    return normalized, n_vis


def sha(text: str) -> str:
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def item_visibility_and_name(item_text: str):
    code = first_code_line(item_text)
    m = re.match(
        r"^(pub)(?:\((crate)\))?\s+(?:const|enum|struct|fn)\s+([A-Za-z_][A-Za-z0-9_]*)",
        code,
    )
    if not m:
        return None
    return (m.group(1) + ("(" + m.group(2) + ")" if m.group(2) else ""), m.group(3))


def use_visibility_and_names(item_text: str):
    text = item_text
    # Remove leading cfg/allow attributes and comments before the use declaration.
    lines = text.splitlines()
    idx = 0
    while idx < len(lines) and (
        not lines[idx].strip()
        or lines[idx].strip().startswith("//")
        or lines[idx].strip().startswith("#[")
    ):
        idx += 1
    body = "\n".join(lines[idx:])
    m = re.match(r"^(pub)(?:\((crate)\))?\s+use\s+(.*);\s*$", body, re.S)
    if not m:
        return None
    vis = m.group(1) + ("(" + m.group(2) + ")" if m.group(2) else "")
    rhs = m.group(3).strip()
    if "{" in rhs:
        inner = rhs[rhs.index("{") + 1 : rhs.rindex("}")]
        names = [part.strip() for part in inner.split(",") if part.strip()]
    else:
        names = [rhs.split("::")[-1].strip()]
    return vis, names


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

    wdir = root / "ai/src/exec/windows"
    dest_files = [root / "ai/src/exec/windows/transport.rs"]
    for name in D3_MODULES:
        p = wdir / "transport" / name
        if not p.exists():
            print(f"FAIL: missing D3 module {p}", file=sys.stderr)
            sys.exit(1)
        dest_files.append(p)

    dest_header, dest_items = parse_file(dest_files[0].read_text(encoding="utf-8"))
    if dest_header != base_header:
        print("FAIL: transport.rs module header/inner attribute changed", file=sys.stderr)
        sys.exit(1)

    base_pool = {}
    baseline_imports = []
    baseline_public = set()
    baseline_crate = set()
    baseline_pub_custody_use = None
    for start, end, text in base_items:
        if is_import(text):
            baseline_imports.append((start, end, text))
            if text.startswith("pub use super::super::custody::"):
                baseline_pub_custody_use = text
            continue
        vn = item_visibility_and_name(text)
        if vn:
            vis, name = vn
            if vis == "pub":
                baseline_public.add(name)
            elif vis == "pub(crate)":
                baseline_crate.add(name)
        base_pool.setdefault(text, []).append((start, end))

    matched = {}
    wiring_imports = {}
    wiring_mods = {}
    unmatched = []
    vis_log = []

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
                if text in base_pool and base_pool[text]:
                    base_pool[text].pop(0)
                    matched_here.append((start, end, text, text, 0))
                    continue
                code = first_code_line(text)
                m = re.fullmatch(r"mod\s+([A-Za-z_][A-Za-z0-9_]*)\s*;", code)
                if not m or m.group(1) not in EXPECTED_NEW_MODULES:
                    unmatched.append((rel, start, end, text, "unexpected mod declaration"))
                else:
                    mods_here.append((start, end, text))
                continue
            norm, n_vis = normalize_dest_item(text)
            if n_vis:
                vis_log.append((rel, first_code_line(text), n_vis))
            if base_pool.get(norm):
                base_pool[norm].pop(0)
                matched_here.append((start, end, text, norm, n_vis))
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

    # Verify the effective public/crate-visible re-export surface at transport root.
    root_text = dest_files[0].read_text(encoding="utf-8")
    if baseline_pub_custody_use is None or baseline_pub_custody_use not in root_text:
        print("FAIL: ResourceState/ResourceStatus public re-export changed", file=sys.stderr)
        sys.exit(1)
    actual_public = {"ResourceState", "ResourceStatus"}
    actual_crate = set()
    for _, _, text in wiring_imports[dest_files[0].relative_to(root).as_posix()]:
        parsed = use_visibility_and_names(text)
        if not parsed:
            continue
        vis, names = parsed
        if vis == "pub":
            actual_public.update(names)
        elif vis == "pub(crate)":
            actual_crate.update(names)
    expected_public = baseline_public | {"ResourceState", "ResourceStatus"}
    if actual_public != expected_public:
        print(
            f"FAIL: public re-export surface differs\n  missing={sorted(expected_public - actual_public)}\n  extra={sorted(actual_public - expected_public)}",
            file=sys.stderr,
        )
        sys.exit(1)
    if actual_crate != baseline_crate:
        print(
            f"FAIL: crate-visible re-export surface differs\n  missing={sorted(baseline_crate - actual_crate)}\n  extra={sorted(actual_crate - baseline_crate)}",
            file=sys.stderr,
        )
        sys.exit(1)

    # Verify the existing transport/tests.rs is byte-identical to the baseline.
    tests_rel = "ai/src/exec/windows/transport/tests.rs"
    base_tests = subprocess.check_output(
        ["git", "-C", str(root), "show", f"{args.base_rev}:{tests_rel}"], text=True
    )
    dest_tests = (root / tests_rel).read_text(encoding="utf-8")
    if base_tests != dest_tests:
        print("FAIL: transport/tests.rs changed", file=sys.stderr)
        sys.exit(1)

    print("PASS: every baseline non-import item matched exactly once after approved visibility normalization")
    print(f"Baseline non-import items matched: {sum(len(v) for v in matched.values())}")
    print(f"Baseline header SHA-256: {sha(base_header)}")
    print(f"Baseline full file SHA-256: {sha(base_text)}")
    print()
    print("Per-file matched-item digests (sha256 of each normalized item, concatenated):")
    total = 0
    for rel, entries in matched.items():
        if not entries:
            continue
        hashes = [sha(norm) for _, _, _, norm, _ in entries]
        aggregate = sha("".join(hashes))
        print(f"  {rel}: {len(entries)} items, aggregate={aggregate}")
        for (start, end, text, norm, n_vis) in entries:
            first = first_code_line(norm).split("{")[0].strip()[:90]
            suffix = f" [pub(super) tokens: {n_vis}]" if n_vis else ""
            print(f"    {sha(norm)[:16]} {first}{suffix}")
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
    print("Visibility additions (approved pub(super), within transport module):")
    vis_total = 0
    for rel, item, cnt in vis_log:
        print(f"  {rel}: {cnt} token(s) added in item `{item[:90]}`")
        vis_total += cnt
    print(f"  total pub(super) tokens added: {vis_total}")
    print()
    print(f"Baseline public surface preserved: {sorted(baseline_public)}")
    print(f"Baseline crate-visible surface preserved: {sorted(baseline_crate)}")
    print("ResourceState/ResourceStatus public re-export preserved: True")
    print(f"Unchanged transport/tests.rs SHA-256: {sha(dest_tests)}")


if __name__ == "__main__":
    main()
