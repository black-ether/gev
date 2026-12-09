#!/usr/bin/env python3
"""Run on macOS with Python 3.11+ and freshly built native binaries:
python3 scripts/verify-extension-editor-macos.py target/debug/gev target/debug/gev-editor
Uses a temporary package and home, compares direct and registered dumps,
and removes all fixture files on exit. Uses no providers.
"""

import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import tomllib


def verify(gev, editor):
    target = {"arm64": "aarch64-apple-darwin", "x86_64": "x86_64-apple-darwin"}[platform.machine()]
    manifest = Path(__file__).resolve().parents[1] / "tui/extension.toml"
    text = manifest.read_text(encoding="utf-8")
    name = tomllib.loads(text)["executables"][target]
    header, _, rest = text.partition("[executables]\n")
    _, marker, commands = rest.partition("[commands]\n")
    assert marker

    with tempfile.TemporaryDirectory(prefix="gev-editor-darwin-") as directory:
        root = Path(directory).resolve()
        home = root / "home"
        home.mkdir()
        env = {**os.environ, "HOME": str(home)}
        package = root / "source"
        package.mkdir()
        (package / "extension.toml").write_text(
            f'{header}[executables]\n{target} = "{name}"\n\n{marker}{commands}',
            encoding="utf-8",
        )
        shutil.copyfile(editor, package / name)
        (package / name).chmod(0o700)
        fixture = root / "sample.rs"
        fixture.write_text("fn example() {\n    println!(\"native editor\");\n}\n", encoding="utf-8")

        def run(*args):
            return subprocess.run(args, env=env, cwd=root, stdout=subprocess.PIPE, check=True).stdout

        direct = run(editor, "--dump", fixture)
        assert b"example" in direct
        run(gev, "ext", "install", package)
        listing = run(gev, "ext", "list")
        assert b"gev-editor" in listing and b"launchable: yes" in listing
        assert run(gev, "open", "--dump", fixture) == direct
        run(gev, "ext", "remove", "gev-editor")
        assert run(gev, "ext", "list") == b""
    print(f"{target}: registered editor dump matched direct invocation")


if __name__ == "__main__":
    assert sys.platform == "darwin"
    verify(*(Path(binary).resolve() for binary in sys.argv[1:]))
