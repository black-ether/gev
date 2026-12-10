"""Build native release archives from the three locked Cargo builds."""

import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tomllib
import zipfile


ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
TARGETS = (
    "x86_64-pc-windows-msvc",
    "x86_64-unknown-linux-gnu",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
)
MANIFESTS = {"gev": "cli", "gev-editor": "tui", "rrg": "."}
KINDS = ("gev", "gev-editor", "rrg", "bundle")
VERSION = r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-dev\.(?:0|[1-9][0-9]*))?"
LEGAL_NAME = re.compile(r"^(?:licen[cs]es?|copying|notices?|copyright|unlicense|lic-)(?:[._-]|$)", re.I)


def output(*argv):
    return subprocess.check_output(argv, cwd=ROOT, encoding="utf-8").strip()


def load_toml(path):
    return tomllib.loads(path.read_text(encoding="utf-8-sig"))


def identity(tag, snapshot_channel):
    versions = {
        name: load_toml(ROOT / directory / "Cargo.toml")["package"]["version"]
        for name, directory in (MANIFESTS | {"gev-ai": "ai"}).items()
    }
    version = versions["gev"]
    if not re.fullmatch(VERSION, version) or any(v != version for v in versions.values()):
        raise ValueError(f"expected one coordinated release version: {versions}")
    channel = "dev" if "-dev." in version else "stable"
    revision = output("git", "rev-parse", "HEAD")
    if tag:
        if tag != f"v{version}":
            raise ValueError(f"tag {tag} disagrees with Cargo manifests ({version})")
        ref = f"refs/tags/{tag}"
        if output("git", "cat-file", "-t", ref) != "tag":
            raise ValueError(f"{tag} must be an annotated tag")
        if output("git", "rev-parse", f"{ref}^{{commit}}") != revision:
            raise ValueError(f"{tag} does not point to the checked-out revision")
    elif snapshot_channel == "stable" and channel == "dev":
        raise ValueError("a development version cannot enter the stable channel")
    else:
        channel = snapshot_channel
    return version, channel, revision


def host_target():
    return next(line.split()[1] for line in output("rustc", "-vV").splitlines()
                if line.startswith("host: "))


def archive_name(kind, version, target):
    stem = "gev" if kind == "bundle" else f"{kind}-core" if kind == "gev" else kind
    extension = "zip" if target.endswith("-msvc") else "tar.gz"
    return f"{stem}-{version}-{target}.{extension}"


def checksum(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def write_sums(directory, names):
    (directory / "SHA256SUMS").write_text(
        "".join(f"{checksum(directory / name)}  {name}\n" for name in sorted(names)),
        encoding="ascii", newline="\n",
    )


def build(binary, target):
    manifest = ROOT / MANIFESTS[binary] / "Cargo.toml"
    manifest_arg = ["--manifest-path", str(manifest)]
    metadata = json.loads(output("cargo", "metadata", "--locked", "--format-version", "1",
                                 "--filter-platform", target, *manifest_arg))
    packages = {pkg["id"]: pkg for pkg in metadata["packages"]}
    compiled = set()
    executable = None
    with subprocess.Popen(
        ["cargo", "build", "--release", "--locked", "--bin", binary,
         "--message-format=json-render-diagnostics", *manifest_arg],
        cwd=ROOT, stdout=subprocess.PIPE, encoding="utf-8",
    ) as process:
        for line in process.stdout:
            message = json.loads(line)
            if message["reason"] != "compiler-artifact":
                continue
            compiled.add(message["package_id"])
            if message["package_id"] == metadata["resolve"]["root"] and message["executable"]:
                executable = Path(message["executable"])
        if process.wait() or executable is None:
            raise ValueError(f"failed to build {binary}")
    return executable, {key: packages[key] for key in compiled if packages[key]["source"]}


def license_section(package):
    name = f"{package['name']}-{package['version']}"
    crate_dir = Path(package["manifest_path"]).parent
    texts = {p for p in crate_dir.rglob("*") if p.is_file() and LEGAL_NAME.match(p.name)}
    declared = package["license_file"]
    if declared:
        texts.add(crate_dir / declared)
    fallback = HERE / "licenses" / f"{name}.txt"
    heading = f"\n{name} | {package['license'] or declared}\n"
    if package["repository"]:
        heading += f"{package['repository']}\n"
    parts = [heading.encode()]
    if fallback.is_file():
        parts.append(fallback.read_bytes())
    elif not any(p.parent == crate_dir for p in texts) and not declared:
        raise ValueError(f"missing upstream license text for {name}")
    for path in sorted(texts):
        parts.extend([f"\n--- {path.relative_to(crate_dir).as_posix()} ---\n".encode(),
                      path.read_bytes(), b"\n"])
    return b"".join(parts)


def toolchain_notices():
    rust_docs = Path(output("rustc", "--print", "sysroot")) / "share/doc/rust"
    paths = {"RUST-STDLIB-COPYRIGHT.html": rust_docs / "COPYRIGHT-library.html"}
    paths.update({f"licenses/{path.name}": path for path in (rust_docs / "licenses").glob("*.txt")})
    if not paths["RUST-STDLIB-COPYRIGHT.html"].is_file() or len(paths) == 1:
        raise ValueError("install the rust-docs component to include the Rust standard library notices")
    return paths


def editor_manifest(target, version):
    source = load_toml(ROOT / "tui/extension.toml")
    if source["id"] != "gev-editor" or source["contract"] != 1:
        raise ValueError("unexpected editor identity or extension contract")
    contents = (
        f'contract = {source["contract"]}\nid = "gev-editor"\nversion = "{version}"\n'
        f'\n[executables]\n{target} = "{source["executables"][target]}"\n'
        "\n[commands]\n"
    )
    contents += "".join(f"{key} = {json.dumps(value)}\n"
                        for key, value in source["commands"].items())
    return source["executables"][target], contents.encode()


def write_archive(path, files):
    if path.suffix == ".zip":
        with zipfile.ZipFile(path, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for name, (content, mode) in sorted(files.items()):
                member = zipfile.ZipInfo(name)
                member.create_system = 3
                member.external_attr = (0o100000 | mode) << 16
                member.compress_type = zipfile.ZIP_DEFLATED
                if isinstance(content, Path):
                    with content.open("rb") as source, archive.open(member, "w") as dest:
                        while block := source.read(1024 * 1024):
                            dest.write(block)
                else:
                    archive.writestr(member, content)
    else:
        with tarfile.open(path, "w:gz") as archive:
            for name, (content, mode) in sorted(files.items()):
                member = tarfile.TarInfo(name)
                member.mode = mode
                if isinstance(content, Path):
                    member.size = content.stat().st_size
                    with content.open("rb") as source:
                        archive.addfile(member, source)
                else:
                    member.size = len(content)
                    archive.addfile(member, io.BytesIO(content))


def package(target, dest, tag, snapshot_channel):
    version, channel, revision = identity(tag, snapshot_channel)
    if target not in TARGETS or target != host_target():
        raise ValueError(f"release packaging requires a native runner for {target}")
    editor_file, manifest = editor_manifest(target, version)
    rust_legal = toolchain_notices()
    builds = {binary: build(binary, target) for binary in MANIFESTS}
    sections = {}
    for _, dependencies in builds.values():
        for key, dep in dependencies.items():
            if key not in sections:
                sections[key] = license_section(dep)

    dest.mkdir(parents=True, exist_ok=True)
    names = []
    for kind in KINDS:
        binaries = list(MANIFESTS) if kind == "bundle" else [kind]
        files = {name: (path, 0o644) for name, path in rust_legal.items()}
        files["LICENSE-APACHE"] = (ROOT / "LICENSE-APACHE", 0o644)
        notices = [b"Third-party notices for " + ", ".join(binaries).encode() + b"\n",
                   b"Rust standard library notices: RUST-STDLIB-COPYRIGHT.html and licenses/.\n"]
        dependency_ids = set()
        for binary in binaries:
            path, deps = builds[binary]
            dependency_ids.update(deps)
            if binary == "gev-editor":
                files["extensions/gev-editor/extension.toml"] = (manifest, 0o644)
                files[f"extensions/gev-editor/{editor_file}"] = (path, 0o755)
                notices.append(b"\nEmbedded editor syntax definitions\n")
                notices.append((ROOT / "tui/syntaxes/PROVENANCE.md").read_bytes())
                notices.extend(p.read_bytes() + b"\n" for p in sorted((HERE / "licenses").glob("syntax-*.txt")))
            else:
                files[f"bin/{path.name}"] = (path, 0o755)
        notices.extend(sections[key] for key in sorted(dependency_ids))
        files["THIRD-PARTY-NOTICES"] = (b"".join(notices), 0o644)
        if kind in ("bundle", "gev"):
            # The core archive installs standalone (A9.3b core-only
            # distribution), so it carries the installer too.
            script = "install.ps1" if target.endswith("-msvc") else "install.sh"
            script_text = (ROOT / "scripts/install" / script).read_text(encoding="utf-8")
            files[script] = (script_text.encode(), 0o755)
        metadata = (
            f'schema = 1\nkind = "{kind}"\nversion = "{version}"\nchannel = "{channel}"\n'
            f'target = "{target}"\nrevision = "{revision}"\n'
            'extension_contract = 1\n\n[compatibility]\n'
            f'gev = "{version}"\ngev-editor = "{version}"\nrrg = "{version}"\n'
        )
        files["release.toml"] = (metadata.encode(), 0o644)
        name = archive_name(kind, version, target)
        write_archive(dest / name, files)
        names.append(name)
        print(f"Packaged {name}", flush=True)
    write_sums(dest, names)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, choices=TARGETS)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--tag", default="")
    parser.add_argument("--snapshot-channel", choices=("stable", "dev"), default="dev")
    args = parser.parse_args()
    package(args.target, args.out, args.tag, args.snapshot_channel)


if __name__ == "__main__":
    main()
