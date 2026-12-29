#!/usr/bin/env bash
# Uji end-to-end OAuth device-code OpenCode (opencode-go / opencode-zen) di CI.
# Dijalankan oleh job `oauth-device-code-test` di .github/workflows/android.yml.
set -euo pipefail

ROOT="${GITHUB_WORKSPACE:-$(pwd)}/oauth-evidence"
BIN="src-tauri/target/debug/9router"
if [ ! -x "$BIN" ]; then
  echo "binari 9router tidak ditemukan: $BIN"
  exit 1
fi
rm -rf "$ROOT"
mkdir -p "$ROOT/data"
export DATA_DIR="$ROOT/data"
export INITIAL_PASSWORD="krativex-ci-admin-pass"
export KROUTER_OPENCODE_CONSOLE_SERVER="http://127.0.0.1:20998"
export KROUTER_OPENCODE_GO_BASE_URL="http://127.0.0.1:20999/v1"
export KROUTER_OPENCODE_ZEN_BASE_URL="http://127.0.0.1:20999/v1"

python3 scripts/mock-openai-upstream.py --port 20999 --log "$ROOT/mock-chat-requests.jsonl" > "$ROOT/mock-chat.log" 2>&1 &
MOCK_CHAT_PID=$!
python3 scripts/mock-opencode-console.py --port 20998 --log "$ROOT/mock-opencode-requests.jsonl" > "$ROOT/mock-opencode.log" 2>&1 &
MOCK_OC_PID=$!
"$BIN" start --host 127.0.0.1 --port 20128 > "$ROOT/router9.log" 2>&1 &
GW_PID=$!
cleanup() {
  rc=$?
  trap - EXIT
  kill "$GW_PID" "$MOCK_CHAT_PID" "$MOCK_OC_PID" 2>/dev/null || true
  wait "$GW_PID" 2>/dev/null || true
  wait "$MOCK_CHAT_PID" 2>/dev/null || true
  wait "$MOCK_OC_PID" 2>/dev/null || true
  if [ "$rc" -ne 0 ]; then
    echo "=== router9.log ==="; cat "$ROOT/router9.log" || true
    echo "=== mock-opencode.log ==="; cat "$ROOT/mock-opencode.log" || true
    echo "=== mock-chat.log ==="; cat "$ROOT/mock-chat.log" || true
  fi
  exit $rc
}
trap cleanup EXIT

for url in http://127.0.0.1:20128/api/health http://127.0.0.1:20998/health http://127.0.0.1:20999/health; do
  ok=""
  for i in $(seq 1 60); do
    if curl -fsS "$url" -o /dev/null 2>/dev/null; then ok=1; break; fi
    sleep 0.5
  done
  if [ "$ok" != "1" ]; then echo "server tidak siap: $url"; cat "$ROOT/router9.log" || true; exit 1; fi
done

curl -fsS -c "$ROOT/cookies.txt" -H "Content-Type: application/json" \
  -d '{"password":"krativex-ci-admin-pass"}' \
  http://127.0.0.1:20128/api/auth/login -o "$ROOT/login.json"

api() {
  local method="$1" path="$2" out="$3" data="${4:-}"
  local status_file="$ROOT/${out%.json}.status"
  if [ -n "$data" ]; then
    curl -sS -b "$ROOT/cookies.txt" -o "$ROOT/$out" -w "%{http_code}" -X "$method" \
      -H "Content-Type: application/json" -d "$data" "http://127.0.0.1:20128$path" > "$status_file"
  else
    curl -sS -b "$ROOT/cookies.txt" -o "$ROOT/$out" -w "%{http_code}" -X "$method" \
      "http://127.0.0.1:20128$path" > "$status_file"
  fi
  echo "$method $path -> HTTP $(cat "$status_file")"
}

chat() {
  curl -sS -o "$ROOT/$2.json" -w "%{http_code}" \
    -H "Content-Type: application/json" \
    -d "{\"model\":\"$1\",\"messages\":[{\"role\":\"user\",\"content\":\"halo\"}],\"stream\":false}" \
    http://127.0.0.1:20128/v1/chat/completions > "$ROOT/$2.status"
  echo "POST /v1/chat/completions model=$1 -> HTTP $(cat "$ROOT/$2.status")"
}

json_get() {
  python3 - "$1" "$2" <<'PY'
import json, sys
data = json.load(open(sys.argv[1], encoding="utf-8"))
value = data
for part in sys.argv[2].split("."):
    if part == "":
        continue
    if isinstance(value, list):
        value = value[int(part)]
    else:
        value = value[part]
print("" if value is None else value)
PY
}

poll_body() {
  python3 - "$1" "${2:-}" <<'PY'
import json, sys
body = {"deviceCode": sys.argv[1]}
if sys.argv[2]:
    body["reconnectConnectionId"] = sys.argv[2]
print(json.dumps(body))
PY
}

db_set_expires() {
  python3 - "$ROOT/data/db.sqlite" "$1" "$2" "${3:-}" <<'PY'
import json, sqlite3, sys
db, conn_id, expires_at, refresh_override = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
con = sqlite3.connect(db, timeout=10)
row = con.execute("SELECT data FROM providerConnections WHERE id = ?", (conn_id,)).fetchone()
data = json.loads(row[0])
data["expiresAt"] = expires_at
if refresh_override:
    data["refreshToken"] = refresh_override
con.execute("UPDATE providerConnections SET data = ? WHERE id = ?", (json.dumps(data), conn_id))
con.commit()
con.close()
PY
}

db_restore_tokens() {
  python3 - "$ROOT/data/db.sqlite" "$1" "$2" "$3" <<'PY'
import json, sqlite3, sys
db, conn_id, access, refresh = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
con = sqlite3.connect(db, timeout=10)
row = con.execute("SELECT data FROM providerConnections WHERE id = ?", (conn_id,)).fetchone()
data = json.loads(row[0])
data["accessToken"] = access
data["refreshToken"] = refresh
data["expiresAt"] = "2099-01-01T00:00:00.000Z"
con.execute("UPDATE providerConnections SET data = ? WHERE id = ?", (json.dumps(data), conn_id))
con.commit()
con.close()
PY
}

# 1) Device-code opencode-go -> pending -> slow_down -> token sukses
api GET /api/oauth/opencode-go/device-code dc-go.json
DEV1=$(json_get "$ROOT/dc-go.json" "device_code")
api POST /api/oauth/opencode-go/poll poll-go-1.json "$(poll_body "$DEV1")"
api POST /api/oauth/opencode-go/poll poll-go-2.json "$(poll_body "$DEV1")"
api POST /api/oauth/opencode-go/poll poll-go-3.json "$(poll_body "$DEV1")"
CONN_GO=$(json_get "$ROOT/poll-go-3.json" "connection.id")
api GET /api/providers providers-go-1.json

# 2) Chat lewat token OAuth (belum refresh -> Bearer atoken-1)
chat "opencode-go/deepseek-flash" chat-go-1

# 3) Paksa expiresAt lewat di DB -> chat memicu refresh token (rotasi)
db_set_expires "$CONN_GO" "2020-01-01T00:00:00.000Z"
chat "opencode-go/deepseek-flash" chat-go-2
api GET /api/providers providers-go-2.json

# 4) Refresh ditolak (invalid_grant) -> chat 502 dengan pesan jelas
db_set_expires "$CONN_GO" "2020-01-01T00:00:00.000Z" "rtoken-invalid-junk"
chat "opencode-go/deepseek-flash" chat-go-refresh-rejected
db_restore_tokens "$CONN_GO" "atoken-1-r1" "rtoken-1-r1"

# 5) Dedupe by email: login kedua tanpa reconnect -> connection yang sama
api GET /api/oauth/opencode-go/device-code dc-go-2.json
DEV2=$(json_get "$ROOT/dc-go-2.json" "device_code")
api POST /api/oauth/opencode-go/poll poll-go-dedupe-1.json "$(poll_body "$DEV2")"
api POST /api/oauth/opencode-go/poll poll-go-dedupe-2.json "$(poll_body "$DEV2")"
api POST /api/oauth/opencode-go/poll poll-go-dedupe-3.json "$(poll_body "$DEV2")"
CONN_GO_DEDUPE=$(json_get "$ROOT/poll-go-dedupe-3.json" "connection.id")
api GET /api/providers providers-go-3.json

# 6) Reconnect eksplisit ke connection yang sama (id/name/priority tetap)
api GET /api/oauth/opencode-go/device-code dc-go-3.json
DEV3=$(json_get "$ROOT/dc-go-3.json" "device_code")
api POST /api/oauth/opencode-go/poll poll-go-reconnect-1.json "$(poll_body "$DEV3")"
api POST /api/oauth/opencode-go/poll poll-go-reconnect-2.json "$(poll_body "$DEV3")"
api POST /api/oauth/opencode-go/poll poll-go-reconnect-3.json "$(poll_body "$DEV3" "$CONN_GO")"
CONN_GO_RECONNECT=$(json_get "$ROOT/poll-go-reconnect-3.json" "connection.id")
api GET /api/providers providers-go-4.json

# 7) Akun kedua (email beda) -> connection baru, priority 2
curl -fsS -H "Content-Type: application/json" -d '{"next_email":"second@example.test"}' \
  http://127.0.0.1:20998/__control -o "$ROOT/control-email.json"
api GET /api/oauth/opencode-go/device-code dc-go-4.json
DEV4=$(json_get "$ROOT/dc-go-4.json" "device_code")
api POST /api/oauth/opencode-go/poll poll-go-second-1.json "$(poll_body "$DEV4")"
api POST /api/oauth/opencode-go/poll poll-go-second-2.json "$(poll_body "$DEV4")"
api POST /api/oauth/opencode-go/poll poll-go-second-3.json "$(poll_body "$DEV4")"
CONN_GO_SECOND=$(json_get "$ROOT/poll-go-second-3.json" "connection.id")
api GET /api/providers providers-go-5.json

# 8) opencode-zen (flow console yang sama) + chat lewat token zen
api GET /api/oauth/opencode-zen/device-code dc-zen.json
DEV5=$(json_get "$ROOT/dc-zen.json" "device_code")
api POST /api/oauth/opencode-zen/poll poll-zen-1.json "$(poll_body "$DEV5")"
api POST /api/oauth/opencode-zen/poll poll-zen-2.json "$(poll_body "$DEV5")"
api POST /api/oauth/opencode-zen/poll poll-zen-3.json "$(poll_body "$DEV5")"
CONN_ZEN=$(json_get "$ROOT/poll-zen-3.json" "connection.id")
api GET /api/providers providers-zen.json
chat "opencode-zen/claude-sonnet-5" chat-zen-1

# 9) Reconnect mismatch: connection opencode-go dipakai untuk opencode-zen -> 404
api GET /api/oauth/opencode-zen/device-code dc-zen-mismatch.json
DEV6=$(json_get "$ROOT/dc-zen-mismatch.json" "device_code")
api POST /api/oauth/opencode-zen/poll poll-zen-mismatch-1.json "$(poll_body "$DEV6")"
api POST /api/oauth/opencode-zen/poll poll-zen-mismatch-2.json "$(poll_body "$DEV6")"
api POST /api/oauth/opencode-zen/poll poll-zen-mismatch-3.json "$(poll_body "$DEV6" "$CONN_GO")"

# 10) Negatif: validasi input, provider belum di-port, device code kedaluwarsa/ditolak
api POST /api/oauth/opencode-go/poll poll-missing-device.json '{}'
api POST /api/oauth/opencode-go/poll poll-bad-json.json 'not-json'
api POST /api/oauth/opencode-go/poll poll-expired.json '{"deviceCode":"dev-expired"}'
api POST /api/oauth/opencode-go/poll poll-denied.json '{"deviceCode":"dev-denied"}'
api GET /api/oauth/claude/device-code dc-claude.json
api GET /api/oauth/kimi/device-code dc-kimi.json
api GET /api/oauth/does-not-exist/device-code dc-unknown.json
api POST /api/oauth/claude/poll poll-claude.json '{"deviceCode":"x"}'
api POST /api/oauth/kimi/poll poll-kimi.json '{"deviceCode":"x"}'

# 11) Verifikasi semua bukti (mock + DB + API)
python3 - "$ROOT" <<'PY'
import json
import re
import sqlite3
import sys
from pathlib import Path

root = Path(sys.argv[1])


def status(name):
    return int((root / (name + ".status")).read_text().strip())


def text(name):
    return (root / (name + ".json")).read_text(encoding="utf-8")


def js(name):
    return json.loads(text(name))


# --- device-code response opencode-go & opencode-zen ---
dc = js("dc-go")
assert status("dc-go") == 200, (status("dc-go"), dc)
assert dc["device_code"] == "dev-1" and dc["user_code"] == "ABCD-1234", dc
assert dc["verification_uri"] == "http://127.0.0.1:20998/console/device", dc
assert dc["verification_uri_complete"] == "http://127.0.0.1:20998/console/device?code=ABCD-1234", dc
assert dc["expires_in"] == 3600 and dc["interval"] == 1, dc
verifier = dc.get("codeVerifier")
assert isinstance(verifier, str) and re.fullmatch(r"[A-Za-z0-9_-]{43}", verifier), dc
dc_zen = js("dc-zen")
assert status("dc-zen") == 200 and dc_zen["device_code"] == "dev-5", dc_zen
assert dc_zen["verification_uri"] == "http://127.0.0.1:20998/console/device", dc_zen
assert isinstance(dc_zen.get("codeVerifier"), str) and len(dc_zen["codeVerifier"]) == 43, dc_zen

# --- poll pending / slow_down / sukses ---
p1 = js("poll-go-1")
assert status("poll-go-1") == 200, p1
assert p1["success"] is False and p1["error"] == "authorization_pending" and p1["pending"] is True, p1
assert p1["errorDescription"] == "Waiting for the user to authorize", p1
p2 = js("poll-go-2")
assert status("poll-go-2") == 200 and p2["success"] is False and p2["error"] == "slow_down" and p2["pending"] is True, p2
assert p2["errorDescription"] == "Polling too fast", p2
p3 = js("poll-go-3")
assert status("poll-go-3") == 200 and p3["success"] is True, p3
assert p3["connection"]["provider"] == "opencode-go" and p3["connection"]["id"], p3
conn_go = p3["connection"]["id"]
assert status("poll-go-dedupe-3") == 200 and js("poll-go-dedupe-3")["connection"]["id"] == conn_go
assert status("poll-go-reconnect-3") == 200 and js("poll-go-reconnect-3")["connection"]["id"] == conn_go
second_id = js("poll-go-second-3")["connection"]["id"]
assert second_id and second_id != conn_go
zen_id = js("poll-zen-3")["connection"]["id"]
assert status("poll-zen-3") == 200 and js("poll-zen-3")["connection"]["provider"] == "opencode-zen" and zen_id != conn_go

# --- /api/providers: koneksi tersimpan, metadata OAuth, tanpa bocor secret ---
conns1 = js("providers-go-1")["connections"]
go1 = [c for c in conns1 if c.get("provider") == "opencode-go"]
assert len(go1) == 1, conns1
c = go1[0]
assert c["id"] == conn_go and c["authType"] == "oauth" and c["isActive"] is True, c
assert c["name"] == "oauth-ci@example.test" and c["email"] == "oauth-ci@example.test", c
assert c["priority"] == 1 and c["hasOAuthToken"] is True and c["hasApiKey"] is False, c
assert c["providerSpecificData"] == {
    "authMethod": "oauth",
    "server": "http://127.0.0.1:20998",
    "accountId": "usr-1",
    "orgId": "org-b",
    "orgName": "Alpha",
}, c

conns2 = [c for c in js("providers-go-2")["connections"] if c.get("provider") == "opencode-go"]
assert len(conns2) == 1 and conns2[0]["id"] == conn_go, conns2
assert conns2[0]["providerSpecificData"]["accountId"] == "usr-1", conns2

conns3 = [c for c in js("providers-go-3")["connections"] if c.get("provider") == "opencode-go"]
assert len(conns3) == 1 and conns3[0]["id"] == conn_go, conns3
assert conns3[0]["providerSpecificData"]["accountId"] == "usr-2", conns3

conns4 = [c for c in js("providers-go-4")["connections"] if c.get("provider") == "opencode-go"]
assert len(conns4) == 1 and conns4[0]["id"] == conn_go, conns4
assert conns4[0]["name"] == "oauth-ci@example.test" and conns4[0]["priority"] == 1, conns4
assert conns4[0]["providerSpecificData"]["accountId"] == "usr-3", conns4

conns5 = [c for c in js("providers-go-5")["connections"] if c.get("provider") == "opencode-go"]
assert len(conns5) == 2, conns5
second = [c for c in conns5 if c["id"] == second_id][0]
assert second["name"] == "second@example.test" and second["email"] == "second@example.test", second
assert second["priority"] == 2 and second["hasOAuthToken"] is True, second
assert second["providerSpecificData"]["accountId"] == "usr-4", second

zen_conns = [c for c in js("providers-zen")["connections"] if c.get("provider") == "opencode-zen"]
assert len(zen_conns) == 1 and zen_conns[0]["id"] == zen_id, zen_conns
zc = zen_conns[0]
assert zc["authType"] == "oauth" and zc["priority"] == 1 and zc["hasOAuthToken"] is True, zc
assert zc["providerSpecificData"] == {
    "authMethod": "oauth",
    "server": "http://127.0.0.1:20998",
    "accountId": "usr-5",
    "orgId": "org-b",
    "orgName": "Alpha",
}, zc

for name in ("providers-go-1", "providers-go-2", "providers-go-3", "providers-go-4", "providers-go-5", "providers-zen"):
    raw = text(name)
    for secret in ("atoken-", "rtoken-", "invalid-junk"):
        assert secret not in raw, (name, secret)
    assert '"accessToken"' not in raw and '"refreshToken"' not in raw, name

# --- /v1/chat/completions lewat koneksi OAuth ---
for name, expected in (("chat-go-1", "mock-ok: deepseek-flash"), ("chat-go-2", "mock-ok: deepseek-flash"), ("chat-zen-1", "mock-ok: claude-sonnet-5")):
    assert status(name) == 200, (name, text(name))
    res = js(name)
    assert res["choices"][0]["message"]["content"] == expected, res

rejected = text("chat-go-refresh-rejected")
assert status("chat-go-refresh-rejected") == 502, rejected
assert "oauth token refresh was rejected" in rejected.lower(), rejected

chat_log = [json.loads(line) for line in (root / "mock-chat-requests.jsonl").read_text(encoding="utf-8").splitlines() if line.strip()]
assert len(chat_log) == 3, chat_log
assert [h["authorization"] for h in chat_log] == ["Bearer atoken-1", "Bearer atoken-1-r1", "Bearer atoken-5"], chat_log
assert [h["model"] for h in chat_log] == ["deepseek-flash", "deepseek-flash", "claude-sonnet-5"], chat_log
assert all(h["path"] == "/v1/chat/completions" for h in chat_log), chat_log

# --- log mock OpenCode Console: request asli yang dikirim gateway ---
oc_log = [json.loads(line) for line in (root / "mock-opencode-requests.jsonl").read_text(encoding="utf-8").splitlines() if line.strip()]
dc_reqs = [e for e in oc_log if e["path"] == "/auth/device/code"]
assert len(dc_reqs) == 6, len(dc_reqs)
for e in dc_reqs:
    assert e["payload"] == {"client_id": "opencode-cli", "supports_org_scope": True}, e
    assert e["user_agent"].startswith("opencode/"), e
    assert e["content_type"].startswith("application/json"), e
    assert "application/json" in e["accept"], e
token_reqs = [e for e in oc_log if e["path"] == "/auth/device/token" and e["payload"].get("grant_type") == "urn:ietf:params:oauth:grant-type:device_code"]
assert len(token_reqs) == 20, len(token_reqs)  # 6 alur x 3 poll + expired + denied
for e in token_reqs:
    assert e["payload"]["client_id"] == "opencode-cli", e
    assert e["user_agent"].startswith("opencode/"), e
assert not any(e["payload"].get("device_code") == "x" for e in token_reqs), "poll provider belum di-port tidak boleh memanggil console"
refresh_reqs = [e for e in oc_log if e["path"] == "/auth/device/token" and e["payload"].get("grant_type") == "refresh_token"]
assert len(refresh_reqs) == 2, refresh_reqs
assert refresh_reqs[0]["payload"] == {"grant_type": "refresh_token", "refresh_token": "rtoken-1", "client_id": "opencode-cli"}, refresh_reqs[0]
assert refresh_reqs[1]["payload"]["refresh_token"] == "rtoken-invalid-junk", refresh_reqs[1]
for e in refresh_reqs:
    assert e["user_agent"].startswith("opencode/") and e["content_type"].startswith("application/json"), e
user_reqs = [e for e in oc_log if e["path"] == "/api/user"]
org_reqs = [e for e in oc_log if e["path"] == "/api/orgs"]
assert len(user_reqs) == 6 and len(org_reqs) == 6, (len(user_reqs), len(org_reqs))
for e in user_reqs + org_reqs:
    assert e["authorization"].startswith("Bearer atoken-"), e
    assert e["user_agent"].startswith("opencode/"), e

# --- negatif ---
assert status("poll-missing-device") == 400 and js("poll-missing-device") == {"error": "Missing device code"}
assert status("poll-bad-json") == 400 and "invalid or empty request body" in text("poll-bad-json").lower(), text("poll-bad-json")
exp = js("poll-expired")
assert status("poll-expired") == 200 and exp["success"] is False and exp["error"] == "expired_token", exp
assert exp["errorDescription"] == "The device code has expired" and exp["pending"] is False and "fatal" not in exp, exp
den = js("poll-denied")
assert status("poll-denied") == 200 and den["success"] is False and den["error"] == "access_denied", den
assert den["errorDescription"] == "User denied access" and den["pending"] is False, den
cl = js("dc-claude")
assert status("dc-claude") == 400 and cl == {"error": "Provider does not support device code flow"}, cl
kimi = js("dc-kimi")
assert status("dc-kimi") == 501 and "not yet ported" in kimi.get("error", ""), kimi
unk = js("dc-unknown")
assert status("dc-unknown") == 500 and unk == {"error": "Unknown provider: does-not-exist"}, unk
pcl = js("poll-claude")
assert status("poll-claude") == 500 and pcl == {"error": "Provider claude does not support device code flow"}, pcl
pk = js("poll-kimi")
assert status("poll-kimi") == 501 and "not yet ported" in pk.get("error", ""), pk
mm = js("poll-zen-mismatch-3")
assert status("poll-zen-mismatch-3") == 404 and mm == {"error": "Connection to reconnect not found for this provider"}, mm

# --- DB router9: token tersimpan/terotasi, metadata org, koneksi akun kedua ---
con = sqlite3.connect(str(root / "data" / "db.sqlite"))
rows = con.execute(
    "SELECT id, provider, authType, name, email, priority, isActive, data FROM providerConnections ORDER BY provider, priority"
).fetchall()
con.close()
assert len(rows) == 3, rows
by_id = {r[0]: r for r in rows}
row = by_id[conn_go]
assert row[1] == "opencode-go" and row[2] == "oauth", row
assert row[3] == "oauth-ci@example.test" and row[4] == "oauth-ci@example.test", row
assert row[5] == 1 and row[6] == 1, row
data = json.loads(row[7])
assert data["accessToken"] == "atoken-3" and data["refreshToken"] == "rtoken-3", data
assert data["testStatus"] == "active" and data.get("expiresIn") == 3600, data
assert data.get("lastRefreshAt"), data
assert data["expiresAt"] and not data["expiresAt"].startswith("2020") and not data["expiresAt"].startswith("2099"), data
assert data["providerSpecificData"] == {
    "authMethod": "oauth",
    "server": "http://127.0.0.1:20998",
    "accountId": "usr-3",
    "orgId": "org-b",
    "orgName": "Alpha",
}, data
second_row = by_id[second_id]
second_data = json.loads(second_row[7])
assert second_data["accessToken"] == "atoken-4" and second_data["refreshToken"] == "rtoken-4", second_data
assert second_data["providerSpecificData"]["orgId"] == "org-b" and second_data["providerSpecificData"]["orgName"] == "Alpha", second_data
zen_row = by_id[zen_id]
assert zen_row[1] == "opencode-zen" and zen_row[5] == 1, zen_row
zen_data = json.loads(zen_row[7])
assert zen_data["accessToken"] == "atoken-5" and zen_data["providerSpecificData"]["accountId"] == "usr-5", zen_data

print("OAUTH_DEVICE_CODE_TEST_OK")
PY
