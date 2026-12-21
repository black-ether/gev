#!/usr/bin/env python3
"""Build and drive the SE2-H2a test-only console/GUI probe fixtures.

No production code is built or changed. The fixtures are compiled from
ai/tests/fixtures/h2a with rustc against the already-built gev-ai rlib.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
FIXTURES = ROOT / "ai" / "tests" / "fixtures" / "h2a"
OUT = ROOT / "target" / "h2a-probes"
CONSOLE = OUT / "probe_console.exe"
GUI = OUT / "probe_gui_parent.exe"


def find_link_inputs() -> tuple[Path, list[Path]]:
    build = ROOT / "target" / "debug" / "build"
    rlibs = sorted(
        (build / "gev-ai").glob("*/out/libgev_ai-*.rlib"),
        key=lambda path: path.stat().st_mtime,
    )
    if not rlibs:
        raise SystemExit(
            "no gev-ai rlib found; run `cargo build --manifest-path ai/Cargo.toml` or "
            "`cargo test --manifest-path ai/Cargo.toml --lib launch::windows --no-run` first"
        )
    dep_dirs = sorted(
        {
            artifact.parent
            for pattern in ("*/*/out/*.rlib", "*/*/out/*.dll")
            for artifact in build.glob(pattern)
        }
    )
    return rlibs[-1], dep_dirs


def build() -> None:
    rlib, dep_dirs = find_link_inputs()
    OUT.mkdir(parents=True, exist_ok=True)
    for source, target in (
        (FIXTURES / "probe_console.rs", CONSOLE),
        (FIXTURES / "probe_gui_parent.rs", GUI),
    ):
        command = [
            "rustc",
            "--edition=2021",
            str(source),
            "-o",
            str(target),
            "--extern",
            f"gev_ai={rlib}",
        ]
        for directory in dep_dirs:
            command.extend(["-L", f"dependency={directory}"])
        result = subprocess.run(command, capture_output=True, text=True)
        if result.returncode != 0:
            raise SystemExit(f"compile failed for {source}:\n{result.stderr}")
    print(f"built {CONSOLE}\nbuilt {GUI}")


def ensure_built() -> None:
    if not CONSOLE.exists() or not GUI.exists():
        build()


def passthrough(extra: list[str]) -> list[str]:
    return extra


def main() -> None:
    parser = argparse.ArgumentParser()
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("build")

    def add_common(parser_: argparse.ArgumentParser) -> None:
        parser_.add_argument("--report", help="write report to this path")
        parser_.add_argument("--tag", default="manual")

    observe = sub.add_parser("observe")
    add_common(observe)
    observe.add_argument("extra", nargs=argparse.REMAINDER)

    console_parent = sub.add_parser("console-parent")
    console_parent.add_argument("mode", choices=["parent", "hidden"])
    add_common(console_parent)
    console_parent.add_argument("extra", nargs=argparse.REMAINDER)

    gui_parent = sub.add_parser("gui-parent")
    gui_parent.add_argument("mode", choices=["parent", "hidden"])
    add_common(gui_parent)
    gui_parent.add_argument("extra", nargs=argparse.REMAINDER)

    echo = sub.add_parser("interactive-echo")
    add_common(echo)

    control = sub.add_parser("wait-control")
    add_common(control)
    control.add_argument("--wait-ms", default="60000")

    args = parser.parse_args()
    if args.command == "build":
        build()
        return
    ensure_built()

    if args.command == "observe":
        command = [str(CONSOLE), "--observe", "--tag", args.tag, *passthrough(args.extra)]
        if args.report:
            result = subprocess.run(command, capture_output=True, timeout=30)
            Path(args.report).write_bytes(result.stdout + result.stderr)
            print(f"wrote {args.report}; exit={result.returncode}")
        else:
            raise SystemExit(subprocess.run(command).returncode)
    elif args.command == "console-parent":
        command = [
            str(CONSOLE),
            "--spawn",
            args.mode,
            "--tag",
            args.tag,
            "--child",
            str(CONSOLE),
            *passthrough(args.extra),
        ]
        if args.report:
            command.extend(["--report", args.report])
        raise SystemExit(subprocess.run(command).returncode)
    elif args.command == "gui-parent":
        report = args.report or str(OUT / f"gui-{args.mode}.txt")
        Path(report).unlink(missing_ok=True)
        command = [
            str(GUI),
            "--mode",
            args.mode,
            "--tag",
            args.tag,
            "--child",
            str(CONSOLE),
            "--report",
            report,
            *passthrough(args.extra),
        ]
        result = subprocess.run(command, timeout=30)
        if result.returncode != 0 or not Path(report).exists():
            raise SystemExit(f"gui probe failed: exit={result.returncode} report={report}")
        print(Path(report).read_text())
    elif args.command == "interactive-echo":
        raise SystemExit(
            subprocess.run([str(CONSOLE), "--echo-stdin", "--tag", args.tag]).returncode
        )
    elif args.command == "wait-control":
        raise SystemExit(
            subprocess.run(
                [
                    str(CONSOLE),
                    "--wait-control",
                    str(args.wait_ms),
                    "--tag",
                    args.tag,
                ]
            ).returncode
        )


if __name__ == "__main__":
    main()
