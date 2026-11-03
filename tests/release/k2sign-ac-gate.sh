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
    cp "$1" "$2"
    # jsign needs an .exe or .dll name; these fixtures are always one of the two.
    "$JAVA" -jar "$JSIGN_JAR" --storetype PKCS12 --keystore "$PKI/${3:-good}.p12" --storepass "file:$PKI/store.pass" \
        --alias fixture --alg SHA-256 ${args[@]+"${args[@]}"} "$2" >/dev/null 2>"$tmp/jsign.err" \
        || { echo "FAIL: fixture signing failed: $(cat "$tmp/jsign.err")" >&2; exit 1; }
}
mk() { python3 -I "$FX/mkpe.py" "$@"; }

V=0.46.7
NAME="K2_${V}_x64-setup.exe"
mk "$tmp/setup-unsigned.exe" x86 --nsis
mkdir -p "$tmp/in" "$tmp/cases"
mk "$tmp/in/k2.exe" x64 --salt gui
mk "$tmp/in/k2-daemon.exe" x64 --salt daemon
mk "$tmp/in/frpc.exe" x64 --salt frpc
mk "$tmp/in/System.dll" x86 --salt sys

make_case() { # <case> <installer store> [<inner file signed with another store> <store>] ...
    local c="$tmp/cases/$1" store="$2" f
    shift 2
    mkdir -p "$c/inner/\$PLUGINSDIR"
    for f in k2.exe k2-daemon.exe frpc.exe; do sign "$tmp/in/$f" "$c/inner/$f"; done
    sign "$tmp/in/System.dll" "$c/inner/\$PLUGINSDIR/System.dll"
    sign "$tmp/setup-unsigned.exe" "$c/$NAME" "$store"
}
# A stub 7zz: copies the folder named by $K2_TEST_INNER to the -o folder.
cat > "$tmp/bin/7zz" <<'EOF'
#!/bin/bash
set -euo pipefail
[ -z "${K2_TEST_7ZZ_FAIL:-}" ] || { echo "ERROR: cannot open the file as archive" >&2; exit 2; }
for a in "$@"; do case "$a" in -o*) out="${a#-o}" ;; esac; done
cp -R "$K2_TEST_INNER"/. "$out"/
EOF
chmod +x "$tmp/bin/7zz"
export PATH="$tmp/bin:$PATH"

# gate <what> <want rc> <text> <setup> <inner> [roots]
gate() {
    local what="$1" want="$2" text="$3" setup="$4" inner="$5" roots="${6:-$PKI/ca-root.pem}" rc=0
    K2_TEST_INNER="$inner" k2_ac_gate "$setup" "$roots" > "$tmp/out" 2>&1 || rc=$?
    if [ "$rc" != "$want" ]; then fail "$what" "exit $rc, wanted $want: $(cat "$tmp/out")"; return; fi
    if ! grep -qF -- "$text" "$tmp/out"; then fail "$what" "no '$text' in: $(cat "$tmp/out")"; return; fi
    pass "$what"
}

echo "== the installer itself =="
cp "$tmp/setup-unsigned.exe" "$tmp/$NAME"
gate "an unsigned installer" 1 "$NAME is not Authenticode-signed" "$tmp/$NAME" "$tmp/in"
make_case good good
C="$tmp/cases/good"
gate "a fully signed installer passes" 0 "$NAME and the 4 programs inside it are signed by O=LZTEK, LLC" "$C/$NAME" "$C/inner"
make_case wrong wrong
gate "an installer signed by someone else" 1 "$NAME is signed by O=Wrong Co, expected O=LZTEK, LLC" "$tmp/cases/wrong/$NAME" "$C/inner"
make_case longer longer
gate "a name that only starts like ours" 1 "$NAME is signed by O=LZTEK, LLC Evil, expected O=LZTEK, LLC" "$tmp/cases/longer/$NAME" "$C/inner"
mkdir -p "$tmp/notsa"
sign "$tmp/setup-unsigned.exe" "$tmp/notsa/$NAME" good notsa
gate "an installer with no timestamp" 1 "$NAME has no timestamp countersignature" "$tmp/notsa/$NAME" "$C/inner"
make_case other otherchain
gate "the right name from a root nobody pinned" 1 "does not chain to the pinned roots" "$tmp/cases/other/$NAME" "$C/inner"
gate "a chain against the wrong roots file" 1 "does not chain to the pinned roots" "$C/$NAME" "$C/inner" "$PKI/other-root.pem"
python3 -I - "$C/$NAME" "$tmp/tampered.exe" <<'PY'
import sys
b = bytearray(open(sys.argv[1], "rb").read())
b[0x210] ^= 1
open(sys.argv[2], "wb").write(bytes(b))
PY
mkdir -p "$tmp/t"; mv "$tmp/tampered.exe" "$tmp/t/$NAME"
gate "one changed byte" 1 "hash mismatch" "$tmp/t/$NAME" "$C/inner"

echo "== the programs inside =="
cp -R "$C/inner" "$tmp/inner-unsigned"
cp "$tmp/in/k2-daemon.exe" "$tmp/inner-unsigned/k2-daemon.exe"
gate "one PE inside unsigned" 1 "k2-daemon.exe inside the installer is not Authenticode-signed" "$C/$NAME" "$tmp/inner-unsigned"
cp -R "$C/inner" "$tmp/inner-wrong"
sign "$tmp/in/frpc.exe" "$tmp/inner-wrong/frpc.exe" wrong
gate "one PE inside signed by someone else" 1 "frpc.exe inside the installer is signed by O=Wrong Co, expected O=LZTEK, LLC" "$C/$NAME" "$tmp/inner-wrong"
cp -R "$C/inner" "$tmp/inner-plugin"
cp "$tmp/in/System.dll" "$tmp/inner-plugin/\$PLUGINSDIR/System.dll"
gate "an unsigned plugin DLL, however deep" 1 "System.dll inside the installer is not Authenticode-signed" "$C/$NAME" "$tmp/inner-plugin"
mkdir -p "$tmp/inner-few"
cp "$C/inner/k2.exe" "$tmp/inner-few/"
gate "too few programs: 7zz read something else" 1 "only 1 programs found inside $NAME" "$C/$NAME" "$tmp/inner-few"
rc=0
K2_TEST_7ZZ_FAIL=1 K2_TEST_INNER="$C/inner" k2_ac_gate "$C/$NAME" "$PKI/ca-root.pem" > "$tmp/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -qF "7zz could not read $NAME" "$tmp/out" && pass "7zz can't read it: fails, not skipped" || fail "7zz failure" "exit $rc: $(cat "$tmp/out")"
rm -f "$tmp/bin/7zz"
hash -r
rc=0
PATH="$tmp/bin:/usr/bin:/bin" K2_TEST_INNER="$C/inner" k2_ac_gate "$C/$NAME" "$PKI/ca-root.pem" > "$tmp/out" 2>&1 || rc=$?
[ "$rc" = 1 ] && grep -qF '7zz is not installed' "$tmp/out" && pass "no 7zz: fails, not skipped" || fail "no 7zz" "exit $rc: $(cat "$tmp/out")"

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
