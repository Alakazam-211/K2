#!/usr/bin/env bash
# windows-sign-after-release.sh — scripts/windows-sign-after-release.sh as written, in a
# fixture repo, with stand-ins for gh, curl, the signer, the approval and the latest.json
# patch. No network, no approval, no real release.
#  - release.sh's own session (Windows on, its build failed) covers the setup: no second
#    approval; a session without Windows, an expired one, or one that lists another setup asks;
#  - with Authenticode on, bytes the session never signed are refused before anything else;
#  - the notes edit never makes a release Latest, and is skipped when Latest is unknown;
#  - a held release is told to re-record before it is promoted.
#
# Run with: bash tests/packaging/windows-sign-after-release.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO|SA|RN|SIGN)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-win-after-test.XXXXXX")"
tmp="$(cd "$tmp" && pwd -P)"
trap 'rm -rf "$tmp"' EXIT
export HOME="$tmp/home" T="$tmp" GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
V=9.9.9
SETUP_NAME="K5_${V}_x64-setup.exe"
export K2RN_SETUP_EXE="$SETUP_NAME"
src="$tmp/src"
mkdir -p "$HOME" "$src/scripts/lib" "$src/scripts/k2sign" "$src/dist-windows" "$tmp/bin"
cp "$ROOT/scripts/windows-sign-after-release.sh" "$src/scripts/"
cp "$ROOT/scripts/lib/release-repo.sh" "$ROOT/scripts/lib/windows-authenticode-gate.sh" "$src/scripts/lib/"
cp "$ROOT/scripts/k2sign/policy" "$src/scripts/k2sign/"

# The signer's answers come from $T/status.json; an approval is logged, never shown.
cat > "$src/scripts/lib/sign-updater.sh" <<'STUB'
k2u_env_guard() { :; }
k2u_k2sign() { echo "k2sign $*" >> "$T/calls"; [ "$1" = status ] || return 1; cat "$T/status.json"; }
STUB
{
    sed -n '/^k2sa_status_field() {/,/^}/p' "$ROOT/scripts/lib/sign-approve.sh"
    echo 'k2sa_open_signed() { echo "APPROVAL $*" >> "$T/calls"; [ ! -e "$T/declined" ]; }'
} > "$src/scripts/lib/sign-approve.sh"
grep -q '^k2sa_status_field() {' "$src/scripts/lib/sign-approve.sh" || { echo "FAIL: sign-approve.sh has no k2sa_status_field" >&2; exit 1; }
cat > "$src/scripts/windows-patch-latest-json.sh" <<'STUB'
#!/usr/bin/env bash
echo "patch $3" >> "$T/calls"
STUB
cat > "$tmp/bin/gh" <<'STUB'
#!/usr/bin/env bash
echo "gh $*" >> "$T/calls"
case "$1 $2" in
    "release view")
        case "$*" in
            *assets*) echo latest.json ;;
            *body*) echo "notes" ;;
        esac ;;
    "release download")
        while [ $# -gt 0 ]; do [ "$1" = --dir ] && d="$2"; shift; done
        cp "$T/latest.json" "$d/latest.json" ;;
    "release upload"|"release edit") ;;
    "api repos/"*) [ ! -e "$T/no-latest" ] || { echo "HTTP 500" >&2; exit 1; }; cat "$T/latest-tag" ;;
    *) echo "stub gh: unexpected $*" >&2; exit 9 ;;
esac
STUB
cat > "$tmp/bin/curl" <<'STUB'
#!/usr/bin/env bash
while [ $# -gt 0 ]; do [ "$1" = -o ] && o="$2"; shift; done
cp "$T/setup.bytes" "$o"
STUB
# The script runs only on the release Mac; this test runs anywhere (some Linux boxes have
# sha256sum but no shasum).
printf '#!/bin/sh\necho Darwin\n' > "$tmp/bin/uname"
if ! command -v shasum >/dev/null 2>&1; then
    printf '#!/bin/sh\n[ "$1 $2" = "-a 256" ] || exit 9\nshift 2\nexec sha256sum "$@"\n' > "$tmp/bin/shasum"
    PATH="$PATH:$tmp/bin"
fi
chmod +x "$tmp/bin/"*
git -C "$src" init -q -b main .
git -C "$src" commit -q --allow-empty -m base
BASE="$(git -C "$src" rev-parse HEAD)"
git -C "$src" commit -q --allow-empty -m "chore(release): v$V"
git -C "$src" tag "v$V"
printf 'the setup' > "$tmp/setup.bytes"
cp "$tmp/setup.bytes" "$src/dist-windows/$SETUP_NAME"
(cd "$src/dist-windows" && shasum -a 256 "$SETUP_NAME" > SHA256SUMS-windows-x86_64.txt)
SHA="$(shasum -a 256 "$tmp/setup.bytes" | awk '{print $1}')"
printf '{"version": "%s", "platforms": {"windows-x86_64": {"url": "https://x.invalid/%s", "signature": "s", "k2_signatures": {"K": "s"}}}}\n' \
    "$V" "$SETUP_NAME" > "$tmp/latest.json"

# status <windows true|false> <valid> <ac on> <installer sha the session signed> <asset>...
status() {
    python3 -I - "$T/status.json" "$BASE" "$@" <<'PY'
import json, sys
out, base, win, valid, ac, sha = sys.argv[1:7]
t = lambda x: x == "true"
s = {"base_commit": base, "assets": sorted(sys.argv[7:]), "windows": t(win), "valid": t(valid),
     "ac_signed": {"installer": [{"in": "0", "out": [sha]}]} if sha else {}}
json.dump({"approval": "on", "ac_enabled": t(ac), "approvers": {"sa1": ["phone"], "legacy": False}, "session": s}, open(out, "w"))
PY
}
# go: one run, answering the version. Sets RC, OUT.
go() {
    : > "$T/calls"
    RC=0
    OUT="$(printf '%s\n' "$V" | PATH="$tmp/bin:$PATH" /bin/bash "$src/scripts/windows-sign-after-release.sh" "$V" 2>&1)" || RC=$?
}
ok() { if [ "$RC" = "$2" ]; then pass "$1"; else fail "$1" "exit $RC, wanted $2: $OUT"; fi; }
called() { if grep -qF -- "$2" "$T/calls"; then pass "$1"; else fail "$1" "no '$2' in: $(cat "$T/calls")"; fi; }
not_called() { if grep -qF -- "$2" "$T/calls"; then fail "$1" "'$2' in: $(cat "$T/calls")"; else pass "$1"; fi; }
says() { if grep -qF -- "$2" <<<"$OUT"; then pass "$1"; else fail "$1" "no '$2' in: $OUT"; fi; }
not_says() { if grep -qF -- "$2" <<<"$OUT"; then fail "$1" "$OUT"; else pass "$1"; fi; }
REST=(K5.app.tar.gz k2-daemon-macos-aarch64 k2-daemon-linux-x86_64)
echo v9.9.8 > "$T/latest-tag"

echo "== release.sh's own session covers Windows =="
status true true true "$SHA" "${REST[@]}" setup.exe "$SETUP_NAME"
go
ok "exit 0" 0
says "says it uses that session" "it covers the Windows setup"
not_called "no second approval" "APPROVAL"
[ "$(grep -nE 'patch --sign-only|release upload|patch --from-signed' "$T/calls" | sed 's/^[0-9]*://; s/gh release upload.*/upload/' | tr '\n' ' ')" = "patch --sign-only upload patch --from-signed " ] \
    && pass "signed, then uploaded, then latest.json" || fail "order" "$(cat "$T/calls")"
called "the notes edit keeps the release off Latest" "gh release edit v$V"
grep 'gh release edit' "$T/calls" | grep -qF -- '--latest=false' && pass "…with --latest=false" || fail "latest flag" "$(grep edit "$T/calls")"
not_says "not held: no word about a hold record" "is held"

echo "== a session that doesn't cover it asks =="
status false true true "$SHA" "${REST[@]}"; go
called "no Windows in it: one approval, for the two Windows names" "1 1   setup.exe $SETUP_NAME"
status true false true "$SHA" "${REST[@]}" setup.exe "$SETUP_NAME"; go
called "expired: one approval" "APPROVAL"
status true true true "$SHA" "${REST[@]}" setup.exe "K2_${V}_x64-setup.exe"; go
called "another setup's name in it: one approval" "APPROVAL"
touch "$T/declined"; status false true true "$SHA" "${REST[@]}"; go; rm "$T/declined"
ok "declined: exit 1" 1
not_called "…and nothing uploaded" "release upload"

echo "== bytes the session never signed =="
status true true true "$(printf 'f%.0s' {1..64})" "${REST[@]}" setup.exe "$SETUP_NAME"; go
ok "refused" 1
says "says to build inside the session" "this signing session never signed these setup bytes"
not_called "nothing uploaded" "release upload"
status true true false "" "${REST[@]}" setup.exe "$SETUP_NAME"; go
ok "code signing off: the unsigned setup goes up as before" 0

echo "== GitHub's Latest =="
status true true true "$SHA" "${REST[@]}" setup.exe "$SETUP_NAME"
echo "v$V" > "$T/latest-tag"; go
called "the release is Latest: the edit runs" "gh release edit v$V"
grep 'gh release edit' "$T/calls" | grep -qF -- '--latest' && fail "it changed Latest" "$(grep edit "$T/calls")" || pass "…and leaves Latest alone"
touch "$T/no-latest"; go; rm "$T/no-latest"
ok "Latest unknown: the rest still happens" 0
not_called "…but the notes are left alone" "gh release edit"
says "…and it says so" "were not edited"

echo "== a held release =="
mkdir -p "$HOME/k2-release-audit/$V/hold" && echo '{}' > "$HOME/k2-release-audit/$V/hold/hold.json"
go
says "it names the re-record command" "bash scripts/release-promote.sh $V --record"

echo
echo "windows-sign-after-release: $pass passed, $fail failed"
[ "$fail" = 0 ]
