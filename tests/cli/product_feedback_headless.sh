#!/usr/bin/env bash
# Send feedback to K2 (prd-k2-product-feedback-v1, 0.46.11) end to end against
# a foreground sandbox daemon built from THIS worktree (temp HOME, no client),
# a loopback FAKE K2 Connect relay (`POST /api/identity/assert`) and a
# loopback FAKE intake (`POST /v1/submissions`). Nothing reaches
# connect.k2.dev or feedback.akzm.k2.dev.
#
#   1. the relay has no assert route yet (404): `k2 send-feedback` saves the
#      feedback, exits 0 and says the service isn't reachable yet; the row
#      stays queued with relay_not_ready;
#   2. the relay answers: the drain sends it on its own (box token, clientId
#      as the idempotency key); `list` shows it sent;
#   3. GET on a POST-only route is 405;
#   4. --diagnostics-preview prints the scrubbed details and sends nothing;
#      --diagnostics --yes sends exactly the previewed sections;
#   5. `settings --enabled off` refuses the next send (exit 3, disabled);
#   6. a screenshot (prd-feedback-screenshot-v1): curl a fixture PNG to the
#      draft route, read it back, send with its hash (a wrong hash is 409);
#      the fake intake gets exactly those bytes and the box deletes them.
#   7. news from the makers (docs/product-feedback-replies-v1.md, 0.46.20):
#      the fake intake's `GET /v1/replies` asks for more (and slips in
#      another server's event); a send makes the daemon ask just after (box
#      token each time, only this server's tickets named, never more than
#      8); show and list carry it, the other server's event is nowhere;
#      `k2 send-feedback reply` reaches the intake's `POST /v1/replies` with
#      exactly the contract's fields, and the fetch right after brings
#      "Fixed in 0.46.21"; an answer to the closed report is ticket_closed
#      (exit 3); GET on reply and replies/read is 405; `--mark-read` marks;
#      `--follows <ticket>` goes to the intake as `follows`, and a ticket
#      that isn't this server's is bad_follows (exit 2).
#
#   cargo build -p k2-daemon && bash tests/cli/product_feedback_headless.sh
#
# Every check fails loudly with the output.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
PROJECT_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }
command -v curl >/dev/null || { echo "FAIL: curl is required" >&2; exit 1; }

# Never inherit a session's identity from the caller.
for v in $(env | grep -E '^(K2|K2SO)_' | cut -d= -f1); do unset "$v"; done

WORK="$(mktemp -d /tmp/k2pf.XXXXXX)"
WORK="$(cd "$WORK" && pwd -P)"
SB="$WORK/h"
mkdir -p "$SB/.k2" "$SB/tmp" "$SB/run"
DAEMON_PID=""
FAKE_PID=""
DLOG="$SB/daemon.log"
cleanup() {
    for p in "$DAEMON_PID" "$FAKE_PID"; do
        [ -n "$p" ] || continue
        kill "$p" 2>/dev/null || true
        for _ in $(seq 1 100); do kill -0 "$p" 2>/dev/null || break; sleep 0.1; done
        kill -9 "$p" 2>/dev/null || true
        wait "$p" 2>/dev/null || true
    done
    rm -rf "$WORK"
}
trap cleanup EXIT

pass=0
fail() {
    echo "FAIL: $*" >&2
    echo "--- daemon log tail ---" >&2
    tail -40 "$DLOG" >&2 2>/dev/null || true
    exit 1
}
ok() { pass=$((pass + 1)); echo "  ok  $*"; }
jcheck() {
    python3 - "$1" "$2" <<'PY' || return 1
import json, sys
j = json.loads(sys.argv[1])
if not eval(sys.argv[2], {"j": j}):
    sys.exit(1)
PY
}
jok() { jcheck "$1" "$2" || fail "$3: $2 is false for: $1"; ok "$3"; }
has() { [[ "$1" == *"$2"* ]] || fail "$3: missing $(printf %q "$2") in:
$1"; }

echo "== fakes =="
# One python process, two ports. The relay answers 404 until $WORK/relay.ok
# exists; the intake answers 201 {id}. Every request is appended as JSON.
cat >"$WORK/fakes.py" <<'PY'
import json, os, sys, threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
work = sys.argv[1]
JWT = "eyJhbGciOiJFUzI1NiJ9.eyJzdWIiOiJyb3Nzb24iLCJleHAiOjQxMDI0NDQ4MDB9.c2ln"
def handler(kind):
    class H(BaseHTTPRequestHandler):
        def log_message(self, *a):
            pass
        def do_GET(self):
            if kind == "intake" and self.path.startswith("/v1/replies"):
                rec = {"path": self.path, "headers": dict(self.headers)}
                with open(os.path.join(work, "replies_get.jsonl"), "a") as f:
                    f.write(json.dumps(rec) + "\n")
                p = os.path.join(work, "replies.json")
                if os.path.exists(p):
                    with open(p) as f:
                        return self.answer(200, json.load(f))
                return self.answer(200, {"cursor": "c0", "more": False, "replies": []})
            self.answer(404, {"code": "not_found"})
        def do_POST(self):
            n = int(self.headers.get("Content-Length") or 0)
            body = self.rfile.read(n).decode()
            rec = {"path": self.path, "headers": dict(self.headers), "body": body}
            with open(os.path.join(work, kind + ".jsonl"), "a") as f:
                f.write(json.dumps(rec) + "\n")
            if kind == "relay":
                if self.path != "/api/identity/assert" or not os.path.exists(os.path.join(work, "relay.ok")):
                    return self.answer(404, {"code": "not_found"})
                return self.answer(200, {"token": JWT, "expiresAt": 4102444800})
            if self.path == "/v1/replies":
                # The live intake's rules: the Idempotency-Key header is the
                # messageId, exactly the five fields, no NUL; else 400.
                try:
                    b = json.loads(body)
                except ValueError:
                    return self.answer(400, {"code": "bad_request"})
                if (sorted(b) != ["clientId", "messageId", "senderKind", "text", "ticketId"]
                        or self.headers.get("Idempotency-Key") != b.get("messageId")
                        or b.get("senderKind") not in ("person", "agent")
                        or not str(b.get("text", "")).strip() or "\x00" in str(b.get("text", ""))
                        or len(body.encode()) > 8192):
                    return self.answer(400, {"code": "bad_request"})
                # An answer to the makers (0.46.20): taken, and the next
                # news fetch (the daemon asks right after) has what was
                # queued in replies_next.json.
                nxt = os.path.join(work, "replies_next.json")
                if os.path.exists(nxt):
                    os.replace(nxt, os.path.join(work, "replies.json"))
                key = self.headers.get("Idempotency-Key", "")
                return self.answer(201, {"id": "m-" + key})
            if self.path != "/v1/submissions":
                return self.answer(404, {"code": "not_found"})
            key = self.headers.get("Idempotency-Key", "")
            return self.answer(201, {"id": key.replace("pf_", "remote-")})
        def answer(self, status, obj):
            b = json.dumps(obj).encode()
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(b)))
            self.end_headers()
            self.wfile.write(b)
    return H
servers = []
for kind in ("relay", "intake"):
    s = ThreadingHTTPServer(("127.0.0.1", 0), handler(kind))
    servers.append(s)
    with open(os.path.join(work, kind + ".port"), "w") as f:
        f.write(str(s.server_address[1]))
    threading.Thread(target=s.serve_forever, daemon=True).start()
threading.Event().wait()
PY
python3 "$WORK/fakes.py" "$WORK" &
FAKE_PID=$!
for _ in $(seq 1 100); do [ -s "$WORK/intake.port" ] && [ -s "$WORK/relay.port" ] && break; sleep 0.1; done
RELAY="http://127.0.0.1:$(cat "$WORK/relay.port")"
INTAKE="http://127.0.0.1:$(cat "$WORK/intake.port")"
ok "fake relay $RELAY, fake intake $INTAKE"

echo "== daemon =="
# Paired with K2 Connect, but never dialing: no auto start, a dead frps.
cat >"$SB/.k2/tunnel.json" <<'JSON'
{"server_addr": "127.0.0.1", "server_port": 1, "token": "tun-tok-headless", "subdomain": "rosson", "auto_start": false}
JSON
DAEMON_BIN=""
for root in "${CARGO_TARGET_DIR:-}" "$PROJECT_ROOT/target"; do
    [ -n "$root" ] || continue
    for cand in "$root/debug/k2-daemon" "$root/release/k2-daemon"; do
        if [ -x "$cand" ]; then DAEMON_BIN="$cand"; break 2; fi
    done
done
[ -n "$DAEMON_BIN" ] || fail "k2-daemon not built (cargo build -p k2-daemon)"
TMPDIR="$SB/tmp" XDG_RUNTIME_DIR="$SB/run" K2_RUNTIME_DIR= \
    HOME="$SB" K2SO_WATCHDOG_DISABLED=1 K2_HEARTBEAT_NO_SELF_HEAL=1 K2_SUBSCRIPTION_PROBE=deny \
    K2_CONNECT_BASE="$RELAY" K2_PRODUCT_FEEDBACK_URL="$INTAKE" K2_PRODUCT_FEEDBACK_TICK_SECS=1 \
    K2_PRODUCT_FEEDBACK_REPLIES_TICK_SECS=1 \
    K2_PUSH_GATEWAY_URL=http://127.0.0.1:1 K2_CERT_BROKER_URL=http://127.0.0.1:1 \
    "$DAEMON_BIN" >"$DLOG" 2>&1 &
DAEMON_PID=$!
phase=""
for _ in $(seq 1 400); do
    if [ -s "$SB/.k2/daemon.port" ] && [ -s "$SB/.k2/daemon.token" ]; then
        DPORT="$(cat "$SB/.k2/daemon.port")"
        phase="$(curl -s "http://127.0.0.1:$DPORT/boot-status" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("phase",""))' 2>/dev/null || true)"
        [ "$phase" = "ready" ] && break
    fi
    sleep 0.1
done
[ "$phase" = "ready" ] || fail "daemon never reached ready"
DTOKEN="$(cat "$SB/.k2/daemon.token")"
BASE="http://127.0.0.1:$DPORT"
ok "daemon ready on $DPORT"

cli() {
    set +e
    OUT="$(env HOME="$SB" K2_HOST=127.0.0.1 K2_PORT="$DPORT" "$K2_CLI" "$@" 2>"$WORK/cli.err")"
    RC=$?
    set -e
    ERR="$(cat "$WORK/cli.err")"
}
want_rc() { [ "$RC" = "$1" ] || fail "$2: exit $RC (want $1)
stdout: $OUT
stderr: $ERR"; }
show() { curl -s "$BASE/cli/product-feedback/show?id=$1&token=$DTOKEN"; }

echo "== 1. before the service exists =="
S="$(curl -s "$BASE/cli/product-feedback/settings?token=$DTOKEN")"
jok "$S" 'j["canSend"] is True and j["endpoint"] == "'"$INTAKE"'"' "settings: can send, the fake intake"
cli send-feedback "headless: the tab froze" --category bug
want_rc 0 "send while the relay has no route"
has "$OUT" "Saved on this server" "send says it is saved"
has "$OUT" "isn't reachable yet" "send says the service isn't reachable yet"
ID="$(printf '%s' "$OUT" | python3 -c 'import re,sys; print(re.search(r"pf_[0-9A-Za-z]{22}", sys.stdin.read()).group(0))')"
R="$(show "$ID")"
jok "$R" 'j["item"]["state"] == "queued" and j["item"]["error"] == "relay_not_ready"' "queued with relay_not_ready"
[ ! -s "$WORK/intake.jsonl" ] || fail "the intake got a submission without a token"
ok "nothing reached the intake"

echo "== 2. the relay answers: the drain sends it =="
touch "$WORK/relay.ok"
sent=""
for _ in $(seq 1 90); do
    R="$(show "$ID")"
    if jcheck "$R" 'j["item"]["state"] == "sent"'; then sent=1; break; fi
    sleep 1
done
[ -n "$sent" ] || fail "never sent after the relay came up: $R"
ok "sent by the drain on its own"
python3 - "$WORK/intake.jsonl" "$ID" <<'PY' || fail "submission headers/body"
import json, sys
rec = [json.loads(l) for l in open(sys.argv[1])][-1]
assert rec["path"] == "/v1/submissions", rec["path"]
h = {k.lower(): v for k, v in rec["headers"].items()}
assert h["idempotency-key"] == sys.argv[2], h
assert h["authorization"].startswith("K2-Box eyJ"), h
assert "tun-tok-headless" not in json.dumps(rec), "the tunnel token never goes to the intake"
b = json.loads(rec["body"])
assert sorted(b) == ["arch", "category", "client", "clientId", "daemonVersion", "installKind", "k2Version", "locale", "os", "osVersion", "senderKind", "text"], sorted(b)
assert (b["category"], b["client"], b["senderKind"], b["text"]) == ("bug", "cli", "person", "headless: the tab froze"), b
PY
ok "the body is exactly the wire contract"
python3 - "$WORK/relay.jsonl" <<'PY' || fail "relay request"
import json, sys
rec = [json.loads(l) for l in open(sys.argv[1]) if json.loads(l)["path"] == "/api/identity/assert"][-1]
h = {k.lower(): v for k, v in rec["headers"].items()}
assert h["authorization"] == "Bearer tun-tok-headless", h
assert h["x-k2-subdomain"] == "rosson", h
PY
ok "the relay saw the tunnel bearer and the label"
cli send-feedback list
want_rc 0 "list"
has "$OUT" "$ID" "list shows the row"
has "$OUT" "sent" "list shows it sent"

echo "== 3. GET on a POST-only route =="
code="$(curl -s -o /dev/null -w '%{http_code}' "$BASE/cli/product-feedback/send?token=$DTOKEN")"
[ "$code" = 405 ] || fail "GET send answered $code"
ok "GET send is 405"

echo "== 4. diagnostics =="
mkdir -p "$SB/work/acme-payroll"
printf '%s [agent-hooks] path=Some("%s/work/acme-payroll/src") failed token=abc123\n' "$(date -u +%Y-%m-%dT%H:%M:%S.000Z)" "$SB" >> "$SB/.k2/daemon.stderr.log"
n_before="$(wc -l < "$WORK/intake.jsonl")"
cli send-feedback --diagnostics-preview
want_rc 0 "preview"
has "$ERR" "Nothing was sent." "preview sends nothing"
has "$OUT" "── Versions (versions) ──" "preview prints the sections"
[[ "$OUT" != *"token=abc123"* ]] || fail "the preview kept a secret: $OUT"
[[ "$OUT" != *"$SB"* ]] || fail "the preview kept the home path: $OUT"
[ "$(wc -l < "$WORK/intake.jsonl")" = "$n_before" ] || fail "the preview sent something"
ok "the preview is scrubbed and sends nothing"
cli send-feedback "headless: with details" --diagnostics --yes
want_rc 0 "send with diagnostics"
D_ID="$(printf '%s' "$OUT" | python3 -c 'import re,sys; print(re.search(r"pf_[0-9A-Za-z]{22}", sys.stdin.read()).group(0))')"
for _ in $(seq 1 30); do jcheck "$(show "$D_ID")" 'j["item"]["state"] == "sent"' && break; sleep 1; done
R="$(show "$D_ID")"
jok "$R" 'j["item"]["state"] == "sent" and [s["id"] for s in j["item"]["diagnostics"]][0] == "versions"' "sent with the details"
python3 - "$WORK/intake.jsonl" "$R" <<'PY' || fail "diagnostics sent != shown"
import json, sys
rec = [json.loads(l) for l in open(sys.argv[1])][-1]
b = json.loads(rec["body"])
shown = json.loads(sys.argv[2])["item"]["diagnostics"]
assert b["diagnostics"] == {"sections": shown}, "sent and shown differ"
PY
ok "the intake got exactly the sections the Sent tab shows"

echo "== 5. turned off =="
cli send-feedback settings --enabled off
want_rc 0 "settings off"
cli send-feedback "headless: while off"
want_rc 3 "send while off"
has "$ERR" '"disabled"' "the refusal names disabled"
cli send-feedback settings --enabled on
want_rc 0 "settings on"

echo "== 6. a screenshot =="
# A small PNG from the stdlib, with a tEXt chunk the daemon must cut.
python3 - "$WORK/shot.json" <<'PY'
import base64, json, struct, sys, zlib
def chunk(t, d):
    return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
w, h = 40, 30
raw = b"".join(b"\x00" + bytes((x * 6) % 256 for x in range(w * 3)) for _ in range(h))
png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
       + chunk(b"tEXt", b"Title\x00secret window") + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))
json.dump({"image": base64.b64encode(png).decode(), "source": "window", "capture": "page"}, open(sys.argv[1], "w"))
PY
UP="$(curl -s -X POST -H 'Content-Type: application/json' --data-binary @"$WORK/shot.json" "$BASE/cli/product-feedback/screenshot?token=$DTOKEN")"
jok "$UP" 'j["ok"] and j["width"] == 40 and j["height"] == 30 and j["capture"] == "page" and len(j["sha256"]) == 64' "the draft route keeps the picture"
DRAFT="$(printf '%s' "$UP" | python3 -c 'import json,sys; print(json.load(sys.stdin)["draftId"])')"
HASH="$(printf '%s' "$UP" | python3 -c 'import json,sys; print(json.load(sys.stdin)["sha256"])')"
curl -s "$BASE/cli/product-feedback/screenshot?draftId=$DRAFT&token=$DTOKEN" > "$WORK/draft.json"
python3 - "$WORK/draft.json" "$HASH" <<'PY' || fail "the draft read back"
import base64, hashlib, json, sys
g = json.load(open(sys.argv[1]))
b = base64.b64decode(g["dataUrl"].split(",", 1)[1])
assert hashlib.sha256(b).hexdigest() == sys.argv[2], "the hash is of the stored bytes"
assert b"secret window" not in b, "the text chunk was cut"
PY
ok "read back: the stored bytes match the hash, the text chunk is gone"
ZEROS="0000000000000000000000000000000000000000000000000000000000000000"
code="$(curl -s -o "$WORK/bad.json" -w '%{http_code}' -X POST -H 'Content-Type: application/json' \
    --data "{\"text\":\"headless: wrong hash\",\"screenshot\":{\"draftId\":\"$DRAFT\",\"sha256\":\"$ZEROS\"}}" \
    "$BASE/cli/product-feedback/send?token=$DTOKEN")"
[ "$code" = 409 ] || fail "a wrong hash answered $code: $(cat "$WORK/bad.json")"
ok "a hash that isn't the draft's is 409"
S="$(curl -s -X POST -H 'Content-Type: application/json' \
    --data "{\"text\":\"headless: with a screenshot\",\"category\":\"bug\",\"screenshot\":{\"draftId\":\"$DRAFT\",\"sha256\":\"$HASH\"}}" \
    "$BASE/cli/product-feedback/send?token=$DTOKEN")"
jok "$S" 'j["ok"] and j["state"] == "queued"' "send with the screenshot"
S_ID="$(printf '%s' "$S" | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')"
for _ in $(seq 1 30); do jcheck "$(show "$S_ID")" 'j["item"]["state"] == "sent"' && break; sleep 1; done
R="$(show "$S_ID")"
jok "$R" 'j["item"]["state"] == "sent" and j["item"]["hasScreenshot"] and j["item"]["screenshot"]["onBox"] is False' "sent; the box no longer keeps the picture"
python3 - "$WORK/intake.jsonl" "$WORK/draft.json" "$S_ID" <<'PY' || fail "the intake's screenshot"
import base64, hashlib, json, sys
rec = [json.loads(l) for l in open(sys.argv[1])][-1]
assert {k.lower(): v for k, v in rec["headers"].items()}["idempotency-key"] == sys.argv[3]
w = json.loads(rec["body"])["screenshot"]
want = base64.b64decode(json.load(open(sys.argv[2]))["dataUrl"].split(",", 1)[1])
got = base64.b64decode(w["data"])
assert got == want, "the intake got other bytes than the person saw"
assert w["sha256"] == hashlib.sha256(got).hexdigest()
assert (w["mime"], w["source"], w["capture"], w["width"], w["height"]) == ("image/png", "window", "page", 40, 30), w
PY
ok "the intake got exactly the bytes the person saw, with their hash"
code="$(curl -s -o "$WORK/gone.json" -w '%{http_code}' "$BASE/cli/product-feedback/screenshot?id=$S_ID&token=$DTOKEN")"
[ "$code" = 404 ] || fail "the sent picture is still readable ($code)"
has "$(cat "$WORK/gone.json")" "screenshot_not_on_box" "the row's picture is gone"

echo "== 7. news from the makers (0.46.20) =="
TICKET="${ID/pf_/remote-}"
# First the makers ask for more (and slip in another server's event, which
# this server must drop); after an answer, the report is fixed in 0.46.21.
python3 - "$WORK" "$ID" "$TICKET" <<'PY'
import json, os, sys
work, cid, ticket = sys.argv[1:4]
json.dump({"cursor": "c1", "more": False, "replies": [
    {"reply_id": "r-headless-1", "kind": "reply", "ticket_id": ticket, "client_id": cid,
     "created_at": "2026-11-24T12:00:00Z", "author": "Staff", "text": "Thanks! Which version were you on?",
     "status": "need_more_info"},
    {"reply_id": "r-elsewhere", "kind": "reply", "ticket_id": "remote-elsewhere", "client_id": "pf_elsewhere0000000000000",
     "created_at": "2026-11-24T12:00:00Z", "author": "Staff", "text": "not this server's", "status": "received"},
]}, open(os.path.join(work, "replies.json"), "w"))
json.dump({"cursor": "c2", "more": False, "replies": [
    {"reply_id": "r-headless-2", "kind": "status", "ticket_id": ticket, "client_id": cid,
     "created_at": "2026-11-25T12:00:00Z", "status": "fixed", "version": "0.46.21"},
]}, open(os.path.join(work, "replies_next.json"), "w"))
PY
cli send-feedback "headless: a send asks for news just after"
want_rc 0 "a send"
got=""
for _ in $(seq 1 30); do
    cli send-feedback show "$ID"
    if [ "$RC" = 0 ] && [[ "$OUT" == *"Which version were you on?"* ]]; then got=1; break; fi
    sleep 1
done
[ -n "$got" ] || fail "the news never arrived:
stdout: $OUT
stderr: $ERR"
ok "k2 send-feedback show has the makers' question"
has "$OUT" "Status: Needs more from you" "the status"
has "$OUT" "Staff  (new)" "the reply is new"
has "$OUT" "Answer it: k2 send-feedback reply $ID" "the way to answer"
cli send-feedback list
has "$OUT" "    status: Needs more from you" "list: the status"
cli send-feedback replies
[[ "$OUT" != *"not this server's"* ]] || fail "another server's event was kept: $OUT"
ok "another server's event is nowhere"
python3 - "$WORK/replies_get.jsonl" "$TICKET" <<'PY' || fail "the news fetches"
import json, sys
from urllib.parse import urlparse, parse_qs
recs = [json.loads(l) for l in open(sys.argv[1])]
assert recs, "no fetch"
for r in recs:
    h = {k.lower(): v for k, v in r["headers"].items()}
    assert h["authorization"].startswith("K2-Box eyJ"), h
    assert "tun-tok-headless" not in json.dumps(r), "the tunnel token never goes to the intake"
    tickets = parse_qs(urlparse(r["path"]).query).get("ticket", [])
    assert tickets, "a fetch names this server's tickets: %s" % r["path"]
    assert all(t.startswith("remote-") and t != "remote-elsewhere" for t in tickets), r["path"]
assert any(sys.argv[2] in parse_qs(urlparse(r["path"]).query).get("ticket", []) for r in recs)
assert len(recs) <= 8, "more than 8 fetches: %d" % len(recs)
PY
ok "every fetch carried a box token and only this server's tickets; at most 8"

echo "== 7a. answering =="
cli send-feedback reply "$ID" "headless: 0.46.20 on Linux"
want_rc 0 "reply"
got=""
for _ in $(seq 1 30); do
    if grep -q '"/v1/replies"' "$WORK/intake.jsonl" 2>/dev/null; then got=1; break; fi
    sleep 1
done
[ -n "$got" ] || fail "the answer never reached the intake"
python3 - "$WORK/intake.jsonl" "$ID" "$TICKET" <<'PY' || fail "the answer on the wire"
import json, sys
rec = [json.loads(l) for l in open(sys.argv[1]) if json.loads(l)["path"] == "/v1/replies"][-1]
h = {k.lower(): v for k, v in rec["headers"].items()}
assert h["authorization"].startswith("K2-Box eyJ"), h
b = json.loads(rec["body"])
assert sorted(b) == ["clientId", "messageId", "senderKind", "text", "ticketId"], sorted(b)
assert (b["clientId"], b["ticketId"], b["senderKind"], b["text"]) == (sys.argv[2], sys.argv[3], "person", "headless: 0.46.20 on Linux"), b
assert h["idempotency-key"] == b["messageId"] and b["messageId"].startswith("pfm_"), (h, b)
PY
ok "the intake got the answer, with the box token and exactly the contract's fields"
got=""
for _ in $(seq 1 30); do
    cli send-feedback show "$ID"
    if [[ "$OUT" == *"Status: Fixed in 0.46.21"* ]]; then got=1; break; fi
    sleep 1
done
[ -n "$got" ] || fail "fixed in 0.46.21 never showed:
$OUT"
ok "fixed in 0.46.21 shows by itself"
has "$OUT" "answer from the owner (sent)" "the answer, sent"
has "$OUT" "--follows $TICKET" "Still happening points at --follows"
cli send-feedback reply "$ID" "headless: thanks"
want_rc 3 "an answer to a closed report"
has "$ERR" "ticket_closed" "the refusal names ticket_closed"
code="$(curl -s -o /dev/null -w '%{http_code}' "$BASE/cli/product-feedback/reply?token=$DTOKEN")"
[ "$code" = 405 ] || fail "GET reply answered $code"
ok "GET reply is 405"
cli send-feedback replies --unread --mark-read
want_rc 0 "--mark-read"
cli send-feedback replies --unread
want_rc 0 "--unread"
has "$OUT" "No unread replies" "nothing unread after --mark-read"
code="$(curl -s -o /dev/null -w '%{http_code}' "$BASE/cli/product-feedback/replies/read?token=$DTOKEN")"
[ "$code" = 405 ] || fail "GET replies/read answered $code"
ok "GET replies/read is 405"
cli send-feedback "headless: still happening" --follows "$TICKET"
want_rc 0 "--follows"
F_ID="$(printf '%s' "$OUT" | python3 -c 'import re,sys; print(re.search(r"pf_[0-9A-Za-z]{22}", sys.stdin.read()).group(0))')"
for _ in $(seq 1 30); do jcheck "$(show "$F_ID")" 'j["item"]["state"] == "sent"' && break; sleep 1; done
python3 - "$WORK/intake.jsonl" "$F_ID" "$TICKET" <<'PY' || fail "follows on the wire"
import json, sys
rec = [json.loads(l) for l in open(sys.argv[1]) if json.loads(l)["path"] == "/v1/submissions"][-1]
assert {k.lower(): v for k, v in rec["headers"].items()}["idempotency-key"] == sys.argv[2]
assert json.loads(rec["body"])["follows"] == sys.argv[3], rec["body"]
PY
ok "the intake got follows"
cli send-feedback "headless: not mine" --follows "remote-nobody"
want_rc 2 "--follows a ticket with no reply"
has "$ERR" "bad_follows" "the refusal names bad_follows"

echo ""
echo "product_feedback_headless: $pass checks passed"
