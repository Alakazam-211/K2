#!/usr/bin/env bash
# scripts/k2-successor.sh: the successor note on K2's
# own feed with no K2 release. make (allow list, K5's file signatures),
# verify (every download over its public URL), approve (the signer's
# --reapprove of the bridge's session, k2-successor.json only), sign,
# publish (only onto a feed that is the bridge release's; read back),
# withdraw (the release's own bytes back) and status.
#
# How: a throwaway minisign key stands in for U2 (a fixture source tree's
# UPDATER_KEYS names it: K2_UPDATER_SRC_ROOT); a gh stand-in keeps releases
# as folders, a curl stand-in serves files from a folder by URL, and a
# k2sign stand-in (K2SIGN_TEST_ROOT) signs with the test key and logs its
# arguments. Hermetic: no network, no keychain, no signer, a temp folder.
# Loud. Needs minisign, node and python3.
# Bites: K2_SUCCESSOR_SCRIPT names another copy of the script.
# Run with: bash tests/packaging/k2-successor.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
SCRIPT="${K2_SUCCESSOR_SCRIPT:-$ROOT/scripts/k2-successor.sh}"
command -v minisign >/dev/null || { echo "FAIL: minisign is needed" >&2; exit 1; }
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
show() { printf '%s\n' "$1" | sed 's/^/      | /' >&2; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-successor-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
FAKE="$WORK/github"; WEB="$WORK/web"; STUBS="$WORK/stubs"; LOG="$WORK/calls.log"
SRC="$WORK/src"; KEYS="$WORK/keys"; SIGNROOT="$WORK/k2sign"
mkdir -p "$FAKE" "$WEB" "$STUBS" "$SRC/crates/k2-release-keys/src" "$KEYS" "$SIGNROOT/usr/local/libexec/k2sign"
REPO="Alakazam-211/K2"
BRIDGE="$(grep -v '^#' "$ROOT/brand/k2-bridge-version.txt" | grep -v '^$' | head -n1)"
# The bridge is whatever brand/k2-bridge-version.txt says (0.46.20, then
# 0.46.21 from 0.47.5): one x.y.z line, never pinned here.
printf '%s\n' "$BRIDGE" | grep -Eq '^0\.46\.[0-9]+$' && ok "the bridge is $BRIDGE (a K2 0.46.x)" || bad "brand/k2-bridge-version.txt says $BRIDGE"

# The test update key (unencrypted) and the fixture tree that trusts it.
minisign -G -W -p "$KEYS/u2.pub" -s "$KEYS/u2.key" >/dev/null 2>&1
minisign -G -W -p "$KEYS/other.pub" -s "$KEYS/other.key" >/dev/null 2>&1
PUB="$(sed -n 2p "$KEYS/u2.pub")"
KID="$(python3 -I -c 'import base64,sys; print(base64.b64decode(sys.argv[1])[2:10][::-1].hex().upper())' "$PUB")"
cat >"$SRC/crates/k2-release-keys/src/lib.rs" <<EOF
// BEGIN UPDATER_KEYS
pub const UPDATER_KEYS: &[TrustedKey] = &[
    TrustedKey {
        role: "primary",
        key_id: "$KID",
        public_key_b64: "$PUB",
    },
];
// END UPDATER_KEYS
pub const LEGACY_UPDATER_KEY_B64: &str = "unused";
EOF
# sig <key> <file> <name> <version> <out>: a U2-form signature.
sig() {
    minisign -S -s "$KEYS/$1.key" -m "$2" -x "$5" -c "signature from K2 update key" \
        -t "timestamp:1"$'\t'"file:$3"$'\t'"version:$4" >/dev/null 2>&1 </dev/null
}

cat >"$STUBS/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "gh $*" >>"$CALL_LOG"
[ "${1:-}" = release ] || { echo "gh stand-in: $*" >&2; exit 2; }
sub="$2"; tag="$3"; shift 3
pats=(); dir=""; files=()
while [ $# -gt 0 ]; do
    case "$1" in
        -R|--repo) [ "$2" = "$GH_WANT_REPO" ] || { echo "gh stand-in: repo $2" >&2; exit 2; }; shift 2 ;;
        -p) pats+=("$2"); shift 2 ;;
        -D) dir="$2"; shift 2 ;;
        --clobber) shift ;;
        *) files+=("$1"); shift ;;
    esac
done
rel="$GH_FAKE/$tag"
[ -d "$rel" ] || { echo "release not found" >&2; exit 1; }
case "$sub" in
    upload) for f in "${files[@]}"; do cp "$f" "$rel/"; done ;;
    download)
        mkdir -p "$dir"; n=0
        for p in "${pats[@]}"; do for f in "$rel"/$p; do [ -f "$f" ] && { cp "$f" "$dir/"; n=$((n + 1)); }; done; done
        [ "$n" -gt 0 ] || { echo "no assets match" >&2; exit 1; } ;;
    *) echo "gh stand-in: release $sub" >&2; exit 2 ;;
esac
EOF
cat >"$STUBS/curl" <<'EOF'
#!/usr/bin/env bash
# The public web: $WEB_ROOT/<host>/<path>. Refuses anything not https.
echo "curl $*" >>"$CALL_LOG"
out=""; url=""
while [ $# -gt 0 ]; do
    case "$1" in
        -o) out="$2"; shift 2 ;;
        --proto|--proto-redir|--max-redirs|--connect-timeout) shift 2 ;;
        -*) shift ;;
        *) url="$1"; shift ;;
    esac
done
case "$url" in https://*) ;; *) exit 1 ;; esac
f="$WEB_ROOT/${url#https://}"
[ -f "$f" ] || exit 22
cp "$f" "$out"
EOF
cat >"$SIGNROOT/usr/local/libexec/k2sign/k2sign" <<'EOF'
#!/usr/bin/env bash
# k2sign stand-in: logs, answers status/keys/challenge/approve, signs with the test key.
echo "k2sign $*" >>"$CALL_LOG"
case "$1" in
    status) cat "$SIGN_STATUS" ;;
    keys) printf '{"u2":{"line":"%s"}}\n' "$(sed -n 2p "$TEST_KEYS/${SIGN_KEY:-u2}.pub")" ;;
    challenge) echo '{"nonce":"0123456789abcdef0123456789abcdef"}' ;;
    approve) cat >/dev/null; echo "session-1" ;;
    sign)
        t="$(mktemp)"; cat >"$t"
        minisign -S -s "$TEST_KEYS/${SIGN_KEY:-u2}.key" -m "$t" -x "$t.sig" -c "signature from K2 update key" \
            -t "timestamp:2"$'\t'"file:$3"$'\t'"version:$4" >/dev/null 2>&1 </dev/null
        cat "$t.sig"; rm -f "$t" "$t.sig" ;;
    *) exit 2 ;;
esac
EOF
cat >"$STUBS/approve-helper" <<'EOF'
#!/usr/bin/env bash
while [ $# -gt 0 ]; do case "$1" in --out) printf 'der' >"$2"; shift 2 ;; *) shift ;; esac; done
EOF
chmod +x "$STUBS/gh" "$STUBS/curl" "$SIGNROOT/usr/local/libexec/k2sign/k2sign" "$STUBS/approve-helper"

STATUS="$WORK/status.json"
BASE40="1111111111111111111111111111111111111111"
printf '{"approval":"on","session":{"base_commit":"%s","assets":["K2.app.tar.gz"]},"signed":"","approvers":{}}\n' "$BASE40" >"$STATUS"

# run <args...>: the script under test; sets OUT, RC; clears the log.
run() {
    : >"$LOG"
    set +e
    OUT="$(env PATH="$STUBS:$PATH" CALL_LOG="$LOG" GH_FAKE="$FAKE" GH_WANT_REPO="$REPO" WEB_ROOT="$WEB" \
        K2_UPDATER_SRC_ROOT="${RUN_SRC:-$SRC}" K2SIGN_TEST_ROOT="$SIGNROOT" SIGN_STATUS="$STATUS" TEST_KEYS="$KEYS" \
        SIGN_KEY="${RUN_SIGN_KEY:-u2}" K2U_BRIDGE_TEST_IDS="$KID" \
        K2SA_HELPER="$STUBS/approve-helper" K2SA_NOTIFY=0 K2_RELEASE_AUDIT_DIR="$WORK/audit" \
        bash "$SCRIPT" "$@" 2>&1)"
    RC=$?
    set -e
}
refused() { # refused <label> <stderr fragment>
    if [ "$RC" -ne 0 ] && printf '%s' "$OUT" | grep -qF -- "$2"; then ok "$1"; else bad "$1 (exit $RC)"; show "$OUT"; fi
}

# K5's release files and their signatures.
K5V=0.47.0
DMG="$WORK/K5_${K5V}_aarch64.dmg"; SETUP="$WORK/K5_${K5V}_x64-setup.exe"
echo "dmg bytes" >"$DMG"; echo "setup bytes" >"$SETUP"
sig u2 "$DMG" "$(basename "$DMG")" "$K5V" "$DMG.sig2"
sig u2 "$SETUP" "$(basename "$SETUP")" "$K5V" "$SETUP.sig2"
sig u2 "$DMG" "$(basename "$DMG")" 0.47.1 "$WORK/dmg-wrong-version.sig2"
sig u2 "$DMG" "K5.app.tar.gz" "$K5V" "$WORK/dmg-wrong-name.sig2"
sig other "$DMG" "$(basename "$DMG")" "$K5V" "$WORK/dmg-other-key.sig2"

echo "== make =="
B="$WORK/successor.json"
run make "$B" --k5-version "$K5V" --base k5 --min-receiver 0.47.0 \
    --platform "darwin-aarch64=$DMG=$DMG.sig2" --platform "windows-x86_64=$SETUP=$SETUP.sig2"
[ "$RC" -eq 0 ] && ok "make: exit 0" || { bad "make: exit $RC"; show "$OUT"; }
want_url="https://k5.dev/download/v$K5V/K5_${K5V}_aarch64.dmg"
python3 -I - "$B" "$want_url" "$BRIDGE" <<'PY' && ok "the block: K5, dev.k5.app, minFrom = the bridge, k5.dev URLs, the files' signatures" || bad "the block's fields"
import base64, json, sys
b = json.load(open(sys.argv[1]))
p = b["platforms"]["darwin-aarch64"]
assert b["name"] == "K5" and b["bundleId"] == "dev.k5.app" and b["version"] == "0.47.0", b
assert b["minFrom"] == sys.argv[3] and b["minReceiver"] == "0.47.0", b
assert b["whyUrl"] == "https://k5.dev/k2-to-k5", b
assert p["url"] == sys.argv[2], p
assert base64.b64decode(p["signature"]).startswith(b"untrusted comment:"), p
assert "k2_signatures" not in b and "notBefore" not in b, b
PY
run make "$WORK/x.json" --k5-version "$K5V" --base github --platform "darwin-aarch64=$DMG=$DMG.sig2"
python3 -I -c 'import json,sys; u=json.load(open(sys.argv[1]))["platforms"]["darwin-aarch64"]["url"]; sys.exit(0 if u == "https://github.com/Alakazam-211/K2/releases/download/v0.47.0/K5_0.47.0_aarch64.dmg" else 1)' "$WORK/x.json" \
    && ok "--base github: the old repo path (on 0.46.20's allow list)" || { bad "--base github's URL"; show "$OUT"; }
# Move day flips the release repo's default (scripts/lib/release-repo.sh)
# to the new name; --base github must still write the old path, the only
# GitHub path 0.46.x's compiled-in allow list takes (GitHub redirects it).
FLIP="$WORK/flipped"; mkdir -p "$FLIP"
cp -R "$(dirname "$SCRIPT")" "$FLIP/scripts"
ln -s "$ROOT/brand" "$FLIP/brand"
python3 -I - "$FLIP/scripts/lib/release-repo.sh" <<'PY2'
import sys
p = sys.argv[1]
s = open(p).read()
old, new = 'K2_RELEASE_REPO_DEFAULT="Alakazam-211/K2"\n', 'K2_RELEASE_REPO_DEFAULT="AlakazamLabs/K5"\n'
if old in s:
    open(p, "w").write(s.replace(old, new))
elif new not in s:
    sys.exit("release-repo.sh: K2_RELEASE_REPO_DEFAULT is neither name")
PY2
SAVED_SCRIPT="$SCRIPT"; SCRIPT="$FLIP/scripts/$(basename "$SAVED_SCRIPT")"
run make "$WORK/x.json" --k5-version "$K5V" --base github --platform "darwin-aarch64=$DMG=$DMG.sig2"
SCRIPT="$SAVED_SCRIPT"
[ "$RC" -eq 0 ] && python3 -I -c 'import json,sys; u=json.load(open(sys.argv[1]))["platforms"]["darwin-aarch64"]["url"]; sys.exit(0 if u == "https://github.com/Alakazam-211/K2/releases/download/v0.47.0/K5_0.47.0_aarch64.dmg" else 1)' "$WORK/x.json" \
    && ok "--base github with the release repo's default flipped to the new name: still the old repo path" || { bad "--base github after the default flips (exit $RC)"; show "$OUT"; }
run make "$WORK/x.json" --k5-version "$K5V" --base "https://dl.k5.dev/k5/releases/download/v$K5V" --platform "darwin-aarch64=$DMG=$DMG.sig2"
refused "a dl.k5.dev URL is refused: 0.46.20's allow list has k5.dev exactly, no subdomains" "not on an allow-listed host"
run make "$WORK/x.json" --k5-version "$K5V" --base "https://github.com/AlakazamLabs/K5/releases/download/v$K5V" --platform "darwin-aarch64=$DMG=$DMG.sig2"
refused "the new repo's path is refused (0.46.20 allows only github.com/Alakazam-211/)" "not on an allow-listed host"
run make "$WORK/x.json" --k5-version "$K5V" --base k5 --platform "darwin-aarch64=$DMG=$WORK/dmg-wrong-version.sig2"
refused "a signature naming another version is refused" "is not K5 0.47.0's U2 signature"
run make "$WORK/x.json" --k5-version "$K5V" --base k5 --platform "darwin-aarch64=$DMG=$WORK/dmg-wrong-name.sig2"
refused "a signature naming another file is refused" "is not K5 0.47.0's U2 signature"
run make "$WORK/x.json" --k5-version "$K5V" --base k5 --platform "darwin-aarch64=$DMG=$WORK/dmg-other-key.sig2"
refused "a signature by a key the tree doesn't trust is refused" "is not K5 0.47.0's U2 signature"
run make "$WORK/x.json" --k5-version "$K5V" --base k5 --platform "darwin-aarch64=$DMG=$DMG.sig2" --platform "darwin-aarch64=$DMG=$DMG.sig2"
refused "a target given twice is refused" "given twice"
run make "$WORK/x.json" --k5-version "$K5V" --base k5 --not-before +2h --platform "darwin-aarch64=$DMG=$DMG.sig2"
now="$(date -u +%s)"
python3 -I -c 'import json,sys; n=json.load(open(sys.argv[1]))["notBefore"]; sys.exit(0 if abs(n - int(sys.argv[2]) - 7200) < 120 else 1)' "$WORK/x.json" "$now" \
    && ok "--not-before +2h: notBefore is two hours out (the staged start)" || { bad "--not-before +2h"; show "$OUT"; }

echo "== verify: every download over its public URL =="
mkdir -p "$WEB/k5.dev/download/v$K5V"
echo "page" >"$WEB/k5.dev/k2-to-k5"
cp "$DMG" "$SETUP" "$WEB/k5.dev/download/v$K5V/"
run verify "$B"
[ "$RC" -eq 0 ] && ok "verify: every download verifies" || { bad "verify: exit $RC"; show "$OUT"; }
grep -q "curl .*--proto =https --proto-redir =https --max-redirs 10 .*$want_url" "$LOG" \
    && ok "verify fetches https only, redirects https only, at most 10 (as the bridge does)" || { bad "verify's fetch"; show "$(cat "$LOG")"; }
echo "tampered" >"$WEB/k5.dev/download/v$K5V/K5_${K5V}_aarch64.dmg"
run verify "$B"
refused "verify: a served file that isn't the signed one fails" "does not verify"
rm -f "$WEB/k5.dev/download/v$K5V/K5_${K5V}_aarch64.dmg"
run verify "$B"
refused "verify: a missing download fails" "does not download"
cp "$DMG" "$WEB/k5.dev/download/v$K5V/"
rm -f "$WEB/k5.dev/k2-to-k5"
run verify "$B"
refused "verify: a missing \"what's changing\" page fails" "does not answer"
echo "page" >"$WEB/k5.dev/k2-to-k5"

echo "== approve: a note approval for exactly this note's bytes =="
NOTE40="$(python3 -I "$ROOT/scripts/successor-block.py" canonical "$B" | shasum -a 256 | cut -c1-40)"
run approve "$B"
[ "$RC" -eq 0 ] && ok "approve: exit 0" || { bad "approve: exit $RC"; show "$OUT"; }
grep -qxF "k2sign challenge $BRIDGE $NOTE40 k2-successor.json" "$LOG" \
    && ok "the challenge: the bridge, the note's sha256 (first 40 hex) as its base, k2-successor.json alone" || { bad "the challenge's arguments"; show "$(cat "$LOG")"; }
printf '%s' "$OUT" | grep -q "$NOTE40" && ok "the hash the approval shows is printed for the person to compare" || { bad "no hash printed"; show "$OUT"; }
grep -q "^k2sign approve 0123456789abcdef0123456789abcdef$" "$LOG" && ok "the approval goes to the signer" || bad "no approve call"
run approve
[ "$RC" -eq 2 ] && ok "approve needs the note" || { bad "approve without a note: exit $RC"; show "$OUT"; }
printf '{"name":"K5"}' >"$WORK/bad-note.json"
run approve "$WORK/bad-note.json"
refused "approve: a block 0.46.20 wouldn't show is refused before any approval" "is not a block 0.46.20 would show"
! grep -q "k2sign challenge" "$LOG" && ok "  (no challenge)" || bad "a challenge for a bad block"
printf '{"approval":"on","session":{"base_commit":"%s"},"signed":"u2 k2-successor.json abc","approvers":{}}\n' "$BASE40" >"$STATUS"
run approve "$B"
refused "approve: a note already signed for the bridge is refused (the signer signs one per version)" "signs one per version"
printf '{"approval":"on","session":{"base_commit":"%s","assets":["K2.app.tar.gz"]},"signed":"","approvers":{}}\n' "$BASE40" >"$STATUS"

echo "== sign =="
S="$WORK/signed"
run sign "$B" "$S"
[ "$RC" -eq 0 ] && ok "sign: exit 0" || { bad "sign: exit $RC"; show "$OUT"; }
grep -qxF "k2sign sign u2 k2-successor.json $BRIDGE raw" "$LOG" && ok "signed by the signer: U2, k2-successor.json, the bridge's version" || { bad "the sign call"; show "$(cat "$LOG")"; }
cmp -s "$S/k2-successor.json" <(python3 -I "$ROOT/scripts/successor-block.py" canonical "$B") && ok "it signs the canonical bytes" || bad "not the canonical bytes"

echo "== publish =="
release_files() { # the bridge release and the k2-feed copy of it
    rm -rf "$FAKE"; mkdir -p "$FAKE/v$BRIDGE" "$FAKE/k2-feed"
    printf '{\n  "version": "%s",\n  "platforms": {"darwin-aarch64": {"url": "u", "signature": "s"}}\n}\n' "$BRIDGE" >"$FAKE/v$BRIDGE/latest.json"
    printf '{"version":"%s","artifacts":{"linux-x86_64":{"url":"u","sig":"s"}}}\n' "$BRIDGE" >"$FAKE/v$BRIDGE/daemon-latest.json"
    cp "$FAKE/v$BRIDGE/latest.json" "$FAKE/v$BRIDGE/daemon-latest.json" "$FAKE/k2-feed/"
}
release_files
run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO" --dry-run
[ "$RC" -eq 0 ] && ! grep -q "release upload" "$LOG" && ok "--dry-run: checks, uploads nothing" || { bad "--dry-run"; show "$OUT"; }
cmp -s "$FAKE/v$BRIDGE/latest.json" "$FAKE/k2-feed/latest.json" && ok "--dry-run left the feed alone" || bad "--dry-run changed the feed"
run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO"
[ "$RC" -eq 0 ] && ok "publish: exit 0" || { bad "publish: exit $RC"; show "$OUT"; }
grep -q "^gh release upload k2-feed -R $REPO --clobber .*latest.json .*daemon-latest.json" "$LOG" \
    && ok "both manifests go onto k2-feed" || { bad "the upload"; show "$(cat "$LOG")"; }
python3 -I - "$FAKE" "$BRIDGE" "$KID" <<'PY' && ok "the feed: the release's manifests plus the signed note, same version" || bad "the published manifests"
import json, sys
fake, bridge, kid = sys.argv[1:]
for f in ("latest.json", "daemon-latest.json"):
    feed = json.load(open("%s/k2-feed/%s" % (fake, f)))
    rel = json.load(open("%s/v%s/%s" % (fake, bridge, f)))
    s = feed.pop("successor")
    assert feed == rel, f
    assert list(s["k2_signatures"]) == [kid], s
    assert s["version"] == "0.47.0" and s["minFrom"] == bridge, s
PY
run status --repo "$REPO"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "a note signed by $KID that 0.46.20 shows" && ok "status: the note verifies" || { bad "status after publish"; show "$OUT"; }
printf '%s' "$OUT" | grep -q "platform darwin-aarch64: $want_url" && ok "status prints the downloads" || { bad "status's summary"; show "$OUT"; }
run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO"
[ "$RC" -eq 0 ] && ok "publishing the same note again is fine (re-publish after a withdraw)" || { bad "re-publish: exit $RC"; show "$OUT"; }

echo "== publish refuses =="
sig other "$S/k2-successor.json" k2-successor.json "$BRIDGE" "$WORK/other.sig2"
release_files
run publish "$B" "$WORK/other.sig2" --repo "$REPO"
refused "a note signed by a key the tree doesn't trust" "is not the U2 signature of this block"
sig u2 "$S/k2-successor.json" k2-successor.json 0.47.0 "$WORK/k5ver.sig2"
run publish "$B" "$WORK/k5ver.sig2" --repo "$REPO"
refused "a note signed for another version than the manifests' (0.46.20 checks version:<manifest version>)" "is not the U2 signature of this block"
python3 -I -c 'import json,sys; b=json.load(open(sys.argv[1])); b["platforms"]["darwin-aarch64"]["url"]="https://k5.dev/download/v0.47.0/Other.dmg"; json.dump(b, open(sys.argv[2],"w"))' "$B" "$WORK/edited.json"
run publish "$WORK/edited.json" "$S/k2-successor.json.sig2" --repo "$REPO"
refused "an edited block with the old signature" "is not the U2 signature of this block"
release_files
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["platforms"]["darwin-aarch64"]["url"]="v"; json.dump(m, open(sys.argv[1],"w"))' "$FAKE/k2-feed/latest.json"
run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO"
refused "a feed that isn't the bridge release's (beyond a note)" "is not v$BRIDGE's"
release_files
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["version"]="0.46.19"; json.dump(m, open(sys.argv[1],"w"))' "$FAKE/k2-feed/daemon-latest.json"
run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO"
refused "a feed on another version than the bridge" "not the bridge $BRIDGE"
release_files
run publish "$B" "$S/k2-successor.json.sig2" --repo "Someone/Else"
refused "a repo that isn't the release repo" "is not the release repo"

echo "== status refuses a forged note =="
release_files
run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO"
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["successor"]["whyUrl"]="https://k5.dev/elsewhere"; json.dump(m, open(sys.argv[1],"w"))' "$FAKE/k2-feed/latest.json"
run status --repo "$REPO"
refused "status: a note edited after signing fails" "the signature does not verify"

echo "== live: the release-order guard (read where 0.46.20 reads it) =="
# 0.46.20 reads brand/k2's update feed URL; the public web serves the k2-feed
# release's files there (no gh).
FEEDURL="$(cd "$ROOT" && K2_BRAND_DIR=brand/k2 node scripts/brand-values.mjs shell | sed -n "s/^BRAND_UPDATE_FEED='\\(.*\\)'\$/\\1/p")"
FEEDDIR="${FEEDURL#https://}"; FEEDDIR="${FEEDDIR%/*}"
mkdir -p "$WEB/$(dirname "$FEEDDIR")"; ln -sfn "$FAKE/k2-feed" "$WEB/$FEEDDIR"
release_files
run live --k5-version "$K5V"
refused "live: no note on the feed is refused" "carries no successor note"
run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO"
run live --k5-version "$K5V"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "live: .* carries the note for K5 $K5V (signed by $KID)" \
    && ok "live: the published note verifies and shows" || { bad "live after publish: exit $RC"; show "$OUT"; }
grep -q "^curl .*https://$FEEDDIR/latest.json" "$LOG" && grep -q "^curl .*https://$FEEDDIR/daemon-latest.json" "$LOG" \
    && ! grep -q "^gh " "$LOG" && ok "  (both manifests read over the public feed URL, as 0.46.20 does; no gh)" || { bad "live's reads"; show "$(cat "$LOG")"; }
run live
[ "$RC" -eq 0 ] && ok "live without --k5-version: fine" || { bad "live alone: exit $RC"; show "$OUT"; }
run live --k5-version 0.46.99
refused "live: a note naming a newer K5 than the one going out is refused" "names K5 $K5V, newer than K5 0.46.99"
cp "$FAKE/v$BRIDGE/daemon-latest.json" "$FAKE/k2-feed/daemon-latest.json"
run live --k5-version "$K5V"
refused "live: only one manifest carries the note" "daemon-latest.json carries no successor note"
release_files
run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO"
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["successor"]["whyUrl"]="https://k5.dev/elsewhere"; json.dump(m, open(sys.argv[1],"w"))' "$FAKE/k2-feed/latest.json"
run live --k5-version "$K5V"
refused "live: a note edited after signing is refused (the same signature check)" "the signature does not verify"
release_files
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["version"]="0.46.19"; json.dump(m, open(sys.argv[1],"w"))' "$FAKE/k2-feed/latest.json"
run live --k5-version "$K5V"
refused "live: a feed that isn't the bridge's is refused" "not the bridge $BRIDGE"
# A dark note (notBefore ahead): on the feed, verifying, but 0.46.20 shows nothing yet.
B2="$WORK/dark.json"; S2="$WORK/dark-signed"
run make "$B2" --k5-version "$K5V" --base k5 --min-receiver 0.47.0 --not-before +2h --platform "darwin-aarch64=$DMG=$DMG.sig2"
run sign "$B2" "$S2"
release_files
run publish "$B2" "$S2/k2-successor.json.sig2" --repo "$REPO"
[ "$RC" -eq 0 ] && ok "  (a dark note published)" || { bad "publish the dark note: exit $RC"; show "$OUT"; }
run live --k5-version "$K5V"
refused "live: a dark note (notBefore ahead) is refused: the sheet doesn't show yet" "is live but dark until"
rm -f "$WEB/$FEEDDIR"
run live --k5-version "$K5V"
refused "live: an unreadable feed is refused" "can't be read"
ln -sfn "$FAKE/k2-feed" "$WEB/$FEEDDIR"

echo "== publish --only: daemon-latest.json first, latest.json after the window =="
# upload_names: the manifest names in the log's upload line(s).
upload_names() { grep "^gh release upload" "$LOG" | tr ' ' '\n' | sed -nE 's#.*/(daemon-latest\.json|latest\.json)$#\1#p' | sort | tr '\n' ' '; }
release_files
run publish "$B" "$S/k2-successor.json.sig2" --only daemon-latest.json --repo "$REPO" --dry-run
[ "$RC" -eq 0 ] && ! grep -q "release upload" "$LOG" && printf '%s' "$OUT" | grep -q "would upload .*: daemon-latest.json$" \
    && ok "--only daemon-latest.json --dry-run: checks, would upload daemon-latest.json alone" || { bad "--only --dry-run"; show "$OUT"; }
run publish "$B" "$S/k2-successor.json.sig2" --only daemon-latest.json --repo "$REPO"
[ "$RC" -eq 0 ] && [ "$(upload_names)" = "daemon-latest.json " ] \
    && ok "--only daemon-latest.json: only daemon-latest.json is uploaded" || { bad "--only daemon-latest.json: exit $RC, uploaded '$(upload_names)'"; show "$OUT"; show "$(cat "$LOG")"; }
grep -q "^gh release download k2-feed -R $REPO -p daemon-latest.json -D " "$LOG" && printf '%s' "$OUT" | grep -q "in daemon-latest.json, read back byte for byte" \
    && ok "  (and read back byte for byte, that one)" || { bad "the read-back"; show "$(cat "$LOG")"; }
cmp -s "$FAKE/v$BRIDGE/latest.json" "$FAKE/k2-feed/latest.json" && ok "  latest.json is still the release's own (no app shows \"K5 is ready\")" || bad "latest.json changed"
python3 -I -c 'import json,sys; sys.exit(0 if "successor" in json.load(open(sys.argv[1])) else 1)' "$FAKE/k2-feed/daemon-latest.json" \
    && ok "  daemon-latest.json carries the note (daemons raise their floor)" || bad "daemon-latest.json has no note"
run status --repo "$REPO"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "k2-feed/latest.json: no note" && printf '%s' "$OUT" | grep -q "✓ k2-feed/daemon-latest.json: a note signed by $KID" \
    && printf '%s' "$OUT" | grep -q "staged: only daemon-latest.json carries the note" \
    && ok "status: each manifest's state, the staged step says so (exit 0)" || { bad "status in the staged step: exit $RC"; show "$OUT"; }
run live --k5-version "$K5V"
refused "live in the staged step: refused, so k5-feed.sh holds K5's pointers" "latest.json carries no successor note"
run publish "$B" "$S/k2-successor.json.sig2" --only daemon-latest.json --repo "$REPO"
[ "$RC" -eq 0 ] && ok "--only daemon-latest.json again: fine (the same note)" || { bad "re-publish daemon-latest.json: exit $RC"; show "$OUT"; }
run publish "$B" "$S/k2-successor.json.sig2" --only latest.json --repo "$REPO"
[ "$RC" -eq 0 ] && [ "$(upload_names)" = "latest.json " ] \
    && ok "--only latest.json after it: only latest.json is uploaded" || { bad "--only latest.json: exit $RC, uploaded '$(upload_names)'"; show "$OUT"; }
run status --repo "$REPO"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "both manifests carry the same note" && ok "status: both carry the same note" || { bad "status after both steps"; show "$OUT"; }
run live --k5-version "$K5V"
[ "$RC" -eq 0 ] && ok "live after the second step: the note shows (k5-feed.sh may go)" || { bad "live after both steps: exit $RC"; show "$OUT"; }

echo "== publish --only refuses =="
release_files
run publish "$B" "$S/k2-successor.json.sig2" --only latest.json --repo "$REPO"
refused "--only latest.json before daemon-latest.json carries the note" "publish it with --only daemon-latest.json first"
! grep -q "release upload" "$LOG" && ok "  (nothing uploaded)" || bad "an upload after the refusal"
run publish "$B" "$S/k2-successor.json.sig2" --only daemon-latest.json --repo "$REPO"
run publish "$B2" "$S2/k2-successor.json.sig2" --only latest.json --repo "$REPO"
refused "--only latest.json with another note than daemon-latest.json's" "doesn't carry this note yet"
release_files
run publish "$B2" "$S2/k2-successor.json.sig2" --repo "$REPO"
run publish "$B" "$S/k2-successor.json.sig2" --only daemon-latest.json --repo "$REPO"
refused "--only daemon-latest.json while latest.json carries another note" "latest.json carries a different note"
run publish "$B" "$S/k2-successor.json.sig2" --only k2-successor.json --repo "$REPO"
refused "--only names one of the two manifests" "name latest.json or daemon-latest.json"
run status --only latest.json --repo "$REPO"
[ "$RC" -eq 2 ] && ok "--only is publish's alone" || { bad "status --only: exit $RC"; show "$OUT"; }
release_files
run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO"
cp "$FAKE/v$BRIDGE/daemon-latest.json" "$FAKE/k2-feed/daemon-latest.json"
run status --repo "$REPO"
refused "status: latest.json alone carries the note (the wrong order) is exit 1" "only latest.json carries the note"

echo "== withdraw from the staged step: only the manifest that carries the note =="
release_files
run publish "$B" "$S/k2-successor.json.sig2" --only daemon-latest.json --repo "$REPO"
run withdraw --repo "$REPO"
[ "$RC" -eq 0 ] && [ "$(upload_names)" = "daemon-latest.json " ] \
    && ok "withdraw uploads daemon-latest.json alone" || { bad "staged withdraw: exit $RC, uploaded '$(upload_names)'"; show "$OUT"; }
for f in latest.json daemon-latest.json; do
    cmp -s "$FAKE/v$BRIDGE/$f" "$FAKE/k2-feed/$f" && ok "  k2-feed/$f is v$BRIDGE's" || bad "k2-feed/$f after the staged withdraw"
done

echo "== withdraw =="
release_files
run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO"
run withdraw --repo "$REPO"
[ "$RC" -eq 0 ] && ok "withdraw: exit 0" || { bad "withdraw: exit $RC"; show "$OUT"; }
for f in latest.json daemon-latest.json; do
    cmp -s "$FAKE/v$BRIDGE/$f" "$FAKE/k2-feed/$f" && ok "k2-feed/$f is v$BRIDGE's again, byte for byte" || bad "k2-feed/$f after withdraw"
done
run withdraw --repo "$REPO"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "carries no note" && ! grep -q "release upload" "$LOG" \
    && ok "withdraw with nothing to withdraw changes nothing" || { bad "a second withdraw"; show "$OUT"; }
run status --repo "$REPO"
[ "$RC" -eq 0 ] && printf '%s' "$OUT" | grep -q "k2-feed/latest.json: no note" && ok "status: no note" || { bad "status after withdraw"; show "$OUT"; }

echo "== the bridge set: only U2/U3 sign for 0.46.20, never a key added later (U2b) =="
# The test key stands in for U2 (K2U_BRIDGE_TEST_IDS, honoured only with a
# fixture tree); u2b is a second primary a tree may trust (SRC2), as the
# other release Mac's key will be: it verifies, and is still refused.
minisign -G -W -p "$KEYS/u2b.pub" -s "$KEYS/u2b.key" >/dev/null 2>&1
PUBB="$(sed -n 2p "$KEYS/u2b.pub")"
KIDB="$(python3 -I -c 'import base64,sys; print(base64.b64decode(sys.argv[1])[2:10][::-1].hex().upper())' "$PUBB")"
SRC2="$WORK/src2"; mkdir -p "$SRC2/crates/k2-release-keys/src"
cat >"$SRC2/crates/k2-release-keys/src/lib.rs" <<EOF
// BEGIN UPDATER_KEYS
pub const UPDATER_KEYS: &[TrustedKey] = &[
    TrustedKey {
        role: "primary",
        key_id: "$KID",
        public_key_b64: "$PUB",
    },
    TrustedKey {
        role: "primary",
        key_id: "$KIDB",
        public_key_b64: "$PUBB",
    },
];
// END UPDATER_KEYS
pub const LEGACY_UPDATER_KEY_B64: &str = "unused";
EOF
sig u2b "$DMG" "$(basename "$DMG")" "$K5V" "$WORK/dmg-u2b.sig2"
RUN_SRC="$SRC2" run make "$WORK/x.json" --k5-version "$K5V" --base k5 --platform "darwin-aarch64=$DMG=$DMG.sig2"
[ "$RC" -eq 0 ] && ok "make: the U2 stand-in's download signature passes with two primaries in the tree" || { bad "make with U2 in SRC2: exit $RC"; show "$OUT"; }
RUN_SRC="$SRC2" run make "$WORK/x.json" --k5-version "$K5V" --base k5 --platform "darwin-aarch64=$DMG=$WORK/dmg-u2b.sig2"
refused "make: a K5 download signed by U2b (trusted by the tree) is refused: 0.46.20 never trusts it" "which K2 0.46.20 will never trust"
printf '%s' "$OUT" | grep -q "Successor signing runs on z3mbpZ" && ok "  ...and the message says where successor signing runs" || { bad "no z3mbpZ in the message"; show "$OUT"; }
RUN_SRC="$SRC2" RUN_SIGN_KEY=u2b run approve "$B"
refused "approve on a Mac whose key is U2b: refused up front" "successor signing runs on z3mbpZ"
! grep -q "k2sign challenge" "$LOG" && ok "  (no challenge asked)" || bad "a challenge on a U2b Mac"
RUN_SRC="$SRC2" RUN_SIGN_KEY=u2b run sign "$B" "$WORK/signed-u2b"
refused "sign on a Mac whose key is U2b: refused before the signer is asked (it signs one note per version)" "successor signing runs on z3mbpZ"
! grep -q "k2sign sign" "$LOG" && ok "  (the signer was never asked to sign)" || bad "the signer signed on a U2b Mac"
python3 -I "$ROOT/scripts/successor-block.py" canonical "$B" >"$WORK/note.canon"
sig u2b "$WORK/note.canon" k2-successor.json "$BRIDGE" "$WORK/note-u2b.sig2"
release_files
RUN_SRC="$SRC2" run publish "$B" "$WORK/note-u2b.sig2" --repo "$REPO"
refused "publish: a note signed by U2b is refused" "which K2 0.46.20 will never trust"
! grep -q "release upload" "$LOG" && ok "  (nothing uploaded)" || bad "a U2b note was uploaded"
RUN_SRC="$SRC2" run publish "$B" "$S/k2-successor.json.sig2" --repo "$REPO" --dry-run
[ "$RC" -eq 0 ] && ok "publish --dry-run: the U2 stand-in's note still passes with U2b in the tree" || { bad "publish U2 note in SRC2: exit $RC"; show "$OUT"; }
grep -qx 'K2U_BRIDGE_KEY_IDS="76CA14D3B7EE2B69 5101A5781A5102A4"' "$ROOT/scripts/lib/sign-updater.sh" \
    && ok "the frozen set is exactly U2 76CA14D3B7EE2B69 and U3 5101A5781A5102A4" || bad "K2U_BRIDGE_KEY_IDS changed"
if env -u K2_UPDATER_SRC_ROOT K2U_BRIDGE_TEST_IDS="$KID" bash -c 'source "$1"; k2u_bridge_key_ok "$2" t' _ "$ROOT/scripts/lib/sign-updater.sh" "$KID" >/dev/null 2>&1; then
    bad "K2U_BRIDGE_TEST_IDS worked without a fixture tree"
else ok "K2U_BRIDGE_TEST_IDS is ignored without K2_UPDATER_SRC_ROOT (production sees the frozen set only)"; fi
env -u K2_UPDATER_SRC_ROOT bash -c 'source "$1"; k2u_bridge_key_ok 76CA14D3B7EE2B69 t && k2u_bridge_key_ok 5101A5781A5102A4 t' _ "$ROOT/scripts/lib/sign-updater.sh" \
    && ok "U2 and U3 pass the bridge check" || bad "U2/U3 refused by the bridge check"
python3 -I - "$ROOT/scripts/release.sh" <<'PY' && ok "release.sh with K2_SUCCESSOR_JSON: Step 1.52 checks this Mac's key, Step 8.6 the note's signature, Step 9 the K5 disk image's" || bad "release.sh bridge checks"
import re, sys
s = open(sys.argv[1]).read()
a = s.index("# ── Step 1.52")
assert 'k2u_bridge_key_ok "$_succ_kid"' in s[a:a + 3000], "Step 1.52"
c = s.index("# ── Step 8.6: the successor block")
assert 'k2u_bridge_sig_check "$DIST_DIR/k2-successor.json.sig2"' in s[c:c + 2500], "Step 8.6"
d = s.index('k2u_sign u2 "$_k5_dmg"')
blk = s[d:d + 900]
assert 'if [ -n "${K2_SUCCESSOR_JSON:-}" ]; then' in blk and 'k2u_bridge_sig_check "$DIST_DIR/$_k5_name.sig2"' in blk, "Step 9"
PY

echo ""
echo "k2-successor: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
