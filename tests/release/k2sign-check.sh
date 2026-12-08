#!/usr/bin/env bash
# k2sign-check.sh — `k2sign check <slot> <asset> <version> <approved asset>...`,
# the rehearsal's per-file evidence check (Kessel Steward ask, 12-07: 0.47.0's
# standalone macOS daemon was refused at Step 8.5 only in the real run,
# because a rehearsal signs nothing). The file goes through the checks `sign`
# runs before it signs, under a stand-in session made of the approval's asset
# list, and nothing else happens: no key, no session needed or counted,
# nothing registered, one audit line under audit/rehearsal.
# Test mode as k2sign-k5-apps.sh (macOS, throwaway keys, ad hoc-signed
# fixtures, K2SIGN_TEST_ANCHOR standing in for our team's anchor):
#   bash tests/release/k2sign-check.sh   (on a compute Mac: run-k2sign-tests.sh)
source "$(dirname "$0")/k2sign_fixture.sh"
ready
command -v cc >/dev/null && command -v codesign >/dev/null || { echo "FAIL: cc and codesign needed (Command Line Tools)" >&2; exit 1; }
export K2SIGN_TEST_ANCHOR='always' K2SIGN_TEST_NOTARIZED=1
STATE="$TROOT/var/k2sign/state"
LINUX=(k2-daemon-linux-aarch64 k2-daemon-linux-x86_64 k5-cli-linux-aarch64 k5-cli-linux-x86_64)
K5LIST=(K5.app.tar.gz k2-daemon-macos-aarch64 "${LINUX[@]}")
K2LIST=(K2.app.tar.gz k2-daemon-macos-aarch64 "${LINUX[@]}")

# The standalone macOS daemon, shaped as k2sign-k5-apps.sh makes it: a thin
# arm64 program, an embedded k2-ptyd and k2-export (each with its sha256,
# told apart by identifier: 7fe2abe81f), one build marker.
printf 'int main(void){return 0;}\n' > "$tmp/p.c"
cc -arch arm64 -o "$tmp/outer" "$tmp/p.c"
mkptyd() { cc -arch arm64 -o "$1" "$tmp/p.c"; codesign -f -s - -i "$2" "$1" 2>/dev/null; }
mkmac() { # <out> <ptyd> <marker version> <export>
    python3 -I - "$tmp/outer" "$@" <<'PY'
import hashlib, sys
outer, out, ptyd, mv, export = sys.argv[1:6]
b = open(outer, "rb").read()
for path in (ptyd, export):
    p = open(path, "rb").read()
    b += b"\0" * (16 - len(b) % 16) + p + hashlib.sha256(p).hexdigest().encode()
b += b"\0K2_DAEMON_BUILD v=%s os=macos arch=aarch64;" % mv.encode()
open(out, "wb").write(b)
PY
}
mkptyd "$tmp/ptyd-k2" dev.k2.app.ptyd
mkptyd "$tmp/ptyd-k5" dev.k5.app.ptyd
mkptyd "$tmp/export-k2" dev.k2.app.export
mkptyd "$tmp/export-k5" dev.k5.app.export

V=0.46.50
mkmac "$tmp/md-k5" "$tmp/ptyd-k5" "$V" "$tmp/export-k5"
mkmac "$tmp/md-k2" "$tmp/ptyd-k2" "$V" "$tmp/export-k2"
mkmac "$tmp/md-k5x" "$tmp/ptyd-k5" "$V" "$tmp/export-k2"
mkmac "$tmp/md-old" "$tmp/ptyd-k5" 0.46.49 "$tmp/export-k5"

snap() { # what a check must leave alone: sessions, the asset registry, the version's audit, the keys
    (cd "$TROOT/var/k2sign" && find state audit keys -type f ! -path 'audit/rehearsal/*' ! -name .lock 2>/dev/null | sort | while read -r f; do
        printf '%s %s\n' "$f" "$(shasum -a 256 "$f" | cut -d' ' -f1)"; done)
}

echo "== no session at all: the evidence checks alone =="
before="$(snap)"
check_in "a K5 release's daemon with K5's k2-ptyd passes" "$tmp/md-k5" 0 "check passed: k2-daemon-macos-aarch64 (U2, v$V)" \
    "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"
# stdout alone (the verb's own line goes to stderr): one JSON object, whole.
"$K" check u2 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}" < "$tmp/md-k5" > "$tmp/check.json" 2>/dev/null \
    || fail "check (stdout run) did not pass" "$(cat "$tmp/check.json")"
check 'stdout is one JSON object: ok, check, the bytes'"'"' sha256' 0 "" python3 -I -c '
import hashlib, json, sys
d = json.loads(open(sys.argv[1]).read())
want = hashlib.sha256(open(sys.argv[2], "rb").read()).hexdigest()
sys.exit(0 if d["ok"] is True and d["check"] is True and d["sha256"] == want and d["asset"] == "k2-daemon-macos-aarch64" else 1)' "$tmp/check.json" "$tmp/md-k5"
check_in "…and U1 too" "$tmp/md-k5" 0 "check passed" "$K" check u1 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"
# The 0.47.0 kind of miss: the k2-ptyd is not the approved app's.
check_in "a K5 release's daemon with K2's k2-ptyd is refused, as sign would" "$tmp/md-k2" 3 \
    "the k2-ptyd inside k2-daemon-macos-aarch64 is not signed by team" "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"
check_in "the stand-in session is the list given: a K2 list wants K2's k2-ptyd" "$tmp/md-k5" 3 \
    "the k2-ptyd inside k2-daemon-macos-aarch64 is not signed by team" "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K2LIST[@]}"
check_in "…and passes it" "$tmp/md-k2" 0 "check passed" "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K2LIST[@]}"
check_in "a K5 daemon whose k2-export is K2's is refused (the 0.47.0 rule, 7fe2abe81f)" "$tmp/md-k5x" 3 \
    "the k2-export inside k2-daemon-macos-aarch64 is not signed by team" "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"
check_in "a daemon built for another version is refused" "$tmp/md-old" 3 \
    "must carry exactly one build marker v=$V os=macos arch=aarch64" "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"
after="$(snap)"
if [ "$before" = "$after" ]; then pass "nothing under state/, the version's audit or keys/ changed"; else fail "a check changed the signer's state" "$(diff <(echo "$before") <(echo "$after"))"; fi
[ ! -e "$STATE/sessions/$V.json" ] && [ ! -e "$STATE/assets/$V.tsv" ] && [ ! -e "$AUDIT/$V" ] \
    && pass "no session, registry entry or audit folder for $V" || fail "a check left something for $V" "$(ls -R "$STATE" "$AUDIT" 2>&1 | head -20)"
R="$AUDIT/rehearsal/signatures.tsv"
[ "$(grep -c $'\tEVIDENCE-CHECK\tu[12]\tk2-daemon-macos-aarch64\t' "$R")" = 4 ] \
    && [ "$(grep -c $'\tREFUSED-EVIDENCE-CHECK\tu2\tk2-daemon-macos-aarch64\t' "$R")" = 4 ] \
    && pass "one audit line per check, under audit/rehearsal (4 passed, 4 refused)" || fail "the rehearsal audit lines" "$(cat "$R" 2>&1)"
grep -q $'\tSIGNED\t' "$R" && fail "a check wrote a SIGNED line" || pass "never a SIGNED line"

echo "== no key is read =="
mkdir -p "$tmp/keys-aside"
mv "$TROOT/var/k2sign/keys/"u*.key "$TROOT/var/k2sign/keys/"u*.pw "$tmp/keys-aside/"
[ ! -e "$TROOT/var/k2sign/keys/u1.key" ] && [ ! -e "$TROOT/var/k2sign/keys/u2.key" ] && [ -s "$tmp/keys-aside/u2.key" ] \
    && pass "the key files are away" || fail "the key files did not move" "$(ls "$TROOT/var/k2sign/keys" "$tmp/keys-aside")"
check_in "with the key files away, check still answers (and passes)" "$tmp/md-k5" 0 "check passed" \
    "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"
check "…while preflight (which signs) can't" 3 "" "$K" preflight "$V"
mv "$tmp/keys-aside/"* "$TROOT/var/k2sign/keys/"

echo "== what check refuses, as sign or the approval would =="
check_in "a Linux file: its evidence exists only once the release does" "$tmp/md-k5" 3 "compute-rehearse checks the compute builds" \
    "$K" check u2 k2-daemon-linux-x86_64 "$V" "${K5LIST[@]}"
check_in "a file not in the list given" "$tmp/md-k5" 3 "k2-daemon-macos-aarch64 is not in the approved asset list given" \
    "$K" check u2 k2-daemon-macos-aarch64 "$V" K5.app.tar.gz "${LINUX[@]}"
check_in "a list the approval would refuse (two Mac apps)" "$tmp/md-k5" 3 "one release is one Mac app: the asset list has K2 and K5" \
    "$K" check u2 k2-daemon-macos-aarch64 "$V" K2.app.tar.gz K5.app.tar.gz k2-daemon-macos-aarch64
check_in "a file the policy doesn't sign" "$tmp/md-k5" 3 "asset k2-daemon-macos-riscv64 is not signable" \
    "$K" check u2 k2-daemon-macos-riscv64 "$V" k2-daemon-macos-riscv64
check_in "a web-bundle manifest with U1" "$tmp/md-k5" 3 "a web-bundle manifest is signed with U2 only, never U1" \
    "$K" check u1 web-bundle-manifest-k5.json "$V" web-bundle-manifest-k5.json
check_in "the preflight self-test" "$tmp/md-k5" 3 "is signed by preflight only" \
    "$K" check u2 k2-preflight-self-test "$V" k2-preflight-self-test
check_in "no list: usage" "$tmp/md-k5" 2 "check <u1|u2> <asset> <version> <approved asset>" "$K" check u2 k2-daemon-macos-aarch64 "$V"
check_in "a slot that isn't one: usage" "$tmp/md-k5" 2 "slot must be u1 or u2" "$K" check u3 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"
check_in "K5_REHEARSAL set: refused like every verb" "$tmp/md-k5" 3 "K5_REHEARSAL is set" \
    env K5_REHEARSAL=1 "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"

echo "== beside a real session: never counted, and the swap rule as sign has it =="
"$K" challenge "$V" "$B1" "${K5LIST[@]}" > "$tmp/c.json" 2>"$tmp/c.err" || fail "challenge $V" "$(cat "$tmp/c.err")"
approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/c.der"
"$K" approve "$(nonce_of "$tmp/c.json")" < "$tmp/c.der" >/dev/null 2>"$tmp/c.err" || fail "approve $V" "$(cat "$tmp/c.err")"
count() { python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); print(d["count"], len(d["signed"]))' "$STATE/sessions/$V.json"; }
c0="$(count)"
check_in "check under an open session" "$tmp/md-k5" 0 "check passed" "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"
[ "$(count)" = "$c0" ] && [ "$c0" = "0 0" ] && pass "the session's count is untouched (0)" || fail "the session's count moved" "$c0 -> $(count)"
check_in "sign then signs the same bytes" "$tmp/md-k5" 0 "" "$K" sign u2 k2-daemon-macos-aarch64 "$V" raw
[ "$(count)" = "1 1" ] && pass "…and only sign counts (1)" || fail "count after sign" "$(count)"
check_in "check of the signed bytes again: passes" "$tmp/md-k5" 0 "check passed" "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"
check_in "check of other bytes for a signed asset: the real run's REFUSED-SWAP" "$tmp/md-k2" 3 "the real run would refuse these bytes (REFUSED-SWAP)" \
    "$K" check u2 k2-daemon-macos-aarch64 "$V" "${K5LIST[@]}"
[ "$(count)" = "1 1" ] && pass "still 1 after the checks" || fail "count after checks" "$(count)"

finish
