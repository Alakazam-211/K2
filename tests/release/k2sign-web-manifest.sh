#!/usr/bin/env bash
# k2sign-web-manifest.sh — the signer signs a web-bundle manifest (the relays'
# K5 web client, k2-connect PR #86): web-bundle-manifest-<brand>.json, named
# in the approval, its content checked, U2 only, the serial only going up per
# brand. Test mode (K2SIGN_TEST_ROOT), throwaway keys, no UI.
#
# Then it proves each refusal bites: on the test install, each check is
# taken out of k2sign.py in turn (repinned), and the case that tests it must
# then FAIL; the state is put back between mutants. No skips.
#   bash tests/release/k2sign-web-manifest.sh
source "$(dirname "$0")/k2sign_fixture.sh"
ready
NOW="$(date +%s)"
export K2SIGN_TEST_NOW="$NOW"
# The manifest's checks are content checks: test mode's "accept the
# evidence" must never skip them, so every case here runs with it on.
export K2SIGN_TEST_EVIDENCE=accept
V=0.46.19
V2=0.46.20
STATE="$TROOT/var/k2sign/state"
PY="$TROOT/usr/local/libexec/k2sign/k2sign.py"
POL="$TROOT/usr/local/etc/k2sign/policy"
cp "$PY" "$tmp/k2sign.py.good"
cp "$POL" "$tmp/policy.good"

# manifest <out> <brand> <serial> <release> [path ...]: the bytes the relay's
# make-manifest prints (indent=1, sorted keys, a newline at the end).
manifest() {
    python3 -I - "$@" <<'PY'
import hashlib, json, sys
out, brand, serial, release = sys.argv[1:5]
paths = sys.argv[5:] or ["loader/index.html", "loader/favicon.ico", "app/%s/index.html" % release,
                         "app/%s/assets/index-abc123.js" % release]
files = [{"path": p, "sha256": hashlib.sha256(p.encode()).hexdigest(), "size": 100 + i} for i, p in enumerate(paths)]
m = {"schema": "k2-web-bundle/1", "brand": brand, "serial": int(serial), "release": release, "files": files}
open(out, "wb").write((json.dumps(m, indent=1, sort_keys=True) + "\n").encode())
PY
}
session() {  # session <version> <asset>...: a challenge, approved with the test key
    local v="$1"; shift
    "$K" challenge "$v" "$B1" "$@" > "$tmp/c.json" 2>"$tmp/c.err" || { echo "challenge: $(cat "$tmp/c.err")" >&2; return 1; }
    approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/c.der"
    "$K" approve "$(nonce_of "$tmp/c.json")" < "$tmp/c.der" > /dev/null 2>"$tmp/c.err" || { echo "approve: $(cat "$tmp/c.err")" >&2; return 1; }
}
snap() { rm -rf "$tmp/snap-$1"; cp -Rp "$STATE" "$tmp/snap-$1"; }
unsnap() { rm -rf "$STATE"; cp -Rp "$tmp/snap-$1" "$STATE"; }

M5="web-bundle-manifest-k5.json"
manifest "$tmp/good" k5 100 "$V"
manifest "$tmp/rel" k5 100 0.46.18
manifest "$tmp/dotdot" k5 100 "$V" loader/index.html "app/$V/../../etc/passwd"
manifest "$tmp/k9" k9 100 "$V"
manifest "$tmp/prev" k5-preview 100 "$V"
manifest "$tmp/low" k5 99 "$V2"
manifest "$tmp/same" k5 100 "$V2"
manifest "$tmp/next" k5 101 "$V2"

# The cases, each a function so the bites below can run it again.
case_not_named()   { EXPECT_STDIN="$tmp/prev"   expect 3 "web-bundle-manifest-k5-preview.json is not in $V's approved asset list" "$K" sign u2 web-bundle-manifest-k5-preview.json "$V" raw; }
case_release()     { EXPECT_STDIN="$tmp/rel"    expect 3 "release is '0.46.18', the session is $V" "$K" sign u2 "$M5" "$V" raw; }
case_dotdot()      { EXPECT_STDIN="$tmp/dotdot" expect 3 "unsafe path 'app/$V/../../etc/passwd'" "$K" sign u2 "$M5" "$V" raw; }
case_brand()       { EXPECT_STDIN="$tmp/k9"     expect 3 "brand 'k9' is not one we build" "$K" sign u2 "$M5" "$V" raw; }
case_u1()          { EXPECT_STDIN="$tmp/good"   expect 3 "a web-bundle manifest is signed with U2 only, never U1" "$K" sign u1 "$M5" "$V" raw; }
case_low_serial()  { EXPECT_STDIN="$tmp/low"    expect 3 "serial 99 is not above 100, the last one signed for k5 (release $V)" "$K" sign u2 "$M5" "$V2" raw; }

echo "== a session that names the K5 manifest =="
session "$V" K2.app.tar.gz "$M5" || exit 1
grep -q "\"$M5\"" "$tmp/c.json" && pass "the challenge (what the person approves) names $M5" || fail "challenge names it" "$(cat "$tmp/c.json")"
check "an unknown brand's manifest name can't even be approved" 3 "asset web-bundle-manifest-k9.json is not signable" "$K" challenge 0.46.30 "$B1" web-bundle-manifest-k9.json
snap open19

echo "== refused, before anything is signed =="
r="$(case_not_named)" && pass "a manifest not named in the challenge" || fail "not named" "$r"
r="$(case_release)" && pass "a wrong release (0.46.18 in a $V session)" || fail "wrong release" "$r"
r="$(case_dotdot)" && pass "a path with .." || fail "dotdot" "$r"
r="$(case_brand)" && pass "an unknown brand in the manifest" || fail "unknown brand" "$r"
r="$(case_u1)" && pass "the U1 slot" || fail "u1" "$r"
manifest "$tmp/abs" k5 100 "$V" loader/index.html "/app/$V/x.js"
check_in "a leading /" "$tmp/abs" 3 "unsafe path '/app/$V/x.js'" "$K" sign u2 "$M5" "$V" raw
manifest "$tmp/dot" k5 100 "$V" loader/index.html "app/$V/.env"
check_in "a segment starting with ." "$tmp/dot" 3 "unsafe path 'app/$V/.env'" "$K" sign u2 "$M5" "$V" raw
manifest "$tmp/dup" k5 100 "$V" loader/index.html "app/$V/a.js" "app/$V/a.js"
check_in "a path listed twice" "$tmp/dup" 3 "path 'app/$V/a.js' is listed twice" "$K" sign u2 "$M5" "$V" raw
manifest "$tmp/k2b" k2 100 "$V"
check_in "a k2 manifest under the k5 name" "$tmp/k2b" 3 "brand is 'k2', the file name says k5" "$K" sign u2 "$M5" "$V" raw
python3 -I - "$tmp/good" "$tmp/badsha" "$tmp/big" "$tmp/float" "$tmp/twice" "$tmp/schema" "$tmp/extra" <<'PY'
import json, sys
g = json.load(open(sys.argv[1]))
def w(p, m): open(p, "w").write(json.dumps(m, indent=1, sort_keys=True) + "\n")
m = json.loads(json.dumps(g)); m["files"][1]["sha256"] = "ABC"; w(sys.argv[2], m)
m = json.loads(json.dumps(g)); m["files"][1]["size"] = (64 << 20) + 1; w(sys.argv[3], m)
m = json.loads(json.dumps(g)); m["serial"] = 100.0; w(sys.argv[4], m)
t = open(sys.argv[1]).read()
t2 = t.replace('"schema": "k2-web-bundle/1",', '"schema": "k2-web-bundle/1",\n "serial": 900,')
assert t2 != t, "the duplicate-key edit changed nothing"
open(sys.argv[5], "w").write(t2)
m = json.loads(json.dumps(g)); m["schema"] = "k2-web-bundle/2"; w(sys.argv[6], m)
m = json.loads(json.dumps(g)); m["note"] = "x"; w(sys.argv[7], m)
PY
check_in "a sha256 that isn't 64 hex" "$tmp/badsha" 3 "is not 64 lowercase hex" "$K" sign u2 "$M5" "$V" raw
check_in "a file over 64 MiB" "$tmp/big" 3 "must be an integer from 0 to 67108864" "$K" sign u2 "$M5" "$V" raw
check_in "a float serial" "$tmp/float" 3 "100.0 is not allowed" "$K" sign u2 "$M5" "$V" raw
check_in "a key given twice (the relay would read the last one)" "$tmp/twice" 3 "key 'serial' appears twice" "$K" sign u2 "$M5" "$V" raw
check_in "another schema" "$tmp/schema" 3 "schema must be k2-web-bundle/1" "$K" sign u2 "$M5" "$V" raw
check_in "an extra top-level key" "$tmp/extra" 3 "the keys must be exactly" "$K" sign u2 "$M5" "$V" raw
grep -q $'\tREFUSED-EVIDENCE\tu2\t'"$M5" "$AUDIT/$V/signatures.tsv" && pass "the refusals are in the audit log" || fail "refusal audit"
[ ! -e "$STATE/web/k5.json" ] && pass "no serial recorded by a refusal" || fail "serial recorded on refusal"

echo "== a valid manifest is signed, as it came in =="
check_in "U2 signs the valid manifest" "$tmp/good" 0 "" "$K" sign u2 "$M5" "$V" raw
cp "$tmp/out" "$tmp/good.sig2"
"$MINISIGN" -V -P "$U2_LINE" -m "$tmp/good" -x "$tmp/good.sig2" -q \
    && pass "the signature (and the global signature over the trusted comment) verifies with the pinned U2 over the exact bytes" \
    || fail "u2 verify" "$(cat "$tmp/good.sig2")"
if "$MINISIGN" -V -P "$U1_LINE" -m "$tmp/good" -x "$tmp/good.sig2" -q 2>/dev/null; then fail "U1 verifies a manifest signature"; else pass "U1 does not verify it"; fi
# What the relay checks (k2-app-edge-bundle-sync check_trusted_comment): ED or
# Ed, four lines, timestamp first, then exactly file:manifest.json (the name
# the relays fetch it under, not the asset name) and version:<its release>, TABs only.
python3 -I - "$tmp/good.sig2" manifest.json "$V" <<'PY' && pass "the trusted comment is the relays' form: timestamp, file:manifest.json, version:$V (TABs)" || fail "trusted comment" "$(sed -n 3p "$tmp/good.sig2")"
import base64, re, sys
lines = open(sys.argv[1]).read().splitlines()
assert len(lines) == 4 and lines[0].startswith("untrusted comment: ") and lines[2].startswith("trusted comment: ")
assert base64.b64decode(lines[1])[:2] in (b"ED", b"Ed")
tc = lines[2][len("trusted comment: "):]
f = tc.split("\t")
assert re.fullmatch(r"timestamp:[0-9]+", f[0]), f
assert f[1:] == ["file:" + sys.argv[2], "version:" + sys.argv[3]], f
PY
python3 -I - "$STATE/web/k5.json" "$(shasum -a 256 "$tmp/good" | awk '{print $1}')" <<'PY' && pass "the serial is recorded for k5 (100, this release, these bytes)" || fail "serial record" "$(cat "$STATE/web/k5.json")"
import json, sys
r = json.load(open(sys.argv[1]))
assert r["brand"] == "k5" and r["serial"] == 100 and r["release"] == "0.46.19" and r["sha256"] == sys.argv[2], r
PY
grep -q $'\tSIGNED\tu2\t'"$M5"$'\t.*\tweb bundle k5 serial 100, 4 files$' "$AUDIT/$V/signatures.tsv" && pass "the audit log has it, with brand, serial and file count" || fail "signed audit" "$(tail -2 "$AUDIT/$V/signatures.tsv")"
check "status: the release record lists it, and the brand's last serial" 0 "$M5" "$K" status "$V"
python3 -I -c 'import json,sys; d=json.loads(open(sys.argv[1]).read().strip().splitlines()[-1]); assert d["web"]["k5"]["serial"] == 100, d["web"]' "$tmp/out" \
    && pass "status: web.k5.serial is 100" || fail "status web" "$(cat "$tmp/out")"
check_in "the same bytes again (a resumed run) re-sign" "$tmp/good" 0 "" "$K" sign u2 "$M5" "$V" raw
manifest "$tmp/good2" k5 200 "$V"
check_in "other bytes under the same version: REFUSED-SWAP" "$tmp/good2" 3 "REFUSED-SWAP: $M5 already signed" "$K" sign u2 "$M5" "$V" raw

echo "== the release side: k2u_sign through the signer =="
export K2_UPDATER_SRC_ROOT="$TREE" K2_RELEASE_AUDIT_DIR="$tmp/home-audit" HOME="$tmp/home" K2_SIGNER=k2sign
lib() { bash -c 'source "$1"; shift; "$@"' _ "$TREE/scripts/lib/sign-updater.sh" "$@"; }
check "k2u_sign u2 signs the manifest (the source tree's U2 check passes)" 0 "via k2sign" lib k2u_sign u2 "$tmp/good" "$M5" "$V" "$tmp/lib.sig2" raw
check "k2u_sign u1 is refused by the signer" 1 "never U1" lib k2u_sign u1 "$tmp/good" "$M5" "$V" "$tmp/lib.sig" raw

echo "== the serial only goes up, across releases =="
session "$V2" "$M5" || exit 1
snap open20
r="$(case_low_serial)" && pass "a lower serial (99 after 100)" || fail "lower serial" "$r"
check_in "the same serial, other bytes (a reused serial)" "$tmp/same" 3 "serial 100 is not above 100" "$K" sign u2 "$M5" "$V2" raw
check_in "a higher serial signs" "$tmp/next" 0 "" "$K" sign u2 "$M5" "$V2" raw
python3 -I -c 'import json,sys; assert json.load(open(sys.argv[1]))["serial"] == 101' "$STATE/web/k5.json" && pass "k5's serial is now 101" || fail "serial 101"
snap signed20

echo "== the policy never lets U1 sign one =="
sed 's/^assets.u1 = /assets.u1 = web-bundle-manifest-k5.json /' "$tmp/policy.good" > "$POL"
expect 0 "" "$ADM" repin || fail "repin (policy)" "$(cat "$tmp/out")"
check "a policy listing a manifest under assets.u1 is refused" 3 "policy: assets.u1 may not list web-bundle-manifest-k5.json" "$K" status "$V"
cp "$tmp/policy.good" "$POL"
expect 0 "" "$ADM" repin || fail "repin (policy back)" "$(cat "$tmp/out")"

echo "== each refusal bites: the check taken out, its case fails =="
# mutate <python expression on s>: the installed k2sign.py, edited and
# repinned; refused when the edit changes nothing.
mutate() {
    python3 -I - "$tmp/k2sign.py.good" "$PY" "$1" <<'PY' || return 1
import sys
s = open(sys.argv[1]).read()
t = eval(sys.argv[3], {"s": s})
if t == s:
    sys.exit("the mutation changed nothing: %s" % sys.argv[3][:120])
open(sys.argv[2], "w").write(t)
PY
    expect 0 "" "$ADM" repin
}
restore() { cp "$tmp/k2sign.py.good" "$PY"; expect 0 "" "$ADM" repin; }
# bite <name> <snapshot> <case> <mutation>
bite() {
    local name="$1" snapname="$2" fn="$3" mut="$4" r
    unsnap "$snapname"
    if ! r="$(mutate "$mut" 2>&1)"; then fail "bite: $name (mutation)" "$r"; restore; return; fi
    if "$fn" > /dev/null 2>&1; then fail "bite: $name" "the case still passes with the check taken out"; else pass "bite: $name"; fi
    restore || fail "restore after $name" "$(cat "$tmp/out")"
}
bite "not named in the challenge" open19 case_not_named \
    's.replace("if asset not in sess[\"assets\"]:", "if False:")'
bite "wrong release" open19 case_release \
    's.replace("if m[\"release\"] != version:", "if False:")'
bite ".. path" open19 case_dotdot \
    's.replace("if not all(WEB_SEGMENT_RE.match(s) for s in segs):", "if False:")'
bite "test mode's accept never skips the manifest checks" open19 case_dotdot \
    's.replace("    if web_manifest_brand(asset) is not None:\n        # Content checks only", "    if ctx.test_evidence_accept():\n        return None\n    if web_manifest_brand(asset) is not None:\n        # Content checks only")'
bite "lower serial" open20 case_low_serial \
    's.replace("if last is not None and serial <= last[\"serial\"]:", "if False:")'
bite "unknown brand" open19 case_brand \
    's.replace("if m[\"brand\"] not in WEB_BRANDS:", "if False:")'
bite "U1 slot" open19 case_u1 \
    's.replace("if web_manifest_brand(asset) is not None and slot != \"u2\":", "if False:").replace("        if slot != \"u2\":\n            raise Refused(\"%s: a web-bundle manifest", "        if False:\n            raise Refused(\"%s: a web-bundle manifest")'
unsnap signed20
cmp -s "$tmp/k2sign.py.good" "$PY" && expect 0 "" "$K" status "$V2" && pass "the signer is back as installed (pins ok)" || fail "signer restored" "$(cat "$tmp/out")"

finish
