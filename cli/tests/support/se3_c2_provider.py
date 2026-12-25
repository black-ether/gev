"""Loopback SSE provider for manual testing of the production embedded CLI."""

import argparse
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import time


def proposal(command):
    return {
        "delta": {"tool_calls": [{
            "index": 0, "id": "call_fixture", "type": "function",
            "function": {"name": "shell", "arguments": json.dumps({"command": command})},
        }]},
        "finish_reason": "tool_calls",
    }


def serve(mode, port):
    class Provider(BaseHTTPRequestHandler):
        def do_POST(self):
            length = int(self.headers["Content-Length"])
            body = self.rfile.read(length)
            if len(body) != length:
                self.server.dropped += 1
                return
            request = json.loads(body)
            self.server.requests.append(request)
            ordinal = len(self.server.requests)
            print(f"request {ordinal} {self.path}", flush=True)
            if ordinal > 1:
                last = request["messages"][-1]["content"]
                print(f"follow-up {last!r}", flush=True)
            if (mode == "hold" and ordinal == 1) or (mode == "follow-up" and ordinal == 2):
                time.sleep(30)
            if ordinal == 1 and mode in ("run", "follow-up"):
                choice = proposal("echo ran >> execution-marker; echo c2-native-output; exit 7")
            elif ordinal == 1 and mode == "retire":
                choice = proposal("echo started >> execution-marker; sleep 30; echo escaped >> execution-marker")
            else:
                choice = {"delta": {"content": "C2 fixture final answer."}, "finish_reason": "stop"}
            event = json.dumps({"choices": [choice]})
            payload = f"data: {event}\n\ndata: [DONE]\n\n".encode()
            try:
                self.send_response(200)
                self.send_header("Content-Type", "text/event-stream")
                self.send_header("Content-Length", str(len(payload)))
                self.end_headers()
                self.wfile.write(payload)
                self.wfile.flush()
            except OSError:
                self.server.dropped += 1
                print("response connection closed", flush=True)

    server = HTTPServer(("127.0.0.1", port), Provider)
    server.requests = []
    server.dropped = 0
    return server


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("run", "plain", "hold", "retire", "follow-up"), default="run")
    parser.add_argument("--port", type=int, default=8765)
    args = parser.parse_args()
    with serve(args.mode, args.port) as server:
        print(f"listening on http://127.0.0.1:{server.server_port}/v1", flush=True)
        server.serve_forever()
