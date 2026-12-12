"""Measure gev against a deterministic SSE provider and fingerprint context/logs."""

import argparse
import ctypes
import hashlib
import http.server
import json
import math
import os
from pathlib import Path
import shutil
import statistics
import subprocess
import tempfile
import threading
import time
import uuid


def memory_kib(process):
    if os.name == "nt":
        from ctypes import wintypes

        class Counters(ctypes.Structure):
            _fields_ = [("size", wintypes.DWORD), ("faults", wintypes.DWORD)] + [
                (field, ctypes.c_size_t) for field in (
                    "peak", "working", "peak_paged", "paged", "peak_nonpaged",
                    "nonpaged", "pagefile", "peak_pagefile", "private",
                )
            ]

        counters = Counters()
        counters.size = ctypes.sizeof(counters)
        get_info = ctypes.windll.psapi.GetProcessMemoryInfo
        if not get_info(wintypes.HANDLE(int(process._handle)), ctypes.byref(counters), counters.size):
            raise ctypes.WinError()
        return counters.working // 1024, counters.peak // 1024, counters.private // 1024
    status = Path(f"/proc/{process.pid}/status")
    if status.exists():
        fields = dict(line.split(":", 1) for line in status.read_text().splitlines() if ":" in line)
        return tuple(int(fields.get(field, "0").split()[0]) for field in ("VmRSS", "VmHWM", "RssAnon"))
    result = subprocess.run(["ps", "-o", "rss=", "-p", str(process.pid)], capture_output=True)
    rss = int(result.stdout.strip() or b"0")
    return rss, rss, 0


class Provider(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        body = self.rfile.read(int(self.headers["Content-Length"]))
        self.server.requests.append((time.perf_counter_ns(), self.path, body))
        self.server.memory.append(tuple(memory_kib(process) for process in self.server.processes))
        messages = json.loads(body)["messages"]
        content = messages[-1]["content"]
        if len(messages) == 2 and "retrieve fixture" in content:
            answer = "NEED: lines 2-2"
        else:
            answer = "fixture answer"
        event = json.dumps({"choices": [{"delta": {"content": answer}}]})
        payload = f"data: {event}\n\ndata: [DONE]\n\n".encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        self.wfile.write(payload)

    def log_message(self, *args):
        pass


def percentile(values):
    return dict(median=round(statistics.median(values), 2),
                p95=round(sorted(values)[math.ceil(len(values) * .95) - 1], 2))


def stop(process):
    process.terminate()
    process.wait(timeout=10)


def measure(args, server, root):
    env = dict(os.environ, GEV_CONFIG_DIR=str(root), GEV_AI_LOG_DIR="logs")
    env.pop("GEV_CLI_DAEMON", None)
    config = root / "ai.toml"
    provider = (f'[[providers]]\nname = "Fixture"\n'
                f'base_url = "http://127.0.0.1:{server.server_port}/v1"\n'
                'model = "fixture"\nauth = "none"\n')
    config.write_text(provider, encoding="utf-8")
    (root / "sample.txt").write_text("first\nfixture data\nthird\n", encoding="utf-8")
    (root / "large.txt").write_text("fixture row with enough text to measure\n" * 12000, encoding="utf-8")

    def start_daemon():
        process = subprocess.Popen([args.gev, "--serve-ai"], env=env, cwd=root,
                                   stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        line = process.stdout.readline()
        if line != "gev: AI daemon ready\n":
            stop(process)
            raise RuntimeError(f"daemon startup: {line!r} {process.stderr.read()}")
        return process

    def ask(extra, stdin=b"", daemon=None):
        server.requests.clear()
        server.memory.clear()
        start = time.perf_counter_ns()
        if daemon == "cold":
            daemon = start_daemon()
            cold = True
        else:
            cold = False
        flags = ["--backend", "daemon"] if daemon else []
        client = subprocess.Popen([args.gev, *flags, "--provider", "Fixture", *extra],
                                  env=env, cwd=root, stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        server.processes = (client, daemon) if daemon else (client,)
        stdout, stderr = client.communicate(stdin, timeout=30)
        elapsed = (time.perf_counter_ns() - start) / 1e6
        if cold:
            stop(daemon)
        assert client.returncode == 0 and stdout == b"fixture answer\n", (stdout, stderr)
        assert server.requests and server.memory
        return ((server.requests[0][0] - start) / 1e6, elapsed,
                server.memory[:], [(path, body) for _, path, body in server.requests])

    daemon = start_daemon() if args.mode == "warm" else None
    backend = "cold" if args.mode == "cold" else daemon
    try:
        idle_before = memory_kib(daemon) if daemon else None
        samples = {}
        for label, argv in {
            "bare": ["sample question"],
            "small_file": ["--file", "sample.txt", "retrieve fixture"],
            "large_file": ["--file", "large.txt", "sample question"],
        }.items():
            samples[label] = [ask(argv, daemon=backend) for _ in range(args.samples)]
        assert not (root / "logs").exists()
        fingerprints = {}
        for policy in ("view", "folded", "full"):
            config.write_text(f'context_policy = "{policy}"\n' + provider, encoding="utf-8")
            for label, argv, stdin in (
                ("bare", ["sample question"], b""),
                ("pipe", ["retrieve fixture"], b"first\nfixture data\nthird\n"),
                ("file", ["--file", "sample.txt", "retrieve fixture"], b""),
            ):
                _, _, _, requests = ask(["--log", *argv], stdin, backend)
                fingerprints[f"{policy}/{label}"] = [
                    (path, hashlib.sha256(body).hexdigest()) for path, body in requests
                ]
        log_events = []
        for directory in (root / "logs").iterdir():
            events = [json.loads(line) for line in (directory / "events.jsonl").read_text(encoding="utf-8").splitlines()]
            log_events.append([event["kind"] for event in events])
        assert len(log_events) == 9 and all(events[-1] == "session_end" for events in log_events)
        return dict(mode=args.mode, samples=args.samples, first_embedded_launch_ms=samples["bare"][0][:2],
                    daemon_idle_before_kib=idle_before,
                    daemon_idle_after_kib=memory_kib(daemon) if daemon else None,
                    latency_ms={label: dict(to_provider=percentile([row[0] for row in data]),
                                            to_exit=percentile([row[1] for row in data]))
                                for label, data in samples.items()},
                    memory_kib={label: [
                        dict(client=frame[0], daemon=frame[1] if len(frame) > 1 else None,
                             combined_working=sum(process[0] for process in frame))
                        for frame in [max((frame for row in data for frame in row[2]),
                                          key=lambda frame: sum(item[0] for item in frame))]
                    ][0] for label, data in samples.items()},
                    provider=fingerprints, log_events=sorted(log_events))
    finally:
        if daemon:
            stop(daemon)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("gev", type=lambda path: str(Path(path).resolve()))
    parser.add_argument("--samples", type=int, default=30)
    parser.add_argument("--mode", choices=("embedded", "cold", "warm"), default="embedded")
    args = parser.parse_args()
    root = Path(tempfile.gettempdir()) / f"gev-measure-{uuid.uuid4().hex}"
    root.mkdir()
    with http.server.HTTPServer(("127.0.0.1", 0), Provider) as server:
        server.requests = []
        server.memory = []
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            print(json.dumps(measure(args, server, root), indent=2))
        finally:
            server.shutdown()
            worker.join()
            shutil.rmtree(root)


if __name__ == "__main__":
    main()
