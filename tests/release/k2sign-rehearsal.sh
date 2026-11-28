#!/usr/bin/env bash
# k2sign-rehearsal.sh: a rehearsal build (K5_REHEARSAL set, to any value,
# even empty) is never signed. In test mode (macOS, throwaway keys, no sudo,
# nothing outside a temp dir; run on a Mac mini, never on the release Mac's
# critical path):
#   bash tests/release/k2sign-rehearsal.sh
# The signer wrapper, the admin wrapper and k2sign.py each refuse it, and so
# does the release scripts' caller (sign-updater.sh's k2u_k2sign), which is
# the refusal that counts on the production path: sudo's env_reset drops
# the variable before the signer runs. The bites: each with its refusal
# taken out lets the call through.
source "$(dirname "$0")/k2sign_fixture.sh"
unset K5_REHEARSAL
L="$TROOT/usr/local/libexec/k2sign"

echo "== the wrappers =="
# Without it: preflight is refused for its own reason (no keys yet).
check "no K5_REHEARSAL: preflight answers on its own terms" 3 "no U2 public key pinned" "$K" preflight 0.46.6
for v in 1 0 yes ""; do
    check "K5_REHEARSAL='$v': the signer refuses" 3 "K5_REHEARSAL is set" env K5_REHEARSAL="$v" "$K" preflight 0.46.6
done
check "K5_REHEARSAL=1: the admin wrapper refuses" 3 "K5_REHEARSAL is set" env K5_REHEARSAL=1 "$ADM" list-approvers
grep -c 'K5_REHEARSAL is set' "$AUDIT" >/dev/null 2>&1 && fail "a refused rehearsal call wrote to the audit" || pass "a refused rehearsal call leaves no audit line"

echo "== k2sign.py itself (outside the wrappers) =="
py() { /usr/bin/env -i PATH=/usr/bin:/bin HOME="$TROOT/var/k2sign" LANG=C K2SIGN_TEST_ROOT="$TROOT" "$@"; }
PYBIN="$(sed -n "s/^K2SIGN_PYTHON='\(.*\)'$/\1/p" "$L/k2sign")"
[ -x "$PYBIN" ] || fail "the wrapper's python" "$PYBIN"
check "k2sign.py signer, K5_REHEARSAL=1: refused" 3 "K5_REHEARSAL is set" py K5_REHEARSAL=1 "$PYBIN" -I "$L/k2sign.py" signer preflight 0.46.6
check "k2sign.py signer, K5_REHEARSAL empty: refused" 3 "K5_REHEARSAL is set" py K5_REHEARSAL= "$PYBIN" -I "$L/k2sign.py" signer preflight 0.46.6
check "k2sign.py admin, K5_REHEARSAL=1: refused" 3 "K5_REHEARSAL is set" py K5_REHEARSAL=1 "$PYBIN" -I "$L/k2sign.py" admin list-approvers
check "k2sign.py signer without it: its own answer" 3 "no U2 public key pinned" py "$PYBIN" -I "$L/k2sign.py" signer preflight 0.46.6

echo "== the release scripts' caller (sign-updater.sh) =="
caller() {
    (
        set +e
        # shellcheck disable=SC1091
        source "$TREE/scripts/lib/sign-updater.sh"
        k2u_k2sign "$@"
    )
}
check "k2u_k2sign, K5_REHEARSAL=1: refused before the signer" 1 "K5_REHEARSAL is set: a rehearsal build is not for anyone" env K5_REHEARSAL=1 bash -c "$(declare -f caller); TREE='$TREE'; caller preflight 0.46.6"
check "k2u_k2sign, K5_REHEARSAL empty: refused" 1 "K5_REHEARSAL is set" env K5_REHEARSAL= bash -c "$(declare -f caller); TREE='$TREE'; caller preflight 0.46.6"
check "k2u_k2sign without it: reaches the signer" 3 "no U2 public key pinned" bash -c "$(declare -f caller); TREE='$TREE'; caller preflight 0.46.6"

echo "== the bites: each refusal taken out lets the call through =="
B="$tmp/bite"
mkdir -p "$B"
python3 -I - "$L/k2sign" "$B/k2sign" <<'PY'
import sys
s = open(sys.argv[1]).read()
old = 'if [ -n "${K5_REHEARSAL+set}" ]; then'
assert s.count(old) == 1, "the wrapper's refusal is not where the bite looks"
open(sys.argv[2], "w").write(s.replace(old, "if false; then"))
PY
chmod +x "$B/k2sign"
check "bite: the wrapper without its refusal goes on (k2sign.py never sees the variable: env -i)" 3 "no U2 public key pinned" env K5_REHEARSAL=1 "$B/k2sign" preflight 0.46.6
python3 -I - "$L/k2sign.py" "$B/k2sign.py" <<'PY'
import sys
s = open(sys.argv[1]).read()
old = '    if "K5_REHEARSAL" in os.environ:\n'
assert s.count(old) == 1, "k2sign.py's refusal is not where the bite looks"
open(sys.argv[2], "w").write(s.replace(old, "    if False:\n"))
PY
check "bite: k2sign.py without its refusal goes on" 3 "no U2 public key pinned" py K5_REHEARSAL=1 "$PYBIN" -I "$B/k2sign.py" signer preflight 0.46.6
mkdir -p "$B/lib"
cp "$TREE/scripts/lib/"*.sh "$TREE/scripts/lib/"*.py "$B/lib/"
python3 -I - "$B/lib/sign-updater.sh" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
old = '    if [ -n "${K5_REHEARSAL+set}" ]; then\n        k2u_fail "K5_REHEARSAL is set'
assert s.count(old) == 1, "sign-updater.sh's refusal is not where the bite looks"
open(p, "w").write(s.replace(old, '    if false; then\n        k2u_fail "K5_REHEARSAL is set'))
PY
# The bitten caller reaches the wrapper, which still refuses (the wrapper's
# own refusal): the caller's check is what stops it first.
check "bite: the caller without its refusal reaches the signer (refused there instead)" 3 "k2sign: refused: K5_REHEARSAL is set" \
    env K5_REHEARSAL=1 bash -c "set +e; source '$B/lib/sign-updater.sh'; k2u_k2sign preflight 0.46.6"

finish
