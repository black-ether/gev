#!/usr/bin/env python3
"""Native Windows verification for the PG6 daemon lifecycle.

Black-box probes against a built `gev` binary. Every probe runs in
its own isolated configuration root under the system temp directory
with a deterministic local provider, and never touches the invoking
user's gev configuration, credentials or processes (the only process
it terminates is one it started itself).

Checks:

  v1  `daemon start` from a parent capturing stdout/stderr through
      pipes returns while the daemon lives (the E1 B4 Windows
      defect: a detached child inheriting the capture pipe keeps
      the parent's read-for-exit open forever); the ask and control
      named pipes exist; a raw status frame answers; stop removes
      the process, the metadata and the pipes.
  v2  a raw control-endpoint shutdown frame (no CLI in the path) is
      accepted, and the daemon exits, removing metadata and pipes.
  v3  duplicate start refused, pid unchanged; a second config root
      runs its own daemon; stopping it leaves the first answering.
  v4  background independence: the launcher is gone, the daemon
      keeps serving status and answers an ask.
  v5  a terminated-but-unreaped process is not "running" (L6'): the
      pre-L6' pid-existence criterion still resolves the dead pid,
      while status reports stopped and removes the stale metadata.
  v6  real console closure: the daemon is started from a separate
      console window, the window is closed, and the daemon survives
      and keeps answering (DETACHED_PROCESS, L2).

Usage:
  python scripts/verify-pg6-windows.py [--gev PATH] [--only v1,v5]

Exit status is 0 only when every check passes.
"""

import argparse

# The daemon protocol version this harness speaks: the single mirror
# of `VERSION` in cli/src/daemon.rs (v8 since C1). A protocol bump
# touches exactly two places — the daemon's constant and this one.
PROTOCOL_VERSION = 8
import ctypes
import hashlib
import json
import os
import pathlib
import shutil
import struct
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, HTTPServer

REPLY = "Alpha answers from the lifecycle probe."
STILL_ACTIVE = 259
PROCESS_QUERY_LIMITED_INFORMATION = 0x1000
CREATE_NEW_CONSOLE = 0x00000010

RESULTS = []


def check(name, ok, detail=""):
    RESULTS.append((name, ok, detail))
    print(f"[{'PASS' if ok else 'FAIL'}] {name}" + (f" — {detail}" if detail else ""))


# ---- deterministic provider ----------------------------------------------


class Stub(BaseHTTPRequestHandler):
    """One fixed SSE completion, in the shape gev-ai consumes."""

    protocol_version = "HTTP/1.1"

    def do_POST(self):
        length = int(self.headers.get("Content-Length", "0"))
        self.rfile.read(length)
        body = (
            'data: {"choices": [{"delta": {"content": "%s"}}]}\n\n'
            'data: {"choices": [], "usage": {"prompt_tokens": 42, "completion_tokens": 6}}\n'
            "data: [DONE]\n\n" % REPLY
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


# ---- helpers --------------------------------------------------------------


def pid_exists(pid):
    """The pre-L6' criterion: OpenProcess resolves. A terminated process
    whose object still exists passes this."""
    handle = ctypes.windll.kernel32.OpenProcess(
        PROCESS_QUERY_LIMITED_INFORMATION, False, pid
    )
    if handle:
        ctypes.windll.kernel32.CloseHandle(handle)
        return True
    return False


def process_running(pid):
    """L6' on Windows: the exit code must still be STILL_ACTIVE."""
    handle = ctypes.windll.kernel32.OpenProcess(
        PROCESS_QUERY_LIMITED_INFORMATION, False, pid
    )
    if not handle:
        return False
    code = ctypes.c_ulong(0)
    ok = ctypes.windll.kernel32.GetExitCodeProcess(handle, ctypes.byref(code))
    ctypes.windll.kernel32.CloseHandle(handle)
    return bool(ok) and code.value == STILL_ACTIVE


def kill_tree(pid):
    subprocess.run(["taskkill", "/F", "/T", "/PID", str(pid)], capture_output=True)


def pipe_names():
    try:
        return [n for n in os.listdir("\\\\.\\pipe\\") if n.startswith("gev-ai-")]
    except OSError:
        return []


def endpoint_keys(cfg):
    """Mirror of endpoint_key/control_endpoint_key: sha256 of the canonical
    root's bytes (Windows canonicalize yields the verbatim \\\\?\\ prefix),
    first 24 hex characters."""
    root = str(cfg.resolve())
    if not root.startswith("\\\\?\\"):
        root = "\\\\?\\" + root
    ask = hashlib.sha256(root.encode()).hexdigest()[:24]
    ctl = hashlib.sha256(root.encode() + b"|gev-control").hexdigest()[:24]
    return root, ask, ctl


def live_pipes(keys):
    return [n for n in pipe_names() if any(n.endswith(k) for k in keys)]


def raw_control(cfg, frame):
    """One length-prefixed JSON frame over the control named pipe."""
    _, _, ctl = endpoint_keys(cfg)
    names = [n for n in pipe_names() if n.endswith(ctl)]
    if not names:
        return None, "no control pipe"
    pipe = open("\\\\.\\pipe\\" + names[0], "r+b", buffering=0)
    try:
        payload = json.dumps(frame).encode()
        pipe.write(struct.pack(">I", len(payload)) + payload)
        header = pipe.read(4)
        if len(header) != 4:
            return None, "no reply header"
        (length,) = struct.unpack(">I", header)
        return json.loads(pipe.read(length)), None
    finally:
        pipe.close()


def daemon_pid(cfg):
    metadata = cfg / "daemon.json"
    if not metadata.exists():
        return None
    return json.loads(metadata.read_text())["pid"]


def wait_until(predicate, seconds):
    deadline = time.time() + seconds
    while time.time() < deadline:
        if predicate():
            return True
        time.sleep(0.05)
    return predicate()


class Probes:
    def __init__(self, gev, base):
        self.gev = gev
        self.base = base
        self.server = HTTPServer(("127.0.0.1", 0), Stub)
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}/v1"

    def close(self):
        self.server.shutdown()

    def root(self, tag):
        root = self.base / tag
        shutil.rmtree(root, ignore_errors=True)
        home = root / "home"
        cfg = home / ".config" / "gev"
        cfg.mkdir(parents=True)
        (cfg / "ai.toml").write_text(
            f'[[providers]]\nname = "Fixture"\nbase_url = "{self.url}"\n'
            f'model = "fixture"\nauth = "none"\n'
        )
        env = {k: v for k, v in os.environ.items() if not k.lower().endswith("_proxy")}
        env.update(HOME=str(home), USERPROFILE=str(home), GEV_CONFIG_DIR=str(cfg))
        return root, cfg, env

    def gev_run(self, env, root, args, timeout=40):
        done = subprocess.run(
            [self.gev] + args, capture_output=True, env=env, cwd=str(root), timeout=timeout
        )
        return (
            done.returncode,
            done.stdout.decode(errors="replace"),
            done.stderr.decode(errors="replace"),
        )

    def gev_captured(self, env, root, args, timeout=40):
        """Run gev with its output captured through pipes, as a harness or a
        CI job does, and time both the child's exit and the pipe's EOF."""
        started = time.time()
        child = subprocess.Popen(
            [self.gev] + args,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            env=env,
            cwd=str(root),
        )
        out, seen_eof = {}, {}

        def drain(name, pipe):
            out[name] = pipe.read()
            seen_eof[name] = time.time() - started

        threads = [
            threading.Thread(target=drain, args=("out", child.stdout), daemon=True),
            threading.Thread(target=drain, args=("err", child.stderr), daemon=True),
        ]
        for thread in threads:
            thread.start()
        rc = child.wait(timeout=timeout)
        exit_at = time.time() - started
        wait_until(lambda: "out" in seen_eof, 10)
        return (
            rc,
            out.get("out", b"").decode(errors="replace"),
            out.get("err", b"").decode(errors="replace"),
            exit_at,
            seen_eof.get("out"),
        )


# ---- probes ---------------------------------------------------------------


def v1(probes):
    root, cfg, env = probes.root("v1-ready")
    rc, out, err, exit_at, eof_at = probes.gev_captured(env, root, ["daemon", "start"])
    check(
        "V1 start returns while the daemon lives and the capture pipe reaches EOF",
        rc == 0 and eof_at is not None and eof_at < 5.0,
        f"rc={rc} exit={exit_at*1000:.0f}ms pipe_eof={eof_at}",
    )
    canonical, ask, ctl = endpoint_keys(cfg)
    pipes = live_pipes([ask, ctl])
    check(
        "V1 the ask and control named pipes exist while running",
        len(pipes) == 2,
        f"pipes={sorted(pipes)}",
    )
    reply, error = raw_control(cfg, {"version": PROTOCOL_VERSION, "daemon_status": True})
    status = (reply or {}).get("status", {})
    check(
        "V1 a raw named-pipe status frame answers",
        error is None
        and status.get("version") == PROTOCOL_VERSION
        and status.get("config_root") == canonical
        and status.get("busy") is False
        and isinstance(status.get("pid"), int)
        and len(status.get("instance") or "") == 16,
        f"{reply or error}",
    )
    pid = daemon_pid(cfg)
    rc, out, err = probes.gev_run(env, root, ["daemon", "stop"])
    check(
        "V1 stop: rc 0, process gone, metadata removed, pipes gone",
        rc == 0
        and not process_running(pid)
        and not (cfg / "daemon.json").exists()
        and live_pipes([ask, ctl]) == [],
        f"rc={rc} out={out.strip()!r}",
    )


def v2(probes):
    root, cfg, env = probes.root("v2-shutdown")
    rc, out, err = probes.gev_run(env, root, ["daemon", "start"])
    check("V2 start", rc == 0, f"rc={rc} {err.strip()}")
    pid = daemon_pid(cfg)
    _, _, ctl = endpoint_keys(cfg)
    reply, error = raw_control(cfg, {"version": PROTOCOL_VERSION, "daemon_shutdown": True})
    accepted = reply is not None and reply.get("daemon_shutdown") == "accepted"
    gone = wait_until(lambda: not process_running(pid), 10)
    check(
        "V2 a raw shutdown frame is accepted and the daemon exits",
        accepted and gone,
        f"reply={reply or error}",
    )
    check(
        "V2 shutdown removes the metadata and the pipes",
        wait_until(lambda: not (cfg / "daemon.json").exists(), 5)
        and wait_until(lambda: live_pipes([ctl]) == [], 5),
    )
    log = (cfg / "daemon.log").read_text(errors="replace")
    check("V2 the shutdown line is in daemon.log", "AI daemon stopped" in log)


def v3(probes):
    a_root, a_cfg, a_env = probes.root("v3-root-a")
    b_root, b_cfg, b_env = probes.root("v3-root-b")
    check("V3 first start (root A)", probes.gev_run(a_env, a_root, ["daemon", "start"])[0] == 0)
    pid_a = daemon_pid(a_cfg)
    rc, out, err = probes.gev_run(a_env, a_root, ["daemon", "start"])
    check(
        "V3 duplicate start refused, same pid, nothing spawned",
        rc == 1 and "already running" in err and daemon_pid(a_cfg) == pid_a,
        f"rc={rc} err={err.strip()!r}",
    )
    rc = probes.gev_run(b_env, b_root, ["daemon", "start"])[0]
    pid_b = daemon_pid(b_cfg)
    check(
        "V3 a second config root runs its own daemon",
        rc == 0 and pid_b and pid_b != pid_a and process_running(pid_b),
        f"pid_a={pid_a} pid_b={pid_b}",
    )
    rc = probes.gev_run(b_env, b_root, ["daemon", "stop"])[0]
    reply, error = raw_control(a_cfg, {"version": PROTOCOL_VERSION, "daemon_status": True})
    check(
        "V3 stopping root B leaves root A answering",
        rc == 0 and reply is not None and reply["status"]["pid"] == pid_a,
        f"a_status={reply or error}",
    )
    probes.gev_run(a_env, a_root, ["daemon", "stop"])
    check("V3 cleanup: both stopped", not process_running(pid_a) and not process_running(pid_b))


def v4(probes):
    root, cfg, env = probes.root("v4-independent")
    rc, out, err, exit_at, eof_at = probes.gev_captured(env, root, ["daemon", "start"])
    pid = daemon_pid(cfg)
    time.sleep(5)
    rc2 = probes.gev_run(env, root, ["daemon", "status"])[0]
    reply, error = raw_control(cfg, {"version": PROTOCOL_VERSION, "daemon_status": True})
    uptime = (reply or {}).get("status", {}).get("uptime_secs")
    check(
        "V4 the daemon outlives its launcher and keeps serving status",
        rc == 0 and rc2 == 0 and uptime is not None and uptime >= 5,
        f"uptime={uptime}s {error or ''}",
    )
    ask_rc, ask_out, ask_err = probes.gev_run(env, root, ["--backend", "daemon", "probe question"])
    check(
        "V4 the daemon answers an ask after the launcher is gone",
        ask_rc == 0 and ask_out.strip() == REPLY,
        f"rc={ask_rc} out={ask_out.strip()!r}",
    )
    parent = subprocess.run(
        [
            "powershell",
            "-NoProfile",
            "-Command",
            f"(Get-CimInstance Win32_Process -Filter 'ProcessId={pid}').ParentProcessId",
        ],
        capture_output=True,
    ).stdout.decode().strip()
    parent_alive = parent.isdigit() and parent != "0" and process_running(int(parent))
    check(
        "V4 the launcher is gone (the daemon is not tied to the invoker)",
        not parent_alive,
        f"daemon_pid={pid} launcher_pid={parent}",
    )
    probes.gev_run(env, root, ["daemon", "stop"])


def v5(probes):
    root, cfg, env = probes.root("v5-terminated")
    child = subprocess.Popen(
        [probes.gev, "--serve-ai"],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        env=env,
        cwd=str(root),
    )
    line = child.stdout.readline().decode()
    pid = child.pid
    check("V5 foreground daemon ready", line.strip() == "gev: AI daemon ready", line.strip())
    kill_tree(pid)  # terminated; the parent below deliberately never reaps it
    time.sleep(0.5)
    stale_reachable = pid_exists(pid)
    rc, out, err = probes.gev_run(env, root, ["daemon", "status"])
    check(
        "V5 status reports stopped for a terminated-but-held process",
        rc == 1 and "stopped" in out.lower(),
        f"rc={rc} out={out.strip()!r}",
    )
    check(
        "V5 the stale metadata was removed",
        not (cfg / "daemon.json").exists(),
    )
    rc, out, err = probes.gev_run(env, root, ["daemon", "stop"])
    check(
        "V5 stop reports not running for it",
        rc == 1 and "not running" in (out + err).lower(),
        f"rc={rc}",
    )
    report = (
        f"OpenProcess still resolves the terminated pid: {stale_reachable}; "
        "the pre-L6' existence criterion would have called it running"
    )
    print(f"    ({report})")
    child.wait()
    check("V5 cleanup: the reaped process is not running", not process_running(pid))


def v6(probes):
    root, cfg, env = probes.root("v6-console")
    batch = root / "console.bat"
    batch.write_text(
        "@echo off\r\n"
        f'set "GEV_CONFIG_DIR={cfg}"\r\n'
        f'set "HOME={root / "home"}"\r\n'
        f'set "USERPROFILE={root / "home"}"\r\n'
        f'"{probes.gev}" daemon start > "{root / "console.out"}" 2>&1\r\n'
    )
    shell = subprocess.Popen(
        ["cmd.exe", "/k", str(batch)],
        creationflags=CREATE_NEW_CONSOLE,
        env=env,
        cwd=str(root),
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    found = wait_until(lambda: daemon_pid(cfg) is not None, 25)
    pid = daemon_pid(cfg)
    check(
        "V6 the daemon starts from a separate real console",
        found and process_running(pid),
        f"console_owner_pid={shell.pid} daemon_pid={pid}",
    )
    if not found:
        return
    # Close the console window itself (a graceful taskkill posts WM_CLOSE
    # to it, exactly as clicking the close box does).
    subprocess.run(["taskkill", "/PID", str(shell.pid)], capture_output=True)
    try:
        shell.wait(timeout=10)
        shell_gone = True
    except subprocess.TimeoutExpired:
        shell_gone = False
        kill_tree(shell.pid)
    check(
        "V6 the console closed and took its shell with it",
        shell_gone and not process_running(shell.pid),
    )
    time.sleep(1)
    check(
        "V6 the daemon survived the console's closure (DETACHED_PROCESS)",
        process_running(pid),
        f"daemon_pid={pid}",
    )
    rc, out, err = probes.gev_run(env, root, ["daemon", "status"])
    check(
        "V6 status from a new console reports it running",
        rc == 0 and "running" in out and f"pid: {pid}" in out,
        f"rc={rc} {out.strip()!r}",
    )
    ask_rc, ask_out, ask_err = probes.gev_run(
        env, root, ["--backend", "daemon", "after console close"]
    )
    check(
        "V6 it still answers an ask after console closure",
        ask_rc == 0 and ask_out.strip() == REPLY,
        f"rc={ask_rc} out={ask_out.strip()!r}",
    )
    rc = probes.gev_run(env, root, ["daemon", "stop"])[0]
    check("V6 cleanup: stop", rc == 0 and not process_running(pid))


PROBES = {"v1": v1, "v2": v2, "v3": v3, "v4": v4, "v5": v5, "v6": v6}


def main():
    default_gev = pathlib.Path(__file__).resolve().parent.parent / "target/debug/gev.exe"
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--gev", default=str(default_gev), help="the built gev.exe")
    parser.add_argument("--only", default=",".join(PROBES), help="comma-separated probes")
    parser.add_argument(
        "--keep",
        action="store_true",
        help="keep the isolated roots after the run",
    )
    options = parser.parse_args()

    chosen = [name.strip() for name in options.only.split(",") if name.strip()]
    unknown = [name for name in chosen if name not in PROBES]
    if unknown:
        parser.error(f"unknown probe(s): {', '.join(unknown)}")

    base = pathlib.Path(tempfile.mkdtemp(prefix="gev-pg6-verify-"))
    probes = Probes(options.gev, base)
    try:
        for name in chosen:
            print(f"== {name.upper()}")
            PROBES[name](probes)
    finally:
        probes.close()
        if not options.keep:
            shutil.rmtree(base, ignore_errors=True)

    failed = [result for result in RESULTS if not result[1]]
    print(f"\n{len(RESULTS) - len(failed)}/{len(RESULTS)} checks passed")
    for name, _, detail in failed:
        print(f"  FAILED: {name} — {detail}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
