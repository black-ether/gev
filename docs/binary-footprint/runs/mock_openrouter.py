#!/usr/bin/env python3
"""Minimal local mock of the OpenRouter chat-completions SSE endpoint.
Listens on 127.0.0.1:8765, accepts POST /chat/completions, and streams
a canned answer in SSE `data:` chunks followed by a usage object and
[DONE]. Records the request body it received to a file for inspection.
Usage: mock_openrouter.py <port> <request_log_path>
"""
import json, sys
from http.server import BaseHTTPRequestHandler, HTTPServer

PORT = int(sys.argv[1])
LOG = sys.argv[2]

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def do_POST(self):
        n = int(self.headers.get("Content-Length", "0"))
        body = self.rfile.read(n)
        with open(LOG, "wb") as f:
            f.write(body)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Cache-Control", "no-cache")
        self.end_headers()
        chunks = [
            {"choices": [{"delta": {"content": "The answer is "}}]},
            {"choices": [{"delta": {"content": "42."}}]},
            {"usage": {"prompt_tokens": 18, "completion_tokens": 5}},
        ]
        for c in chunks:
            self.wfile.write(("data: " + json.dumps(c) + "\n\n").encode())
            self.wfile.flush()
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()
    def do_GET(self):
        self.send_response(404)
        self.end_headers()

HTTPServer(("127.0.0.1", PORT), H).serve_forever()
