#!/usr/bin/env bash
# k2sign-k5-apps.sh — K5 readiness G1: the signer knows K5 as a second Mac
# app (policy mac_apps, k5_assets.*, k5_windows_assets) and checks a K5
# bundle under K5's own ids (dev.k5.app, .daemon, .ptyd, .screen, and
# dev.k5.app.cli for k5-cli), while K2's checks stay exactly as they were.
# Test mode as k2sign-s3.sh: macOS, throwaway keys, ad hoc-signed fixtures
# with K2SIGN_TEST_ANCHOR standing in for our team's anchor, and
# K2SIGN_TEST_NOTARIZED for the notary ticket (so codesign is the real one
# and notarytool/stapler/spctl are never reached).
#   bash tests/release/k2sign-k5-apps.sh   (on a compute Mac: run-k2sign-tests.sh)
source "$(dirname "$0")/k2sign_fixture.sh"
ready
command -v cc >/dev/null && command -v codesign >/dev/null || { echo "FAIL: cc and codesign needed (Command Line Tools)" >&2; exit 1; }
DAEMONS=(k2-daemon-linux-aarch64 k2-daemon-linux-x86_64 k2-daemon-macos-aarch64 k5-cli-linux-aarch64 k5-cli-linux-x86_64)

open_session() { # <version> <base> [--windows] assets…
    local v="$1" b="$2"; shift 2
    "$K" challenge "$v" "$b" "$@" > "$tmp/c.json" 2>"$tmp/c.err" || { fail "challenge $v" "$(cat "$tmp/c.err")"; return 1; }
    approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/c.der"
    "$K" approve "$(nonce_of "$tmp/c.json")" < "$tmp/c.der" >/dev/null 2>"$tmp/c.err" || fail "approve $v" "$(cat "$tmp/c.err")"
}
sign() { "$K" sign "$@" < "$SIGN_IN" > "$tmp/sig.out" 2> "$tmp/sig.err"; }
signs() { # <name> <file> <slot> <asset> <version>: signs, and verifies with the pinned key
    local name="$1" f="$2" slot="$3" asset="$4" v="$5" pub="$U2_LINE"
    [ "$slot" = u1 ] && pub="$U1_LINE"
    if SIGN_IN="$f" sign "$slot" "$asset" "$v" raw && "$MINISIGN" -V -P "$pub" -m "$f" -x "$tmp/sig.out" -q; then
        pass "$name"
    else
        fail "$name" "$(cat "$tmp/sig.err")"
    fi
}
refuses() { # <name> <file> <slot> <asset> <version> <text>
    local name="$1" f="$2" rc=0
    SIGN_IN="$f" sign "$3" "$4" "$5" raw || rc=$?
    if [ "$rc" = 3 ] && grep -qF -- "$6" "$tmp/sig.err" && [ ! -s "$tmp/sig.out" ]; then pass "$name"; else fail "$name" "rc=$rc $(cat "$tmp/sig.err")"; fi
}

printf 'int main(void){return 0;}\n' > "$tmp/p.c"
cc -arch arm64 -o "$tmp/outer" "$tmp/p.c"
plist() { # <out> <id> <exe> [<short version>]
    printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>%s</string><key>CFBundleExecutable</key><string>%s</string><key>CFBundlePackageType</key><string>APPL</string>%s</dict></plist>\n' \
        "$2" "$3" "${4:+<key>CFBundleShortVersionString</key><string>$4</string>}" > "$1"
}
# mkapp <out tgz> <version> <name> <bundle id> [flag…]: <name>.app shaped as
# release.sh makes it, signed inside-out (ad hoc). Flags:
#   helper-name=<N>  the daemon helper is "<N> Daemon.app"
#   ids=<id>         the helpers and k2-ptyd use <id>.* (not the app's own)
#   screen-id=<id>   K2 Screen's bundle id and signature identifier
#   cli-id=<id>      k5-cli's identifier (default <bundle id>.cli)
#   no-cli           no Contents/MacOS/k5-cli
#   inner=<N>        the tarball holds <N>.app instead
mkapp() {
    local out="$1" v="$2" name="$3" bid="$4" f hname ids sid cid nocli="" inner d a s
    shift 4
    hname="$name"; ids="$bid"; sid=""; cid="$bid.cli"; inner="$name"
    for f in "$@"; do
        case "$f" in
            helper-name=*) hname="${f#*=}" ;;
            ids=*) ids="${f#*=}" ;;
            screen-id=*) sid="${f#*=}" ;;
            cli-id=*) cid="${f#*=}" ;;
            no-cli) nocli=1 ;;
            inner=*) inner="${f#*=}" ;;
        esac
    done
    [ -n "$sid" ] || sid="$ids.screen"
    d="$tmp/appsrc"; rm -rf "$d"; a="$d/$inner.app"; s="$a/Contents/Helpers/$hname Screen.app"
    mkdir -p "$a/Contents/MacOS" "$a/Contents/Helpers/$hname Daemon.app/Contents/MacOS" "$s/Contents/MacOS"
    cp "$tmp/outer" "$a/Contents/MacOS/k2"
    cp "$tmp/outer" "$a/Contents/Helpers/$hname Daemon.app/Contents/MacOS/k2-daemon"
    cp "$tmp/outer" "$a/Contents/Helpers/$hname Daemon.app/Contents/MacOS/k2-ptyd"
    plist "$a/Contents/Helpers/$hname Daemon.app/Contents/Info.plist" "$ids.daemon" k2-daemon
    plist "$a/Contents/Info.plist" "$bid" k2 "$v"
    codesign -f -s - -i "$ids.ptyd" "$a/Contents/Helpers/$hname Daemon.app/Contents/MacOS/k2-ptyd" 2>/dev/null
    codesign -f -s - "$a/Contents/Helpers/$hname Daemon.app" 2>/dev/null
    cp "$tmp/outer" "$s/Contents/MacOS/k2-deskd"
    plist "$s/Contents/Info.plist" "$sid" k2-deskd
    codesign -f -s - -i "$sid" -o runtime "$s" 2>/dev/null
    if [ -z "$nocli" ]; then
        cp "$tmp/outer" "$a/Contents/MacOS/k5-cli"
        codesign -f -s - -i "$cid" -o runtime "$a/Contents/MacOS/k5-cli" 2>/dev/null
    fi
    codesign -f -s - "$a" 2>/dev/null
    COPYFILE_DISABLE=1 tar -czf "$out" -C "$d" "$inner.app"
}
export K2SIGN_TEST_ANCHOR='always' K2SIGN_TEST_NOTARIZED=1

echo "== the policy: K5's names are signable, one app per approval =="
VB=0.46.31
check "K5.app.tar.gz and the K5 setup can be approved (with --windows)" 0 "" \
    "$K" challenge "$VB" "$B1" --windows K5.app.tar.gz "${DAEMONS[@]}" setup.exe "K5_${VB}_x64-setup.exe"
check "the K5 setup without --windows is refused" 3 "Windows setup not approved" \
    "$K" challenge "$VB" "$B1" K5.app.tar.gz "K5_${VB}_x64-setup.exe"
check "K2 and K5 in one approval are refused" 3 "one release is one Mac app: the asset list has K2.app.tar.gz and K5.app.tar.gz" \
    "$K" challenge "$VB" "$B1" K2.app.tar.gz K5.app.tar.gz
check "a K5 DMG is not signable (the update bundle is what the bridge downloads)" 3 "asset K5_${VB}_aarch64.dmg is not signable" \
    "$K" challenge "$VB" "$B1" K5.app.tar.gz "K5_${VB}_aarch64.dmg"
check "an app the policy doesn't list is not signable" 3 "asset K9.app.tar.gz is not signable" \
    "$K" challenge "$VB" "$B1" K9.app.tar.gz

echo "== a K5 bundle, checked under K5's ids =="
V=0.46.32; open_session "$V" "$B1" K5.app.tar.gz "${DAEMONS[@]}"
mkapp "$tmp/k5.tgz" "$V" K5 dev.k5.app
signs "K5.app.tar.gz with K5's ids and k5-cli as dev.k5.app.cli (U2)" "$tmp/k5.tgz" u2 K5.app.tar.gz "$V"
signs "…and U1 (latest.json's signature field)" "$tmp/k5.tgz" u1 K5.app.tar.gz "$V"
V=0.46.33; open_session "$V" "$B1" K5.app.tar.gz "${DAEMONS[@]}"
mkapp "$tmp/k5-k2app.tgz" "$V" K2 dev.k2.app
refuses "a K2.app offered as K5.app.tar.gz" "$tmp/k5-k2app.tgz" u2 K5.app.tar.gz "$V" "K5.app.tar.gz must hold exactly K5.app (it holds K2.app)"
mkapp "$tmp/k5-k2id.tgz" "$V" K5 dev.k2.app ids=dev.k2.app cli-id=dev.k2.app.k5-cli
refuses "a K5.app still carrying dev.k2.app" "$tmp/k5-k2id.tgz" u2 K5.app.tar.gz "$V" "K5.app is not signed by team 36B8R93HXV"
unset K2SIGN_TEST_ANCHOR
mkapp "$tmp/k5-adhoc.tgz" "$V" K5 dev.k5.app
refuses "an ad hoc K5.app: not our team (the real anchor)" "$tmp/k5-adhoc.tgz" u2 K5.app.tar.gz "$V" "K5.app is not signed by team 36B8R93HXV"
export K2SIGN_TEST_ANCHOR='always'
mkapp "$tmp/k5-k2helper.tgz" "$V" K5 dev.k5.app helper-name=K2
refuses "K5.app with K2's helper names (K2 Daemon.app)" "$tmp/k5-k2helper.tgz" u2 K5.app.tar.gz "$V" "K5.app has no K5 Daemon.app signed by team 36B8R93HXV"
mkapp "$tmp/k5-k2ids.tgz" "$V" K5 dev.k5.app ids=dev.k2.app
refuses "K5.app whose helpers are signed as dev.k2.app.*" "$tmp/k5-k2ids.tgz" u2 K5.app.tar.gz "$V" "K5.app has no K5 Daemon.app signed by team 36B8R93HXV"
mkapp "$tmp/k5-scr.tgz" "$V" K5 dev.k5.app screen-id=dev.k2.app.screen
refuses "K5 Screen as dev.k2.app.screen" "$tmp/k5-scr.tgz" u2 K5.app.tar.gz "$V" "K5 Screen.app must be dev.k5.app.screen running k2-deskd"
mkapp "$tmp/k5-cli.tgz" "$V" K5 dev.k5.app cli-id=dev.k2.app.k5-cli
refuses "k5-cli signed as K2's dev.k2.app.k5-cli" "$tmp/k5-cli.tgz" u2 K5.app.tar.gz "$V" "K5.app has no k5-cli signed by team 36B8R93HXV as dev.k5.app.cli"
mkapp "$tmp/k5-nocli.tgz" "$V" K5 dev.k5.app no-cli
refuses "K5.app without k5-cli" "$tmp/k5-nocli.tgz" u2 K5.app.tar.gz "$V" "K5.app has no k5-cli signed by team 36B8R93HXV as dev.k5.app.cli"
mkapp "$tmp/k5-old.tgz" 0.46.30 K5 dev.k5.app
refuses "a K5.app of another version" "$tmp/k5-old.tgz" u2 K5.app.tar.gz "$V" "K5.app is 0.46.30, session is $V"

echo "== K2 is unchanged: its own ids, and K5's are no K2 =="
V=0.46.34; open_session "$V" "$B1" K2.app.tar.gz "${DAEMONS[@]}"
mkapp "$tmp/k2.tgz" "$V" K2 dev.k2.app no-cli
signs "K2.app.tar.gz with K2's ids (no k5-cli check: mac_apps names none for K2)" "$tmp/k2.tgz" u2 K2.app.tar.gz "$V"
V=0.46.35; open_session "$V" "$B1" K2.app.tar.gz "${DAEMONS[@]}"
mkapp "$tmp/k2-k5app.tgz" "$V" K5 dev.k5.app
refuses "a K5.app offered as K2.app.tar.gz" "$tmp/k2-k5app.tgz" u2 K2.app.tar.gz "$V" "K2.app.tar.gz must hold exactly K2.app (it holds K5.app)"
mkapp "$tmp/k2-k5id.tgz" "$V" K2 dev.k2.app ids=dev.k5.app
refuses "K2.app with K5's helper ids" "$tmp/k2-k5id.tgz" u2 K2.app.tar.gz "$V" "K2.app has no K2 Daemon.app signed by team 36B8R93HXV"
refuses "K5.app.tar.gz is not in a K2 approval" "$tmp/k5.tgz" u2 K5.app.tar.gz "$V" "K5.app.tar.gz is not in $V's approved asset list"

echo "== the standalone macOS daemon: its k2-ptyd is the approved app's =="
mkptyd() { # <out> <identifier>
    cc -arch arm64 -o "$1" "$tmp/p.c"
    codesign -f -s - -i "$2" "$1" 2>/dev/null
}
mkmac() { # <out> <ptyd> <marker version>
    python3 -I - "$tmp/outer" "$@" <<'PY'
import hashlib, sys
outer, out, ptyd, mv = sys.argv[1:5]
b = open(outer, "rb").read()
p = open(ptyd, "rb").read()
b += b"\0" * (16 - len(b) % 16) + p + hashlib.sha256(p).hexdigest().encode()
b += b"\0K2_DAEMON_BUILD v=%s os=macos arch=aarch64;" % mv.encode()
open(out, "wb").write(b)
PY
}
mkptyd "$tmp/ptyd-k2" dev.k2.app.ptyd
mkptyd "$tmp/ptyd-k5" dev.k5.app.ptyd
V=0.46.36; open_session "$V" "$B1" K5.app.tar.gz "${DAEMONS[@]}"
mkmac "$tmp/md-k5" "$tmp/ptyd-k5" "$V"; mkmac "$tmp/md-k2" "$tmp/ptyd-k2" "$V"
refuses "a K5 release: a daemon whose k2-ptyd is dev.k2.app.ptyd" "$tmp/md-k2" u2 k2-daemon-macos-aarch64 "$V" "the k2-ptyd inside k2-daemon-macos-aarch64 is not signed by team"
signs "a K5 release: the daemon with dev.k5.app.ptyd" "$tmp/md-k5" u2 k2-daemon-macos-aarch64 "$V"
V=0.46.37; open_session "$V" "$B1" K2.app.tar.gz "${DAEMONS[@]}"
mkmac "$tmp/md2-k5" "$tmp/ptyd-k5" "$V"; mkmac "$tmp/md2-k2" "$tmp/ptyd-k2" "$V"
refuses "a K2 release: a daemon whose k2-ptyd is dev.k5.app.ptyd" "$tmp/md2-k5" u2 k2-daemon-macos-aarch64 "$V" "the k2-ptyd inside k2-daemon-macos-aarch64 is not signed by team"
signs "a K2 release: the daemon with dev.k2.app.ptyd (as before)" "$tmp/md2-k2" u2 k2-daemon-macos-aarch64 "$V"
V=0.46.38; open_session "$V" "$B1" "${DAEMONS[@]}"
mkmac "$tmp/md3-k5" "$tmp/ptyd-k5" "$V"
refuses "no app in the approval: K2's ptyd id (the policy's first app)" "$tmp/md3-k5" u2 k2-daemon-macos-aarch64 "$V" "the k2-ptyd inside k2-daemon-macos-aarch64 is not signed by team"

echo "== the policy file: an older one knows K2 only; bad lines are refused =="
POL="$TREE/scripts/k2sign/policy"
cp "$POL" "$tmp/policy.reviewed"
grep -vE '^(mac_apps|k5_assets\.u1|k5_assets\.u2|k5_windows_assets) =' "$tmp/policy.reviewed" > "$POL"
if install_signer; then
    check "a policy without the K5 lines: K5.app.tar.gz is not signable" 3 "asset K5.app.tar.gz is not signable" \
        "$K" challenge 0.46.39 "$B1" K5.app.tar.gz
    check "…and K2's list still is" 0 "" "$K" challenge 0.46.39 "$B1" K2.app.tar.gz "${DAEMONS[@]}"
else
    fail "install the policy without the K5 lines" "$(tail -5 "$tmp/install.out")"
fi
policy_refused() { # <name> <sed expr> <text>
    sed "$2" "$tmp/policy.reviewed" > "$POL"
    : > "$tmp/out"
    if install_signer && "$K" challenge 0.46.39 "$B1" K2.app.tar.gz > "$tmp/out" 2>&1; then
        fail "$1" "the signer took it: $(cat "$tmp/out")"
    elif grep -qF -- "$3" "$tmp/out" "$tmp/install.out" 2>/dev/null; then
        pass "$1"
    else
        fail "$1" "$(cat "$tmp/out" "$tmp/install.out" 2>/dev/null | tail -5)"
    fi
}
policy_refused "a mac_apps entry without a bundle id" 's/^mac_apps = .*/mac_apps = K2 K5:dev.k5.app/' "mac_apps entry 'K2' is not <name>:<bundle id>[:<k5-cli id>]"
policy_refused "a mac_apps id in capitals" 's/^mac_apps = .*/mac_apps = K2:dev.k2.app K5:Dev.K5.App/' "is not <name>:<bundle id>"
policy_refused "an app listed twice" 's/^mac_apps = .*/mac_apps = K2:dev.k2.app K2:dev.k2.app/' "mac_apps lists K2 twice"
policy_refused "a K5 Windows name no key may sign" 's/^k5_assets.u2 = .*/k5_assets.u2 = K5.app.tar.gz/' "k5_windows_assets lists K5_{version}_x64-setup.exe, which no key may sign"
cp "$tmp/policy.reviewed" "$POL"
install_signer || fail "re-install the reviewed policy" "$(tail -5 "$tmp/install.out")"
check "the reviewed policy is back: K5 is signable again" 0 "" "$K" challenge 0.46.40 "$B1" K5.app.tar.gz "${DAEMONS[@]}"
unset K2SIGN_TEST_ANCHOR K2SIGN_TEST_NOTARIZED

finish
