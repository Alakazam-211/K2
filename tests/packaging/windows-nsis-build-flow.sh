#!/usr/bin/env bash
# scripts/windows-nsis-build.sh, run for real against a stub box: stub ssh and scp over
# a local folder, a stub signer, a stub gate. It proves what the script does with each
# answer: whether it signs, whether it stops, what exit code, what's left to upload.
# (Grepping the script for those lines proved nothing: removing them still passed.)
# What the real box and the real gate do is tested elsewhere.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
tmp="$(mktemp -d)"
tmp="$(cd "$tmp" && pwd -P)"
trap 'rc=$?; rm -rf "$tmp"; exit $rc' EXIT
. "$ROOT/tests/packaging/_shasum.sh"; need_shasum "$tmp"
npass=0 nfail=0
pass() { echo "  ok: $1"; npass=$((npass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || echo "        $2" >&2; nfail=$((nfail + 1)); }

# ── a release checkout, with the real script and broker ──
TREE="$tmp/tree"
mkdir -p "$TREE/scripts/lib" "$TREE/scripts/k2sign" "$TREE/src-tauri/binaries"
cp "$ROOT/scripts/windows-nsis-build.sh" "$TREE/scripts/"
cp "$ROOT/scripts/lib/sign-updater.sh" "$ROOT/scripts/lib/k2-signer.sh" "$ROOT/scripts/lib/windows-sign-broker.sh" "$TREE/scripts/lib/"
printf '{"version": "9.9.9"}\n' > "$TREE/package.json"
printf 'roots\n' > "$TREE/scripts/k2sign/ac-roots.pem"
cat > "$TREE/scripts/fetch-frpc.sh" <<'EOF'
#!/usr/bin/env bash
printf 'FRPC' > "$(dirname "$0")/../src-tauri/binaries/frpc-x86_64-pc-windows-msvc.exe"
EOF
chmod +x "$TREE/scripts/fetch-frpc.sh"
cat > "$TREE/scripts/fetch-dfn3.sh" <<'EOF'
#!/usr/bin/env bash
d="$(dirname "$0")/../src-tauri/dfn3"
mkdir -p "$d"
for f in dfn3_ll.nnef.tar NOTICE LICENSE-MIT LICENSE-APACHE; do printf 'DFN3' > "$d/$f"; done
EOF
chmod +x "$TREE/scripts/fetch-dfn3.sh"
# The brand's names (release-names.sh reads the brand through bun; tested in
# tests/packaging/release-names.sh): brand k2's here, or FLOW_BRAND's.
cat > "$TREE/scripts/lib/release-names.sh" <<'EOF'
k2rn_load() {
    case "${FLOW_BRAND:-k2}" in
        k2) K2RN_BRAND_ID=k2; K2RN_STEM=K2 ;;
        k5) K2RN_BRAND_ID=k5; K2RN_STEM=K5 ;;
    esac
    K2RN_SETUP_EXE="${K2RN_STEM}_$2_x64-setup.exe"
}
EOF
# The partner zone list: present, as on the release Mac (its own check is tested elsewhere).
cat > "$TREE/scripts/require-served-zones-build-env.sh" <<'EOF'
require_served_zones_build_env() { VITE_K2_SERVED_ZONES="zone.example"; }
EOF
# The gate is the part tested elsewhere: here, only whether it's called and obeyed.
cat > "$TREE/scripts/lib/windows-authenticode-gate.sh" <<'EOF'
k2_ac_publisher() { echo 'LZTEK, LLC'; }
k2_ac_7zz() { [ -z "${FLOW_NO_7ZZ:-}" ] || return 1; echo /bin/true; }
k2_ac_gate() {
    echo "gate $(basename "$1") $(basename "$2") status=$(cat "$3")" >> "$FLOW/calls"
    [ -z "${FLOW_GATE_FAILS:-}" ] || { echo "$FLOW_GATE_FAILS" >&2; return 1; }
    return 0
}
EOF
(
    cd "$TREE"
    git init -q .
    git config user.email t@example.test
    git config user.name t
    printf 'dist-windows\nsrc-tauri/binaries\nsrc-tauri/dfn3\n' > .gitignore
    git add -A
    git commit -q -m base
    git tag v9.9.9
)
COMMIT="$(git -C "$TREE" rev-parse HEAD)"

# ── the stubs ──
export FLOW="$tmp/flow"
mkdir -p "$tmp/bin" "$tmp/root/usr/local/libexec/k2sign"
cat > "$tmp/bin/ssh" <<'EOF'
#!/usr/bin/env bash
while [ $# -gt 0 ]; do
    case "$1" in -o) shift 2 ;; -*) shift ;; *) break ;; esac
done
shift
cmd="$*"
printf '%s\n' "$cmd" >> "$FLOW/ssh.log"
box="$FLOW/box"
base() { printf '%s' "$1" | sed 's/.*\\//'; }
case "$cmd" in
    "echo ok") echo ok ;;
    *"rev-parse HEAD"*) cat "$FLOW/box-head" ;;
    *-Prepare*)
        [ -z "${FLOW_PREPARE_FAILS:-}" ] || { echo "FATAL: prepare" ; exit 1; }
        echo "prepare" >> "$FLOW/calls"
        rm -rf "$box/outbox" "$box/inbox"
        mkdir -p "$box/outbox" "$box/inbox"
        echo PREPARED
        ;;
    *install-smoke.ps1*)
        echo "smoke" >> "$FLOW/calls"
        printf '%s\n' "$cmd" > "$FLOW/smoke-cmd"
        if [ -n "${FLOW_SMOKE_FAILS:-}" ]; then echo "FAIL D:\\x\\k2.exe: NotSigned"; exit 1; fi
        echo SMOKE_OK
        ;;
    *build-nsis-release.ps1*)
        printf '%s\n' "$cmd" > "$FLOW/build-cmd"
        echo "build" >> "$FLOW/calls"
        [ -z "${FLOW_BUILD_SLEEP:-}" ] || sleep "$FLOW_BUILD_SLEEP"
        case "$cmd" in
            *-Sign*)
                # What k2-sign-remote.ps1 does for one file.
                id=638000000000000000-1
                printf 'PE' > "$box/outbox/${id}__${FLOW_FILE:-k2.exe}.req"
                for _ in $(seq 200); do
                    [ ! -e "$box/inbox/$id.refused" ] || { echo "FATAL: tauri build nsis failed (exit 1)"; exit 1; }
                    [ ! -e "$box/inbox/$id.signed" ] || break
                    sleep 0.05
                done
                [ -e "$box/inbox/$id.signed" ] || { echo "FATAL: no answer"; exit 1; }
                cat "$box/inbox/$id.signed" >> "$FLOW/box-got"
                ;;
        esac
        [ -z "${FLOW_BUILD_FAILS:-}" ] || { echo "FATAL: compile error"; exit 1; }
        printf 'INSTALLER' > "$box/setup"
        echo ALL_OK
        ;;
    *"dir /b"*) (cd "$box/outbox" 2>/dev/null && ls -1 | grep '\.req$' || true) ;;
    *Get-Item*)
        n="$(printf '%s' "$cmd" | sed "s/.*outbox.\([^']*\)').*/\1/")"
        wc -c < "$box/outbox/$n" | tr -d ' '
        ;;
    *"move /y"*)
        n="$(printf '%s' "$cmd" | sed 's/.*\\//')"
        mv "$box/inbox/$n.part" "$box/inbox/$n"
        ;;
    *"del /q"*) rm -f "$box/outbox/$(base "$cmd")" ;;
    *) : ;;
esac
EOF
cat > "$tmp/bin/scp" <<'EOF'
#!/usr/bin/env bash
while [ $# -gt 2 ]; do
    case "$1" in -o) shift 2 ;; -*) shift ;; *) break ;; esac
done
src="$1"; dst="$2"
box="$FLOW/box"
case "$src" in
    *:*/outbox/*) cp "$box/outbox/${src##*/}" "$dst" ;;
    *:*/bundle/nsis/*) cp "$box/setup" "$dst" ;;
    *)
        case "$dst" in
            *:*/inbox/*) cp "$src" "$box/inbox/${dst##*/}" ;;
            *) : ;;
        esac
        ;;
esac
EOF
cat > "$tmp/root/usr/local/libexec/k2sign/k2sign" <<'EOF'
#!/usr/bin/env bash
case "$1" in
    status)
        [ -z "${FLOW_STATUS_FAILS:-}" ] || { echo "k2sign: sudo: a password is required" >&2; exit 1; }
        printf '{"ac_enabled": %s, "session": null}\n' "${FLOW_AC:-false}"
        ;;
    ac)
        echo "signer $2 $3 $4" >> "$FLOW/calls"
        [ -z "${FLOW_SIGNER_REFUSES:-}" ] || { printf '\033[1;31mk2sign: refused: %s\033[0m\n' "$FLOW_SIGNER_REFUSES" >&2; exit 3; }
        cat
        printf 'SIGNED'
        ;;
    *) echo "stub signer: unexpected $*" >&2; exit 9 ;;
esac
EOF
chmod +x "$tmp/bin/ssh" "$tmp/bin/scp" "$tmp/root/usr/local/libexec/k2sign/k2sign"

SCRIPT="$TREE/scripts/windows-nsis-build.sh"
SETUP="$TREE/dist-windows/K2_9.9.9_x64-setup.exe"
# flow <env assignments>...: one run of the build script. Sets RC, OUT.
flow() {
    rm -rf "$FLOW" "$TREE/dist-windows"
    mkdir -p "$FLOW/box/outbox" "$FLOW/box/inbox"
    printf '%s\n' "$COMMIT" > "$FLOW/box-head"
    : > "$FLOW/calls"
    RC=0
    OUT="$(env -u K2_SIGNER -u K2_WIN_SIGN_CMD PATH="$tmp/bin:$PATH" K2SIGN_TEST_ROOT="$tmp/root" K2_WIN_SIGN_POLL_SECS=0 \
        K2_SKIP_WINDOWS_NSIS=0 "$@" bash "$SCRIPT" 9.9.9 2>&1)" || RC=$?
}
rc_is() { if [ "$RC" = "$2" ]; then pass "$1"; else fail "$1" "exit $RC, wanted $2: $OUT"; fi; }
says() { if grep -qF -- "$2" <<<"$OUT"; then pass "$1"; else fail "$1" "no '$2' in: $OUT"; fi; }
called() { if grep -qF -- "$2" "$FLOW/calls"; then pass "$1"; else fail "$1" "no '$2' in: $(cat "$FLOW/calls")"; fi; }
not_called() { if grep -qF -- "$2" "$FLOW/calls"; then fail "$1" "'$2' in: $(cat "$FLOW/calls")"; else pass "$1"; fi; }
setup_left() { if [ -s "$SETUP" ]; then pass "$1"; else fail "$1" "no $SETUP"; fi; }
no_setup() { if [ -e "$SETUP" ]; then fail "$1" "$SETUP is there"; else pass "$1"; fi; }

echo "== Windows skipped =="
flow K2_SKIP_WINDOWS_NSIS=1
rc_is "K2_SKIP_WINDOWS_NSIS=1: exit 0" 0
if [ ! -s "$FLOW/calls" ]; then pass "it doesn't even ask the signer"; else fail "skip" "$(cat "$FLOW/calls")"; fi

echo "== the signer's policy says off =="
flow FLOW_AC=false
rc_is "off: exit 0" 0
says "says it's off" "code signing off"
says "says the installer is unsigned" "Beta, unsigned"
setup_left "off: the installer is there"
if grep -q -- '-Sign' "$FLOW/build-cmd"; then fail "off: the build got -Sign" "$(cat "$FLOW/build-cmd")"; else pass "off: the build gets no -Sign"; fi
not_called "off: the signer isn't asked to sign" "signer "
not_called "off: no gate" "gate "
not_called "off: no smoke" "smoke"
[ "$(sed -n 1,2p "$FLOW/calls" | tr '\n' ' ')" = "prepare build " ] && pass "the box is prepared before the build" || fail "prepare order" "$(cat "$FLOW/calls")"

echo "== the signer's policy says on =="
flow FLOW_AC=true
rc_is "on: exit 0" 0
says "says it's on" "code signing on"
says "says the installer is signed" "Beta, Authenticode-signed"
grep -qF -- '-Sign' "$FLOW/build-cmd" && pass "on: the build gets -Sign" || fail "on: no -Sign" "$(cat "$FLOW/build-cmd")"
grep -qF -- '-SignRoot D:\k2sign' "$FLOW/build-cmd" && pass "on: and the sign folder" || fail "on: no -SignRoot" "$(cat "$FLOW/build-cmd")"
called "on: the signer is asked, with the role, version and name" "signer gui 9.9.9 k2.exe"
[ "$(cat "$FLOW/box-got")" = 'PESIGNED' ] && pass "on: the signed bytes reach the box" || fail "box got" "$(cat "$FLOW/box-got" 2>/dev/null)"
called "on: the gate runs on the installer, with the session's status" 'gate K2_9.9.9_x64-setup.exe ac-roots.pem status={"ac_enabled": true'
called "on: the smoke runs" "smoke"
grep -qF -- "-PublisherB64 $(printf 'LZTEK, LLC' | base64)" "$FLOW/smoke-cmd" && pass "on: the smoke checks the policy's publisher" || fail "smoke publisher" "$(cat "$FLOW/smoke-cmd")"
[ "$(tr '\n' ' ' < "$FLOW/calls" | sed 's/signer gui 9.9.9 k2.exe //; s/gate [^ ]* [^ ]* status=.*session": null} /gate /')" = "prepare build gate smoke " ] && pass "on: the order is prepare, build, gate, smoke" || fail "order" "$(cat "$FLOW/calls")"
setup_left "on: the installer is there"

echo "== a rehearsal (release.sh --dry-run) with signing on =="
flow FLOW_AC=true K2_RELEASE_DRY=1
rc_is "rehearsal: exit 0" 0
says "says it builds unsigned, and why" "a rehearsal has no approval to sign under: building unsigned"
says "says the installer is unsigned" "Beta, unsigned"
if grep -q -- '-Sign' "$FLOW/build-cmd"; then fail "rehearsal: the build got -Sign" "$(cat "$FLOW/build-cmd")"; else pass "rehearsal: the build gets no -Sign"; fi
not_called "rehearsal: the signer isn't asked to sign" "signer "
not_called "rehearsal: nothing is installed on the box" "smoke"
flow FLOW_STATUS_FAILS=1 K2_RELEASE_DRY=1
rc_is "rehearsal: a signer that can't answer still stops it" 1
flow FLOW_AC=true K2_RELEASE_DRY=0
called "K2_RELEASE_DRY=0 (a real run) signs" "signer gui 9.9.9 k2.exe"

echo "== a signer that can't answer stops everything =="
flow FLOW_STATUS_FAILS=1
rc_is "status fails: exit 1" 1
says "says why" "can't ask the signer whether Windows code signing is on"
if [ ! -s "$FLOW/calls" ]; then pass "nothing reached the box"; else fail "status fail" "$(cat "$FLOW/calls")"; fi
no_setup "no installer"
flow K2_SIGNER=keychain
rc_is "K2_SIGNER=keychain, the rollback with no signer: exit 0" 0
says "and says so" "no signer to ask"
if grep -q -- '-Sign' "$FLOW/build-cmd"; then fail "keychain got -Sign"; else pass "keychain: no -Sign"; fi

echo "== a refusal =="
flow FLOW_AC=true FLOW_SIGNER_REFUSES="the signature uses sha1"
rc_is "the signer refuses: exit 1" 1
says "the reason is on the Mac" "(gui): k2sign: refused: the signature uses sha1"
says "and it's the broker's report" "the signing broker refused the build"
no_setup "no installer"
not_called "no gate" "gate "
not_called "no smoke" "smoke"
if grep -rq 'sha1' "$FLOW/box/inbox"; then fail "the reason reached the box" "$(cat "$FLOW"/box/inbox/*)"; else pass "the reason doesn't reach the box"; fi
if ls "$FLOW"/box/inbox/*.refused >/dev/null 2>&1; then :; fi
flow FLOW_AC=true FLOW_FILE=evil.exe
rc_is "a name outside the table: exit 1" 1
says "says which" "refusing evil.exe: not a K2 Windows file"
not_called "the signer isn't asked" "signer "
no_setup "no installer"

echo "== the box says ALL_OK, the broker says otherwise =="
# The box is what's being checked: its ALL_OK can't outvote a refusal.
cp "$tmp/bin/ssh" "$tmp/ssh.real"
sed -e 's/\[ ! -e "$box\/inbox\/$id.refused" \] || { echo "FATAL: tauri build nsis failed (exit 1)"; exit 1; }/[ ! -e "$box\/inbox\/$id.refused" ] || break/' \
    -e 's/\[ -e "$box\/inbox\/$id.signed" \] || { echo "FATAL: no answer"; exit 1; }/:/' \
    -e 's/cat "$box\/inbox\/$id.signed" >> "$FLOW\/box-got"/:/' "$tmp/ssh.real" > "$tmp/bin/ssh"
flow FLOW_AC=true FLOW_SIGNER_REFUSES="no"
rc_is "a lying box: exit 1" 1
says "the broker's refusal wins" "the signing broker refused the build"
no_setup "no installer"
not_called "no gate" "gate "
cp "$tmp/ssh.real" "$tmp/bin/ssh"

echo "== the gate and the smoke =="
flow FLOW_AC=true FLOW_GATE_FAILS="ALARM: a daemon signature that did not ship"
rc_is "the gate fails: exit 1" 1
says "says why" "ALARM: a daemon signature that did not ship"
says "says it won't upload" "failed the signature check"
no_setup "the installer is removed"
not_called "no smoke after a failed gate" "smoke"
flow FLOW_AC=true FLOW_SMOKE_FAILS=1
rc_is "the smoke fails: exit 1" 1
says "says why" "the install check on k2-win-ax41 failed"
says "shows the box's line" "FAIL D:\\x\\k2.exe: NotSigned"
no_setup "the installer is removed"
flow FLOW_AC=true FLOW_NO_7ZZ=1
rc_is "no pinned 7-Zip: exit 1, before the long build" 1
not_called "no build" "build"

echo "== the box =="
flow FLOW_AC=false FLOW_BUILD_FAILS=1
rc_is "the build fails: exit 1" 1
no_setup "no installer"
flow FLOW_AC=true FLOW_BUILD_FAILS=1
rc_is "a signed build that fails after signing: exit 1" 1
no_setup "no installer"
not_called "no gate" "gate "
flow FLOW_AC=true FLOW_PREPARE_FAILS=1
rc_is "the box can't be prepared: exit 1" 1
not_called "no build" "build"

echo "== brand k5: the setup's name and the app's program from the brand =="
flow FLOW_AC=true FLOW_BRAND=k5 FLOW_FILE=k5-app.exe
rc_is "k5: exit 0" 0
grep -qF -- '-Brand k5 -SetupExe K5_9.9.9_x64-setup.exe' "$FLOW/build-cmd" && pass "k5: the box builds brand k5 and is told the K5 setup's name" || fail "k5: no -SetupExe" "$(cat "$FLOW/build-cmd")"
called "k5: the signer is asked for k5-app.exe as the app" "signer gui 9.9.9 k5-app.exe"
called "k5: the gate runs on the K5 setup" "gate K5_9.9.9_x64-setup.exe"
[ -s "$TREE/dist-windows/K5_9.9.9_x64-setup.exe" ] && [ ! -e "$SETUP" ] && pass "k5: dist-windows holds the K5 setup, no K2 one" || fail "k5 dist" "$(ls "$TREE/dist-windows" 2>&1)"

echo "== a request left from an earlier run is never answered =="
# Put a request in the outbox on the very first ssh, and see it's gone before the broker
# looks.
cat > "$tmp/stale-hook.py" <<'PY'
import re, sys
p = sys.argv[1]
s = open(p).read()
s = s.replace('printf \'%s\\n\' "$cmd" >> "$FLOW/ssh.log"\n', 'printf \'%s\\n\' "$cmd" >> "$FLOW/ssh.log"\nif [ -n "${FLOW_STALE:-}" ] && [ ! -e "$FLOW/stale-placed" ]; then touch "$FLOW/stale-placed"; printf OLD > "$FLOW/box/outbox/638000000000000009-9__frpc-x86_64-pc-windows-msvc.exe.req"; fi\n')
open(p, "w").write(s)
PY
python3 -I "$tmp/stale-hook.py" "$tmp/bin/ssh"
flow FLOW_AC=true FLOW_STALE=1
rc_is "with a request already waiting on the box: exit 0" 0
not_called "it is never signed" "signer frpc"
cp "$tmp/ssh.real" "$tmp/bin/ssh"

echo "== release.sh Step 9.5, the block itself, with stub scripts and gh =="
R="$tmp/rel"
mkdir -p "$R/scripts/lib" "$R/bin"
sed -n '/^# ── Step 9.5: Windows NSIS/,/^# ── Step 10: Verify/p' "$ROOT/scripts/release.sh" > "$R/step95.sh"
cat > "$R/run.sh" <<'EOF'
set -euo pipefail
PROJECT_DIR="$R"; VERSION=9.9.9; TAG=v9.9.9; RELEASE_REPO=stub/K2
K2RN_SETUP_EXE=K2_9.9.9_x64-setup.exe
# release.sh's dry-run and timing helpers (scripts/lib/release-dry.sh, release-timer.sh):
# a real run here, so dry is off and the timings are no-ops.
k2dry_on() { return 1; }
k2dry_step() { :; }
k2dry_would() { :; }
k2dry_fail() { :; }
_rt_step() { :; }
_rt_start() { :; }
_rt_end() { :; }
source "$R/step95.sh"
echo "STEP_DONE"
EOF
cat > "$R/scripts/windows-nsis-build.sh" <<'EOF'
#!/usr/bin/env bash
echo "build" >> "$R/calls"
[ -z "${R_BUILD_FAILS:-}" ] || exit 1
mkdir -p "$R/dist-windows"
printf X > "$R/dist-windows/K2_9.9.9_x64-setup.exe"
EOF
cat > "$R/scripts/windows-patch-latest-json.sh" <<'EOF'
#!/usr/bin/env bash
echo "patch ${3:-}" >> "$R/calls"
[ "${3:-}" != --sign-only ] || [ -z "${R_SIGN_FAILS:-}" ] || { echo "k2sign: refused: setup is not the installer this signer Authenticode-signed" >&2; exit 1; }
[ "${3:-}" != --from-signed ] || [ -z "${R_PATCH_FAILS:-}" ] || exit 1
EOF
printf 'k2_ac_publisher() { echo "LZTEK, LLC"; }\n' > "$R/scripts/lib/windows-authenticode-gate.sh"
cat > "$R/bin/gh" <<'EOF'
#!/usr/bin/env bash
case "$1 $2" in
    "release upload") echo "upload" >> "$R/calls" ;;
    "release view") echo "the notes" ;;
    "release edit")
        while [ $# -gt 0 ]; do [ "$1" != --notes-file ] || cp "$2" "$R/notes"; shift; done
        ;;
esac
EOF
chmod +x "$R/scripts/windows-nsis-build.sh" "$R/scripts/windows-patch-latest-json.sh" "$R/bin/gh"
step95() { # <env assignments>...
    rm -rf "$R/dist-windows" "$R/notes"
    : > "$R/calls"
    RC=0
    OUT="$(env R="$R" PATH="$R/bin:$PATH" K2_SKIP_WINDOWS_NSIS=0 "$@" bash "$R/run.sh" 2>&1)" || RC=$?
}
order_is() { local got; got="$(tr '\n' ',' < "$R/calls")"; if [ "$got" = "$2" ]; then pass "$1"; else fail "$1" "got $got, wanted $2"; fi; }
step95 K2_AC_ON=1
rc_is "9.5 happy path: done" 0
order_is "the update signatures come first, then the upload, then latest.json" "build,patch --sign-only,upload,patch --from-signed,"
grep -qF 'Signed by LZTEK, LLC. Windows SmartScreen builds its reputation for each new version' "$R/notes" && grep -qF '### Windows (Beta)' "$R/notes" && pass "signing on: the note names the policy's publisher" || fail "signed note" "$(cat "$R/notes")"
step95 K2_AC_ON=0
rc_is "9.5 signing off: done" 0
grep -qF 'It is not code-signed yet' "$R/notes" && pass "signing off: the note says so" || fail "unsigned note" "$(cat "$R/notes")"
step95 R_SIGN_FAILS=1
rc_is "the signer refuses the setup: the release carries on" 0
order_is "nothing is uploaded" "build,patch --sign-only,"
says "says it wasn't uploaded" "it was not uploaded"
step95 R_SIGN_FAILS=1 K2_REQUIRE_WINDOWS_NSIS=1
rc_is "the same with K2_REQUIRE_WINDOWS_NSIS=1: exit 1" 1
step95 R_BUILD_FAILS=1
rc_is "the build fails: the release carries on" 0
order_is "nothing is signed or uploaded" "build,"
says "the re-run line signs and never clobbers" "bash scripts/windows-nsis-build.sh 9.9.9 && bash scripts/windows-sign-after-release.sh 9.9.9"
if grep -q -- '--clobber' <<<"$OUT"; then fail "the re-run line says --clobber" "$OUT"; else pass "no --clobber in what it prints"; fi
step95 R_PATCH_FAILS=1
rc_is "latest.json can't be patched: Step 9.5 goes on, flagged" 0
says "and says Windows installs can't update" "Windows installs cannot update"

echo "== --stop, and an interrupted build stops the box's build =="
rm -rf "$FLOW"; mkdir -p "$FLOW/box/outbox" "$FLOW/box/inbox"; : > "$FLOW/calls"
RC=0; OUT="$(env PATH="$tmp/bin:$PATH" bash "$SCRIPT" --stop 9.9.9 2>&1)" || RC=$?
rc_is "--stop: exit 0" 0
if grep -qxF 'powershell -NoProfile -ExecutionPolicy Bypass -File D:\src\K2\scripts\windows\build-nsis-release.ps1 -Version 9.9.9 -Tree D:\src\K2 -Target D:\target -SignRoot D:\k2sign -Prepare' "$FLOW/ssh.log" \
    && grep -qF 'del /Q D:\tmp\k2-served-zones.txt' "$FLOW/ssh.log"; then
    pass "--stop runs -Prepare on the build script in the box's checkout (D:\\src\\K2, as the build), then deletes the zone list"
else
    fail "--stop command" "$(cat "$FLOW/ssh.log" 2>&1)"
fi
rm -f "$FLOW/ssh.log"
RC=0; OUT="$(env PATH="$tmp/bin:$PATH" K2_WINDOWS_REMOTE_DIR='E:\k2' K2_WINDOWS_TARGET_DIR='E:\t' bash "$SCRIPT" --stop 9.9.9 2>&1)" || RC=$?
grep -qF -- '-File E:\k2\scripts\windows\build-nsis-release.ps1 -Version 9.9.9 -Tree E:\k2 -Target E:\t' "$FLOW/ssh.log" \
    && pass "--stop follows K2_WINDOWS_REMOTE_DIR / K2_WINDOWS_TARGET_DIR" || fail "--stop env" "$(cat "$FLOW/ssh.log" 2>&1)"
RC=0; OUT="$(env PATH="$tmp/bin:$PATH" FLOW_PREPARE_FAILS=1 bash "$SCRIPT" --stop 9.9.9 2>&1)" || RC=$?
rc_is "--stop when the box can't be stopped: exit 1" 1
says "and says the box may still be compiling" "may still be compiling"
# TERM to the script alone while the box builds (release.sh's abort):
# it acts at once, stops the box's build (-Prepare after the build), and
# exits through its cleanup (its stage folder is gone).
rm -rf "$FLOW" "$TREE/dist-windows"; mkdir -p "$FLOW/box/outbox" "$FLOW/box/inbox" "$tmp/tmpdir"
printf '%s\n' "$COMMIT" > "$FLOW/box-head"; : > "$FLOW/calls"
env -u K2_SIGNER PATH="$tmp/bin:$PATH" TMPDIR="$tmp/tmpdir" K2SIGN_TEST_ROOT="$tmp/root" K2_SKIP_WINDOWS_NSIS=0 FLOW_BUILD_SLEEP=30 \
    bash "$SCRIPT" 9.9.9 > "$tmp/term.out" 2>&1 &
wpid=$!
i=0; while ! grep -qx build "$FLOW/calls" 2>/dev/null && [ "$i" -lt 100 ]; do sleep 0.1; i=$((i + 1)); done
t0="$(date +%s)"
kill -TERM "$wpid"
RC=0; wait "$wpid" || RC=$?
took=$(( $(date +%s) - t0 ))
if [ "$RC" = 143 ] && [ "$took" -lt 10 ] && [ "$(tr '\n' ' ' < "$FLOW/calls")" = "prepare build prepare " ] && [ -z "$(ls -A "$tmp/tmpdir")" ]; then
    pass "TERM while the box builds: exit 143 at once, the box's build stopped (-Prepare), the stage folder cleaned up"
else
    fail "TERM mid-build" "rc=$RC took=${took}s calls=$(tr '\n' ' ' < "$FLOW/calls") tmp=$(ls -A "$tmp/tmpdir") $(tail -5 "$tmp/term.out")"
fi

echo
echo "windows-nsis-build-flow: $npass passed, $nfail failed"
[ "$nfail" -eq 0 ]
