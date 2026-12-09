#!/usr/bin/env bash
# scripts/lib/sign-updater.sh: a Mac signs a release only with a key the
# PREVIOUS published release already trusts (plan-release-from-m5 C3).
# k2u_device_primary <version> (what k2u_sign and k2u_preflight call)
# refuses when this Mac's primary isn't in UPDATER_KEYS at the highest vX.Y.Z
# tag below <version>: "installs on <prev> don't trust <key> yet; release
# from z3mbpZ". K2_UPDATER_ALLOW_UNTRUSTED_PRIMARY=1 overrides.
#
# How: a throwaway git repo with two tagged lib.rs versions (v1.0.0 trusts
# A + C; v1.0.1 adds B, like U2b joining U2 + U3), fake keys only, the
# keychain backend with K2_UPDATER_U2_PUB naming this Mac's key. No signing,
# no keychain, no network. Loud, no skips.
#   bash tests/packaging/updater-prev-trust.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
LIB="$ROOT/scripts/lib/sign-updater.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '%s\n' "$2" | sed 's/^/        /' >&2; fail=$((fail + 1)); }
tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-prev-trust.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
export PYTHONDONTWRITEBYTECODE=1
command -v minisign >/dev/null || { echo "FAIL: minisign is needed (k2u_preflight checks its version)" >&2; exit 1; }
unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD K2_UPDATER_ALLOW_UNTRUSTED_PRIMARY K2_UPDATER_TAG_REPO || true

fake() { python3 -I -c 'import base64, secrets; print(base64.b64encode(b"Ed" + secrets.token_bytes(40)).decode())'; }
kid() { python3 -I -c 'import base64,sys; print(base64.b64decode(sys.argv[1])[2:10][::-1].hex().upper())' "$1"; }
A="$(fake)"; B="$(fake)"; C="$(fake)"
B_ID="$(kid "$B")"

REPO="$tmp/repo"
mkdir -p "$REPO/crates/k2-release-keys/src"
librs() { # <primary lines...> <backup line>
    local n=$# i=0 l role
    {
        echo '// BEGIN UPDATER_KEYS'
        echo 'pub const UPDATER_KEYS: &[TrustedKey] = &['
        for l in "$@"; do
            i=$((i + 1)); role=primary; [ "$i" -eq "$n" ] && role=backup
            printf '    TrustedKey {\n        role: "%s",\n        key_id: "%s",\n        public_key_b64: "%s",\n    },\n' "$role" "$(kid "$l")" "$l"
        done
        echo '];'
        echo '// END UPDATER_KEYS'
        echo 'pub const LEGACY_UPDATER_KEY_B64: &str = "unused";'
    } >"$REPO/crates/k2-release-keys/src/lib.rs"
}
g() { git -C "$REPO" -c user.name=test -c user.email=test@example.invalid -c commit.gpgsign=false -c tag.gpgsign=false "$@" >/dev/null; }
g init -q
librs "$A" "$C"; g add -A; g commit -q -m one; g tag v1.0.0
# A tag that isn't x.y.z is never "the previous release".
g tag v1.0.0-rc9; g tag k2-feed
librs "$A" "$B" "$C"; g add -A; g commit -q -m two; g tag v1.0.1

export K2_SIGNER=keychain K2_UPDATER_SRC_ROOT="$REPO" K2_UPDATER_TAG_REPO="$REPO" HOME="$tmp/home"
mkdir -p "$HOME"
lib() { bash -c 'source "$1"; shift; "$@"' _ "$LIB" "$@" >"$tmp/out" 2>&1; }

echo "== this Mac's key is B (U2b), which joins in v1.0.1 =="
export K2_UPDATER_U2_PUB="$B"
if lib k2u_device_primary 1.0.1; then fail "signing 1.0.1 with B (v1.0.0 doesn't trust B)" "accepted: $(cat "$tmp/out")"
elif grep -qF "installs on 1.0.0 don't trust $B_ID yet; release from z3mbpZ" "$tmp/out"; then
    pass "1.0.1 (the release that ships B): refused, 'installs on 1.0.0 don't trust $B_ID yet; release from z3mbpZ'"
else fail "refusal message" "$(cat "$tmp/out")"; fi
if lib k2u_device_primary 1.0.2 && [ "$(cat "$tmp/out")" = "$B" ]; then pass "1.0.2: the previous release (v1.0.1) trusts B: B it is"
else fail "1.0.2 with B" "$(cat "$tmp/out")"; fi
if lib k2u_device_primary 1.0.0; then fail "1.0.0 with B (prev: none)" "accepted"
elif grep -q "no release tag below 1.0.0" "$tmp/out"; then pass "no x.y.z tag below the version (rc and k2-feed tags don't count): refused, says so"
else fail "no prev tag" "$(cat "$tmp/out")"; fi
if lib k2u_preflight 1.0.1; then fail "k2u_preflight 1.0.1 with B" "accepted"
elif grep -qF "installs on 1.0.0 don't trust $B_ID yet" "$tmp/out"; then pass "k2u_preflight 1.0.1 (release.sh Step 0.45, before any build) refuses the same way"
else fail "preflight refusal" "$(cat "$tmp/out")"; fi
if K2_UPDATER_ALLOW_UNTRUSTED_PRIMARY=1 lib k2u_device_primary 1.0.1 && grep -qF "$B" "$tmp/out" && grep -q "WARNING: installs on 1.0.0 don't trust $B_ID yet" "$tmp/out"; then
    pass "K2_UPDATER_ALLOW_UNTRUSTED_PRIMARY=1: allowed, with a warning"
else fail "override" "$(cat "$tmp/out")"; fi
if lib k2u_device_primary && [ "$(cat "$tmp/out")" = "$B" ]; then pass "no version (a key-id lookup, not a signature): no previous-release check"
else fail "no version" "$(cat "$tmp/out")"; fi

echo "== this Mac's key is A (U2), trusted all along =="
export K2_UPDATER_U2_PUB="$A"
if lib k2u_device_primary 1.0.1 && [ "$(cat "$tmp/out")" = "$A" ]; then pass "1.0.1 with A: allowed (v1.0.0 trusts A)"
else fail "A" "$(cat "$tmp/out")"; fi

echo "== where the tags come from =="
export K2_UPDATER_U2_PUB="$B"
if env -u K2_UPDATER_TAG_REPO bash -c 'source "$1"; k2u_device_primary 1.0.1' _ "$LIB" >"$tmp/out" 2>&1; then
    pass "a test's fixture tree (K2_UPDATER_SRC_ROOT) without K2_UPDATER_TAG_REPO: no tag check (release.sh refuses that seam)"
else fail "fixture without tag repo" "$(cat "$tmp/out")"; fi
NOTGIT="$tmp/notgit"; mkdir -p "$NOTGIT"
if K2_UPDATER_TAG_REPO="$NOTGIT" lib k2u_device_primary 1.0.2; then fail "a tag repo that isn't git" "accepted"
elif grep -q "can't list the release tags" "$tmp/out"; then pass "a tag repo that isn't a git repo: refused (never a silent pass)"
else fail "not git" "$(cat "$tmp/out")"; fi
python3 -I - "$LIB" <<'PY' && pass "production (no K2_UPDATER_SRC_ROOT) always checks, against this checkout; k2u_sign passes its version to k2u_pubkey" || fail "wiring" "see $LIB"
import sys
s = open(sys.argv[1]).read()
f = s[s.index("k2u_prev_trust_repo() {"):]
f = f[:f.index("\n}\n")]
assert 'if [ -n "${K2_UPDATER_SRC_ROOT:-}" ]; then printf \'%s\' "${K2_UPDATER_TAG_REPO:-}"; else printf \'%s\' "$K2U_SRC_ROOT"; fi' in f, f
assert 'pub="$(k2u_pubkey "$slot" "$version")"' in s
assert 'u2) k2u_device_primary "${2:-}" ;;' in s
PY

echo
echo "updater-prev-trust.sh: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
