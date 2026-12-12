#!/usr/bin/env bash
# k2sign-ac.sh — the signer's Windows Authenticode slot
# (prd-windows-authenticode-and-omarchy-listing-v1 W1, tests 1-9), in test mode:
# macOS, throwaway keys, the pinned JRE and jsign signing with a fixture PKCS12 store
# (standing in for Azure's service), a fake Entra token endpoint and a local RFC 3161
# server. No Azure call. Every exit code and message is exact.
#   bash tests/release/k2sign-ac.sh
source "$(dirname "$0")/k2sign_fixture.sh"
source "$(dirname "$0")/fixtures/ac-tools.sh"
unset K2SIGN_TEST_AC_STORE K2SIGN_TEST_AC_TOKEN_URL K2SIGN_TEST_AC_TSA || true
ready
ac_tools_fetch "$tmp"
V=0.46.70
OS="$REPO/tests/release/fixtures"
TENANT=11111111-2222-3333-4444-555555555555
CLIENT=66666666-7777-8888-9999-aaaaaaaaaaaa
PKI="$tmp/pki"
mkdir -p "$PKI"
ac_make_pki "$PKI"
STORE_PASS="$(cat "$PKI/store.pass")"
MAC_ASSETS=(K2.app.tar.gz k2-daemon-linux-aarch64 k2-daemon-linux-x86_64 k2-daemon-macos-aarch64)
WIN_NAMES() { echo setup.exe "K2_$1_x64-setup.exe"; }

# ── the PE files ──
mk() { python3 -I "$OS/mkpe.py" "$@"; }
mk "$tmp/gui.exe" x64 --version "$V"
mk "$tmp/gui-unaligned.exe" x64 --version 0.46.78 --unaligned --salt a
mk "$tmp/gui2.exe" x64 --version "$V" --salt second
mk "$tmp/gui3.exe" x64 --version "$V" --salt third
mk "$tmp/gui-wrongver.exe" x64 --version 0.46.1
mk "$tmp/gui-x86.exe" x86 --version "$V"
mk "$tmp/daemon.exe" x64 --marker "K2_DAEMON_BUILD v=$V os=windows arch=x86_64;"
mk "$tmp/daemon-none.exe" x64
mk "$tmp/daemon-other.exe" x64 --marker "K2_DAEMON_BUILD v=0.46.1 os=windows arch=x86_64;"
mk "$tmp/daemon-two.exe" x64 --marker "K2_DAEMON_BUILD v=$V os=windows arch=x86_64;" --marker "K2_DAEMON_BUILD v=$V os=windows arch=x86_64;"
mk "$tmp/frpc.exe" x64 --salt frpc
mk "$tmp/frpc-other.exe" x64 --salt not-frpc
mk "$tmp/plugin.dll" x86 --salt System
mk "$tmp/plugin-other.dll" x86 --salt not-System
mk "$tmp/setup.exe" x86 --nsis
mk "$tmp/setup-other.exe" x86 --nsis --salt other
mk "$tmp/setup-x64.exe" x64 --nsis
mk "$tmp/setup-plain.exe" x86
mk "$tmp/uninstall.tmp" x86 --nsis --salt uninst
mk "$tmp/worker.exe" x64 --salt export
mk "$tmp/worker-x86.exe" x86 --salt export
sum() { shasum -a 256 "$1" | awk '{print $1}'; }

echo "== Authenticode off (the fixture's policy; the shipped one has it on) =="
grep -q '^ac.enabled = on$' "$REPO/scripts/k2sign/policy" && pass "the reviewed policy ships with Authenticode on" || fail "ac.enabled in scripts/k2sign/policy" "$(grep '^ac.enabled' "$REPO/scripts/k2sign/policy")"
check_in "the ac verb refuses while it's off" "$tmp/gui.exe" 3 "Authenticode is off in the signer's policy (ac.enabled)" "$K" ac gui "$V"
check "ac-selfcheck refuses while it's off" 3 "Authenticode is off in the signer's policy (ac.enabled)" "$K" ac-selfcheck
"$K" challenge 0.46.60 "$B1" "${MAC_ASSETS[@]}" setup.exe K2_0.46.60_x64-setup.exe --windows > "$tmp/off.json"
python3 -I - "$tmp/off.json" <<'PY' && pass "off: a Windows challenge is as before (no ac slot, no publisher, 6*2+4 signatures)" || fail "off challenge" "$(cat "$tmp/off.json")"
import json, sys
c = json.load(open(sys.argv[1]))
assert c["slots"] == ["u1", "u2"], c["slots"]
assert "ac_subject" not in c, c
assert c["max_signatures"] == 16, c["max_signatures"]
PY
"$K" status 0.46.60 > "$tmp/st.json"
grep -q '"ac_enabled": false' "$tmp/st.json" && pass "status says Authenticode is off" || fail "status" "$(cat "$tmp/st.json")"

echo "== test 9: install.sh pins the tools =="
python3 -I - "$tmp/bad-jsign.jar" "$JSIGN_JAR" <<'PY'
import sys
b = open(sys.argv[2], "rb").read()
open(sys.argv[1], "wb").write(b + b"tampered")
PY
head -c 1000 "$JRE_TGZ" > "$tmp/bad-jre.tgz"
install_ac() { # <jar> <tgz>
    K2SIGN_TEST_ROOT="$TROOT" bash "$TREE/scripts/k2sign/install.sh" --test --minisign "$MINISIGN" \
        --gh "$REPO/tests/release/fixtures/gh-stub.sh" --with-authenticode --jre-tarball "$2" --jsign "$1"
}
check "a jsign.jar with the wrong sha256 is refused" 1 "pin mismatch: jsign.jar" install_ac "$tmp/bad-jsign.jar" "$JRE_TGZ"
check "a JRE with the wrong sha256 is refused" 1 "pin mismatch: jre" install_ac "$JSIGN_JAR" "$tmp/bad-jre.tgz"
if [ ! -e "$TROOT/usr/local/libexec/k2sign/jsign.jar" ]; then pass "nothing was installed after a pin mismatch"; else fail "jsign.jar installed despite the mismatch"; fi

echo "== turning it on: the fixture's policy, roots, tools =="
python3 -I - "$TREE/scripts/k2sign/policy" "$TENANT" "$CLIENT" "$(sum "$tmp/frpc.exe")" "$(sum "$tmp/plugin.dll")" <<'PY'
import re, sys
p, tenant, client, frpc, plugin = sys.argv[1:6]
s = open(p).read()
def setk(k, v):
    global s
    s, n = re.subn(r"(?m)^%s =.*$" % re.escape(k), "%s = %s" % (k, v), s)
    assert n == 1, k
setk("ac.enabled", "on")
setk("ac.issuer_prefix", "K2 Test Issuer")
setk("ac.endpoint", "wus2.codesigning.azure.net")
setk("ac.account", "k2-test-account")
setk("ac.profile", "k2-test-profile")
setk("ac.tenant", tenant)
setk("ac.client", client)
setk("ac.pinned.frpc", "0.61.1:" + frpc)
setk("ac.pinned.nsis_plugins", "System.dll:%s nsDialogs.dll:%s" % (plugin, "0" * 64))
open(p, "w").write(s)
PY
grep -qF 'ac.subject_o = LZTEK, LLC' "$TREE/scripts/k2sign/policy" && pass "the publisher in the policy is LZTEK, LLC" || fail "publisher line" "$(grep ac.subject_o "$TREE/scripts/k2sign/policy")"
grep -qx 'ac.endpoint = eus.codesigning.azure.net' "$REPO/scripts/k2sign/policy" && grep -qx 'ac.account = lztek-signing' "$REPO/scripts/k2sign/policy" \
    && grep -qx 'ac.profile = k5-public' "$REPO/scripts/k2sign/policy" && grep -qx 'ac.tenant = 020d9cd8-5d20-4dee-9f8a-19ee6ed2ef91' "$REPO/scripts/k2sign/policy" \
    && grep -qx 'ac.client = 24d9f5a5-bf15-4365-9da3-b096149c92cf' "$REPO/scripts/k2sign/policy" \
    && pass "the shipped policy names the Azure account, profile, tenant and the signer app (client)" || fail "Azure ids in the shipped policy" "$(grep '^ac\.' "$REPO/scripts/k2sign/policy")"
cp "$PKI/ca-root.pem" "$TREE/scripts/k2sign/ac-roots.pem"
if install_ac "$JSIGN_JAR" "$JRE_TGZ" > "$tmp/install-ac.out" 2>&1; then pass "install.sh installs the tools from pinned bytes"; else fail "install with Authenticode" "$(tail -5 "$tmp/install-ac.out")"; exit 1; fi
grep -q 'libexec/jsign.jar' "$TROOT/usr/local/etc/k2sign/pins.sha256" && grep -q 'libexec/jre.manifest' "$TROOT/usr/local/etc/k2sign/pins.sha256" && pass "jsign.jar and jre.manifest are in pins.sha256" || fail "pins" "$(cat "$TROOT/usr/local/etc/k2sign/pins.sha256")"

# ── fake services ──
SVC="$tmp/svc"
mkdir -p "$SVC"
cp "$PKI/tsa.pem" "$PKI/tsa.key" "$PKI/chain.pem" "$SVC/"
python3 -I "$OS/fake_ac_services.py" "$SVC" "$TENANT" "$CLIENT" "$PKI/store.pass" &
SVC_PID=$!
disown "$SVC_PID" 2>/dev/null || true
trap 'rc=$?; [ -z "$GH_PID" ] || kill "$GH_PID" 2>/dev/null; kill "$SVC_PID" 2>/dev/null; rm -rf "$tmp"; exit $rc' EXIT
for _ in $(seq 50); do [ -s "$SVC/port" ] && break; sleep 0.1; done
[ -s "$SVC/port" ] || { echo "FAIL: the fake services did not start" >&2; exit 1; }
PORT="$(cat "$SVC/port")"
export K2SIGN_TEST_AC_TOKEN_URL="http://127.0.0.1:$PORT/$TENANT/oauth2/v2.0/token"
export K2SIGN_TEST_AC_TSA="http://127.0.0.1:$PORT/tsa"
export K2SIGN_TEST_AC_STORE="$PKI/good.p12"
FACTS=("python3" -I "$REPO/scripts/k2sign/authenticode.py" facts)

open_session() { # <version> [--windows] assets…
    local v="$1"; shift
    "$K" challenge "$v" "$B1" "$@" > "$tmp/c.json" 2>"$tmp/c.err" || { echo "challenge: $(cat "$tmp/c.err")"; return 1; }
    approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/c.der"
    "$K" approve "$(nonce_of "$tmp/c.json")" < "$tmp/c.der" > "$tmp/a.out" 2>&1 || { echo "approve: $(cat "$tmp/a.out")"; return 1; }
}
# ac_ok <name> <in> <out> <role> <version> [<name>]: signed, exit 0.
ac_ok() {
    local what="$1" in="$2" out="$3" rc=0
    shift 3
    "$K" ac "$@" < "$in" > "$out" 2> "$tmp/ac.err" || rc=$?
    if [ "$rc" = 0 ] && [ -s "$out" ]; then pass "$what"; else fail "$what" "exit $rc: $(cat "$tmp/ac.err")"; fi
}
# refuses <name> <in> <text> <role> <version> [<name>]: exit 3, the text, nothing on stdout.
refuses() {
    local what="$1" in="$2" text="$3" rc=0
    shift 3
    "$K" ac "$@" < "$in" > "$tmp/ref.out" 2> "$tmp/ref.err" || rc=$?
    if [ "$rc" != 3 ]; then fail "$what" "exit $rc, wanted 3: $(cat "$tmp/ref.err")"; return; fi
    if ! grep -qF -- "$text" "$tmp/ref.err"; then fail "$what" "no '$text' in: $(cat "$tmp/ref.err")"; return; fi
    if [ -s "$tmp/ref.out" ]; then fail "$what" "a refusal wrote $(wc -c < "$tmp/ref.out") bytes to stdout"; return; fi
    pass "$what"
}
audit_has() { grep -q "$1" "$AUDIT/$V/signatures.tsv"; }

echo "== the Azure credential =="
check "no credential yet: refused, saying what to do" 3 "no Azure credential on this Mac" "$K" ac-selfcheck
check "azure-keygen makes the key and prints only a certificate" 0 "BEGIN CERTIFICATE" "$ADM" azure-keygen
if grep -q 'PRIVATE KEY' "$tmp/out"; then fail "azure-keygen printed a private key"; else pass "azure-keygen never prints the key"; fi
TP="$(openssl x509 -in "$TROOT/var/k2sign/keys/azure.crt" -noout -fingerprint -sha1 | sed 's/.*=//; s/://g')"
grep -qx "k2sign: thumbprint (SHA-1, as Entra shows it): $TP" "$tmp/out" && pass "azure-keygen prints the SHA-1 thumbprint Entra will show" || fail "thumbprint line" "want $TP in: $(grep thumbprint "$tmp/out")"
[ "$(stat -f %Lp "$TROOT/var/k2sign/keys/azure.key")" = 600 ] && pass "the key is mode 600" || fail "azure.key mode" "$(stat -f %Lp "$TROOT/var/k2sign/keys/azure.key")"
check "azure-keygen runs once" 3 "already has an Azure credential" "$ADM" azure-keygen
cp "$TROOT/var/k2sign/keys/azure.crt" "$SVC/azure.crt"

echo "== ac-selfcheck: token, tools, one signature, every output check =="
check "ac-selfcheck signs the stub through the whole path" 0 "ac-selfcheck ok: a test file signed as O=LZTEK, LLC" "$K" ac-selfcheck
grep -q "/$TENANT/oauth2/v2.0/token" "$SVC/requests.log" && grep -q '^/tsa' "$SVC/requests.log" && pass "it minted a token (PS256 assertion checked) and got a timestamp" || fail "services not called" "$(cat "$SVC/requests.log")"

echo "== test 1: the session gate =="
refuses "no session" "$tmp/gui.exe" "no approved signing session for $V" gui "$V"
if r="$(open_session 0.46.61 "${MAC_ASSETS[@]}")"; then pass "a session without Windows"; else fail "session without Windows" "$r"; fi
refuses "a session without Windows" "$tmp/gui.exe" "Windows not approved for 0.46.61" gui 0.46.61
check "an unknown role is a usage error" 2 "role must be one of" "$K" ac evil "$V"
check "nsis-plugin needs its file name" 2 "ac nsis-plugin <version> <file name>" "$K" ac nsis-plugin "$V"
check "worker needs its file name" 2 "ac worker <version> <file name>" "$K" ac worker "$V"

echo "== a session with Windows: one approval opens the ac slot =="
read -r W1 W2 < <(WIN_NAMES "$V")
if r="$(open_session "$V" "${MAC_ASSETS[@]}" "$W1" "$W2" --windows)"; then pass "a session with Windows"; else fail "session with Windows" "$r"; fi
python3 -I - "$tmp/c.json" <<'PY' && pass "the challenge adds the ac slot, the publisher, what the sheet says and room for each of the 13 files twice" || fail "on challenge" "$(cat "$tmp/c.json")"
import json, sys
c = json.load(open(sys.argv[1]))
assert c["slots"] == ["u1", "u2", "ac"], c["slots"]
assert c["ac_subject"] == "LZTEK, LLC", c["ac_subject"]
assert c["ac_files"] == 13, c["ac_files"]
assert c["ac_max_per_role"] == 2, c.get("ac_max_per_role")
assert c["ac_unchecked"] == "k2.exe, k2-daemon.exe, the 3 document workers, the uninstaller and the installer", c["ac_unchecked"]
assert c["max_signatures"] == 6 * 2 + 4 + 13 * 2, c["max_signatures"]
PY

echo "== tests 2-4: each role's evidence =="
refuses "2: frpc bytes that aren't the pinned build" "$tmp/frpc-other.exe" "frpc.exe is not the pinned frp 0.61.1 build ($(sum "$tmp/frpc-other.exe"))" frpc "$V"
ac_ok "the pinned frpc signs" "$tmp/frpc.exe" "$tmp/frpc.signed" frpc "$V" frpc-x86_64-pc-windows-msvc.exe
refuses "3: a plugin with unknown bytes" "$tmp/plugin-other.dll" "System.dll does not match a pinned NSIS plugin" nsis-plugin "$V" System.dll
refuses "3: a plugin name not in the pins" "$tmp/plugin.dll" "evil.dll does not match a pinned NSIS plugin" nsis-plugin "$V" evil.dll
ac_ok "a pinned plugin signs" "$tmp/plugin.dll" "$tmp/plugin.signed" nsis-plugin "$V" System.dll
refuses "4: a daemon with no marker" "$tmp/daemon-none.exe" "expected exactly one K2_DAEMON_BUILD marker for $V os=windows, found 0" daemon "$V"
refuses "4: a daemon for another version" "$tmp/daemon-other.exe" "expected exactly one K2_DAEMON_BUILD marker for $V os=windows, found 0" daemon "$V"
refuses "4: a daemon with two markers" "$tmp/daemon-two.exe" "expected exactly one K2_DAEMON_BUILD marker for $V os=windows, found 2" daemon "$V"
ac_ok "the daemon signs" "$tmp/daemon.exe" "$tmp/daemon.signed" daemon "$V" k2-daemon-x86_64-pc-windows-msvc.exe
refuses "a worker name that isn't one of the daemon's workers" "$tmp/worker.exe" "evil.exe is not one of the daemon's workers (k2-export, k2-deckrender, k2-scenerender)" worker "$V" evil.exe
refuses "a worker that isn't x64" "$tmp/worker-x86.exe" "k2-export-x86_64-pc-windows-msvc.exe is a x86 PE, not x64" worker "$V" k2-export-x86_64-pc-windows-msvc.exe
ac_ok "a worker signs, under Tauri's staged name" "$tmp/worker.exe" "$tmp/worker.signed" worker "$V" k2-export-x86_64-pc-windows-msvc.exe
"$K" status "$V" > "$tmp/stw.json"
python3 -I - "$tmp/stw.json" <<'PY' && pass "each worker is its own key (worker:k2-export)" || fail "worker key" "$(cat "$tmp/stw.json")"
import json, sys
s = json.load(open(sys.argv[1]))["session"]["ac_signed"]
assert list(k for k in s if k.startswith("worker:")) == ["worker:k2-export"], s
PY
refuses "k2.exe with the wrong ProductVersion" "$tmp/gui-wrongver.exe" "k2.exe's ProductVersion is 0.46.1, the session is $V" gui "$V"
refuses "k2.exe that is not x64" "$tmp/gui-x86.exe" "k2.exe is a x86 PE, not x64" gui "$V"
refuses "the installer under another version's name" "$tmp/setup.exe" "the installer is named K2_0.46.1_x64-setup.exe, the session is $V" installer "$V" K2_0.46.1_x64-setup.exe
refuses "an installer that isn't the x86 NSIS stub" "$tmp/setup-x64.exe" "the installer is a x64 PE, not the x86 NSIS stub" installer "$V"
refuses "an installer with no NSIS header" "$tmp/setup-plain.exe" "is not an NSIS installer" installer "$V"
refuses "an uninstaller that isn't NSIS" "$tmp/gui-x86.exe" "is not an NSIS installer" uninstaller "$V" nst1.tmp
ac_ok "the uninstaller signs, under makensis's temp name" "$tmp/uninstall.tmp" "$tmp/uninstall.signed" uninstaller "$V" nst1.tmp
refuses "something that isn't a PE" "$REPO/README.md" "not a Windows executable" gui "$V"
refuses "a file that already has a signature" "$tmp/frpc.signed" "already has an Authenticode signature" gui "$V"
audit_has REFUSED-EVIDENCE && pass "refusals are in the audit log" || fail "no REFUSED-EVIDENCE"

echo "== the output, checked by a reader that isn't jsign =="
"${FACTS[@]}" "$tmp/plugin.signed" --roots "$PKI/ca-root.pem" > "$tmp/f.json"
python3 -I - "$tmp/f.json" <<'PY' && pass "a signed x86 DLL: subject, issuer, EKU, RFC 3161 timestamp, chain all hold" || fail "facts" "$(cat "$tmp/f.json")"
import json, sys
f = json.load(open(sys.argv[1]))
assert f["signed"] and not f["problems"], f
assert f["machine"] == "x86", f
assert f["subject_o"] == "LZTEK, LLC", f
assert f["issuer_cn"] == "K2 Test Issuer CS", f
assert f["code_signing"] is True, f
assert f["timestamp"] and f["timestamp"]["tsa_cn"] == "K2 Test TSA", f
PY
"${FACTS[@]}" "$tmp/frpc.signed" --roots "$PKI/other-root.pem" > "$tmp/f.json"
grep -q 'does not chain to the pinned roots' "$tmp/f.json" && pass "the same file against another root: the chain problem is named" || fail "other root" "$(cat "$tmp/f.json")"
python3 -I - "$tmp/frpc.signed" "$tmp/tamper.exe" <<'PY'
import sys
b = bytearray(open(sys.argv[1], "rb").read())
b[0x210] ^= 0xFF
open(sys.argv[2], "wb").write(bytes(b))
PY
"${FACTS[@]}" "$tmp/tamper.exe" --roots "$PKI/ca-root.pem" > "$tmp/f.json"
grep -q 'hash mismatch' "$tmp/f.json" && pass "one flipped byte in the body: hash mismatch" || fail "tamper" "$(cat "$tmp/f.json")"
python3 -I "$REPO/scripts/k2sign/authenticode.py" same-but-signature "$tmp/frpc.exe" "$tmp/frpc.signed" && pass "signed = input + signature" || fail "same-but-signature on real output"
rc=0; python3 -I "$REPO/scripts/k2sign/authenticode.py" same-but-signature "$tmp/gui.exe" "$tmp/frpc.signed" 2>"$tmp/e" || rc=$?
[ "$rc" = 1 ] && pass "another file's signed copy is told apart" || fail "same-but-signature on a different file" "exit $rc: $(cat "$tmp/e")"

echo "== test 7: the output checks refuse =="
V7=0.46.71
read -r W71 W72 < <(WIN_NAMES "$V7")
mk "$tmp/gui7.exe" x64 --version "$V7"
if r="$(open_session "$V7" "${MAC_ASSETS[@]}" "$W71" "$W72" --windows)"; then pass "a session for the output checks"; else fail "session" "$r"; fi
K2SIGN_TEST_AC_STORE="$PKI/wrong.p12" refuses "another publisher's certificate" "$tmp/gui7.exe" "signature subject is O=Wrong Co, expected O=LZTEK, LLC" gui "$V7"
K2SIGN_TEST_AC_STORE="$PKI/longer.p12" refuses "a name that only starts like ours" "$tmp/gui7.exe" "signature subject is O=LZTEK, LLC Evil, expected O=LZTEK, LLC" gui "$V7"
K2SIGN_TEST_AC_TSA=none refuses "no timestamp" "$tmp/gui7.exe" "no timestamp countersignature" gui "$V7"
K2SIGN_TEST_AC_STORE="$PKI/noeku.p12" refuses "a certificate not for code signing" "$tmp/gui7.exe" "does not allow code signing" gui "$V7"
K2SIGN_TEST_AC_STORE="$PKI/otherchain.p12" refuses "the right name from a root nobody pinned" "$tmp/gui7.exe" "does not chain to the pinned roots" gui "$V7"
grep -q 'REFUSED-OUTPUT' "$AUDIT/$V7/signatures.tsv" && pass "a refused output is audited" || fail "no REFUSED-OUTPUT"

echo "== test 5: at most two sets of bytes per role =="
ac_ok "k2.exe, first bytes" "$tmp/gui.exe" "$tmp/gui.signed" gui "$V"
"$K" ac gui "$V" < "$tmp/gui.exe" > "$tmp/gui.again" 2>"$tmp/e" && pass "the same bytes again are not a new set" || fail "same bytes" "$(cat "$tmp/e")"
if audit_has AC-RESIGN-NEW-BYTES; then fail "AC-RESIGN-NEW-BYTES before any new bytes"; else pass "no AC-RESIGN-NEW-BYTES yet"; fi
ac_ok "k2.exe, new bytes (a rebuild's new PE timestamp)" "$tmp/gui2.exe" "$tmp/gui2.signed" gui "$V"
audit_has AC-RESIGN-NEW-BYTES && pass "the retry is in the audit log as AC-RESIGN-NEW-BYTES" || fail "no AC-RESIGN-NEW-BYTES"
refuses "a third set of bytes" "$tmp/gui3.exe" "REFUSED-SWAP: gui already signed twice for $V" gui "$V"
audit_has REFUSED-SWAP && pass "the swap attempt is audited" || fail "no REFUSED-SWAP"

echo "== test 6: the setup's update signatures cover only what this signer signed =="
check_in "u2 of an installer this signer never signed" "$tmp/setup.exe" 3 "setup is not the installer this signer Authenticode-signed" "$K" sign u2 "$W2" "$V" raw
check_in "u1 of an installer this signer never signed" "$tmp/setup.exe" 3 "setup is not the installer this signer Authenticode-signed" "$K" sign u1 "$W1" "$V" b64
ac_ok "the installer signs" "$tmp/setup.exe" "$tmp/setup.signed" installer "$V"
check_in "the unsigned installer's bytes still don't count" "$tmp/setup.exe" 3 "setup is not the installer this signer Authenticode-signed" "$K" sign u2 "$W2" "$V" raw
check_in "u2 of exactly the signed bytes" "$tmp/setup.signed" 0 "" "$K" sign u2 "$W2" "$V" raw
check_in "u1 of exactly the signed bytes" "$tmp/setup.signed" 0 "" "$K" sign u1 "$W1" "$V" b64
ac_ok "a retry with new bytes (a rebuild)" "$tmp/setup-other.exe" "$tmp/setup-other.signed" installer "$V"
check_in "the rebuild's setup is refused: the first bytes are already update-signed" "$tmp/setup-other.signed" 3 "REFUSED-SWAP" "$K" sign u2 "$W2" "$V" raw

echo "== a re-approval keeps what was signed =="
V8=0.46.72
read -r W81 W82 < <(WIN_NAMES "$V8")
if r="$(open_session "$V8" "${MAC_ASSETS[@]}" "$W81" "$W82" --windows)"; then pass "a session"; else fail "session" "$r"; fi
mk "$tmp/gui8.exe" x64 --version "$V8"
ac_ok "the installer signs" "$tmp/setup.exe" "$tmp/setup8.signed" installer "$V8"
if r="$(open_session "$V8" "${MAC_ASSETS[@]}" "$W81" "$W82" --windows --reapprove)"; then pass "a re-approval"; else fail "re-approval" "$r"; fi
check_in "the setup signed before the re-approval still counts" "$tmp/setup8.signed" 0 "" "$K" sign u2 "$W82" "$V8" raw

echo "== two release Macs: each its own credential on the one app registration =="
# Rosson 12-05: z3mbpZ and z3mbp both release. Each Mac's _k2sign makes its own key
# (azure-keygen there); both certificates go on the one registration. Here the second
# Mac's credential is made the way its azure-keygen makes it, in its own folder.
MAC2="$tmp/mac2"
mkdir -p "$MAC2"
openssl req -x509 -newkey rsa:3072 -nodes -sha256 -days 730 -keyout "$MAC2/azure.key" -out "$MAC2/azure.crt" \
    -subj "/CN=k2-release-signer mac2" 2>/dev/null
chmod 600 "$MAC2/azure.key"
KEYS="$TROOT/var/k2sign/keys"
before="$(shasum -a 256 "$KEYS/azure.key" "$KEYS/azure.crt")"
cp "$MAC2/azure.crt" "$SVC/azure-mac2.crt"
check "with the second Mac's certificate added, this Mac still signs with its own" 0 "ac-selfcheck ok" "$K" ac-selfcheck
[ "$(shasum -a 256 "$KEYS/azure.key" "$KEYS/azure.crt")" = "$before" ] && pass "this Mac's key and certificate are unchanged" || fail "this Mac's credential changed"
# The same policy (tenant, client, account, profile) with the other Mac's key: what that
# Mac's signer does. Swapped in here, then put back.
mv "$KEYS/azure.key" "$tmp/mac1.key"; mv "$KEYS/azure.crt" "$tmp/mac1.crt"
cp "$MAC2/azure.key" "$KEYS/azure.key"; cp "$MAC2/azure.crt" "$KEYS/azure.crt"; chmod 600 "$KEYS/azure.key"
check "the other Mac's credential signs under the same policy" 0 "ac-selfcheck ok" "$K" ac-selfcheck
rm -f "$KEYS/azure.key" "$KEYS/azure.crt"
mv "$tmp/mac1.key" "$KEYS/azure.key"; mv "$tmp/mac1.crt" "$KEYS/azure.crt"
# A lost Mac: its certificate deleted from the registration; the other Mac goes on.
mv "$SVC/azure-mac2.crt" "$tmp/azure-mac2.crt.removed"
check "the other Mac's certificate deleted: this Mac still signs" 0 "ac-selfcheck ok" "$K" ac-selfcheck
mv "$SVC/azure.crt" "$tmp/azure.crt.removed"
cp "$MAC2/azure.crt" "$SVC/azure-mac2.crt"
check "this Mac's certificate deleted: its tokens are refused" 3 "could not get an Azure signing token: x5t#S256" "$K" ac-selfcheck
mv "$tmp/azure.crt.removed" "$SVC/azure.crt"
rm -f "$SVC/azure-mac2.crt"
[ "$(shasum -a 256 "$KEYS/azure.key" "$KEYS/azure.crt")" = "$before" ] && pass "and this Mac's credential is its own again, unchanged" || fail "credential not restored"

echo "== the token path =="
mv "$SVC/azure.crt" "$SVC/azure.crt.real"
cp "$PKI/tsa.pem" "$SVC/azure.crt"
check "a certificate Entra doesn't hold: Entra's refusal comes through" 3 "could not get an Azure signing token: x5t#S256" "$K" ac-selfcheck
mv "$SVC/azure.crt.real" "$SVC/azure.crt"
mv "$TROOT/var/k2sign/keys/azure.key" "$tmp/azure.key.saved"
mv "$TROOT/var/k2sign/keys/azure.crt" "$tmp/azure.crt.saved"
printf 'not-the-secret\n' > "$tmp/sec"
check_in "azure-secret (the fallback) stores a secret" "$tmp/sec" 0 "Azure client secret saved" "$ADM" azure-secret --stdin
check "a wrong secret is refused by Entra" 3 "could not get an Azure signing token: AADSTS7000215" "$K" ac-selfcheck
printf 'the-real-secret-value\n' > "$tmp/sec"
printf 'the-real-secret-value\n' > "$SVC/secret"
check_in "the right secret" "$tmp/sec" 0 "Azure client secret saved" "$ADM" azure-secret --stdin
check "ac-selfcheck works with the secret" 0 "ac-selfcheck ok" "$K" ac-selfcheck
rm -f "$TROOT/var/k2sign/keys/azure.secret"
mv "$tmp/azure.key.saved" "$TROOT/var/k2sign/keys/azure.key"
mv "$tmp/azure.crt.saved" "$TROOT/var/k2sign/keys/azure.crt"

echo "== hostile files =="
python3 -I - "$tmp" <<'PY'
import os, sys
t = sys.argv[1]
def tlv(tag, v):
    n = len(v)
    if n < 0x80:
        return bytes([tag, n]) + v
    b = n.to_bytes((n.bit_length() + 7) // 8, "big")
    return bytes([tag, 0x80 | len(b)]) + b + v
open(os.path.join(t, "oid.der"), "wb").write(tlv(0x30, tlv(0x06, b"\x2a" + b"\xff" * 200000 + b"\x01")))
open(os.path.join(t, "huge.der"), "wb").write(tlv(0x30, b"\0" * (2 << 20)))
open(os.path.join(t, "trail.der"), "wb").write(tlv(0x30, tlv(0x02, b"\x01")) + b"\x41" * 16)
PY
mk "$tmp/h-oid.exe" x64 --version "$V" --cert-file "$tmp/oid.der"
mk "$tmp/h-huge.exe" x64 --version "$V" --cert-file "$tmp/huge.der"
mk "$tmp/h-trail.exe" x64 --version "$V" --cert-file "$tmp/trail.der"
# facts_says <what> <file> <text> <max seconds>: the reader names it, in good time.
facts_says() {
    local t0 t1 out
    t0="$(date +%s)"
    out="$("${FACTS[@]}" "$2" --roots "$PKI/ca-root.pem")"
    t1="$(date +%s)"
    if ! grep -qF -- "$3" <<<"$out"; then fail "$1" "no '$3' in: $out"; return; fi
    if [ $((t1 - t0)) -gt "$4" ]; then fail "$1" "took $((t1 - t0)) s"; return; fi
    pass "$1"
}
facts_says "a 200 KB OID: refused, in under 5 s" "$tmp/h-oid.exe" "an OID of 200002 bytes" 5
facts_says "a 2 MB certificate table: refused, unread" "$tmp/h-huge.exe" "over the 1048576 limit" 5
facts_says "bytes after the signature data" "$tmp/h-trail.exe" "unexpected bytes after the signature data" 5
python3 -I - "$tmp/gui.signed" "$tmp/h-pad.exe" <<'PY'
import struct, sys
b = bytearray(open(sys.argv[1], "rb").read())
pe = struct.unpack_from("<I", b, 0x3C)[0]
sec = pe + 24 + 112 + 32
off, size = struct.unpack_from("<II", b, sec)
length = struct.unpack_from("<I", b, off)[0]
assert (length + 7) & ~7 == size, (length, size)
if length == size:
    # jsign counted its padding: make room for a byte that shouldn't be there.
    b += b"\x41" * 8
    struct.pack_into("<I", b, sec + 4, size + 8)
    struct.pack_into("<I", b, off, size + 1)
else:
    b[off + size - 1] = 0x41
open(sys.argv[2], "wb").write(bytes(b))
PY
facts_says "a non-zero byte in the table's padding" "$tmp/h-pad.exe" "non-zero bytes in the certificate table's padding" 5
# Input files: refused from the headers alone, before any DER or openssl.
V_H=0.46.73
read -r WH1 WH2 < <(WIN_NAMES "$V_H")
if r="$(open_session "$V_H" "${MAC_ASSETS[@]}" "$WH1" "$WH2" --windows)"; then pass "a session"; else fail "session" "$r"; fi
: > "$tmp/ossl.log"
refuses "a hostile signed input is refused from its headers" "$tmp/h-oid.exe" "already has an Authenticode signature" gui "$V_H"
python3 -I "$REPO/scripts/k2sign/authenticode.py" header "$tmp/h-oid.exe" > "$tmp/h.json"
grep -q '"signed": true' "$tmp/h.json" && grep -q '"machine": "x64"' "$tmp/h.json" && pass "header: machine and signed, from the headers alone" || fail "header" "$(cat "$tmp/h.json")"
rc=0; python3 -I "$REPO/scripts/k2sign/authenticode.py" header "$REPO/README.md" 2>/dev/null >/dev/null || rc=$?
[ "$rc" = 3 ] && pass "header: not a PE is exit 3" || fail "header on a non-PE" "exit $rc"
grep -q 'ac_facts(ctx, inp' "$REPO/scripts/k2sign/k2sign.py" && fail "the signer still parses an input's signature" || pass "the signer never parses an input's signature"
refuses "frpc bytes are checked against the pin before anything reads them" "$REPO/README.md" "frpc.exe is not the pinned frp" frpc "$V_H"
# A file full of the version key must not keep the evidence check busy.
python3 -I - "$tmp/h-pv.exe" "$OS/mkpe.py" <<'PY'
import subprocess, sys
out, mk = sys.argv[1:3]
subprocess.run([sys.executable, "-I", mk, out, "x64"], check=True)
key = "ProductVersion".encode("utf-16-le") + b"\0\0"
open(out, "ab").write((key + b"A\x00" * 200) * 40000)
PY
t0="$(date +%s)"
refuses "a file full of the version key: refused, quickly" "$tmp/h-pv.exe" "k2.exe's ProductVersion is missing" gui "$V_H"
[ $(($(date +%s) - t0)) -le 20 ] && pass "in under 20 s" || fail "the evidence check took $(($(date +%s) - t0)) s"

echo "== nothing can hold the signer's lock for long =="
VD=0.46.74
read -r WD1 WD2 < <(WIN_NAMES "$VD")
if r="$(open_session "$VD" "${MAC_ASSETS[@]}" "$WD1" "$WD2" --windows)"; then pass "a session"; else fail "session" "$r"; fi
mk "$tmp/guiD.exe" x64 --version "$VD"
touch "$SVC/tsa-hang"
K2SIGN_TEST_AC_DEADLINE=3 refuses "a timestamp server that never answers: the call ends" "$tmp/guiD.exe" "took longer than 3 s; nothing was returned" gui "$VD"
rm -f "$SVC/tsa-hang"
t0="$(date +%s)"
ac_ok "the next call runs: the lock was released" "$tmp/guiD.exe" "$tmp/guiD.signed" gui "$VD"
[ -z "$(find "$TROOT/var/k2sign/tmp" -mindepth 1 2>/dev/null | head -1)" ] && pass "and the stuck call's scratch is gone" || fail "scratch left" "$(find "$TROOT/var/k2sign/tmp" -mindepth 1 | head -3)"

echo "== status shows what the session signed; the self-check is on the record =="
"$K" status "$VD" > "$tmp/st.json"
python3 -I - "$tmp/st.json" "$(sum "$tmp/guiD.exe")" "$(sum "$tmp/guiD.signed")" <<'PY' && pass "status lists each role's input and output hashes" || fail "status ac_signed" "$(cat "$tmp/st.json")"
import json, sys
s = json.load(open(sys.argv[1]))["session"]["ac_signed"]
assert s["gui"] == [{"in": sys.argv[2], "out": [sys.argv[3]]}], s
PY
grep -q 'SIGNED.*ac.*stub.*ac-selfcheck' "$AUDIT/selfcheck/signatures.tsv" && pass "ac-selfcheck writes an audit line" || fail "no self-check audit line" "$(cat "$AUDIT/selfcheck/signatures.tsv" 2>/dev/null)"
for f in "$REPO/scripts/k2sign/approve/main.swift" "$REPO/scripts/lib/sign-approve.sh"; do
    grep -qF 'Windows programs signed as' "$f" && grep -qF 'ac_files' "$f" && grep -qF 'ac_unchecked' "$f" \
        && pass "$(basename "$f") takes the sheet's counts from the challenge" || fail "sheet text in $f"
    if grep -qE 'up to 1[0-9] Windows programs' "$f"; then fail "$(basename "$f") still has a fixed count"; else pass "$(basename "$f") has no fixed count"; fi
done
( source "$REPO/scripts/lib/sign-approve.sh"
  [ "$(k2sa_challenge_field "$tmp/c.json" ac_files)" = 13 ] && [ "$(k2sa_challenge_field "$tmp/c.json" ac_unchecked)" = "k2.exe, k2-daemon.exe, the 3 document workers, the uninstaller and the installer" ] ) \
    && pass "the terminal line reads the challenge's counts" || fail "k2sa_challenge_field"
if grep -q 'about 10' "$REPO/scripts/k2sign/approve/main.swift" "$REPO/scripts/lib/sign-approve.sh"; then fail "'about 10' is still on the sheet"; else pass "'about 10' is gone"; fi

echo "== test 8: no secret on argv, and the token file is gone =="
V9=0.46.75
read -r W91 W92 < <(WIN_NAMES "$V9")
if r="$(open_session "$V9" "${MAC_ASSETS[@]}" "$W91" "$W92" --windows)"; then pass "a session"; else fail "session" "$r"; fi
mk "$tmp/gui9.exe" x64 --version "$V9"
: > "$tmp/ps.log"
( while :; do /usr/bin/pgrep -lf . >> "$tmp/ps.log" 2>/dev/null || true; sleep 0.02; done ) &
PS_PID=$!
rc=0
"$K" ac gui "$V9" < "$tmp/gui9.exe" > "$tmp/gui9.signed" 2>"$tmp/e" || rc=$?
kill "$PS_PID" 2>/dev/null; wait "$PS_PID" 2>/dev/null || true
[ "$rc" = 0 ] && pass "signed while sampling every process's argv" || fail "sign under sampling" "exit $rc: $(cat "$tmp/e")"
grep -q 'jsign.jar' "$tmp/ps.log" && pass "the sampler saw jsign run ($(grep -c 'jsign.jar' "$tmp/ps.log") samples)" || fail "the sampler never saw jsign" "$(wc -l < "$tmp/ps.log") lines"
grep -q 'storepass file:' "$tmp/ps.log" && pass "jsign got the token as file:<path>" || fail "no file: storepass on argv"
grep -q '/dev/fd/' "$tmp/ps.log" || echo "  (the openssl assertion step was too quick to sample)"
if grep -qF -- "$STORE_PASS" "$tmp/ps.log"; then fail "THE TOKEN IS ON ARGV" "$(grep -F -- "$STORE_PASS" "$tmp/ps.log" | head -2)"; else pass "the token is on no process's argv"; fi
if grep -F -- "$TROOT/var/k2sign/keys/" "$tmp/ps.log" | grep -q .; then fail "a key path is on argv" "$(grep -F -- "$TROOT/var/k2sign/keys/" "$tmp/ps.log" | head -2)"; else pass "no key path on any argv"; fi
if grep -qE '[0-9a-f-]{36}\|[0-9a-f-]{36}\|' "$tmp/ps.log"; then fail "a tenant|client|secret triple is on argv"; else pass "no tenant|client|secret triple on argv"; fi
left="$(find "$TROOT/var/k2sign/tmp" -mindepth 1 2>/dev/null | head -3)"
[ -z "$left" ] && pass "the signer's tmp is empty after the call (the token file is gone)" || fail "tmp not empty" "$left"
if grep -rqF -- "$STORE_PASS" "$AUDIT"; then fail "the token is in the audit log"; else pass "the token is not in the audit log"; fi

echo "== the session's signature cap =="
V10=0.46.77
read -r WA1 WA2 < <(WIN_NAMES "$V10")
if r="$(open_session "$V10" "$WA1" "$WA2" --windows)"; then pass "a small session (2 assets: 8 + 26 = 34 signatures)"; else fail "session" "$r"; fi
mk "$tmp/guiA.exe" x64 --version "$V10"
n=0
while "$K" ac gui "$V10" < "$tmp/guiA.exe" > /dev/null 2>"$tmp/e"; do
    n=$((n + 1))
    [ "$n" -le 40 ] || break
done
[ "$n" = 34 ] && grep -qF "the session for $V10 reached its 34 signatures" "$tmp/e" && pass "the session stops at its cap, after 34" || fail "cap" "signed $n times: $(cat "$tmp/e")"

echo "== a file of odd length: the padding before the signature is allowed for =="
read -r WU1 WU2 < <(WIN_NAMES 0.46.78)
if r="$(open_session 0.46.78 "${MAC_ASSETS[@]}" "$WU1" "$WU2" --windows)"; then pass "a session"; else fail "session" "$r"; fi
ac_ok "an unaligned PE signs and passes the output checks" "$tmp/gui-unaligned.exe" "$tmp/gui-unaligned.signed" gui 0.46.78

echo "== ProductVersion in a real k2.exe's shape: the key also appears before non-version bytes =="
mk "$tmp/gui-noise.exe" x64 --version 0.46.78 --pv-noise
ac_ok "the version resource counts, the noise doesn't" "$tmp/gui-noise.exe" "$tmp/gui-noise.signed" gui 0.46.78
read -r WN1 WN2 < <(WIN_NAMES 0.46.79)
if r="$(open_session 0.46.79 "${MAC_ASSETS[@]}" "$WN1" "$WN2" --windows)"; then pass "a session"; else fail "session" "$r"; fi
mk "$tmp/gui-noise-only.exe" x64 --pv-noise
refuses "noise and no version" "$tmp/gui-noise-only.exe" "k2.exe's ProductVersion is missing, the session is 0.46.79" gui 0.46.79

echo "== the k5 brand: one release is one brand, decided by the setup the approval names =="
VK=0.46.90
mk "$tmp/k5gui.exe" x64 --version "$VK"
mk "$tmp/k2gui-k.exe" x64 --version "$VK" --salt k2name
# k5-cli's build.rs writes K5_CLI_VERSION=<v> NUL-ended: a placeholder byte becomes the NUL.
k5cli() { # <out> <mark version>
    mk "$1" x64 --marker "K5_CLI_VERSION=$2@" --salt "cli$2"
    python3 -I - "$1" "$2" <<'PY'
import sys
p, v = sys.argv[1:3]
b = open(p, "rb").read()
m = ("K5_CLI_VERSION=%s@" % v).encode()
assert b.count(m) == 1
open(p, "wb").write(b.replace(m, m[:-1] + b"\0"))
PY
}
k5cli "$tmp/k5cli.exe" "$VK"
k5cli "$tmp/k5cli-old.exe" 0.46.1
mk "$tmp/k5cli-none.exe" x64 --salt nomark
mk "$tmp/setupK.exe" x86 --nsis --salt k5setup
check "an approval naming both brands' setups can't open Windows signing" 3 "names more than one Windows setup" \
    "$K" challenge "$VK" "$B1" setup.exe "K2_${VK}_x64-setup.exe" "K5_${VK}_x64-setup.exe" --windows
if r="$(open_session "$VK" setup.exe "K5_${VK}_x64-setup.exe" --windows)"; then pass "a K5 session"; else fail "K5 session" "$r"; fi
python3 -I - "$tmp/c.json" <<'PY' && pass "a K5 challenge: 14 files, k5-app.exe and k5-cli.exe on the sheet" || fail "K5 challenge" "$(cat "$tmp/c.json")"
import json, sys
c = json.load(open(sys.argv[1]))
assert c["ac_files"] == 14, c["ac_files"]
assert c["ac_unchecked"] == "k5-app.exe, k2-daemon.exe, k5-cli.exe, the 3 document workers, the uninstaller and the installer", c["ac_unchecked"]
assert c["max_signatures"] == 2 * 2 + 4 + 14 * 2, c["max_signatures"]
PY
refuses "a K5 release won't sign k2.exe" "$tmp/k2gui-k.exe" "the app of a K5 release is k5-app.exe, not k2.exe" gui "$VK" k2.exe
ac_ok "a K5 release signs k5-app.exe (the default name)" "$tmp/k5gui.exe" "$tmp/k5gui.signed" gui "$VK"
refuses "k5-cli with another release's mark" "$tmp/k5cli-old.exe" "k5-cli.exe carries K5_CLI_VERSION 0.46.1, the session is $VK" cli "$VK" k5-cli-x86_64-pc-windows-msvc.exe
refuses "k5-cli with no mark" "$tmp/k5cli-none.exe" "k5-cli.exe carries K5_CLI_VERSION none, the session is $VK" cli "$VK"
refuses "cli under another name" "$tmp/k5cli.exe" "evil.exe is not the k5 command's program (k5-cli.exe)" cli "$VK" evil.exe
ac_ok "k5-cli signs, under Tauri's staged name" "$tmp/k5cli.exe" "$tmp/k5cli.signed" cli "$VK" k5-cli-x86_64-pc-windows-msvc.exe
refuses "a K5 release won't sign a K2-named installer" "$tmp/setupK.exe" "the installer is named K2_${VK}_x64-setup.exe, the session is $VK" installer "$VK" "K2_${VK}_x64-setup.exe"
ac_ok "a K5 release signs its K5 installer (the default name)" "$tmp/setupK.exe" "$tmp/setupK.signed" installer "$VK"
check_in "u2 of the K5 setup this signer signed" "$tmp/setupK.signed" 0 "" "$K" sign u2 "K5_${VK}_x64-setup.exe" "$VK" raw
VK2=0.46.91
mk "$tmp/k5gui2.exe" x64 --version "$VK2"
k5cli "$tmp/k5cli2.exe" "$VK2"
if r="$(open_session "$VK2" setup.exe "K2_${VK2}_x64-setup.exe" --windows)"; then pass "a K2 session"; else fail "K2 session" "$r"; fi
refuses "a K2 release won't sign k5-app.exe" "$tmp/k5gui2.exe" "the app of a K2 release is k2.exe, not k5-app.exe" gui "$VK2" k5-app.exe
refuses "a K2 release ships no k5-cli" "$tmp/k5cli2.exe" "a K2 release ships no k5-cli.exe" cli "$VK2" k5-cli-x86_64-pc-windows-msvc.exe


python3 -I - "$tmp/k5gui.signed" "$tmp/k5gui2.exe" <<'PY' && pass "a K5 signature names the program K5 at https://k5.dev (the UAC prompt and the signature's details)" || fail "K5 name/url in the signature"
import sys
b = open(sys.argv[1], "rb").read()
assert b"https://k5.dev" in b and b"https://k2.dev" not in b, "url"
assert "K5".encode("utf-16-be") in b, "program name"
PY
python3 -I - "$tmp/gui.signed" <<'PY' && pass "a K2 signature names the program K2 at https://k2.dev" || fail "K2 name/url in the signature"
import sys
b = open(sys.argv[1], "rb").read()
assert b"https://k2.dev" in b and b"https://k5.dev" not in b, "url"
assert "K2".encode("utf-16-be") in b, "program name"
PY

echo "== a phone approval (signed-approval k2.release v2) grants Windows code signing =="
# The phone's payload must carry the ac slot, its budget and what it allows; a v1 payload
# (what a phone approves for a release with no Windows code signing) never opens it.
/usr/bin/openssl ecparam -name prime256v1 -genkey -noout -out "$tmp/phone.key" 2>/dev/null
/usr/bin/openssl ec -in "$tmp/phone.key" -pubout -out "$tmp/phone.pem" 2>/dev/null
PHONE_ID="$(/usr/bin/openssl pkey -pubin -in "$tmp/phone.pem" -outform DER 2>/dev/null | /usr/bin/openssl dgst -sha256 -r | cut -c1-64)"
phone_record() { # <payload> <out>
    /usr/bin/openssl dgst -sha256 -sign "$tmp/phone.key" -out "$2.sig" "$1"
    python3 -I - "$1" "$PHONE_ID" "$2.sig" "$2" <<'PY'
import base64, json, sys
p, kid, sig, out = sys.argv[1:5]
open(out, "w").write(json.dumps({"v": 1, "payload_b64": base64.b64encode(open(p, "rb").read()).decode(), "key_id": kid,
                                 "alg": "ES256", "sig_b64": base64.b64encode(open(sig, "rb").read()).decode()}))
PY
}
# A key enrolled by hand carries no App Attest: this test's policy takes it.
sed -i '' 's/^require_attest = production$/require_attest = none/' "$TROOT/usr/local/etc/k2sign/policy"
"$ADM" repin >/dev/null 2>&1
check "the phone's key is enrolled" 0 "approver phone-bio added" "$ADM" add-approver phone-bio "$tmp/phone.pem" --person alex --check biometric --view device
VP=0.46.92
"$K" challenge "$VP" "$B1" setup.exe "K2_${VP}_x64-setup.exe" --windows --format sa1 > "$tmp/pp.bin" 2>"$tmp/e" || fail "sa1 challenge" "$(cat "$tmp/e")"
python3 -I - "$tmp/pp.bin" <<'PY' && pass "the phone's payload is k2.release v2: the ac slot, the publisher, 13 programs each at most twice, the unchecked list, and the budget" || fail "v2 payload" "$(tr '\0' '|' < "$tmp/pp.bin")"
import json, sys
b = open(sys.argv[1], "rb").read()
p = b"K2-SIGNED-APPROVAL-1\x00"
d = json.loads(b[len(p):])
assert d["kind"] == "k2.release" and d["kind_v"] == 2, d
x = d["body"]
assert x["slots"] == ["u1", "u2", "ac"], x["slots"]
assert x["ac_subject"] == "LZTEK, LLC" and x["ac_files"] == 13 and x["ac_max_per_role"] == 2, x
assert x["ac_unchecked"] == "k2.exe, k2-daemon.exe, the 3 document workers, the uninstaller and the installer", x
assert x["max_signatures"] == 2 * 2 + 4 + 13 * 2, x["max_signatures"]
PY
phone_record "$tmp/pp.bin" "$tmp/pp.json"
check_in "the phone's approval opens the session" "$tmp/pp.json" 0 "approved until" "$K" approve "$(python3 -I -c 'import json,sys; b=open(sys.argv[1],"rb").read(); print(json.loads(b[b.index(b"\0")+1:])["nonce"])' "$tmp/pp.bin")" --record
mk "$tmp/guiP.exe" x64 --version "$VP"
ac_ok "a phone-approved release signs Windows programs" "$tmp/guiP.exe" "$tmp/guiP.signed" gui "$VP"
VP1=0.46.93
"$K" challenge "$VP1" "$B1" K2.app.tar.gz --format sa1 > "$tmp/pp1.bin" 2>"$tmp/e" || fail "sa1 challenge v1" "$(cat "$tmp/e")"
python3 -I -c 'import json,sys; b=open(sys.argv[1],"rb").read(); d=json.loads(b[b.index(b"\0")+1:]); assert d["kind_v"]==1 and "ac" not in d["body"]["slots"] and "ac_files" not in d["body"], d' "$tmp/pp1.bin" \
    && pass "a release with no Windows setup stays k2.release v1 (a phone that reads only v1 approves it)" || fail "v1 payload"
phone_record "$tmp/pp1.bin" "$tmp/pp1.json"
check_in "the phone approves the v1 release" "$tmp/pp1.json" 0 "approved until" "$K" approve "$(python3 -I -c 'import json,sys; b=open(sys.argv[1],"rb").read(); print(json.loads(b[b.index(b"\0")+1:])["nonce"])' "$tmp/pp1.bin")" --record
mk "$tmp/guiP1.exe" x64 --version "$VP1"
refuses "a v1 phone approval never grants Windows code signing" "$tmp/guiP1.exe" "Windows not approved for $VP1" gui "$VP1"

echo "== the sheet and the terminal never render a control character from the challenge =="
APPBIN="$tmp/approve-bin"
/usr/bin/swiftc -O "$REPO/scripts/k2sign/approve/main.swift" -o "$APPBIN" 2>"$tmp/swift.err" \
    || { fail "swiftc could not build K2 Release Approve" "$(head -5 "$tmp/swift.err")"; }
python3 -I - "$tmp/c.json" "$tmp/c-ctl.json" <<'PY'
import json, sys
c = json.load(open(sys.argv[1]))
c["ac_subject"] = "LZTEK\u001b[31m, LLC\nX\u0007"
c["ac_unchecked"] = "k2.exe\u001b]0;evil\u0007 and\rmore"
open(sys.argv[2], "w").write(json.dumps(c, sort_keys=True, separators=(",", ":")))
PY
"$APPBIN" --describe "$tmp/c-ctl.json" > "$tmp/sheet.txt" 2>&1 || true
if LC_ALL=C grep -q "$(printf '\033')" "$tmp/sheet.txt" || [ "$(LC_ALL=C tr -d '\n' < "$tmp/sheet.txt" | wc -c)" != "$(LC_ALL=C tr -d '\n\a\r' < "$tmp/sheet.txt" | wc -c)" ]; then
    fail "the sheet rendered a control character" "$(od -c "$tmp/sheet.txt" | head -5)"
elif grep -qF "signed as LZTEK[31m, LLCX, each at most twice (k2.exe]0;evil andmore have no independent check)" "$tmp/sheet.txt"; then
    pass "the sheet drops control characters from ac_subject and ac_unchecked"
else
    fail "sheet text" "$(cat "$tmp/sheet.txt")"
fi
( source "$REPO/scripts/lib/sign-approve.sh"
  out="$(k2sa_challenge_ac_subject "$tmp/c-ctl.json")$(k2sa_challenge_field "$tmp/c-ctl.json" ac_unchecked)"
  [ "$out" = "LZTEK[31m, LLCXk2.exe]0;evil andmore" ] ) && pass "the terminal line drops them too" || fail "terminal control characters"
finish
