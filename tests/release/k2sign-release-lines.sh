#!/usr/bin/env bash
# k2sign-release-lines.sh — release lines in the signer: a maintenance release
# on an older major.minor (K2 0.46.21 after K5 0.47.4) once an admin has opened
# the line (`k2sign-admin open-line 0.46 --from-tag v0.46.20`), its base on
# GitHub's release/0.46 and descended from the tag; the newest line unchanged;
# close-line; the state from before release lines read as it is. In test mode:
# macOS, throwaway keys, an openssl P-256 key standing in for the approver, a
# fake GitHub API.
#   bash tests/release/k2sign-release-lines.sh
source "$(dirname "$0")/k2sign_fixture.sh"
ready
NOW="$(date +%s)"
export K2SIGN_TEST_NOW="$NOW"
STATE="$TROOT/var/k2sign/state"
SESS="$STATE/sessions"
LINES="$STATE/lines.json"
LAUDIT="$AUDIT/lines"
REPOP="/repos/Alakazam-211/K2"
B3="$(printf 'c%.0s' $(seq 40))"
T20="$(printf '2%.0s' $(seq 40))"
T21="$(printf 'd%.0s' $(seq 40))"
T451="$(printf '4%.0s' $(seq 40))"
APP=(K2.app.tar.gz)
LINUX=(K2.app.tar.gz k2-daemon-linux-x86_64)

last_v() { tr -d '\n' < "$STATE/last_version"; }
json_at() { # <file> <dotted path>: the value as JSON (absent: "<absent>")
    python3 -I -c '
import json, sys
d = json.load(open(sys.argv[1]))
for k in sys.argv[2].split("."):
    d = d.get(k, "<absent>") if isinstance(d, dict) else "<absent>"
print(json.dumps(d))' "$1" "$2"
}
status_at() { "$K" status "$1" > "$tmp/st.json" 2>"$tmp/st.err" || { echo "status failed: $(cat "$tmp/st.err")"; return; }; json_at "$tmp/st.json" "$2"; }
sa() { bash -c 'source "$1"; source "$2"; shift 2; "$@"' _ "$TREE/scripts/lib/sign-updater.sh" "$TREE/scripts/lib/sign-approve.sh" "$@"; }
open_session() { # <version> <base> assets…: the Touch ID path (challenge, then approve)
    local v="$1" b="$2"; shift 2
    "$K" challenge "$v" "$b" "$@" > "$tmp/c.json" 2>"$tmp/c.err" || { echo "challenge $v: $(cat "$tmp/c.err")"; return 1; }
    approve_with "$tmp/keys/approver.key" "$tmp/c.json" "$tmp/c.der"
    "$K" approve "$(nonce_of "$tmp/c.json")" < "$tmp/c.der" > /dev/null 2>"$tmp/c.err" || { echo "approve $v: $(cat "$tmp/c.err")"; return 1; }
}
adm_approve() { "$ADM" approve "$@" > /dev/null 2>"$tmp/e" || fail "admin approve $*" "$(cat "$tmp/e")"; }
sign_bytes() { # <name> <asset> <version> <text>
    printf '%s\n' "$4" > "$tmp/f-$2"
    check_in "$1" "$tmp/f-$2" 0 "" env K2SIGN_TEST_EVIDENCE=accept "$K" sign u2 "$2" "$3" raw
}
n_lines() { { grep -c "$1" "$2" || true; } | tr -d ' '; }

echo "== today's state, from a signer before release lines =="
adm_approve 0.45.3 "$B1" "${APP[@]}"
adm_approve 0.46.20 "$B1" "${LINUX[@]}"
sign_bytes "0.46.20 signs its app (the K2 line's last release)" K2.app.tar.gz 0.46.20 "k2 0.46.20 app"
adm_approve 0.47.4 "$B1" "${APP[@]}"
# What a signer before release lines leaves: last_version and the sessions,
# with none of this signer's session fields and no lines.json.
rm -f "$LINES"
python3 -I - "$SESS" <<'PY'
import glob, json, os, sys
for p in glob.glob(os.path.join(sys.argv[1], "*.json")):
    s = json.load(open(p))
    for k in ("line", "line_kind", "prev_line_last"):
        s.pop(k, None)
    json.dump(s, open(p, "w"), sort_keys=True)
PY
[ "$(last_v)" = 0.47.4 ] && [ ! -e "$LINES" ] && pass "the old format: state/last_version 0.47.4, no lines.json" \
    || fail "old-format state" "$(last_v); $(ls "$STATE")"

echo "== migration: last_version 0.47.4 is line 0.47's last version; nothing rewritten =="
[ "$(status_at 0.47.5 last_version)" = '"0.47.4"' ] && pass "status 0.47.5: last_version 0.47.4" || fail "0.47.5 last" "$(cat "$tmp/st.json")"
[ "$(json_at "$tmp/st.json" line.kind)" = '"newest"' ] && [ "$(json_at "$tmp/st.json" line.line)" = '"0.47"' ] \
    && [ "$(json_at "$tmp/st.json" line.last)" = '"0.47.4"' ] && [ "$(json_at "$tmp/st.json" line.branch)" = '"main"' ] \
    && pass "…line 0.47 is the newest line, its last version 0.47.4, its branch main" || fail "0.47 line" "$(cat "$tmp/st.json")"
[ "$(status_at 0.46.21 line.kind)" = '"older"' ] && [ "$(json_at "$tmp/st.json" global_last_version)" = '"0.47.4"' ] \
    && [ "$(json_at "$tmp/st.json" line.newest)" = '"0.47"' ] && pass "status 0.46.21: line 0.46 is an older line, not open" \
    || fail "0.46 line" "$(cat "$tmp/st.json")"
[ ! -e "$LINES" ] && [ "$(last_v)" = 0.47.4 ] && pass "…reading it wrote nothing" || fail "status wrote state"
check "a session for an old-format version still reads (status 0.46.20)" 0 '"by": "admin"' "$K" status 0.46.20

echo "== before open-line: 0.46.21 is refused =="
check "challenge 0.46.21: refused, older line not open" 3 \
    "0.46.21 is on release line 0.46, older than the newest line 0.47 (last version 0.47.4)" \
    "$K" challenge 0.46.21 "$B2" "${LINUX[@]}"
grep -qF "k2sign-admin open-line 0.46 --from-tag" "$tmp/out" && pass "…and says how to open it" || fail "open-line hint" "$(cat "$tmp/out")"
check "admin approve 0.46.21 (break-glass): refused the same" 3 "older than the newest line 0.47" \
    "$ADM" approve 0.46.21 "$B2" "${LINUX[@]}"
check "the release path (sign-approve.sh) stops there too" 1 "older than the newest line 0.47" \
    sa k2sa_open_session 0.46.21 "$B2" "${LINUX[@]}"
[ ! -e "$SESS/0.46.21.json" ] && [ ! -e "$LINES" ] && [ "$(last_v)" = 0.47.4 ] \
    && pass "…no session, no lines.json, last_version 0.47.4" || fail "refusal changed state"

echo "== the newest line works as before =="
check "0.47.3 is not newer than 0.47.4" 3 "0.47.3 is not newer than 0.47.4" "$K" challenge 0.47.3 "$B2" "${APP[@]}"
r="$(open_session 0.47.5 "$B2" "${APP[@]}")" && pass "0.47.5 approves (the Touch ID path), no extra step" || fail "0.47.5" "$r"
[ "$(last_v)" = 0.47.5 ] && pass "…last_version 0.47.5" || fail "last_version" "$(last_v)"
[ "$(json_at "$SESS/0.47.5.json" line)" = '"0.47"' ] && [ "$(json_at "$SESS/0.47.5.json" line_kind)" = '"newest"' ] \
    && [ "$(json_at "$SESS/0.47.5.json" prev_last_version)" = '"0.47.4"' ] && pass "…its session: line 0.47 (newest), prev_last_version 0.47.4" \
    || fail "0.47.5 session" "$(cat "$SESS/0.47.5.json")"
[ ! -e "$LINES" ] && pass "…and still no lines.json (the newest line's last is last_version)" || fail "lines.json written" "$(cat "$LINES")"
check "0.47.5 again: already approved" 3 "0.47.5 already has an approved session" "$K" challenge 0.47.5 "$B2" "${APP[@]}"

echo "== open-line: refusals =="
check "no --from-tag: usage" 2 "open-line <major.minor> --from-tag" "$ADM" open-line 0.46
check "a bad line: usage" 2 "bad release line" "$ADM" open-line 0.46.1 --from-tag v0.46.20
check "a tag that isn't v<x.y.z>: usage" 2 "must name a release tag" "$ADM" open-line 0.46 --from-tag 0.46.20
check "a bad --commit: usage" 2 "open-line <major.minor>" "$ADM" open-line 0.46 --from-tag v0.46.20 --commit nope
check "an unknown flag: usage" 2 "unknown flag --force" "$ADM" open-line 0.46 --from-tag v0.46.20 --force
check "a tag on another line: refused" 3 "v0.45.1 is not on release line 0.46" "$ADM" open-line 0.46 --from-tag v0.45.1
check "the newest line: refused (needs no opening)" 3 "release line 0.47 is the newest line (last version 0.47.5)" \
    "$ADM" open-line 0.47 --from-tag v0.47.4
check "a newer line: refused" 3 "release line 0.48 is newer than the newest line" "$ADM" open-line 0.48 --from-tag v0.48.0
check "no such tag on GitHub: refused" 3 "no tag v0.46.20 on GitHub yet" "$ADM" open-line 0.46 --from-tag v0.46.20
route "$REPOP/git/ref/tags/v0.46.20" "{\"object\": {\"type\": \"commit\", \"sha\": \"$T20\"}}"
check "--commit that isn't the tag's: refused" 3 "GitHub's v0.46.20 names $T20, not the --commit $B3" \
    "$ADM" open-line 0.46 --from-tag v0.46.20 --commit "$B3"
[ ! -e "$LINES" ] && [ ! -e "$LAUDIT/0.46.tsv" ] && pass "…the refusals wrote nothing (no lines.json, no audit line)" \
    || fail "open-line refusal wrote state" "$(ls "$STATE" "$AUDIT")"

echo "== open-line 0.46 --from-tag v0.46.20 =="
check "open-line 0.46 --from-tag v0.46.20 --commit <its sha>" 0 "release line 0.46 is open as a maintenance line from v0.46.20" \
    env SUDO_USER=alice "$ADM" open-line 0.46 --from-tag v0.46.20 --commit "$T20"
grep -qF '"last": "0.46.20"' "$tmp/out" && grep -qF '"branch": "release/0.46"' "$tmp/out" && grep -qF '"opened_by": "alice"' "$tmp/out" \
    && pass "…prints the line: last 0.46.20, branch release/0.46, opened by the sudo user" || fail "open-line output" "$(cat "$tmp/out")"
python3 -I - "$LINES" "$T20" "$NOW" <<'PY' && pass "lines.json: line 0.46 open from v0.46.20 at its commit, last 0.46.20, when and who" || fail "lines.json" "$(cat "$LINES")"
import json, sys
j = json.load(open(sys.argv[1]))
r = j["lines"]["0.46"]
m = r["maintenance"]
assert j["format"] == 1, j
assert r["last"] == "0.46.20", r
assert m == {"state": "open", "from_tag": "v0.46.20", "from_commit": sys.argv[2], "opened": int(sys.argv[3]),
             "opened_by": "alice"}, m
assert "0.47" not in j["lines"], j
PY
line="$(tail -1 "$LAUDIT/0.46.tsv")"
case "$line" in
    "$(date -u -r "$NOW" +%Y-%m-%dT%H:%M:%SZ)"$'\t'RELEASE-LINE-OPENED-BY-ADMIN$'\t'0.46$'\t'v0.46.20$'\t'"$T20"$'\t'"opened as a maintenance line by alice; its last version is 0.46.20; a new version on it must be above that, its base on release/0.46 and descended from v0.46.20; the newest line stays 0.47 (last_version 0.47.5)")
        pass "audit/lines/0.46.tsv: RELEASE-LINE-OPENED-BY-ADMIN with when, who, the tag and its commit" ;;
    *) fail "open audit line" "$line" ;;
esac
head -1 "$LAUDIT/0.46.tsv" | grep -qx $'time\tevent\tline\ttag\tcommit\tdetail' && pass "…under its header" || fail "audit header" "$(head -1 "$LAUDIT/0.46.tsv")"
[ "$(last_v)" = 0.47.5 ] && pass "state/last_version stays 0.47.5 (history isn't rewritten)" || fail "last_version moved" "$(last_v)"
check "open it again: refused (already open)" 3 "release line 0.46 is already open as a maintenance line (from v0.46.20" \
    "$ADM" open-line 0.46 --from-tag v0.46.20
[ "$(status_at 0.46.21 line.kind)" = '"maintenance"' ] && [ "$(json_at "$tmp/st.json" last_version)" = '"0.46.20"' ] \
    && [ "$(json_at "$tmp/st.json" line.branch)" = '"release/0.46"' ] && [ "$(json_at "$tmp/st.json" line.from_tag)" = '"v0.46.20"' ] \
    && [ "$(json_at "$tmp/st.json" global_last_version)" = '"0.47.5"' ] \
    && pass "status 0.46.21: a maintenance line, last_version 0.46.20, branch release/0.46" || fail "status after open" "$(cat "$tmp/st.json")"

echo "== the line's rule: above its last version =="
check "0.46.19 is refused on the line" 3 "0.46.19 is not newer than 0.46.20 (the last version on release line 0.46)" \
    "$K" challenge 0.46.19 "$B2" "${LINUX[@]}"
check "0.46.20 is refused on the line (approved before)" 3 "0.46.20 already has an approved session" \
    "$K" challenge 0.46.20 "$B2" "${LINUX[@]}"
mv "$SESS/0.46.20.json" "$tmp/s20"
check "0.46.20 with its session moved aside: still refused (not newer)" 3 "0.46.20 is not newer than 0.46.20 (the last version on release line 0.46)" \
    "$K" challenge 0.46.20 "$B2" "${LINUX[@]}"
mv "$tmp/s20" "$SESS/0.46.20.json"
r="$(open_session 0.46.21 "$B2" "${LINUX[@]}")" && pass "0.46.21 approves (the Touch ID path) after open-line" || fail "0.46.21 approve" "$r"
[ "$(json_at "$SESS/0.46.21.json" line)" = '"0.46"' ] && [ "$(json_at "$SESS/0.46.21.json" line_kind)" = '"maintenance"' ] \
    && [ "$(json_at "$SESS/0.46.21.json" prev_line_last)" = '"0.46.20"' ] && [ "$(json_at "$SESS/0.46.21.json" prev_last_version)" = '"0.47.5"' ] \
    && pass "…its session: line 0.46 (maintenance), prev_line_last 0.46.20, prev_last_version 0.47.5" || fail "0.46.21 session" "$(cat "$SESS/0.46.21.json")"
[ "$(last_v)" = 0.47.5 ] && pass "…state/last_version stays 0.47.5" || fail "last_version" "$(last_v)"
python3 -I -c 'import json,sys; assert json.load(open(sys.argv[1]))["lines"]["0.46"]["last"] == "0.46.21"' "$LINES" \
    && pass "…line 0.46's last version is 0.46.21" || fail "line last" "$(cat "$LINES")"
tail -1 "$AUDIT/0.46.21/signatures.tsv" | grep -qF "; maintenance release on line 0.46 (base on release/0.46)" \
    && pass "…the APPROVED audit line says it is a maintenance release on line 0.46" || fail "APPROVED line" "$(tail -1 "$AUDIT/0.46.21/signatures.tsv")"
check "status 0.46.22: last_version 0.46.21 now" 0 '"last_version": "0.46.21"' "$K" status 0.46.22
check "the newest line is untouched: 0.47.3 is not newer than 0.47.5" 3 "0.47.3 is not newer than 0.47.5" \
    "$K" challenge 0.47.3 "$B2" "${APP[@]}"
r="$(open_session 0.47.6 "$B2" "${APP[@]}")" && [ "$(last_v)" = 0.47.6 ] && pass "0.47.6 approves on the newest line after 0.46.21" || fail "0.47.6" "$r"

echo "== Linux evidence on the line: the base on release/0.46, descended from v0.46.20 =="
python3 -I - "$tmp/lx" <<'PY'
import hashlib, os, struct, sys
def elf(size):
    h = bytearray(64)
    h[0:4] = b"\x7fELF"; h[4] = 2; h[5] = 1; h[6] = 1
    struct.pack_into("<H", h, 18, 62)
    struct.pack_into("<Q", h, 0x28, size - 2 * 64)
    struct.pack_into("<HH", h, 0x3A, 64, 2)
    return bytes(h) + os.urandom(size - 64)
ptyd = elf(8192)
body = elf(4096) + ptyd + hashlib.sha256(ptyd).hexdigest().encode() + b"\0K2_DAEMON_BUILD v=0.46.21 os=linux arch=x86_64;"
open(sys.argv[1], "wb").write(body)
PY
IDENT="https://github.com/Alakazam-211/K2/.github/workflows/daemon-binaries.yml@refs/tags/v0.46.21"
python3 -I - "$FIX/attest" "$tmp/lx" "$IDENT" "refs/tags/v0.46.21" "$T21" <<'PY'
import hashlib, json, os, sys
d, f, ident, ref, commit = sys.argv[1:6]
sha = hashlib.sha256(open(f, "rb").read()).hexdigest()
json.dump([{"verificationResult": {
    "statement": {"subject": [{"name": os.path.basename(f), "digest": {"sha256": sha}}]},
    "signature": {"certificate": {"subjectAlternativeName": ident, "sourceRepositoryRef": ref,
                                  "sourceRepositoryDigest": commit}}}}], open(os.path.join(d, sha + ".json"), "w"))
PY
route "$REPOP/git/ref/tags/v0.46.21" "{\"object\": {\"type\": \"commit\", \"sha\": \"$T21\"}}"
route "$REPOP/commits/$T21" "{\"sha\": \"$T21\", \"parents\": [{\"sha\": \"$B2\"}]}"
route "$REPOP/compare/$B2...$T21" '{"status": "ahead", "ahead_by": 1, "files": [{"filename": "package.json"}, {"filename": "Cargo.lock"}]}'
# main has moved on (the newest line's): the base is not on it, and that's fine here.
route "$REPOP/compare/$B2...main" '{"status": "diverged"}'
lsign() { "$K" sign u2 k2-daemon-linux-x86_64 0.46.21 raw < "$tmp/lx" > "$tmp/sig.out" 2> "$tmp/sig.err"; }
lrefuses() { # <name> <text>
    local rc=0; lsign || rc=$?
    if [ "$rc" = 3 ] && grep -qF -- "$2" "$tmp/sig.err"; then pass "$1"; else fail "$1" "rc=$rc $(cat "$tmp/sig.err")"; fi
}
lrefuses "no release/0.46 on GitHub: refused" "there is no branch release/0.46 on GitHub (release line 0.46's releases are pushed there)"
route "$REPOP/compare/$B2...release/0.46" '{"status": "diverged"}'
lrefuses "a base not on release/0.46: refused" "base commit is not on GitHub's release/0.46, release line 0.46's branch"
route "$REPOP/compare/$B2...release/0.46" '{"status": "ahead"}'
route "$REPOP/compare/$T20...$B2" '{"status": "diverged"}'
lrefuses "a base that doesn't descend from v0.46.20: refused" "base commit does not descend from v0.46.20 ($(printf '%.12s' "$T20")), where release line 0.46 was opened"
route "$REPOP/compare/$T20...$B2" '{"status": "behind"}'
lrefuses "…nor one behind it" "does not descend from v0.46.20"
route "$REPOP/compare/$T20...$B2" '{"status": "ahead"}'
: > "$FIX/api.log"
if lsign && "$MINISIGN" -V -P "$U2_LINE" -m "$tmp/lx" -x "$tmp/sig.out" -q; then
    pass "on release/0.46 and descended from v0.46.20: the Linux daemon signs (main diverged doesn't matter)"
else
    fail "maintenance Linux sign" "$(cat "$tmp/sig.err")"
fi
grep -qx "$REPOP/compare/$B2...release/0.46" "$FIX/api.log" && grep -qx "$REPOP/compare/$T20...$B2" "$FIX/api.log" \
    && ! grep -q "\.\.\.main$" "$FIX/api.log" && pass "…the signer asked GitHub about release/0.46 and v0.46.20's commit, never main" \
    || fail "api calls" "$(cat "$FIX/api.log")"

echo "== reset-unpublished and cancel-session, per line =="
check "reset-unpublished 0.46.21 works on the line" 0 "release line 0.46's last version stays 0.46.21" \
    "$ADM" reset-unpublished 0.46.21 --not-published
check "reset-unpublished 0.46.20: refused, below the line's last" 3 "release line 0.46's last version is 0.46.21, above 0.46.20" \
    "$ADM" reset-unpublished 0.46.20 --not-published
check "the re-run on the line: one replacement approval (no session file, nothing signed)" 0 "signing session" \
    sa k2sa_open_session 0.46.21 "$B3" "${LINUX[@]}"
grep -qF "approved before (no session file now) and signed nothing: asking to RE-approve" "$tmp/out" \
    && pass "…the replacement path, from the line's last_version in status" || fail "replacement path" "$(cat "$tmp/out")"
adm_approve 0.46.22 "$B3" "${APP[@]}"
python3 -I -c 'import json,sys; assert json.load(open(sys.argv[1]))["lines"]["0.46"]["last"] == "0.46.22"' "$LINES" \
    && pass "0.46.22 (admin approve): line 0.46's last 0.46.22" || fail "0.46.22" "$(cat "$LINES")"
check "cancel-session 0.46.22: the line's last version goes back" 0 "release line 0.46's last version is 0.46.21 again (was 0.46.22)" \
    env SUDO_USER=alice "$ADM" cancel-session 0.46.22
python3 -I -c 'import json,sys; assert json.load(open(sys.argv[1]))["lines"]["0.46"]["last"] == "0.46.21"' "$LINES" \
    && [ "$(last_v)" = 0.47.6 ] && pass "…lines.json 0.46.21; state/last_version stays 0.47.6" || fail "cancel restore" "$(cat "$LINES"; last_v)"
tail -1 "$LAUDIT/0.46.tsv" | grep -qF $'LINE-LAST-VERSION-RESTORED-BY-ADMIN\t0.46\t\t\t0.46.22 -> 0.46.21' \
    && pass "…audited in audit/lines/0.46.tsv" || fail "restore audit" "$(tail -1 "$LAUDIT/0.46.tsv")"

echo "== a line opened after more releases: its last version from the state, not the tag =="
route "$REPOP/git/ref/tags/v0.45.1" "{\"object\": {\"type\": \"commit\", \"sha\": \"$T451\"}}"
check "open-line 0.45 --from-tag v0.45.1" 0 "its next version must be above 0.45.3" "$ADM" open-line 0.45 --from-tag v0.45.1
check "…0.45.2 is refused (0.45.3 was approved on the line before)" 3 "0.45.2 is not newer than 0.45.3 (the last version on release line 0.45)" \
    "$K" challenge 0.45.2 "$B2" "${APP[@]}"

echo "== successor notes on a maintenance line: released versions only =="
NB="$(printf 'f%.0s' $(seq 40))"
check "a note for 0.46.23 (not released on the line) is refused" 3 "release line 0.46's last version 0.46.21, not 0.46.23" \
    "$K" challenge 0.46.23 "$NB" k2-successor.json
check "a note for 0.46.21 is allowed" 0 "" "$K" challenge 0.46.21 "$NB" k2-successor.json

echo "== close-line =="
check "close-line 0.47 (the newest line, never opened): refused" 3 "release line 0.47 is not open as a maintenance line" "$ADM" close-line 0.47
check "close-line with no line: usage" 2 "close-line <major.minor>" "$ADM" close-line
check "close-line 0.46" 0 "release line 0.46 is closed" env SUDO_USER=bob "$ADM" close-line 0.46
case "$(tail -1 "$LAUDIT/0.46.tsv")" in
    *$'\t'RELEASE-LINE-CLOSED-BY-ADMIN$'\t'0.46$'\t'v0.46.20$'\t'"$T20"$'\t'"closed by bob; its last version is 0.46.21; opened "*" by alice")
        pass "audit/lines/0.46.tsv: RELEASE-LINE-CLOSED-BY-ADMIN, by whom" ;;
    *) fail "close audit line" "$(tail -1 "$LAUDIT/0.46.tsv")" ;;
esac
check "a new session on the closed line is refused" 3 "release line 0.46 was closed by an admin" "$K" challenge 0.46.22 "$B3" "${APP[@]}"
check "…and the admin's break-glass approve" 3 "release line 0.46 was closed by an admin" "$ADM" approve 0.46.22 "$B3" "${APP[@]}"
check "…and a re-approval of its last session" 3 "a re-approval for 0.46.21 is refused" "$K" challenge 0.46.21 "$B3" "${LINUX[@]}" --reapprove
check "status 0.46.22: line closed" 0 '"kind": "closed"' "$K" status 0.46.22
check "close it again: refused" 3 "release line 0.46 is not open as a maintenance line (closed" "$ADM" close-line 0.46
r="$(open_session 0.47.7 "$B2" "${APP[@]}")" && pass "the newest line still approves (0.47.7)" || fail "0.47.7" "$r"
check "open it again" 0 "its next version must be above 0.46.21" "$ADM" open-line 0.46 --from-tag v0.46.20
python3 -I -c '
import json, sys
r = json.load(open(sys.argv[1]))["lines"]["0.46"]
assert r["maintenance"]["state"] == "open" and r["last"] == "0.46.21", r
assert [h["state"] for h in r["history"]] == ["closed"] and r["history"][0]["closed_by"] == "bob", r' "$LINES" \
    && pass "…the closed record is kept in its history; the last version stays 0.46.21" || fail "reopen" "$(cat "$LINES")"
tail -1 "$LAUDIT/0.46.tsv" | grep -qF "; opened again (closed " && pass "…audited as opened again" || fail "reopen audit" "$(tail -1 "$LAUDIT/0.46.tsv")"
[ "$(n_lines RELEASE-LINE-OPENED-BY-ADMIN "$LAUDIT/0.46.tsv")" = 2 ] && [ "$(n_lines RELEASE-LINE-CLOSED-BY-ADMIN "$LAUDIT/0.46.tsv")" = 1 ] \
    && pass "the line's audit log keeps every open and close" || fail "audit counts" "$(cat "$LAUDIT/0.46.tsv")"

echo "== fails closed =="
cp "$LINES" "$tmp/lines.bak"
printf 'not json\n' > "$LINES"
check "a corrupt lines.json refuses an approval" 3 "state/lines.json is corrupt" "$K" challenge 0.47.8 "$B2" "${APP[@]}"
printf '{"format": 1, "lines": {"0.46": {"last": "0.45.9"}}}\n' > "$LINES"
check "a line's last version off the line refuses" 3 "line 0.46's last version '0.45.9' is not a version on it" "$K" status 0.46.22
cp "$tmp/lines.bak" "$LINES"
check "the verbs are listed among the admin verbs" 2 "open-line" "$ADM" no-such-verb
grep -qF "close-line" "$tmp/out" && pass "…close-line too" || fail "close-line not listed" "$(cat "$tmp/out")"

finish
