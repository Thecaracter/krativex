#!/usr/bin/env python3
"""Mock OpenCode Console untuk uji OAuth device-code (RFC 8628) Krativex di CI.

Meniru endpoint asli yang dipanggil `open-sse/providers/registry/opencode-*.js`
+ `src/lib/oauth/providers/opencode-console.js` (upstream decolua/9router):

  POST /auth/device/code   -> device_code + user_code + verification_uri (relatif)
  POST /auth/device/token  -> pending -> slow_down -> access/refresh token (rotasi)
                              grant_type=refresh_token -> rotasi token baru
  GET  /api/user           -> identitas email pemilik token
  GET  /api/orgs           -> daftar org (pemilihan orgId/orgName upstream)

Hanya stdlib. Semua request dicatat ke file JSONL (`--log`) supaya CI bisa
memverifikasi header/body yang benar-benar dikirim gateway.
"""
import argparse
import json
import sys
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs

DEVICE_GRANT = "urn:ietf:params:oauth:grant-type:device_code"
DEFAULT_EMAIL = "oauth-ci@example.test"
ORGS = [
    {"id": "org-z", "name": "Zeta"},
    {"id": "org-b", "name": "Alpha"},
    {"id": "org-c", "name": "Alpha"},
]
SPECIAL_DEVICE_CODES = {
    "dev-expired": (400, {"error": "expired_token", "error_description": "The device code has expired"}),
    "dev-denied": (400, {"error": "access_denied", "error_description": "User denied access"}),
}


class State:
    def __init__(self):
        self.lock = threading.Lock()
        self.next_device = 1
        self.pending_next_email = None
        self.devices = {}
        self.access_tokens = {}
        self.refresh_tokens = {}
        self.refresh_round = {}
        self.nous_device_counter = 1
        self.nous_devices = {}
        self.nous_access_tokens = {}
        self.nous_refresh_tokens = {}
        self.nous_refresh_round = {}

    def issue_nous_device(self):
        with self.lock:
            idx = self.nous_device_counter
            self.nous_device_counter += 1
            device = "nous-dev-%d" % idx
            self.nous_devices[device] = {"polls": 0, "index": idx}
            return {
                "device_code": device,
                "user_code": "NOUS-%04d" % idx,
                "verification_uri": "https://portal.nousresearch.com/device",
                "expires_in": 900,
                "interval": 1,
            }

    def poll_nous(self, device_code):
        with self.lock:
            device = self.nous_devices.get(device_code)
            if not device:
                return 400, {"error": "invalid_grant", "error_description": "unknown device code"}
            device["polls"] += 1
            if device["polls"] == 1:
                return 200, {"error": "authorization_pending", "error_description": "Waiting for Nous authorization"}
            idx = device["index"]
            access = "nous-access-%d" % idx
            refresh = "nous-refresh-%d" % idx
            self.nous_access_tokens[access] = idx
            self.nous_refresh_tokens[refresh] = idx
            return 200, {
                "access_token": access,
                "refresh_token": refresh,
                "expires_in": 3600,
                "scope": "inference:invoke inference:mint_agent_key",
            }

    def refresh_nous(self, refresh_token):
        with self.lock:
            idx = self.nous_refresh_tokens.get(refresh_token)
            if not idx:
                return 400, {"error": "invalid_grant", "error_description": "refresh token rejected"}
            round_no = self.nous_refresh_round.get(idx, 0) + 1
            self.nous_refresh_round[idx] = round_no
            access = "nous-access-%d-r%d" % (idx, round_no)
            refresh = "nous-refresh-%d-r%d" % (idx, round_no)
            self.nous_access_tokens[access] = idx
            self.nous_refresh_tokens[refresh] = idx
            return 200, {"access_token": access, "refresh_token": refresh, "expires_in": 3600}

    def issue_device(self):
        with self.lock:
            idx = self.next_device
            self.next_device += 1
            email = self.pending_next_email or DEFAULT_EMAIL
            self.pending_next_email = None
            code = "dev-%d" % idx
            self.devices[code] = {"index": idx, "polls": 0, "email": email, "issued": False}
            return {
                "device_code": code,
                "user_code": "ABCD-1234",
                "verification_uri": "/console/device",
                "verification_uri_complete": "/console/device?code=ABCD-1234",
                "expires_in": 3600,
                "interval": 1,
            }

    def _mint_tokens(self, idx, email):
        access = "atoken-%d" % idx
        refresh = "rtoken-%d" % idx
        self.access_tokens[access] = {"index": idx, "email": email}
        self.refresh_tokens[refresh] = {"index": idx, "email": email}
        return access, refresh

    def poll_device(self, device_code):
        special = SPECIAL_DEVICE_CODES.get(device_code)
        if special:
            return special[0], special[1]
        with self.lock:
            device = self.devices.get(device_code)
            if not device or device["issued"]:
                return 400, {"error": "invalid_grant", "error_description": "Device code already used or unknown"}
            device["polls"] += 1
            if device["polls"] == 1:
                return 400, {"error": "authorization_pending", "error_description": "Waiting for the user to authorize"}
            if device["polls"] == 2:
                return 400, {"error": "slow_down", "error_description": "Polling too fast"}
            device["issued"] = True
            access, refresh = self._mint_tokens(device["index"], device["email"])
            return 200, {
                "access_token": access,
                "refresh_token": refresh,
                "expires_in": 3600,
                "org_id": "org-b",
                "token_type": "Bearer",
            }

    def refresh(self, refresh_token):
        with self.lock:
            entry = self.refresh_tokens.get(refresh_token)
            if not entry:
                return 400, {"error": "invalid_grant", "error_description": "refresh token rejected"}
            del self.refresh_tokens[refresh_token]
            idx = entry["index"]
            email = entry["email"]
            round_no = self.refresh_round.get(idx, 0) + 1
            self.refresh_round[idx] = round_no
            access = "atoken-%d-r%d" % (idx, round_no)
            new_refresh = "rtoken-%d-r%d" % (idx, round_no)
            self.access_tokens[access] = {"index": idx, "email": email}
            self.refresh_tokens[new_refresh] = {"index": idx, "email": email}
            return 200, {
                "access_token": access,
                "refresh_token": new_refresh,
                "expires_in": 3600,
                "org_id": "org-b",
            }

    def identity(self, authorization):
        prefix = "Bearer "
        if not authorization.startswith(prefix):
            return None
        token = authorization[len(prefix):]
        with self.lock:
            return self.access_tokens.get(token)

    def set_next_email(self, email):
        with self.lock:
            self.pending_next_email = email or None


class Handler(BaseHTTPRequestHandler):
    state = None
    log_path = None
    log_lock = threading.Lock()

    def _send_json(self, status, payload):
        body = json.dumps(payload).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def _read_body(self):
        length = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(length) if length > 0 else b""

    def _read_json(self):
        raw = self._read_body()
        try:
            return json.loads(raw.decode("utf-8"))
        except Exception:
            return None

    def _record(self, path, payload):
        entry = {
            "path": path,
            "method": self.command,
            "x_nous_refresh_token": self.headers.get("x-nous-refresh-token", ""),
            "user_agent": self.headers.get("User-Agent", ""),
            "accept": self.headers.get("Accept", ""),
            "content_type": self.headers.get("Content-Type", ""),
            "authorization": self.headers.get("Authorization", ""),
            "payload": payload if isinstance(payload, dict) else None,
        }
        if Handler.log_path:
            with Handler.log_lock:
                with open(Handler.log_path, "a", encoding="utf-8") as fh:
                    fh.write(json.dumps(entry) + "\n")

    def do_GET(self):
        path = self.path.split("?")[0]
        if path == "/health":
            self._send_json(200, {"ok": True})
            return
        if path in ("/api/user", "/api/orgs"):
            ident = Handler.state.identity(self.headers.get("Authorization", ""))
            self._record(path, None)
            if not ident:
                self._send_json(401, {"error": "unauthorized"})
                return
            if path == "/api/user":
                self._send_json(200, {"id": "usr-%d" % ident["index"], "email": ident["email"]})
            else:
                self._send_json(200, ORGS)
            return
        self._send_json(404, {"error": "not found"})

    def do_POST(self):
        path = self.path.split("?")[0]
        raw = self._read_body()
        content_type = self.headers.get("Content-Type", "")
        try:
            payload = json.loads(raw.decode("utf-8"))
        except Exception:
            payload = None
        if "application/x-www-form-urlencoded" in content_type:
            payload = {key: values[0] for key, values in parse_qs(raw.decode("utf-8", "replace")).items()}
        logged_payload = payload if isinstance(payload, dict) else {"raw": raw.decode("utf-8", "replace")}
        self._record(path, logged_payload)
        if path == "/api/oauth/device/code":
            if self.headers.get("Content-Type", "").split(";")[0] != "application/x-www-form-urlencoded":
                self._send_json(400, {"error": "invalid_request"})
                return
            form = {key: values[0] for key, values in parse_qs(raw.decode("utf-8", "replace")).items()}
            if form.get("client_id") != "hermes-cli" or "inference:invoke" not in form.get("scope", ""):
                self._send_json(400, {"error": "invalid_client", "error_description": "Nous client/scope invalid"})
                return
            self._send_json(200, Handler.state.issue_nous_device())
            return
        if path == "/api/oauth/token":
            if self.headers.get("Content-Type", "").split(";")[0] != "application/x-www-form-urlencoded":
                self._send_json(400, {"error": "invalid_request"})
                return
            form = {key: values[0] for key, values in parse_qs(raw.decode("utf-8", "replace")).items()}
            if form.get("grant_type") == "refresh_token":
                if self.headers.get("x-nous-refresh-token") != form.get("refresh_token"):
                    self._send_json(400, {"error": "invalid_request"})
                    return
                status, response = Handler.state.refresh_nous(form.get("refresh_token") or "")
                self._send_json(status, response)
                return
            if form.get("grant_type") == DEVICE_GRANT:
                status, response = Handler.state.poll_nous(form.get("device_code") or "")
                self._send_json(status, response)
                return
            self._send_json(400, {"error": "unsupported_grant_type"})
            return
        if path == "/api/oauth/agent-key":
            if payload != {"min_ttl_seconds": 7200}:
                self._send_json(400, {"error": "invalid_request"})
                return
            authorization = self.headers.get("Authorization", "")
            if not authorization.startswith("Bearer "):
                self._send_json(401, {"error": "unauthorized"})
                return
            access_token = authorization[len("Bearer "):]
            if access_token not in Handler.state.nous_access_tokens:
                self._send_json(401, {"error": "unauthorized"})
                return
            idx = Handler.state.nous_access_tokens[access_token]
            round_no = Handler.state.nous_refresh_round.get(idx, 0)
            self._send_json(200, {
                "api_key": "nous-agent-secret-%d" % idx if round_no == 0 else "nous-agent-secret-%d-r%d" % (idx, round_no),
                "key_id": "nous-key-%d" % idx,
                "expires_at": "2099-01-01T00:00:00.000Z"
            })
            return
        if path == "/auth/device/code":
            body = payload if isinstance(payload, dict) else {}
            ua = self.headers.get("User-Agent", "")
            if body.get("client_id") != "opencode-cli" or body.get("supports_org_scope") is not True or not ua.startswith("opencode/"):
                self._send_json(400, {"error": "invalid_client", "error_description": "client_id/supports_org_scope/User-Agent salah"})
                return
            self._send_json(200, Handler.state.issue_device())
            return
        if path == "/auth/device/token":
            body = payload if isinstance(payload, dict) else {}
            if body.get("client_id") != "opencode-cli":
                self._send_json(400, {"error": "invalid_client", "error_description": "client_id salah"})
                return
            if body.get("grant_type") == "refresh_token":
                status, response = Handler.state.refresh(body.get("refresh_token") or "")
                self._send_json(status, response)
                return
            if body.get("grant_type") == DEVICE_GRANT:
                status, response = Handler.state.poll_device(body.get("device_code") or "")
                self._send_json(status, response)
                return
            self._send_json(400, {"error": "unsupported_grant_type", "error_description": "grant_type tidak dikenal"})
            return
        if path == "/__control":
            body = payload if isinstance(payload, dict) else {}
            if "next_email" in body:
                Handler.state.set_next_email(body.get("next_email"))
            self._send_json(200, {"ok": True})
            return
        self._send_json(404, {"error": "not found"})

    def log_message(self, fmt, *args):
        sys.stderr.write("[mock-opencode] %s - %s\n" % (self.address_string(), fmt % args))


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=20998)
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--log", default="mock-opencode-requests.jsonl")
    args = parser.parse_args()
    Handler.state = State()
    Handler.log_path = args.log
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    sys.stderr.write("[mock-opencode] listening on http://%s:%d\n" % (args.host, args.port))
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass
    finally:
        server.server_close()


if __name__ == "__main__":
    main()
