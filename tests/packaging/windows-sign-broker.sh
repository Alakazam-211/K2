#!/usr/bin/env bash
# The Windows signing broker (prd-windows-authenticode-and-omarchy-listing-v1 §4.4,
# test 11), with the box replaced by a local folder and a stub signer. What the real
# box does was checked on K2-WIN-AX41; this pins the rules: what is refused, that a
# refusal reaches the box and stops the loop, and the release wiring around it.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
tmp="$(mktemp -d)"
trap 'rc=$?; rm -rf "$tmp"; exit $rc' EXIT
npass=0 nfail=0
pass() { echo "  ok: $1"; npass=$((npass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || echo "        $2" >&2; nfail=$((nfail + 1)); }

# shellcheck source=../../scripts/lib/windows-sign-broker.sh
source "$ROOT/scripts/lib/windows-sign-broker.sh"

BOX="$tmp/box"
mkdir -p "$BOX/outbox" "$BOX/inbox"
# The box, as a folder.
k2wsb_box_list() { [ ! -e "$tmp/box-down" ] || return 1; (cd "$BOX/outbox" && ls -1 | grep '\.req$' || true); }
k2wsb_box_fetch() { [ ! -e "$tmp/fetch-fails" ] || return 1; echo "$1" >> "$tmp/fetched"; cp "$BOX/outbox/$1" "$2"; }
k2wsb_box_size() { [ ! -e "$tmp/size-fails" ] || return 1; wc -c < "$BOX/outbox/$1" | tr -d ' '; }
k2wsb_box_put() { [ ! -e "$tmp/put-fails" ] || return 1; cp "$1" "$BOX/inbox/$2"; }
k2wsb_box_rm() { rm -f "$BOX/outbox/$1"; }

cat > "$tmp/signer" <<'EOF'
#!/usr/bin/env bash
# role version name < in > out; appends what it was asked, refuses when told to.
printf '%s %s %s\n' "$1" "$2" "$3" >> "$SIGNER_LOG"
if [ -n "${SIGNER_REFUSES:-}" ]; then
    printf '\033[1;31mk2sign: refused: %s\033[0m\n' "$SIGNER_REFUSES" >&2
    exit 3
fi
cat
printf 'SIGNED'
EOF
chmod +x "$tmp/signer"
export K2_WIN_SIGN_CMD="$tmp/signer" SIGNER_LOG="$tmp/signer.log" K2_WIN_SIGN_MAX_MB=1 K2_WIN_SIGN_POLL_SECS=0
: > "$SIGNER_LOG"

echo "== the role table =="
role_is() {
    local got
    if got="$(k2wsb_role "$1")" && [ "$got" = "$2" ]; then pass "$1 is $2"; else fail "$1" "got '${got:-refused}', wanted $2"; fi
}
role_is k2.exe gui
role_is k5-app.exe gui
role_is k5-cli-x86_64-pc-windows-msvc.exe cli
role_is k2-daemon-x86_64-pc-windows-msvc.exe daemon
role_is frpc-x86_64-pc-windows-msvc.exe frpc
for w in k2-export k2-deckrender k2-scenerender; do role_is "$w-x86_64-pc-windows-msvc.exe" worker; done
for p in System.dll nsDialogs.dll StartMenu.dll NSISdl.dll nsis_tauri_utils.dll; do role_is "$p" nsis-plugin; done
role_is K2_0.46.7_x64-setup.exe installer
role_is K5_0.47.0_x64-setup.exe installer
role_is nst17CC.tmp uninstaller
for bad in evil.exe k2-gui.exe frpc.exe kernel32.dll 'K2_0.46.7_x64-setup.exe.bak' K2_x64-setup.dll evil.tmp nsExec.dll; do
    if k2wsb_role "$bad" >/dev/null; then fail "$bad has a role" "$(k2wsb_role "$bad")"; else pass "$bad has no role"; fi
done

# one <request name> <contents>: run the one-request step. Prints nothing; sets RC.
WORK="$tmp/work"
mkdir -p "$WORK"
one() {
    printf '%s' "$2" > "$BOX/outbox/$1"
    rm -f "$tmp/fail"
    RC=0
    k2wsb_one 0.46.7 "$tmp/fail" "$WORK" "$1" 2> "$tmp/one.err" || RC=$?
}
ID=638000000000000000-1234

echo "== a good request =="
one "${ID}__k2.exe.req" 'PEBYTES'
[ "$RC" = 0 ] && pass "k2.exe is signed" || fail "signed" "rc $RC: $(cat "$tmp/one.err")"
[ "$(cat "$BOX/inbox/$ID.signed")" = 'PEBYTESSIGNED' ] && pass "the signed bytes go back as <id>.signed" || fail "signed bytes" "$(cat "$BOX/inbox/$ID.signed")"
[ ! -e "$BOX/outbox/${ID}__k2.exe.req" ] && pass "the request is cleared" || fail "request left"
grep -qx 'gui 0.46.7 k2.exe' "$SIGNER_LOG" && pass "the signer was asked for role gui, this version, this name" || fail "signer args" "$(cat "$SIGNER_LOG")"
rm -f "$BOX/inbox/$ID.signed"

echo "== test 11: refusals reach the box and stop the build =="
refused() { # <what> <request name> <text>
    one "$2" 'PEBYTES'
    if [ "$RC" != 1 ]; then fail "$1" "rc $RC, wanted 1"; return; fi
    if ! grep -qF -- "$3" "$tmp/fail"; then fail "$1" "no '$3' in fail file: $(cat "$tmp/fail" 2>/dev/null)"; return; fi
    if [ ! -f "$BOX/inbox/$ID.refused" ]; then fail "$1" "the box wasn't told"; return; fi
    if [ "$(cat "$BOX/inbox/$ID.refused")" != "refused; the reason is on the release Mac" ]; then fail "$1" "the box got more than the fact: $(cat "$BOX/inbox/$ID.refused")"; return; fi
    if [ -e "$BOX/inbox/$ID.signed" ]; then fail "$1" "a signed file went back"; return; fi
    pass "$1"
    rm -f "$BOX/inbox/$ID.refused" "$BOX/outbox/$2"
}
: > "$SIGNER_LOG"
refused "evil.exe" "${ID}__evil.exe.req" "refusing evil.exe: not a K2 Windows file"
[ ! -s "$SIGNER_LOG" ] && pass "the signer is never asked about a name outside the table" || fail "signer asked" "$(cat "$SIGNER_LOG")"
SIGNER_REFUSES="frpc.exe is not the pinned frp 0.61.1 build (abc)" refused "the signer's refusal, as the signer said it, no colour codes" "${ID}__frpc-x86_64-pc-windows-msvc.exe.req" "frpc-x86_64-pc-windows-msvc.exe (frpc): k2sign: refused: frpc.exe is not the pinned frp 0.61.1 build (abc)"
if grep -q $'\033' "$tmp/fail"; then fail "colour codes in the reason"; else pass "no colour codes in the reason"; fi
touch "$tmp/fetch-fails"
refused "a fetch that fails" "${ID}__k2.exe.req" "could not fetch k2.exe from the box"
rm -f "$tmp/fetch-fails"
touch "$tmp/size-fails"
refused "a size the box won't give" "${ID}__k2.exe.req" "could not read the size of k2.exe on the box"
rm -f "$tmp/size-fails"
head -c 1048577 /dev/zero > "$tmp/big"
cp "$tmp/big" "$BOX/outbox/${ID}__k2.exe.req"
rm -f "$tmp/fail" "$tmp/fetched"; RC=0
k2wsb_one 0.46.7 "$tmp/fail" "$WORK" "${ID}__k2.exe.req" 2>/dev/null || RC=$?
[ "$RC" = 1 ] && grep -qF 'refusing k2.exe: 1048577 bytes is over the 1 MB limit' "$tmp/fail" && pass "a file over the size limit" || fail "size limit" "rc $RC: $(cat "$tmp/fail")"
[ ! -e "$tmp/fetched" ] && pass "and it was never fetched" || fail "fetched a file over the limit" "$(cat "$tmp/fetched")"
rm -f "$BOX/inbox/$ID.refused" "$BOX/outbox/${ID}__k2.exe.req"
# A box that lies about the size is caught by what arrives.
k2wsb_box_size() { echo 5; }
cp "$tmp/big" "$BOX/outbox/${ID}__k2.exe.req"
rm -f "$tmp/fail"; RC=0
k2wsb_one 0.46.7 "$tmp/fail" "$WORK" "${ID}__k2.exe.req" 2>/dev/null || RC=$?
[ "$RC" = 1 ] && grep -qF 'refusing k2.exe: 1048577 bytes is over the 1 MB limit' "$tmp/fail" && pass "a box that lies about the size" || fail "lying size" "rc $RC: $(cat "$tmp/fail")"
k2wsb_box_size() { [ ! -e "$tmp/size-fails" ] || return 1; wc -c < "$BOX/outbox/$1" | tr -d ' '; }
rm -f "$BOX/inbox/$ID.refused" "$BOX/outbox/${ID}__k2.exe.req"

echo "== names from the box are never trusted =="
for bad in '../../evil.exe.req' 'nounderscores.req' "${ID}__a b.exe.req" "${ID}__\$(touch pwned).exe.req" "${ID}__..%2f.exe.req"; do
    rm -f "$tmp/fail"; RC=0
    k2wsb_one 0.46.7 "$tmp/fail" "$WORK" "$bad" 2>/dev/null || RC=$?
    if [ "$RC" = 1 ] && grep -qF 'refusing a request with a bad name' "$tmp/fail"; then pass "bad name refused: $bad"; else fail "bad name: $bad" "rc $RC: $(cat "$tmp/fail" 2>/dev/null)"; fi
done
[ ! -e pwned ] && pass "nothing in a name ran" || fail "a name ran"

echo "== the loop =="
loop_with() { # sets LRC; runs until the stop file appears or it returns
    rm -f "$tmp/stop" "$tmp/fail"
    LRC=0
    k2wsb_loop 0.46.7 "$tmp/stop" "$tmp/fail" 2>"$tmp/loop.err" || LRC=$?
}
rm -rf "$BOX/outbox" "$BOX/inbox"; mkdir -p "$BOX/outbox" "$BOX/inbox"
printf 'A' > "$BOX/outbox/${ID}__k2.exe.req"
printf 'B' > "$BOX/outbox/638000000000000001-1__System.dll.req"
( sleep 2; touch "$tmp/stop" ) &
loop_with
wait
[ "$LRC" = 0 ] && pass "it signs what's waiting and stops at the stop file" || fail "loop" "rc $LRC: $(cat "$tmp/loop.err")"
[ -s "$BOX/inbox/$ID.signed" ] && [ -s "$BOX/inbox/638000000000000001-1.signed" ] && pass "both requests were answered" || fail "answers" "$(ls "$BOX/inbox")"
rm -rf "$BOX/inbox"; mkdir -p "$BOX/inbox"
printf 'A' > "$BOX/outbox/${ID}__evil.exe.req"
loop_with
[ "$LRC" = 1 ] && grep -qF 'not a K2 Windows file' "$tmp/fail" && pass "a refusal ends the loop with exit 1 and the reason on file" || fail "loop refusal" "rc $LRC: $(cat "$tmp/fail" 2>/dev/null)"
rm -rf "$BOX/outbox"; mkdir -p "$BOX/outbox"
touch "$tmp/box-down"
( sleep 2; touch "$tmp/stop" ) &
loop_with
wait
rm -f "$tmp/box-down"
[ "$LRC" = 0 ] && grep -q "can't list the box's outbox" "$tmp/loop.err" && pass "a box that can't be reached is reported and not fatal: the build's own ssh decides" || fail "box down" "rc $LRC: $(cat "$tmp/loop.err")"

echo "== the gates hold (K2_WIN_SIGN_HOLD: the Windows build starts before release.sh's gates end) =="
# Pending: nothing is fetched or signed while the hold file is there; once it
# goes (the gates passed), the waiting request is signed.
rm -rf "$BOX/outbox" "$BOX/inbox"; mkdir -p "$BOX/outbox" "$BOX/inbox"
: > "$SIGNER_LOG"; rm -f "$tmp/fetched"
printf 'A' > "$BOX/outbox/${ID}__k2.exe.req"
echo pending > "$tmp/hold"
export K2_WIN_SIGN_HOLD="$tmp/hold"
( sleep 2; [ ! -s "$SIGNER_LOG" ] && [ ! -e "$tmp/fetched" ] && touch "$tmp/held-ok"; rm -f "$tmp/hold"; sleep 2; touch "$tmp/stop" ) &
loop_with
wait
[ -e "$tmp/held-ok" ] && pass "hold: nothing fetched or signed while the gates run" || fail "hold" "signer: $(cat "$SIGNER_LOG"); fetched: $(cat "$tmp/fetched" 2>/dev/null)"
[ "$LRC" = 0 ] && [ -s "$BOX/inbox/$ID.signed" ] && grep -qF "gates passed" "$tmp/loop.err" \
    && pass "hold released: the waiting request is signed" || fail "hold release" "rc $LRC: $(ls "$BOX/inbox"); $(cat "$tmp/loop.err")"
rm -f "$tmp/held-ok"
# Failed: the loop refuses with the reason on file, writes <id>.refused so
# the Windows build box fails immediately instead of waiting for TimeoutSec (B8), and signs nothing.
rm -rf "$BOX/outbox" "$BOX/inbox"; mkdir -p "$BOX/outbox" "$BOX/inbox"
: > "$SIGNER_LOG"
printf 'A' > "$BOX/outbox/${ID}__k2.exe.req"
echo failed > "$tmp/hold"
loop_with
[ "$LRC" = 1 ] && grep -qF "pre-flight gates failed" "$tmp/fail" && [ ! -s "$SIGNER_LOG" ] \
    && [ ! -e "$BOX/inbox/$ID.signed" ] && [ -s "$BOX/inbox/$ID.refused" ] && [ ! -e "$BOX/outbox/${ID}__k2.exe.req" ] \
    && pass "gates failed: the loop stops with exit 1, writes <id>.refused immediately, nothing signed" \
    || fail "hold failed" "rc $LRC: $(cat "$tmp/fail" 2>/dev/null); inbox=$(ls "$BOX/inbox"); outbox=$(ls "$BOX/outbox"); signer: $(cat "$SIGNER_LOG")"
rm -f "$tmp/hold"
unset K2_WIN_SIGN_HOLD

echo "== the release wiring =="
NB="$ROOT/scripts/windows-nsis-build.sh"
PS="$ROOT/scripts/windows/build-nsis-release.ps1"
RS="$ROOT/scripts/release.sh"
has() { if grep -qF -- "$3" "$2"; then pass "$1"; else fail "$1" "no: $3"; fi; }
# What the build script does with each answer is tests/packaging/windows-nsis-build-flow.sh.
# The sign command uses the folders the build prepared and the broker reads (-SignRoot), not
# k2-sign-remote.ps1's own default: a build in another folder waited the hour for nothing.
grep -qF "k2-sign-remote.ps1'), '-Root', \$SignRoot, '%1')" "$PS" && pass "the sign command is told the build's -SignRoot" || fail "the sign command's -Root" "$(grep -n 'k2-sign-remote.ps1' "$PS")"
grep -q '^    \[string\]\$Root = ' "$ROOT/scripts/windows/k2-sign-remote.ps1" && pass "k2-sign-remote.ps1 takes -Root" || fail "k2-sign-remote.ps1 has no -Root"
# The broker's size limit: under the signer's own (max_stdin_mb), and well above the biggest
# file a build hands over (k2-daemon.exe, 203 MiB in 0.47.5: the old 200 refused it).
MAXMB="$(sed -n 's/^    max_mb="\${K2_WIN_SIGN_MAX_MB:-\([0-9]*\)}"$/\1/p' "$ROOT/scripts/lib/windows-sign-broker.sh")"
STDIN_MB="$(sed -n 's/^max_stdin_mb = \([0-9]*\)$/\1/p' "$ROOT/scripts/k2sign/policy")"
[ "${MAXMB:-0}" -ge 400 ] && [ "${MAXMB:-0}" -le "${STDIN_MB:-0}" ] && pass "the broker takes files up to $MAXMB MB: twice 0.47.5's daemon, within the signer's $STDIN_MB" || fail "the broker's size limit" "max ${MAXMB:-?} MB, signer ${STDIN_MB:-?} MB"
if grep -rn 'K2_WIN_SIGN_MAX_MB=' "$ROOT/scripts" | grep -v '^[^:]*:[0-9]*:#'; then fail "a release script sets a smaller limit"; else pass "no release script sets its own limit"; fi
# The box's wait for one signature outlasts the gates' slowest pass so far (43 min).
WAIT="$(sed -n 's/^    \[int\]\$TimeoutSec = \([0-9]*\)$/\1/p' "$ROOT/scripts/windows/k2-sign-remote.ps1")"
[ "${WAIT:-0}" -ge 3600 ] && pass "the box waits an hour for a signature ($WAIT s): longer than the release's gates" || fail "the box's wait" "TimeoutSec = ${WAIT:-missing}"
if grep -n 'k2-sign-remote.ps1' "$PS" | grep -q TimeoutSec; then fail "the build shortens the wait"; else pass "the build passes no shorter wait"; fi
has "dev and test builds get no sign command: only -Sign adds it" "$PS" 'if ($Sign) {'
if grep -q 'signCommand' "$ROOT/src-tauri/tauri.conf.json" "$ROOT/src-tauri/tauri.windows.conf.json"; then fail "a sign command is in the checked-in Tauri config"; else pass "no sign command in the checked-in Tauri config"; fi
has "release.sh takes signing from the signer's policy" "$RS" 'K2_AC_STATUS="$(k2u_k2sign status "$VERSION")" || {'
has "release.sh minisigns before it uploads" "$RS" 'windows-patch-latest-json.sh" "$VERSION" "$WIN_SETUP" --sign-only'
has "release.sh's re-run line signs and never clobbers" "$RS" 'bash scripts/windows-nsis-build.sh ${VERSION} && bash scripts/windows-sign-after-release.sh ${VERSION}"'
if grep -q 'dist-windows/\* --clobber' "$RS"; then fail "a re-run line still clobbers the asset"; else pass "no re-run line clobbers the asset"; fi
python3 -I - "$RS" <<'PY' && pass "in release.sh's Step 9.5, the update signatures come before the upload" || fail "sign before upload"
import sys
s = open(sys.argv[1]).read()
a = s.index('--sign-only; then')
b = s.index('gh release upload "$TAG" "${WIN_SETUP}#Windows installer')
c = s.index('"$WIN_SETUP" --from-signed; then')
assert a < b < c, (a, b, c)
PY
has "release.sh proves the Azure path before any build" "$RS" 'k2u_k2sign ac-selfcheck'
has "the signed release note names the publisher from the policy" "$RS" 'WIN_SIGN_NOTE="Signed by $(k2_ac_publisher).'
has "the unsigned note is still there for an unsigned build" "$RS" 'It is not code-signed yet, so Windows SmartScreen will ask before it runs.'
has "release.sh refuses the broker's test seam" "$RS" 'K2_WIN_SIGN_CMD'
has "k2-sign-remote.ps1 timeout covers Mac Step 2-3.9 hold (3600s, B8)" "$ROOT/scripts/windows/k2-sign-remote.ps1" '[int]$TimeoutSec = 3600'
python3 -I - "$RS" <<'PY' && pass "release.sh keeps K2_WIN_SIGN_HOLD pending until Step 3.9 k2_gates_bg_collect (never clears mid-Step 2, B8)" || fail "B8 hold release placement"
import re, sys
s = open(sys.argv[1]).read()
m = re.search(r'^k2_gates_bg_start\(\) \{.*?^\}', s, re.M | re.S)
assert m, "k2_gates_bg_start not found"
body = m.group(0)
assert 'echo failed > "$K2_WIN_SIGN_HOLD"' in body
assert 'rm -f "$K2_WIN_SIGN_HOLD"' not in body, "watcher must not clear K2_WIN_SIGN_HOLD mid-Step 2"
m2 = re.search(r'^k2_gates_bg_collect\(\) \{.*?^\}', s, re.M | re.S)
assert m2 and 'rm -f "$K2RG_STATE/windows-sign.hold"' in m2.group(0)
PY
# A plugin outside Tauri's five never gets signed and the release gate stops it.
HOOKS="$ROOT/src-tauri/windows/hooks.nsh"
if grep -Eq '^[[:space:]]*[A-Za-z_]+::[A-Za-z]' "$HOOKS"; then fail "the NSIS hooks call a plugin" "$(grep -E '^[[:space:]]*[A-Za-z_]+::[A-Za-z]' "$HOOKS")"; else pass "the NSIS hooks call no plugin"; fi
# Through taskkill.exe, never a plugin: k2, the daemon, frpc and the 3 document workers, in both hooks.
[ "$(grep -c 'ExecShellWait "open" "taskkill.exe"' "$HOOKS")" = 12 ] && pass "both hooks still stop k2, the daemon, frpc and the workers" || fail "hook taskkills" "$(grep -c taskkill "$HOOKS")"
# Every pinned plugin is one the role table knows, and the other way round.
PINS="$(sed -n 's/^ac\.pinned\.nsis_plugins = //p' "$ROOT/scripts/k2sign/policy" | tr ' ' '\n' | cut -d: -f1 | LC_ALL=C sort | tr '\n' ' ')"
[ "$PINS" = "NSISdl.dll StartMenu.dll System.dll nsDialogs.dll nsis_tauri_utils.dll " ] && pass "the policy pins exactly Tauri's five plugins" || fail "plugin pins" "$PINS"
sed -n 's/^ac\.pinned\.nsis_plugins = //p' "$ROOT/scripts/k2sign/policy" | tr ' ' '\n' | grep -Eqv '^[A-Za-z_.]+:[0-9a-f]{64}$' && fail "a plugin pin isn't name:sha256" || pass "each plugin pin is name:sha256"
sed -n 's/^ac\.pinned\.frpc = //p' "$ROOT/scripts/k2sign/policy" | grep -Eq '^0\.61\.1:[0-9a-f]{64}$' && pass "frpc is pinned to the frp version fetch-frpc.sh uses" || fail "frpc pin"
grep -q '^FRP_VERSION="0.61.1"$' "$ROOT/scripts/fetch-frpc.sh" && pass "fetch-frpc.sh is on that version: a bump has to repin" || fail "frp version moved: repin ac.pinned.frpc" "$(grep '^FRP_VERSION' "$ROOT/scripts/fetch-frpc.sh")"
# Windows has been on by default since 0.46.15; the policy turns its signing on from 0.47.5.
has "K2_SKIP_WINDOWS_NSIS defaults to 0 (Windows on, as since 0.46.15)" "$RS" 'export K2_SKIP_WINDOWS_NSIS="${K2_SKIP_WINDOWS_NSIS:-0}"'
grep -q '^ac.enabled = on$' "$ROOT/scripts/k2sign/policy" && pass "Authenticode ships on (0.47.5)" || fail "ac.enabled"

echo "== the publisher is one line =="
# shellcheck source=../../scripts/lib/windows-authenticode-gate.sh
source "$ROOT/scripts/lib/windows-authenticode-gate.sh"
PUB="$(k2_ac_publisher)"
[ "$PUB" = "LZTEK, LLC" ] && pass "k2_ac_publisher reads the policy: $PUB" || fail "publisher" "$PUB"
printf 'ac.subject_o = Someone Else, Inc.  \n' > "$tmp/pol"
[ "$(K2_AC_POLICY_FILE="$tmp/pol" k2_ac_publisher)" = "Someone Else, Inc." ] && pass "changing that line changes the name everywhere that reads it" || fail "other policy"
# Apple's Developer ID is a separate certificate that happens to name the same company.
hits="$(grep -rF 'LZTEK' "$ROOT/scripts" | grep -v 'Developer ID' | sed "s|^$ROOT/||" | cut -d: -f1 | sort -u | tr '\n' ' ')"
[ "$hits" = "scripts/k2sign/policy " ] && pass "no other script names the Windows publisher" || fail "publisher named elsewhere" "$hits"
if grep -rlF 'Alakazam Labs' "$ROOT/scripts/lib/windows-sign-broker.sh" "$ROOT/scripts/lib/windows-authenticode-gate.sh" "$ROOT/scripts/windows/k2-sign-remote.ps1" "$ROOT/scripts/windows/install-smoke.ps1" >/dev/null; then fail "the old publisher name is in the Windows flow"; else pass "the old publisher name isn't in the Windows flow"; fi

echo
echo "windows-sign-broker: $npass passed, $nfail failed"
[ "$nfail" -eq 0 ]
