#!/usr/bin/env bash
# scripts/successor-block.py (the release side of the successor signal):
# the canonical bytes equal the fixture the Rust verifier is pinned to,
# bad blocks are refused, embed keeps the rest of the manifest, and the
# signer's evidence rule (scripts/k2sign/k2sign.py successor_evidence)
# takes exactly what the script makes. No key, no network.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
PY="$ROOT/scripts/successor-block.py"
K2SIGN_PY="${K2SIGN_PY:-$ROOT/scripts/k2sign/k2sign.py}"
FIX="$ROOT/crates/k2-release-keys/tests/fixtures/successor"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
fail() { echo "FAIL: $*" >&2; exit 1; }

# The bridge from its one place (the script reads the same file): a block's
# minFrom must be at least it. The Rust verifier's fixture keeps its own
# minFrom (the verifier never reads the bridge), so this test works on a
# copy whose minFrom is today's bridge, in block.json and block.canonical
# alike; the rest of the bytes stay the fixture's.
BRIDGE="$(grep -v '^[[:space:]]*#' "$ROOT/brand/k2-bridge-version.txt" | grep -v '^[[:space:]]*$' | head -n 1 | tr -d ' ')"
printf '%s\n' "$BRIDGE" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || fail "brand/k2-bridge-version.txt names no x.y.z"
BELOW="$(python3 -I -c 'import sys; a, b, c = map(int, sys.argv[1].split(".")); print("%d.%d.%d" % ((a, b, c - 1) if c else (a, b - 1, 99) if b else (a - 1, 99, 99)))' "$BRIDGE")"
FIXMIN="$(sed -n 's/.*"minFrom":"\([0-9.]*\)".*/\1/p' "$FIX/block.canonical")"
[ -n "$FIXMIN" ] || fail "the fixture's block.canonical has no minFrom"
mkdir "$T/fixture"
sed "s/\"minFrom\": \"$FIXMIN\"/\"minFrom\": \"$BRIDGE\"/" "$FIX/block.json" > "$T/fixture/block.json"
sed "s/\"minFrom\":\"$FIXMIN\"/\"minFrom\":\"$BRIDGE\"/" "$FIX/block.canonical" > "$T/fixture/block.canonical"
grep -q "\"minFrom\": \"$BRIDGE\"" "$T/fixture/block.json" && grep -q "\"minFrom\":\"$BRIDGE\"" "$T/fixture/block.canonical" \
    || fail "the fixture copy doesn't carry minFrom $BRIDGE"
FIX="$T/fixture"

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
good="{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"$BRIDGE\",$plat}"
printf '%s' "$good" > "$T/good.json"
python3 -I "$PY" canonical "$T/good.json" > /dev/null || fail "a minimal block with minFrom $BRIDGE (the bridge) was refused"
bad "no minFrom"        "{$base,\"whyUrl\":\"https://k5.dev/x\",$plat}"
bad "minFrom below"     "{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"$BELOW\",$plat}"
bad "minReceiver v"     "{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"$BRIDGE\",\"minReceiver\":\"v0.47.0\",$plat}"
bad "minReceiver zero"  "{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"$BRIDGE\",\"minReceiver\":\"0.47.0-01\",$plat}"
bad "minReceiver int"   "{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"$BRIDGE\",\"minReceiver\":47,$plat}"
for ok in 0.47.0 0.47.0-rc.3 1.0.0-alpha.beta-1+build.7; do
    printf '%s' "{$base,\"whyUrl\":\"https://k5.dev/x\",\"minFrom\":\"$BRIDGE\",\"minReceiver\":\"$ok\",$plat}" > "$T/ok.json"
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
python3 -I - "$K2SIGN_PY" "$T/canon" "$FIX/block.json" <<'PY' || fail "k2sign successor_evidence"
import importlib.util, sys
spec = importlib.util.spec_from_file_location("k2sign", sys.argv[1])
k = importlib.util.module_from_spec(spec)
spec.loader.exec_module(k)
k.successor_shape("u2", sys.argv[2])
for slot, path, why in (("u1", sys.argv[2], "U2 only"), ("u2", sys.argv[3], "not canonical")):
    try:
        k.successor_shape(slot, path)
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
    k.successor_shape("u2", bad)
    sys.exit("accepted: a minReceiver that isn't a version")
except k.Refused:
    pass
finally:
    os.remove(bad)
PY
# 5. What a note may say (k2sign successor_note_problems): every K2 that
# verifies a note keeps its minReceiver as the handover floor for good, so
# the signer checks the fields it would otherwise trust. A throwaway key
# stands in for U2 (minisign makes the platform signatures).
command -v minisign >/dev/null || fail "minisign is needed for the note checks"
minisign -G -W -p "$T/u2.pub" -s "$T/u2.key" >/dev/null 2>&1
minisign -G -W -p "$T/x.pub" -s "$T/x.key" >/dev/null 2>&1
echo dmg > "$T/dmg"
tcsig() { minisign -S -s "$T/$1.key" -m "$T/dmg" -x "$T/$2" -t "timestamp:1"$'\t'"file:$3"$'\t'"version:$4" >/dev/null 2>&1 </dev/null; }
tcsig u2 good.sig K5_0.47.0_aarch64.dmg 0.47.0
tcsig x other-key.sig K5_0.47.0_aarch64.dmg 0.47.0
tcsig u2 other-file.sig K5.app.tar.gz 0.47.0
tcsig u2 other-version.sig K5_0.47.0_aarch64.dmg 0.47.1
minisign -S -l -s "$T/u2.key" -m "$T/dmg" -x "$T/legacy.sig" -t "timestamp:1"$'\t'"file:K5_0.47.0_aarch64.dmg"$'\t'"version:0.47.0" >/dev/null 2>&1 </dev/null
BRIDGE_VERSION="$BRIDGE" python3 -I - "$K2SIGN_PY" "$T" "$(sed -n 2p "$T/u2.pub")" <<'PY' || fail "k2sign successor_note_problems"
import base64, importlib.util, os, sys
spec = importlib.util.spec_from_file_location("k2sign", sys.argv[1])
k = importlib.util.module_from_spec(spec)
spec.loader.exec_module(k)
T, pub = sys.argv[2], sys.argv[3]
kid = k.b64_key_id(pub)
apps = {"K2.app.tar.gz": {"name": "K2", "id": "dev.k2.app", "cli": None},
        "K5.app.tar.gz": {"name": "K5", "id": "dev.k5.app", "cli": "dev.k5.app.cli"}}
NOW = 1900000000
sig = lambda f: base64.b64encode(open("%s/%s" % (T, f), "rb").read()).decode()
def note(**ch):
    b = {"name": "K5", "version": "0.47.0", "bundleId": "dev.k5.app", "whyUrl": "https://k5.dev/k2-to-k5",
         "minFrom": os.environ["BRIDGE_VERSION"], "minReceiver": "0.47.0", "notBefore": NOW + 48 * 3600,
         "platforms": {"darwin-aarch64": {"url": "https://k5.dev/download/v0.47.0/K5_0.47.0_aarch64.dmg",
                                          "signature": sig("good.sig")}}}
    for key, v in ch.items():
        if key.startswith("p_"):
            b["platforms"]["darwin-aarch64"][key[2:]] = v
        elif v is None:
            b.pop(key)
        else:
            b[key] = v
    return b
def probs(b, apps=apps, succ="dev.k5.app"):
    return k.successor_note_problems(b, NOW, kid, apps, succ)
assert probs(note()) == [], probs(note())
assert probs(note(minReceiver=None)) == [], "minReceiver absent is fine"
assert probs(note(notBefore=NOW + 10 * 60)) == [], probs(note(notBefore=NOW + 10 * 60))  # exactly the 10 min lead is enough
gh = "https://github.com/Alakazam-211/K2/releases/download/v0.47.0/K5_0.47.0_aarch64.dmg"
assert probs(note(p_url=gh)) == [], "the old repo path is fine"
cases = [
    ("minReceiver above the version", note(minReceiver="999999999.0.0"), "minReceiver"),
    ("minReceiver below the version", note(minReceiver="0.47.0-rc.1"), "minReceiver"),
    ("no notBefore", note(notBefore=None), "no notBefore"),
    ("notBefore under 10 min", note(notBefore=NOW + 9 * 60), "less than 10 min"),
    ("notBefore one second under 10 min", note(notBefore=NOW + 10 * 60 - 1), "less than 10 min"),
    ("notBefore not an integer", note(notBefore=True), "no notBefore"),
    ("bundleId not K5's", note(bundleId="dev.k2.app"), "is not the policy's successor_app dev.k5.app"),
    ("the product itself", note(name="K2", bundleId="dev.k2.app"), "is not the policy's successor_app dev.k5.app"),
    ("an unknown app", note(name="K9"), "name 'K9' is not K5"),
    ("dl.k5.dev", note(p_url="https://dl.k5.dev/k5/releases/download/v0.47.0/K5_0.47.0_aarch64.dmg"), "not https on"),
    ("the new repo path", note(p_url="https://github.com/AlakazamLabs/K5/releases/download/v0.47.0/K5_0.47.0_aarch64.dmg"), "not https on"),
    ("another key", note(p_signature=sig("other-key.sig")), "not this signer's U2 key"),
    ("another file named", note(p_signature=sig("other-file.sig")), "file:K5_0.47.0_aarch64.dmg"),
    ("another version named", note(p_signature=sig("other-version.sig")), "version:0.47.0"),
    ("not prehashed", note(p_signature=sig("legacy.sig")), "not a prehashed"),
    ("not a signature", note(p_signature="bm90IGEgc2lnbmF0dXJl"), "not a minisign signature"),
    ("no platforms", note(platforms={}), "no platforms"),
]
bad = []
for why, b, want in cases:
    p = probs(b)
    if not any(want in x for x in p):
        bad.append("%s: %r" % (why, p))
# The policy's order doesn't change anything: K5 first, every verdict the same.
rev = dict(reversed(list(apps.items())))
assert list(rev)[0] == "K5.app.tar.gz"
assert probs(note(), rev) == [], probs(note(), rev)
for why, b, want in cases:
    if probs(b, rev) != probs(b):
        bad.append("%s: reordering mac_apps changed the verdict: %r vs %r" % (why, probs(b, rev), probs(b)))
# No successor_app (or one none of the apps has): no note at all.
for succ in ("", "dev.k9.app"):
    if not any("names no successor_app" in x for x in probs(note(), apps, succ)):
        bad.append("successor_app %r: a note was accepted" % succ)
if bad:
    sys.exit("accepted or wrong reason:\n  " + "\n  ".join(bad))
print("  note checks: %d refusals, each for its reason" % len(cases))
PY

grep -q '^assets.u2 = .* k2-successor.json$' "$ROOT/scripts/k2sign/policy" || fail "the signer policy can't sign k2-successor.json with U2"
grep -q '^assets.u1 = .*k2-successor.json' "$ROOT/scripts/k2sign/policy" && fail "k2-successor.json must not be signable with U1"
echo "ok: successor-block (canonical = fixture, refusals, embed, signer evidence)"
