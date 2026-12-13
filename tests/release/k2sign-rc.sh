#!/usr/bin/env bash
# k2sign-rc.sh — release candidates in the signer (0.47.5): x.y.z-rc.N is
# approved and signed like a release, in SemVer order (0.47.4 < 0.47.5-rc.1 <
# 0.47.5-rc.2 < 0.47.5), so "strictly above the last approved version" holds:
# after rc.1 the signer takes rc.2 or 0.47.5, after 0.47.5 never a 0.47.5-rc.N.
# Every approval of an rc says it is a test release: the Mac's challenge
# carries test_release, the phone's payload is its own kind (k2.release-rc)
# whose body carries it, and k2.release never carries an rc version. No
# successor note, maintenance-line tag or other version form is loosened.
# In test mode: macOS, throwaway keys, openssl P-256 keys for the approvers.
#   bash tests/release/k2sign-rc.sh
source "$(dirname "$0")/k2sign_fixture.sh"

echo "== A. the rules, read from k2sign.py =="
if python3 -I - "$TREE/scripts/k2sign/k2sign.py" > "$tmp/a.out" 2>&1 <<'PY'
import importlib.util, json, sys
spec = importlib.util.spec_from_file_location("k2sign_under_test", sys.argv[1])
k = importlib.util.module_from_spec(spec)
spec.loader.exec_module(k)
bad, n = [], 0
def want(cond, what):
    global n
    n += 1
    if not cond:
        bad.append(what)

order = ["0.47.4", "0.47.5-rc.1", "0.47.5-rc.2", "0.47.5-rc.10", "0.47.5", "0.47.6-rc.1", "0.48.0"]
for i, a in enumerate(order):
    for j, b in enumerate(order):
        want((k.vtuple(a) < k.vtuple(b)) == (i < j), "order %s < %s" % (a, b))
for v in order:
    want(k.check_version(v) == v, "check_version %s" % v)
for v in ("0.47.5-rc.0", "0.47.5-rc.01", "0.47.5-rc1", "0.47.5-beta.1", "0.47.5-RC.1", "v0.47.5-rc.1",
          "0.47.5-rc.1.2", "0.47.5+rc.1", "0.47.5-rc.-1", "0.47.5-rc.1 ", "0.47"):
    try:
        k.check_version(v)
        want(False, "check_version took %r" % v)
    except k.Usage:
        want(True, "")
    try:
        k.vtuple(v)
        want(False, "vtuple took %r" % v)
    except k.Refused:
        want(True, "")
want(k.is_rc("0.47.5-rc.1") and not k.is_rc("0.47.5"), "is_rc")
want(k.FINAL_VERSION_RE.match("0.47.5") and not k.FINAL_VERSION_RE.match("0.47.5-rc.1"), "FINAL_VERSION_RE is x.y.z only")
want(k.version_line("0.47.5-rc.1") == "0.47", "an rc's line is its x.y")
want(k.version_brand("0.47.5-rc.1") == "k5" and k.version_brand("0.46.21-rc.1") is None, "an rc's brand is its line's")
want(k.version_label("0.47.5-rc.1").startswith("0.47.5-rc.1 (test release"), "version_label says test release")
want(k.version_label("0.47.5") == "0.47.5", "version_label of a release is the version")
m = k.MARKER_RE.findall(b"K2_DAEMON_BUILD v=0.47.5-rc.1 os=linux arch=x86_64;")
want(m == [(b"0.47.5-rc.1", b"linux", b"x86_64")], "the daemon marker of an rc: %r" % m)
want(k.MARKER_RE.findall(b"K2_DAEMON_BUILD v=0.47.5-beta.1 os=linux arch=x86_64;") == [], "no other pre-release marker")
want(k.sa1_release_kind("0.47.5-rc.1") == "k2.release-rc" and k.sa1_release_kind("0.47.5") == "k2.release", "kinds")

# The payload shapes: k2.release-rc carries an rc and test_release; k2.release never an rc.
def payload(kind, version, extra=None, drop=None):
    body = {"version": version, "base_commit": "a" * 40, "assets": ["K2.app.tar.gz"], "slots": ["u1", "u2"],
            "windows": False, "reapproval": False, "replacement": False, "replaces_base": "",
            "max_signatures": 6, "session_until": "2026-12-13T12:00:00Z"}
    body.update(extra or {})
    for f in drop or ():
        body.pop(f)
    obj = {"kind": kind, "kind_v": 1, "rp": "k2sign@test", "approver": "alex", "approver_keys": ["b" * 64],
           "nonce": "c" * 32, "issued": "2026-12-13T00:00:00Z", "answer_by": "2026-12-13T00:15:00Z", "body": body}
    return k.SA1_PREFIX + json.dumps(obj, separators=(",", ":")).encode()
def verdict(b):
    try:
        k.sa1_parse_payload(b)
        return "ok"
    except k.Sa1Refused as e:
        return str(e)
want(verdict(payload("k2.release", "0.47.5")) == "ok", "k2.release 0.47.5")
want(verdict(payload("k2.release-rc", "0.47.5-rc.1", {"test_release": k.RC_LABEL})) == "ok", "k2.release-rc 0.47.5-rc.1")
for what, b in (
    ("k2.release with an rc version", payload("k2.release", "0.47.5-rc.1")),
    ("k2.release with test_release", payload("k2.release", "0.47.5", {"test_release": k.RC_LABEL})),
    ("k2.release-rc with a release version", payload("k2.release-rc", "0.47.5", {"test_release": k.RC_LABEL})),
    ("k2.release-rc without test_release", payload("k2.release-rc", "0.47.5-rc.1")),
    ("k2.release-rc with other words", payload("k2.release-rc", "0.47.5-rc.1", {"test_release": "fine"})),
    ("k2.release-rc with a beta", payload("k2.release-rc", "0.47.5-beta.1", {"test_release": k.RC_LABEL})),
):
    want(verdict(b).startswith("shape"), "%s is refused (%s)" % (what, verdict(b)))
print("%d checks, %d failed" % (n, len(bad)))
for b in bad:
    print("  " + b)
sys.exit(1 if bad else 0)
PY
then pass "the version rules ($(tail -1 "$tmp/a.out"))"; else fail "the version rules" "$(head -40 "$tmp/a.out")"; fi

echo "== B. approvals in order (admin approve, then the Mac's sheet) =="
ready
NOW="$(date +%s)"
export K2SIGN_TEST_NOW="$NOW"
STATE="$TROOT/var/k2sign/state"
APP=(K2.app.tar.gz)
last_v() { tr -d '\n' < "$STATE/last_version"; }
adm_approve() { "$ADM" approve "$@" > /dev/null 2>"$tmp/e" || fail "admin approve $*" "$(cat "$tmp/e")"; }

adm_approve 0.47.4 "$B1" "${APP[@]}"
"$K" challenge 0.47.5-rc.1 "$B1" "${APP[@]}" > "$tmp/c.json" 2>"$tmp/c.err" || fail "challenge 0.47.5-rc.1" "$(cat "$tmp/c.err")"
python3 -I - "$tmp/c.json" "$TREE/scripts/k2sign/k2sign.py" <<'PY' && pass "the Mac's challenge for 0.47.5-rc.1 carries test_release (signed with the rest)" || fail "rc challenge" "$(cat "$tmp/c.json")"
import importlib.util, json, sys
spec = importlib.util.spec_from_file_location("k", sys.argv[2]); k = importlib.util.module_from_spec(spec); spec.loader.exec_module(k)
c = json.load(open(sys.argv[1]))
assert c["version"] == "0.47.5-rc.1" and c["test_release"] == k.RC_LABEL, c
PY
approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/c.der"
check_in "the Mac's approval of 0.47.5-rc.1 opens its session (after 0.47.4)" "$tmp/c.der" 0 "approved until" "$K" approve "$(nonce_of "$tmp/c.json")"
grep -qF "signing session for 0.47.5-rc.1 (test release" "$tmp/out" && pass "…and says it is a test release" || fail "approve words" "$(cat "$tmp/out")"
[ "$(last_v)" = 0.47.5-rc.1 ] && pass "last_version is 0.47.5-rc.1" || fail "last_version" "$(last_v)"
printf 'k5 0.47.5-rc.1 app\n' > "$tmp/app-rc1"
check_in "0.47.5-rc.1 signs its app (U2)" "$tmp/app-rc1" 0 "" env K2SIGN_TEST_EVIDENCE=accept "$K" sign u2 K2.app.tar.gz 0.47.5-rc.1 raw
grep -q 'version:0.47.5-rc.1' "$tmp/out" && pass "…its trusted comment names version:0.47.5-rc.1" || fail "rc trusted comment" "$(head -c 400 "$tmp/out")"
check "status 0.47.5-rc.1 reads" 0 '"version": "0.47.5-rc.1"' "$K" status 0.47.5-rc.1

"$K" challenge 0.47.5 "$B1" "${APP[@]}" > "$tmp/f.json" 2>"$tmp/c.err" || fail "challenge 0.47.5" "$(cat "$tmp/c.err")"
python3 -I -c 'import json,sys; c=json.load(open(sys.argv[1])); sys.exit("test_release" in c)' "$tmp/f.json" \
    && pass "the challenge for 0.47.5 carries no test_release" || fail "release challenge" "$(cat "$tmp/f.json")"
check "a beta is refused" 2 "release candidate x.y.z-rc.N" "$K" challenge 0.47.5-beta.1 "$B1" "${APP[@]}"
check "rc.0 is refused" 2 "release candidate x.y.z-rc.N" "$K" challenge 0.47.5-rc.0 "$B1" "${APP[@]}"
check "rc.1 again (no session to replace; not above itself) is refused" 3 "" "$ADM" approve 0.47.5-rc.1 "$B2" "${APP[@]}"
check "an rc of an older release (0.47.4-rc.1, below 0.47.5-rc.1) is refused" 3 "is not newer than 0.47.5-rc.1" "$ADM" approve 0.47.4-rc.1 "$B1" "${APP[@]}"
adm_approve 0.47.5-rc.2 "$B1" "${APP[@]}"
[ "$(last_v)" = 0.47.5-rc.2 ] && pass "0.47.5-rc.2 after 0.47.5-rc.1" || fail "rc.2" "$(last_v)"
adm_approve 0.47.5 "$B1" "${APP[@]}"
[ "$(last_v)" = 0.47.5 ] && pass "0.47.5 after 0.47.5-rc.2" || fail "0.47.5" "$(last_v)"
check "after 0.47.5, 0.47.5-rc.3 is refused" 3 "is not newer than 0.47.5" "$ADM" approve 0.47.5-rc.3 "$B1" "${APP[@]}"
check "after 0.47.5, 0.47.5-rc.1 is refused" 3 "" "$ADM" approve 0.47.5-rc.1 "$B2" "${APP[@]}"
adm_approve 0.47.6-rc.1 "$B1" "${APP[@]}"
[ "$(last_v)" = 0.47.6-rc.1 ] && pass "0.47.6-rc.1 after 0.47.5" || fail "0.47.6-rc.1" "$(last_v)"
check "a successor note is never approved for an rc" 3 "release candidate" "$K" challenge 0.47.6-rc.1 "$B1" k2-successor.json
check "open-line never takes an rc tag" 2 "release tag v<x.y.z>" "$ADM" open-line 0.46 --from-tag v0.46.20-rc.1

echo "== C. the phone's approval of an rc is its own kind =="
POL="$TROOT/usr/local/etc/k2sign/policy"
sed -i '' 's/^require_attest = production$/require_attest = none/' "$POL"
"$ADM" repin >/dev/null 2>&1
/usr/bin/openssl ecparam -name prime256v1 -genkey -noout -out "$tmp/keys/phone.key" 2>/dev/null
/usr/bin/openssl ec -in "$tmp/keys/phone.key" -pubout -out "$tmp/keys/phone.pem" 2>/dev/null
PID="$(/usr/bin/openssl pkey -pubin -in "$tmp/keys/phone.pem" -outform DER 2>/dev/null | /usr/bin/openssl dgst -sha256 -r | cut -c1-64)"
WORDS="$(python3 -I -c 'import sys; w=open(sys.argv[1]).read().split(); print(" ".join(w[b] for b in bytes.fromhex(sys.argv[2])[:6]))' "$REPO/crates/k2-approve/fixtures/sa1/wordlist.txt" "$PID")"
"$ADM" add-approver phone "$tmp/keys/phone.pem" --person alex --check biometric --view device --words "$WORDS" > /dev/null 2>"$tmp/e" \
    || fail "add-approver" "$(cat "$tmp/e")"
"$K" challenge 0.47.6-rc.2 "$B1" "${APP[@]}" --format sa1 > "$tmp/p.bin" 2>"$tmp/e" || fail "sa1 challenge 0.47.6-rc.2" "$(cat "$tmp/e")"
python3 -I - "$tmp/p.bin" "$TREE/scripts/k2sign/k2sign.py" <<'PY' && pass "the payload: k2.release-rc, version 0.47.6-rc.2, test_release says what it is" || fail "rc payload" "$(tr '\0' '|' < "$tmp/p.bin")"
import importlib.util, json, sys
spec = importlib.util.spec_from_file_location("k", sys.argv[2]); k = importlib.util.module_from_spec(spec); spec.loader.exec_module(k)
b = open(sys.argv[1], "rb").read()
assert b.startswith(k.SA1_PREFIX)
d = json.loads(b[len(k.SA1_PREFIX):])
assert d["kind"] == "k2.release-rc" and d["body"]["version"] == "0.47.6-rc.2", d
assert d["body"]["test_release"] == k.RC_LABEL and "test release" in d["body"]["test_release"], d
PY
/usr/bin/openssl dgst -sha256 -sign "$tmp/keys/phone.key" -out "$tmp/p.sig" "$tmp/p.bin"
python3 -I - "$tmp/p.bin" "$PID" "$tmp/p.sig" "$tmp/rec.json" <<'PY'
import base64, json, sys
p, kid, sig, out = sys.argv[1:5]
open(out, "w").write(json.dumps({"v": 1, "payload_b64": base64.b64encode(open(p, "rb").read()).decode(), "key_id": kid,
                                 "alg": "ES256", "sig_b64": base64.b64encode(open(sig, "rb").read()).decode()}, separators=(",", ":")))
PY
SN="$(python3 -I -c 'import json,sys; b=open(sys.argv[1],"rb").read(); print(json.loads(b[b.index(b"{"):])["nonce"])' "$tmp/p.bin")"
check_in "the phone's approval of 0.47.6-rc.2 opens its session" "$tmp/rec.json" 0 "approved until" "$K" approve "$SN" --record
[ "$(last_v)" = 0.47.6-rc.2 ] && pass "last_version is 0.47.6-rc.2" || fail "last_version" "$(last_v)"
"$K" challenge 0.47.6 "$B1" "${APP[@]}" --format sa1 > "$tmp/q.bin" 2>"$tmp/e" || fail "sa1 challenge 0.47.6" "$(cat "$tmp/e")"
python3 -I -c 'import json,sys; b=open(sys.argv[1],"rb").read(); d=json.loads(b[b.index(b"{"):]); sys.exit(not (d["kind"] == "k2.release" and "test_release" not in d["body"]))' "$tmp/q.bin" \
    && pass "the payload for 0.47.6 is k2.release, with no test_release" || fail "release payload" "$(tr '\0' '|' < "$tmp/q.bin")"

finish
