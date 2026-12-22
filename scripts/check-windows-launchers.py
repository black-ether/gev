#!/usr/bin/env python3
"""Narrow first-party Windows launch-site regression detector.

This is a textual tripwire, not proof of complete inheritance safety. It
scans first-party Rust production source trees for direct process-launch
forms and requires every production/deferred site to match a reviewed
allowlist entry that names its process, reachability and host gate.
Path-based test modules are reported as test-only; inline test-only sites
are allowlisted explicitly.

It does not resolve aliases, macros, re-exports or dependency spawns; the
H1c.2 audit records that limitation and the point-in-time dependency audit.
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCAN_ROOTS = ("ai/src", "cli/src", "tui/src", "src")

PATTERNS = (
    ("command-new", re.compile(r"\b(?:std::process::)?Command::new\s*\(")),
    ("create-process", re.compile(r"\bCreateProcess[AW]?\s*\(")),
    ("posix-spawn", re.compile(r"\blibc::posix_spawn\s*\(")),
    ("fork", re.compile(r"\blibc::fork\s*\(")),
    ("execve", re.compile(r"\blibc::execve\s*\(")),
    ("launch-caller", re.compile(r"\blaunch\s*\(\s*LaunchSpec\b")),
)


def is_test_path(relative: str) -> bool:
    path = Path(relative)
    return (
        any(part == "tests" for part in path.parts)
        or path.name == "tests.rs"
        or path.name.endswith("_tests.rs")
    )


def entry(
    path: str,
    form: str,
    text: str,
    kind: str,
    process: str,
    reachability: str,
    host_gate: str,
    occurrence: int = 1,
) -> tuple[tuple[str, str, str, int], dict[str, str]]:
    return (
        (path, form, text, occurrence),
        {
            "kind": kind,
            "process": process,
            "reachability": reachability,
            "host_gate": host_gate,
        },
    )


ALLOWLIST = dict(
    [
        # Accepted restricted launcher and its accepted Windows native executor.
        entry(
            "ai/src/launch/windows/native.rs",
            "create-process",
            "CreateProcessW(",
            "restricted-launcher",
            "Windows host process using gev_ai::launch",
            "Accepted restricted launcher implementation: selected absolute application, explicit handle list, no inheritance when no handles.",
            "H1 accepted; H2 owns console policy evaluation.",
        ),
        entry(
            "ai/src/exec/windows/supervision.rs",
            "create-process",
            "CreateProcessW(",
            "accepted-native-executor",
            "gev process hosting WindowsShellExecutor",
            "Accepted Windows shell executor native acquisition under suspended/job custody.",
            "H1 accepted; host attachment and SE3/H2/H4 gates remain.",
        ),
        # Migrated immediate embedded-CLI callers.
        entry(
            "cli/src/extensions.rs",
            "launch-caller",
            "launch(LaunchSpec {",
            "restricted-launcher-caller",
            "embedded gev CLI process (extension dispatch)",
            "Migrated immediate caller of gev_ai::launch; reachable in the embedded CLI host process. Preserves selected canonical path, argv, final env, cwd, inherited stdio and exit status.",
            "H1c awaiting review; host attachment remains SE3.",
        ),
        entry(
            "cli/src/document.rs",
            "launch-caller",
            "let child = launch(LaunchSpec {",
            "restricted-launcher-caller",
            "embedded gev CLI process (rrg outline generation)",
            "Migrated immediate caller of gev_ai::launch; reachable on the embedded ask route before a turn. Preserves lexically absolute selected path, argv, inherited env/cwd, null stdin, separately captured and concurrently drained stdout/stderr.",
            "H1c awaiting review; H2 owns captured console policy; host attachment remains SE3.",
        ),
        # Deferred production launch sites with explicit reachability gates.
        entry(
            "cli/src/daemon.rs",
            "command-new",
            "let mut command = std::process::Command::new(exe);",
            "deferred-site",
            "gev CLI daemon management process (daemon start/restart route)",
            "Unreachable in an executor-hosting process: run_invocation -> daemon::daemon_command -> daemon_start never constructs Session/Driver and returns before any turn; the daemon server process (gev --serve-ai) uses a different main route (daemon::serve) and never invokes daemon_start. The launch target is a separate detached daemon child.",
            "Before enabling an executor in any process that can reach daemon startup (for example an in-process or unified daemon lifecycle), migrate this site or keep it outside executor-hosting processes; daemon host enablement gate. Detached/file-stdio policy is outside the current restricted launcher interface.",
        ),
        entry(
            "tui/src/repo.rs",
            "command-new",
            "let mut cmd = Command::new(program);",
            "deferred-site",
            "gev-editor (tui) process, repository metadata worker thread",
            "Separate gev-editor binary/process from the embedded gev CLI host; the editor Git worker is not reachable in the CLI executor-hosting process.",
            "Editor host enablement: before attaching an executor in gev-editor, migrate this worker to the restricted launcher or keep the editor host disabled; editor host gate.",
        ),
        # Production non-Windows launch paths (not Windows launch sites).
        entry(
            "ai/src/exec/unix.rs",
            "fork",
            "let leader_pid = unsafe { libc::fork() };",
            "production-non-windows",
            "Unix shell executor (cfg(unix))",
            "Unix-only accepted executor acquisition; not compiled into Windows binaries; H3 owns Unix descriptor safety.",
            "H3 Unix audit/implementation.",
        ),
        entry(
            "ai/src/exec/unix.rs",
            "execve",
            "libc::execve(executable, argv, envp);",
            "production-non-windows",
            "Unix shell executor (cfg(unix))",
            "Unix-only accepted executor exec path; not compiled into Windows binaries; H3 owns Unix descriptor safety.",
            "H3 Unix audit/implementation.",
        ),
        entry(
            "cli/src/daemon.rs",
            "command-new",
            'let output = std::process::Command::new("/bin/ps")',
            "production-non-windows",
            "daemon management/status process on macOS (cfg(target_os = macos))",
            "macOS-only zombie-state query; not compiled into Windows binaries; not a Windows launch site.",
            "H3 Unix audit; daemon host gate.",
        ),
        entry(
            "cli/src/document.rs",
            "command-new",
            "let mut command = Command::new(rrg);",
            "production-non-windows",
            "non-Windows embedded gev CLI (rrg outline generation)",
            "Inside #[cfg(not(windows))]; Windows calls the restricted launcher in run_rrg_process; non-Windows behavior is unchanged.",
            "H3 Unix audit.",
        ),
        entry(
            "cli/src/extensions.rs",
            "posix-spawn",
            "libc::posix_spawn(",
            "production-non-windows",
            "Linux/macOS embedded gev CLI (extension dispatch)",
            "Inside #[cfg(any(target_os = linux, target_os = macos))]; Windows calls the restricted launcher; Unix behavior is unchanged.",
            "H3 Unix audit.",
        ),
        # Inline test-only launch sites in production source files.
        entry(
            "ai/src/aistate.rs",
            "command-new",
            "std::process::Command::new(std::env::current_exe().unwrap())",
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "ai/src/gevcard/keyring.rs",
            "command-new",
            "let child = std::process::Command::new(std::env::current_exe().unwrap())",
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "ai/src/gevcard.rs",
            "command-new",
            "std::process::Command::new(std::env::current_exe().unwrap())",
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "ai/src/gevcard.rs",
            "command-new",
            'std::process::Command::new("setpriv")',
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "ai/src/persist.rs",
            "command-new",
            "std::process::Command::new(std::env::current_exe().unwrap())",
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "ai/src/profile.rs",
            "command-new",
            'let output = std::process::Command::new("cmd")',
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "ai/src/launch/windows.rs",
            "command-new",
            "let output = Command::new(rustc)",
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "ai/src/launch/windows.rs",
            "command-new",
            "let mut command = Command::new(helper_exe());",
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "cli/src/update/seal.rs",
            "command-new",
            "Command::new(&running)",
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "cli/src/update/transaction/images.rs",
            "command-new",
            "Command::new(std::env::current_exe().unwrap())",
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "cli/src/update/transaction/sweep.rs",
            "command-new",
            "let mut command = Command::new(std::env::current_exe().unwrap());",
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
        entry(
            "tui/src/repo.rs",
            "command-new",
            'let out = Command::new("git")',
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
            occurrence=1,
        ),
        entry(
            "tui/src/repo.rs",
            "command-new",
            'let out = Command::new("git")',
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
            occurrence=2,
        ),
        entry(
            "tui/src/state.rs",
            "command-new",
            "std::process::Command::new(std::env::current_exe().unwrap())",
            "test-only",
            "test-only",
            "Inside #[cfg(test)] module; never compiled into production binaries.",
            "n/a",
        ),
    ]
)


def scan() -> list[tuple[str, int, str, int, str]]:
    findings = []
    for scan_root in SCAN_ROOTS:
        base = ROOT / scan_root
        if not base.is_dir():
            continue
        for path in sorted(base.rglob("*.rs")):
            relative = path.relative_to(ROOT).as_posix()
            counts: dict[tuple[str, str], int] = {}
            lines = path.read_text(encoding="utf-8").splitlines()
            for number, line in enumerate(lines, 1):
                stripped = line.strip()
                if stripped.startswith("//"):
                    continue
                for form, pattern in PATTERNS:
                    if not pattern.search(line):
                        continue
                    text = " ".join(stripped.split())
                    key = (form, text)
                    occurrence = counts.get(key, 0) + 1
                    counts[key] = occurrence
                    findings.append((relative, number, form, occurrence, text))
    return findings


def main(argv: list[str]) -> int:
    show_list = "--list" in argv
    if any(arg not in ("--list",) for arg in argv):
        print("usage: check-windows-launchers.py [--list]", file=sys.stderr)
        return 2

    findings = scan()
    used: set[tuple[str, str, str, int]] = set()
    unreviewed = []
    path_test_only = 0
    category_counts: dict[str, int] = {}

    for relative, number, form, occurrence, text in findings:
        key = (relative, form, text, occurrence)
        if is_test_path(relative):
            kind = "test-only"
            path_test_only += 1
            details = {
                "kind": kind,
                "process": "test-only",
                "reachability": "Path-based test source; never part of production binaries.",
                "host_gate": "n/a",
            }
        elif key in ALLOWLIST:
            details = ALLOWLIST[key]
            used.add(key)
        else:
            unreviewed.append((relative, number, form, text))
            continue
        category_counts[details["kind"]] = category_counts.get(details["kind"], 0) + 1
        if show_list:
            print(
                f"{relative}:{number} [{details['kind']}] {form}: {text}\n"
                f"  process: {details['process']}\n"
                f"  reachability: {details['reachability']}\n"
                f"  host gate: {details['host_gate']}"
            )

    stale = [key for key in ALLOWLIST if key not in used]
    summary = ", ".join(f"{key}={value}" for key, value in sorted(category_counts.items()))
    print(
        f"windows-launch-detector: reviewed={len(ALLOWLIST)} findings={len(findings)} "
        f"path-test-only={path_test_only} categories=[{summary}]"
    )

    if unreviewed:
        print(
            "unreviewed first-party launch site(s) detected:",
            file=sys.stderr,
        )
        for relative, number, form, text in unreviewed:
            print(f"  {relative}:{number} [{form}] {text}", file=sys.stderr)
        print(
            "Add a reviewed allowlist entry naming process, reachability and host gate, "
            "or migrate the site to the restricted launcher.",
            file=sys.stderr,
        )
    if stale:
        print("stale allowlist entry/entries (site no longer found):", file=sys.stderr)
        for path, form, text, occurrence in stale:
            print(
                f"  {path} [{form}] occurrence {occurrence}: {text}",
                file=sys.stderr,
            )
    return 1 if unreviewed or stale else 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
