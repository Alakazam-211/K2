#!/usr/bin/env bash
# k2sign-image.sh — the sign-image mode (pool guest images; pool PRD §7.2, T12).
# A P-256 image key (k2sign-admin generate-image-key: at most two, the private
# half under the signing user), an owner's card (a signed approval of kind
# k2.pool-image showing the version, the command line, each file's size and
# sha256 and the key), then the manifest root's step-8c check reads, signed
# over "k2-pool-image-v1", a zero byte and the length-prefixed fields. Its own
# policy switch (image_signing, off by default). Test mode (K2SIGN_TEST_ROOT),
# throwaway keys, no UI.
#
# The Steward's two asks have their own sections: "(1)" the image key signs
# only in sign-image, over a message that starts with k2-pool-image-v1 as
# root's check expects; "(2)" no other k2sign mode can load the image key.
# Then each refusal bites: on the test install each check is taken out of
# k2sign.py in turn (repinned), and the case that tests it must then FAIL.
#   bash tests/release/k2sign-image.sh
source "$(dirname "$0")/k2sign_fixture.sh"
ready
NOW="$(date +%s)"
export K2SIGN_TEST_NOW="$NOW"
V=0.46.21
STATE="$TROOT/var/k2sign/state"
ETC="$TROOT/usr/local/etc/k2sign"
KEYDIR="$TROOT/var/k2sign/image-keys"
PY="$TROOT/usr/local/libexec/k2sign/k2sign.py"
POL="$ETC/policy"
# Root's GUEST_CMDLINE, written out here on its own (vmimage.rs).
CMDLINE="console=none reboot=k panic=-1 pci=off init=/sbin/k5-guest-init"
day() { date -u -r "$((NOW + $1 * 86400))" +%Y.%m.%d; }
VA="$(day 0)-1"; VC="$(day 0)-3"; VD="$(day 0)-4"
VLOW="$(day -5)-1"; VTOM="$(day 1)-1"; VFAR="$(day 2)-1"

# manifest <out> <ver> <kid> [<python edit of m>]: an unsigned image manifest.
manifest() {
    python3 -I - "$CMDLINE" "$@" <<'PY'
import json, sys
cmdline, out, ver, kid = sys.argv[1:5]
m = {"ver": ver, "cmdline": cmdline,
     "kernel": {"size": 31457280, "sha256": "1" * 64},
     "rootfs": {"size": 2147483648, "sha256": "2" * 64},
     "toolchain": {"size": 64424509440, "sha256": "3" * 64}, "kid": kid}
if len(sys.argv) > 5:
    exec(sys.argv[5])
open(out, "w").write(json.dumps(m, indent=1) + "\n")
PY
}
kid() { /usr/bin/openssl pkey -pubin -in "$1" -outform DER 2>/dev/null | /usr/bin/openssl dgst -sha256 -r | cut -c1-64; }
RP="k2sign@$(python3 -I -c 'import os,re; print(re.sub(r"[^A-Za-z0-9-]", "-", os.uname().nodename.split(".")[0])[:63] or "mac")')"
# record <payload> <key> <key id> <out>: what the phone sends back.
record() {
    /usr/bin/openssl dgst -sha256 -sign "$2" -out "$4.sig" "$1"
    python3 -I - "$1" "$3" "$4.sig" "$4" <<'PY'
import base64, json, sys
p, kid, sig, out = sys.argv[1:5]
r = {"v": 1, "payload_b64": base64.b64encode(open(p, "rb").read()).decode(), "key_id": kid, "alg": "ES256",
     "sig_b64": base64.b64encode(open(sig, "rb").read()).decode()}
open(out, "w").write(json.dumps(r, separators=(",", ":")))
PY
}
pfield() { python3 -I -c '
import json, sys
b = open(sys.argv[1], "rb").read(); p = b"K2-SIGNED-APPROVAL-1\x00"; assert b.startswith(p)
v = json.loads(b[len(p):])
for k in sys.argv[2].split("."): v = v[k]
print(json.dumps(v) if not isinstance(v, str) else v)' "$1" "$2"; }
# card <manifest> <out>: image-challenge; prints the nonce.
card() {
    "$K" image-challenge < "$1" > "$2" 2>"$tmp/card.err" || { echo "image-challenge: $(cat "$tmp/card.err")" >&2; return 1; }
    pfield "$2" nonce
}
snap() { rm -rf "$tmp/snap-$1"; cp -Rp "$STATE" "$tmp/snap-$1"; }
unsnap() { rm -rf "$STATE"; cp -Rp "$tmp/snap-$1" "$STATE"; }

echo "== off by default: a policy switch of its own =="
grep -qx "image_signing = off" "$REPO/scripts/k2sign/policy" && pass "the shipped policy says image_signing = off" \
    || fail "the shipped policy" "$(grep -n image_signing "$REPO/scripts/k2sign/policy")"
manifest "$tmp/a" "$VA" pool-a
check_in "image-challenge is refused while image_signing is off" "$tmp/a" 3 "image signing is off in the policy" "$K" image-challenge
check "sign-image is refused while image_signing is off" 3 "image signing is off in the policy" "$K" sign-image "$(printf '0%.0s' $(seq 32))"
cp "$POL" "$tmp/policy.shipped"
grep -v '^image_signing' "$tmp/policy.shipped" > "$POL"
expect 0 "" "$ADM" repin || fail "repin (no image_signing line)" "$(cat "$tmp/out")"
check "a policy from before image_signing still loads (off)" 0 "" "$K" status "$V"
check_in "and image signing stays off" "$tmp/a" 3 "image signing is off in the policy" "$K" image-challenge
sed 's/^image_signing = off$/image_signing = yes/' "$tmp/policy.shipped" > "$POL"
expect 0 "" "$ADM" repin || fail "repin (image_signing = yes)" "$(cat "$tmp/out")"
check "image_signing is on or off, nothing else" 3 "policy: image_signing must be on or off" "$K" status "$V"
cp "$tmp/policy.shipped" "$POL"
expect 0 "" "$ADM" repin || fail "repin (policy back)" "$(cat "$tmp/out")"

echo "== image keys: P-256, under the signing user, at most two =="
check "a kid root would refuse" 3 "image key id 'Pool_A'" "$ADM" generate-image-key Pool_A
check "a kid starting with -" 3 "image key id '-a'" "$ADM" generate-image-key -a
check "one kid only" 2 "generate-image-key <kid>" "$ADM" generate-image-key pool-a pool-b
if "$ADM" generate-image-key pool-a > "$tmp/pool-a.pem" 2>"$tmp/gen.err"; then pass "generate-image-key pool-a"; else fail "generate-image-key pool-a" "$(cat "$tmp/gen.err")"; fi
/usr/bin/openssl ec -pubin -in "$tmp/pool-a.pem" -noout -text 2>&1 | grep -qE "prime256v1|P-256" \
    && pass "it prints a P-256 public key (PEM)" || fail "P-256 public key" "$(cat "$tmp/pool-a.pem")"
[ "$(stat -f %Lp "$KEYDIR")" = 700 ] && [ "$(stat -f %Lp "$KEYDIR/pool-a.pem")" = 600 ] \
    && pass "the private half is var/image-keys/pool-a.pem (folder 700, file 600)" || fail "key file modes" "$(ls -la "$KEYDIR")"
/usr/bin/openssl ec -in "$KEYDIR/pool-a.pem" -pubout 2>/dev/null | cmp -s - "$tmp/pool-a.pem" \
    && pass "the private half's public key is the one printed" || fail "private and public halves differ"
grep -q "^pool-a " "$ETC/image-keys" && grep -q "  etc/image-keys$" "$ETC/pins.sha256" \
    && pass "the public half is in etc/image-keys, pinned in pins.sha256" || fail "image-keys pin" "$(cat "$ETC/pins.sha256")"
grep -qF '[[microvm.image_keys]]' "$tmp/gen.err" && grep -qF 'kid = "pool-a"' "$tmp/gen.err" \
    && pass "it prints root's jobs.toml entry" || fail "jobs.toml entry" "$(cat "$tmp/gen.err")"
check "the same kid twice" 3 "image key pool-a already exists" "$ADM" generate-image-key pool-a
if "$ADM" generate-image-key pool-b > "$tmp/pool-b.pem" 2>"$tmp/gen.err"; then pass "a second key (pool-b)"; else fail "generate pool-b" "$(cat "$tmp/gen.err")"; fi
check "a third key (root pins at most two)" 3 "there are already 2 image keys" "$ADM" generate-image-key pool-c
[ ! -e "$KEYDIR/pool-c.pem" ] && ! grep -q "^pool-c " "$ETC/image-keys" && pass "and it leaves nothing behind" || fail "pool-c left behind"
install_signer && pass "re-install" || fail "re-install" "$(tail -5 "$tmp/install.out")"
grep -q "  etc/image-keys$" "$ETC/pins.sha256" && pass "install.sh pins etc/image-keys too" || fail "install.sh pin" "$(cat "$ETC/pins.sha256")"
check "the signer runs after a re-install" 0 "" "$K" status "$V"
check "remove-image-key pool-b" 0 "image key pool-b removed" "$ADM" remove-image-key pool-b
[ ! -e "$KEYDIR/pool-b.pem" ] && ! grep -q "^pool-b " "$ETC/image-keys" && pass "its private file and its pin are gone" || fail "pool-b still there"
check "removing it again" 3 "there is no image key pool-b" "$ADM" remove-image-key pool-b
check "the signer runs after the removal (repinned)" 0 "" "$K" status "$V"

echo "== on, with the owner's phone keys enrolled =="
sed -i '' -e 's/^require_attest = production$/require_attest = none/' -e 's/^image_signing = off$/image_signing = on/' "$POL"
expect 0 "" "$ADM" repin || fail "repin (image_signing = on)" "$(cat "$tmp/out")"
for n in phone-bio phone-cred; do
    /usr/bin/openssl ecparam -name prime256v1 -genkey -noout -out "$tmp/keys/$n.key" 2>/dev/null
    /usr/bin/openssl ec -in "$tmp/keys/$n.key" -pubout -out "$tmp/keys/$n.pem" 2>/dev/null
done
check "enrol phone-bio (biometric, device)" 0 "" "$ADM" add-approver phone-bio "$tmp/keys/phone-bio.pem" --person alex --check biometric --view device
check "enrol phone-cred (credential, device)" 0 "" "$ADM" add-approver phone-cred "$tmp/keys/phone-cred.pem" --person alex --check credential --view device
BIO_ID="$(kid "$tmp/keys/phone-bio.pem")"
CRED_ID="$(kid "$tmp/keys/phone-cred.pem")"
cp "$PY" "$tmp/k2sign.py.good"

echo "== the owner's card (kind k2.pool-image) =="
NA="$(card "$tmp/a" "$tmp/card-a")" && pass "image-challenge issues a card" || fail "image-challenge" "$(cat "$tmp/card.err")"
python3 -I - "$tmp/card-a" "$tmp/a" "$BIO_ID" "$RP" <<'PY' && pass "the card: kind k2.pool-image, the version, the command line, each file's size and sha256 and the key, as the manifest has them; for the key that meets require" || fail "the card's fields"
import json, sys
card, man, bio, rp = sys.argv[1:5]
b = open(card, "rb").read()
P = b"K2-SIGNED-APPROVAL-1\x00"
assert b.startswith(P)
d = json.loads(b[len(P):])
m = json.load(open(man))
assert d["kind"] == "k2.pool-image" and d["kind_v"] == 1, d
assert d["rp"] == rp and d["approver"] == "alex" and d["approver_keys"] == [bio], d
want = {"image_version": m["ver"], "cmdline": m["cmdline"], "image_key": m["kid"], "previous_version": ""}
for f in ("kernel", "rootfs", "toolchain"):
    want[f + "_size"] = m[f]["size"]
    want[f + "_sha256"] = m[f]["sha256"]
assert d["body"] == want, (d["body"], want)
print("  card body: " + json.dumps(d["body"]))
PY
[ -f "$STATE/image/challenges/$NA.json" ] && [ ! -e "$STATE/challenges/$NA.json" ] \
    && pass "the card is kept apart from release challenges (state/image/challenges)" || fail "card store" "$(ls -R "$STATE" | head -20)"

echo "== refused at the card, before anything is signed =="
manifest "$tmp/cmd" "$VA" pool-a 'm["cmdline"] = "console=ttyS0 reboot=k panic=-1 pci=off init=/bin/sh"'
manifest "$tmp/k0" "$VA" pool-a 'm["kernel"]["size"] = 0'
manifest "$tmp/kbig" "$VA" pool-a 'm["kernel"]["size"] = (256 << 20) + 1'
manifest "$tmp/rbig" "$VA" pool-a 'm["rootfs"]["size"] = (256 << 30) + 1'
manifest "$tmp/tbig" "$VA" pool-a 'm["toolchain"]["size"] = (256 << 30) + 1'
manifest "$tmp/tbool" "$VA" pool-a 'm["toolchain"]["size"] = True'
manifest "$tmp/tfloat" "$VA" pool-a 'm["toolchain"]["size"] = 1.5'
manifest "$tmp/tstr" "$VA" pool-a 'm["toolchain"]["size"] = "64424509440"'
manifest "$tmp/shaU" "$VA" pool-a 'm["rootfs"]["sha256"] = "A" * 64'
manifest "$tmp/shaNL" "$VA" pool-a 'm["rootfs"]["sha256"] = "2" * 64 + "\n"'
manifest "$tmp/sig" "$VA" pool-a 'm["sig"] = "AAAA"'
manifest "$tmp/miss" "$VA" pool-a 'del m["toolchain"]'
manifest "$tmp/fextra" "$VA" pool-a 'm["kernel"]["path"] = "vmlinux"'
manifest "$tmp/semver" "0.47.0" pool-a
manifest "$tmp/feb30" "2026.02.30-1" pool-a
manifest "$tmp/n0" "$(day 0)-0" pool-a
manifest "$tmp/far" "$VFAR" pool-a
manifest "$tmp/tom" "$VTOM" pool-a
manifest "$tmp/unk" "$VA" pool-z
manifest "$tmp/kidbad" "$VA" Pool-A
python3 -I -c 'import sys; t = open(sys.argv[1]).read(); open(sys.argv[2], "w").write(t.replace("{\n", "{\n \"kid\": \"pool-b\",\n", 1))' "$tmp/a" "$tmp/dup"
python3 -I -c 'import sys; open(sys.argv[2], "w").write(open(sys.argv[1]).read() + " " * 16384)' "$tmp/a" "$tmp/big"
: > "$tmp/empty"
case_cmdline() { EXPECT_STDIN="$tmp/cmd" expect 3 "is not root's GUEST_CMDLINE" "$K" image-challenge; }
case_kbig() { EXPECT_STDIN="$tmp/kbig" expect 3 "kernel size must be 1 to 268435456 bytes" "$K" image-challenge; }
case_far() { EXPECT_STDIN="$tmp/far" expect 3 "image version $VFAR is dated after tomorrow (UTC)" "$K" image-challenge; }
case_unknown_kid() { EXPECT_STDIN="$tmp/unk" expect 3 "image key pool-z is not pinned here" "$K" image-challenge; }
r="$(case_cmdline)" && pass "a command line other than root's" || fail "cmdline" "$r"
check_in "a kernel of 0 bytes" "$tmp/k0" 3 "kernel size must be 1 to 268435456 bytes" "$K" image-challenge
r="$(case_kbig)" && pass "a kernel over 256 MiB" || fail "kernel max" "$r"
check_in "a rootfs over 256 GiB" "$tmp/rbig" 3 "rootfs size must be 1 to 274877906944 bytes" "$K" image-challenge
check_in "a toolchain over 256 GiB" "$tmp/tbig" 3 "toolchain size must be 1 to 274877906944 bytes" "$K" image-challenge
check_in "a size that is true" "$tmp/tbool" 3 "toolchain size must be 1 to" "$K" image-challenge
check_in "a size that is a float" "$tmp/tfloat" 3 "the image manifest: 1.5 is not allowed" "$K" image-challenge
check_in "a size that is a string" "$tmp/tstr" 3 "toolchain size must be 1 to" "$K" image-challenge
check_in "an uppercase sha256" "$tmp/shaU" 3 "rootfs sha256 must be 64 lowercase hex" "$K" image-challenge
check_in "a sha256 with a newline after it" "$tmp/shaNL" 3 "rootfs sha256 must be 64 lowercase hex" "$K" image-challenge
check_in "a manifest that brings its own sig" "$tmp/sig" 3 "no sig: k2sign adds it" "$K" image-challenge
check_in "a missing file" "$tmp/miss" 3 "holds exactly ver, cmdline, kernel, rootfs, toolchain, kid" "$K" image-challenge
check_in "an extra field in a file" "$tmp/fextra" 3 "kernel holds exactly size and sha256" "$K" image-challenge
check_in "a key twice" "$tmp/dup" 3 "key 'kid' appears twice" "$K" image-challenge
check_in "a semver, not YYYY.MM.DD-N" "$tmp/semver" 3 "k2sign signs YYYY.MM.DD-N" "$K" image-challenge
check_in "a date that does not exist" "$tmp/feb30" 3 "not a real date" "$K" image-challenge
check_in "N of 0" "$tmp/n0" 3 "k2sign signs YYYY.MM.DD-N" "$K" image-challenge
r="$(case_far)" && pass "a version dated after tomorrow" || fail "far date" "$r"
check_in "an unpinned kid that root would accept the form of" "$tmp/unk" 3 "image key pool-z is not pinned here" "$K" image-challenge
r="$(case_unknown_kid)" && pass "an unknown image key" || fail "unknown kid" "$r"
check_in "a kid root would refuse" "$tmp/kidbad" 3 "image key id 'Pool-A'" "$K" image-challenge
check_in "a manifest over 16 KiB (root's MANIFEST_MAX)" "$tmp/big" 3 "image manifest is over 16384 bytes" "$K" image-challenge
check_in "nothing on stdin" "$tmp/empty" 3 "no image manifest on stdin" "$K" image-challenge
mv "$KEYDIR/pool-a.pem" "$tmp/pool-a.key.aside"
check_in "a pinned key whose private half is missing" "$tmp/a" 3 "image key pool-a is not installed here" "$K" image-challenge
mv "$tmp/pool-a.key.aside" "$KEYDIR/pool-a.pem"
chmod 644 "$KEYDIR/pool-a.pem"
check_in "a private half that is not mode 600" "$tmp/a" 3 "pool-a.pem must be mode 600" "$K" image-challenge
chmod 600 "$KEYDIR/pool-a.pem"
check_in "tomorrow's date is fine (time zones)" "$tmp/tom" 0 "" "$K" image-challenge

echo "== refused at sign-image =="
check "sign-image takes one nonce" 2 "sign-image <nonce>" "$K" sign-image nope
check "an unknown nonce" 3 "unknown image challenge" "$K" sign-image "$(printf 'f%.0s' $(seq 32))"
check "no record on stdin" 3 "no approval record on stdin" "$K" sign-image "$NA"
record "$tmp/card-a" "$tmp/keys/phone-cred.key" "$CRED_ID" "$tmp/rec-cred"
check_in "a record from a key the card doesn't list (phone-cred)" "$tmp/rec-cred" 3 "key_not_listed" "$K" sign-image "$NA"
grep -q "REFUSED-IMAGE-APPROVAL.*key_not_listed" "$AUDIT/images/signatures.tsv" && pass "the refusal is in audit/images/signatures.tsv" \
    || fail "refusal audit" "$(cat "$AUDIT/images/signatures.tsv" 2>&1)"
NA2="$(card "$tmp/a" "$tmp/card-a2")" || fail "second card" "$(cat "$tmp/card.err")"
record "$tmp/card-a2" "$tmp/keys/phone-bio.key" "$BIO_ID" "$tmp/rec-a2"
check_in "a record over another card's bytes" "$tmp/rec-a2" 3 "payload_mismatch" "$K" sign-image "$NA"
check_in "the release verb never takes an image card's record" "$tmp/rec-a2" 3 "unknown challenge $NA2" "$K" approve "$NA2" --record
record "$tmp/card-a" "$tmp/keys/phone-bio.key" "$BIO_ID" "$tmp/rec-a"
export K2SIGN_TEST_NOW="$((NOW + 16 * 60))"
check_in "an expired card (challenge_minutes)" "$tmp/rec-a" 3 "image challenge expired" "$K" sign-image "$NA"
export K2SIGN_TEST_NOW="$NOW"

echo "== signed =="
if "$K" sign-image "$NA" < "$tmp/rec-a" > "$tmp/signed-a.json" 2>"$tmp/e"; then pass "sign-image: phone-bio's record over the card signs the image"; else fail "sign-image" "$(cat "$tmp/e")"; fi
check_in "a card is used once" "$tmp/rec-a" 3 "image challenge already used" "$K" sign-image "$NA"
SHA_A="$(shasum -a 256 "$tmp/signed-a.json" | cut -d' ' -f1)"
python3 -I -c 'import json, sys; d = json.load(open(sys.argv[1])); assert (d["ver"], d["kid"], d["sha256"]) == tuple(sys.argv[2:5]), d' \
    "$STATE/image/last.json" "$VA" pool-a "$SHA_A" && pass "state/image/last.json: $VA, pool-a, these bytes" || fail "last.json" "$(cat "$STATE/image/last.json")"
grep -qE "SIGNED-IMAGE	$VA	pool-a	$SHA_A	approved by phone-bio:biometric:device" "$AUDIT/images/signatures.tsv" \
    && pass "audit: SIGNED-IMAGE, the version, the key, the sha256, who approved" || fail "signed audit" "$(cat "$AUDIT/images/signatures.tsv")"
snap signedA

echo "== (1) the image key signs only in sign-image, over k2-pool-image-v1, a zero byte and the fields =="
python3 -I - "$tmp/signed-a.json" "$tmp/a" "$tmp/pool-a.pem" "$tmp/pool-b.pem" "$PY" "$tmp" <<'PY' && pass "(1) the signature verifies with pool-a over \"k2-pool-image-v1\" 0x00 and the fields (built here on their own, as vmimage.rs's signed_parts and k2-node-proto's signed_bytes lay them out); not under another domain, not without the domain, not with another key; k2sign's builder makes the same bytes" || fail "(1) the signature"
import base64, importlib.util, json, struct, subprocess, sys
signed, man, pub_a, pub_b, py, d = sys.argv[1:7]
out = json.load(open(signed))
m = json.load(open(man))
assert list(out) == ["ver", "cmdline", "kernel", "rootfs", "toolchain", "kid", "sig"], list(out)
assert {k: out[k] for k in m} == m, (out, m)

def signed_bytes(domain, m):
    parts = [m["ver"].encode(), m["cmdline"].encode()]
    for f in ("kernel", "rootfs", "toolchain"):
        parts += [str(m[f]["size"]).encode(), m[f]["sha256"].encode()]
    parts.append(m["kid"].encode())
    return domain + b"\x00" + b"".join(struct.pack(">I", len(p)) + p for p in parts)

open(d + "/v.sig", "wb").write(base64.b64decode(out["sig"], validate=True))

def verifies(msg, pub):
    open(d + "/v.msg", "wb").write(msg)
    r = subprocess.run(["/usr/bin/openssl", "dgst", "-sha256", "-verify", pub, "-signature", d + "/v.sig", d + "/v.msg"],
                       capture_output=True)
    return r.returncode == 0 and r.stdout.strip() == b"Verified OK"

msg = signed_bytes(b"k2-pool-image-v1", m)
assert msg.startswith(b"k2-pool-image-v1\x00")
assert verifies(msg, pub_a), "no: k2-pool-image-v1 + the fields"
assert not verifies(signed_bytes(b"k2-job-grant-v1", m), pub_a), "verifies under another domain"
assert not verifies(msg[len(b"k2-pool-image-v1\x00"):], pub_a), "verifies without the domain"
assert not verifies(msg, pub_b), "verifies with another key"
spec = importlib.util.spec_from_file_location("k2sign_under_test", py)
k = importlib.util.module_from_spec(spec)
spec.loader.exec_module(k)
assert k.IMAGE_DOMAIN == b"k2-pool-image-v1"
assert k.image_signed_bytes(m) == msg
PY
# What reads an image key and what signs: read from k2sign.py's own code.
python3 -I - "$PY" > "$tmp/ast.out" 2>&1 <<'PY' && pass "(1)+(2) in k2sign.py's code: only image_key_path names var/image-keys; only image_key_ready, generate-image-key and remove-image-key call it; only image_check_new and image_sign call image_key_ready; only verb_sign_image calls image_sign, one of the two openssl -sign in k2sign (the other is the Azure client assertion, with its own key); only image_sign calls image_signed_bytes, the one user of IMAGE_DOMAIN; only 'sign-image' dispatches verb_sign_image" || fail "(1)+(2) the code" "$(cat "$tmp/ast.out")"
import ast, sys
tree = ast.parse(open(sys.argv[1]).read())
fdefs = [n for n in ast.walk(tree) if isinstance(n, (ast.FunctionDef, ast.AsyncFunctionDef))]

def refs(node):
    out = set()
    for x in ast.walk(node):
        if isinstance(x, ast.Name):
            out.add(x.id)
        elif isinstance(x, ast.Attribute):
            out.add(x.attr)
        elif isinstance(x, ast.Constant) and isinstance(x.value, str):
            out.add("str:" + x.value)
    return out

def users(tok):
    return sorted({f.name for f in fdefs if tok in refs(f)})

def expect(tok, want):
    got = users(tok)
    assert got == sorted(want), "%s is used by %s, wanted only %s" % (tok, got, sorted(want))

expect("IMAGE_KEY_DIR", ["image_key_path"])
expect("image_key_path", ["image_key_ready", "admin_generate_image_key", "admin_remove_image_key"])
expect("image_key_ready", ["image_check_new", "image_sign"])
expect("image_sign", ["verb_sign_image"])
# main's Azure client assertion (client_assertion, its own ac key, never an
# image key) is the other openssl -sign since 0.47.x; an image key reaches
# neither image_key_path nor image_key_ready from it (checked above).
expect("str:-sign", ["client_assertion", "image_sign"])
expect("image_signed_bytes", ["image_sign"])
expect("IMAGE_DOMAIN", ["image_signed_bytes"])
expect("image_check_new", ["verb_image_challenge", "verb_sign_image"])
for fn in ("verb_sign_image", "verb_image_challenge", "admin_generate_image_key", "admin_remove_image_key"):
    expect(fn, [])
# Module level: the folder's name is assigned once, and the verb tables.
mod = [n for n in tree.body if not isinstance(n, (ast.FunctionDef, ast.ClassDef))]
names = {}
for n in mod:
    if isinstance(n, ast.Assign) and len(n.targets) == 1 and isinstance(n.targets[0], ast.Name):
        names[n.targets[0].id] = n.value
assert ast.literal_eval(names["IMAGE_KEY_DIR"]) == "image-keys"
assert ast.literal_eval(names["IMAGE_DOMAIN"]) == b"k2-pool-image-v1"
holders = sorted(t for t, v in names.items() if "str:image-keys" in refs(v))
assert holders == ["IMAGE_KEYS", "IMAGE_KEY_DIR"], holders
assert not any("str:image-keys" in refs(f) for f in fdefs), "a function spells out image-keys"

def table(name):
    d = names[name]
    return {ast.literal_eval(k): v.id for k, v in zip(d.keys, d.values)}

sv, av = table("SIGNER_VERBS"), table("ADMIN_VERBS")
assert [k for k, v in sv.items() if v == "verb_sign_image"] == ["sign-image"], sv
assert [k for k, v in sv.items() if v == "verb_image_challenge"] == ["image-challenge"], sv
assert not any(v.startswith(("verb_sign_image", "verb_image")) for v in av.values()), av
for n in mod:
    if not (isinstance(n, ast.Assign) and isinstance(n.targets[0], ast.Name) and n.targets[0].id in ("SIGNER_VERBS", "ADMIN_VERBS")):
        assert not refs(n) & {"verb_sign_image", "image_sign", "image_key_path"}, ast.dump(n)[:200]
PY

echo "== (2) no other mode loads an image key =="
check "sign never takes an image key as its slot" 2 "slot must be u1 or u2" "$K" sign image-pool-a K2.app.tar.gz "$V" raw
check "nor a path to one as its asset" 2 "bad asset name" "$K" sign u2 ../image-keys/pool-a.pem "$V" raw
# With the image-key folder shut (mode 000: nothing in it can be opened), a
# whole release round still runs: challenge, approval, a U2 signature, status
# and keys. Any of them reading an image key would fail here.
manifest "$tmp/b" "$VC" pool-a
chmod 000 "$KEYDIR"
"$K" challenge "$V" "$B1" K2.app.tar.gz --format sa1 > "$tmp/rel.card" 2>"$tmp/e" && pass "release challenge (sa1) with the image keys shut" || fail "release challenge" "$(cat "$tmp/e")"
record "$tmp/rel.card" "$tmp/keys/phone-bio.key" "$BIO_ID" "$tmp/rel.rec"
check_in "release approve with the image keys shut" "$tmp/rel.rec" 0 "" "$K" approve "$(pfield "$tmp/rel.card" nonce)" --record
printf 'K2.app bytes for this test\n' > "$tmp/app.bin"
export K2SIGN_TEST_EVIDENCE=accept
check_in "sign u2 K2.app.tar.gz with the image keys shut" "$tmp/app.bin" 0 "" "$K" sign u2 K2.app.tar.gz "$V" raw
unset K2SIGN_TEST_EVIDENCE
check "status with the image keys shut" 0 "" "$K" status "$V"
check "keys with the image keys shut" 0 "" "$K" keys
check_in "while shut, image-challenge refuses (the folder really was shut)" "$tmp/b" 3 "must be a folder with mode 700" "$K" image-challenge
chmod 700 "$KEYDIR"
check "a release card's nonce is not an image challenge" 3 "unknown image challenge" "$K" sign-image "$(pfield "$tmp/rel.card" nonce)"

echo "== only up: an image version is never reused or rolled back =="
manifest "$tmp/low" "$VLOW" pool-a
case_same() { EXPECT_STDIN="$tmp/a" expect 3 "image version $VA is not above $VA, the last one signed" "$K" image-challenge; }
r="$(case_same)" && pass "the same version again" || fail "same version" "$r"
check_in "an older version" "$tmp/low" 3 "image version $VLOW is not above $VA" "$K" image-challenge
manifest "$tmp/d" "$VD" pool-a 'm["kernel"]["sha256"] = "4" * 64'
NC="$(card "$tmp/b" "$tmp/card-c")" || fail "card $VC" "$(cat "$tmp/card.err")"
ND="$(card "$tmp/d" "$tmp/card-d")" || fail "card $VD" "$(cat "$tmp/card.err")"
[ "$(pfield "$tmp/card-d" body.previous_version)" = "$VA" ] && pass "the card shows the version it follows ($VA)" || fail "previous_version" "$(pfield "$tmp/card-d" body)"
record "$tmp/card-d" "$tmp/keys/phone-bio.key" "$BIO_ID" "$tmp/rec-d"
record "$tmp/card-c" "$tmp/keys/phone-bio.key" "$BIO_ID" "$tmp/rec-c"
if "$K" sign-image "$ND" < "$tmp/rec-d" > "$tmp/signed-d.json" 2>"$tmp/e"; then pass "sign $VD"; else fail "sign $VD" "$(cat "$tmp/e")"; fi
check_in "a card issued before a newer image was signed (checked again at sign-image)" "$tmp/rec-c" 3 "image version $VC is not above $VD" "$K" sign-image "$NC"

echo "== root's own values =="
VMI="$REPO/crates/k2-node/src/admin/vmimage.rs"
if [ -f "$VMI" ]; then
    python3 -I - "$VMI" "$PY" <<'PY' && pass "k2sign's domain, command line and limits are vmimage.rs's" || fail "vmimage.rs constants"
import importlib.util, re, sys
rs = open(sys.argv[1]).read()
spec = importlib.util.spec_from_file_location("k2sign_under_test", sys.argv[2])
k = importlib.util.module_from_spec(spec)
spec.loader.exec_module(k)
def const(name):
    return re.search(r"pub const %s: [^=]+= (.+);" % name, rs).group(1)
assert const("IMAGE_DOMAIN") == '"%s"' % k.IMAGE_DOMAIN.decode()
assert const("GUEST_CMDLINE") == '"%s"' % k.IMAGE_CMDLINE
for rname, pyval in (("KERNEL_MAX", k.IMAGE_KERNEL_MAX), ("DISK_MAX", k.IMAGE_DISK_MAX), ("MANIFEST_MAX", k.IMAGE_MANIFEST_MAX)):
    assert eval(const(rname)) == pyval, rname
PY
else
    echo "  note: $VMI is not in this tree yet (it lands with the microvm wall); compared to it by hand: IMAGE_DOMAIN, GUEST_CMDLINE, KERNEL_MAX, DISK_MAX, MANIFEST_MAX"
fi
[ "$(python3 -I -c 'import importlib.util,sys; s=importlib.util.spec_from_file_location("k",sys.argv[1]); k=importlib.util.module_from_spec(s); s.loader.exec_module(k); print(k.IMAGE_CMDLINE)' "$PY")" = "$CMDLINE" ] \
    && pass "k2sign's command line is the one written out in this test" || fail "IMAGE_CMDLINE"

echo "== each refusal bites: the check taken out, its case fails =="
mutate() {
    python3 -I - "$tmp/k2sign.py.good" "$PY" "$1" <<'PY' || return 1
import sys
s = open(sys.argv[1]).read()
t = eval(sys.argv[3], {"s": s})
if t == s:
    sys.exit("the mutation changed nothing: %s" % sys.argv[3][:120])
open(sys.argv[2], "w").write(t)
PY
    expect 0 "" "$ADM" repin
}
restore() { cp "$tmp/k2sign.py.good" "$PY"; expect 0 "" "$ADM" repin; }
# bite <name> <snapshot> <case> <mutation>
bite() {
    local name="$1" snapname="$2" fn="$3" mut="$4" r
    unsnap "$snapname"
    if ! r="$(mutate "$mut" 2>&1)"; then fail "bite: $name (mutation)" "$r"; restore; return; fi
    if "$fn" > /dev/null 2>&1; then fail "bite: $name" "the case still passes with the check taken out"; else pass "bite: $name"; fi
    restore || fail "restore after $name" "$(cat "$tmp/out")"
}
bite "root's command line" signedA case_cmdline \
    's.replace("    if m[\"cmdline\"] != IMAGE_CMDLINE:", "    if False:")'
bite "the kernel's size limit" signedA case_kbig \
    's.replace("if not isinstance(s, int) or isinstance(s, bool) or not 1 <= s <= mx:", "if not isinstance(s, int):")'
bite "not dated ahead" signedA case_far \
    's.replace("if day > ctx.now() + IMAGE_AHEAD_SECS:", "if False:")'
bite "above the last one signed" signedA case_same \
    's.replace("if last is not None and order <= image_ver(last[\"ver\"])[0]:", "if False:")'
bite "a pinned key" signedA case_unknown_kid \
    's.replace("    if m[\"kid\"] not in keys:\n", "    if False:\n")'
cmp -s "$tmp/k2sign.py.good" "$PY" && expect 0 "" "$K" status "$V" && pass "the signer is back as installed (pins ok)" || fail "signer restored" "$(cat "$tmp/out")"

finish
