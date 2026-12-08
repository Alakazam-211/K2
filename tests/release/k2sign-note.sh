#!/usr/bin/env bash
# k2sign-note.sh — the successor note (k2-successor.json) is signed only
# under a note approval: the asset alone, its sha256 (first 40 hex) in the
# base field, a released version, a session of its own with one signature
# of exactly those bytes. And what a note may say (successor_note_problems):
# notBefore at least 10 min out, minReceiver absent or the note's version, the
# policy's K5 app, platform signatures by this signer's U2 key naming the
# URL's file and the note's version. A K2 that verifies a note keeps its
# minReceiver as the handover floor for good, so none of this is trusted.
# Test mode as k2sign-s3.sh: macOS, throwaway keys, nothing real.
#   bash tests/release/k2sign-note.sh   (on a compute Mac: run-k2sign-tests.sh)
source "$(dirname "$0")/k2sign_fixture.sh"
ready
open_session() { # <version> <base> assets…
    local v="$1" b="$2"; shift 2
    "$K" challenge "$v" "$b" "$@" > "$tmp/c.json" 2>"$tmp/c.err" || { fail "challenge $v" "$(cat "$tmp/c.err")"; return 1; }
    approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/c.der"
    "$K" approve "$(nonce_of "$tmp/c.json")" < "$tmp/c.der" >/dev/null 2>"$tmp/c.err" || { fail "approve $v" "$(cat "$tmp/c.err")"; return 1; }
}
sha40() { shasum -a 256 "$1" | cut -c1-40; }
# note <out> [key=value…]: a canonical note for K5 $KV whose macOS entry is
# the disk image signed below; keys change fields (JSON values), "-key" drops one.
note() {
    local out="$1"; shift
    python3 -I - "$out" "$KV" "$tmp/dmg.sig" "$NOW" "$@" <<'PY'
import base64, json, sys
out, kv, sig, now = sys.argv[1:5]
b = {"name": "K5", "version": kv, "bundleId": "dev.k5.app", "whyUrl": "https://k5.dev/k2-to-k5",
     "minFrom": "0.46.50", "minReceiver": kv, "notBefore": int(now) + 48 * 3600,
     "platforms": {"darwin-aarch64": {"url": "https://k5.dev/download/v%s/K5_%s_aarch64.dmg" % (kv, kv),
                                      "signature": base64.b64encode(open(sig, "rb").read()).decode()}}}
for kv_ in sys.argv[5:]:
    if kv_.startswith("-"):
        b.pop(kv_[1:]); continue
    k, v = kv_.split("=", 1)
    if k.startswith("platform."):
        b["platforms"]["darwin-aarch64"][k.split(".", 1)[1]] = json.loads(v)
    else:
        b[k] = json.loads(v)
open(out, "w").write(json.dumps(b, sort_keys=True, separators=(",", ":"), ensure_ascii=True))
PY
}
approve_note() { open_session "$BR" "$(sha40 "$1")" k2-successor.json; }
sign_note() { "$K" sign u2 k2-successor.json "$BR" raw < "$1" > "$tmp/sig.out" 2> "$tmp/sig.err"; }
refuses_note() { # <name> <note> <text>: approved by its own hash, then refused at sign
    local rc=0
    approve_note "$2" || return
    sign_note "$2" || rc=$?
    if [ "$rc" = 3 ] && grep -qF -- "$3" "$tmp/sig.err" && [ ! -s "$tmp/sig.out" ]; then pass "$1"; else fail "$1" "rc=$rc $(cat "$tmp/sig.err")"; fi
}

export NOW=1900000000 K2SIGN_TEST_NOW=1900000000
BR=0.46.50; KV=0.46.51
echo "== setup: the bridge release, then K5's, whose disk image U2 signs =="
export K2SIGN_TEST_EVIDENCE=accept
open_session "$BR" "$B1" K2.app.tar.gz
open_session "$KV" "$B1" K5.app.tar.gz "K5_${KV}_aarch64.dmg"
head -c 4096 /dev/urandom > "$tmp/dmg"
"$K" sign u2 "K5_${KV}_aarch64.dmg" "$KV" raw < "$tmp/dmg" > "$tmp/dmg.sig" 2>"$tmp/e" || fail "sign the disk image" "$(cat "$tmp/e")"
"$K" sign u1 K5.app.tar.gz "$KV" raw < "$tmp/dmg" > "$tmp/u1.sig" 2>"$tmp/e" || fail "a U1 signature to misuse" "$(cat "$tmp/e")"
unset K2SIGN_TEST_EVIDENCE

echo "== the approval: k2-successor.json alone, by its hash, for a released version =="
note "$tmp/good.json"
check "k2-successor.json in a release's asset list is refused" 3 "is approved alone, by its sha256" \
    "$K" challenge "$BR" "$B1" K2.app.tar.gz k2-successor.json
check "a note approval with --reapprove is refused" 3 "takes no --windows, --reapprove or --replace" \
    "$K" challenge "$BR" "$(sha40 "$tmp/good.json")" k2-successor.json --reapprove
check "a note for a version not yet released is refused" 3 "is approved for a released version" \
    "$K" challenge 0.99.0 "$(sha40 "$tmp/good.json")" k2-successor.json
check "no note approval: signing a note is refused" 3 "no approved note approval for $BR" \
    "$K" sign u2 k2-successor.json "$BR" raw

echo "== what a note may say (each approved by its own hash, then refused) =="
note "$tmp/n1.json" minReceiver='"999999999.0.0"'
refuses_note "minReceiver above the note's version (a floor no K5 meets, kept for good)" "$tmp/n1.json" "minReceiver '999999999.0.0' is not the note's version"
note "$tmp/n2.json" -notBefore
refuses_note "no notBefore" "$tmp/n2.json" "no notBefore"
note "$tmp/n3.json" notBefore="$((NOW + 300))"
refuses_note "notBefore under 10 min out" "$tmp/n3.json" "is less than 10 min from now"
note "$tmp/n4.json" bundleId='"dev.k2.app"'
refuses_note "a bundleId that isn't K5's" "$tmp/n4.json" "bundleId 'dev.k2.app' is not the policy's successor_app dev.k5.app"
note "$tmp/n5.json" name='"K2"' bundleId='"dev.k2.app"'
refuses_note "the product itself (K2) as the successor" "$tmp/n5.json" "name 'K2' is not K5 (the successor_app's)"
note "$tmp/n6.json" platform.signature="\"$(base64 < "$tmp/u1.sig" | tr -d '\n')\""
refuses_note "a platform signature by another key (U1)" "$tmp/n6.json" "not this signer's U2 key"
note "$tmp/n7.json" platform.url="\"https://k5.dev/download/v$KV/K5.app.tar.gz\""
refuses_note "a platform signature naming another file" "$tmp/n7.json" "trusted comment is not timestamp, file:K5.app.tar.gz"
note "$tmp/n8.json" version='"0.46.52"' minReceiver='"0.46.52"'
refuses_note "a platform signature naming another version" "$tmp/n8.json" "version:0.46.52"
note "$tmp/n9.json" platform.url="\"https://dl.k5.dev/k5/releases/download/v$KV/K5_${KV}_aarch64.dmg\""
refuses_note "a download off the allow-list (dl.k5.dev)" "$tmp/n9.json" "url is not https on"

echo "== the approval binds the bytes =="
approve_note "$tmp/good.json"
note "$tmp/other.json" notBefore="$((NOW + 49 * 3600))"
check_in "another note under this note's approval is refused" "$tmp/other.json" 3 "is not the one approved" \
    "$K" sign u2 k2-successor.json "$BR" raw
grep -q "REFUSED-NOTE-HASH" "$AUDIT/$BR/signatures.tsv" && pass "the audit logs the refused hash" || fail "no REFUSED-NOTE-HASH audit line" ""
if sign_note "$tmp/good.json" && "$MINISIGN" -V -P "$U2_LINE" -m "$tmp/good.json" -x "$tmp/sig.out" -q; then
    pass "the approved note signs (U2, verifies)"
else
    fail "the approved note" "$(cat "$tmp/sig.err")"
fi
grep -q "file:k2-successor.json	version:$BR" "$tmp/sig.out" && pass "the signature names version:$BR (the manifests' version)" || fail "trusted comment" "$(cat "$tmp/sig.out")"
signed="$(awk -F'\t' '$2 == "SIGNED" && $4 == "k2-successor.json" {print $5}' "$AUDIT/$BR/signatures.tsv")"
[ "$signed" = "$(shasum -a 256 "$tmp/good.json" | cut -d' ' -f1)" ] && pass "the audit shows only the approved hash signed" || fail "audit SIGNED lines" "$signed"
approve_note "$tmp/other.json"
check_in "a different note for the same version is refused for good (one note per version)" "$tmp/other.json" 3 "REFUSED-SWAP" \
    "$K" sign u2 k2-successor.json "$BR" raw
[ "$(cat "$TROOT/var/k2sign/state/last_version")" = "$KV" ] && pass "note approvals leave last_version alone" || fail "last_version" "$(cat "$TROOT/var/k2sign/state/last_version")"
[ -f "$TROOT/var/k2sign/state/sessions/$BR.json" ] && grep -q "K2.app.tar.gz" "$TROOT/var/k2sign/state/sessions/$BR.json" \
    && pass "the release's own session is untouched" || fail "the release session changed" ""
echo "== the policy's order doesn't change what a note may name (successor_app, by id) =="
POL="$TREE/scripts/k2sign/policy"
cp "$POL" "$tmp/policy.reviewed"
sed 's/^mac_apps = .*/mac_apps = K5:dev.k5.app:dev.k5.app.cli K2:dev.k2.app/' "$tmp/policy.reviewed" > "$POL"
install_signer || fail "install the reordered policy" "$(tail -5 "$tmp/install.out")"
# At K5's version: released (last_version), no note signed for it yet.
BR="$KV"
note "$tmp/r1.json" name='"K2"' bundleId='"dev.k2.app"'
refuses_note "K5 first in mac_apps: a note naming K2 is still refused" "$tmp/r1.json" "bundleId 'dev.k2.app' is not the policy's successor_app dev.k5.app"
note "$tmp/r2.json" minReceiver='"999999999.0.0"'
refuses_note "…and the other checks still hold" "$tmp/r2.json" "minReceiver '999999999.0.0' is not the note's version"
cp "$tmp/policy.reviewed" "$POL"
install_signer || fail "re-install the reviewed policy" "$(tail -5 "$tmp/install.out")"
unset K2SIGN_TEST_NOW NOW

finish
