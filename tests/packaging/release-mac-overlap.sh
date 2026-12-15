#!/bin/bash
# Stubbed test for the Mac release steps that now overlap (0.46.13):
#   - Step 8.5's standalone daemon builds in the background from Step 3.6
#     (k2_standalone_macos_daemon_start / _poll / _finish / _kill in
#     scripts/macos-daemon-helper-app.sh);
#   - k2-node is notarized beside the app (scripts/lib/notary.sh:
#     k2_notary_submit_nowait at Step 4, k2_notary_wait_accepted at 8.55);
#   - and release.sh calls them in an order that keeps every signing,
#     notarizing and approval guarantee.
# Stub `cargo`, `codesign` and `xcrun` on PATH: nothing compiles, signs,
# notarizes or touches ~/.k2. Runs on macOS and Linux. No skips.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }
check() { if eval "$1"; then pass "$2"; else fail "$2" "${3:-}"; fi; }

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
stub="$work/stub"
proj="$work/proj"
mkdir -p "$stub" "$proj/scripts" "$proj/target/release"
cp "$ROOT/scripts/linux-ptyd-embed.sh" "$proj/scripts/"
printf '#!/bin/sh\n# base-daemon-bytes\nexit 0\n' > "$proj/target/release/k2-daemon"
chmod +x "$proj/target/release/k2-daemon"

# cargo builds stub host k2-embed-pack (default macho mode) or plays build.rs
# under K2_STANDALONE_EMBED_MODE=cargo.
# STUB_SLEEP: take that long. STUB_FAIL=1: fail. Its pid goes to $work/cargo.pid.
cat > "$stub/cargo" <<'EOF'
#!/bin/bash
echo $$ > "$STUB_DIR/cargo.pid"
printf '%s\tembed=%s\texport=%s\n' "$*" "${K2_PTYD_EMBED:-}" "${K2_EXPORT_EMBED:-}" >> "$STUB_DIR/cargo.calls"
case " $* " in
    *" -p k2-embed --bin k2-embed-pack "*)
        echo "   Compiling k2-embed v0.1.0 (stub)"
        [ -z "${STUB_SLEEP:-}" ] || sleep "$STUB_SLEEP"
        [ "${STUB_FAIL:-0}" = 1 ] && { echo "error: stub cargo failing on purpose"; exit 101; }
        pdir="${CARGO_TARGET_DIR:-target}/release"
        mkdir -p "$pdir"
        cat > "$pdir/k2-embed-pack" <<'PACK'
#!/bin/bash
set -euo pipefail
sub="$1"; shift
daemon="" ptyd="" exp="" out=""
while [ $# -gt 0 ]; do
    case "$1" in
        --daemon) daemon="$2"; shift 2 ;;
        --ptyd) ptyd="$2"; shift 2 ;;
        --export) exp="$2"; shift 2 ;;
        --out) out="$2"; shift 2 ;;
        --require-codesign) shift ;;
        *) exit 2 ;;
    esac
done
if [ "$sub" = pack ]; then
    cat "$daemon" > "$out"
    printf '\n# ' >> "$out"
    shasum -a 256 "$ptyd" | cut -d' ' -f1 >> "$out"
    shasum -a 256 "$exp" | cut -d' ' -f1 >> "$out"
    chmod +x "$out"
    echo "k2-embed-pack: packed $daemon -> $out"
elif [ "$sub" = check-header ]; then
    [ -f "$daemon" ] || exit 1
    echo "k2-embed-pack: header-pad ok $daemon (available=4096B needed=840B slack=3256B)"
elif [ "$sub" = verify ]; then
    grep -q "$(shasum -a 256 "$ptyd" | cut -d' ' -f1)" "$daemon"
    grep -q "$(shasum -a 256 "$exp" | cut -d' ' -f1)" "$daemon"
    echo "k2-embed-pack: verified $daemon"
else
    exit 2
fi
PACK
        chmod +x "$pdir/k2-embed-pack"
        echo "    Finished \`release\` profile [optimized] target(s) in 0.01s"
        exit 0
        ;;
esac
echo "   Compiling k2-daemon v0.0.0 (stub)"
[ -z "${STUB_SLEEP:-}" ] || sleep "$STUB_SLEEP"
[ "${STUB_FAIL:-0}" = 1 ] && { echo "error: stub cargo failing on purpose"; exit 101; }
out="${CARGO_TARGET_DIR:-target}/release/k2-daemon"
mkdir -p "$(dirname "$out")"
printf 'daemon-bytes ' > "$out"
shasum -a 256 "$K2_PTYD_EMBED" | cut -d' ' -f1 >> "$out"
shasum -a 256 "$K2_EXPORT_EMBED" | cut -d' ' -f1 >> "$out"
chmod +x "$out"
echo "    Finished \`release\` profile [optimized] target(s) in 0.01s"
EOF
cat > "$stub/codesign" <<'EOF'
#!/bin/bash
case "$1" in
    --verify) exit 0 ;;
    -s) exit 0 ;;
    -dv) case "$2" in *k2-export) echo "Identifier=dev.k2.app.export" >&2 ;; *) echo "Identifier=dev.k2.app.ptyd" >&2 ;; esac; exit 0 ;;
esac
exit 1
EOF
# xcrun notarytool: submit prints JSON with an id; wait prints a status
# (STUB_STATUS, default Accepted); STUB_WAIT_FAIL=1 makes wait fail; log
# prints a marker. Every call is logged.
cat > "$stub/xcrun" <<'EOF'
#!/bin/bash
echo "$*" >> "$STUB_DIR/xcrun.calls"
[ "$1" = notarytool ] || exit 1
case "$2" in
    submit) [ -f "$3" ] || { echo '{"message":"no file"}'; exit 1; }
            echo '{"id":"0b8e7c52-1f0e-4c43-9d5b-2a7c1e9f3a11","message":"Successfully uploaded file","path":"'"$3"'"}' ;;
    wait)   [ "${STUB_WAIT_FAIL:-0}" = 1 ] && { echo '{"message":"network"}'; exit 1; }
            echo '{"id":"'"$3"'","status":"'"${STUB_STATUS:-Accepted}"'","message":"Processing complete"}' ;;
    log)    echo "APPLE-LOG-FOR-$3" ;;
    *) exit 1 ;;
esac
EOF
chmod +x "$stub/cargo" "$stub/codesign" "$stub/xcrun"
export STUB_DIR="$work"
export PATH="$stub:$PATH"
unset CARGO_TARGET_DIR SDKROOT

# shellcheck source=scripts/macos-daemon-helper-app.sh
. "$ROOT/scripts/macos-daemon-helper-app.sh"
app="$work/app/K2.app"
pdir="$app/Contents/Helpers/$K2_DAEMON_HELPER_APP/Contents/MacOS"
mkdir -p "$pdir"
printf '#!/bin/sh\n# nested-daemon-bytes\nexit 0\n' > "$pdir/k2-daemon"; chmod 0755 "$pdir/k2-daemon"
head -c 8192 /dev/urandom > "$pdir/$K2_DAEMON_HELPER_PTYD"; chmod 0755 "$pdir/$K2_DAEMON_HELPER_PTYD"
head -c 8192 /dev/urandom > "$pdir/$K2_DAEMON_HELPER_EXPORT"; chmod 0755 "$pdir/$K2_DAEMON_HELPER_EXPORT"
sha="$(shasum -a 256 "$pdir/$K2_DAEMON_HELPER_PTYD" | cut -d' ' -f1)"
esha="$(shasum -a 256 "$pdir/$K2_DAEMON_HELPER_EXPORT" | cut -d' ' -f1)"
stage="$work/stage"

echo "Standalone daemon in the background:"
: > "$work/cargo.calls"
t0=$(date +%s)
STUB_SLEEP=2 k2_standalone_macos_daemon_start "$app" "$stage" "$proj" > "$work/start.log" 2>&1
check '[ $(( $(date +%s) - t0 )) -lt 2 ] && [ -n "$K2_STANDALONE_PID" ] && kill -0 "$K2_STANDALONE_PID"' \
    "start returns at once with the build running" "$(cat "$work/start.log")"
check 'k2_standalone_macos_daemon_poll "$stage"' "poll while it runs: 0"
check 'cmp -s "$stage/embed/k2-daemon" "$pdir/k2-daemon" && cmp -s "$stage/embed/k2-ptyd" "$pdir/k2-ptyd" && cmp -s "$stage/embed/k2-export" "$pdir/k2-export"' \
    "it embeds COPIES of the shipped k2-daemon, k2-ptyd and k2-export"
want_pack="build --release -p k2-embed --bin k2-embed-pack"
k2_standalone_macos_daemon_finish "$app" "$stage" "$work/out-daemon" > "$work/finish.log" 2>&1 \
    && pass "finish waits and succeeds" || fail "finish waits and succeeds" "$(cat "$work/finish.log")"
check '[ "$(cut -f1 "$work/cargo.calls")" = "$want_pack" ]' \
    "default macho mode builds only host k2-embed-pack (no 2nd k2-daemon compile)" "$(cat "$work/cargo.calls")"
check 'grep -q "$sha" "$work/out-daemon" && grep -q "$esha" "$work/out-daemon"' "the published daemon embeds the shipped ptyd and export"
check 'grep -q "build: k2-embed-pack: packed" "$work/finish.log" && grep -q "waiting for the background" "$work/finish.log"' \
    "finish shows the __K2EMBED pack summary" "$(cat "$work/finish.log")"

# The app's k2-daemon changes after the start: finish refuses to publish.
rm -f "$work/out-daemon"
k2_standalone_macos_daemon_start "$app" "$stage" "$proj" > /dev/null 2>&1
cp "$pdir/k2-daemon" "$work/daemon.keep"; printf '#!/bin/sh\n# changed-daemon\nexit 0\n' > "$pdir/k2-daemon"
if k2_standalone_macos_daemon_finish "$app" "$stage" "$work/out-daemon" > "$work/finish2b.log" 2>&1; then
    fail "a base k2-daemon that differs from the shipped one is refused" "$(cat "$work/finish2b.log")"
else
    check '[ ! -e "$work/out-daemon" ] && grep -q "is not the one in the shipped app" "$work/finish2b.log"' \
        "a base k2-daemon that differs from the shipped one is refused" "$(cat "$work/finish2b.log")"
fi
cp "$work/daemon.keep" "$pdir/k2-daemon"

# The app's k2-ptyd changes after the start (what Step 4's staple must
# never do): finish refuses to publish.
rm -f "$work/out-daemon"
k2_standalone_macos_daemon_start "$app" "$stage" "$proj" > /dev/null 2>&1
cp "$pdir/k2-ptyd" "$work/ptyd.keep"; head -c 8192 /dev/urandom > "$pdir/k2-ptyd"
if k2_standalone_macos_daemon_finish "$app" "$stage" "$work/out-daemon" > "$work/finish2.log" 2>&1; then
    fail "a k2-ptyd that differs from the shipped one is refused" "$(cat "$work/finish2.log")"
else
    check '[ ! -e "$work/out-daemon" ] && grep -q "is not the one in the shipped app" "$work/finish2.log"' \
        "a k2-ptyd that differs from the shipped one is refused" "$(cat "$work/finish2.log")"
fi
cp "$work/ptyd.keep" "$pdir/k2-ptyd"

# A failed build: poll says so once it has ended (the release stops there).
STUB_FAIL=1 k2_standalone_macos_daemon_start "$app" "$stage" "$proj" > /dev/null 2>&1
i=0; while kill -0 "$K2_STANDALONE_PID" 2>/dev/null && [ "$i" -lt 50 ]; do sleep 0.1; i=$((i + 1)); done
if k2_standalone_macos_daemon_poll "$stage" > "$work/poll.log" 2>&1; then
    fail "poll fails once the build has failed" "$(cat "$work/poll.log")"
else
    check 'grep -q "background standalone daemon build failed" "$work/poll.log" && grep -q "failing on purpose" "$work/poll.log"' \
        "poll fails once the build has failed, with the build's last lines" "$(cat "$work/poll.log")"
fi
if k2_standalone_macos_daemon_finish "$app" "$stage" "$work/out-daemon" > /dev/null 2>&1; then
    fail "finish refuses after a failed build" "published anyway"
else
    pass "finish refuses after a failed build"
fi

# Step 7.5's wait (before the VM): blocks until the build ends; finish
# then collects without waiting again. A failed build fails the wait.
rm -f "$work/out-daemon"
STUB_SLEEP=1 k2_standalone_macos_daemon_start "$app" "$stage" "$proj" > /dev/null 2>&1
k2_standalone_macos_daemon_wait "$stage" > "$work/wait.log" 2>&1 && pass "wait blocks until a good build ends: 0" \
    || fail "wait blocks until a good build ends: 0" "$(cat "$work/wait.log")"
k2_standalone_macos_daemon_finish "$app" "$stage" "$work/out-daemon" > "$work/finish3.log" 2>&1
check '[ -s "$work/out-daemon" ] && ! grep -q "waiting for the background" "$work/finish3.log"' \
    "finish after the wait collects it without waiting" "$(cat "$work/finish3.log")"
STUB_FAIL=1 k2_standalone_macos_daemon_start "$app" "$stage" "$proj" > /dev/null 2>&1
if k2_standalone_macos_daemon_wait "$stage" > /dev/null 2>&1; then fail "wait fails on a failed build" "returned 0"; else pass "wait fails on a failed build"; fi

# The EXIT trap's kill: stops a running build and everything under it.
STUB_SLEEP=30 k2_standalone_macos_daemon_start "$app" "$stage" "$proj" > /dev/null 2>&1
i=0; while [ ! -s "$work/cargo.pid" ] && [ "$i" -lt 50 ]; do sleep 0.1; i=$((i + 1)); done
rm -f "$work/cargo.pid"
i=0; while [ ! -s "$work/cargo.pid" ] && [ "$i" -lt 50 ]; do sleep 0.1; i=$((i + 1)); done
cpid="$(cat "$work/cargo.pid")"
bpid="$K2_STANDALONE_PID"
t0=$(date +%s)
k2_standalone_macos_daemon_kill
sleep 0.3
check '[ $(( $(date +%s) - t0 )) -lt 5 ] && [ -z "$K2_STANDALONE_PID" ] && ! kill -0 "$bpid" 2>/dev/null && ! kill -0 "$cpid" 2>/dev/null' \
    "kill stops the build and its cargo at once" "bg $bpid cargo $cpid"
if k2_standalone_macos_daemon_start "$app" "relative/stage" "$proj" > /dev/null 2>&1; then
    fail "a relative stage dir is refused" "started"; k2_standalone_macos_daemon_kill
else
    pass "a relative stage dir is refused"
fi

echo "Notarization overlap (scripts/lib/notary.sh):"
notary_auth_args() { printf '%s\n' --keychain-profile TEST-PROFILE; }
# shellcheck source=scripts/lib/notary.sh
. "$ROOT/scripts/lib/notary.sh"
printf 'zip' > "$work/n.zip"
: > "$work/xcrun.calls"
id="$(k2_notary_submit_nowait "$work/n.zip")"
check '[ "$id" = "0b8e7c52-1f0e-4c43-9d5b-2a7c1e9f3a11" ]' "submit without waiting prints only the id" "got: $id"
check 'grep -qx "notarytool submit $work/n.zip --keychain-profile TEST-PROFILE --output-format json" "$work/xcrun.calls" && ! grep -q -- "--wait" "$work/xcrun.calls"' \
    "submit uses the release's notary auth and does not wait" "$(cat "$work/xcrun.calls")"
if k2_notary_submit_nowait "$work/missing.zip" > /dev/null 2> "$work/sub.err"; then
    fail "a failed submission fails" "returned 0"
else
    pass "a failed submission fails"
fi
k2_notary_wait_accepted "$id" k2-node > "$work/wait.log" 2>&1 \
    && check 'grep -q "k2-node notarization $id: Accepted" "$work/wait.log"' "Accepted passes" "$(cat "$work/wait.log")" \
    || fail "Accepted passes" "$(cat "$work/wait.log")"
for st in Invalid Rejected "In Progress"; do
    if STUB_STATUS="$st" k2_notary_wait_accepted "$id" k2-node > "$work/wait.log" 2>&1; then
        fail "status $st fails" "returned 0"
    else
        check 'grep -q "APPLE-LOG-FOR-$id" "$work/wait.log"' "status '$st' fails and prints Apple's log" "$(cat "$work/wait.log")"
    fi
done
if STUB_WAIT_FAIL=1 k2_notary_wait_accepted "$id" k2-node > /dev/null 2>&1; then
    fail "a failed wait fails" "returned 0"
else
    pass "a failed wait fails"
fi

echo "release.sh order:"
python3 -I - "$ROOT/scripts/release.sh" > "$work/order.log" 2>&1 <<'PY' && pass "release.sh: overlap steps sit where the guarantees need them" || fail "release.sh order" "$(cat "$work/order.log")"
import re, sys
s = open(sys.argv[1]).read()
def at(needle, n=1):
    assert s.count(needle) == n, (needle, s.count(needle))
    return s.index(needle)
approve   = at('k2sa_open_session "$VERSION" "$K2_SIGN_BASE" "${K2_SIGN_ASSETS[@]}" || exit 1')
sign3     = re.search(r'^k2_daemon_helper_sign ', s, re.M).start()
verify3   = at('k2_screen_helper_verify_signed "target/release/bundle/macos/${K2RN_APP}"')
smoke35   = at('"$SMOKE_BIN" --version >/tmp/k2-smoke.out 2>&1 &')
start     = at('k2_standalone_macos_daemon_start "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP}" "$STANDALONE_STAGE" "$PROJECT_DIR" || exit 1')
node_cp   = at('cp "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP}/Contents/MacOS/k2-node" "$NODE_NOTARY_COPY"')
node_sig  = at('"$NODE_NOTARY_COPY" \\\n        || { echo "  FATAL: k2-node in K2.app is not signed with K2\'s Developer ID" >&2; exit 1; }')
node_chk  = at('bash "$PROJECT_DIR/scripts/sign-k2-node.sh" --check "$NODE_NOTARY_COPY" macos aarch64 "$VERSION" >/dev/null')
node_sub  = at('NODE_NOTARY_ID="$(k2_notary_submit_nowait "$NODE_ZIP")" || exit 1')
app_sub   = at('xcrun notarytool submit "/tmp/${K2RN_NOTARY_ZIP}" \\\n    "${NOTARY_AUTH[@]}" --wait')
app_stap  = at('staple_with_retry "$K2RN_APP"')
# Step 7's poll goes through k2_standalone_poll_started (a resumed run has no build to poll).
poll      = [m.start() for m in re.finditer(r'^(k2_standalone_macos_daemon_poll "\$STANDALONE_STAGE"|k2_standalone_poll_started) \|\| exit 1$', s, re.M)]
dmg_sub   = at('xcrun notarytool submit "target/release/bundle/dmg/${K2RN_DMG}" \\\n    "${NOTARY_AUTH[@]}" --wait')
dmg_stap  = at('staple_with_retry "target/release/bundle/dmg/${K2RN_DMG}"')
vm        = at('"$PROJECT_DIR/scripts/vm-newuser-pair-smoke.sh"')
vm_wait   = at('k2_standalone_macos_daemon_wait "$STANDALONE_STAGE" || exit 1')
vm_step   = at('echo "Step 7.5: Clean-VM new-user pairing smoke..."')
assert vm_step < vm_wait < vm, "the build ends before the 8 GB VM starts (unless K2_STANDALONE_OVERLAP_VM=1)"
finish    = at('k2_standalone_macos_daemon_finish "$PROJECT_DIR/target/release/bundle/macos/${K2RN_APP}" "$STANDALONE_STAGE" "$DIST_DIR/$MAC_ASSET" || exit 1')
fallback  = re.search(r'^k2_build_standalone_macos_daemon "\$PROJECT_DIR/target/release/bundle/macos/\$\{K2RN_APP\}" "\$DIST_DIR/\$MAC_ASSET" "\$PROJECT_DIR"$', s, re.M).start()
u1_daemon = at('k2u_sign u1 "$DIST_DIR/$MAC_ASSET"')
node_cmp  = at('cmp -s "$NODE_NOTARY_COPY" "$DIST_DIR/$NODE_MAC_ASSET"')
node_wait = at('k2_notary_wait_accepted "$NODE_NOTARY_ID" "k2-node" || exit 1')
node_old  = at('xcrun notarytool submit "$NODE_ZIP" "${NODE_NOTARY_AUTH[@]}" --wait')
node_sum  = at('( cd "$DIST_DIR" && shasum -a 256 "$NODE_MAC_ASSET" > "$NODE_MAC_ASSET.sha256" )')
gh        = re.search(r'^gh release create', s, re.M).start()
# The approval stays before anything is built, signed or notarized.
assert approve < sign3 < verify3 < smoke35 < start, "the background build starts after Step 3 signed (and 3.5 launched) the app"
assert start < app_sub, "and before the app's notarization wait it overlaps"
assert approve < node_cp < node_sig < node_chk < node_sub < app_sub, "k2-node: copied, Developer-ID checked, byte-checked, then submitted, beside the app"
assert len(poll) == 2 and app_stap < poll[0] < dmg_sub and dmg_stap < poll[1] < vm, poll
assert dmg_sub < dmg_stap < vm < finish, "the DMG is still notarized and stapled before the VM smoke"
assert finish < u1_daemon and fallback < u1_daemon, "the standalone daemon is collected before it is minisigned"
assert finish < node_cmp < node_wait < node_sum < gh, "k2-node: compared with what was submitted, Accepted, before the release"
assert node_wait < node_old, "a resumed run still submits k2-node at 8.55 and waits"
# The SKIP_BUILD (resume) path: start, node submission and polls are inside it.
opens = [m.start() for m in re.finditer(r'^if \[ "\$SKIP_BUILD" = 0 \]; then$', s, re.M)]
closes = [m.start() for m in re.finditer(r'^fi # SKIP_BUILD\b', s, re.M)]
o, c = opens[1], closes[1]
for x in (start, node_sub, poll[0], poll[1]):
    assert o < x < c, ("inside the build block", x)
assert not (o < finish < c), "finish is outside it (resumed runs reach 8.5)"
# The EXIT trap stops a build nobody will collect.
m = re.search(r'^k2_arch_gate_on_exit\(\) \{\n(.*?)^\}\n', s, re.M | re.S)
assert m and "\n    k2_standalone_macos_daemon_kill || true\n" in m.group(1), "the EXIT trap kills the background build"
assert re.search(r'^trap k2_arch_gate_on_exit EXIT$', s, re.M)
assert 'source "$PROJECT_DIR/scripts/lib/notary.sh"' in s
PY

echo "R3c Intel overlap (release-mac.sh + release.sh Step 7.2 / 8.55):"
python3 -I - "$ROOT/scripts/lib/release-mac.sh" "$ROOT/scripts/release.sh" > "$work/intel-order.log" 2>&1 <<'PY' && pass "R3c: Intel standalone daemon + Intel k2-node notary overlap Step 7.2 notary waits and preserve arm64 K2_STANDALONE_RC" || fail "R3c Intel order" "$(cat "$work/intel-order.log")"
import re, sys
rmac, rel = open(sys.argv[1]).read(), open(sys.argv[2]).read()
def at(src, needle, n=1):
    assert src.count(needle) == n, (needle, src.count(needle))
    return src.index(needle)

# The parts (each defined once), then the leg's calls in this order.
at(rmac, 'k2_intel_launch_check "$app" || return 1')
at(rmac, 'NODE_X64_NOTARY_ID="$(k2_notary_submit_nowait "$node_zip")" || { rm -f "$node_zip"; return 1; }')
at(rmac, 'xcrun notarytool submit "/tmp/${K2RN_NOTARY_ZIP_X64}" "$@" --wait || return 1')
at(rmac, 'DMG_X64_NOTARY_ID="$(k2_notary_submit_nowait "$out/bundle/dmg/${K2RN_DMG_X64}")" || return 1')
leg_src  = rmac[at(rmac, '\nk2_intel_app_leg() {'):]
leg_src  = leg_src[:leg_src.index('\n}\n')]
launch   = at(leg_src, '_k2_intel_sign_check "$app" "$identity" "$ent" "$dent" || return 1')
st_start = at(leg_src, 'K2_MAC_TARGET="$K2_INTEL_TARGET" k2_standalone_macos_daemon_start "$PROJECT_DIR/$app" "$x64_stage" "$PROJECT_DIR" || return 1')
n_sub    = at(leg_src, '_k2_intel_node_submit "$app" || return 1')
app_sub  = at(leg_src, '_k2_intel_notarize "$app" "$dir" "$@" || return 1')
dmg_sub  = at(leg_src, '_k2_intel_dmg "$app" "$out" || return 1')
polls    = [m.start() for m in re.finditer(r'k2_standalone_macos_daemon_poll "\$x64_stage" \|\| return 1', leg_src)]
st_fin   = at(leg_src, 'k2_standalone_macos_daemon_finish "$PROJECT_DIR/$app" "$x64_stage" "$dist/k2-daemon-macos-x86_64" || return 1')
assert launch < st_start < n_sub < app_sub, (launch, st_start, n_sub, app_sub)
assert len(polls) == 2 and app_sub < polls[0] < dmg_sub < polls[1] < st_fin, (app_sub, polls, dmg_sub, st_fin)

# release.sh preserves arm64 K2_STANDALONE_RC across Step 7.2, collects ARM DMG before VM smoke,
# collects Intel DMG after Step 7.9c (before Step 8 signing), and collects NODE_X64_NOTARY_ID at Step 8.55.
save_rc  = at(rel, '_k2_arm_standalone_rc="$K2_STANDALONE_RC"')
leg      = at(rel, 'k2_intel_app_step "$SIGNING_IDENTITY"')
rest_rc  = at(rel, 'K2_STANDALONE_RC="$_k2_arm_standalone_rc"')
arm_wait = at(rel, 'k2_notary_wait_accepted "$DMG_ARM_NOTARY_ID" "ARM DMG" || exit 1')
vm_smoke = at(rel, '"$PROJECT_DIR/scripts/vm-newuser-pair-smoke.sh"')
x64_wait = at(rel, 'k2_notary_wait_accepted "$DMG_X64_NOTARY_ID" "Intel DMG" || exit 1')
sign8    = at(rel, 'k2u_sign u2 "$_k5_dmg"')
assert save_rc < leg < rest_rc < arm_wait < vm_smoke < x64_wait < sign8, (
    save_rc, leg, rest_rc, arm_wait, vm_smoke, x64_wait, sign8
)
cmp_x64  = at(rel, 'cmp -s "$NODE_X64_NOTARY_COPY" "$DIST_DIR/$NODE_MAC_X64_ASSET"')
wait_x64 = at(rel, 'k2_notary_wait_accepted "$NODE_X64_NOTARY_ID" "k2-node (x86_64)" || exit 1')
old_x64  = at(rel, 'xcrun notarytool submit "$NODE_X64_ZIP" "${NODE_NOTARY_AUTH[@]}" --wait')
assert rest_rc < cmp_x64 < wait_x64 < old_x64
PY

echo ""
echo "release-mac-overlap: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
