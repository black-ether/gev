"""Package the next patch version from a disposable worktree for updater tests."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib


ROOT = Path(__file__).resolve().parents[2]
PACKAGES = (".", "ai", "cli", "tui")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True)
    parser.add_argument("--out", required=True, type=lambda name: Path(name).resolve())
    args = parser.parse_args()

    current = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))["package"]["version"]
    match = re.fullmatch(r"(\d+\.\d+\.)(\d+)", current)
    if not match:
        raise ValueError(f"stable fixture requires a stable base version, got {current}")
    next_version = f"{match[1]}{int(match[2]) + 1}"
    old_version = re.escape(current)
    with tempfile.TemporaryDirectory(prefix="gev-transition-") as directory:
        checkout = Path(directory) / "src"
        git = ["git", "-C", ROOT, "worktree"]
        subprocess.run([*git, "add", "--detach", checkout, "HEAD"], check=True)
        try:
            for package in PACKAGES:
                manifest = checkout / package / "Cargo.toml"
                text = manifest.read_text(encoding="utf-8")
                text, count = re.subn(rf'(?m)^version = "{old_version}"$', f'version = "{next_version}"', text)
                if count != 1:
                    raise ValueError(f"could not identify a coordinated package version in {manifest}")
                text = re.sub(rf'(?m)^(gev-ai\s*=\s*\{{[^\n]*)version\s*=\s*"{old_version}"',
                              rf'\g<1>version = "{next_version}"', text)
                manifest.write_text(text, encoding="utf-8")

                lock = manifest.with_suffix(".lock")
                text = lock.read_text(encoding="utf-8")
                text = re.sub(rf'(?m)^(name = "(?:gev|gev-ai|gev-cli|rrg)"\n)version = "{old_version}"$',
                              rf'\g<1>version = "{next_version}"', text)
                lock.write_text(text, encoding="utf-8")

            subprocess.run(
                [sys.executable, checkout / "scripts/release/package.py", "--target", args.target,
                 "--out", args.out, "--snapshot-channel", "stable"],
                cwd=checkout, check=True,
                env=os.environ | {"CARGO_TARGET_DIR": str(ROOT / "target")},
            )
        finally:
            subprocess.run([*git, "remove", "--force", checkout], check=True)


if __name__ == "__main__":
    main()
