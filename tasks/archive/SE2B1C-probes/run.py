"""Run from repo root on native x64 Windows. Defaults to just the reader tests.
Use 'regression' for all 1c suites. Watchdog adapted from SE2B1B-E1-probes/run.py.
"""
import ctypes as c
import _winapi as win
import json
import os
import pathlib
import subprocess as sp
import sys
import tempfile

k = c.WinDLL("kernel32", use_last_error=True)
h = c.c_void_p
k.CreateJobObjectW.restype = h


def check(ok):
    if not ok:
        raise c.WinError(c.get_last_error())


def run(exe, *args):
    command = [exe, *args]
    print("running", *command, flush=True)
    job = h(k.CreateJobObjectW(None, None))
    check(job)
    limits = (c.c_uint32 * 36)()
    limits[4] = 0x2000  # JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
    check(k.SetInformationJobObject(job, 9, c.byref(limits), c.sizeof(limits)))
    p, t, _, _ = win.CreateProcess(None, sp.list2cmdline(command), None, None,
                                   True, 4, None, None, sp.STARTUPINFO())
    try:
        if not k.AssignProcessToJobObject(job, h(p)):
            error = c.WinError(c.get_last_error())
            win.TerminateProcess(p, 1)
            raise error
        check(k.ResumeThread(h(t)) == 1)
        if win.WaitForSingleObject(p, 180000) != 0:
            raise TimeoutError(command)
        code = win.GetExitCodeProcess(p)
        if code:
            raise sp.CalledProcessError(code, command)
    finally:
        for handle in (t, p, job.value):
            win.CloseHandle(handle)


def build(*target):
    command = ["cargo", "test", "--manifest-path", "ai/Cargo.toml", "--offline",
               "--locked", *target, "--no-run", "--message-format=json"]
    cp = sp.run(command, stdout=sp.PIPE, timeout=360, text=True)
    binaries = []
    for line in cp.stdout.splitlines():
        msg = json.loads(line)
        if msg["reason"] == "compiler-message":
            print(msg["message"]["rendered"])
        if msg.get("executable") and msg["profile"]["test"]:
            binaries.append(msg["executable"])
    cp.check_returncode()
    exe, = binaries
    return exe


os.environ.pop("RUST_TEST_THREADS", None)
lib = build("--lib")
os.environ["TEMP"] = os.environ["TMP"] = tempfile.mkdtemp(prefix="gev-1c-")
print("fixtures", os.environ["TEMP"], flush=True)
if sys.argv[1:] == ["regression"]:
    for _ in range(3):
        run(lib, "exec::windows::", "--quiet")
    run(lib, "exec::windows::", "--test-threads=1", "--quiet")
    run(lib, "exec::custody::", "--quiet")
    run(lib, "--quiet")
    run(build("--test", "se1_shell"), "--quiet")
else:
    run(lib, "exec::windows::reader::", *sys.argv[1:])
