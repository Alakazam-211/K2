#!/usr/bin/env bash
# k2sign-s2.sh — prd-signing-user-v1 S2 acceptance (the approval), plus the
# release side through the signer (sign-updater.sh K2_SIGNER=k2sign,
# sign-approve.sh), in test mode: macOS, throwaway keys, an openssl P-256
# key standing in for the Secure Enclave one (the signer can't tell: both
# are DER ECDSA over SHA-256, S0 (c)). The real Touch ID run is S2-6, in
# the sitting.
#   bash tests/release/k2sign-s2.sh
source "$(dirname "$0")/k2sign_fixture.sh"
ready
NOW="$(date +%s)"
export K2SIGN_TEST_NOW="$NOW"
ASSETS=(K2.app.tar.gz k2-daemon-linux-aarch64 k2-daemon-linux-x86_64 k2-daemon-macos-aarch64)
U2_ID="$(python3 -I -c 'import base64,sys; print(base64.b64decode(sys.argv[1])[2:10][::-1].hex().upper())' "$U2_LINE")"
/usr/bin/openssl ecparam -name prime256v1 -genkey -noout -out "$tmp/keys/other.key" 2>/dev/null
printf 'x\nx\n' | "$MINISIGN" -G -p "$tmp/keys/other.pub" -s "$tmp/keys/other.minisign.key" >/dev/null 2>&1

# challenge_ok <version> <base> <args...> → $tmp/c.json
challenge_ok() {
    "$K" challenge "$@" > "$tmp/c.json" 2>"$tmp/c.err" || { echo "challenge failed: $(cat "$tmp/c.err")" >&2; return 1; }
}

echo "== a challenge is the signer's own canonical JSON =="
challenge_ok 0.46.6 "$B1" "${ASSETS[@]}"
python3 -I - "$tmp/c.json" "$B1" <<'PY' && pass "challenge fields: version, base, sorted assets, slots, windows false, max, 12 h expiry, nonce" || fail "challenge fields" "$(cat "$tmp/c.json")"
import json, sys
t = open(sys.argv[1]).read(); c = json.loads(t)
assert t == json.dumps(c, sort_keys=True, separators=(",", ":")), "not canonical"
assert c["kind"] == "k2-release-approval" and c["version"] == "0.46.6" and c["base_commit"] == sys.argv[2]
assert c["assets"] == sorted(c["assets"]) and len(c["assets"]) == 4 and c["slots"] == ["u1", "u2"]
assert c["windows"] is False and c["reapproval"] is False and c["max_signatures"] == 12
assert len(c["nonce"]) == 32
PY
N1="$(nonce_of "$tmp/c.json")"

echo "== S2-1: an approval by another key =="
approve_with "$tmp/keys/other.key" "$tmp/c.json" "$tmp/bad.der"
check_in "S2-1 another P-256 key's signature" "$tmp/bad.der" 3 "approval signature does not verify" "$K" approve "$N1"
grep -q $'\tREFUSED-APPROVAL\t' "$AUDIT/0.46.6/signatures.tsv" && pass "the refused approval is in the audit log" || fail "refused-approval audit"

echo "== an approval for the wrong version or assets (a challenge edited after issue) =="
python3 -I -c 'import sys; t=open(sys.argv[1]).read(); open(sys.argv[2],"w").write(t.replace("0.46.6","0.47.0"))' "$tmp/c.json" "$tmp/c-ver.json"
approve_with "$tmp/keys/approver.key" "$tmp/c-ver.json" "$tmp/ver.der"
check_in "a signature over another version's text" "$tmp/ver.der" 3 "approval signature does not verify" "$K" approve "$N1"
python3 -I -c 'import sys; t=open(sys.argv[1]).read(); open(sys.argv[2],"w").write(t.replace("\"K2.app.tar.gz\",",""))' "$tmp/c.json" "$tmp/c-as.json"
approve_with "$tmp/keys/approver.key" "$tmp/c-as.json" "$tmp/as.der"
check_in "a signature over another asset list" "$tmp/as.der" 3 "approval signature does not verify" "$K" approve "$N1"
: > "$tmp/empty"
check_in "no signature at all" "$tmp/empty" 3 "no approval signature on stdin" "$K" approve "$N1"
check "a nonce the signer never issued" 3 "unknown challenge" "$K" approve "0123456789abcdef0123456789abcdef"
check "a malformed nonce is usage" 2 "approve <nonce>" "$K" approve "../../etc/passwd"

echo "== the right approval opens the session =="
approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/good.der"
check_in "approve" "$tmp/good.der" 0 "approved until" "$K" approve "$N1"
check "S2-6 (test mode) status shows the session" 0 '"valid": true' "$K" status 0.46.6
python3 -I - "$tmp/out" "$NOW" <<'PY' && pass "status: the approved asset list, base and a 12 h expiry" || fail "status fields" "$(cat "$tmp/out")"
import json, sys, time, calendar
d = json.loads(open(sys.argv[1]).read().strip().splitlines()[-1])
s = d["session"]
assert s["assets"] == ["K2.app.tar.gz", "k2-daemon-linux-aarch64", "k2-daemon-linux-x86_64", "k2-daemon-macos-aarch64"]
exp = calendar.timegm(time.strptime(s["expires"], "%Y-%m-%dT%H:%M:%SZ"))
assert exp == int(sys.argv[2]) + 12 * 3600, (exp, sys.argv[2])
assert d["last_version"] == "0.46.6" and s["by"] == "mac-legacy:credential:host"
PY
grep -q $'\tAPPROVED\t' "$AUDIT/0.46.6/signatures.tsv" && pass "APPROVED is in the audit log" || fail "approved audit"

echo "== S2-2: single use, 15 minutes =="
check_in "S2-2 reusing a nonce" "$tmp/good.der" 3 "challenge already used" "$K" approve "$N1"
challenge_ok 0.46.7 "$B1" K2.app.tar.gz
N2="$(nonce_of "$tmp/c.json")"; approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/n2.der"
K2SIGN_TEST_NOW=$((NOW + 16 * 60)) expect 3 "challenge expired" "$K" approve "$N2" < "$tmp/n2.der" > "$tmp/r" \
    && pass "S2-2 an expired challenge (16 min)" || fail "S2-2 expired" "$(cat "$tmp/r")"

echo "== S2-3: versions only go up =="
check "S2-3 a challenge for an older version" 3 "0.46.5 is not newer than 0.46.6" "$K" challenge 0.46.5 "$B1" K2.app.tar.gz
check "admin break-glass can't go back either" 3 "0.46.5 is not newer than 0.46.6" "$ADM" approve 0.46.5 "$B1" K2.app.tar.gz

echo "== S2-4: one session per version =="
check "S2-4 a second approval without --reapprove" 3 "already has an approved session" "$K" challenge 0.46.6 "$B1" "${ASSETS[@]}"
check "S2-4 --reapprove with another base commit" 3 "base commit differs" "$K" challenge 0.46.6 "$B2" "${ASSETS[@]}" --reapprove
check "--reapprove with no earlier session" 3 "no earlier session" "$K" challenge 0.46.9 "$B1" K2.app.tar.gz --reapprove

echo "== signing inside the session (the S3 checks stubbed by the test) =="
export K2SIGN_TEST_EVIDENCE=accept
printf 'linux daemon v1\n' > "$tmp/d1"; printf 'linux daemon v2 (swapped)\n' > "$tmp/d2"
check_in "u2 signs an approved asset" "$tmp/d1" 0 "" "$K" sign u2 k2-daemon-linux-x86_64 0.46.6 raw
cp "$tmp/out" "$tmp/d1.sig2"
"$MINISIGN" -V -P "$U2_LINE" -m "$tmp/d1" -x "$tmp/d1.sig2" -q && pass "it verifies with the pinned U2" || fail "u2 verify"
check_in "u1 signs the same bytes (b64)" "$tmp/d1" 0 "" "$K" sign u1 k2-daemon-linux-x86_64 0.46.6 b64
python3 -I -c 'import base64,sys; sys.stdout.write(base64.b64decode(open(sys.argv[1]).read()).decode())' "$tmp/out" > "$tmp/d1.sig"
"$MINISIGN" -V -P "$U1_LINE" -m "$tmp/d1" -x "$tmp/d1.sig" -q && pass "the b64 U1 signature decodes and verifies with the pinned U1" || fail "u1 verify"
grep -q "file:k2-daemon-linux-x86_64$" "$tmp/d1.sig" && ! grep -q "version:" "$tmp/d1.sig" \
    && pass "U1's trusted comment: file only (the bridge form)" || fail "u1 comment" "$(sed -n 3p "$tmp/d1.sig")"
grep -q $'\tfile:k2-daemon-linux-x86_64\tversion:0.46.6$' "$tmp/d1.sig2" && pass "U2's trusted comment: file + version" || fail "u2 comment"
check_in "an asset outside the session's list" "$tmp/d1" 3 "is not in 0.46.6's approved asset list" "$K" sign u1 setup.exe 0.46.6 raw
check_in "another version than the session's" "$tmp/d1" 3 "no approved signing session for 0.46.8" "$K" sign u2 k2-daemon-linux-x86_64 0.46.8 raw
check_in "REFUSED-SWAP: same asset, other bytes" "$tmp/d2" 3 "REFUSED-SWAP: k2-daemon-linux-x86_64 already signed as $(shasum -a 256 "$tmp/d1" | awk '{print $1}')" "$K" sign u2 k2-daemon-linux-x86_64 0.46.6 raw
grep -q $'\tREFUSED-SWAP\tu2\tk2-daemon-linux-x86_64\t' "$AUDIT/0.46.6/signatures.tsv" && pass "REFUSED-SWAP is in the audit log" || fail "swap audit"
before="$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["count"])' "$TROOT/var/k2sign/state/sessions/0.46.6.json")"
check_in "re-signing the same bytes" "$tmp/d1" 0 "" "$K" sign u2 k2-daemon-linux-x86_64 0.46.6 raw
after="$(python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["count"])' "$TROOT/var/k2sign/state/sessions/0.46.6.json")"
[ "$before" = "$after" ] && pass "re-signing the same bytes doesn't count against the limit" || fail "count" "$before -> $after"
K2SIGN_TEST_NOW=$((NOW + 12 * 3600 + 60)) expect 3 "the signing session for 0.46.6 expired" "$K" sign u2 k2-daemon-linux-aarch64 0.46.6 raw < "$tmp/d1" > "$tmp/r" \
    && pass "an expired session (12 h + 1 min)" || fail "expired session" "$(cat "$tmp/r")"
# The limit: a one-asset session allows 1×2+4 = 6 signatures.
"$ADM" approve 0.46.10 "$B1" k2-daemon-macos-aarch64 >/dev/null 2>"$tmp/e" || fail "admin approve" "$(cat "$tmp/e")"
grep -q $'\tAPPROVED-BY-ADMIN\t' "$AUDIT/0.46.10/signatures.tsv" && pass "break-glass: APPROVED-BY-ADMIN in the audit log" || fail "admin audit"
printf 'mac daemon\n' > "$tmp/m"
python3 -I - "$TROOT/var/k2sign/state/sessions/0.46.10.json" <<'PY'
import json, sys
p = sys.argv[1]; s = json.load(open(p)); s["count"] = s["max_signatures"]; open(p, "w").write(json.dumps(s))
PY
check_in "the session's signature limit (a belt behind one-sha-per-asset)" "$tmp/m" 3 "reached its 6 signatures" "$K" sign u2 k2-daemon-macos-aarch64 0.46.10 raw
unset K2SIGN_TEST_EVIDENCE

echo "== Windows only when the approval names it =="
check "a Windows setup without --windows" 3 "Windows setup not approved for 0.46.11" "$K" challenge 0.46.11 "$B1" K2.app.tar.gz setup.exe
check "--windows without a setup" 3 "--windows without a Windows setup" "$K" challenge 0.46.11 "$B1" K2.app.tar.gz --windows
challenge_ok 0.46.11 "$B1" K2.app.tar.gz setup.exe K2_0.46.11_x64-setup.exe --windows
grep -q '"windows":true' "$tmp/c.json" && pass "a --windows challenge says windows: true (the prompt shows it)" || fail "windows challenge"

echo "== release side: sign-updater.sh through the signer =="
export K2_UPDATER_SRC_ROOT="$TREE" K2_RELEASE_AUDIT_DIR="$tmp/home-audit" HOME="$tmp/home"
sbin="$tmp/sbin"; mkdir -p "$sbin"
# A security stub: items listed in $STUB_ITEMS "exist".
cat > "$sbin/security" <<'SH'
#!/bin/sh
[ "$1" = find-generic-password ] || exit 1
svc=""; while [ $# -gt 0 ]; do [ "$1" = -s ] && svc="$2"; shift; done
case " ${STUB_ITEMS:-} " in *" $svc "*) exit 0 ;; esac
exit 44
SH
chmod +x "$sbin/security"
export PATH="$sbin:$PATH" STUB_ITEMS=""
lib() { bash -c 'source "$1"; shift; "$@"' _ "$TREE/scripts/lib/sign-updater.sh" "$@"; }
challenge_ok 0.46.12 "$B1" "${ASSETS[@]}"
approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/r.der"
"$K" approve "$(nonce_of "$tmp/c.json")" < "$tmp/r.der" >/dev/null 2>&1 || fail "release-side session"
check "k2u_preflight (k2sign) ok" 0 "matching this tree" lib k2u_preflight 0.46.12
printf 'app tarball\n' > "$tmp/app.tgz"
check "k2u_sign without evidence: the signer refuses, k2u_sign fails" 1 "K2.app.tar.gz does not extract" lib k2u_sign u2 "$tmp/app.tgz" K2.app.tar.gz 0.46.12 "$tmp/app.sig2" raw
[ ! -e "$tmp/app.sig2" ] && pass "no signature file was written" || fail "sig written on refusal"
export K2SIGN_TEST_EVIDENCE=accept
check "k2u_sign u2 via k2sign" 0 "via k2sign" lib k2u_sign u2 "$tmp/app.tgz" K2.app.tar.gz 0.46.12 "$tmp/app.sig2" raw
check "k2u_sign u1 via k2sign (b64)" 0 "via k2sign" lib k2u_sign u1 "$tmp/app.tgz" K2.app.tar.gz 0.46.12 "$tmp/app.sig" b64
check "k2u_verify_u2 on it (what 0.46.6+ installs check)" 0 "" lib k2u_verify_u2 "$tmp/app.tgz" "$tmp/app.sig2" K2.app.tar.gz 0.46.12
check "k2u_verify_u1 on it (the bridge)" 0 "" lib k2u_verify_u1 "$tmp/app.tgz" "$tmp/app.sig" K2.app.tar.gz
grep -q "_k2sign (copy; the real log is /var/k2sign/audit/0.46.12)" "$tmp/home-audit/0.46.12/signatures.tsv" \
    && pass "the release side keeps a marked COPY of the audit line" || fail "audit copy" "$(cat "$tmp/home-audit/0.46.12/signatures.tsv")"
# The source tree disagreeing with the signer's pinned keys is an alarm.
cp "$TREE/crates/k2-release-keys/src/lib.rs" "$tmp/lib.rs.bak"
fixture_keys "$U1_LINE" "$(sed -n 2p "$tmp/keys/other.pub")" "$U3_LINE"
check "k2u_preflight: the tree's U2 is not the signer's" 1 "the signer's pinned U2 is $U2_ID" lib k2u_preflight 0.46.12
check "k2u_sign: a tree without this Mac's key signs nothing" 1 "is not one of the source tree's primary keys" lib k2u_sign u2 "$tmp/app.tgz" K2.app.tar.gz 0.46.12 "$tmp/x.sig2" raw
cp "$tmp/lib.rs.bak" "$TREE/crates/k2-release-keys/src/lib.rs"
unset K2SIGN_TEST_EVIDENCE
mkdir -p "$HOME/.k2-updater"; : > "$HOME/.k2-updater/k2-updater-u2.key"
check "preflight refuses while ~/.k2-updater still holds a key" 1 ".k2-updater/k2-updater-u2.key" lib k2u_preflight 0.46.12
rm -rf "$HOME/.k2-updater"
STUB_ITEMS="k2-updater-signing-u1" expect 1 "keychain:k2-updater-signing-u1" lib k2u_preflight 0.46.12 > "$tmp/r" \
    && pass "preflight refuses while a stopgap keychain item exists" || fail "keychain item" "$(cat "$tmp/r")"
printf 'TAURI_SIGNING_PRIVATE_KEY_PASSWORD=x\n' > "$TREE/.env"
check "preflight refuses while the checkout's .env has TAURI_SIGNING_*" 1 ".env:TAURI_SIGNING_*" lib k2u_preflight 0.46.12
rm -f "$TREE/.env"
K2_SIGNER=vault expect 1 "K2_SIGNER must be k2sign or keychain" lib k2u_preflight 0.46.12 > "$tmp/r" && pass "an unknown K2_SIGNER is refused" || fail "K2_SIGNER" "$(cat "$tmp/r")"

mkdir -p "$tmp/cdir"
# S3b: --from-dir under k2sign goes to the signer's own receipt checks
# (tests/release/k2sign-s3b.sh); it is no longer refused up front.
check "S3-9 sign-daemon.sh --from-dir under k2sign: no up-front refusal (S3b)" 1 "k2-daemon-linux-x86_64 (+ .sha256) not in $tmp/cdir" \
    bash "$REPO/scripts/sign-daemon.sh" 0.46.12 --dry --from-dir "$tmp/cdir" --compute-verdict "$tmp/cdir" --manifest "$tmp/cdir/m.json" --out "$tmp/cdir/o"
grep -q "not signable through k2sign" "$tmp/out" && fail "S3b: the old refusal is gone" "$(cat "$tmp/out")" || pass "S3b: the old refusal is gone"

echo "== two signing Macs: the tree lists U2b (the other Mac) first; this Mac signs with its own key =="
printf 'y\ny\n' | "$MINISIGN" -G -p "$tmp/keys/u2b.pub" -s "$tmp/keys/u2b.key" >/dev/null 2>&1
U2B_LINE="$(sed -n 2p "$tmp/keys/u2b.pub")"
cp "$TREE/crates/k2-release-keys/src/lib.rs" "$tmp/lib.rs.one"
fixture_keys "$U1_LINE" "$U2_LINE" "$U3_LINE" "$U2B_LINE"
check "k2u_slot_key_id u2 = THIS Mac's key, not the tree's first primary" 0 "$U2_ID" lib k2u_slot_key_id u2
export K2SIGN_TEST_EVIDENCE=accept
# 0.46.12's session (above) is still open; same bytes may be signed again.
check "k2u_preflight with two primaries" 0 "matching this tree" lib k2u_preflight 0.46.12
check "k2u_sign u2 with two primaries in the tree" 0 "via k2sign" lib k2u_sign u2 "$tmp/app.tgz" K2.app.tar.gz 0.46.12 "$tmp/two.sig2" raw
check "what installs check: either primary verifies" 0 "" lib k2u_verify_u2 "$tmp/app.tgz" "$tmp/two.sig2" K2.app.tar.gz 0.46.12
unset K2SIGN_TEST_EVIDENCE
fixture_keys "$U1_LINE" "$U2B_LINE" "$U3_LINE"
check "a tree that dropped this Mac's key: preflight refuses" 1 "is not one of the source tree's primary keys" lib k2u_preflight 0.46.12
cp "$tmp/lib.rs.one" "$TREE/crates/k2-release-keys/src/lib.rs"

echo "== the ceremony writes 2 primaries + the backup into all four verifier copies =="
pk="$tmp/pkroot"; mkdir -p "$pk/crates/k2-release-keys/src" "$pk/scripts" "$pk/src-tauri" "$pk/cli"
cp "$REPO/crates/k2-release-keys/src/lib.rs" "$pk/crates/k2-release-keys/src/lib.rs"
cp "$REPO/cli/k2" "$pk/cli/k2"; cp "$REPO/scripts/install-daemon.sh" "$pk/scripts/"; cp "$REPO/src-tauri/tauri.conf.json" "$pk/src-tauri/"
check "pubkeys <U2> <U2b> <U3>" 0 "(primary) and" bash "$REPO/scripts/updater-key-ceremony.sh" pubkeys --root "$pk" "$U2_LINE" "$U2B_LINE" "$U3_LINE"
python3 -I - "$pk" "$U2_LINE" "$U2B_LINE" "$U3_LINE" <<'PY' && pass "lib.rs: U2 primary, U2b primary, U3 backup; cli/k2 + install-daemon.sh list all three; tauri.conf.json carries U2" || fail "3-key pubkeys"
import base64, json, re, sys
root, u2, u2b, u3 = sys.argv[1:5]
lib = open(root + "/crates/k2-release-keys/src/lib.rs").read()
got = re.findall(r'role: "([a-z]+)",\s*key_id: "([0-9A-F]{16})",\s*public_key_b64: "([^"]+)"', lib)
assert [(r, k) for r, _, k in got] == [("primary", u2), ("primary", u2b), ("backup", u3)], got
for f, var in (("cli/k2", "_DAEMON_UPDATE_PUBKEYS"), ("scripts/install-daemon.sh", "K2_DAEMON_PUBKEYS")):
    v = re.search(r'^%s="([^"]*)"$' % var, open(root + "/" + f).read(), re.M).group(1)
    assert v.split() == [u2, u2b, u3], (f, v)
pk = json.load(open(root + "/src-tauri/tauri.conf.json"))["plugins"]["updater"]["pubkey"]
assert base64.b64decode(pk).decode().splitlines()[1] == u2
PY
# The 0.46.6 plan: U2 + U3 first, U2b added in a later release on the same tree.
pk2="$tmp/pkroot2"; mkdir -p "$pk2/crates/k2-release-keys/src" "$pk2/scripts" "$pk2/src-tauri" "$pk2/cli"
cp "$REPO/crates/k2-release-keys/src/lib.rs" "$pk2/crates/k2-release-keys/src/lib.rs"
cp "$REPO/cli/k2" "$pk2/cli/k2"; cp "$REPO/scripts/install-daemon.sh" "$pk2/scripts/"; cp "$REPO/src-tauri/tauri.conf.json" "$pk2/src-tauri/"
check "pubkeys <U2> <U3> (one Mac first)" 0 "(primary) and" bash "$REPO/scripts/updater-key-ceremony.sh" pubkeys --root "$pk2" "$U2_LINE" "$U3_LINE"
check "later: pubkeys <U2> <U2b> <U3> on that tree (the Tauri key stays U2)" 0 "(primary) and" bash "$REPO/scripts/updater-key-ceremony.sh" pubkeys --root "$pk2" "$U2_LINE" "$U2B_LINE" "$U3_LINE"
grep -q "\"$U2B_LINE\"" "$pk2/crates/k2-release-keys/src/lib.rs" && grep -q "^K2_DAEMON_PUBKEYS=\"$U2_LINE $U2B_LINE $U3_LINE\"\$" "$pk2/scripts/install-daemon.sh" \
    && pass "the U2b step lands in every verifier copy" || fail "two-step pubkeys"
cp "$pk2/cli/k2" "$tmp/cli.before"
check "an identical run succeeds and changes nothing (idempotent)" 0 "nothing to change" bash "$REPO/scripts/updater-key-ceremony.sh" pubkeys --root "$pk2" "$U2_LINE" "$U2B_LINE" "$U3_LINE"
cmp -s "$tmp/cli.before" "$pk2/cli/k2" && pass "the identical run left the copies untouched" || fail "identical run wrote"
check "pubkeys refuses a repeated key" 1 "every key must be a different key" bash "$REPO/scripts/updater-key-ceremony.sh" pubkeys --root "$tmp/pkroot" "$U2_LINE" "$U2_LINE" "$U3_LINE"
REAL_U1="$(sed -n 's/^pub const LEGACY_UPDATER_KEY_B64: &str = "\(.*\)";/\1/p' "$REPO/crates/k2-release-keys/src/lib.rs")"
check "pubkeys refuses U1 (the real retired key) as a key" 1 "retired key" bash "$REPO/scripts/updater-key-ceremony.sh" pubkeys --root "$tmp/pkroot" "$REAL_U1" "$U2B_LINE" "$U3_LINE"

echo "== sign-approve.sh: Step 1.55 =="
sa() { bash -c 'source "$1"; source "$2"; shift 2; "$@"' _ "$TREE/scripts/lib/sign-updater.sh" "$TREE/scripts/lib/sign-approve.sh" "$@"; }
helper="$tmp/helper.sh"
cat > "$helper" <<SH
#!/bin/sh
# K2 Release Approve stand-in: signs the challenge with the test approver key.
c=""; o=""
while [ \$# -gt 0 ]; do case "\$1" in --challenge) c="\$2"; shift ;; --out) o="\$2"; shift ;; esac; shift; done
echo "\$c" >> "$tmp/helper.calls"
/usr/bin/openssl dgst -sha256 -sign "$tmp/keys/approver.key" -out "\$o" "\$c"
SH
chmod +x "$helper"
export K2SA_HELPER="$helper"
check "a new release: one approval" 0 "signing session" sa k2sa_open_session 0.46.13 "$B1" "${ASSETS[@]}"
grep -q '"$open_cmd" -W -n -a "$app" --args --challenge "$cf" --out "$of" --timeout "$limit"' "$TREE/scripts/lib/sign-approve.sh" \
    && grep -q '"$helper" --challenge "$cf" --out "$of" --timeout "$limit"' "$TREE/scripts/lib/sign-approve.sh" \
    && pass "Step 1.55 gives the app the watchdog's limit as --timeout (the sheet closes when the watchdog fires)" || fail "helper --timeout wiring"
[ "$(wc -l < "$tmp/helper.calls" | tr -d ' ')" = 1 ] && pass "the helper ran once" || fail "helper calls"
check "a resumed run reuses the valid session (no prompt)" 0 "using 0.46.13's approved signing session" sa k2sa_open_session 0.46.13 "$B1" "${ASSETS[@]}"
[ "$(wc -l < "$tmp/helper.calls" | tr -d ' ')" = 1 ] && pass "no second prompt" || fail "helper called again"
# A session that signed nothing is replaced instead (k2sign-replace-session.sh);
# once it signed something, other parameters stop loudly.
printf 'signed under 0.46.13\n' > "$tmp/s13"
K2SIGN_TEST_EVIDENCE=accept "$K" sign u2 k2-daemon-linux-x86_64 0.46.13 raw < "$tmp/s13" > /dev/null 2>"$tmp/e" || fail "sign under 0.46.13" "$(cat "$tmp/e")"
check "a session (that signed) with other parameters: stop loudly" 1 "already has an approved session with different parameters" sa k2sa_open_session 0.46.13 "$B2" "${ASSETS[@]}"
check "…and with another asset list" 1 "Investigate before re-approving" sa k2sa_open_session 0.46.13 "$B1" K2.app.tar.gz
K2SIGN_TEST_NOW=$((NOW + 13 * 3600)) expect 0 "RE-APPROVE" sa k2sa_open_session 0.46.13 "$B1" "${ASSETS[@]}" > "$tmp/r" \
    && pass "an expired session asks to RE-APPROVE (same base)" || fail "reapprove" "$(cat "$tmp/r")"
[ "$(wc -l < "$tmp/helper.calls" | tr -d ' ')" = 2 ] && pass "the re-approval prompted once more" || fail "reapprove calls"
cat > "$tmp/cancel.sh" <<SH
#!/bin/sh
o=""; while [ \$# -gt 0 ]; do [ "\$1" = --out ] && o="\$2"; shift; done
echo "Authentication canceled." > "\$o.err"
SH
chmod +x "$tmp/cancel.sh"
K2SA_HELPER="$tmp/cancel.sh" expect 1 "No signing approval (Authentication canceled.) — nothing was built. Re-run: ./scripts/release.sh 0.46.14" \
    sa k2sa_open_session 0.46.14 "$B1" "${ASSETS[@]}" > "$tmp/r" && pass "a cancelled Touch ID: the reason and the re-run line" || fail "cancel" "$(cat "$tmp/r")"
cat > "$tmp/wrongkey.sh" <<SH
#!/bin/sh
c=""; o=""
while [ \$# -gt 0 ]; do case "\$1" in --challenge) c="\$2"; shift ;; --out) o="\$2"; shift ;; esac; shift; done
/usr/bin/openssl dgst -sha256 -sign "$tmp/keys/other.key" -out "\$o" "\$c"
SH
chmod +x "$tmp/wrongkey.sh"
K2SA_HELPER="$tmp/wrongkey.sh" expect 1 "the signer did not accept the approval" sa k2sa_open_session 0.46.15 "$B1" "${ASSETS[@]}" > "$tmp/r" \
    && pass "a helper that signs with another key: refused by the signer" || fail "wrong key helper" "$(cat "$tmp/r")"

echo "== S2-5: the watchdog (helper = sleep 99999, 1 minute) =="
printf '#!/bin/sh\nexec sleep 99999\n' > "$tmp/sleep.sh"; chmod +x "$tmp/sleep.sh"
t0="$(date +%s)"
K2SA_HELPER="$tmp/sleep.sh" K2_SIGN_APPROVE_TIMEOUT_MIN=1 expect 1 \
    "No signing approval (timed out after 1 min) — nothing was built. Re-run: ./scripts/release.sh 0.46.16" \
    sa k2sa_open_session 0.46.16 "$B1" "${ASSETS[@]}" > "$tmp/r" && rc=0 || rc=1
t1="$(date +%s)"
[ "$rc" = 0 ] && [ $((t1 - t0)) -le 90 ] && pass "S2-5 exit 1 within 90 s ($((t1 - t0)) s) with the re-run line" || fail "S2-5 watchdog" "$(cat "$tmp/r") ($((t1 - t0)) s)"
pgrep -f "$tmp/sleep.sh" >/dev/null && fail "the helper still runs after the watchdog" || pass "the watchdog killed the helper"
# An approval app built before --timeout never reaches a release: Step 1.55 refuses it before opening it.
old="$tmp/Old Approve.app/Contents/MacOS"; mkdir -p "$old"
printf '#!/bin/sh\necho "K2 Release Approve: usage: --enrol | --challenge <file> --out <file>" >&2\nexit 1\n' > "$old/K2 Release Approve"; chmod +x "$old/K2 Release Approve"
env -u K2SA_HELPER -u K2_SIGN_APPROVE_CMD K2_SIGN_APPROVE_APP="$tmp/Old Approve.app" bash -c 'source "$1"; source "$2"; shift 2; "$@"' _ \
    "$TREE/scripts/lib/sign-updater.sh" "$TREE/scripts/lib/sign-approve.sh" k2sa_open_session 0.46.17 "$B1" "${ASSETS[@]}" > "$tmp/r" 2>&1 && rc=0 || rc=$?
[ "$rc" = 1 ] && grep -q "is too old (no --timeout)" "$tmp/r" && grep -q "bash scripts/k2sign/approve/build.sh" "$tmp/r" \
    && pass "Step 1.55 refuses an approval app without --timeout (and says how to rebuild)" || fail "old app" "rc=$rc $(cat "$tmp/r")"
printf '#!/bin/sh\n[ "$1" = --capabilities ] && echo "k2-release-approve 2 timeout replace key-dir" && exit 0\nexit 7\n' > "$old/K2 Release Approve"
env -u K2SA_HELPER -u K2_SIGN_APPROVE_CMD bash -c 'source "$1"; source "$2"; shift 2; k2sa_app_current "$@"' _ \
    "$TREE/scripts/lib/sign-updater.sh" "$TREE/scripts/lib/sign-approve.sh" "$tmp/Old Approve.app" \
    && pass "a build that lists timeout passes the check" || fail "current app check"
# Default watchdog timeout matches scripts/k2sign/policy challenge_minutes (15 min = 900 s).
[ "$(env -u K2_SIGN_APPROVE_TIMEOUT_MIN bash -c 'source "$1"; k2sa_limit' _ "$TREE/scripts/lib/sign-approve.sh")" = 900 ] \
    && pass "default K2_SIGN_APPROVE_TIMEOUT_MIN is 15 min (900 s), matching policy challenge_minutes" \
    || fail "default k2sa_limit"
# release.sh: approve-at-start (Option A, 0.47.4 tooling):
# - scripts/release-exceptions.tsv loads (setting K2RN_MAC_X64 / K2RN_LINUX_DEFERRED /
#   K2_LINUX_BUILDS) strictly BEFORE K2_SIGN_ASSETS is built and BEFORE k2sa_open_session;
# - fast local preflights and remote compute gate submission run BEFORE the approval
#   (inside SKIP_BUILD block 0, so resumed runs skip them);
# - waiting on Step 0.5 / 0.6 gates, the Step 1 bump, Step 1.5 whatsnew build, Step 1.6c
#   and every build/sign/notarize/publish step run strictly AFTER the approval (a resumed
#   run's bump too, by every way it can be called), and the gates are in before anything
#   goes to Apple, gets an update or Windows signature, is tagged or published;
# - the approval sits outside both SKIP_BUILD blocks (K2_RELEASE_RESUME reaches it before
#   and after Step 8.9's release commit) and its failure exits 1.
python3 -I - "$REPO/scripts/release.sh" <<'PY' && pass "release.sh: exceptions + fast preflights + remote submit before approval; gate wait/0.6/bump/build/sign/publish after; outside SKIP_BUILD; exits 1 on failure" || fail "release.sh order"
import glob, os, re, sys
s = open(sys.argv[1]).read()
def at(needle):
    assert s.count(needle) == 1, (needle, s.count(needle))
    return s.index(needle)
approve = at('k2sa_open_session "$VERSION" "$K2_SIGN_BASE" "${K2_SIGN_ASSETS[@]}" || exit 1')
assets  = at('K2_SIGN_ASSETS=("$K2RN_APP_TARBALL" k2-daemon-macos-aarch64)')
# Steward check #1: release-exceptions.tsv loads (and commits/applies to K2RN_MAC_X64 &
# K2_LINUX_BUILDS) strictly before K2_SIGN_ASSETS is built and before k2sa_open_session.
for ex in (
    'k2rn_load "$PROJECT_DIR" "$VERSION" || exit 1',
    'k2rn_exceptions_committed "$PROJECT_DIR" || exit 1',
    'K2_LINUX_BUILDS=deferred',
):
    assert at(ex) < assets < approve, ("release-exceptions must load before K2_SIGN_ASSETS and approval", ex)
# Fast local preflights + non-blocking remote gate submit come BEFORE the approval.
before = [
    'k2_rust_pin_check',
    'bash "$PROJECT_DIR/scripts/sign-daemon.sh" --preflight "$VERSION"',
    'bash "$PROJECT_DIR/scripts/sign-root-helper.sh" --preflight',
    'bash "$PROJECT_DIR/scripts/sign-k2-node.sh" --preflight',
    'bash "$PROJECT_DIR/scripts/sign-app-engine.sh" --preflight',
    'else bash scripts/ci/trust-dialog-wording.sh',
    'k2rg_submit_all || k2rg_submit_rc=$?',
]
for b in before:
    assert at(b) < approve, ("must come before the approval", b)
# First copy of the private-names gate (a second runs right before push) comes before approval.
assert s.index('else K2_PRIVATE_NAMES_REQUIRED=1 bash scripts/private-docs-gate.sh') < approve
# Read-only WHATS_NEW check comes before approval; mutating whatsnew.sh build comes after.
assert s.index('bash scripts/whatsnew.sh check "${VERSION}"') < approve
# One copy sits in k2_release_resume_bump_once, defined above the approval for resumed runs:
# what counts there is when it runs, so every way to it is followed to the top level.
RESUME_BUMP = 'k2_release_resume_bump_once'
APPROVE = 'k2sa_open_session "$VERSION" "$K2_SIGN_BASE" "${K2_SIGN_ASSETS[@]}" || exit 1'
WN_BUILD = r'bash scripts/whatsnew\.sh build "\$\{VERSION\}"'
def shell_lines(src):
    """[(offset, the function it's in or None, text)], comment lines left out."""
    out, fn, pos = [], None, 0
    for line in src.splitlines(True):
        m = re.match(r'([A-Za-z_][A-Za-z0-9_]*)\(\)\s*\{', line)
        if m:
            fn = m.group(1)
            out.append((pos, fn, line[m.end():]))
            if line.rstrip().endswith('}'):  # a one-line function
                fn = None
        elif fn and re.match(r'\}', line):
            fn = None
        elif not line.lstrip().startswith('#'):
            out.append((pos, fn, line))
        pos += len(line)
    return out
def ways_to(name, rel, libs):
    """Every top-level line of release.sh that can end in a call of <name>: a call, a trap,
    or a call of a function that gets there. A library's top level counts as offset 0: it
    runs when release.sh sources it."""
    code = [(pos, fn, t) for pos, fn, t in shell_lines(rel)]
    code += [(0, fn, t) for lib in libs for _, fn, t in shell_lines(lib)]
    seen, todo, found = set(), [name], []
    while todo:
        f = todo.pop()
        if f in seen:
            continue
        seen.add(f)
        for pos, fn, t in code:
            if fn != f and re.search(r'(?<![A-Za-z0-9_./-])%s(?![A-Za-z0-9_./-])' % re.escape(f), t):
                if fn is None:
                    found.append((pos, t.strip()))
                else:
                    todo.append(fn)
    return found
def resume_bump_faults(rel, libs):
    ok = rel.index(APPROVE)
    ways = ways_to(RESUME_BUMP, rel, libs)
    bad = [w for w in ways if w[0] <= ok]
    return bad if ways else ["nothing calls " + RESUME_BUMP]
libs = [open(p).read() for p in sorted(glob.glob(os.path.join(os.path.dirname(sys.argv[1]), 'lib', '*.sh')))]
assert len(libs) > 20, len(libs)
assert not resume_bump_faults(s, libs), ("the resumed run's bump can run before the approval", resume_bump_faults(s, libs))
# The check itself catches a call placed too early, whichever way it gets there.
def planted(text, lib=None):
    return resume_bump_faults(s.replace('k2rg_submit_all || k2rg_submit_rc=$?', text + '\nk2rg_submit_all || k2rg_submit_rc=$?', 1), libs + ([lib] if lib else []))
assert planted('k2_release_resume_bump_once || exit 1'), "a direct call before the approval was missed"
assert planted('k2_shadow_collect'), "a call through two functions was missed"
assert planted("trap 'k2_release_resume_bump_once' TERM"), "a trap set before the approval was missed"
assert planted('k2x_early', 'k2x_early() {\n    k2_release_resume_bump_once\n}\n'), "a call through a library was missed"
assert planted('', 'k2_release_resume_bump_once\n'), "a library that calls it when sourced was missed"
assert not planted('# k2_release_resume_bump_once'), "a comment was taken for a call"
# Any other whatsnew.sh build comes after the approval, by its place in the file.
wn_builds = [(m.start(), next((fn for pos, fn, t in shell_lines(s) if pos <= m.start() < pos + len(t)), None)) for m in re.finditer(WN_BUILD, s)]
assert [fn for _, fn in wn_builds].count(RESUME_BUMP) == 1, wn_builds
direct = [pos for pos, fn in wn_builds if fn != RESUME_BUMP]
assert direct and all(pos > approve for pos in direct), wn_builds
# The Windows decision (the approval's asset list names it): its first copy.
assert s.index('export K2_SKIP_WINDOWS_NSIS="${K2_SKIP_WINDOWS_NSIS:-0}"') < approve
# Blocking gate waits, local fallback, Linux gate, version bump and WHATS_NEW build come AFTER approval.
wait_start = at('    k2_gates_bg_start || exit 1')
collect = at('if [ "$K2_GATES_WHERE" = compute ]; then\n    k2_gates_bg_collect\nelse')
linux_gate = at('"$PROJECT_DIR/scripts/linux-build-gate.sh"')
bump = at('echo "Step 1: Bumping version to ${VERSION}..."')
after_approve = [
    'if [ "$K2_GATES_WHERE" = local ]; then\n    k2rg_local_all',
    'k2rg_local cargo-macos',
    '    k2_gates_bg_start || exit 1',
    '"$PROJECT_DIR/scripts/linux-build-gate.sh"',
    'echo "Step 1: Bumping version to ${VERSION}..."',
    'echo "  Found \'## ${VERSION}\' entry. OK to proceed."',
]
for a in after_approve:
    assert at(a) > approve, ("must come after the approval", a)
# Never send or sign code that didn't pass. The local gates and Step 0.6 still precede Step 1
# and any build; the gate jobs on K2 Compute run on beside Steps 1-3 (0.47.5) and Step 3.9
# collects them before anything leaves our machines: Apple's notary, the update signatures,
# the push, the release. A Developer ID signature (Step 3) is local and stays in target/.
assert wait_start < linux_gate < bump < collect, ("the gates' order", wait_start, linux_gate, bump, collect)
outside = [(pos, t.strip()) for pos, fn, t in shell_lines(s) if fn is None and re.match(
    r'\s*(?:if ! )?(?:xcrun notarytool submit|[A-Z_]+="\$\(k2_notary_submit_nowait |k2u_sign |git push |gh release (?:create|upload|edit))', t)]
for what in ('xcrun notarytool submit', 'k2_notary_submit_nowait', 'k2u_sign ', 'git push ', 'gh release create'):
    assert any(what in t for _, t in outside), ("no such step found", what)
assert min(outside)[0] > collect, ("before Step 3.9 has collected the gates", min(outside))
# The Windows build starts before that, so it may sign nothing yet: the hold is set when the
# wait starts, which is before the build does, and only a full pass lifts it.
hold = at('    export K2_WIN_SIGN_HOLD="$K2RG_STATE/windows-sign.hold"')
assert [fn for pos, fn, t in shell_lines(s) if pos == hold] == ['k2_gates_bg_start'], "the Windows hold isn't set by k2_gates_bg_start"
win_starts = [pos for pos, fn, t in shell_lines(s) if fn is None and t.strip() == 'k2_windows_bg_start']
assert win_starts and min(win_starts) > wait_start, ("the Windows build starts before the hold is set", win_starts, wait_start)
# Top-level lines (column 0, so not a comment or a function body): the first
# of each comes after the approval and after the Step 1 bump.
for pat in (r'^k2_shadow_start$', r'^k2_build_mac_binaries ', r'^codesign --force', r'^k2u_sign ',
            r'^xcrun notarytool submit', r'^git push origin', r'^gh release create'):
    m = re.search(pat, s, re.M)
    assert m and m.start() > bump > approve, ("must come after bump and approval", pat)
# Outside every `if [ "$SKIP_BUILD" = 0 ]` block: resumed runs open or reuse the session,
# while SKIP_BUILD=1 skips BOTH k2rg_submit_all (block 0) and the gates' wait/builds (block 1).
opens = [m.start() for m in re.finditer(r'^if \[ "\$SKIP_BUILD" = 0 \]; then$', s, re.M)]
closes = [m.start() for m in re.finditer(r'^fi # SKIP_BUILD\b', s, re.M)]
assert len(opens) == len(closes) == 2, (opens, closes)
submit = at('k2rg_submit_all || k2rg_submit_rc=$?')
assert opens[0] < submit < closes[0] < approve < opens[1] < wait_start < collect < closes[1], (opens, closes, submit, approve, wait_start, collect)
# Steward check #3: K2_SIGN_BASE resolves HEAD (pre-Step 8.9) or HEAD^ (post-Step 8.9 release commit).
assert at('K2_SIGN_BASE="$(git rev-parse HEAD)"') < at('    if [ "$(git log -1 --format=%s HEAD)" = "chore(release): ${TAG}" ]; then\n        K2_SIGN_BASE="$(git rev-parse HEAD^)"') < approve
assert re.search(r'for _k2_seam in [^;]*K2SIGN_TEST_ROOT[^;]*K2_SIGN_APPROVE_CMD K2SA_HELPER K2SA_OPEN K2SA_NOTIFY[^;]*; do', s)
assert 'Step 0.46' not in s, "a stale Step 0.46 label"
PY
# Steward check #3 (behavioral): K2_RELEASE_RESUME before and after Step 8.9's
# release commit resolves K2_SIGN_BASE to the pre-bump base commit in both cases,
# and SKIP_BUILD=1 skips k2rg_submit_all.
(
    set -euo pipefail
    rg="$tmp/resume-repo"
    mkdir -p "$rg"
    git -C "$rg" init -q
    git -C "$rg" config user.name test
    git -C "$rg" config user.email test@example.invalid
    printf 'base\n' > "$rg/f.txt"
    git -C "$rg" add f.txt
    git -C "$rg" commit -qm "feat: pre-bump base"
    base_sha="$(git -C "$rg" rev-parse HEAD)"
    # Extract exact K2_SIGN_BASE resolution lines from release.sh.
    base_snip="$(awk '/^    K2_SIGN_BASE="\$\(git rev-parse HEAD\)"/{on=1} /^    K2_SIGN_ASSETS=/{exit} on{print}' "$REPO/scripts/release.sh")"
    [ -n "$base_snip" ]
    # 1. Resume BEFORE Step 8.9 (HEAD = pre-bump base): K2_SIGN_BASE == base_sha.
    got_pre="$(cd "$rg" && TAG="v0.47.4" bash -c "$base_snip; printf '%s' \"\$K2_SIGN_BASE\"")"
    [ "$got_pre" = "$base_sha" ]
    # 2. Resume AFTER Step 8.9 (HEAD = chore(release): v0.47.4): K2_SIGN_BASE == HEAD^ == base_sha.
    printf 'bumped\n' > "$rg/f.txt"
    git -C "$rg" add f.txt
    git -C "$rg" commit -qm "chore(release): v0.47.4"
    rel_sha="$(git -C "$rg" rev-parse HEAD)"
    [ "$rel_sha" != "$base_sha" ]
    got_post="$(cd "$rg" && TAG="v0.47.4" bash -c "$base_snip; printf '%s' \"\$K2_SIGN_BASE\"")"
    [ "$got_post" = "$base_sha" ]
    # 3. With SKIP_BUILD=1, the first SKIP_BUILD block skips k2rg_submit_all and calls _rt_skip 0.55.
    block0="$(awk '/^if \[ "\$SKIP_BUILD" = 0 \]; then$/{c++; if (c==1) on=1} on{print} /^fi # SKIP_BUILD/{if (on) exit}' "$REPO/scripts/release.sh")"
    grep -q 'k2rg_submit_all' <<<"$block0"
    skip_out="$(SKIP_BUILD=1 bash -c '
        k2rg_submit_all() { echo "CALLED_SUBMIT"; exit 99; }
        _rt_skip() { echo "SKIPPED:$*"; }
        eval "$1"
    ' _ "$block0")"
    [ "$skip_out" = "SKIPPED:0.55" ]
) && pass "K2_RELEASE_RESUME: K2_SIGN_BASE matches pre-bump base both before and after Step 8.9, and SKIP_BUILD=1 skips k2rg_submit_all" || fail "K2_RELEASE_RESUME base/submit check"
# The asset list release.sh opens its session with: the app, the macOS
# daemon and (when Linux is not deferred by release-exceptions.tsv) every
# compute asset of the policy (the Linux daemons and k5-cli), each signable
# by U2; k5-cli never by U1.
python3 -I - "$REPO/scripts/release.sh" "$REPO/scripts/k2sign/policy" <<'PY' && pass "release.sh's session list is the app, the macOS daemon and (unless Linux deferred) the policy's compute_assets (daemons and k5-cli); all U2-signable, k5-cli not U1" || fail "release.sh session assets"
import re, sys
rel, pol = open(sys.argv[1]).read(), open(sys.argv[2]).read()
m = re.findall(r"^    K2_SIGN_ASSETS=\(([^)]*)\)$", rel, re.M)
assert len(m) == 1, m
listed = m[0].split()
lm = re.findall(r'^    if \[ "\$K2RN_LINUX_DEFERRED" != 1 \]; then\n        K2_SIGN_ASSETS\+=\(([^)]*)\)\n    fi$', rel, re.M)
assert len(lm) == 1, lm
listed += lm[0].split()
val = {k.strip(): v.strip() for k, _, v in (l.split("#", 1)[0].partition("=") for l in pol.splitlines()) if v.strip()}
compute = val["compute_assets"].split()
# The app's update bundle is the brand's (scripts/lib/release-names.sh):
# K2.app.tar.gz for brand k2; every app in the policy's mac_apps (K2's
# first) is signable by both keys.
assert listed[0] == '"$K2RN_APP_TARBALL"', listed
listed = listed[1:]
assert sorted(listed) == sorted(["k2-daemon-macos-aarch64"] + compute), (listed, compute)
assert {"k5-cli-linux-x86_64", "k5-cli-linux-aarch64"} <= set(compute), compute
u1 = set(val["assets.u1"].split()) | set(val.get("k5_assets.u1", "").split())
u2 = set(val["assets.u2"].split()) | set(val.get("k5_assets.u2", "").split())
apps = [e.split(":")[0] + ".app.tar.gz" for e in val["mac_apps"].split()]
assert apps[0] == "K2.app.tar.gz" and set(apps) <= u2 and set(apps) <= u1, (apps, u1, u2)
assert set(listed) <= u2, set(listed) - u2
assert not {"k5-cli-linux-x86_64", "k5-cli-linux-aarch64"} & u1, u1
PY
REL_ASSETS=(K2.app.tar.gz k2-daemon-macos-aarch64 k2-daemon-linux-x86_64 k2-daemon-linux-aarch64 k5-cli-linux-x86_64 k5-cli-linux-aarch64)
check "the installed policy takes release.sh's asset list (k5-cli included) in a challenge" 0 "" "$K" challenge 0.46.40 "$B1" "${REL_ASSETS[@]}"

finish
