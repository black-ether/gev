#!/usr/bin/env python3
"""A8j.3d independent lifecycle acceptance for gev extensions.

Acts as a third-party extension developer: compiles `probe.rs`
with a bare `rustc` (no Cargo, no gev code), assembles a package
with a manifest and a declared resource, and drives the public
lifecycle of one unchanged `gev` binary under an isolated home:

  install -> list -> run -> alias -> environment policy ->
  persistent data -> remove -> reinstall (--inherit-env) ->
  remove, then verifies the AI core (no-provider failure, then
  a loopback stub provider for ask and -c) and standalone `rrg`.

With --editor it additionally exercises the official editor
migration in a second isolated home, including the negative
check that a multi-target manifest with only one platform's
executable does not install.

Usage:
  python3 a8j3d_verify.py --gev target/release/gev \
      --rrg target/release/rrg \
      --editor target/release/gev-editor --editor-manifest tui/extension.toml \
      [--workdir DIR] [--keep]

Exit code 0 means every check passed. Each check prints one
PASS/FAIL line; a summary count ends the run.

Supported hosts: Windows, Linux and macOS (Apple Silicon and
Intel). The work directory is resolved to a physical path before
use: on macOS the default temp directory sits behind the
`/var` -> `/private/var` symlink (and a user-supplied `--workdir`
may sit behind `/tmp`), and the extension registry requires
physical source and home paths.
"""

import argparse
import hashlib
import http.server
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import threading
from pathlib import Path

FAILURES = []
CHECKS = 0


def check(name, ok, detail=""):
    global CHECKS
    CHECKS += 1
    status = "PASS" if ok else "FAIL"
    line = f"{status} {name}"
    if detail:
        line += f" — {detail}"
    print(line, flush=True)
    if not ok:
        FAILURES.append(name)
    return ok


def host_target():
    machine = platform.machine().lower()
    arch = {"x86_64": "x86_64", "amd64": "x86_64",
            "aarch64": "aarch64", "arm64": "aarch64"}.get(machine)
    if arch is None:
        raise SystemExit(f"unsupported machine: {machine}")
    if sys.platform.startswith("linux"):
        return f"{arch}-unknown-linux-gnu", ""
    if sys.platform == "win32":
        return f"{arch}-pc-windows-msvc", ".exe"
    if sys.platform == "darwin":
        return f"{arch}-apple-darwin", ""
    raise SystemExit(
        f"gev extensions are supported on Windows, Linux and macOS, "
        f"not {sys.platform}")


def run(cmd, env, cwd=None, stdin=None, timeout=60):
    return subprocess.run(
        [str(c) for c in cmd], env=env, cwd=cwd, input=stdin,
        capture_output=True, text=True, timeout=timeout)


def isolated_env(home, extra=None):
    env = dict(os.environ)
    env["HOME"] = str(home)
    env["USERPROFILE"] = str(home)
    env.pop("HOMEDRIVE", None)
    env.pop("HOMEPATH", None)
    # The lifecycle must not depend on a provider or a proxy.
    for key in list(env):
        if key.upper().endswith("_PROXY"):
            env.pop(key)
    if extra:
        env.update(extra)
    return env


def sha256(path):
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def build_probe_package(work, target, exe_suffix):
    """Compile the probe and assemble its package directory."""
    src = Path(__file__).with_name("probe.rs")
    pkg = work / "example-probe-package"
    (pkg / "data").mkdir(parents=True)
    exe = pkg / f"probe{exe_suffix}"
    rustc = shutil.which("rustc")
    if not rustc:
        raise SystemExit("rustc not found on PATH")
    built = subprocess.run([rustc, "-O", str(src), "-o", str(exe)],
                           capture_output=True, text=True)
    if built.returncode != 0:
        raise SystemExit(f"probe build failed:\n{built.stderr}")
    (pkg / "data" / "greeting.txt").write_text("hello from resource\n")
    (pkg / "extension.toml").write_text(
        'contract = 1\n'
        'id = "example-probe"\n'
        'version = "1.2.3"\n'
        'resources = ["data/greeting.txt"]\n'
        '\n[executables]\n'
        f'{target} = "probe{exe_suffix}"\n'
        '\n[commands]\n'
        'echo = ["echo-stdin"]\n'
        'fail = ["fail"]\n'
        'probe = ["probe"]\n')
    # An undeclared file and a payload-shipped inheritance marker:
    # neither may take effect.
    (pkg / "undeclared.txt").write_text("must not be copied\n")
    (pkg / ".inherit-environment").write_text("inherit\n")
    return pkg


def lifecycle(gev, work, target, exe_suffix):
    home = work / "home"
    home.mkdir(parents=True)
    marker = {"A8J3D_MARKER": "marker-value-3d"}
    env = isolated_env(home, marker)
    config = home / ".config" / "gev"
    registry = config / "extensions"
    data_dir = config / "extension-data" / "example-probe"

    out = run([gev, "ext", "list"], env)
    check("empty registry lists empty, exit 0",
          out.returncode == 0 and out.stdout == "", f"rc={out.returncode}")
    check("empty list creates nothing", not registry.exists())

    pkg = build_probe_package(work, target, exe_suffix)
    out = run([gev, "ext", "install", pkg], env)
    check("install independent package", out.returncode == 0,
          out.stderr.strip())
    installed = registry / "example-probe" / "package"
    check("only declared files copied",
          (installed / "extension.toml").is_file()
          and (installed / "data" / "greeting.txt").is_file()
          and not (installed / "undeclared.txt").exists())
    check("payload inheritance marker not honoured",
          not (registry / "example-probe" / ".inherit-environment").exists())

    out = run([gev, "ext", "install", pkg], env)
    check("reinstall over existing ID refused", out.returncode == 1,
          out.stderr.strip())

    out = run([gev, "ext", "list"], env)
    check("list shows id/version/contract/commands/launchable",
          out.returncode == 0
          and "example-probe" in out.stdout
          and "version 1.2.3" in out.stdout
          and "contract 1" in out.stdout
          and "commands: echo, fail, probe" in out.stdout
          and "launchable: yes" in out.stdout,
          out.stdout.strip())
    check("list creates no data directory", not data_dir.exists())

    subdir = work / "cwd"
    subdir.mkdir()
    out = run([gev, "ext", "run", "example-probe", "probe",
               "alpha", "--", "beta"], env, cwd=subdir)
    check("run probe: argv tail incl. literal --",
          "probe-argv: alpha -- beta" in out.stdout, out.stdout.strip())
    check("run probe: cwd inherited",
          f"probe-cwd: {subdir}" in out.stdout)
    check("run probe: declared resource read from package",
          "probe-resource: hello from resource" in out.stdout)
    check("restricted env: marker absent despite payload marker",
          "probe-marker: <absent>" in out.stdout)
    check("restricted env: no HOME/USERPROFILE",
          "probe-home: absent" in out.stdout)
    # The host supplies the canonical data path; on Windows that is
    # the verbatim (\\?\) form of the same directory.
    reported = next((line.split(": ", 1)[1] for line in out.stdout.splitlines()
                     if line.startswith("probe-data-dir: ")), "")
    if reported.startswith("\\\\?\\"):
        reported = reported[4:]
    check("data dir supplied and created",
          reported == str(data_dir) and data_dir.is_dir())
    check("persistent counter starts at 1",
          "probe-count: 1" in out.stdout)

    out = run([gev, "ext", "run", "example-probe", "probe"], env)
    check("persistent counter increments", "probe-count: 2" in out.stdout)

    # Bytes, not text: a text-mode pipe translates "\n" to the
    # platform line ending (CRLF on Windows) before the child sees
    # it, which would test the harness, not the host's raw piping.
    raw = subprocess.run(
        [str(gev), "ext", "run", "example-probe", "echo"], env=env,
        input=b"piped hello\n", capture_output=True, timeout=60)
    check("stdin reaches child raw",
          raw.returncode == 0 and b"stdin-bytes: 12" in raw.stdout
          and b"piped hello" in raw.stdout)

    out = run([gev, "ext", "run", "example-probe", "fail"], env)
    check("child exit code propagates exactly (7)",
          out.returncode == 7 and "deliberate failure" in out.stderr)

    out = run([gev, "ext", "run", "example-probe", "nope"], env)
    check("undeclared command exits 1", out.returncode == 1,
          out.stderr.strip())
    out = run([gev, "ext", "run", "Bad_ID", "probe"], env)
    check("invalid ID exits 2", out.returncode == 2)

    # Alias: takes precedence over ordinary question routing —
    # "countprobe" would otherwise start a question.
    alias_dir = config / "extension-aliases"
    alias_dir.mkdir(parents=True)
    (alias_dir / "countprobe.toml").write_text(
        'id = "example-probe"\ncommand = "probe"\n')
    out = run([gev, "countprobe", "via-alias"], env)
    check("alias dispatch beats question routing",
          out.returncode == 0 and "probe-argv: via-alias" in out.stdout
          and "probe-count: 3" in out.stdout, out.stderr.strip())

    out = run([gev, "ext", "remove", "example-probe"], env)
    check("remove", out.returncode == 0, out.stderr.strip())
    out = run([gev, "ext", "list"], env)
    check("list empty after removal",
          out.returncode == 0 and out.stdout == "")
    check("data preserved after removal",
          (data_dir / "counter.txt").read_text().strip() == "3")
    check("source package untouched by removal",
          (pkg / "extension.toml").is_file())
    out = run([gev, "countprobe"], env)
    check("stale alias fails exit 1, never AI routing",
          out.returncode == 1 and "not installed" in out.stderr,
          out.stderr.strip())
    out = run([gev, "ext", "remove", "example-probe"], env)
    check("removing absent ID exits 1", out.returncode == 1)

    out = run([gev, "ext", "install", pkg, "--inherit-env"], env)
    check("reinstall with --inherit-env", out.returncode == 0,
          out.stderr.strip())
    out = run([gev, "ext", "run", "example-probe", "probe"], env)
    check("inherited env: marker visible",
          "probe-marker: marker-value-3d" in out.stdout)
    check("inherited env: HOME present", "probe-home: present" in out.stdout)
    check("counter resumes after reinstall (data kept)",
          "probe-count: 4" in out.stdout)
    out = run([gev, "ext", "remove", "example-probe"], env)
    check("final removal", out.returncode == 0)
    check("inheritance grant removed with registration",
          not (registry / "example-probe").exists())
    return home, env


class StubProvider(http.server.ThreadingHTTPServer):
    daemon_threads = True

    def __init__(self):
        super().__init__(("127.0.0.1", 0), _StubHandler)
        self.requests = []
        self.reply = "stub answer"


class _StubHandler(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        length = int(self.headers.get("Content-Length", 0))
        body = self.rfile.read(length).decode()
        self.server.requests.append(
            (self.path, self.headers.get("Authorization", ""), body))
        payload = (
            'data: {"choices": [{"delta": {"content": '
            + json.dumps(self.server.reply)
            + '}}]}\n\n'
            'data: {"choices": [], "usage": '
            '{"prompt_tokens": 11, "completion_tokens": 3}}\n\n'
            "data: [DONE]\n\n").encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)


def ai_core(gev, home, env):
    """AI core after extension removal: no provider, then stub."""
    out = run([gev, "--help"], env)
    check("gev --help", out.returncode == 0 and "ext" in out.stdout)
    out = run([gev, "--version"], env)
    check("gev --version", out.returncode == 0 and bool(out.stdout.strip()),
          out.stdout.strip())
    out = run([gev, "model", "list"], env)
    check("gev model list with no provider: clean diagnostic",
          out.returncode != 0
          and "no provider" in (out.stdout + out.stderr),
          (out.stdout + out.stderr).strip()[:120])
    out = run([gev, "what is this"], env, stdin="")
    check("ask with no provider fails cleanly, no hang",
          out.returncode != 0 and "no provider" in (out.stdout + out.stderr),
          (out.stdout + out.stderr).strip()[:160])

    stub = StubProvider()
    thread = threading.Thread(target=stub.serve_forever, daemon=True)
    thread.start()
    try:
        config = home / ".config" / "gev"
        config.mkdir(parents=True, exist_ok=True)
        port = stub.server_address[1]
        (config / "ai.toml").write_text(
            "[[providers]]\n"
            'name = "Stub"\n'
            f'base_url = "http://127.0.0.1:{port}/v1"\n'
            'api_key_env = "A8J3D_AI_KEY"\n'
            'model = "stub-model"\n')
        ai_env = dict(env, A8J3D_AI_KEY="stub-key-3d")
        stub.reply = "stub answer 3d"
        out = run([gev, "hello stub"], ai_env, stdin="")
        check("ask reaches loopback provider, answer on stdout",
              out.returncode == 0 and "stub answer 3d" in out.stdout,
              (out.stdout + out.stderr).strip()[:200])
        check("provider saw question and bearer key",
              len(stub.requests) == 1
              and "hello stub" in stub.requests[0][2]
              and stub.requests[0][1] == "Bearer stub-key-3d")
        stub.reply = "ls -la"
        out = run([gev, "-c", "list files"], ai_env, stdin="")
        check("-c generation prints command, executes nothing",
              out.returncode == 0 and "ls -la" in out.stdout,
              (out.stdout + out.stderr).strip()[:200])
    finally:
        stub.shutdown()
        stub.server_close()


def standalone_rrg(rrg, work, env):
    sample = work / "sample.rs"
    sample.write_text(
        "fn alpha() {}\n\nstruct Beta {\n    x: i32,\n}\n\n"
        "impl Beta {\n    fn gamma(&self) {}\n}\n")
    out = run([rrg, sample], env)
    check("standalone rrg outline",
          out.returncode == 0 and "alpha" in out.stdout
          and "Beta" in out.stdout, out.stdout.strip()[:160])
    out = run([rrg, "--json", "-d", "32", sample], env)
    ok = False
    try:
        json.loads(out.stdout)
        ok = out.returncode == 0
    except (ValueError, TypeError):
        pass
    check("standalone rrg --json parses", ok)


def editor_migration(gev, editor, manifest, work, target, exe_suffix):
    home = work / "editor-home"
    home.mkdir(parents=True)
    env = isolated_env(home)
    sample = work / "editor-sample.rs"
    sample.write_text("fn alpha() {}\n\nfn beta() {}\n")

    out = run([gev, "open", "--dump", sample], env)
    check("gev open before migration: registry diagnostic, exit 1",
          out.returncode == 1 and "gev-editor" in out.stderr,
          out.stderr.strip()[:200])

    # The pre-fix guide: multi-target manifest, one binary.
    multi = work / "editor-package-multi"
    multi.mkdir()
    shutil.copy(manifest, multi / "extension.toml")
    shutil.copy(editor, multi / f"gev-editor{exe_suffix}")
    out = run([gev, "ext", "install", multi, "--inherit-env"], env)
    check("multi-target manifest + single binary does not install",
          out.returncode == 1, out.stderr.strip()[:200])

    # Corrected single-target assembly.
    single = work / "editor-package-single"
    single.mkdir()
    (single / "extension.toml").write_text(
        "contract = 1\n"
        'id = "gev-editor"\n'
        'version = "0.1.0"\n'
        "\n[executables]\n"
        f'{target} = "gev-editor{exe_suffix}"\n'
        "\n[commands]\n"
        "new = [\"new\"]\n"
        "open = []\n")
    shutil.copy(editor, single / f"gev-editor{exe_suffix}")
    out = run([gev, "ext", "install", single, "--inherit-env"], env)
    check("single-target editor package installs", out.returncode == 0,
          out.stderr.strip())
    out = run([gev, "ext", "list"], env)
    check("editor listed launchable",
          "gev-editor" in out.stdout and "launchable: yes" in out.stdout,
          out.stdout.strip())

    direct = run([editor, "--dump", sample], env)
    via_open = run([gev, "open", "--dump", sample], env)
    via_run = run([gev, "ext", "run", "gev-editor", "open",
                   "--dump", sample], env)
    check("gev open --dump matches direct gev-editor --dump",
          direct.returncode == 0 and via_open.returncode == 0
          and via_open.stdout == direct.stdout
          and "alpha" in direct.stdout)
    check("gev ext run gev-editor open matches too",
          via_run.returncode == 0 and via_run.stdout == direct.stdout)
    out = run([gev, "new"], env)
    check("gev new routes through registration (usage exit 2)",
          out.returncode == 2, out.stderr.strip()[:160])

    out = run([gev, "ext", "remove", "gev-editor"], env)
    check("editor removal", out.returncode == 0, out.stderr.strip())
    out = run([gev, "open", "--dump", sample], env)
    check("gev open after removal fails again, no sibling fallback",
          out.returncode == 1, out.stderr.strip()[:200])
    out = run([editor, "--dump", sample], env)
    check("direct gev-editor unaffected by removal",
          out.returncode == 0 and out.stdout == direct.stdout)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gev", required=True)
    parser.add_argument("--rrg")
    parser.add_argument("--editor")
    parser.add_argument("--editor-manifest")
    parser.add_argument("--workdir")
    parser.add_argument("--keep", action="store_true")
    args = parser.parse_args()

    gev = Path(args.gev).resolve()
    target, exe_suffix = host_target()
    work = (Path(args.workdir).resolve() if args.workdir
            else Path(tempfile.mkdtemp(prefix="a8j3d-")).resolve())
    work.mkdir(parents=True, exist_ok=True)
    print(f"gev: {gev}\ntarget: {target}\nworkdir: {work}")

    before = sha256(gev)
    home, env = lifecycle(gev, work, target, exe_suffix)
    ai_core(gev, home, env)
    if args.rrg:
        standalone_rrg(Path(args.rrg).resolve(), work, env)
    if args.editor:
        if not args.editor_manifest:
            raise SystemExit("--editor requires --editor-manifest")
        editor_migration(gev, Path(args.editor).resolve(),
                         Path(args.editor_manifest).resolve(),
                         work, target, exe_suffix)
    check("gev binary unchanged throughout", sha256(gev) == before,
          before[:16])

    print(f"\n{CHECKS - len(FAILURES)}/{CHECKS} checks passed")
    if FAILURES:
        print("failed:", ", ".join(FAILURES))
    if not args.keep and not args.workdir:
        shutil.rmtree(work, ignore_errors=True)
    return 1 if FAILURES else 0


if __name__ == "__main__":
    raise SystemExit(main())
