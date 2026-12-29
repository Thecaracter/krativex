#!/usr/bin/env python3
"""Mock upstream OpenAI-compatible server untuk uji routing Krativex di CI.

Menerima POST /v1/chat/completions, mencatat model + header Authorization yang
diterima router9 ke file JSONL, lalu membalas jawaban chat.completion palsu yang
memuat model yang diminta. Tanpa dependensi eksternal (stdlib saja).
"""
import argparse
import json
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    log_path = None

    def _send_json(self, status, payload):
        body = json.dumps(payload).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        if self.path.rstrip("/") in ("/health", "/v1/models"):
            if self.path.rstrip("/") == "/health":
                self._send_json(200, {"ok": True})
            else:
                self._send_json(200, {"object": "list", "data": [{"id": "mock-model", "object": "model"}]})
            return
        self._send_json(404, {"error": "not found"})

    def do_POST(self):
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length > 0 else b"{}"
        try:
            payload = json.loads(raw.decode("utf-8"))
        except Exception:
            payload = {}

        path = self.path.split("?")[0]
        model = payload.get("model") if isinstance(payload, dict) else None
        entry = {
            "path": path,
            "model": model,
            "authorization": self.headers.get("Authorization", ""),
            "content_type": self.headers.get("Content-Type", ""),
            "message_count": len(payload.get("messages") or []) if isinstance(payload, dict) else 0,
        }
        if Handler.log_path:
            with open(Handler.log_path, "a", encoding="utf-8") as fh:
                fh.write(json.dumps(entry) + "\n")

        if path.endswith("/chat/completions"):
            self._send_json(
                200,
                {
                    "id": "chatcmpl-mock",
                    "object": "chat.completion",
                    "created": int(time.time()),
                    "model": model or "mock-model",
                    "choices": [
                        {
                            "index": 0,
                            "message": {
                                "role": "assistant",
                                "content": "mock-ok: %s" % (model or "mock-model"),
                            },
                            "finish_reason": "stop",
                        }
                    ],
                    "usage": {"prompt_tokens": 4, "completion_tokens": 3, "total_tokens": 7},
                },
            )
            return
        self._send_json(404, {"error": "not found"})

    def log_message(self, fmt, *args):
        sys.stderr.write("[mock-upstream] %s - %s\n" % (self.address_string(), fmt % args))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=20999)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--log", default="mock-requests.jsonl")
    args = parser.parse_args()
    Handler.log_path = args.log
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    sys.stderr.write("[mock-upstream] listening on http://%s:%d\n" % (args.host, args.port))
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
