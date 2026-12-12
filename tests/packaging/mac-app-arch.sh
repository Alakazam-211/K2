#!/usr/bin/env bash
# One arch per Mac app (0.47.0, Rosson 12-03: the Intel Mac gets its own
# x86_64 app, never a universal one): scripts/lib/mac-app-arch.py (the build
# runs it on the Intel app before signing) and the signer's
# mach_o_arch_problems (scripts/k2sign/k2sign.py, on every Mac update bundle
# it signs) give the same verdict on the same apps.
#
# Bites: an arm64 program in the Intel app, a universal file in it (k5-cli
# included), an x86_64 program in the Apple silicon app, a universal file
# there other than k5-cli, a 32-bit Mach-O, an app with no Mach-O at all;
# (Steward 12-03) any 0xCAFEBABE file whatever its slice count (a Java class
# file's version word, 9 slices), a FAT_MAGIC_64 file, the wrong subtype
# (x86_64h, arm64e), a k5-cli with a third or wrong slice, an unreadable
# directory; (Steward 12-03, round 3) a big-endian Mach-O (64- and 32-bit),
# an unreadable file (one FATAL line from each, never a traceback).
# Allowed: the Apple silicon app's universal k5-cli (exactly arm64 + x86_64),
# a symlink to a wrong-arch file outside.
#
# Needs a Mac with Xcode's clang (builds both archs; nothing is run).
# Run with: bash tests/packaging/mac-app-arch.sh
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0 fail=0
ok() { pass=$((pass + 1)); echo "  PASS: $1"; }
bad() { fail=$((fail + 1)); echo "  FAIL: $1"; [ -n "${2:-}" ] && printf '        %s\n' "$2"; }
command -v cc >/dev/null 2>&1 && command -v lipo >/dev/null 2>&1 || { echo "FAIL: needs cc and lipo (a Mac with Xcode)"; exit 1; }

work="$(mktemp -d -t k2-mac-app-arch)"
trap 'rm -rf "$work"' EXIT
printf 'int main(void){return 0;}\n' > "$work/p.c"
cc -arch arm64 -mmacosx-version-min=11.0 -o "$work/arm" "$work/p.c" || { echo "FAIL: cc arm64"; exit 1; }
cc -arch x86_64 -mmacosx-version-min=11.0 -o "$work/x64" "$work/p.c" || { echo "FAIL: cc x86_64"; exit 1; }
lipo -create -output "$work/fat" "$work/arm" "$work/x64" || { echo "FAIL: lipo"; exit 1; }
# A 32-bit Mach-O header (MH_MAGIC, i386): never built today, refused anyway.
printf '\xce\xfa\xed\xfe\x07\x00\x00\x00' > "$work/m32"
# A Java class file: 0xCAFEBABE then a class version (not a slice count).
printf '\xca\xfe\xba\xbe\x00\x00\x00\x34' > "$work/java"
# Big-endian Mach-O headers (MH_CIGAM_64 / MH_CIGAM, PowerPC order).
printf '\xfe\xed\xfa\xcf\x01\x00\x00\x12\x00\x00\x00\x00' > "$work/be64"
printf '\xfe\xed\xfa\xce\x00\x00\x00\x12\x00\x00\x00\x00' > "$work/be32"
# 0xCAFEBABE with 9 slices (above the old "0 < n <= 8" window that skipped
# a file as Java): the slice table is arm64 entries, 20 bytes each.
python3 -I -c 'import struct,sys; open(sys.argv[1],"wb").write(b"\xca\xfe\xba\xbe" + struct.pack(">I", 9) + b"".join(struct.pack(">IIIII", 0x0100000C, 0, 4096 * (i + 1), 16, 12) for i in range(9)))' "$work/fat9"
# The wrong subtypes: x86_64h (Haswell+ only) and arm64e.
cc -arch x86_64h -mmacosx-version-min=11.0 -o "$work/x64h" "$work/p.c" || { echo "FAIL: cc x86_64h"; exit 1; }
cc -arch arm64e -o "$work/arm64e" "$work/p.c" || { echo "FAIL: cc arm64e"; exit 1; }
lipo -create -fat64 -output "$work/fat64" "$work/arm" "$work/x64" || { echo "FAIL: lipo -fat64"; exit 1; }
lipo -create -output "$work/fat3" "$work/arm" "$work/x64" "$work/x64h" || { echo "FAIL: lipo three slices"; exit 1; }
lipo -create -output "$work/fat-e" "$work/arm64e" "$work/x64" || { echo "FAIL: lipo arm64e"; exit 1; }
lipo -create -output "$work/fat-h" "$work/arm" "$work/x64h" || { echo "FAIL: lipo x86_64h"; exit 1; }

mkapp() { # <dir> <main program> [<rel>=<file> ...]
    local d="$1" main="$2" kv
    shift 2
    rm -rf "$d"
    mkdir -p "$d/Contents/MacOS" "$d/Contents/Helpers/K5 Daemon.app/Contents/MacOS" "$d/Contents/Resources"
    cp "$main" "$d/Contents/MacOS/k2"
    cp "$main" "$d/Contents/MacOS/k5-cli"
    cp "$main" "$d/Contents/Helpers/K5 Daemon.app/Contents/MacOS/k2-daemon"
    printf 'not a program\n' > "$d/Contents/Resources/notes.txt"
    for kv in "$@"; do mkdir -p "$(dirname "$d/${kv%%=*}")"; cp "${kv#*=}" "$d/${kv%%=*}"; done
}

# verdict <app> <arch>: "ok" or "refused", from both checkers; they must agree.
verdict() {
    local a b
    if python3 -I "$ROOT/scripts/lib/mac-app-arch.py" "$1" "$2" > "$work/py.out" 2>&1; then a=ok; else a=refused; fi
    # The signer's refusal as the signer prints it (a Refused is a FATAL
    # line there, never an internal error).
    if python3 -I -c '
import sys; sys.path.insert(0, sys.argv[1]); import k2sign
try:
    p = k2sign.mach_o_arch_problems(sys.argv[2], sys.argv[3])
except k2sign.Refused as e:
    p = ["refused: %s" % e]
print("\n".join(p)); sys.exit(1 if p else 0)' \
        "$ROOT/scripts/k2sign" "$1" "$2" > "$work/sign.out" 2>&1; then b=ok; else b=refused; fi
    if [ "$a" != "$b" ]; then echo "disagree:$a/$b"; else echo "$a"; fi
}
expect() { # <label> <want ok|refused> <app> <arch> [text]
    local got
    got="$(verdict "$3" "$4")"
    if [ "$got" = "$2" ] && { [ -z "${5:-}" ] || { grep -qF -- "$5" "$work/py.out" && grep -qF -- "$5" "$work/sign.out"; }; } \
        && ! grep -q Traceback "$work/py.out" "$work/sign.out"; then
        ok "$1"
    else
        bad "$1" "got $got; mac-app-arch.py: $(cat "$work/py.out"); signer: $(cat "$work/sign.out")"
    fi
}

echo "The Intel app (x86_64):"
mkapp "$work/i/K5.app" "$work/x64"
expect "every program thin x86_64: passes" ok "$work/i/K5.app" x86_64
mkapp "$work/i2/K5.app" "$work/x64" "Contents/MacOS/k2-node=$work/arm"
expect "one arm64 program: refused" refused "$work/i2/K5.app" x86_64 "Contents/MacOS/k2-node: a arm64 Mach-O"
mkapp "$work/i3/K5.app" "$work/x64" "Contents/MacOS/k5-cli=$work/fat"
expect "a universal k5-cli: refused (no universal file in the Intel app)" refused "$work/i3/K5.app" x86_64 "Contents/MacOS/k5-cli: a universal file"
mkapp "$work/i4/K5.app" "$work/x64" "Contents/Helpers/K5 Daemon.app/Contents/MacOS/k2-ptyd=$work/arm"
expect "an arm64 program inside the nested daemon helper: refused" refused "$work/i4/K5.app" x86_64 "K5 Daemon.app/Contents/MacOS/k2-ptyd: a arm64 Mach-O"
mkapp "$work/i5/K5.app" "$work/x64" "Contents/MacOS/old=$work/m32"
expect "a 32-bit Mach-O: refused" refused "$work/i5/K5.app" x86_64 "a 32-bit Mach-O"
mkapp "$work/i6/K5.app" "$work/x64" "Contents/Resources/A.class=$work/java"
expect "a 0xCAFEBABE file with a class-version word (52 'slices'): refused (no app of ours ships Java)" refused "$work/i6/K5.app" x86_64 "Contents/Resources/A.class: a universal file (52 slices)"
mkapp "$work/i8/K5.app" "$work/x64" "Contents/Resources/x.bin=$work/fat9"
expect "a 9-slice universal file: refused" refused "$work/i8/K5.app" x86_64 "Contents/Resources/x.bin: a universal file (9 slices)"
mkapp "$work/i9/K5.app" "$work/x64" "Contents/MacOS/k2-node=$work/x64h"
expect "an x86_64h program (older Intel Macs can't run it): refused" refused "$work/i9/K5.app" x86_64 "Contents/MacOS/k2-node: a x86_64 subtype 8 Mach-O"
mkapp "$work/i10/K5.app" "$work/x64" "Contents/MacOS/k2-node=$work/fat64"
expect "a FAT_MAGIC_64 universal file: refused" refused "$work/i10/K5.app" x86_64 "Contents/MacOS/k2-node: a universal file (x86_64, arm64)"
mkapp "$work/i11/K5.app" "$work/x64"
mkdir -p "$work/i11/K5.app/Contents/Resources/locked"
cp "$work/arm" "$work/i11/K5.app/Contents/Resources/locked/hidden"
chmod 000 "$work/i11/K5.app/Contents/Resources/locked"
expect "an unreadable directory (it could hide a wrong-arch program): refused" refused "$work/i11/K5.app" x86_64 "cannot read"
chmod 755 "$work/i11/K5.app/Contents/Resources/locked"
mkapp "$work/i12/K5.app" "$work/x64" "Contents/Resources/locked-file=$work/arm"
chmod 000 "$work/i12/K5.app/Contents/Resources/locked-file"
expect "an unreadable file: refused with one line, no traceback" refused "$work/i12/K5.app" x86_64 "cannot read Contents/Resources/locked-file"
chmod 644 "$work/i12/K5.app/Contents/Resources/locked-file"
mkapp "$work/i13/K5.app" "$work/x64" "Contents/Resources/ppc=$work/be64"
expect "a big-endian 64-bit Mach-O: refused" refused "$work/i13/K5.app" x86_64 "Contents/Resources/ppc: a big-endian Mach-O"
mkapp "$work/i14/K5.app" "$work/x64" "Contents/Resources/ppc=$work/be32"
expect "a big-endian 32-bit Mach-O: refused" refused "$work/i14/K5.app" x86_64 "Contents/Resources/ppc: a big-endian Mach-O"
mkapp "$work/i7/K5.app" "$work/x64"
ln -s "$work/arm" "$work/i7/K5.app/Contents/MacOS/link-out"
expect "a symlink is not followed: passes" ok "$work/i7/K5.app" x86_64

echo "The Apple silicon app (arm64):"
mkapp "$work/a-thin/K5.app" "$work/arm"
expect "every program thin arm64 including k5-cli (R1 A-V1): passes" ok "$work/a-thin/K5.app" arm64
mkapp "$work/a/K5.app" "$work/arm" "Contents/MacOS/k5-cli=$work/fat"
expect "thin arm64 + the universal k5-cli (as since 0.46.15): passes" ok "$work/a/K5.app" arm64
mkapp "$work/a2/K5.app" "$work/arm" "Contents/MacOS/k2-menubar=$work/fat"
expect "a universal file other than k5-cli: refused" refused "$work/a2/K5.app" arm64 "Contents/MacOS/k2-menubar: a universal file"
mkapp "$work/a3/K5.app" "$work/arm" "Contents/MacOS/frpc=$work/x64"
expect "an x86_64 program: refused" refused "$work/a3/K5.app" arm64 "Contents/MacOS/frpc: a x86_64 Mach-O"
mkapp "$work/a4/K5.app" "$work/arm"
expect "the Intel app's rule on the Apple silicon app: refused" refused "$work/a4/K5.app" x86_64 "a arm64 Mach-O"
mkapp "$work/a5/K5.app" "$work/arm" "Contents/MacOS/k2-menubar=$work/arm64e"
expect "an arm64e program: refused" refused "$work/a5/K5.app" arm64 "Contents/MacOS/k2-menubar: a arm64 subtype 2 Mach-O"
mkapp "$work/a6/K5.app" "$work/arm" "Contents/MacOS/k5-cli=$work/fat3"
expect "a k5-cli with a third slice (x86_64h): refused" refused "$work/a6/K5.app" arm64 "Contents/MacOS/k5-cli: a universal file"
mkapp "$work/a7/K5.app" "$work/arm" "Contents/MacOS/k5-cli=$work/fat-e"
expect "a k5-cli of arm64e + x86_64: refused" refused "$work/a7/K5.app" arm64 "Contents/MacOS/k5-cli: a universal file"
mkapp "$work/a8/K5.app" "$work/arm" "Contents/MacOS/k5-cli=$work/fat-h"
expect "a k5-cli of arm64 + x86_64h: refused" refused "$work/a8/K5.app" arm64 "Contents/MacOS/k5-cli: a universal file"
mkapp "$work/a9/K5.app" "$work/arm" "Contents/MacOS/k5-cli=$work/fat64"
expect "a k5-cli in the FAT_MAGIC_64 form (shipped k5-cli is the 32-bit fat header): refused" refused "$work/a9/K5.app" arm64 "Contents/MacOS/k5-cli: a universal file"
mkapp "$work/a10/K5.app" "$work/arm" "Contents/MacOS/k5-cli=$work/fat9"
expect "a 9-slice k5-cli: refused" refused "$work/a10/K5.app" arm64 "Contents/MacOS/k5-cli: a universal file (9 slices)"

echo "No program at all:"
mkdir -p "$work/e/K5.app/Contents/Resources" && printf 'x\n' > "$work/e/K5.app/Contents/Resources/x"
expect "an app with no Mach-O: refused" refused "$work/e/K5.app" x86_64 "no Mach-O at all"

echo "The Intel app's k5 command program (check-k5-cli.py macos-x86_64):"
printf 'K2_CLI_VERSION="1.2.3"\n' > "$work/k2-script"
printf '#include <stdio.h>\nstatic const char m[] = "K5_CLI_VERSION=1.2.3";\nint main(void){puts(m);return 0;}\n' > "$work/cli.c"
cc -arch x86_64 -mmacosx-version-min=11.0 -o "$work/cli-x64" "$work/cli.c" && cc -arch arm64 -o "$work/cli-arm" "$work/cli.c" \
    && lipo -create -output "$work/cli-fat" "$work/cli-arm" "$work/cli-x64" || { echo "FAIL: building the k5-cli stand-ins"; exit 1; }
k5c() { python3 -I "$ROOT/scripts/lib/check-k5-cli.py" "$1" "$work/k2-script" "$2" > "$work/k5c.out" 2>&1; }
if k5c "$work/cli-x64" macos-x86_64; then ok "thin x86_64 with this version's mark: passes"; else bad "thin x86_64" "$(cat "$work/k5c.out")"; fi
if ! k5c "$work/cli-fat" macos-x86_64 && grep -q "not a thin x86_64 Mach-O" "$work/k5c.out"; then ok "the universal file: refused for the Intel app"; else bad "universal for Intel" "$(cat "$work/k5c.out")"; fi
if ! k5c "$work/cli-arm" macos-x86_64 && grep -q "not a thin x86_64 Mach-O" "$work/k5c.out"; then ok "an arm64 file: refused for the Intel app"; else bad "arm64 for Intel" "$(cat "$work/k5c.out")"; fi
if k5c "$work/cli-fat" macos; then ok "legacy universal check (macos) still passes"; else bad "macos universal" "$(cat "$work/k5c.out")"; fi
if k5c "$work/cli-arm" macos-arm64; then ok "thin arm64 with this version's mark: passes (macos-arm64)"; else bad "thin arm64" "$(cat "$work/k5c.out")"; fi
if ! k5c "$work/cli-fat" macos-arm64 && grep -q "not a thin arm64 Mach-O" "$work/k5c.out"; then ok "universal file: refused for macos-arm64"; else bad "universal for arm64" "$(cat "$work/k5c.out")"; fi
if ! k5c "$work/cli-x64" macos-arm64 && grep -q "not a thin arm64 Mach-O" "$work/k5c.out"; then ok "an x86_64 file: refused for macos-arm64"; else bad "x86_64 for arm64" "$(cat "$work/k5c.out")"; fi
printf 'K2_CLI_VERSION="1.2.4"\n' > "$work/k2-script"
if ! k5c "$work/cli-x64" macos-x86_64 && grep -q "carries version 1.2.3, the script 1.2.4" "$work/k5c.out"; then ok "another version's mark: refused"; else bad "version mark" "$(cat "$work/k5c.out")"; fi
if ! k5c "$work/cli-arm" macos-arm64 && grep -q "carries version 1.2.3, the script 1.2.4" "$work/k5c.out"; then ok "another version's mark (arm64): refused"; else bad "version mark arm64" "$(cat "$work/k5c.out")"; fi

echo ""
echo "mac-app-arch: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
