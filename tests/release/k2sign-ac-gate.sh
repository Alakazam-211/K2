#!/usr/bin/env bash
# k2sign-ac-gate.sh — the release Mac's check of a signed Windows installer
# (prd-windows-authenticode-and-omarchy-listing-v1 test 10): real jsign signatures from
# a fixture store, read by scripts/lib/windows-authenticode-gate.sh. 7zz is a stub here
# that "extracts" a prepared folder, because a real NSIS installer needs makensis; the
# real 7zz on a real installer was checked on K2-WIN-AX41's output (W0).
#   bash tests/release/k2sign-ac-gate.sh
set -euo pipefail
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
FX="$REPO/tests/release/fixtures"
# shellcheck source=fixtures/ac-tools.sh
source "$FX/ac-tools.sh"
# shellcheck source=../../scripts/lib/windows-authenticode-gate.sh
source "$REPO/scripts/lib/windows-authenticode-gate.sh"
npass=0 nfail=0
pass() { echo "  ok: $1"; npass=$((npass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || echo "        $2" >&2; nfail=$((nfail + 1)); }
[ "$(uname -s)" = Darwin ] || { echo "FAIL: this test runs on macOS (the gate runs on the release Mac)" >&2; exit 1; }
tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-ac-gate-test.XXXXXX")"
tmp="$(cd "$tmp" && pwd -P)"
SVC_PID=""
# Keep the exit status: bash 3.2 can lose it through an EXIT trap, and a test that
# died must never read as a pass.
trap 'rc=$?; [ -z "$SVC_PID" ] || kill "$SVC_PID" 2>/dev/null; rm -rf "$tmp"; exit $rc' EXIT
unset K2_WIN_ACK_UNSHIPPED || true

ac_tools_fetch "$tmp"
PKI="$tmp/pki"
mkdir -p "$PKI" "$tmp/jre" "$tmp/svc" "$tmp/bin"
ac_make_pki "$PKI"
tar -xzf "$JRE_TGZ" -C "$tmp/jre"
JAVA="$(echo "$tmp"/jre/*/Contents/Home/bin/java)"
cp "$PKI/tsa.pem" "$PKI/tsa.key" "$PKI/chain.pem" "$tmp/svc/"
python3 -I "$FX/fake_ac_services.py" "$tmp/svc" t c "$PKI/store.pass" &
SVC_PID=$!
for _ in $(seq 50); do [ -s "$tmp/svc/port" ] && break; sleep 0.1; done
[ -s "$tmp/svc/port" ] || { echo "FAIL: the fake services did not start" >&2; exit 1; }
TSA="http://127.0.0.1:$(cat "$tmp/svc/port")/tsa"

# sign <in> <out> [<store name>] [notsa]
sign() {
    local args=()
    [ "${4:-}" = notsa ] || args=(--tsaurl "$TSA" --tsmode RFC3161)
    mkdir -p "$tmp/sgn"
    cp "$1" "$tmp/sgn/f.exe"
    # jsign goes by the extension, and the fixtures have odd names.
    "$JAVA" -jar "$JSIGN_JAR" --storetype PKCS12 --keystore "$PKI/${3:-good}.p12" --storepass "file:$PKI/store.pass" \
        --alias fixture --alg SHA-256 ${args[@]+"${args[@]}"} "$tmp/sgn/f.exe" >/dev/null 2>"$tmp/jsign.err" \
        || { echo "FAIL: fixture signing failed: $(cat "$tmp/jsign.err")" >&2; exit 1; }
    cp "$tmp/sgn/f.exe" "$2"
}
mk() { python3 -I "$FX/mkpe.py" "$@"; }
sha() { shasum -a 256 "$1" | awk '{print $1}'; }

V=0.46.7
NAME="K2_${V}_x64-setup.exe"
mk "$tmp/setup-unsigned.exe" x86 --nsis
mkdir -p "$tmp/in" "$tmp/inner/\$PLUGINSDIR" "$tmp/inner/_up_/cli" "$tmp/good"
mk "$tmp/in/k2.exe" x64 --salt gui
mk "$tmp/in/k2-daemon.exe" x64 --salt daemon
mk "$tmp/in/frpc.exe" x64 --salt frpc
mk "$tmp/in/uninstall.exe" x86 --nsis --salt uninst
for w in k2-export k2-deckrender k2-scenerender; do mk "$tmp/in/$w.exe" x64 --salt "$w"; done
for p in System nsDialogs StartMenu NSISdl nsis_tauri_utils; do mk "$tmp/in/$p.dll" x86 --salt "$p"; done
for f in k2.exe k2-daemon.exe frpc.exe uninstall.exe k2-export.exe k2-deckrender.exe k2-scenerender.exe; do sign "$tmp/in/$f" "$tmp/inner/$f"; done
for p in System nsDialogs StartMenu NSISdl nsis_tauri_utils; do sign "$tmp/in/$p.dll" "$tmp/inner/\$PLUGINSDIR/$p.dll"; done
printf '#!/bin/bash\n' > "$tmp/inner/_up_/cli/k2"
sign "$tmp/setup-unsigned.exe" "$tmp/good/$NAME"
C="$tmp/good/$NAME"
INNER="$tmp/inner"

# status_of <inner dir> <setup> [<role>=<extra output sha>]...: what `k2sign status`
# says this session signed: exactly the files given, plus any extras.
status_of() {
    python3 -I - "$@" <<'PY'
import hashlib, json, os, sys
inner, setup = sys.argv[1:3]
sha = lambda p: hashlib.sha256(open(p, "rb").read()).hexdigest()
m = {"k2.exe": "gui", "k5-app.exe": "gui", "k5-cli.exe": "cli", "k2-daemon.exe": "daemon", "frpc.exe": "frpc", "uninstall.exe": "uninstaller"}
for w in ("k2-export", "k2-deckrender", "k2-scenerender"):
    m["%s.exe" % w] = "worker:%s" % w
for p in ("System", "nsDialogs", "StartMenu", "NSISdl", "nsis_tauri_utils"):
    m["$PLUGINSDIR/%s.dll" % p] = "nsis-plugin:%s.dll" % p
s = {"installer": [{"in": "i", "out": [sha(setup)]}]}
for rel, key in m.items():
    if os.path.exists(os.path.join(inner, rel)):
        s[key] = [{"in": "i", "out": [sha(os.path.join(inner, rel))]}]
for extra in sys.argv[3:]:
    key, o = extra.split("=")
    s.setdefault(key, []).append({"in": "other", "out": [o]})
print(json.dumps({"ac_enabled": True, "session": {"ac_signed": s}}))
PY
}
status_of "$INNER" "$C" > "$tmp/status.json"

# A stub 7zz: copies the folder named by $K2_TEST_INNER to the -o folder.
cat > "$tmp/bin/7zz" <<'EOF'
#!/bin/bash
set -euo pipefail
[ -z "${K2_TEST_7ZZ_FAIL:-}" ] || { echo "ERROR: cannot open the file as archive" >&2; exit 2; }
for a in "$@"; do case "$a" in -o*) out="${a#-o}" ;; esac; done
mkdir -p "$out"
cp -R "$K2_TEST_INNER"/. "$out"/
EOF
chmod +x "$tmp/bin/7zz"
export K2_AC_7ZZ="$tmp/bin/7zz"

# gate <what> <want rc> <text> <setup> <inner> [status] [roots]
gate() {
    local what="$1" want="$2" text="$3" setup="$4" inner="$5" st="${6:-$tmp/status.json}" roots="${7:-$PKI/ca-root.pem}" rc=0
    K2_TEST_INNER="$inner" k2_ac_gate "$setup" "$roots" "$st" > "$tmp/out" 2>&1 || rc=$?
    if [ "$rc" != "$want" ]; then fail "$what" "exit $rc, wanted $want: $(cat "$tmp/out")"; return; fi
    if ! grep -qF -- "$text" "$tmp/out"; then fail "$what" "no '$text' in: $(cat "$tmp/out")"; return; fi
    pass "$what"
}
# inner_copy <name>: a copy of the good tree to change.
inner_copy() { rm -rf "$tmp/$1"; cp -R "$INNER" "$tmp/$1"; }
setup_case() { # <name> <store> [notsa]: a differently signed installer
    mkdir -p "$tmp/cases/$1"
    sign "$tmp/setup-unsigned.exe" "$tmp/cases/$1/$NAME" "$2" "${3:-}"
    status_of "$INNER" "$tmp/cases/$1/$NAME" > "$tmp/cases/$1/status.json"
}

echo "== the installer itself =="
mkdir -p "$tmp/unsigned"; cp "$tmp/setup-unsigned.exe" "$tmp/unsigned/$NAME"
gate "an unsigned installer" 1 "$NAME is not Authenticode-signed" "$tmp/unsigned/$NAME" "$INNER"
gate "a fully signed installer passes" 0 "$NAME and the 12 programs inside it are signed by O=LZTEK, LLC" "$C" "$INNER"
setup_case wrong wrong
gate "an installer signed by someone else" 1 "$NAME is signed by O=Wrong Co, expected O=LZTEK, LLC" "$tmp/cases/wrong/$NAME" "$INNER" "$tmp/cases/wrong/status.json"
setup_case longer longer
gate "a name that only starts like ours" 1 "$NAME is signed by O=LZTEK, LLC Evil, expected O=LZTEK, LLC" "$tmp/cases/longer/$NAME" "$INNER" "$tmp/cases/longer/status.json"
setup_case notsa good notsa
gate "an installer with no timestamp" 1 "$NAME has no timestamp countersignature" "$tmp/cases/notsa/$NAME" "$INNER" "$tmp/cases/notsa/status.json"
setup_case other otherchain
gate "the right name from a root nobody pinned" 1 "does not chain to the pinned roots" "$tmp/cases/other/$NAME" "$INNER" "$tmp/cases/other/status.json"
gate "a chain against the wrong roots file" 1 "does not chain to the pinned roots" "$C" "$INNER" "$tmp/status.json" "$PKI/other-root.pem"
python3 -I - "$C" "$tmp/tampered.exe" <<'PY'
import sys
b = bytearray(open(sys.argv[1], "rb").read())
b[0x210] ^= 1
open(sys.argv[2], "wb").write(bytes(b))
PY
mkdir -p "$tmp/t"; mv "$tmp/tampered.exe" "$tmp/t/$NAME"
gate "one changed byte" 1 "hash mismatch" "$tmp/t/$NAME" "$INNER"

echo "== the programs inside =="
inner_copy i1; cp "$tmp/in/k2-daemon.exe" "$tmp/i1/k2-daemon.exe"
gate "one PE inside unsigned" 1 "k2-daemon.exe inside the installer is not Authenticode-signed" "$C" "$tmp/i1"
inner_copy i2; sign "$tmp/in/frpc.exe" "$tmp/i2/frpc.exe" wrong
gate "one PE inside signed by someone else" 1 "frpc.exe inside the installer is signed by O=Wrong Co, expected O=LZTEK, LLC" "$C" "$tmp/i2"
inner_copy i3; cp "$tmp/in/System.dll" "$tmp/i3/\$PLUGINSDIR/System.dll"
gate "an unsigned plugin DLL, however deep" 1 "System.dll inside the installer is not Authenticode-signed" "$C" "$tmp/i3"
inner_copy i4; rm "$tmp/i4/uninstall.exe"
gate "the uninstaller missing" 1 "uninstall.exe is missing from the installer" "$C" "$tmp/i4"
inner_copy i4w; rm "$tmp/i4w/k2-deckrender.exe"
gate "a document worker missing" 1 "k2-deckrender.exe is missing from the installer" "$C" "$tmp/i4w"
inner_copy i4u; cp "$tmp/in/k2-scenerender.exe" "$tmp/i4u/k2-scenerender.exe"
gate "a document worker unsigned" 1 "k2-scenerender.exe inside the installer is not Authenticode-signed" "$C" "$tmp/i4u"
inner_copy i5; rm "$tmp/i5/\$PLUGINSDIR/NSISdl.dll"
gate "a plugin missing" 1 "NSISdl.dll is missing from the installer" "$C" "$tmp/i5"
inner_copy i6; sign "$tmp/in/k2.exe" "$tmp/i6/\$PLUGINSDIR/nsExec.dll"
gate "a program K2 doesn't ship, signed and all" 1 "nsExec.dll inside the installer is not a program K2 ships" "$C" "$tmp/i6"
inner_copy i7; cp "$tmp/in/k2.exe" "$tmp/i7/_up_/cli/readme.txt"
gate "an unsigned program with a .txt name is found by its content" 1 "_up_/cli/readme.txt inside the installer" "$C" "$tmp/i7"
rc=0
K2_TEST_7ZZ_FAIL=1 K2_TEST_INNER="$INNER" k2_ac_gate "$C" "$PKI/ca-root.pem" "$tmp/status.json" > "$tmp/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -qF "7zz could not read $NAME" "$tmp/out" && pass "7zz can't read it: fails, not skipped" || fail "7zz failure" "exit $rc: $(cat "$tmp/out")"

echo "== the K5 brand's installer =="
K5NAME="K5_${V}_x64-setup.exe"
mkdir -p "$tmp/k5good"
sign "$tmp/setup-unsigned.exe" "$tmp/k5good/$K5NAME"
K5C="$tmp/k5good/$K5NAME"
rm -rf "$tmp/k5inner"; cp -R "$INNER" "$tmp/k5inner"; rm "$tmp/k5inner/k2.exe"
mk "$tmp/in/k5-app.exe" x64 --salt k5gui
mk "$tmp/in/k5-cli.exe" x64 --salt k5cli
sign "$tmp/in/k5-app.exe" "$tmp/k5inner/k5-app.exe"
sign "$tmp/in/k5-cli.exe" "$tmp/k5inner/k5-cli.exe"
status_of "$tmp/k5inner" "$K5C" > "$tmp/st-k5.json"
gate "a K5 installer with k5-app.exe and k5-cli.exe passes" 0 "$K5NAME and the 13 programs inside it are signed by O=LZTEK, LLC" "$K5C" "$tmp/k5inner" "$tmp/st-k5.json"
rm -rf "$tmp/k5i2"; cp -R "$tmp/k5inner" "$tmp/k5i2"; rm "$tmp/k5i2/k5-cli.exe"
gate "a K5 installer without k5-cli.exe" 1 "k5-cli.exe is missing from the installer" "$K5C" "$tmp/k5i2" "$tmp/st-k5.json"
rm -rf "$tmp/k5i3"; cp -R "$tmp/k5inner" "$tmp/k5i3"; cp "$tmp/inner/k2.exe" "$tmp/k5i3/k2.exe"
gate "a K5 installer carrying K2's k2.exe" 1 "k2.exe inside the installer is not a program K2 ships" "$K5C" "$tmp/k5i3" "$tmp/st-k5.json"
gate "a K2 installer carrying k5-app.exe" 1 "k5-app.exe inside the installer is not a program K2 ships" "$C" "$tmp/k5inner"
mkdir -p "$tmp/other"; cp "$C" "$tmp/other/Other_${V}_x64-setup.exe"
gate "a setup that is neither brand's" 1 "is neither brand's setup" "$tmp/other/Other_${V}_x64-setup.exe" "$INNER"
status_of "$tmp/k5inner" "$K5C" "cli=$(printf 'c%.0s' $(seq 64))" > "$tmp/st-k5cli.json"
gate "ALARM: a k5-cli signature that didn't ship" 1 "ALARM: a cli signature that did not ship" "$K5C" "$tmp/k5inner" "$tmp/st-k5cli.json"

echo "== every program is from THIS session, and every signature shipped =="
inner_copy o1
mk "$tmp/older-k2.exe" x64 --salt older-build
sign "$tmp/older-k2.exe" "$tmp/o1/k2.exe"
gate "a k2.exe properly signed, but by an earlier session" 1 "gui ($(sha "$tmp/o1/k2.exe")) is signed, but this release's signing session never signed those bytes" "$C" "$tmp/o1"
EVIL="$(printf 'e%.0s' $(seq 64))"
status_of "$INNER" "$C" "daemon=$EVIL" > "$tmp/st-evil.json"
gate "ALARM: a daemon signature that didn't ship" 1 "ALARM: a daemon signature that did not ship: output $EVIL" "$C" "$INNER" "$tmp/st-evil.json"
status_of "$INNER" "$C" "uninstaller=$EVIL" > "$tmp/st-evil2.json"
gate "ALARM: an uninstaller signature that didn't ship" 1 "ALARM: a uninstaller signature that did not ship" "$C" "$INNER" "$tmp/st-evil2.json"
status_of "$INNER" "$C" "worker:k2-export=$EVIL" > "$tmp/st-evilw.json"
gate "ALARM: a worker signature that didn't ship" 1 "ALARM: a worker:k2-export signature that did not ship: output $EVIL" "$C" "$INNER" "$tmp/st-evilw.json"
status_of "$INNER" "$C" "installer=$EVIL" > "$tmp/st-evil3.json"
gate "ALARM: an installer signature that didn't ship" 1 "ALARM: a installer signature that did not ship" "$C" "$INNER" "$tmp/st-evil3.json"
status_of "$INNER" "$C" "gui=$EVIL" > "$tmp/st-evil4.json"
rc=0
K2_WIN_ACK_UNSHIPPED="$EVIL" K2_TEST_INNER="$INNER" k2_ac_gate "$C" "$PKI/ca-root.pem" "$tmp/st-evil4.json" > "$tmp/out" 2>&1 || rc=$?
[ "$rc" = 0 ] && pass "a re-run's signature passes only when named by its exact hash" || fail "ack" "exit $rc: $(cat "$tmp/out")"
rc=0
K2_WIN_ACK_UNSHIPPED="$(printf 'f%.0s' $(seq 64))" K2_TEST_INNER="$INNER" k2_ac_gate "$C" "$PKI/ca-root.pem" "$tmp/st-evil4.json" > "$tmp/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -qF 'ALARM' "$tmp/out" && pass "naming another hash doesn't pass" || fail "wrong ack" "exit $rc: $(cat "$tmp/out")"
status_of "$INNER" "$C" "frpc=$EVIL" "nsis-plugin:System.dll=$EVIL" > "$tmp/st-pinned.json"
gate "a re-signed frpc or plugin is no alarm: their input is pinned" 0 "every signature in this session shipped" "$C" "$INNER" "$tmp/st-pinned.json"
status_of "$INNER" "$C" "mystery=$EVIL" > "$tmp/st-mystery.json"
gate "a role the gate doesn't know" 1 "ALARM: this session signed an unknown role mystery" "$C" "$INNER" "$tmp/st-mystery.json"
printf '{"ac_enabled": true, "session": null}\n' > "$tmp/st-none.json"
gate "no session in the status" 1 "this release's signing session never signed those bytes" "$C" "$INNER" "$tmp/st-none.json"
rc=0
K2_TEST_INNER="$INNER" k2_ac_gate "$C" "$PKI/ca-root.pem" "$tmp/no-such.json" > "$tmp/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -qF 'no signer status at' "$tmp/out" && pass "no status file: fails" || fail "no status" "exit $rc: $(cat "$tmp/out")"

echo "== the pinned 7-Zip =="
unset K2_AC_7ZZ
export HOME="$tmp/home"
mkdir -p "$HOME"
Z="$(k2_ac_7zz)"
[ "$Z" = "$HOME/.k2-release-tools/7z2605/7zz" ] && "$Z" 2>&1 | grep -q '7-Zip' && pass "it downloads ip7z's release, checks the pin, and it runs" || fail "7zz fetch" "$Z"
printf 'tampered' >> "$HOME/.k2-release-tools/7z2605/7zz"
Z="$(k2_ac_7zz)"
"$Z" 2>&1 | grep -q '7-Zip' && pass "a changed 7zz doesn't survive: it's unpacked from the checked tarball each time" || fail "7zz tamper" "$(tail -c 100 "$Z" | od -c | tail -2)"
grep -q 'command -v 7zz\|brew install sevenzip' "$REPO/scripts/lib/windows-authenticode-gate.sh" "$REPO/scripts/windows-nsis-build.sh" && fail "something still takes 7zz from PATH" || pass "nothing takes 7zz from PATH"

echo "== the publisher comes from the policy =="
printf 'ac.subject_o = Wrong Co\n' > "$tmp/pol"
export K2_AC_POLICY_FILE="$tmp/pol"
[ "$(k2_ac_publisher)" = "Wrong Co" ] && pass "another policy, another name" || fail "policy file"
: > "$tmp/pol"
rc=0; k2_ac_publisher >/dev/null 2>"$tmp/e" || rc=$?
[ "$rc" = 1 ] && grep -qF 'no ac.subject_o' "$tmp/e" && pass "a policy with no publisher fails" || fail "empty policy" "exit $rc"
unset K2_AC_POLICY_FILE

echo
echo "$(basename "$0"): $npass passed, $nfail failed"
[ "$nfail" -eq 0 ]
