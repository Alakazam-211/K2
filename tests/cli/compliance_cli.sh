#!/usr/bin/env bash
# `k2 compliance`: the SOC 2 readiness report card's CLI, against a stub
# daemon that records every request (method, path, query, JSON body,
# credential) and a stub vault socket.
#
#   1. each verb sends exactly its route: ids and filters in the query
#      string (card?area=&status=gap, check?id=, evidence?id=&raw=1,
#      runs?limit=), run {check?} with no persist, settings with only the
#      fields given, purge's two calls;
#   2. the text: the summary as the build pack's example lays it out
#      (statuses as words), an area's checks with their fixes, one check
#      with its lines, one evidence item, the run log, the settings;
#   3. --json prints the daemon's answer unchanged, byte for byte, on
#      every verb that takes it; --raw writes the raw evidence as stored;
#   4. while collection is off, run is on demand and the CLI says the
#      results weren't saved;
#   5. purge: the server's confirm text, the vault confirm for the
#      compliance-purge action bound to the purge id, then a confirm call
#      with only purgeId and confirmToken, and the record without content;
#   6. help (bare, help, -h or --help anywhere) prints the page and sends
#      nothing, with no daemon too; usage errors exit 2 and send nothing;
#      a refusal exits 3, an unknown id 4, an unreadable answer 1;
#   7. an agent's read rides its passport.
#
# Hermetic: HOME is a temp dir, every K2_*/K5_* variable is unset, the
# daemon is a python stub on a free loopback port. Loud.
# Run with: bash tests/cli/compliance_cli.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not executable" >&2; exit 1; }
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

for v in $(env | grep -oE '^K[25](SO)?_[A-Z0-9_]+' || true); do unset "$v"; done

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
check_eq() { if [ "$2" = "$3" ]; then ok "$1"; else bad "$1 (got=$(printf %q "$2") want=$(printf %q "$3"))"; fi; }
check_has() { if grep -Fq -- "$3" <<<"$2"; then ok "$1"; else bad "$1 (missing $(printf %q "$3") in $(printf %q "$2"))"; fi; }

WORK="$(mktemp -d /tmp/k2-cmp-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "$STUB_PID" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
}
trap cleanup EXIT

OWNER="owner-token-cmp-test"
PASSPORT="passport-cmp-test"
mkdir -p "$WORK/home/.k2" "$WORK/proj"
printf '%s\n' "$OWNER" >"$WORK/home/.k2/heartbeat.token"
chmod 600 "$WORK/home/.k2/heartbeat.token"
REQ="$WORK/reqs.jsonl"
: >"$REQ"

# The answers, each written once so --json can be compared byte for byte.
mkdir -p "$WORK/bodies"
python3 - "$WORK/bodies" <<'PYEOF'
import json, os, sys
out = sys.argv[1]
banner = "Readiness view. A SOC 2 report is issued only by an independent CPA firm. Pass means evidence was found when this check last ran; it is not an audit opinion."
def area(a, title, status, why, checks):
    counts = {k: sum(1 for c in checks if c["status"] == k) for k in ("pass", "gap", "unknown")}
    return {"area": a, "title": title, "status": status, "why": why, "counts": counts, "checks": checks}
def check(cid, status, reason, fix=None, area_="access"):
    return {"id": cid, "area": area_, "group": None, "title": cid, "status": status, "reason": reason, "fix": fix,
            "ownerLabel": "platform", "criteria": ["CC6.1"], "evidenceId": "ev_" + cid.split(".")[1], "collectedAt": "2026-11-26T03:12:09Z",
            "collector": cid.split(".")[0] + ".x@1", "staleAfter": "2026-11-27T05:12:09Z", "selfReported": False, "label": "unsigned snapshot", "items": []}
access = [
    check("access.named_logins", "pass", "Owner: alex."),
    check("access.mfa_admins", "unknown", "MFA isn’t available on this build."),
    check("access.standing_grants", "gap", "5 standing grants have no expiry or review on record.", "Review each standing grant in Settings → Agents and turn off what isn’t needed."),
]
card = {
    "server": "server-01", "serverId": "3f9a0c7d21b84e65", "asOf": "2026-11-26T03:14:40Z", "banner": banner, "enabled": True,
    "viewer": {"role": "admin", "scope": "server"}, "ownerSplit": "self",
    "lastRun": {"runId": "cr_01JDX6TZ0K", "trigger": "schedule", "state": "partial", "startedAt": "2026-11-26T03:12:00Z",
                "finishedAt": "2026-11-26T03:14:31Z", "collectorsOk": 23, "collectorsFailed": 1, "persisted": True},
    "summary": {"pass": 9, "gap": 7, "unknown": 15},
    "areas": [
        area("access", "Access", "gap", "5 standing grants have no expiry or review on record", access),
        area("patching", "Patching", "pass", "Running the latest known version", [check("patching.k2_version", "pass", "Running the latest known version.", area_="patching")]),
        area("backups", "Backups", "unknown", "Backup status can’t be read on this build", [check("backups.status", "unknown", "Backup status can’t be read on this build.", area_="backups")]),
    ],
}
gaps = dict(card, areas=[area("access", "Access", "gap", "5 standing grants have no expiry or review on record", [access[2]])])
check_one = {
    "id": "agents.named_principal", "area": "agents", "group": "setup", "title": "Every agent has a named person it acts for",
    "status": "unknown", "reason": "1 of 2 of your agents: self-reported (isolation isn’t on).", "fix": "Ask an Owner or Admin to turn on isolation for sales.",
    "ownerLabel": "platform", "criteria": ["CC1.3", "CC6.2"], "evidenceId": "ev_01JDX6VA11", "collector": "agents.register@1",
    "collectedAt": "2026-11-26T03:12:09Z", "staleAfter": "2026-11-27T05:12:09Z", "selfReported": True, "label": "unsigned snapshot",
    "items": [
        {"subjectKind": "agent", "subjectId": "ws_sales", "subjectName": "sales", "status": "unknown",
         "reason": "Principal alex, set by login:alex on 2026-11-18. Self-reported: sales isn’t fenced.", "selfReported": True},
        {"subjectKind": "agent", "subjectId": "ws_notes", "subjectName": "notes", "status": "pass",
         "reason": "Principal alex, set by login:alex on 2026-11-20.", "selfReported": False},
    ],
}
evidence = {
    "id": "ev_01JDX6VA11", "collector": "agents.register@1", "runId": "cr_01JDX6TZ0K",
    "query": "SELECT m.workspace_id, i.actor FROM agent_instance_members m JOIN agent_instances i ON i.id = m.instance_id",
    "source": {"kind": "table", "ref": "k2.db:agent_instance_members, agent_instances"},
    "collectedAt": "2026-11-26T03:12:09Z", "staleAfter": "2026-11-27T05:12:09Z", "outcome": "ok", "label": "unsigned snapshot",
    "selfReported": True, "rawSha256": "9f2ce41a", "rawSize": 2190, "rawMediaType": "application/json", "redactions": [],
    "facts": {"agents": [{"workspace": "ws_sales"}]},
}
evidence_raw = dict(evidence, raw="[{\"workspace_id\":\"ws_sales\"}]\nline two, no newline after")
evidence_member = dict(evidence, facts=None, raw=None, rawSha256=None, rawSize=None, rawNote="Raw evidence covers the whole server and is for Owners and Admins.")
run_on = {"runId": "cr_01JDX7A2BQ", "state": "running", "scope": "all", "persisted": True}
run_one = {"runId": "cr_01JDX7A2BR", "state": "running", "scope": "encryption.connect_tls", "persisted": True}
off_card = dict(card, enabled=False, lastRun=dict(card["lastRun"], trigger="manual", state="ok", collectorsFailed=0, persisted=False))
run_off = {"runId": "cr_01JDX7A2BS", "state": "ok", "scope": "all", "persisted": False, "card": off_card}
runs = {"runs": [
    {"runId": "cr_01JDX7A2BQ", "trigger": "manual", "triggeredBy": "login:alex", "scope": "all", "startedAt": "2026-11-26T04:00:00Z",
     "finishedAt": "2026-11-26T04:02:00Z", "state": "ok", "collectorsOk": 24, "collectorsFailed": 0, "k2Version": "x", "serverId": "s", "note": None},
    {"runId": "cr_01JDX6TZ0K", "trigger": "schedule", "triggeredBy": "scheduler", "scope": "encryption.connect_tls", "startedAt": "2026-11-26T03:12:00Z",
     "finishedAt": None, "state": "partial", "collectorsOk": 23, "collectorsFailed": 1, "k2Version": "x", "serverId": "s", "note": None},
]}
settings = {"ok": True, "changed": True, "enabled": True, "retentionDays": 400, "osPatchDays": 14}
purge_asked = {"purgeId": "cp_01JDX9", "state": "awaiting_confirmation", "expiresAt": "2026-11-26T09:11:40Z", "viaOwnerToken": True,
               "counts": {"evidence": 1, "blobs": 1, "results": 2}, "confirmAction": "compliance-purge",
               "confirmText": "Remove 1 evidence item (1 blob, 2 results) from the compliance store. Reason: typed_password. Asked with the owner token, which an agent may hold. Confirm only if you asked for it.",
               "confirm": "Confirm in person with Touch ID or your password. Nothing is removed until then."}
purge_done = {"purgeId": "cp_01JDX9", "state": "done", "at": "2026-11-26T09:02:11Z", "by": "owner-token", "viaOwnerToken": True,
              "reasonCode": "typed_password", "note": "found in a login record", "collector": None, "evidenceIds": ["ev_01JDX6VA11"],
              "blobSha256": ["9f2ce41a"], "counts": {"evidence": 1, "blobs": 1, "results": 2}, "notReached": ["backups", "daemon logs"]}
# A rented server: the provider part names no one.
check_hosted = dict(check_one, ownerLabel="alakazam", items=[])
for name, v in dict(card=card, gaps=gaps, check=check_one, check_hosted=check_hosted, evidence=evidence, evidence_raw=evidence_raw, evidence_member=evidence_member,
                    run_on=run_on, run_one=run_one, run_off=run_off, runs=runs, settings=settings, purge_asked=purge_asked,
                    purge_done=purge_done).items():
    with open(os.path.join(out, name + ".json"), "wb") as f:
        f.write(json.dumps(v, ensure_ascii=False).encode())
PYEOF

python3 - "$WORK" "$PASSPORT" <<'PYEOF' &
import json, os, socketserver, sys, threading, urllib.parse
from http.server import BaseHTTPRequestHandler, HTTPServer

work, passport = sys.argv[1], sys.argv[2]
def body(name):
    with open(os.path.join(work, "bodies", name + ".json"), "rb") as f:
        return f.read()
def err(code, hint):
    return json.dumps({"error": {"code": code, "hint": hint}}).encode()

class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def address_string(self):
        return "local"
    def _go(self):
        n = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(n).decode() if n else ""
        u = urllib.parse.urlparse(self.path)
        q = urllib.parse.parse_qs(u.query)
        auth = self.headers.get("Authorization") or ""
        tok = auth[7:] if auth.startswith("Bearer ") else ""
        who = "agent" if tok == passport else "owner" if tok else "none"
        with open(os.path.join(work, "reqs.jsonl"), "a") as f:
            f.write(json.dumps({"m": self.command, "p": u.path, "q": u.query, "body": raw, "who": who}) + "\n")
        p, mode = u.path, (open(os.path.join(work, "mode")).read().strip() if os.path.exists(os.path.join(work, "mode")) else "")
        status, out = 200, b"{}"
        if mode == "refuse":
            status, out = 403, err("admin_only", "the Owner or an Admin runs the checks and reads the run log")
        elif mode == "garbage":
            out = b"not json"
        elif p == "/cli/compliance/card":
            out = body("gaps" if q.get("status") == ["gap"] else "card")
        elif p == "/cli/compliance/check":
            status, out = (200, body("check")) if q.get("id") == ["agents.named_principal"] else (200, body("check_hosted")) if q.get("id") == ["access.hosted"] else (404, err("not_found", "no such check"))
        elif p == "/cli/compliance/evidence":
            if q.get("id") != ["ev_01JDX6VA11"]:
                status, out = 404, err("not_found", "no such evidence")
            elif mode == "member":
                out = body("evidence_member")
            else:
                out = body("evidence_raw" if q.get("raw") == ["1"] else "evidence")
        elif p == "/cli/compliance/run":
            b = json.loads(raw or "{}")
            if mode == "off":
                out = body("run_off")
            else:
                status, out = 202, body("run_one" if b.get("check") else "run_on")
        elif p == "/cli/compliance/runs":
            out = body("runs")
        elif p == "/cli/compliance/settings":
            out = body("settings")
        elif p == "/cli/compliance/purge":
            b = json.loads(raw or "{}")
            if "purgeId" in b:
                status, out = (200, body("purge_done")) if sorted(b) == ["confirmToken", "purgeId"] and b["confirmToken"] == "tok-cmp" else (400, err("extra_field", "x"))
            else:
                status, out = 202, body("purge_asked")
        elif p == "/cli/vault/confirm/start":
            # 0.47.0 (4783124718): a confirm takes an owner login's own
            # sign-in password; the vault password is never offered.
            out = json.dumps({"methods": ["owner-login-password"], "login": "owner", "confirmText": "Remove 1 evidence item"}).encode()
        elif p == "/cli/vault/confirm/finish":
            b = json.loads(raw or "{}")
            good = (b.get("action") == "compliance-purge" and b.get("secretId") == "cp_01JDX9" and b.get("method") == "owner-login-password"
                    and b.get("username") == "owner" and b.get("password") == "pw-cmp")
            status, out = (200, json.dumps({"token": "tok-cmp", "expiresIn": 60}).encode()) if good else (403, err("vault_confirm_failed", "x"))
        else:
            status, out = 404, err("not_found", "route not found: " + p)
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(out)))
        self.end_headers()
        self.wfile.write(out)
    do_GET = _go
    do_POST = _go

class UnixServer(socketserver.ThreadingMixIn, socketserver.UnixStreamServer):
    daemon_threads = True

vault = UnixServer(os.path.join(work, "home", ".k2", "vault.sock"), H)
threading.Thread(target=vault.serve_forever, daemon=True).start()
srv = HTTPServer(("127.0.0.1", 0), H)
with open(os.path.join(work, "port"), "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PYEOF
STUB_PID=$!
for _ in $(seq 1 100); do [ -s "$WORK/port" ] && [ -S "$WORK/home/.k2/vault.sock" ] && break; sleep 0.05; done
[ -s "$WORK/port" ] || { echo "FAIL: the stub daemon never wrote its port" >&2; exit 1; }
PORT="$(cat "$WORK/port")"

# A person: the owner token from HOME, outside K2.
person() { env -i HOME="$WORK/home" PATH="$PATH" K2_HOST=127.0.0.1 K2_PORT="$PORT" "$K2_CLI" "$@"; }
# An agent: its passport, inside K2 (a session socket that isn't there, so
# the CLI goes over TCP with the passport).
agent() {
    env -i HOME="$WORK/home" PATH="$PATH" K2_HOST=127.0.0.1 K2_PORT="$PORT" \
        K2_HOOK_TOKEN="$PASSPORT" K2_HOOK_SOCK="$WORK/no-such.sock" K2_PROJECT_PATH="$WORK/proj" "$K2_CLI" "$@"
}
# No daemon at all: a port nothing listens on, no token.
nodaemon() { env -i HOME="$WORK/nohome" PATH="$PATH" "$K2_CLI" "$@"; }
# run <who> <args...>: OUT, ERR, RC. STDIN (default empty) on stdin.
STDIN=""
run() {
    : >"$REQ"
    set +e
    OUT="$(printf '%s' "$STDIN" | "$@" 2>"$WORK/err")"
    RC=$?
    set -e
    ERR="$(cat "$WORK/err")"
    STDIN=""
}
mode() { printf '%s' "$1" >"$WORK/mode"; }
# The requests the last run sent: "<who> <method> <path>[?query] <body>",
# one a line. An agent's passport check (GET /cli/whoami) is left out.
sent() { python3 -c '
import json, sys
for l in open(sys.argv[1]):
    r = json.loads(l)
    if r["p"] == "/cli/whoami":
        continue
    print(r["who"], r["m"], r["p"] + ("?" + r["q"] if r["q"] else ""), r["body"])' "$REQ"; }
nothing_sent() { if [ -s "$REQ" ]; then bad "$1: sent: $(sent | tr '\n' '|')"; else ok "$1: sent nothing"; fi; }
body() { cat "$WORK/bodies/$1.json"; }
PAGE="$(cli_page "$SCRIPT_DIR/../../cli/text/help/compliance.txt")"

echo "== help sends nothing, with no daemon too =="
mode ""
# native: compliance
for args in "" "help" "--help" "-h" "report --help" "check -h" "purge --evidence x --help" "run --json -h"; do
    # shellcheck disable=SC2086
    run person compliance $args
    check_eq "compliance $args: exit 0" "$RC" 0
    check_eq "compliance $args: the page" "$OUT" "$PAGE"
    nothing_sent "compliance $args"
done
run nodaemon compliance --help
check_eq "no daemon: --help exits 0" "$RC" 0
check_eq "no daemon: --help prints the page" "$OUT" "$PAGE"
run nodaemon compliance
check_eq "no daemon: the bare line prints the page" "$OUT" "$PAGE"
run agent compliance
check_eq "an agent: the bare line prints the page" "$OUT" "$PAGE"

echo "== usage errors exit 2 and send nothing =="
for args in "nope" "report x" "report --area" "report --json --frob" "check" "check a b" "check --raw a" "check -x" \
    "evidence" "evidence a --bogus" "run a b" "run --x" "runs --limit" "runs --limit 2x" "runs x" "settings" \
    "settings --enable --disable" "settings --retention-days" "settings --os-patch-days -1" "settings --frob" \
    "purge" "purge --evidence a" "purge --evidence a --reason-code bogus" "purge --evidence a --collector c --reason-code other" \
    "purge --reason-code other" "purge --collector" "purge --evidence a --reason-code other --x"; do
    # shellcheck disable=SC2086
    run person compliance $args
    check_eq "compliance $args: exit 2" "$RC" 2
    check_has "compliance $args: a usage line" "$ERR" "usage: k2 compliance"
    nothing_sent "compliance $args"
done

echo "== report =="
# covers: compliance report
run person compliance report
check_eq "report: exit 0" "$RC" 0
check_eq "report: one GET of the card" "$(sent)" "owner GET /cli/compliance/card "
want="K2 SOC 2 readiness, server-01, as of 2026-11-26 03:14 UTC
Readiness view. A SOC 2 report is issued only by an independent CPA firm. Pass means evidence was found when this check last ran; it is not an audit opinion.

Area           Status    Why
Access         gap       5 standing grants have no expiry or review on record
Patching       pass      Running the latest known version
Backups        unknown   Backup status can’t be read on this build

9 pass, 7 gap, 15 unknown. Evidence: unsigned snapshot. Last run 2026-11-26 03:12 UTC (1 collector failed).
Details: k2 compliance report --area access"
check_eq "report: the summary" "$OUT" "$want"
# covers: compliance report --json
run person compliance report --json
check_eq "report --json: the body unchanged" "$OUT" "$(body card)"
run person compliance report --area access
check_eq "report --area: the query" "$(sent)" "owner GET /cli/compliance/card?area=access "
want="Access  gap
  pass     access.named_logins         Owner: alex.
  unknown  access.mfa_admins           MFA isn’t available on this build.
  gap      access.standing_grants      5 standing grants have no expiry or review on record.
           Fix: Review each standing grant in Settings → Agents and turn off what isn’t needed.
Patching  pass
  pass     patching.k2_version         Running the latest known version.
Backups  unknown
  unknown  backups.status              Backup status can’t be read on this build."
check_eq "report --area: the checks (the stub sends every area)" "$(grep -v '^$' <<<"$OUT")" "$want"
run person compliance report --gaps --area "a b"
check_eq "report --gaps --area: both filters, escaped" "$(sent)" "owner GET /cli/compliance/card?area=a%20b&status=gap "
run person compliance report --gaps --json
check_eq "report --gaps --json: the body unchanged" "$OUT" "$(body gaps)"
run agent compliance report
check_eq "an agent's report rides its passport" "$(sent)" "agent GET /cli/compliance/card "

echo "== check =="
# covers: compliance check
run person compliance check agents.named_principal
check_eq "check: exit 0" "$RC" 0
check_eq "check: the id in the query" "$(sent)" "owner GET /cli/compliance/check?id=agents.named_principal "
want="agents.named_principal  unknown
Every agent has a named person it acts for
1 of 2 of your agents: self-reported (isolation isn’t on).
Fix: Ask an Owner or Admin to turn on isolation for sales.

Evidence  ev_01JDX6VA11 (k2 compliance evidence ev_01JDX6VA11)
Collected 2026-11-26 03:12 UTC by agents.register@1
Label     unsigned snapshot, self-reported
Criteria  CC1.3, CC6.2
Owner     platform

  unknown  sales                       Principal alex, set by login:alex on 2026-11-18. Self-reported: sales isn’t fenced.
  pass     notes                       Principal alex, set by login:alex on 2026-11-20."
check_eq "check: the check and its lines" "$OUT" "$want"
# covers: compliance check --json
run person compliance check agents.named_principal --json
check_eq "check --json: the body unchanged" "$OUT" "$(body check)"
run person compliance check access.hosted
check_has "check: a rented server's provider part reads hosting provider" "$OUT" "Owner     hosting provider"
check_eq "check: and names no provider" "$(printf '%s' "$OUT" | grep -ci alakazam)" "0"
run person compliance check encryption.firewall
check_eq "check: an id the caller can't see is exit 4" "$RC" 4
check_has "check: the daemon's code" "$ERR" '"error": "not_found"'

echo "== evidence =="
# covers: compliance evidence
run person compliance evidence ev_01JDX6VA11
check_eq "evidence: exit 0" "$RC" 0
check_eq "evidence: the id in the query" "$(sent)" "owner GET /cli/compliance/evidence?id=ev_01JDX6VA11 "
want="ev_01JDX6VA11  agents.register@1  collected 2026-11-26 03:12 UTC, stale after 2026-11-27 05:12 UTC
Source   table k2.db:agent_instance_members, agent_instances
Query    SELECT m.workspace_id, i.actor FROM agent_instance_members m JOIN agent_instances i ON i.id = m.instance_id
Raw      sha256 9f2ce41a, 2190 bytes (k2 compliance evidence ev_01JDX6VA11 --raw)
Label    unsigned snapshot, self-reported
Facts    k2 compliance evidence ev_01JDX6VA11 --json"
check_eq "evidence: the item" "$OUT" "$want"
# covers: compliance evidence --json
run person compliance evidence ev_01JDX6VA11 --json
check_eq "evidence --json: the body unchanged" "$OUT" "$(body evidence)"
run person compliance evidence ev_01JDX6VA11 --raw
check_eq "evidence --raw: raw=1 in the query" "$(sent)" "owner GET /cli/compliance/evidence?id=ev_01JDX6VA11&raw=1 "
python3 -c 'import json,sys; sys.stdout.write(json.load(open(sys.argv[1]))["raw"])' "$WORK/bodies/evidence_raw.json" >"$WORK/raw.want"
person compliance evidence ev_01JDX6VA11 --raw >"$WORK/raw.got"
if cmp -s "$WORK/raw.want" "$WORK/raw.got"; then ok "evidence --raw: the raw bytes as stored, no newline added"; else bad "evidence --raw: $(od -c "$WORK/raw.got" | head -3)"; fi
run person compliance evidence ev_01JDX6VA11 --raw --json
check_eq "evidence --raw --json: the body unchanged" "$OUT" "$(body evidence_raw)"
mode member
run person compliance evidence ev_01JDX6VA11 --raw
check_eq "evidence --raw with no raw in the answer: exit 1" "$RC" 1
check_eq "evidence --raw with no raw: the server's note" "$ERR" "Raw evidence covers the whole server and is for Owners and Admins."
run person compliance evidence ev_01JDX6VA11
check_has "evidence for a member: the raw note" "$OUT" "Raw      Raw evidence covers the whole server and is for Owners and Admins."
mode ""
run person compliance evidence ev_nope
check_eq "evidence: an unknown id is exit 4" "$RC" 4

echo "== run =="
# covers: compliance run
run person compliance run
check_eq "run: exit 0" "$RC" 0
check_eq "run: POST {} with no persist" "$(sent)" "owner POST /cli/compliance/run {}"
check_eq "run: the line" "$OUT" "Run cr_01JDX7A2BQ: running, every check.
It runs in the background: k2 compliance runs"
run person compliance run encryption.connect_tls
check_eq "run <id>: POST {check}" "$(sent)" 'owner POST /cli/compliance/run {"check": "encryption.connect_tls"}'
check_has "run <id>: names the check" "$OUT" "Run cr_01JDX7A2BR: running, encryption.connect_tls."
# covers: compliance run --json
run person compliance run --json
check_eq "run --json: the 202's body unchanged" "$OUT" "$(body run_on)"
mode off
run person compliance run
check_eq "run while off: exit 0" "$RC" 0
check_has "run while off: the card" "$OUT" "Collection is off on this server: no evidence is kept, and a run checks now without saving."
check_has "run while off: the last run says not saved" "$OUT" "Last run 2026-11-26 03:12 UTC (not saved)."
check_has "run while off: says the results weren't saved" "$OUT" "Not saved: collection is off on this server. The Owner turns it on with k2 compliance settings --enable"
run person compliance run --json
check_eq "run --json while off: the body unchanged" "$OUT" "$(body run_off)"
mode ""

echo "== runs =="
# covers: compliance runs
run person compliance runs --limit 5
check_eq "runs: the limit in the query" "$(sent)" "owner GET /cli/compliance/runs?limit=5 "
check_eq "runs: the log" "$OUT" "cr_01JDX7A2BQ  manual   ok       2026-11-26 04:00 UTC  24 ok, 0 failed
cr_01JDX6TZ0K  schedule partial  2026-11-26 03:12 UTC  23 ok, 1 failed  encryption.connect_tls"
# covers: compliance runs --json
run person compliance runs --json
check_eq "runs --json: the body unchanged" "$OUT" "$(body runs)"
check_eq "runs: no limit, no query" "$(sent)" "owner GET /cli/compliance/runs "

echo "== settings =="
# covers: compliance settings
run person compliance settings --enable --retention-days 0400
check_eq "settings: only the fields given" "$(sent)" 'owner POST /cli/compliance/settings {"enabled": true, "retentionDays": 400}'
check_eq "settings: the settings after" "$OUT" "Collection: on.
Retention: 400 days. OS patch window: 14 days."
run person compliance settings --disable --os-patch-days 30
check_eq "settings --disable: enabled false" "$(sent)" 'owner POST /cli/compliance/settings {"enabled": false, "osPatchDays": 30}'
# covers: compliance settings --json
run person compliance settings --enable --json
check_eq "settings --json: the body unchanged" "$OUT" "$(body settings)"

echo "== purge: the server's text, the confirm in person, then only the id and the token =="
# covers: compliance purge
STDIN=$'pw-cmp\n'
run person compliance purge --evidence ev_01JDX6VA11 --reason-code typed_password --note "found in a login record"
check_eq "purge: exit 0" "$RC" 0
check_eq "purge: the request, the vault confirm, then the confirm call" "$(sent)" 'owner POST /cli/compliance/purge {"evidenceIds": ["ev_01JDX6VA11"], "reasonCode": "typed_password", "note": "found in a login record"}
none POST /cli/vault/confirm/start {"action": "compliance-purge", "secretId": "cp_01JDX9"}
none POST /cli/vault/confirm/finish {"action": "compliance-purge", "secretId": "cp_01JDX9", "method": "owner-login-password", "username": "owner", "password": "pw-cmp"}
owner POST /cli/compliance/purge {"confirmToken": "tok-cmp", "purgeId": "cp_01JDX9"}'
check_eq "purge: what it prints" "$OUT" "Purge cp_01JDX9: Remove 1 evidence item (1 blob, 2 results) from the compliance store. Reason: typed_password. Asked with the owner token, which an agent may hold. Confirm only if you asked for it.
Confirm in person with Touch ID or your password. Nothing is removed until then.
It expires at 2026-11-26 09:11 UTC.
Removed 1 evidence items, 1 blobs and 2 results (purge cp_01JDX9, reason typed_password).
Evidence ids: ev_01JDX6VA11
Blob hashes: 9f2ce41a
Not reached: backups, daemon logs. Check those copies yourself."
STDIN=$'wrong\n'
run person compliance purge --collector access.user_events --reason-code other
check_eq "purge: a refused confirm is exit 3" "$RC" 3
check_eq "purge: a refused confirm never sends the confirm call" "$(sent | grep -c 'confirmToken' || true)" 0
check_has "purge --collector: the collector in the body" "$(sent | head -1)" '"collector": "access.user_events", "reasonCode": "other"'

echo "== refusals and answers that can't be read =="
mode refuse
run agent compliance runs
check_eq "a refusal: exit 3" "$RC" 3
check_has "a refusal: the daemon's code" "$ERR" '"error": "admin_only"'
mode garbage
run person compliance report
check_eq "an answer that is no JSON: exit 1" "$RC" 1
check_eq "an answer that is no JSON: one line" "$ERR" "compliance: the server’s answer isn’t one this command can read"
mode garbage
run person compliance report --json
check_eq "--json passes even an unreadable answer on unchanged" "$OUT" "not json"
mode ""

echo
echo "compliance CLI: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
