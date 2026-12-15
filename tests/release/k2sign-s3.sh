#!/usr/bin/env bash
# k2sign-s3.sh — prd-signing-user-v1 S3 acceptance: the per-file checks the
# signer runs itself, in test mode (macOS, throwaway keys, a fake GitHub API
# on 127.0.0.1, a gh stub standing in for Sigstore's crypto, ad hoc-signed
# Mac fixtures). No K2SIGN_TEST_EVIDENCE here: every signature below passed
# the real evidence code.
#   bash tests/release/k2sign-s3.sh
source "$(dirname "$0")/k2sign_fixture.sh"
ready
command -v cc >/dev/null && command -v codesign >/dev/null || { echo "FAIL: cc and codesign needed (Command Line Tools)" >&2; exit 1; }
V=0.46.20
REPOP="/repos/$POLICY_REPO"
T="$(printf 'c%.0s' $(seq 40))"
IDENT="https://github.com/Alakazam-211/K2/.github/workflows/daemon-binaries.yml@refs/tags/v$V"
# The repo's new name (policy repo_names): GitHub attests under it after the move.
IDENT_NEW="https://github.com/AlakazamLabs/K5/.github/workflows/daemon-binaries.yml@refs/tags/v$V"
ASSETS=(K2.app.tar.gz k2-daemon-linux-aarch64 k2-daemon-linux-x86_64 k2-daemon-macos-aarch64 k5-cli-linux-aarch64 k5-cli-linux-x86_64)

open_session() { # <version> <base> [--windows] assets…
    local v="$1" b="$2"; shift 2
    "$K" challenge "$v" "$b" "$@" > "$tmp/c.json" 2>"$tmp/c.err" || { fail "challenge $v" "$(cat "$tmp/c.err")"; return 1; }
    approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/c.der"
    "$K" approve "$(nonce_of "$tmp/c.json")" < "$tmp/c.der" >/dev/null 2>"$tmp/c.err" || fail "approve $v" "$(cat "$tmp/c.err")"
}
release_routes() { # <version> <base> <tag commit> [changed files…]: GitHub as after Step 8.9
    local v="$1" b="$2" t="$3"; shift 3
    local files='[{"filename": "package.json"}, {"filename": "Cargo.lock"}]'
    if [ $# -gt 0 ]; then files="$(python3 -I -c 'import json,sys; print(json.dumps([{"filename": f} for f in sys.argv[1:]]))' "$@")"; fi
    route "$REPOP/git/ref/tags/v$v" "{\"object\": {\"type\": \"commit\", \"sha\": \"$t\"}}"
    route "$REPOP/commits/$t" "{\"sha\": \"$t\", \"parents\": [{\"sha\": \"$b\"}]}"
    route "$REPOP/compare/$b...$t" "{\"status\": \"ahead\", \"ahead_by\": 1, \"files\": $files}"
    route "$REPOP/compare/$b...main" '{"status": "ahead"}'
}
attest() { # <file> <identity> <ref> <commit>: an attestation gh would show for these bytes
    python3 -I - "$FIX/attest" "$@" <<'PY'
import hashlib, json, os, sys
d, f, ident, ref, commit = sys.argv[1:6]
sha = hashlib.sha256(open(f, "rb").read()).hexdigest()
json.dump([{"verificationResult": {
    "statement": {"subject": [{"name": os.path.basename(f), "digest": {"sha256": sha}}]},
    "signature": {"certificate": {"subjectAlternativeName": ident, "sourceRepositoryRef": ref,
                                  "sourceRepositoryDigest": commit}}}}], open(os.path.join(d, sha + ".json"), "w"))
PY
}
mkk5() { # <out> <arch> <mark version>... : the k5 command's program as build.rs marks it
    python3 -I - "$@" <<'PY'
import os, struct, sys
out, arch, marks = sys.argv[1], sys.argv[2], sys.argv[3:]
h = bytearray(64)
h[0:4] = b"\x7fELF"; h[4] = 2; h[5] = 1; h[6] = 1
struct.pack_into("<H", h, 18, {"x86_64": 62, "aarch64": 183}[arch])
open(out, "wb").write(bytes(h) + os.urandom(2048) + b"".join(b"K5_CLI_VERSION=%s\0" % m.encode() for m in marks))
PY
}
mkdaemon() { # <out> <arch> <version> [two-markers|no-ptyd]
    python3 -I - "$@" <<'PY'
import hashlib, os, struct, sys
out, arch, version, flags = sys.argv[1], sys.argv[2], sys.argv[3], set(sys.argv[4:])
mach = {"x86_64": 62, "aarch64": 183}[arch]
def elf(machine, size):
    h = bytearray(64)
    h[0:4] = b"\x7fELF"; h[4] = 2; h[5] = 1; h[6] = 1
    struct.pack_into("<H", h, 18, machine)
    struct.pack_into("<Q", h, 0x28, size - 2 * 64)
    struct.pack_into("<HH", h, 0x3A, 64, 2)
    return bytes(h) + os.urandom(size - 64)
ptyd = elf(mach, 8192)
body = elf(mach, 4096)
if "no-ptyd" not in flags:
    body += ptyd + hashlib.sha256(ptyd).hexdigest().encode()
marker = ("K2_DAEMON_BUILD v=%s os=linux arch=%s;" % (version, arch)).encode()
body += b"\0" + marker
if "two-markers" in flags:
    body += b"\0" + marker
open(out, "wb").write(body)
PY
}
sign() { "$K" sign "$@" < "$SIGN_IN" > "$tmp/sig.out" 2> "$tmp/sig.err"; }
# signs <name> <file> <slot> <asset> <version>: must sign, and verify with the pinned key.
signs() {
    local name="$1" f="$2" slot="$3" asset="$4" v="$5" pub="$U2_LINE"
    [ "$slot" = u1 ] && pub="$U1_LINE"
    if SIGN_IN="$f" sign "$slot" "$asset" "$v" raw && "$MINISIGN" -V -P "$pub" -m "$f" -x "$tmp/sig.out" -q; then
        pass "$name"
    else
        fail "$name" "$(cat "$tmp/sig.err")"
    fi
}
# refuses <name> <file> <slot> <asset> <version> <text>
refuses() {
    local name="$1" f="$2" rc=0
    SIGN_IN="$f" sign "$3" "$4" "$5" raw || rc=$?
    if [ "$rc" = 3 ] && grep -qF -- "$6" "$tmp/sig.err" && [ ! -s "$tmp/sig.out" ]; then pass "$name"; else fail "$name" "rc=$rc $(cat "$tmp/sig.err")"; fi
}

echo "== Linux daemons: GitHub's tag, the base, main, the bytes, the attestation =="
open_session "$V" "$B1" "${ASSETS[@]}"
mkdaemon "$tmp/lx" x86_64 "$V"; mkdaemon "$tmp/la" aarch64 "$V"
refuses "no tag on GitHub yet" "$tmp/lx" u2 k2-daemon-linux-x86_64 "$V" "no tag v$V on GitHub yet"
release_routes "$V" "$B1" "$T"
refuses "S3-1 no attestation for the bytes" "$tmp/lx" u2 k2-daemon-linux-x86_64 "$V" "no build attestation for $(shasum -a 256 "$tmp/lx" | awk '{print $1}')"
attest "$tmp/lx" "https://github.com/Alakazam-211/K2/.github/workflows/daemon-binaries.yml@refs/heads/main" refs/heads/main "$T"
refuses "S3-2 an attestation from main, not the tag" "$tmp/lx" u2 k2-daemon-linux-x86_64 "$V" "attestation identity is https://github.com/Alakazam-211/K2/.github/workflows/daemon-binaries.yml@refs/heads/main"
attest "$tmp/lx" "$IDENT" "refs/tags/v$V" "$B2"
refuses "an attestation at another commit" "$tmp/lx" u2 k2-daemon-linux-x86_64 "$V" "attestation source is refs/tags/v$V@$B2"
attest "$tmp/lx" "https://github.com/AlakazamLabs/K2/.github/workflows/daemon-binaries.yml@refs/tags/v$V" "refs/tags/v$V" "$T"
refuses "an attestation from a repo with a third name (AlakazamLabs/K2)" "$tmp/lx" u2 k2-daemon-linux-x86_64 "$V" \
    "attestation identity is https://github.com/AlakazamLabs/K2/.github/workflows/daemon-binaries.yml@refs/tags/v$V, want $IDENT_NEW or $IDENT"
attest "$tmp/lx" "https://github.com/Alakazam-211/K5/.github/workflows/daemon-binaries.yml@refs/tags/v$V" "refs/tags/v$V" "$T"
refuses "an attestation from a repo with a third name (Alakazam-211/K5)" "$tmp/lx" u2 k2-daemon-linux-x86_64 "$V" "attestation identity is https://github.com/Alakazam-211/K5/"
attest "$tmp/lx" "$IDENT" "refs/tags/v$V" "$T"
attest "$tmp/la" "$IDENT_NEW" "refs/tags/v$V" "$T"
: > "$FIX/gh.log"
signs "a Linux daemon with all its evidence signs (u2)" "$tmp/lx" u2 k2-daemon-linux-x86_64 "$V"
grep -qF -- "--cert-identity $IDENT --source-ref refs/tags/v$V --source-digest $T" "$FIX/gh.log" \
    && pass "gh ran the strict check: exact identity, tag ref and tag commit" || fail "strict gh call" "$(cat "$FIX/gh.log")"
signs "…and u1 (the bridge)" "$tmp/lx" u1 k2-daemon-linux-x86_64 "$V"
: > "$FIX/gh.log"
signs "aarch64 too, attested under the repo's new name (AlakazamLabs/K5)" "$tmp/la" u2 k2-daemon-linux-aarch64 "$V"
grep -qF -- "-R AlakazamLabs/K5 --format json --cert-identity $IDENT_NEW --source-ref refs/tags/v$V --source-digest $T" "$FIX/gh.log" \
    && pass "gh's strict check ran under the new name, with the new name's exact identity" || fail "strict gh call, new name" "$(cat "$FIX/gh.log")"

echo "== k5-cli: the daemon's key (U2 only), evidence and attestation, its own byte checks =="
mkk5 "$tmp/kx" x86_64 "$V" "$V"; mkk5 "$tmp/ka" aarch64 "$V"
refuses "a k5-cli with no attestation of its own bytes" "$tmp/kx" u2 k5-cli-linux-x86_64 "$V" "no build attestation for $(shasum -a 256 "$tmp/kx" | awk '{print $1}')"
attest "$tmp/kx" "$IDENT" "refs/tags/v$V" "$T"; attest "$tmp/ka" "$IDENT" "refs/tags/v$V" "$T"
refuses "U1 never signs k5-cli (the policy's assets.u1 doesn't list it)" "$tmp/kx" u1 k5-cli-linux-x86_64 "$V" "asset k5-cli-linux-x86_64 is not signable"
# The byte checks, before the good ones sign (one sha per asset after that).
mkk5 "$tmp/k-arch" aarch64 "$V"; attest "$tmp/k-arch" "$IDENT" "refs/tags/v$V" "$T"
refuses "an aarch64 k5-cli offered as x86_64" "$tmp/k-arch" u2 k5-cli-linux-x86_64 "$V" "k5-cli-linux-x86_64: ELF machine 183, expected 62 (x86_64)"
mkk5 "$tmp/k-old" aarch64 0.46.19; attest "$tmp/k-old" "$IDENT" "refs/tags/v$V" "$T"
refuses "a k5-cli built for another version" "$tmp/k-old" u2 k5-cli-linux-aarch64 "$V" "carries version 0.46.19, release is v$V"
mkk5 "$tmp/k-mixed" aarch64 "$V" 0.46.19; attest "$tmp/k-mixed" "$IDENT" "refs/tags/v$V" "$T"
refuses "a k5-cli with one stale mark among good ones" "$tmp/k-mixed" u2 k5-cli-linux-aarch64 "$V" "carries version 0.46.19, $V, release is v$V"
mkk5 "$tmp/k-none" aarch64; attest "$tmp/k-none" "$IDENT" "refs/tags/v$V" "$T"
refuses "a k5-cli with no version mark" "$tmp/k-none" u2 k5-cli-linux-aarch64 "$V" "carries no K5_CLI_VERSION mark"
mkdaemon "$tmp/la-as-k5" aarch64 "$V"; attest "$tmp/la-as-k5" "$IDENT" "refs/tags/v$V" "$T"
refuses "a daemon's bytes offered as k5-cli" "$tmp/la-as-k5" u2 k5-cli-linux-aarch64 "$V" "k5-cli-linux-aarch64: carries no K5_CLI_VERSION mark"
signs "k5-cli-linux-x86_64 with all its evidence signs (u2)" "$tmp/kx" u2 k5-cli-linux-x86_64 "$V"
signs "k5-cli-linux-aarch64 too" "$tmp/ka" u2 k5-cli-linux-aarch64 "$V"
grep -q "^$REPOP/compare/$B1...main$" "$FIX/api.log" && pass "the signer asked GitHub itself whether the base is on main" || fail "main check call"
mkdaemon "$tmp/lx-arch" aarch64 "$V"; attest "$tmp/lx-arch" "$IDENT" "refs/tags/v$V" "$T"
V2=0.46.21; open_session "$V2" "$B1" "${ASSETS[@]}"; T2="$(printf 'd%.0s' $(seq 40))"
release_routes "$V2" "$B1" "$T2"
IDENT2="https://github.com/Alakazam-211/K2/.github/workflows/daemon-binaries.yml@refs/tags/v$V2"
mkdaemon "$tmp/w-arch" aarch64 "$V2"; attest "$tmp/w-arch" "$IDENT2" "refs/tags/v$V2" "$T2"
refuses "an aarch64 build offered as x86_64 (check-daemon-asset.py, pinned copy)" "$tmp/w-arch" u2 k2-daemon-linux-x86_64 "$V2" "k2-daemon-linux-x86_64:"
mkdaemon "$tmp/w-two" x86_64 "$V2" two-markers; attest "$tmp/w-two" "$IDENT2" "refs/tags/v$V2" "$T2"
refuses "two build markers" "$tmp/w-two" u2 k2-daemon-linux-x86_64 "$V2" "marker"
mkdaemon "$tmp/w-old" x86_64 0.46.19; attest "$tmp/w-old" "$IDENT2" "refs/tags/v$V2" "$T2"
refuses "an older build's bytes under the new tag" "$tmp/w-old" u2 k2-daemon-linux-x86_64 "$V2" "built as v0.46.19, release is v$V2"
route "$REPOP/commits/$T2" "{\"sha\": \"$T2\", \"parents\": [{\"sha\": \"$B2\"}]}"
mkdaemon "$tmp/g2" x86_64 "$V2"; attest "$tmp/g2" "$IDENT2" "refs/tags/v$V2" "$T2"
refuses "S3-3 the tag commit's parent is not the approved base" "$tmp/g2" u2 k2-daemon-linux-x86_64 "$V2" "release commit is not base+bump"
release_routes "$V2" "$B1" "$T2" package.json crates/k2-core/src/lib.rs
refuses "S3-4 the release commit touches a non-release file" "$tmp/g2" u2 k2-daemon-linux-x86_64 "$V2" "release commit changes non-release files: crates/k2-core/src/lib.rs"
release_routes "$V2" "$B1" "$T2"
route "$REPOP/compare/$B1...main" '{"status": "diverged"}'
refuses "S3-5 the base is not on GitHub main" "$tmp/g2" u2 k2-daemon-linux-x86_64 "$V2" "base commit is not on GitHub main"
route "$REPOP/compare/$B1...main" '{"status": "identical"}'
signs "base = main's tip (identical) is fine" "$tmp/g2" u2 k2-daemon-linux-x86_64 "$V2"
grep -q $'\tREFUSED-EVIDENCE\tu2\tk2-daemon-linux-x86_64\t' "$AUDIT/$V2/signatures.tsv" && pass "evidence refusals are in the signer's audit log" || fail "evidence audit"
# The tag commit IS the base (no bump commit): allowed.
V3=0.46.22; open_session "$V3" "$B1" "${ASSETS[@]}"
route "$REPOP/git/ref/tags/v$V3" "{\"object\": {\"type\": \"tag\", \"sha\": \"$(printf 'e%.0s' $(seq 40))\"}}"
route "$REPOP/git/tags/$(printf 'e%.0s' $(seq 40))" "{\"object\": {\"type\": \"commit\", \"sha\": \"$B1\"}}"
route "$REPOP/commits/$B1" '{"parents": [{"sha": "0000000000000000000000000000000000000000"}]}'
mkdaemon "$tmp/g3" x86_64 "$V3"; attest "$tmp/g3" "https://github.com/Alakazam-211/K2/.github/workflows/daemon-binaries.yml@refs/tags/v$V3" "refs/tags/v$V3" "$B1"
signs "an annotated tag on the base commit itself" "$tmp/g3" u2 k2-daemon-linux-x86_64 "$V3"
# The token: a wrong one is refused by GitHub, so nothing signs.
mv "$FIX/token" "$FIX/token.bak"; printf 'other\n' > "$FIX/token"
mkdaemon "$tmp/g4" aarch64 "$V3"; attest "$tmp/g4" "https://github.com/Alakazam-211/K2/.github/workflows/daemon-binaries.yml@refs/tags/v$V3" "refs/tags/v$V3" "$B1"
refuses "GitHub refusing the signer's token stops the signature" "$tmp/g4" u2 k2-daemon-linux-aarch64 "$V3" "returned error: 401"
mv "$FIX/token.bak" "$FIX/token"

echo "== the macOS daemon: arm64, one marker for this version, one k2-ptyd and one k2-export signed by the team =="
printf 'int main(void){return 0;}\n' > "$tmp/p.c"
printf 'int main(void){return 1;}\n' > "$tmp/p2.c"
cc -arch arm64 -o "$tmp/ptyd" "$tmp/p.c"
codesign -f -s - -i dev.k2.app.ptyd "$tmp/ptyd" 2>/dev/null
# build.rs embeds k2-export beside k2-ptyd (K2_REQUIRE_EXPORT_EMBED=1 in the
# release's Step 8.5 build), each with its sha256.
cc -arch arm64 -o "$tmp/export" "$tmp/p.c"
codesign -f -s - -i dev.k2.app.export "$tmp/export" 2>/dev/null
cc -arch arm64 -o "$tmp/outer" "$tmp/p.c"
mkmac() { # <out> <marker version|none> [testbuild] [-- <embedded file>...] (default: k2-ptyd, then k2-export)
    local a=("$@")
    case " $* " in *" -- "*) ;; *) a+=(-- "$tmp/ptyd" "$tmp/export") ;; esac
    python3 -I - "$tmp/outer" "${a[@]}" <<'PY'
import hashlib, sys
args = sys.argv[1:]
cut = args.index("--")
outer, out, mv = args[:3]
flags, embeds = args[3:cut], args[cut + 1:]
b = open(outer, "rb").read()
for path in embeds:
    p = open(path, "rb").read()
    b += b"\0" * (16 - len(b) % 16) + p + hashlib.sha256(p).hexdigest().encode()
if mv != "none":
    b += b"\0K2_DAEMON_BUILD v=%s os=macos arch=aarch64;" % mv.encode()
if "testbuild" in flags:
    b += b"\0K2_DAEMON_TEST_BUILD_ENABLED\0"
open(out, "wb").write(b)
PY
}
mkmac "$tmp/md" "$V"
refuses "an ad hoc k2-ptyd inside: not our team (the real anchor)" "$tmp/md" u2 k2-daemon-macos-aarch64 "$V" "is not signed by team 36B8R93HXV"
export K2SIGN_TEST_ANCHOR='always'
signs "the macOS daemon with its evidence: k2-ptyd + k2-export (test anchor for the ad hoc ones)" "$tmp/md" u2 k2-daemon-macos-aarch64 "$V"
mkmac "$tmp/md-none" none; refuses "no build marker" "$tmp/md-none" u2 k2-daemon-macos-aarch64 "$V3" "must carry exactly one build marker"
mkmac "$tmp/md-old" 0.46.19; refuses "a marker for another version" "$tmp/md-old" u2 k2-daemon-macos-aarch64 "$V3" "found 0.46.19/macos/aarch64"
mkmac "$tmp/md-np" "$V3" --; refuses "nothing embedded" "$tmp/md-np" u2 k2-daemon-macos-aarch64 "$V3" "embeds no k2-ptyd"
mkmac "$tmp/md-tb" "$V3" testbuild; refuses "a test build (k2-core test-util)" "$tmp/md-tb" u2 k2-daemon-macos-aarch64 "$V3" "carries K2_DAEMON_TEST_BUILD_ENABLED (a test build)"
cp "$tmp/lx" "$tmp/elf-as-mac"; refuses "an ELF offered as the macOS daemon" "$tmp/elf-as-mac" u2 k2-daemon-macos-aarch64 "$V3" "is not an arm64 Mach-O"
# 0.47.0 Step 8.5: the real daemon embeds k2-ptyd AND k2-export (each signed,
# each with its sha256); the two are told apart by identifier, not by order.
mkmac "$tmp/md-noexp" "$V3" -- "$tmp/ptyd"
refuses "k2-ptyd without k2-export" "$tmp/md-noexp" u2 k2-daemon-macos-aarch64 "$V3" "k2-daemon-macos-aarch64 embeds no k2-export (with its sha256)"
mkmac "$tmp/md-onlyexp" "$V3" -- "$tmp/export"
refuses "k2-export without k2-ptyd" "$tmp/md-onlyexp" u2 k2-daemon-macos-aarch64 "$V3" "k2-daemon-macos-aarch64 embeds no k2-ptyd (with its sha256)"
cc -arch arm64 -o "$tmp/ptyd2" "$tmp/p2.c"; codesign -f -s - -i dev.k2.app.ptyd "$tmp/ptyd2" 2>/dev/null
mkmac "$tmp/md-2p" "$V3" -- "$tmp/ptyd" "$tmp/ptyd2"
refuses "two k2-ptyd (no k2-export)" "$tmp/md-2p" u2 k2-daemon-macos-aarch64 "$V3" "k2-daemon-macos-aarch64 embeds 2 k2-ptyd (arm64, arm64); a daemon embeds exactly one k2-ptyd"
cc -arch arm64 -o "$tmp/export2" "$tmp/p2.c"; codesign -f -s - -i dev.k2.app.export "$tmp/export2" 2>/dev/null
mkmac "$tmp/md-2e" "$V3" -- "$tmp/export" "$tmp/export2"
refuses "two k2-export (no k2-ptyd)" "$tmp/md-2e" u2 k2-daemon-macos-aarch64 "$V3" "k2-daemon-macos-aarch64 embeds 2 k2-export (arm64, arm64); a daemon embeds exactly one k2-export"
cc -arch arm64 -o "$tmp/extra" "$tmp/p.c"; codesign -f -s - -i dev.k2.app.deckrender "$tmp/extra" 2>/dev/null
mkmac "$tmp/md-3" "$V3" -- "$tmp/ptyd" "$tmp/export" "$tmp/extra"
refuses "k2-ptyd + k2-export + a third signed executable" "$tmp/md-3" u2 k2-daemon-macos-aarch64 "$V3" "k2-daemon-macos-aarch64 embeds 3 signed executables with their sha256 (arm64, arm64, arm64); a daemon embeds exactly one k2-ptyd and one k2-export"
mkmac "$tmp/md-2p1e" "$V3" -- "$tmp/ptyd" "$tmp/ptyd2" "$tmp/export"
refuses "two k2-ptyd + a k2-export" "$tmp/md-2p1e" u2 k2-daemon-macos-aarch64 "$V3" "k2-daemon-macos-aarch64 embeds 3 signed executables with their sha256"
mkmac "$tmp/md-px" "$V3" -- "$tmp/ptyd" "$tmp/extra"
refuses "k2-ptyd + an executable of neither identifier (in k2-export's place)" "$tmp/md-px" u2 k2-daemon-macos-aarch64 "$V3" "the k2-export inside k2-daemon-macos-aarch64 is not signed by team 36B8R93HXV as dev.k2.app.export"
cc -arch arm64 -o "$tmp/export-k5" "$tmp/p.c"; codesign -f -s - -i dev.k5.app.export "$tmp/export-k5" 2>/dev/null
mkmac "$tmp/md-exid" "$V3" -- "$tmp/ptyd" "$tmp/export-k5"
refuses "a K2 daemon whose k2-export is dev.k5.app.export (the wrong app's id)" "$tmp/md-exid" u2 k2-daemon-macos-aarch64 "$V3" "the k2-export inside k2-daemon-macos-aarch64 is not signed by team 36B8R93HXV as dev.k2.app.export"
cc -arch x86_64 -mmacosx-version-min=11.0 -o "$tmp/export-x64" "$tmp/p.c"; codesign -f -s - -i dev.k2.app.export "$tmp/export-x64" 2>/dev/null
mkmac "$tmp/md-exarch" "$V3" -- "$tmp/ptyd" "$tmp/export-x64"
refuses "an x86_64 k2-export in the Apple silicon daemon" "$tmp/md-exarch" u2 k2-daemon-macos-aarch64 "$V3" "the k2-export inside k2-daemon-macos-aarch64 is a x86_64 Mach-O, not arm64"
cc -arch arm64e -o "$tmp/export-e" "$tmp/p.c"; codesign -f -s - -i dev.k2.app.export "$tmp/export-e" 2>/dev/null
mkmac "$tmp/md-exsub" "$V3" -- "$tmp/ptyd" "$tmp/export-e"
refuses "an arm64e k2-export in the Apple silicon daemon" "$tmp/md-exsub" u2 k2-daemon-macos-aarch64 "$V3" "the k2-export inside k2-daemon-macos-aarch64 is a arm64 subtype 2 Mach-O, not arm64"
# Last in this session: once signed, the asset's bytes are fixed (REFUSED-SWAP).
mkmac "$tmp/md-rev" "$V3" -- "$tmp/export" "$tmp/ptyd"
signs "k2-export before k2-ptyd in the file: told apart by identifier" "$tmp/md-rev" u2 k2-daemon-macos-aarch64 "$V3"

echo "== K2.app.tar.gz: team, notarized, version, nested helpers (k2-ptyd, K2 Screen) =="
# A get-task-allow entitlement K2 Screen must never carry.
printf '<?xml version="1.0" encoding="UTF-8"?>\n<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">\n<plist version="1.0"><dict><key>com.apple.security.get-task-allow</key><true/></dict></plist>\n' > "$tmp/gta.plist"
mkapp() { # <out tgz> <version> [no-ptyd|no-screen|screen-id|screen-noruntime|screen-gta|screen-plist]
    local d="$tmp/appsrc" a f="${3:-}" s sid="dev.k2.app.screen" sopts=(-o runtime) splist="dev.k2.app.screen"
    rm -rf "$d"; a="$d/K2.app"; s="$a/Contents/Helpers/K2 Screen.app"
    mkdir -p "$a/Contents/MacOS" "$a/Contents/Helpers/K2 Daemon.app/Contents/MacOS"
    cp "$tmp/outer" "$a/Contents/MacOS/k2"
    cp "$tmp/outer" "$a/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-daemon"
    [ "$f" = no-ptyd ] || cp "$tmp/ptyd" "$a/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-ptyd"
    printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>dev.k2.app.daemon</string><key>CFBundleExecutable</key><string>k2-daemon</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>\n' \
        > "$a/Contents/Helpers/K2 Daemon.app/Contents/Info.plist"
    printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>dev.k2.app</string><key>CFBundleExecutable</key><string>k2</string><key>CFBundlePackageType</key><string>APPL</string><key>CFBundleShortVersionString</key><string>%s</string></dict></plist>\n' "$2" \
        > "$a/Contents/Info.plist"
    [ "$f" = no-ptyd ] || codesign -f -s - -i dev.k2.app.ptyd "$a/Contents/Helpers/K2 Daemon.app/Contents/MacOS/k2-ptyd" 2>/dev/null
    codesign -f -s - "$a/Contents/Helpers/K2 Daemon.app" 2>/dev/null
    # K2 Screen.app, signed inside-out like release.sh: the bundle (whose
    # signature lives in k2-deskd) before the outer app.
    if [ "$f" != no-screen ]; then
        case "$f" in
            screen-id) sid="dev.k2.app.other" ;;
            screen-noruntime) sopts=() ;;
            screen-gta) sopts=(-o runtime --entitlements "$tmp/gta.plist") ;;
            screen-plist) splist="dev.k2.app.wrong" ;;
        esac
        mkdir -p "$s/Contents/MacOS"
        cp "$tmp/outer" "$s/Contents/MacOS/k2-deskd"
        printf '<?xml version="1.0" encoding="UTF-8"?>\n<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>%s</string><key>CFBundleExecutable</key><string>k2-deskd</string><key>CFBundlePackageType</key><string>APPL</string><key>LSUIElement</key><true/></dict></plist>\n' "$splist" \
            > "$s/Contents/Info.plist"
        codesign -f -s - -i "$sid" ${sopts[@]+"${sopts[@]}"} "$s" 2>/dev/null
    fi
    codesign -f -s - "$a" 2>/dev/null
    COPYFILE_DISABLE=1 tar -czf "$1" -C "$d" K2.app
}
V4=0.46.23; open_session "$V4" "$B1" "${ASSETS[@]}"
mkapp "$tmp/app.tgz" "$V4"
unset K2SIGN_TEST_ANCHOR
refuses "S3-6 an ad hoc K2.app: not our team" "$tmp/app.tgz" u2 K2.app.tar.gz "$V4" "K2.app is not signed by team 36B8R93HXV"
export K2SIGN_TEST_ANCHOR='always'
refuses "S3-6 not stapled / notarized" "$tmp/app.tgz" u2 K2.app.tar.gz "$V4" "K2.app is not notarized"
export K2SIGN_TEST_NOTARIZED=1
V5=0.46.24; open_session "$V5" "$B1" "${ASSETS[@]}"
refuses "S3-6 a $V4 app in a $V5 session" "$tmp/app.tgz" u2 K2.app.tar.gz "$V5" "K2.app is $V4, session is $V5"
mkapp "$tmp/app-np.tgz" "$V5" no-ptyd
refuses "no k2-ptyd in the daemon helper" "$tmp/app-np.tgz" u2 K2.app.tar.gz "$V5" "K2.app has no k2-ptyd"
mkapp "$tmp/app-ns.tgz" "$V5" no-screen
refuses "no K2 Screen.app (remote desktop helper)" "$tmp/app-ns.tgz" u2 K2.app.tar.gz "$V5" "K2.app has no K2 Screen.app with k2-deskd"
mkapp "$tmp/app-sp.tgz" "$V5" screen-plist
refuses "K2 Screen.app's Info.plist names another bundle" "$tmp/app-sp.tgz" u2 K2.app.tar.gz "$V5" "K2 Screen.app must be dev.k2.app.screen running k2-deskd"
mkapp "$tmp/app-si.tgz" "$V5" screen-id
refuses "K2 Screen signed under another identifier" "$tmp/app-si.tgz" u2 K2.app.tar.gz "$V5" "K2.app has no K2 Screen.app signed by team 36B8R93HXV as dev.k2.app.screen"
mkapp "$tmp/app-sr.tgz" "$V5" screen-noruntime
refuses "K2 Screen without the hardened runtime" "$tmp/app-sr.tgz" u2 K2.app.tar.gz "$V5" "K2 Screen.app is not signed with the hardened runtime"
mkapp "$tmp/app-sg.tgz" "$V5" screen-gta
refuses "K2 Screen with get-task-allow" "$tmp/app-sg.tgz" u2 K2.app.tar.gz "$V5" "K2 Screen.app carries com.apple.security.get-task-allow"
mkapp "$tmp/app5.tgz" "$V5"
signs "K2.app.tar.gz with its evidence" "$tmp/app5.tgz" u2 K2.app.tar.gz "$V5"
printf 'not a tarball' > "$tmp/junk"; refuses "a file that isn't a tarball" "$tmp/junk" u1 K2.app.tar.gz 0.46.25 "no approved signing session"
unset K2SIGN_TEST_NOTARIZED K2SIGN_TEST_ANCHOR

echo "== the Windows setup: only when approved, and an NSIS installer (Tauri's stub is a 32-bit PE) =="
V6=0.46.26; open_session "$V6" "$B1" --windows K2.app.tar.gz setup.exe "K2_${V6}_x64-setup.exe"
# mkpe <out> <machine hex> [nsis|no-nsis|misaligned]: shaped like Tauri's NSIS
# setup: a 32-bit (x86) stub PE, then NSIS's first header (flags, 0xDEADBEEF,
# "NullsoftInst", header and data sizes) on a 512-byte boundary, then data.
mkpe() {
    python3 -I - "$@" <<'PY'
import os, struct, sys
out, machine, kind = sys.argv[1], int(sys.argv[2], 16), sys.argv[3]
stub = bytearray(0x9000)                          # the stub's sections (a real one is ~ 36 KB)
stub[0:2] = b"MZ"; struct.pack_into("<I", stub, 0x3C, 0x80)
stub[0x80:0x84] = b"PE\0\0"; struct.pack_into("<H", stub, 0x84, machine)
stub[0x98:0x9A] = b"\x0b\x01"                     # optional header magic: PE32 (NSIS stubs are 32-bit)
stub[0x200:0x217] = b"Nullsoft Install System"    # the stub's own string, not the header
fh = struct.pack("<I", 0) + b"\xef\xbe\xad\xde" + b"NullsoftInst" + struct.pack("<II", 4096, 70000)
body = os.urandom(70000)
if kind == "nsis":
    data = bytes(stub) + fh + body
elif kind == "misaligned":
    data = bytes(stub) + b"\0" * 3 + fh + body
else:
    data = bytes(stub) + body
open(out, "wb").write(data)
PY
}
mkpe "$tmp/setup.exe" 14c nsis
mkpe "$tmp/setup-nonsis.exe" 14c no-nsis
mkpe "$tmp/setup-mis.exe" 14c misaligned
mkpe "$tmp/setup-arm.exe" aa64 nsis
mkpe "$tmp/setup64.exe" 8664 nsis
refuses "a PE that isn't an NSIS installer" "$tmp/setup-nonsis.exe" u1 setup.exe "$V6" "is not an NSIS installer"
refuses "an NSIS signature off the 512-byte boundary" "$tmp/setup-mis.exe" u1 setup.exe "$V6" "is not an NSIS installer"
refuses "a PE for another machine (ARM64)" "$tmp/setup-arm.exe" u1 setup.exe "$V6" "machine 0xaa64"
printf 'not a PE' > "$tmp/setup-txt.exe"; refuses "not an executable" "$tmp/setup-txt.exe" u1 setup.exe "$V6" "is not a Windows executable"
signs "the approved Windows setup: Tauri's 32-bit NSIS stub (u1 name)" "$tmp/setup.exe" u1 setup.exe "$V6"
signs "…and the u2 name" "$tmp/setup.exe" u2 "K2_${V6}_x64-setup.exe" "$V6"
refuses "S3-7 the same setup name, other bytes" "$tmp/setup64.exe" u2 "K2_${V6}_x64-setup.exe" "$V6" "REFUSED-SWAP"
refuses "S3-8 a Windows setup outside a windows session" "$tmp/setup.exe" u1 setup.exe "$V5" "is not in $V5's approved asset list"

echo "== gh-selfcheck: the pinned gh, the token and gh's JSON fields (cli/cli's attestation of the gh zip) =="
check "gh-selfcheck with no attestation" 3 "gh could not verify cli/cli's attestation" "$K" gh-selfcheck
attest "$TROOT/usr/local/libexec/k2sign/gh-release.zip" "https://github.com/cli/cli/.github/workflows/deployment.yml@refs/heads/trunk" refs/heads/trunk "$T"
check "gh-selfcheck ok" 0 '"sourceRepositoryRef": "refs/heads/trunk"' "$K" gh-selfcheck
python3 -I - "$FIX/attest" "$TROOT/usr/local/libexec/k2sign/gh-release.zip" <<'PY'
import hashlib, json, os, sys
sha = hashlib.sha256(open(sys.argv[2], "rb").read()).hexdigest()
p = os.path.join(sys.argv[1], sha + ".json")
r = json.load(open(p)); del r[0]["verificationResult"]["signature"]["certificate"]["sourceRepositoryDigest"]
json.dump(r, open(p, "w"))
PY
check "gh-selfcheck: a JSON shape without the fields the signer reads" 3 "lacks the fields the signer reads" "$K" gh-selfcheck

echo "== the repo moved: GitHub answers the policy's repo with Moved Permanently =="
route "$REPOP" '{"message": "Moved Permanently", "url": "https://api.github.com/repositories/1", "documentation_url": "https://docs.github.com/"}'
printf '%s\n' "$GH_TOKEN_VALUE" > "$tmp/tok"
check_in "a moved repo is refused with what to change, not read as an answer" "$tmp/tok" 3 "the repo moved" "$ADM" set-gh-token --stdin
# GitHub names the new place by id; the signer asks the id's name once and
# says it (never reading anything else from there).
OTHER_NAME="$(sed -n 's/^repo_names = //p' "$TREE/scripts/k2sign/policy" | tr ' ' '\n' | grep -vx "$POLICY_REPO" | head -n1)"
[ -n "$OTHER_NAME" ] || fail "the policy's repo_names has no second name"
route "/repositories/1" "{\"full_name\": \"$OTHER_NAME\"}"
check_in "a moved repo: the refusal names where it moved (one of repo_names)" "$tmp/tok" 3 "the repo $POLICY_REPO moved to $OTHER_NAME: set the policy's repo to $OTHER_NAME, re-run install.sh" "$ADM" set-gh-token --stdin
route "/repositories/1" '{"full_name": "Someone-Else/K2"}'
check_in "a moved repo to a name not in repo_names: said so" "$tmp/tok" 3 "it is NOT one of the policy's repo_names" "$ADM" set-gh-token --stdin
route "/repositories/1" -
route "$REPOP" "{\"full_name\": \"$POLICY_REPO\"}"

echo "== policy: repo_names =="
POL="$TREE/scripts/k2sign/policy"
cp "$POL" "$tmp/policy.tree.bak"
python3 -I - "$POL" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
assert "\nrepo_names = Alakazam-211/K2 AlakazamLabs/K5\n" in s
open(p, "w").write(s.replace("\nrepo_names = Alakazam-211/K2 AlakazamLabs/K5\n", "\nrepo_names = Alakazam-211/K2\n"))
PY
if install_signer; then
    check "a policy whose repo_names leave out repo is refused" 3 "repo_names must list repo" "$K" preflight 0.46.6
else
    fail "re-install with a broken repo_names" "$(cat "$tmp/install.out")"
fi
cp "$tmp/policy.tree.bak" "$POL"
install_signer || fail "re-install the tree's policy" "$(cat "$tmp/install.out")"
check "the shipped policy loads again" 0 "preflight ok" "$K" preflight 0.46.6

echo "== policy drift =="
python3 -I - "$REPO/scripts/release.sh" "$REPO/scripts/k2sign/policy" <<'PY' && pass "policy release_commit_files == release.sh RELEASE_COMMIT_FILES" || fail "release_commit_files drift"
import re, sys
r = open(sys.argv[1]).read()
block = re.search(r"RELEASE_COMMIT_FILES=\(\n(.*?)\n\)", r, re.S).group(1)
want = set(block.split())
pol = [l for l in open(sys.argv[2]).read().splitlines() if l.startswith("release_commit_files")][0]
got = set(pol.split("=", 1)[1].split())
sys.exit(0 if want == got else 1)
PY

finish
