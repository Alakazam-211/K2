#!/usr/bin/env bash
# scripts/successor-block.py (the release side of the successor signal):
# the canonical bytes equal the fixture the Rust verifier is pinned to,
# bad blocks are refused, embed keeps the rest of the manifest, and the
# signer's evidence rule (scripts/k2sign/k2sign.py successor_evidence)
# takes exactly what the script makes. No key, no network.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PY="$ROOT/scripts/successor-block.py"
FIX="$ROOT/crates/k2-release-keys/tests/fixtures/successor"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

# 1. Canonical bytes = the fixture (the Rust test reads the same file).
python3 -I "$PY" canonical "$FIX/block.json" > "$T/canon"
cmp -s "$T/canon" "$FIX/block.canonical" || fail "canonical bytes differ from $FIX/block.canonical"

# 2. Refusals (exit 1, one line).
bad() {
    local why="$1" json="$2"
    printf '%s' "$json" > "$T/bad.json"
    if python3 -I "$PY" canonical "$T/bad.json" > /dev/null 2> "$T/err"; then
        fail "$why: accepted"
    fi
    [ "$(wc -l < "$T/err" | tr -d ' ')" = 1 ] || fail "$why: not one line: $(cat "$T/err")"
}
base='"name":"K5","version":"0.47.0","bundleId":"dev.k5.app"'
plat='"platforms":{"darwin-aarch64":{"url":"https://github.com/Alakazam-211/K5/releases/download/v0.47.0/K5.dmg","signature":"dW50cnVzdGVkIGNvbW1lbnQ6IHgK"}}'
bad "http whyUrl"       "{$base,\"whyUrl\":\"http://k5.dev/x\",$plat}"
bad "off-list whyUrl"   "{$base,\"whyUrl\":\"https://evil.example/x\",$plat}"
bad "subdomain whyUrl"  "{$base,\"whyUrl\":\"https://box.k5.dev/x\",$plat}"
bad "other github org"  "{$base,\"whyUrl\":\"https://k5.dev/x\",\"platforms\":{\"darwin-aarch64\":{\"url\":\"https://github.com/someone/K5.dmg\",\"signature\":\"dW50cnVzdGVkIGNvbW1lbnQ6IHgK\"}}}"
bad "float"             "{$base,\"whyUrl\":\"https://k5.dev/x\",\"notBefore\":1.5,$plat}"
bad "pre-signed"        "{$base,\"whyUrl\":\"https://k5.dev/x\",$plat,\"k2_signatures\":{}}"
bad "no platforms"      "{$base,\"whyUrl\":\"https://k5.dev/x\"}"
bad "bad version"       "{\"name\":\"K5\",\"version\":\"0.47\",\"bundleId\":\"dev.k5.app\",\"whyUrl\":\"https://k5.dev/x\",$plat}"
bad "raw signature"     "{$base,\"whyUrl\":\"https://k5.dev/x\",\"platforms\":{\"darwin-aarch64\":{\"url\":\"https://k5.dev/K5.dmg\",\"signature\":\"not base64!\"}}}"
# minFrom is required and at least the bridge; minReceiver is a version.
good="{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"0.46.20\",$plat}"
printf '%s' "$good" > "$T/good.json"
python3 -I "$PY" canonical "$T/good.json" > /dev/null || fail "a minimal block with minFrom 0.46.20 was refused"
bad "no minFrom"        "{$base,\"whyUrl\":\"https://k5.dev/x\",$plat}"
bad "minFrom below"     "{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"0.46.19\",$plat}"
bad "minReceiver v"     "{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"0.46.20\",\"minReceiver\":\"v0.47.0\",$plat}"
bad "minReceiver zero"  "{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"0.46.20\",\"minReceiver\":\"0.47.0-01\",$plat}"
bad "minReceiver int"   "{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"0.46.20\",\"minReceiver\":47,$plat}"
for ok in 0.47.0 0.47.0-rc.3 1.0.0-alpha.beta-1+build.7; do
    printf '%s' "{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"0.46.20\",\"minReceiver\":\"$ok\",$plat}" > "$T/ok.json"
    python3 -I "$PY" canonical "$T/ok.json" > /dev/null || fail "minReceiver $ok was refused"
done

# 3. embed: the block goes in with k2_signatures, every other key stays.
printf '{"version":"0.46.16","notes":"K2 v0.46.16","platforms":{"darwin-aarch64":{"url":"u","signature":"s","k2_signatures":{"AAAAAAAAAAAAAAAA":"x"}}}}' > "$T/latest.json"
printf 'untrusted comment: signature from K2 update key\nRUQ=\ntrusted comment: timestamp:1\tfile:k2-successor.json\tversion:0.46.16\nAA==\n' > "$T/sig"
python3 -I "$PY" embed "$T/latest.json" "$FIX/block.json" 0123456789ABCDEF "$T/sig"
python3 -I - "$T/latest.json" "$T/sig" "$FIX/block.canonical" <<'PY' || fail "embed result"
import base64, json, sys
m = json.load(open(sys.argv[1]))
assert m["version"] == "0.46.16" and m["notes"] == "K2 v0.46.16", m
assert m["platforms"]["darwin-aarch64"]["k2_signatures"] == {"AAAAAAAAAAAAAAAA": "x"}, m
s = dict(m["successor"])
sigs = s.pop("k2_signatures")
assert base64.b64decode(sigs["0123456789ABCDEF"]) == open(sys.argv[2], "rb").read()
canon = json.dumps(s, sort_keys=True, separators=(",", ":"), ensure_ascii=True)
assert canon == open(sys.argv[3]).read(), "the embedded block's canonical bytes are the signed file's"
PY
python3 -I "$PY" embed "$T/latest.json" "$FIX/block.json" lowercase0000000 "$T/sig" 2>/dev/null && fail "a bad key id was accepted"

# 4. The signer's evidence rule takes the canonical file, refuses others.
python3 -I - "$ROOT/scripts/k2sign/k2sign.py" "$T/canon" "$FIX/block.json" <<'PY' || fail "k2sign successor_evidence"
import importlib.util, sys
spec = importlib.util.spec_from_file_location("k2sign", sys.argv[1])
k = importlib.util.module_from_spec(spec)
spec.loader.exec_module(k)
k.successor_evidence("u2", sys.argv[2])
for slot, path, why in (("u1", sys.argv[2], "U2 only"), ("u2", sys.argv[3], "not canonical")):
    try:
        k.successor_evidence(slot, path)
    except k.Refused:
        continue
    sys.exit("accepted: " + why)
assert not k.successor_url_ok("https://box.k5.dev/x") and k.successor_url_ok("https://k5.dev/x")
# A canonical block whose minReceiver isn't a version is refused too.
import json, os, tempfile
b = json.loads(open(sys.argv[2]).read())
b["minReceiver"] = "v0.47.0"
fd, bad = tempfile.mkstemp()
os.write(fd, json.dumps(b, sort_keys=True, separators=(",", ":"), ensure_ascii=True).encode())
os.close(fd)
try:
    k.successor_evidence("u2", bad)
    sys.exit("accepted: a minReceiver that isn't a version")
except k.Refused:
    pass
finally:
    os.remove(bad)
PY
grep -q '^assets.u2 = .* k2-successor.json$' "$ROOT/scripts/k2sign/policy" || fail "the signer policy can't sign k2-successor.json with U2"
grep -q '^assets.u1 = .*k2-successor.json' "$ROOT/scripts/k2sign/policy" && fail "k2-successor.json must not be signable with U1"
echo "ok: successor-block (canonical = fixture, refusals, embed, signer evidence)"
