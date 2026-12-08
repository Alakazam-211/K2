#!/usr/bin/env bash
# k2sign-k5-apps.sh — the signer knows K5 as a second Mac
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
# The Intel Mac's programs (0.47.0): built here, never run (no Rosetta needed).
cc -arch x86_64 -mmacosx-version-min=11.0 -o "$tmp/outer-x86_64" "$tmp/p.c"
lipo -create -output "$tmp/outer-fat" "$tmp/outer" "$tmp/outer-x86_64"
# Steward 12-03: a FAT_MAGIC_64 universal file, a 0xCAFEBABE file with 9
# slices (the old rule skipped anything outside 1-8 as a Java class), and an
# x86_64h program (Haswell and later only: the wrong subtype).
lipo -create -fat64 -output "$tmp/outer-fat64" "$tmp/outer" "$tmp/outer-x86_64"
python3 -I -c 'import struct,sys; open(sys.argv[1],"wb").write(b"\xca\xfe\xba\xbe" + struct.pack(">I", 9) + b"".join(struct.pack(">IIIII", 0x01000007, 3, 4096 * (i + 1), 16, 12) for i in range(9)))' "$tmp/fat9"
cc -arch x86_64h -mmacosx-version-min=11.0 -o "$tmp/outer-x86_64h" "$tmp/p.c"
# The handover's program carries a brand mark (crates/k2-brand mark.rs: the
# 32-byte block K2 0.46.20 reads from the helper's file). The C source puts
# the prefix together at build time, so no finished mark sits in this file.
markprog() { # <out> <arch> <id> [<second id>]
    printf '__attribute__((used)) static const char m1[32] = "K5_BRAND" "_MARK=" "%s";\n%s\nint main(void){return 0;}\n' \
        "$3" "${4:+__attribute__((used)) static const char m2[32] = \"K5_BRAND\" \"_MARK=\" \"$4\";}" > "$tmp/mark.c"
    cc -arch "$2" -mmacosx-version-min=11.0 -o "$1" "$tmp/mark.c"
}
markprog "$tmp/ho-k5-arm64" arm64 k5; markprog "$tmp/ho-k5-x86_64" x86_64 k5
markprog "$tmp/ho-k2-arm64" arm64 k2; markprog "$tmp/ho-two-arm64" arm64 k5 k2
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
#   arch=x86_64      every program is an x86_64 file (the Intel Mac's app)
#   fat=<rel>        that program (e.g. Contents/MacOS/k5-cli) is universal
#   odd=<rel>        that program is the other arch's file
#   put=<rel>:<src>  that file (e.g. under Contents/Resources) is a copy of <src>
# The handover's receiver, <name> Handover.app (on by default for K5, the
# one app policy mac_apps_handover names):
#   no-handover / handover   leave it out / put it in (K2 too)
#   handover-id=<id>         its bundle id and signing identifier (default <ids>.handover)
#   handover-opts=<opts>     codesign -o (default runtime,kill,hard,library)
#   handover-ents            signed with get-task-allow
#   handover-version=<v>     its CFBundleVersion and short version
#   handover-odd             its program is the other arch's file
#   handover-mark=<k2|none|two>  its program's brand mark (default k5; two: k5 and k2)
#   handover-extra           a second program beside k5-handover in its Contents/MacOS
#   handover-as=<dir>        the bundle sits at Contents/Helpers/<dir> instead
#   handover-exe=<name>      its program (and CFBundleExecutable) is <name>
mkapp() {
    local out="$1" v="$2" name="$3" bid="$4" f hname ids sid cid nocli="" inner d a s
    local prog="$tmp/outer" other="$tmp/outer-x86_64" fat="" odd="" r put=""
    local ho="" hid="" hopts="runtime,kill,hard,library" hents="" hver="" hodd="" h
    local hmark=k5 hextra="" has="" hexe=k5-handover hprog arch=arm64 oarch=x86_64
    shift 4
    hname="$name"; ids="$bid"; sid=""; cid="$bid.cli"; inner="$name"
    [ "$name" = K5 ] && ho=1
    for f in "$@"; do
        case "$f" in
            arch=x86_64) prog="$tmp/outer-x86_64"; other="$tmp/outer"; arch=x86_64; oarch=arm64 ;;
            fat=*) fat="${f#*=}" ;;
            odd=*) odd="${f#*=}" ;;
            put=*) put="${f#*=}" ;;
            helper-name=*) hname="${f#*=}" ;;
            ids=*) ids="${f#*=}" ;;
            screen-id=*) sid="${f#*=}" ;;
            cli-id=*) cid="${f#*=}" ;;
            no-cli) nocli=1 ;;
            inner=*) inner="${f#*=}" ;;
            no-handover) ho="" ;;
            handover) ho=1 ;;
            handover-id=*) hid="${f#*=}" ;;
            handover-opts=*) hopts="${f#*=}" ;;
            handover-ents) hents=1 ;;
            handover-version=*) hver="${f#*=}" ;;
            handover-odd) hodd=1 ;;
            handover-mark=*) hmark="${f#*=}" ;;
            handover-extra) hextra=1 ;;
            handover-as=*) has="${f#*=}" ;;
            handover-exe=*) hexe="${f#*=}" ;;
        esac
    done
    [ -n "$sid" ] || sid="$ids.screen"
    d="$tmp/appsrc"; rm -rf "$d"; a="$d/$inner.app"; s="$a/Contents/Helpers/$hname Screen.app"
    mkdir -p "$a/Contents/MacOS" "$a/Contents/Helpers/$hname Daemon.app/Contents/MacOS" "$s/Contents/MacOS"
    cp "$prog" "$a/Contents/MacOS/k2"
    cp "$prog" "$a/Contents/Helpers/$hname Daemon.app/Contents/MacOS/k2-daemon"
    cp "$prog" "$a/Contents/Helpers/$hname Daemon.app/Contents/MacOS/k2-ptyd"
    plist "$a/Contents/Helpers/$hname Daemon.app/Contents/Info.plist" "$ids.daemon" k2-daemon
    plist "$a/Contents/Info.plist" "$bid" k2 "$v"
    codesign -f -s - -i "$ids.ptyd" "$a/Contents/Helpers/$hname Daemon.app/Contents/MacOS/k2-ptyd" 2>/dev/null
    codesign -f -s - "$a/Contents/Helpers/$hname Daemon.app" 2>/dev/null
    cp "$prog" "$s/Contents/MacOS/k2-deskd"
    plist "$s/Contents/Info.plist" "$sid" k2-deskd
    codesign -f -s - -i "$sid" -o runtime "$s" 2>/dev/null
    if [ -z "$nocli" ]; then
        cp "$prog" "$a/Contents/MacOS/k5-cli"
        codesign -f -s - -i "$cid" -o runtime "$a/Contents/MacOS/k5-cli" 2>/dev/null
    fi
    if [ -n "$fat" ]; then cp "$tmp/outer-fat" "$a/$fat" && codesign -f -s - -i "$cid" -o runtime "$a/$fat" 2>/dev/null; fi
    if [ -n "$odd" ]; then cp "$other" "$a/$odd" && codesign -f -s - "$a/$odd" 2>/dev/null; fi
    if [ -n "$put" ]; then mkdir -p "$(dirname "$a/${put%%:*}")" && cp "${put#*:}" "$a/${put%%:*}"; fi
    if [ -n "$ho" ]; then
        h="$a/Contents/Helpers/${has:-$hname Handover.app}"; mkdir -p "$h/Contents/MacOS"
        hprog="$tmp/ho-k5-$arch"; [ -n "$hodd" ] && hprog="$tmp/ho-k5-$oarch"
        case "$hmark" in k2) hprog="$tmp/ho-k2-arm64" ;; two) hprog="$tmp/ho-two-arm64" ;; none) hprog="$prog" ;; esac
        cp "$hprog" "$h/Contents/MacOS/$hexe"
        if [ -n "$hextra" ]; then cp "$prog" "$h/Contents/MacOS/k5-relay"; fi
        printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>%s</string><key>CFBundleExecutable</key><string>%s</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleShortVersionString</key><string>%s</string><key>CFBundleVersion</key><string>%s</string><key>LSUIElement</key><true/></dict></plist>\n' \
            "${hid:-$ids.handover}" "$hexe" "${hver:-$v}" "${hver:-$v}" > "$h/Contents/Info.plist"
        if [ -n "$hents" ]; then
            printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>com.apple.security.get-task-allow</key><true/></dict></plist>\n' > "$tmp/hents.plist"
            codesign -f -s - -i "${hid:-$ids.handover}" -o "$hopts" --entitlements "$tmp/hents.plist" "$h" 2>/dev/null
        else
            codesign -f -s - -i "${hid:-$ids.handover}" -o "$hopts" "$h" 2>/dev/null
        fi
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
check "K2 and K5 in one approval are refused" 3 "one release is one Mac app: the asset list has K2 and K5" \
    "$K" challenge "$VB" "$B1" K2.app.tar.gz K5.app.tar.gz
check "K2's bundle with K5's disk image is refused too (a disk image counts as its app)" 3 "one release is one Mac app: the asset list has K2 and K5" \
    "$K" challenge "$VB" "$B1" K2.app.tar.gz "K5_${VB}_aarch64.dmg"
check "the K5 disk image can be approved (the successor note's macOS download)" 0 "" \
    "$K" challenge 0.46.36 "$B1" K5.app.tar.gz "K5_0.46.36_aarch64.dmg"
check "K2's disk image is not signable (no K2 needs it signed)" 3 "asset K2_${VB}_aarch64.dmg is not signable" \
    "$K" challenge "$VB" "$B1" K2.app.tar.gz "K2_${VB}_aarch64.dmg"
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
# The handover's receiver (0.47.0; the checks K2 0.46.20 makes before it
# hands over, policy mac_apps_handover = K5).
mkapp "$tmp/k5-noho.tgz" "$V" K5 dev.k5.app no-handover
refuses "K5.app without K5 Handover.app" "$tmp/k5-noho.tgz" u2 K5.app.tar.gz "$V" "K5.app has no K5 Handover.app with k5-handover"
mkapp "$tmp/k5-hoid.tgz" "$V" K5 dev.k5.app handover-id=dev.k2.app.handover
refuses "K5 Handover.app as dev.k2.app.handover" "$tmp/k5-hoid.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app must be dev.k5.app.handover running k5-handover"
mkapp "$tmp/k5-hokill.tgz" "$V" K5 dev.k5.app handover-opts=runtime,hard,library
refuses "K5 Handover.app without the kill flag" "$tmp/k5-hokill.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app is not signed with kill"
mkapp "$tmp/k5-holib.tgz" "$V" K5 dev.k5.app handover-opts=runtime,kill,hard
refuses "K5 Handover.app without library validation" "$tmp/k5-holib.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app is not signed with library-validation"
mkapp "$tmp/k5-hort.tgz" "$V" K5 dev.k5.app handover-opts=kill,hard,library
refuses "K5 Handover.app without the hardened runtime" "$tmp/k5-hort.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app is not signed with runtime"
mkapp "$tmp/k5-hoents.tgz" "$V" K5 dev.k5.app handover-ents
refuses "K5 Handover.app with get-task-allow" "$tmp/k5-hoents.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app carries entitlements; it must carry none"
mkapp "$tmp/k5-hover.tgz" "$V" K5 dev.k5.app handover-version=0.46.30
refuses "K5 Handover.app of another version" "$tmp/k5-hover.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app is 0.46.30 (0.46.30), session is $V"
mkapp "$tmp/k5-hoodd.tgz" "$V" K5 dev.k5.app handover-odd
refuses "an Apple silicon K5 whose k5-handover is x86_64" "$tmp/k5-hoodd.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app/Contents/MacOS/k5-handover: a x86_64 Mach-O"
# Steward 12-03, round 3: K5's brand mark in the handover's program (K2
# 0.46.20 peer-check:brand), one receiver only, the hard flag on its own.
mkapp "$tmp/k5-honomark.tgz" "$V" K5 dev.k5.app handover-mark=none
refuses "k5-handover without a brand mark (K2 would refuse it)" "$tmp/k5-honomark.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app's k5-handover carries no brand mark, not K5's brand mark (k5)"
mkapp "$tmp/k5-hok2mark.tgz" "$V" K5 dev.k5.app handover-mark=k2
refuses "k5-handover with K2's brand mark" "$tmp/k5-hok2mark.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app's k5-handover carries brand mark k2, not K5's brand mark (k5)"
mkapp "$tmp/k5-hotwomark.tgz" "$V" K5 dev.k5.app handover-mark=two
refuses "k5-handover with two different brand marks (K2 reads none)" "$tmp/k5-hotwomark.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app's k5-handover carries no brand mark"
mkapp "$tmp/k5-hohard.tgz" "$V" K5 dev.k5.app handover-opts=runtime,kill,library
refuses "K5 Handover.app missing only the hard flag" "$tmp/k5-hohard.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app is not signed with hard (flags:"
mkapp "$tmp/k5-hoextra.tgz" "$V" K5 dev.k5.app handover-extra
refuses "a second program in K5 Handover.app's Contents/MacOS" "$tmp/k5-hoextra.tgz" u2 K5.app.tar.gz "$V" "K5 Handover.app's Contents/MacOS must hold k5-handover alone (it holds k5-handover, k5-relay)"
mkapp "$tmp/k5-ho2app.tgz" "$V" K5 dev.k5.app "put=Contents/Resources/Spare Handover.app:$tmp/p.c"
refuses "another '* Handover.app' in K5.app" "$tmp/k5-ho2app.tgz" u2 K5.app.tar.gz "$V" "K5.app carries Contents/Resources/Spare Handover.app beside K5 Handover.app"
mkapp "$tmp/k5-ho2exe.tgz" "$V" K5 dev.k5.app "put=Contents/Resources/k5-handover:$tmp/p.c"
refuses "another k5-handover in K5.app" "$tmp/k5-ho2exe.tgz" u2 K5.app.tar.gz "$V" "K5.app carries Contents/Resources/k5-handover beside K5 Handover.app"

echo "== K2 is unchanged: its own ids, and K5's are no K2 =="
V=0.46.34; open_session "$V" "$B1" K2.app.tar.gz "${DAEMONS[@]}"
mkapp "$tmp/k2.tgz" "$V" K2 dev.k2.app no-cli
signs "K2.app.tar.gz with K2's ids (no k5-cli check: mac_apps names none for K2)" "$tmp/k2.tgz" u2 K2.app.tar.gz "$V"
V=0.46.35; open_session "$V" "$B1" K2.app.tar.gz "${DAEMONS[@]}"
mkapp "$tmp/k2-k5app.tgz" "$V" K5 dev.k5.app
refuses "a K5.app offered as K2.app.tar.gz" "$tmp/k2-k5app.tgz" u2 K2.app.tar.gz "$V" "K2.app.tar.gz must hold exactly K2.app (it holds K5.app)"
mkapp "$tmp/k2-k5id.tgz" "$V" K2 dev.k2.app ids=dev.k5.app
refuses "K2.app with K5's helper ids" "$tmp/k2-k5id.tgz" u2 K2.app.tar.gz "$V" "K2.app has no K2 Daemon.app signed by team 36B8R93HXV"
mkapp "$tmp/k2-ho.tgz" "$V" K2 dev.k2.app no-cli handover
refuses "K2.app carrying a Handover app (K5's alone)" "$tmp/k2-ho.tgz" u2 K2.app.tar.gz "$V" "K2.app carries Contents/Helpers/K2 Handover.app"
mkapp "$tmp/k2-hoexe.tgz" "$V" K2 dev.k2.app no-cli put=Contents/MacOS/k5-handover:$tmp/outer
refuses "K2.app carrying a bare k5-handover" "$tmp/k2-hoexe.tgz" u2 K2.app.tar.gz "$V" "K2.app carries Contents/MacOS/k5-handover"
mkapp "$tmp/k2-hoid.tgz" "$V" K2 dev.k2.app no-cli handover "handover-as=K2 Relay.app" handover-exe=k2-relay
refuses "K2.app carrying a .handover bundle under another name" "$tmp/k2-hoid.tgz" u2 K2.app.tar.gz "$V" "K2.app carries a bundle with a .handover id, Contents/Helpers/K2 Relay.app (dev.k2.app.handover)"
refuses "K5.app.tar.gz is not in a K2 approval" "$tmp/k5.tgz" u2 K5.app.tar.gz "$V" "K5.app.tar.gz is not in $V's approved asset list"

echo "== the standalone macOS daemon: its k2-ptyd and k2-export are the approved app's =="
mkptyd() { # <out> <identifier> (k2-ptyd or k2-export: only the identifier differs)
    cc -arch arm64 -o "$1" "$tmp/p.c"
    codesign -f -s - -i "$2" "$1" 2>/dev/null
}
mkmac() { # <out> <ptyd> <marker version> <export>: build.rs embeds both, each with its sha256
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
V=0.46.36; open_session "$V" "$B1" K5.app.tar.gz "${DAEMONS[@]}"
mkmac "$tmp/md-k5" "$tmp/ptyd-k5" "$V" "$tmp/export-k5"; mkmac "$tmp/md-k2" "$tmp/ptyd-k2" "$V" "$tmp/export-k2"
refuses "a K5 release: a daemon whose k2-ptyd is dev.k2.app.ptyd" "$tmp/md-k2" u2 k2-daemon-macos-aarch64 "$V" "the k2-ptyd inside k2-daemon-macos-aarch64 is not signed by team"
mkmac "$tmp/md-k5x2" "$tmp/ptyd-k5" "$V" "$tmp/export-k2"
refuses "a K5 release: a daemon whose k2-export is dev.k2.app.export" "$tmp/md-k5x2" u2 k2-daemon-macos-aarch64 "$V" "the k2-export inside k2-daemon-macos-aarch64 is not signed by team 36B8R93HXV as dev.k5.app.export"
signs "a K5 release: the daemon with dev.k5.app.ptyd and dev.k5.app.export" "$tmp/md-k5" u2 k2-daemon-macos-aarch64 "$V"
V=0.46.37; open_session "$V" "$B1" K2.app.tar.gz "${DAEMONS[@]}"
mkmac "$tmp/md2-k5" "$tmp/ptyd-k5" "$V" "$tmp/export-k5"; mkmac "$tmp/md2-k2" "$tmp/ptyd-k2" "$V" "$tmp/export-k2"
refuses "a K2 release: a daemon whose k2-ptyd is dev.k5.app.ptyd" "$tmp/md2-k5" u2 k2-daemon-macos-aarch64 "$V" "the k2-ptyd inside k2-daemon-macos-aarch64 is not signed by team"
mkmac "$tmp/md2-k2x5" "$tmp/ptyd-k2" "$V" "$tmp/export-k5"
refuses "a K2 release: a daemon whose k2-export is dev.k5.app.export" "$tmp/md2-k2x5" u2 k2-daemon-macos-aarch64 "$V" "the k2-export inside k2-daemon-macos-aarch64 is not signed by team 36B8R93HXV as dev.k2.app.export"
signs "a K2 release: the daemon with dev.k2.app.ptyd and dev.k2.app.export" "$tmp/md2-k2" u2 k2-daemon-macos-aarch64 "$V"
V=0.46.38; open_session "$V" "$B1" "${DAEMONS[@]}"
mkmac "$tmp/md3-k5" "$tmp/ptyd-k5" "$V" "$tmp/export-k5"
refuses "no app in the approval: K2's ptyd id (the policy's first app)" "$tmp/md3-k5" u2 k2-daemon-macos-aarch64 "$V" "the k2-ptyd inside k2-daemon-macos-aarch64 is not signed by team"

echo "== the policy file: an older one knows K2 only; bad lines are refused =="
POL="$TREE/scripts/k2sign/policy"
cp "$POL" "$tmp/policy.reviewed"
grep -vE '^(mac_apps|mac_apps_x64|mac_apps_handover|k5_assets\.u1|k5_assets\.u2|k5_windows_assets|successor_app) =' "$tmp/policy.reviewed" > "$POL"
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
policy_refused "an Intel bundle without mac_apps_x64" 's/^mac_apps_x64 = .*/mac_apps_x64 =/' "k5_assets.u1 lists K5_x64.app.tar.gz, which neither mac_apps nor mac_apps_x64 makes"
policy_refused "mac_apps_x64 naming an app mac_apps doesn't list" 's/^mac_apps_x64 = .*/mac_apps_x64 = K9/' "mac_apps_x64 names K9, which mac_apps doesn't list"
policy_refused "a macOS daemon the signer has no rule for" 's/^k5_assets.u2 = /k5_assets.u2 = k2-daemon-macos-riscv64 /' "k2-daemon-macos-riscv64, which is not a macOS daemon the signer checks"
# Steward 12-03 (S2, S4, NITs).
policy_refused "mac_apps_x64 = K5 K5" 's/^mac_apps_x64 = .*/mac_apps_x64 = K5 K5/' "mac_apps_x64 lists K5 twice"
policy_refused "an app called K5_x64 beside K5's Intel build: its own message" 's/^mac_apps = \(.*\)/mac_apps = \1 K5_x64:dev.k5x.app/' \
    "mac_apps_x64's K5 would ship K5_x64.app.tar.gz, which is already the update bundle of mac_apps' K5_x64"
policy_refused "the Intel daemon listed with no app that has an Intel build" 's/^mac_apps_x64 = .*/mac_apps_x64 =/;s/ K5_x64\.app\.tar\.gz//g' \
    "k5_assets.u1 lists k2-daemon-macos-x86_64, but mac_apps_x64 names no app with an Intel build"
policy_refused "…nor in K2's own lists" 's/^mac_apps_x64 = .*/mac_apps_x64 =/;s/ K5_x64\.app\.tar\.gz//g;s/ k2-daemon-macos-x86_64//g;s/^assets\.u2 = /assets.u2 = k2-daemon-macos-x86_64 /' \
    "assets.u2 lists k2-daemon-macos-x86_64, but mac_apps_x64 names no app with an Intel build"
policy_refused "mac_apps_handover naming an app mac_apps doesn't list" 's/^mac_apps_handover = .*/mac_apps_handover = K9/' "mac_apps_handover names K9, which mac_apps doesn't list"
policy_refused "mac_apps_handover = K5 K5" 's/^mac_apps_handover = .*/mac_apps_handover = K5 K5/' "mac_apps_handover lists K5 twice"
policy_refused "mac_apps_handover = K2 (only K5's id carries the receiver)" 's/^mac_apps_handover = .*/mac_apps_handover = K2/' "mac_apps_handover may name only K5's app (dev.k5.app); K2 is dev.k2.app"
policy_refused "mac_apps_handover = K5 K2" 's/^mac_apps_handover = .*/mac_apps_handover = K5 K2/' "mac_apps_handover may name only K5's app (dev.k5.app); K2 is dev.k2.app"
policy_refused "a key on two lines (the second would replace the first)" '/^mac_apps_x64 = /p' "policy: key 'mac_apps_x64' appears twice"
policy_refused "a successor_app that is none of mac_apps' ids" 's/^successor_app = .*/successor_app = dev.k9.app/' "successor_app may be only K5's app (dev.k5.app); it is dev.k9.app"
policy_refused "successor_app = K2's id while K5 carries the receiver" 's/^successor_app = .*/successor_app = dev.k2.app/' "successor_app may be only K5's app (dev.k5.app); it is dev.k2.app"
# successor_app is K5's id in code, not only through mac_apps_handover: with
# no handover line at all, K2's id is still refused (a note naming K2 never
# gets past the policy).
policy_refused "successor_app = K2's id with an empty mac_apps_handover" 's/^successor_app = .*/successor_app = dev.k2.app/;s/^mac_apps_handover = .*/mac_apps_handover =/' "successor_app may be only K5's app (dev.k5.app); it is dev.k2.app"
policy_refused "mac_apps_handover without a successor_app" 's/^successor_app = .*/successor_app =/' "mac_apps_handover names K5, which is not successor_app's app (successor_app is unset)"
cp "$tmp/policy.reviewed" "$POL"
install_signer || fail "re-install the reviewed policy" "$(tail -5 "$tmp/install.out")"
check "the reviewed policy is back: K5 is signable again" 0 "" "$K" challenge 0.46.40 "$B1" K5.app.tar.gz "${DAEMONS[@]}"
check "…and its Intel bundle" 0 "" "$K" challenge 0.46.43 "$B1" K5.app.tar.gz K5_x64.app.tar.gz k2-daemon-macos-x86_64 "${DAEMONS[@]}"
echo "== the Intel Mac's app (0.47.0): K5_x64.app.tar.gz, every program x86_64 =="
mkmac64() { # <out> <ptyd> <marker version> <marker arch> <outer> <export>
    python3 -I - "$5" "$1" "$2" "$3" "$4" "$6" <<'PY'
import hashlib, sys
outer, out, ptyd, mv, arch, export = sys.argv[1:7]
b = open(outer, "rb").read()
for path in (ptyd, export):
    p = open(path, "rb").read()
    b += b"\0" * (16 - len(b) % 16) + p + hashlib.sha256(p).hexdigest().encode()
b += b"\0K2_DAEMON_BUILD v=%s os=macos arch=%s;" % (mv.encode(), arch.encode())
open(out, "wb").write(b)
PY
}
check "both K5 bundles (Apple silicon + Intel) in one approval" 0 "" \
    "$K" challenge 0.46.44 "$B1" K5.app.tar.gz K5_x64.app.tar.gz k2-daemon-macos-x86_64 "${DAEMONS[@]}"
check "K2 with K5's Intel bundle is still two apps: refused" 3 "one release is one Mac app" \
    "$K" challenge 0.46.44 "$B1" K2.app.tar.gz K5_x64.app.tar.gz
check "K2 has no Intel bundle (not signable)" 3 "asset K2_x64.app.tar.gz is not signable" \
    "$K" challenge 0.46.44 "$B1" K2.app.tar.gz K2_x64.app.tar.gz
check "the Intel daemon in a K2 approval: refused (K2 has no Intel build)" 3 \
    "k2-daemon-macos-x86_64 needs the approval to list the Intel update bundle" \
    "$K" challenge 0.46.44 "$B1" K2.app.tar.gz k2-daemon-macos-x86_64 "${DAEMONS[@]}"
check "the Intel daemon with no app in the approval: refused" 3 \
    "k2-daemon-macos-x86_64 needs the approval to list the Intel update bundle" \
    "$K" challenge 0.46.44 "$B1" k2-daemon-macos-x86_64 "${DAEMONS[@]}"
check "the Intel daemon with K5's Apple silicon bundle only (not K5_x64.app.tar.gz): refused" 3 \
    "k2-daemon-macos-x86_64 needs the approval to list the Intel update bundle (<name>_x64.app.tar.gz)" \
    "$K" challenge 0.46.44 "$B1" K5.app.tar.gz k2-daemon-macos-x86_64 "${DAEMONS[@]}"
# The same rule where the daemon is checked (a session approved before the
# rule, or under another policy): no fallback to the policy's first app.
if python3 -I - "$TREE/scripts/k2sign" > "$tmp/ptydid.out" 2>&1 <<'PY'
import sys
sys.path.insert(0, sys.argv[1])
import k2sign
pol = {"mac_apps": "K2:dev.k2.app K5:dev.k5.app:dev.k5.app.cli", "mac_apps_x64": "K5"}
def refused(session):
    try:
        k2sign.mac_daemon_ptyd_id(pol, session, "x86_64")
    except k2sign.Refused as e:
        return "the Intel update bundle of an app with an Intel build" in str(e)
    return False
assert refused({"assets": ["K2.app.tar.gz", "k2-daemon-macos-x86_64"]}), "K2-only session"
assert refused({"assets": ["K5.app.tar.gz", "k2-daemon-macos-x86_64"]}), "K5's Apple silicon bundle only"
assert refused({"assets": ["k2-daemon-macos-x86_64"]}), "no app"
assert refused(None), "no session"
assert k2sign.mac_daemon_ptyd_id(pol, {"assets": ["K5.app.tar.gz", "K5_x64.app.tar.gz"]}, "x86_64") == "dev.k5.app.ptyd"
assert k2sign.mac_daemon_ptyd_id(pol, {"assets": ["k2-daemon-macos-aarch64"]}) == "dev.k2.app.ptyd"
# A disk image counts as its app: K5's disk image alone ties the Apple
# silicon daemon to K5's k2-ptyd (never K2's fallback).
assert k2sign.mac_daemon_ptyd_id(pol, {"version": "0.47.0", "assets": ["K5_0.47.0_aarch64.dmg", "k2-daemon-macos-aarch64"]}) == "dev.k5.app.ptyd"
assert k2sign.mac_daemon_ptyd_id(pol, {"assets": ["K5_0.47.0_aarch64.dmg", "k2-daemon-macos-aarch64"]}, "aarch64", "0.47.0") == "dev.k5.app.ptyd"
PY
then pass "the Intel daemon's k2-ptyd id: only an approved Intel bundle (K2-only, K5's arm64 bundle only, no app, no session: refused)"
else fail "the Intel daemon's k2-ptyd id" "$(cat "$tmp/ptydid.out")"; fi
# The brand mark reader: crates/k2-brand/src/mark.rs find_mark_in's own test
# vectors (find_mark_in_reads_a_whole_block_and_nothing_else), case for case.
if python3 -I - "$TREE/scripts/k2sign" > "$tmp/mark.out" 2>&1 <<'PY'
import sys
sys.path.insert(0, sys.argv[1])
from k2sign import find_mark_in as f
def m(i):
    return (b"K5_BRAND" + b"_MARK=" + i.encode()).ljust(32, b"\0")[:32]
bin_ = b"junk K5_BRAND_MARK= more text k5 then" + m("k5") + b"tail"
assert f(bin_) == "k5"
assert f(m("my-brand2")) == "my-brand2"
assert f(bin_ + m("k5")) == "k5"
assert f(b"no mark here at all, not one") is None and f(b"") is None
assert f(b"K5_BRAND" + b"_MARK=") is None
assert f(b"K5_BRAND" + b"_MARK=k5") is None and f(m("k5")[:31]) is None
for bad in ("", "K5", "k_5", "k5 x"):
    assert f(m(bad)) is None, bad
assert f(b"K5_BRAND" + b"_MARK=k5" + b"x" * 33) is None
full = m("k5")[:14] + b"a" * 18
assert f(full) is None
dirty = bytearray(m("k5")); dirty[20] = ord("z"); dirty = bytes(dirty)
assert f(dirty) is None
assert f(bin_ + m("xy")) is None
assert f(dirty + m("k5")) == "k5"
PY
then pass "the brand mark reader gives mark.rs find_mark_in's answers on its own test vectors"
else fail "the brand mark reader" "$(cat "$tmp/mark.out")"; fi
# An unreadable file in the handover checks: a refusal, never an internal error.
mkdir -p "$tmp/unr/X.app/Contents/Helpers/Y.app/Contents"; printf 'x' > "$tmp/unr/X.app/Contents/Helpers/Y.app/Contents/Info.plist"
cp "$tmp/outer" "$tmp/unr/k5-handover"; chmod 000 "$tmp/unr/k5-handover" "$tmp/unr/X.app/Contents/Helpers/Y.app/Contents/Info.plist"
if python3 -I - "$TREE/scripts/k2sign" "$tmp/unr" > "$tmp/unr.out" 2>&1 <<'PY'
import os, sys
sys.path.insert(0, sys.argv[1])
import k2sign
d = sys.argv[2]
for call in (lambda: k2sign.read_bytes(os.path.join(d, "k5-handover"), "K5.app"),
             lambda: k2sign.bundle_ids_ending(os.path.join(d, "X.app"), ".handover")):
    try:
        call()
    except k2sign.Refused as e:
        assert "cannot read" in str(e), e
    else:
        raise AssertionError("no refusal")
PY
then pass "an unreadable k5-handover or nested Info.plist: a refusal, not an internal error"
else fail "unreadable handover files" "$(cat "$tmp/unr.out")"; fi
chmod 644 "$tmp/unr/k5-handover" "$tmp/unr/X.app/Contents/Helpers/Y.app/Contents/Info.plist"
# A session signs one file per asset (a second, different one is a swap):
# the refusals first, each group in its own session, the good file last.
X64S=(K5.app.tar.gz K5_x64.app.tar.gz k2-daemon-macos-x86_64 "${DAEMONS[@]}")
V=0.46.45; open_session "$V" "$B1" "${X64S[@]}"
mkapp "$tmp/x64-arm.tgz" "$V" K5 dev.k5.app
refuses "the Apple silicon K5.app offered as the Intel bundle" "$tmp/x64-arm.tgz" u2 K5_x64.app.tar.gz "$V" "K5_x64.app.tar.gz (K5.app) is not all x86_64: Contents/"
mkapp "$tmp/x64-fatcli.tgz" "$V" K5 dev.k5.app arch=x86_64 fat=Contents/MacOS/k5-cli
refuses "an Intel bundle with a universal k5-cli (no universal file in the Intel app)" "$tmp/x64-fatcli.tgz" u2 K5_x64.app.tar.gz "$V" "Contents/MacOS/k5-cli: a universal file (x86_64, arm64)"
mkapp "$tmp/x64-odd.tgz" "$V" K5 dev.k5.app arch=x86_64 odd=Contents/MacOS/k2-node
refuses "an Intel bundle with one arm64 program in it" "$tmp/x64-odd.tgz" u2 K5_x64.app.tar.gz "$V" "Contents/MacOS/k2-node: a arm64 Mach-O"
mkapp "$tmp/x64.tgz" "$V" K5 dev.k5.app arch=x86_64
refuses "the Intel K5.app offered as the Apple silicon bundle" "$tmp/x64.tgz" u2 K5.app.tar.gz "$V" "K5.app.tar.gz (K5.app) is not all arm64"
mkapp "$tmp/arm-fatk2.tgz" "$V" K5 dev.k5.app fat=Contents/MacOS/k2-menubar
refuses "the Apple silicon bundle: no universal file but k5-cli" "$tmp/arm-fatk2.tgz" u2 K5.app.tar.gz "$V" "Contents/MacOS/k2-menubar: a universal file"
mkapp "$tmp/arm-odd.tgz" "$V" K5 dev.k5.app odd=Contents/MacOS/k2-menubar
refuses "an Apple silicon bundle with an x86_64 program" "$tmp/arm-odd.tgz" u2 K5.app.tar.gz "$V" "Contents/MacOS/k2-menubar: a x86_64 Mach-O"
mkapp "$tmp/x64-fat9.tgz" "$V" K5 dev.k5.app arch=x86_64 put=Contents/Resources/x.bin:$tmp/fat9
refuses "an Intel bundle with a 9-slice universal file" "$tmp/x64-fat9.tgz" u2 K5_x64.app.tar.gz "$V" "Contents/Resources/x.bin: a universal file (9 slices)"
mkapp "$tmp/x64-fat64.tgz" "$V" K5 dev.k5.app arch=x86_64 put=Contents/Resources/x.bin:$tmp/outer-fat64
refuses "an Intel bundle with a FAT_MAGIC_64 universal file" "$tmp/x64-fat64.tgz" u2 K5_x64.app.tar.gz "$V" "Contents/Resources/x.bin: a universal file (x86_64, arm64)"
mkapp "$tmp/x64-h.tgz" "$V" K5 dev.k5.app arch=x86_64 put=Contents/Resources/x.bin:$tmp/outer-x86_64h
mkapp "$tmp/x64-hoodd.tgz" "$V" K5 dev.k5.app arch=x86_64 handover-odd
refuses "an Intel K5 whose k5-handover is arm64" "$tmp/x64-hoodd.tgz" u2 K5_x64.app.tar.gz "$V" "K5 Handover.app/Contents/MacOS/k5-handover: a arm64 Mach-O"
mkapp "$tmp/x64-noho.tgz" "$V" K5 dev.k5.app arch=x86_64 no-handover
refuses "an Intel K5 without K5 Handover.app" "$tmp/x64-noho.tgz" u2 K5_x64.app.tar.gz "$V" "K5.app has no K5 Handover.app with k5-handover"
refuses "an Intel bundle with an x86_64h program" "$tmp/x64-h.tgz" u2 K5_x64.app.tar.gz "$V" "Contents/Resources/x.bin: a x86_64 subtype 8 Mach-O"
signs "K5_x64.app.tar.gz: K5.app, K5's ids, every program x86_64 (U2)" "$tmp/x64.tgz" u2 K5_x64.app.tar.gz "$V"
signs "…and U1" "$tmp/x64.tgz" u1 K5_x64.app.tar.gz "$V"
mkapp "$tmp/arm-fatcli.tgz" "$V" K5 dev.k5.app fat=Contents/MacOS/k5-cli
signs "the Apple silicon bundle keeps its one universal k5-cli (as since 0.46.15), in the same approval" "$tmp/arm-fatcli.tgz" u2 K5.app.tar.gz "$V"
cc -arch x86_64 -mmacosx-version-min=11.0 -o "$tmp/ptyd64-k5" "$tmp/p.c"; codesign -f -s - -i dev.k5.app.ptyd "$tmp/ptyd64-k5" 2>/dev/null
cc -arch x86_64 -mmacosx-version-min=11.0 -o "$tmp/export64-k5" "$tmp/p.c"; codesign -f -s - -i dev.k5.app.export "$tmp/export64-k5" 2>/dev/null
mkmac64 "$tmp/md64" "$tmp/ptyd64-k5" "$V" x86_64 "$tmp/outer-x86_64" "$tmp/export64-k5"
mkmac64 "$tmp/md64-armmark" "$tmp/ptyd64-k5" "$V" aarch64 "$tmp/outer-x86_64" "$tmp/export64-k5"
refuses "the Intel daemon with the arm64 marker" "$tmp/md64-armmark" u2 k2-daemon-macos-x86_64 "$V" "must carry exactly one build marker v=$V os=macos arch=x86_64"
mkmac64 "$tmp/md64-arm" "$tmp/ptyd-k5" "$V" aarch64 "$tmp/outer" "$tmp/export-k5"
refuses "the Apple silicon daemon offered as the Intel one" "$tmp/md64-arm" u2 k2-daemon-macos-x86_64 "$V" "k2-daemon-macos-x86_64 is not an x86_64 Mach-O"
mkmac64 "$tmp/md64-armptyd" "$tmp/ptyd-k5" "$V" x86_64 "$tmp/outer-x86_64" "$tmp/export64-k5"
refuses "the Intel daemon embedding an arm64 k2-ptyd" "$tmp/md64-armptyd" u2 k2-daemon-macos-x86_64 "$V" "the k2-ptyd inside k2-daemon-macos-x86_64 is a arm64 Mach-O, not x86_64"
# Steward 12-03, round 3: every signed executable with its sha256 counts,
# whatever its CPU or subtype; 0.47.0 Step 8.5: exactly one k2-ptyd and one
# k2-export (told apart by identifier), both of the daemon's own.
mkmulti() { # <out> <outer> <marker arch> <ptyd>...
    python3 -I - "$V" "$@" <<'PY'
import hashlib, sys
mv, out, outer, arch = sys.argv[1:5]
b = open(outer, "rb").read()
for path in sys.argv[5:]:
    p = open(path, "rb").read()
    b += b"\0" * (16 - len(b) % 16) + p + hashlib.sha256(p).hexdigest().encode()
b += b"\0K2_DAEMON_BUILD v=%s os=macos arch=%s;" % (mv.encode(), arch.encode())
open(out, "wb").write(b)
PY
}
cc -arch x86_64h -mmacosx-version-min=11.0 -o "$tmp/ptyd64h-k5" "$tmp/p.c"; codesign -f -s - -i dev.k5.app.ptyd "$tmp/ptyd64h-k5" 2>/dev/null
cc -arch arm64e -o "$tmp/ptyde-k5" "$tmp/p.c"; codesign -f -s - -i dev.k5.app.ptyd "$tmp/ptyde-k5" 2>/dev/null
mkmulti "$tmp/md64-xa" "$tmp/outer-x86_64" x86_64 "$tmp/ptyd64-k5" "$tmp/ptyd-k5"
refuses "the Intel daemon embedding an x86_64 and an arm64 k2-ptyd" "$tmp/md64-xa" u2 k2-daemon-macos-x86_64 "$V" "k2-daemon-macos-x86_64 embeds 2 k2-ptyd (x86_64, arm64); a daemon embeds exactly one k2-ptyd"
mkmulti "$tmp/md64-xh" "$tmp/outer-x86_64" x86_64 "$tmp/ptyd64-k5" "$tmp/ptyd64h-k5"
refuses "the Intel daemon embedding an x86_64 and an x86_64h k2-ptyd" "$tmp/md64-xh" u2 k2-daemon-macos-x86_64 "$V" "k2-daemon-macos-x86_64 embeds 2 k2-ptyd (x86_64, x86_64 subtype 8); a daemon embeds exactly one k2-ptyd"
mkmulti "$tmp/md64-h1" "$tmp/outer-x86_64" x86_64 "$tmp/ptyd64h-k5" "$tmp/export64-k5"
refuses "the Intel daemon embedding only an x86_64h k2-ptyd" "$tmp/md64-h1" u2 k2-daemon-macos-x86_64 "$V" "the k2-ptyd inside k2-daemon-macos-x86_64 is a x86_64 subtype 8 Mach-O, not x86_64"
mkmulti "$tmp/md-ae" "$tmp/outer" aarch64 "$tmp/ptyd-k5" "$tmp/ptyde-k5"
refuses "the Apple silicon daemon embedding an arm64 and an arm64e k2-ptyd" "$tmp/md-ae" u2 k2-daemon-macos-aarch64 "$V" "k2-daemon-macos-aarch64 embeds 2 k2-ptyd (arm64, arm64 subtype 2); a daemon embeds exactly one k2-ptyd"
# The Intel daemon's k2-export: x86_64 (not arm64, not x86_64h), K5's id, present.
mkmulti "$tmp/md64-exarm" "$tmp/outer-x86_64" x86_64 "$tmp/ptyd64-k5" "$tmp/export-k5"
refuses "the Intel daemon embedding an arm64 k2-export" "$tmp/md64-exarm" u2 k2-daemon-macos-x86_64 "$V" "the k2-export inside k2-daemon-macos-x86_64 is a arm64 Mach-O, not x86_64"
cc -arch x86_64h -mmacosx-version-min=11.0 -o "$tmp/export64h-k5" "$tmp/p.c"; codesign -f -s - -i dev.k5.app.export "$tmp/export64h-k5" 2>/dev/null
mkmulti "$tmp/md64-exh" "$tmp/outer-x86_64" x86_64 "$tmp/ptyd64-k5" "$tmp/export64h-k5"
refuses "the Intel daemon embedding an x86_64h k2-export" "$tmp/md64-exh" u2 k2-daemon-macos-x86_64 "$V" "the k2-export inside k2-daemon-macos-x86_64 is a x86_64 subtype 8 Mach-O, not x86_64"
cc -arch x86_64 -mmacosx-version-min=11.0 -o "$tmp/export64-k2" "$tmp/p.c"; codesign -f -s - -i dev.k2.app.export "$tmp/export64-k2" 2>/dev/null
mkmulti "$tmp/md64-exk2" "$tmp/outer-x86_64" x86_64 "$tmp/ptyd64-k5" "$tmp/export64-k2"
refuses "a K5 session: the Intel daemon whose k2-export is dev.k2.app.export" "$tmp/md64-exk2" u2 k2-daemon-macos-x86_64 "$V" "the k2-export inside k2-daemon-macos-x86_64 is not signed by team 36B8R93HXV as dev.k5.app.export"
mkmulti "$tmp/md64-noex" "$tmp/outer-x86_64" x86_64 "$tmp/ptyd64-k5"
refuses "the Intel daemon without k2-export" "$tmp/md64-noex" u2 k2-daemon-macos-x86_64 "$V" "k2-daemon-macos-x86_64 embeds no k2-export (with its sha256)"
mkmulti "$tmp/md64-3" "$tmp/outer-x86_64" x86_64 "$tmp/ptyd64-k5" "$tmp/export64-k5" "$tmp/export64-k2"
refuses "the Intel daemon with k2-ptyd, k2-export and a third signed executable" "$tmp/md64-3" u2 k2-daemon-macos-x86_64 "$V" "k2-daemon-macos-x86_64 embeds 3 signed executables with their sha256 (x86_64, x86_64, x86_64); a daemon embeds exactly one k2-ptyd and one k2-export"
cc -arch x86_64 -mmacosx-version-min=11.0 -o "$tmp/ptyd64-k2" "$tmp/p.c"; codesign -f -s - -i dev.k2.app.ptyd "$tmp/ptyd64-k2" 2>/dev/null
mkmac64 "$tmp/md64-k2ptyd" "$tmp/ptyd64-k2" "$V" x86_64 "$tmp/outer-x86_64" "$tmp/export64-k2"
refuses "a K5 session: the Intel daemon whose x86_64 k2-ptyd is dev.k2.app.ptyd" "$tmp/md64-k2ptyd" u2 k2-daemon-macos-x86_64 "$V" "the k2-ptyd inside k2-daemon-macos-x86_64 is not signed by team"
mkmac64 "$tmp/md64-h" "$tmp/ptyd64-k5" "$V" x86_64 "$tmp/outer-x86_64h" "$tmp/export64-k5"
refuses "an x86_64h Intel daemon (older Intel Macs can't run it)" "$tmp/md64-h" u2 k2-daemon-macos-x86_64 "$V" "k2-daemon-macos-x86_64 is not an x86_64 Mach-O"
cc -arch x86_64 -mmacosx-version-min=11.0 -o "$tmp/ptyd64-k5b" "$tmp/p.c"; codesign -f -s - -i dev.k5.app.ptyd "$tmp/ptyd64-k5b" 2>/dev/null
cat "$tmp/ptyd64-k5b" > "$tmp/ptyd64-two"; printf '\0\0\0\0\0\0\0\0' >> "$tmp/ptyd64-two"
python3 -I -c 'import hashlib,sys; p=open(sys.argv[1],"rb").read(); open(sys.argv[2],"ab").write(hashlib.sha256(p).hexdigest().encode() + b"\0" * 8 + p)' "$tmp/ptyd64-k5b" "$tmp/ptyd64-two"
mkmac64 "$tmp/md64-two" "$tmp/ptyd64-two" "$V" x86_64 "$tmp/outer-x86_64" "$tmp/export64-k5"
refuses "an Intel daemon embedding three signed executables (two k2-ptyd, one k2-export): refused" "$tmp/md64-two" u2 k2-daemon-macos-x86_64 "$V" "k2-daemon-macos-x86_64 embeds 3 signed executables with their sha256"
refuses "the Intel daemon offered as the Apple silicon one" "$tmp/md64" u2 k2-daemon-macos-aarch64 "$V" "k2-daemon-macos-aarch64 is not an arm64 Mach-O"
signs "k2-daemon-macos-x86_64: x86_64, marker arch=x86_64, an x86_64 dev.k5.app.ptyd and dev.k5.app.export inside (U2)" "$tmp/md64" u2 k2-daemon-macos-x86_64 "$V"
signs "…and U1" "$tmp/md64" u1 k2-daemon-macos-x86_64 "$V"

echo "== K5's disk image (the successor note's macOS download): U2 only, the app inside checked =="
# mkdmg <out> <version> <name> <bundle id> [extra=<file>] [mkapp flag…]: a
# disk image of mkapp's <name>.app with the Applications link, ad hoc signed.
# Options before the mkapp flags: extra=<file> (a plain file beside the
# app), bg (a .background folder with one .png and a .DS_Store, as the
# release's window), bg-file=<name> (another file in .background),
# hidden-dir=<name> (a hidden folder), dslink (.DS_Store as a link), nosign.
mkdmg() {
    local out="$1" v="$2" name="$3" bid="$4" extra="" bg="" bgfile="" hdir="" dslink="" nosign=""
    shift 4
    while [ $# -gt 0 ]; do
        case "$1" in
            extra=*) extra="${1#extra=}" ;;
            bg) bg=1 ;;
            bg-file=*) bg=1; bgfile="${1#bg-file=}" ;;
            hidden-dir=*) hdir="${1#hidden-dir=}" ;;
            dslink) dslink=1 ;;
            nosign) nosign=1 ;;
            *) break ;;
        esac
        shift
    done
    mkapp "$tmp/dmgapp.tgz" "$v" "$name" "$bid" "$@"
    ln -s /Applications "$tmp/appsrc/Applications"
    [ -z "$extra" ] || echo x > "$tmp/appsrc/$extra"
    if [ -n "$bg" ]; then
        mkdir "$tmp/appsrc/.background"; printf 'png' > "$tmp/appsrc/.background/dmg-background.png"
        printf 'ds' > "$tmp/appsrc/.DS_Store"
        [ -z "$bgfile" ] || echo x > "$tmp/appsrc/.background/$bgfile"
    fi
    [ -z "$hdir" ] || { mkdir -p "$tmp/appsrc/$hdir"; echo x > "$tmp/appsrc/$hdir/x"; }
    [ -z "$dslink" ] || ln -s /etc/hosts "$tmp/appsrc/.DS_Store"
    rm -f "$out"
    hdiutil create -quiet -volname "$name" -srcfolder "$tmp/appsrc" -ov -format UDZO "$out" || return 1
    [ -n "$nosign" ] || codesign -f -s - "$out" 2>/dev/null
}
V=0.46.72; open_session "$V" "$B1" K5.app.tar.gz "K5_${V}_aarch64.dmg"
mkdmg "$tmp/k5.dmg" "$V" K5 dev.k5.app || fail "hdiutil create" ""
signs "K5_${V}_aarch64.dmg: mounted, K5.app inside passes the K5 checks (U2)" "$tmp/k5.dmg" u2 "K5_${V}_aarch64.dmg" "$V"
refuses "…never U1" "$tmp/k5.dmg" u1 "K5_${V}_aarch64.dmg" "$V" "asset K5_${V}_aarch64.dmg is not signable"
# The rehearsal's check (k2sign check, release.sh --dry-run Step 9) runs the
# same disk image checks, unsigned: mounted, the app inside checked...
check_in "check: the disk image passes the checks sign runs (nothing signed)" "$tmp/k5.dmg" 0 "check passed: K5_${V}_aarch64.dmg (U2" \
    "$K" check u2 "K5_${V}_aarch64.dmg" "$V" K5.app.tar.gz "K5_${V}_aarch64.dmg"
# ...and outside the test stand-in for the notary ticket it runs the real
# stapler and spctl, as the real run does (an ad hoc image is no notarized one;
# Steward 12-07: the stand-in hid 0.47.0's '.dmg name' miss).
check_in "check without the notary stand-in: the real stapler and spctl run (and refuse an ad hoc image)" "$tmp/k5.dmg" 3 \
    "K5_${V}_aarch64.dmg is not notarized and stapled" env -u K2SIGN_TEST_NOTARIZED "$K" check u2 "K5_${V}_aarch64.dmg" "$V" K5.app.tar.gz "K5_${V}_aarch64.dmg"
V=0.46.73; open_session "$V" "$B1" K5.app.tar.gz "K5_${V}_aarch64.dmg"
mkdmg "$tmp/k5-k2.dmg" "$V" K2 dev.k2.app no-cli
refuses "a disk image holding K2.app" "$tmp/k5-k2.dmg" u2 "K5_${V}_aarch64.dmg" "$V" "holds K2.app besides K5.app"
mkdmg "$tmp/k5-extra.dmg" "$V" K5 dev.k5.app extra=install-me.command
refuses "a disk image with something beside the app" "$tmp/k5-extra.dmg" u2 "K5_${V}_aarch64.dmg" "$V" "holds install-me.command besides K5.app"
mkdmg "$tmp/k5-old.dmg" 0.46.30 K5 dev.k5.app
refuses "a disk image whose K5.app is another version" "$tmp/k5-old.dmg" u2 "K5_${V}_aarch64.dmg" "$V" "K5.app is 0.46.30, session is $V"
mkdmg "$tmp/k5-ids.dmg" "$V" K5 dev.k5.app ids=dev.k2.app
refuses "a disk image whose K5.app has K2's helper ids" "$tmp/k5-ids.dmg" u2 "K5_${V}_aarch64.dmg" "$V" "K5.app has no K5 Daemon.app signed by team"
mkdmg "$tmp/k5-unsigned.dmg" "$V" K5 dev.k5.app nosign
refuses "an unsigned disk image" "$tmp/k5-unsigned.dmg" u2 "K5_${V}_aarch64.dmg" "$V" "is not signed by team"
refuses "a tarball offered under the disk image's name (no signed disk image)" "$tmp/k5.tgz" u2 "K5_${V}_aarch64.dmg" "$V" "is not signed by team"
echo "== a disk image's hidden entries: the window's own, each its own type =="
V=0.46.74; open_session "$V" "$B1" K5.app.tar.gz "K5_${V}_aarch64.dmg"
mkdmg "$tmp/k5-bg.dmg" "$V" K5 dev.k5.app bg
signs "a disk image with the window's .background (images) and .DS_Store" "$tmp/k5-bg.dmg" u2 "K5_${V}_aarch64.dmg" "$V"
V=0.46.75; open_session "$V" "$B1" K5.app.tar.gz "K5_${V}_aarch64.dmg"
mkdmg "$tmp/k5-happ.dmg" "$V" K5 dev.k5.app hidden-dir=.Other.app
refuses "a hidden .app beside K5.app" "$tmp/k5-happ.dmg" u2 "K5_${V}_aarch64.dmg" "$V" "holds .Other.app besides K5.app"
mkdmg "$tmp/k5-hcmd.dmg" "$V" K5 dev.k5.app extra=.run.command
refuses "a hidden .command" "$tmp/k5-hcmd.dmg" u2 "K5_${V}_aarch64.dmg" "$V" "holds .run.command besides K5.app"
mkdmg "$tmp/k5-dslink.dmg" "$V" K5 dev.k5.app dslink
refuses ".DS_Store as a link" "$tmp/k5-dslink.dmg" u2 "K5_${V}_aarch64.dmg" "$V" "holds .DS_Store besides K5.app"
mkdmg "$tmp/k5-bgsh.dmg" "$V" K5 dev.k5.app bg-file=run.sh
refuses "a .background holding something but images" "$tmp/k5-bgsh.dmg" u2 "K5_${V}_aarch64.dmg" "$V" ".background (only image files)"
[ -z "$(hdiutil info | grep -F "$tmp")" ] && pass "every disk image the signer mounted is detached" || fail "a disk image stayed mounted" "$(hdiutil info | grep -F "$tmp")"

echo "== K5's Intel disk image: K5_<v>_x64.dmg, the app inside checked as the x86_64 build =="
V=0.46.76; open_session "$V" "$B1" K5.app.tar.gz K5_x64.app.tar.gz "K5_${V}_aarch64.dmg" "K5_${V}_x64.dmg"
# The refusals first (a session signs one file per asset), the good file last.
mkdmg "$tmp/k5-x64.dmg" "$V" K5 dev.k5.app arch=x86_64 || fail "hdiutil create (Intel)" ""
mkdmg "$tmp/k5-x64-arm.dmg" "$V" K5 dev.k5.app
refuses "the Apple silicon disk image under the Intel name" "$tmp/k5-x64-arm.dmg" u2 "K5_${V}_x64.dmg" "$V" "K5_${V}_x64.dmg (K5.app) is not all x86_64"
refuses "the Intel disk image under the Apple silicon name" "$tmp/k5-x64.dmg" u2 "K5_${V}_aarch64.dmg" "$V" "K5_${V}_aarch64.dmg (K5.app) is not all arm64"
signs "K5_${V}_x64.dmg: mounted, K5.app inside all x86_64 (U2)" "$tmp/k5-x64.dmg" u2 "K5_${V}_x64.dmg" "$V"
[ -z "$(hdiutil info | grep -F "$tmp")" ] && pass "every Intel disk image the signer mounted is detached" || fail "a disk image stayed mounted" "$(hdiutil info | grep -F "$tmp")"

echo "== the standalone daemon beside K5's disk image alone: its k2-ptyd is K5's =="
# The one-app rule counts the disk image as K5, so the daemon's k2-ptyd must
# be K5's too: a K5-only approval never signs K2's daemon.
V=0.46.77; open_session "$V" "$B1" "K5_${V}_aarch64.dmg" "${DAEMONS[@]}"
mkmac "$tmp/md5-k2" "$tmp/ptyd-k2" "$V" "$tmp/export-k2"; mkmac "$tmp/md5-k5" "$tmp/ptyd-k5" "$V" "$tmp/export-k5"
refuses "K5's disk image + a daemon whose k2-ptyd is dev.k2.app.ptyd" "$tmp/md5-k2" u2 k2-daemon-macos-aarch64 "$V" "the k2-ptyd inside k2-daemon-macos-aarch64 is not signed by team"
mkmac "$tmp/md5-k5x2" "$tmp/ptyd-k5" "$V" "$tmp/export-k2"
refuses "K5's disk image + a daemon whose k2-export is dev.k2.app.export" "$tmp/md5-k5x2" u2 k2-daemon-macos-aarch64 "$V" "the k2-export inside k2-daemon-macos-aarch64 is not signed by team 36B8R93HXV as dev.k5.app.export"
signs "K5's disk image + the daemon with dev.k5.app.ptyd and dev.k5.app.export" "$tmp/md5-k5" u2 k2-daemon-macos-aarch64 "$V"

unset K2SIGN_TEST_ANCHOR K2SIGN_TEST_NOTARIZED

finish
