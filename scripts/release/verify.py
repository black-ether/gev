"""Verify native packages or assemble a checked four-platform release set."""

import argparse
import os
from pathlib import Path
import shutil
import stat
import subprocess
import tarfile
import tempfile
import zipfile

from package import (
    KINDS, ROOT, TARGETS, archive_name, checksum, editor_manifest, host_target,
    identity, load_toml, output, toolchain_notices, write_sums,
)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def inventory(directory, version, target):
    names = sorted(archive_name(kind, version, target) for kind in KINDS)
    require({p.name for p in directory.iterdir()} == {*names, "SHA256SUMS"},
            f"unexpected artifact set for {target}")
    sums = "".join(f"{checksum(directory / name)}  {name}\n" for name in names)
    require((directory / "SHA256SUMS").read_text(encoding="ascii") == sums,
            f"SHA256SUMS mismatch for {target}")
    return names


def extract(path, dest, expected):
    if path.suffix == ".zip":
        with zipfile.ZipFile(path) as archive:
            members = archive.infolist()
            require(sorted(m.filename for m in members) == sorted(expected),
                    f"unexpected ZIP paths in {path.name}")
            for member in members:
                mode = member.external_attr >> 16
                require(stat.S_ISREG(mode) and stat.S_IMODE(mode) == expected[member.filename],
                        f"unexpected ZIP mode for {member.filename}")
            archive.extractall(dest)
    else:
        with tarfile.open(path, "r:gz") as archive:
            members = archive.getmembers()
            require(sorted(m.name for m in members) == sorted(expected),
                    f"unexpected TAR paths in {path.name}")
            for member in members:
                require(member.isfile() and member.mode == expected[member.name],
                        f"unexpected TAR mode for {member.name}")
            archive.extractall(dest, filter="data")


def native(directory, version, channel, revision):
    target = host_target()
    names = inventory(directory, version, target)
    windows = target.endswith("-msvc")
    exe = ".exe" if windows else ""
    editor_file, manifest = editor_manifest(target, version)
    editor_dir = "extensions/gev-editor"
    programs = {
        "gev": f"bin/gev{exe}",
        "gev-editor": f"{editor_dir}/{editor_file}",
        "rrg": f"bin/rrg{exe}",
    }
    installer = "install.ps1" if windows else "install.sh"
    common = dict.fromkeys(
        ["release.toml", "LICENSE-APACHE", "THIRD-PARTY-NOTICES", *toolchain_notices()], 0o644
    )
    with tempfile.TemporaryDirectory(prefix="gev-package-") as temp:
        root = Path(temp).resolve()
        stage = {}
        for kind in KINDS:
            path = directory / archive_name(kind, version, target)
            dest = root / kind
            stage[kind] = dest
            expected = common.copy()
            for binary in (programs if kind == "bundle" else [kind]):
                expected[programs[binary]] = 0o755
            if kind in ("bundle", "gev-editor"):
                expected[f"{editor_dir}/extension.toml"] = 0o644
            if kind in ("bundle", "gev"):
                expected[installer] = 0o755
            extract(path, dest, expected)
            require(load_toml(dest / "release.toml") == {
                "schema": 1, "kind": kind, "version": version, "channel": channel,
                "target": target, "revision": revision, "extension_contract": 1,
                "compatibility": dict.fromkeys(programs, version),
            }, f"incorrect compatibility metadata in {path.name}")
            require((dest / "LICENSE-APACHE").read_bytes() == (ROOT / "LICENSE-APACHE").read_bytes(),
                    f"missing project license in {path.name}")
            notices = (dest / "THIRD-PARTY-NOTICES").read_bytes()
            require(b"Rust standard library" in notices and b"serde-" in notices,
                    f"missing dependency notices in {path.name}")
            if kind in ("bundle", "gev-editor"):
                require(b"Embedded editor syntax definitions" in notices and b"onig_sys-" in notices,
                        f"missing editor notices in {path.name}")
                require((dest / editor_dir / "extension.toml").read_bytes() == manifest,
                        "wrong single-target editor manifest")
            if kind == "gev":
                require(b"tree-sitter-" not in notices, "core notices include tree-sitter")
        bundle = stage["bundle"]
        for binary, relative in programs.items():
            require(checksum(bundle / relative) == checksum(stage[binary] / relative),
                    f"bundled and modular {binary} differ")

        home = root / "home"
        home.mkdir()
        local = root / "local"
        config = home / ".config" / ("gev-dev" if channel == "dev" else "gev")
        unrelated = root / "ambient"
        env = os.environ | {"HOME": str(home), "LOCALAPPDATA": str(local), "GEV_CONFIG_DIR": str(unrelated)}

        def run(*argv, run_env=env):
            return subprocess.check_output(argv, cwd=root, env=run_env, timeout=60)

        for binary in ("gev", "rrg"):
            require(run(stage[binary] / programs[binary], "--version").strip().decode()
                    == f"{binary} {version}", f"wrong {binary} binary version")
        fixture = root / "sample.rs"
        fixture.write_text("fn example() {\n    println!(\"hello\");\n}\n", encoding="utf-8")
        editor = stage["gev-editor"] / programs["gev-editor"]
        standalone_config = env | {"GEV_CONFIG_DIR": str(root / "standalone")}
        standalone = stage["gev"] / programs["gev"]
        run(standalone, "ext", "install", editor.parent, "--inherit-env", run_env=standalone_config)
        expected_dump = run(editor, "--dump", fixture, run_env=standalone_config)
        require(expected_dump.strip() and
                run(standalone, "open", "--dump", fixture, run_env=standalone_config) == expected_dump,
                "standalone editor registration produced a different dump")

        invocation = (["powershell.exe", "-NoProfile", "-ExecutionPolicy", "Bypass",
                       "-File", bundle / installer, "-NoPath"] if windows
                      else ["sh", bundle / installer])
        opposite = "stable" if channel == "dev" else "dev"
        result = subprocess.run(
            [*invocation, *(["-Channel", opposite] if windows else [f"--{opposite}"])],
            env=env, cwd=root, capture_output=True, timeout=60,
        )
        require(result.returncode != 0 and b"fixes the source directory and channel"
                in result.stdout + result.stderr, "bundle accepted a conflicting channel")
        require(not config.exists() and not unrelated.exists(), "channel rejection modified configuration")
        run(*invocation)
        install_root = local if windows else home / ".local"
        install_root /= "gev-dev" if channel == "dev" else "gev"
        installed = install_root / ("libexec" if channel == "dev" else "bin")
        managed = load_toml(installed / "gev-install.toml")
        require(managed == {
            "channel": channel, "version": version, "target": target, "config_root": str(config),
            "files": [f"gev{exe}", f"rrg{exe}"], "editor_package": "gev-editor",
        }, f"wrong managed-installation manifest: {managed}")
        require(not unrelated.exists() and not (home / ".config" /
                ("gev" if channel == "dev" else "gev-dev")).exists(),
                "installer wrote outside its channel configuration")
        require(not (installed / editor_file).exists(), "editor installed beside the core")
        registered = config / editor_dir / "package" / editor_file
        require(checksum(registered) == checksum(editor), "registry did not receive the packaged editor")
        core = installed / f"gev{exe}"
        launch = install_root / "bin" / ("gev-dev.cmd" if windows else "gev-dev")
        if channel == "dev":
            require(not (launch.parent / core.name).exists(), "dev core appeared in launcher directory")
            dump = run(launch, "open", "--dump", fixture)
        else:
            dump = run(core, "open", "--dump", fixture, run_env=env | {"GEV_CONFIG_DIR": str(config)})
        require(dump == expected_dump, "managed bundle dispatched a different editor")
    print(f"Verified {len(names)} archives, checksums, modular editor and {channel} managed install on {target}")


def collect(directory, dest, version, channel, tag):
    require({path.name for path in directory.iterdir()} == {f"package-{t}" for t in TARGETS},
            "missing or unexpected platform artifacts")
    dest.mkdir(parents=True, exist_ok=False)
    archive_names = []
    for target in TARGETS:
        source = directory / f"package-{target}"
        for name in inventory(source, version, target):
            shutil.copyfile(source / name, dest / name)
            archive_names.append(name)
    write_sums(dest, archive_names)
    if tag:
        annotation = output("git", "for-each-ref", "--format=%(contents:subject)%0a%0a%(contents:body)",
                            f"refs/tags/{tag}")
        require(annotation, "release tag annotation is empty")
    else:
        annotation = "CI artifacts for a packaging verification run."
    (dest / "RELEASE-NOTES.md").write_text(
        f"{annotation}\n\n## Compatibility\n\n"
        f"- Channel `{channel}`\n- gev core `{version}`\n- gev-editor `{version}`\n"
        f"- rrg `{version}`\n- Extension contract `1`\n", encoding="utf-8",
    )
    print(f"Verified uploaded checksums and assembled {len(archive_names)} archives")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--collect", type=Path, help="assemble downloaded matrix artifacts here")
    parser.add_argument("--tag", default="")
    parser.add_argument("--snapshot-channel", choices=("stable", "dev"), default="dev")
    args = parser.parse_args()
    version, channel, revision = identity(args.tag, args.snapshot_channel)
    if args.collect:
        collect(args.directory, args.collect, version, channel, args.tag)
    else:
        native(args.directory, version, channel, revision)


if __name__ == "__main__":
    main()
