#!/usr/bin/env python3
"""Run on macOS with Python 3 and Xcode command-line tools:
python3 scripts/probe-extension-macos.py arm64  # or x86_64
Builds and runs local C fixtures and removes all files from its temporary directory.
"""

import ctypes
import errno
import fcntl
import os
from pathlib import Path
import platform
import shutil
import stat
import struct
import subprocess
import sys
import tempfile


FIXTURE = r"""
#include <errno.h>
#include <fcntl.h>
#include <signal.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

int main(int argc, char **argv) {
    if (argc == 2 && !strcmp(argv[1], "signal")) raise(SIGTERM);
    if (argc == 2 && !strcmp(argv[1], "hold")) {
        char byte;
        return read(STDIN_FILENO, &byte, 1) == 1 && byte == 'x' ? 42 : 1;
    }
    if (argc != 3 || strcmp(argv[1], "space ; *") ||
        !getenv("GEV_EXTENSION_DATA_DIR") || getenv("PROBE_AMBIENT")) return 2;
    return fcntl(atoi(argv[2]), F_GETFD) == -1 && errno == EBADF ? 37 : 3;
}
"""


def expect_errno(expected, call, *args, **kwargs):
    try:
        call(*args, **kwargs)
    except OSError as error:
        if error.errno in expected:
            print(f"{call.__name__}: {error.errno} ({error.strerror})")
            return
        raise
    raise AssertionError(f"{call.__name__} unexpectedly succeeded")


def filesystem(root):
    lib = ctypes.CDLL(None, use_errno=True)
    rename = lib.renameatx_np
    rename.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_int, ctypes.c_char_p,
                       ctypes.c_uint]
    rename.restype = ctypes.c_int
    # Darwin <sys/fcntl.h> AT_FDCWD and <stdio.h> RENAME_EXCL.
    def publish(source, destination):
        if rename(-2, os.fsencode(source), -2, os.fsencode(destination), 4):
            error = ctypes.get_errno()
            raise OSError(error, os.strerror(error), destination)

    stage = root / ".install-probe"
    stage.mkdir(0o700)
    assert stat.S_IMODE(stage.stat().st_mode) == 0o700
    occupied = root / "occupied"
    occupied.mkdir()
    expect_errno({errno.EEXIST}, publish, stage, occupied)
    assert stage.is_dir() and occupied.is_dir()
    collision = root / "OCCUPIED"
    if collision.exists():
        expect_errno({errno.EEXIST}, publish, stage, collision)
    published = root / "registered"
    publish(stage, published)
    assert not stage.exists() and published.is_dir()

    (published / "link").symlink_to(occupied)
    os.mkfifo(published / "fifo")
    fd = os.open(published, os.O_RDONLY | os.O_NOFOLLOW | os.O_DIRECTORY)
    try:
        expect_errno({errno.ELOOP, errno.ENOTDIR}, os.open, "link",
                     os.O_RDONLY | os.O_NOFOLLOW | os.O_DIRECTORY, dir_fd=fd)
        fifo = os.open("fifo", os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW, dir_fd=fd)
        try:
            assert stat.S_ISFIFO(os.fstat(fifo).st_mode)
        finally:
            os.close(fifo)
        original = published / "original"
        original.touch()
        os.link(original, published / "hardlink")
        assert original.stat().st_nlink == 2
    finally:
        os.close(fd)
    print(f"temp prefix: {Path(tempfile.gettempdir())}; canonical: {root.parent}")


def processes(root, arch):
    source = root / "fixture.c"
    source.write_text(FIXTURE)
    other = "x86_64" if arch == "arm64" else "arm64"
    thin = root / arch
    foreign = root / other
    universal = root / "universal"
    dylib = root / "fixture.dylib"
    for target, output in [(arch, thin), (other, foreign)]:
        subprocess.run(["clang", "-arch", target, str(source), "-o", str(output)], check=True)
    subprocess.run(["clang", "-arch", arch, "-dynamiclib", str(source), "-o", str(dylib)], check=True)
    subprocess.run(["lipo", "-create", str(thin), str(foreign), "-output", str(universal)], check=True)
    subprocess.run(["file", str(thin), str(foreign), str(universal), str(dylib)], check=True)
    cpu = {"arm64": 0x0100000C, "x86_64": 0x01000007}[arch]
    with thin.open("rb") as stream:
        assert struct.unpack("<IIII", stream.read(16))[:2] == (0xFEEDFACF, cpu)
    with dylib.open("rb") as stream:
        assert struct.unpack("<IIII", stream.read(16))[3] == 6  # MH_DYLIB
    with universal.open("rb") as stream:
        assert struct.unpack(">II", stream.read(8)) == (0xCAFEBABE, 2)

    malformed = root / "malformed"
    malformed.write_bytes(b"\xcf\xfa\xed\xfe\nprintf ran > interpreter-ran\n")
    malformed.chmod(0o700)
    script = root / "script"
    script.write_text("#!/bin/sh\nexit 19\n")
    script.chmod(0o700)
    for output in [malformed, dylib]:
        expect_errno({errno.ENOEXEC, 85}, os.posix_spawn, output, [str(output)], {})
    assert os.waitpid(os.posix_spawn(script, [str(script)], {}), 0)[1] == 19 << 8
    print("Absolute posix_spawn accepts shebangs and refuses malformed Mach-O and dylibs")

    lock = os.open(root / ".registry.lock", os.O_CREAT | os.O_RDONLY | os.O_CLOEXEC, 0o600)
    fcntl.flock(lock, fcntl.LOCK_EX)
    try:
        for binary in [thin, universal]:
            destination = root / "copied"
            shutil.copyfile(binary, destination)
            destination.chmod(0o700)
            pid = os.posix_spawn(destination, [str(destination), "space ; *", str(lock)],
                                 {"GEV_EXTENSION_DATA_DIR": str(root)})
            assert os.waitpid(pid, 0)[1] == 37 << 8
            destination.unlink()
    finally:
        os.close(lock)
    assert os.WTERMSIG(os.waitpid(os.posix_spawn(thin, [str(thin), "signal"], {}), 0)[1]) == 15

    read, write = os.pipe()
    try:
        pid = os.posix_spawn(thin, [str(thin), "hold"], {},
                             file_actions=[(os.POSIX_SPAWN_DUP2, read, 0)])
        thin.rename(root / "removed")
        (root / "removed").unlink()
        os.write(write, b"x")
        assert os.waitpid(pid, 0)[1] == 42 << 8
    finally:
        os.close(read)
        os.close(write)
    print("Copied thin and universal binaries ran; exec closed the lock FD; unlink preserved child")


def copy_attributes(root):
    lib = ctypes.CDLL(None, use_errno=True)
    copy = lib.fcopyfile
    copy.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_void_p, ctypes.c_uint]
    copy.restype = ctypes.c_int
    get = lib.fgetxattr
    get.argtypes = [ctypes.c_int, ctypes.c_char_p, ctypes.c_void_p, ctypes.c_size_t,
                    ctypes.c_uint32, ctypes.c_int]
    get.restype = ctypes.c_ssize_t
    name = b"com.apple.quarantine"
    value = b"0081;60000000;gev-native-probe;"
    source = root / "attributed"
    source.write_bytes(b"source")
    subprocess.run(["xattr", "-w", name.decode(), value.decode(), str(source)], check=True)
    with source.open("rb") as input_file, (root / "copy").open("x+b") as output:
        output.write(b"already copied")
        output.flush()
        # Darwin <copyfile.h> COPYFILE_XATTR. No data, ACL, or mode flags.
        assert copy(input_file.fileno(), output.fileno(), None, 1 << 2) == 0, ctypes.get_errno()
        buffer = ctypes.create_string_buffer(128)
        length = get(output.fileno(), name, buffer, len(buffer), 0, 0)
        assert length == len(value) and buffer.raw[:length] == value, (length, buffer.value)
        output.seek(0)
        assert output.read() == b"already copied"
    print("Descriptor-based XATTR copy preserved quarantine and left destination bytes intact")


if __name__ == "__main__":
    assert sys.platform == "darwin" and platform.machine() == sys.argv[1]
    os.environ["PROBE_AMBIENT"] = "parent-only"
    with tempfile.TemporaryDirectory(prefix="gev-darwin-") as directory:
        root = Path(directory).resolve()
        filesystem(root)
        processes(root, sys.argv[1])
        copy_attributes(root)
