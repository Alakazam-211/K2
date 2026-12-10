#!/usr/bin/env bash
# scripts/updater-key-ceremony.sh pubkeys writes our brands' [update] keys
# with the other verifier copies (plan-release-from-m5 C1): brand_keys.rs
# stops the build unless brand/k2, brand/k5 and brand/k5-preview list exactly
# UPDATER_KEYS, in order. Fake keys only (random "Ed"+id+key lines nobody
# can sign for), in a fixture copy of the real files; also the real tree,
# --dry-run only. Loud, no skips, no cargo. Needs python3 3.11+ (tomllib).
#   bash tests/packaging/updater-key-ceremony-brands.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CER="$ROOT/scripts/updater-key-ceremony.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '%s\n' "$2" | sed 's/^/        /' >&2; fail=$((fail + 1)); }
tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-cer-brands.XXXXXX")"
trap 'rm -rf "$tmp"' EXIT
export PYTHONDONTWRITEBYTECODE=1
python3 -I -c 'import tomllib' || { echo "FAIL: python3 has no tomllib (3.11+ needed)" >&2; exit 1; }

FILES="crates/k2-release-keys/src/lib.rs cli/k2 cli/src/daemon-install.sh scripts/install-daemon.sh src-tauri/tauri.conf.json brand/k2/brand.toml brand/k5/brand.toml brand/k5-preview/brand.toml crates/k2-brand/src/ours.rs"
SRC="$tmp/src"
for f in $FILES; do mkdir -p "$SRC/$(dirname "$f")"; cp "$ROOT/$f" "$SRC/$f"; done
cp -R "$SRC" "$tmp/orig"
fake() { python3 -I -c 'import base64, secrets; print(base64.b64encode(b"Ed" + secrets.token_bytes(40)).decode())'; }
F2="$(fake)"; F2B="$(fake)"; F3="$(fake)"
# The real list since 0.47.4: U2 (z3mbpZ) and U2b (the M5) primary, U3 backup.
REAL_KEYS="$(sed -n 's/^ *public_key_b64: "\(.*\)",$/\1/p' "$ROOT/crates/k2-release-keys/src/lib.rs")"
[ "$(printf '%s\n' "$REAL_KEYS" | grep -c .)" = 3 ] && [ "$(printf '%s\n' "$REAL_KEYS" | sort -u | grep -c .)" = 3 ] \
    || { echo "FAIL: lib.rs should list exactly three distinct update keys (U2, U2b, U3), got:" >&2; printf '%s\n' "$REAL_KEYS" >&2; exit 1; }
REAL_U2="$(printf '%s\n' "$REAL_KEYS" | sed -n 1p)"
REAL_U2B="$(printf '%s\n' "$REAL_KEYS" | sed -n 2p)"
REAL_U3="$(printf '%s\n' "$REAL_KEYS" | sed -n 3p)"

# consistent <label> <key lines...>: every copy carries exactly these keys,
# in order, the last as backup; each brand equals lib.rs (brand_keys.rs's
# rule); outside the key list each brand file is byte-for-byte the original.
consistent() {
    local label="$1"; shift
    if python3 -I - "$SRC" "$tmp/orig" "$@" <<'PY' >"$tmp/check.out" 2>&1; then
import base64, json, re, sys, tomllib
root, orig, lines = sys.argv[1], sys.argv[2], sys.argv[3:]
kid = lambda l: base64.b64decode(l)[2:10][::-1].hex().upper()
want = [("backup" if i == len(lines) - 1 else "primary", kid(l), l) for i, l in enumerate(lines)]
src = open(root + "/crates/k2-release-keys/src/lib.rs").read()
block = src[src.index("// BEGIN UPDATER_KEYS"):src.index("// END UPDATER_KEYS")]
lib = re.findall(r'role: "([a-z]+)",\s*key_id: "([0-9A-F]{16})",\s*public_key_b64: "([^"]+)"', block)
assert lib == want, ("lib.rs", lib)
for b in ("k2", "k5", "k5-preview"):
    rel = "brand/%s/brand.toml" % b
    t = open(root + "/" + rel).read()
    keys = tomllib.loads(t)["update"]["keys"]
    assert [(k["role"], k["key_id"], k["pubkey"]) for k in keys] == lib, (rel, keys)
    strip = lambda s: re.sub(r'(?ms)^\[update\]\nkeys = \[\n.*?^\]\n', "[update]\n<keys>\n", s)
    assert strip(t) == strip(open(orig + "/" + rel).read()), (rel, "changed outside [update] keys")
for f, var in (("cli/k2", "_DAEMON_UPDATE_PUBKEYS"), ("cli/src/daemon-install.sh", "_DAEMON_UPDATE_PUBKEYS"),
               ("scripts/install-daemon.sh", "K2_DAEMON_PUBKEYS")):
    got = re.findall(r'^%s="([^"]*)"$' % var, open(root + "/" + f).read(), re.M)
    assert got == [" ".join(lines)], (f, got)
pk = json.load(open(root + "/src-tauri/tauri.conf.json"))["plugins"]["updater"]["pubkey"]
assert base64.b64decode(pk).decode().splitlines() == ["untrusted comment: minisign public key: %s" % kid(lines[0]), lines[0]]
PY
        pass "$label"
    else
        fail "$label" "$(cat "$tmp/check.out")"
    fi
}
same_as() { # <dir>: the fixture's files equal <dir>'s, byte for byte
    local f
    for f in $FILES; do cmp -s "$SRC/$f" "$1/$f" || { echo "$f differs"; return 1; }; done
}
cer() { bash "$CER" pubkeys "$@" >"$tmp/cer.out" 2>&1; }

echo "== the real tree already carries what pubkeys writes for U2 U2b U3 (dry run) =="
if cer --dry-run "$REAL_U2" "$REAL_U2B" "$REAL_U3" && grep -q "nothing to change" "$tmp/cer.out"; then
    pass "pubkeys --dry-run <U2> <U2b> <U3> on the repo: nothing to change (every copy, brands included, is in its format)"
else fail "real tree" "$(cat "$tmp/cer.out")"; fi

echo "== three fake keys (U2, U2b, U3) =="
if cer --root "$SRC" --dry-run "$F2" "$F2B" "$F3" && grep -q "dry run: 8 of 8 copies would change" "$tmp/cer.out" \
    && [ "$(grep -c '^+++ b/' "$tmp/cer.out")" = 8 ] && grep -q '^+++ b/brand/k5-preview/brand.toml' "$tmp/cer.out" && same_as "$tmp/orig" >/dev/null; then
    pass "--dry-run: a diff for all 8 copies (the three brands included), nothing written"
else fail "dry run" "$(tail -5 "$tmp/cer.out"; same_as "$tmp/orig")"; fi
if cer --root "$SRC" "$F2" "$F2B" "$F3"; then pass "pubkeys <F2> <F2b> <F3>: written"; else fail "3-key run" "$(cat "$tmp/cer.out")"; fi
consistent "lib.rs, cli/k2 + its part, install-daemon.sh, tauri.conf.json and all three brand.toml agree: F2, F2b primary, F3 backup" "$F2" "$F2B" "$F3"
cp -R "$SRC" "$tmp/three"
if cer --root "$SRC" "$F2" "$F2B" "$F3" && grep -q "nothing to change" "$tmp/cer.out" && same_as "$tmp/three" >/dev/null; then
    pass "a second identical run: succeeds, changes nothing (idempotent)"
else fail "idempotent" "$(cat "$tmp/cer.out")"; fi
if cer --root "$SRC" --dry-run "$F2" "$F2B" "$F3" && grep -q "nothing to change" "$tmp/cer.out"; then
    pass "--dry-run on a written tree: nothing to change"
else fail "dry run after" "$(cat "$tmp/cer.out")"; fi

echo "== two keys again =="
if cer --root "$SRC" "$F2" "$F3"; then pass "pubkeys <F2> <F3>: written"; else fail "2-key run" "$(cat "$tmp/cer.out")"; fi
consistent "every copy is back to two keys (F2 primary, F3 backup), F2b gone from all of them" "$F2" "$F3"
grep -rqF -- "$F2B" "$SRC" && fail "F2b left behind" "$(grep -rlF -- "$F2B" "$SRC")" || pass "F2b is in no file"
if cer --root "$SRC" "$REAL_U2" "$REAL_U2B" "$REAL_U3" && same_as "$tmp/orig"; then
    pass "pubkeys <real U2> <real U2b> <real U3> restores every file byte for byte"
else fail "restore" "$(cat "$tmp/cer.out"; same_as "$tmp/orig")"; fi

echo "== refusals write nothing =="
cp -R "$SRC" "$tmp/before"
cp "$SRC/brand/k5/brand.toml" "$tmp/k5.toml"
python3 -I - "$SRC/brand/k5/brand.toml" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
assert s.count("[update]\nkeys = [\n") == 1
open(p, "w").write(s.replace("[update]\nkeys = [\n", "[update]\n# a comment in the way\nkeys = [\n"))
PY
cp "$SRC/brand/k5/brand.toml" "$tmp/k5.broken"
if cer --root "$SRC" "$F2" "$F2B" "$F3"; then fail "a brand whose [update] isn't the expected shape" "accepted"
elif grep -q "brand/k5/brand.toml must hold one \[update\] table" "$tmp/cer.out" && cmp -s "$tmp/before/crates/k2-release-keys/src/lib.rs" "$SRC/crates/k2-release-keys/src/lib.rs" \
    && cmp -s "$tmp/before/brand/k2/brand.toml" "$SRC/brand/k2/brand.toml"; then
    pass "a brand whose [update] keys list can't be found: refused by name, and no other copy was written"
else fail "odd brand" "$(cat "$tmp/cer.out")"; fi
cp "$tmp/k5.toml" "$SRC/brand/k5/brand.toml"
mv "$SRC/brand/k5-preview/brand.toml" "$tmp/k5p.toml"
if cer --root "$SRC" "$F2" "$F2B" "$F3"; then fail "a missing brand file" "accepted"
elif grep -q "brand/k5-preview/brand.toml is missing" "$tmp/cer.out" && cmp -s "$tmp/before/crates/k2-release-keys/src/lib.rs" "$SRC/crates/k2-release-keys/src/lib.rs"; then
    pass "one of our brands missing: refused, nothing written"
else fail "missing brand" "$(cat "$tmp/cer.out")"; fi
mv "$tmp/k5p.toml" "$SRC/brand/k5-preview/brand.toml"
same_as "$tmp/orig" >/dev/null && pass "the fixture is the original again" || fail "fixture restore" "$(same_as "$tmp/orig")"

echo
echo "updater-key-ceremony-brands.sh: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
