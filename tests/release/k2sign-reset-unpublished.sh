#!/usr/bin/env bash
# k2sign-reset-unpublished.sh — `k2sign-admin reset-unpublished` and
# scripts/k2sign/reset-unpublished.sh (0.47.4, 12-09: a release run signed two
# Mac update bundles, then a later step failed before any push, tag, release or
# feed; the signer's one-sha-per-asset rule then refused the fixed run's bytes
# under the same, never-published number). In test mode: macOS, throwaway
# keys, an openssl P-256 key standing in for the Secure Enclave one, and gh,
# git and curl stand-ins for the wrapper's network checks.
#   bash tests/release/k2sign-reset-unpublished.sh
source "$(dirname "$0")/k2sign_fixture.sh"
ready
NOW="$(date +%s)"
export K2SIGN_TEST_NOW="$NOW"
ASSETS=(K2.app.tar.gz k2-daemon-linux-x86_64)
STATE="$TROOT/var/k2sign/state"
SESS="$STATE/sessions"
REG="$STATE/assets"
COMP="$STATE/compute"
B3="$(printf 'c%.0s' $(seq 40))"
V=0.46.30
LOG="$AUDIT/$V/signatures.tsv"
EVENT=RELEASE-RESET-UNPUBLISHED-BY-ADMIN

field() { python3 -I -c 'import json,sys; d=json.load(open(sys.argv[1])); print(json.dumps(d.get(sys.argv[2], "<absent>")))' "$1" "$2"; }
last_v() { tr -d '\n' < "$STATE/last_version"; }
n_lines() { { grep -c "$1" "$2" || true; } | tr -d ' '; }
sha() { /usr/bin/shasum -a 256 "$1" | awk '{print $1}'; }
sa() { bash -c 'source "$1"; source "$2"; shift 2; "$@"' _ "$TREE/scripts/lib/sign-updater.sh" "$TREE/scripts/lib/sign-approve.sh" "$@"; }
# sign_bytes <name> <asset> <version> <text>: sign a file holding <text> (test evidence).
sign_bytes() {
    printf '%s\n' "$4" > "$tmp/f-$2"
    check_in "$1" "$tmp/f-$2" 0 "" env K2SIGN_TEST_EVIDENCE=accept "$K" sign u2 "$2" "$3" raw
}
# at <seconds>: move the signer's clock (each reset's aside names carry the second).
at() { export K2SIGN_TEST_NOW=$((NOW + $1)); }

echo "== a release run signs two files, registers compute evidence, then fails before publishing =="
"$ADM" approve 0.46.10 "$B1" K2.app.tar.gz >/dev/null 2>"$tmp/e" || fail "admin approve 0.46.10" "$(cat "$tmp/e")"
check "$V approved on base B1 (the release path)" 0 "signing session" sa k2sa_open_session "$V" "$B1" "${ASSETS[@]}"
sign_bytes "u2 signs K2.app.tar.gz (old bytes)" K2.app.tar.gz "$V" "app build one"
OLD_APP="$(sha "$tmp/f-K2.app.tar.gz")"
sign_bytes "u2 signs k2-daemon-linux-x86_64 (old bytes)" k2-daemon-linux-x86_64 "$V" "daemon build one"
OLD_DAEMON="$(sha "$tmp/f-k2-daemon-linux-x86_64")"
printf '{"bundle": {}, "summary": {"tree": "t1", "jobs": {}}}\n' > "$COMP/$V.json"
chmod 600 "$COMP/$V.json"
cp "$SESS/$V.json" "$tmp/old-session.json"; cp "$REG/$V.tsv" "$tmp/old-registry.tsv"; cp "$COMP/$V.json" "$tmp/old-compute.json"
check "status: used" 0 '"unused": false' "$K" status "$V"
check "the fix's run (base B2) is refused: the approval was used" 1 "so it is never replaced" sa k2sa_open_session "$V" "$B2" "${ASSETS[@]}"
check "cancel-session refuses it too" 3 "has signatures" "$ADM" cancel-session "$V"
n_before="$(wc -l < "$LOG" | tr -d ' ')"
cp "$LOG" "$tmp/log-before"

echo "== refusals =="
check "without --not-published: refused" 3 "needs --not-published" "$ADM" reset-unpublished "$V"
check "an unknown flag is usage" 2 "unknown flag --force" "$ADM" reset-unpublished "$V" --not-published --force
check "no version is usage" 2 "reset-unpublished <version> --not-published" "$ADM" reset-unpublished --not-published
check "a bad version is usage" 2 "bad version" "$ADM" reset-unpublished ../0.46.30 --not-published
check "nothing to reset (a version above last_version, never approved)" 3 "0.46.35 has nothing to reset" "$ADM" reset-unpublished 0.46.35 --not-published
cmp -s "$SESS/$V.json" "$tmp/old-session.json" && cmp -s "$REG/$V.tsv" "$tmp/old-registry.tsv" \
    && [ "$(wc -l < "$LOG" | tr -d ' ')" = "$n_before" ] && [ "$(last_v)" = "$V" ] \
    && pass "…the refusals changed nothing (session, registry, audit, last_version)" || fail "a refusal changed state"
# A newer version approved: the older one is never reset.
cp "$STATE/last_version" "$tmp/lv"
printf '0.46.31\n' > "$STATE/last_version"
check "last_version above the version: refused" 3 "state/last_version is 0.46.31, above $V" "$ADM" reset-unpublished "$V" --not-published
cp "$tmp/lv" "$STATE/last_version"
[ -e "$SESS/$V.json" ] && [ -e "$REG/$V.tsv" ] && [ -e "$COMP/$V.json" ] && pass "…and nothing moved" || fail "moved on refusal"
# Never through a symlink.
mv "$REG/$V.tsv" "$tmp/real.tsv"; ln -s "$tmp/real.tsv" "$REG/$V.tsv"
check "a symlinked registry is refused" 3 "a symlink is refused" "$ADM" reset-unpublished "$V" --not-published
rm "$REG/$V.tsv"; mv "$tmp/real.tsv" "$REG/$V.tsv"
[ "$(n_lines "$EVENT" "$LOG")" = 0 ] && pass "…no reset line in the audit log yet" || fail "reset line on refusal"

echo "== the reset =="
at 60
STAMP1="$(date -u -r "$K2SIGN_TEST_NOW" +%Y%m%dT%H%M%SZ)"
check "reset-unpublished $V --not-published" 0 "$V reset (recorded in audit/$V/signatures.tsv" "$ADM" reset-unpublished "$V" --not-published
grep -qF "state/last_version stays $V" "$tmp/out" && pass "…it says last_version stays $V" || fail "last_version text" "$(cat "$tmp/out")"
[ ! -e "$SESS/$V.json" ] && [ ! -e "$REG/$V.tsv" ] && [ ! -e "$COMP/$V.json" ] && pass "session, registry and compute evidence are gone from their names" \
    || fail "files still there" "$(ls "$SESS" "$REG" "$COMP")"
cmp -s "$SESS/$V.json.reset-$STAMP1" "$tmp/old-session.json" && cmp -s "$REG/$V.tsv.reset-$STAMP1" "$tmp/old-registry.tsv" \
    && cmp -s "$COMP/$V.json.reset-$STAMP1" "$tmp/old-compute.json" \
    && pass "…set aside as <name>.reset-$STAMP1 with the old contents" || fail "aside files" "$(ls "$SESS" "$REG" "$COMP")"
[ "$(last_v)" = "$V" ] && pass "state/last_version is still $V" || fail "last_version" "$(last_v)"
[ "$(n_lines $'\tSIGNED\tu2\tK2.app.tar.gz\t'"$OLD_APP" "$LOG")" = 1 ] && [ "$(n_lines $'\tSIGNED\tu2\tk2-daemon-linux-x86_64\t'"$OLD_DAEMON" "$LOG")" = 1 ] \
    && pass "the audit log still has the old SIGNED lines" || fail "old SIGNED lines" "$(cat "$LOG")"
head -n "$n_before" "$LOG" | cmp -s - "$tmp/log-before" \
    && [ "$(wc -l < "$LOG" | tr -d ' ')" = $((n_before + 1)) ] && pass "…nothing in it was edited or removed; one line added" || fail "audit changed" "$(cat "$LOG")"
line="$(tail -1 "$LOG")"
case "$line" in
    *$'\t'"$EVENT"$'\t'*"reset: $V was never published (no tag, no release, no feed entry); set aside: sessions/$V.json.reset-$STAMP1, assets/$V.tsv.reset-$STAMP1, compute/$V.json.reset-$STAMP1; registry held: K2.app.tar.gz $OLD_APP, k2-daemon-linux-x86_64 $OLD_DAEMON; session: base $B1, 2 signature(s), approved "*"; compute evidence: tree t1; 2 earlier SIGNED line(s) stay in this log and no longer count")
        pass "the reset line records the fix: assets and shas, base and count, aside names" ;;
    *) fail "reset line" "$line" ;;
esac
check "status: unused now" 0 '"unused": true' "$K" status "$V"
check "a plain challenge for $V is still refused (not newer)" 3 "is not newer than $V" "$K" challenge "$V" "$B2" "${ASSETS[@]}"

echo "== the re-run: the normal release path =="
check "the fix's run (base B2): one approval, the replacement of an approval with no session file" 0 "signing session" \
    sa k2sa_open_session "$V" "$B2" "${ASSETS[@]}"
grep -qF "approved before (no session file now) and signed nothing: asking to RE-approve" "$tmp/out" \
    && pass "…it took the no-session-file replacement path" || fail "path" "$(cat "$tmp/out")"
[ "$(field "$SESS/$V.json" base_commit)" = "\"$B2\"" ] && [ "$(field "$SESS/$V.json" count)" = 0 ] && [ "$(last_v)" = "$V" ] \
    && pass "the new session: base B2, count 0; last_version $V" || fail "new session" "$(cat "$SESS/$V.json")"
grep -q $'\tSESSION-REPLACED\t' "$LOG" && pass "audit: SESSION-REPLACED after the reset" || fail "replaced line" "$(cat "$LOG")"
sign_bytes "K2.app.tar.gz with NEW bytes signs" K2.app.tar.gz "$V" "app build two"
NEW_APP="$(sha "$tmp/f-K2.app.tar.gz")"
sign_bytes "k2-daemon-linux-x86_64 with its OLD bytes signs too (no special case)" k2-daemon-linux-x86_64 "$V" "daemon build one"
grep -qxF "K2.app.tar.gz	$NEW_APP" "$REG/$V.tsv" && grep -qxF "k2-daemon-linux-x86_64	$OLD_DAEMON" "$REG/$V.tsv" \
    && pass "the new registry holds the re-run's shas" || fail "new registry" "$(cat "$REG/$V.tsv")"
printf 'app build three\n' > "$tmp/f3"
check_in "the one-sha-per-asset rule holds again after the reset" "$tmp/f3" 3 "REFUSED-SWAP: K2.app.tar.gz already signed as $NEW_APP" \
    env K2SIGN_TEST_EVIDENCE=accept "$K" sign u2 K2.app.tar.gz "$V" raw
check "status: used again (only the lines after the reset count)" 0 '"unused": false' "$K" status "$V"
check "cancel-session names only the re-run's signatures" 3 "has signatures" "$ADM" cancel-session "$V"
[ "$(grep -o 'audit: ' "$tmp/out" | wc -l | tr -d ' ')" = 2 ] && pass "…two audit signatures (the re-run's), not the old two" \
    || fail "old signatures still count" "$(cat "$tmp/out")"

echo "== a second reset later: only lines after the LAST reset count =="
at 120
STAMP2="$(date -u -r "$K2SIGN_TEST_NOW" +%Y%m%dT%H%M%SZ)"
check "the second reset" 0 "$V reset" "$ADM" reset-unpublished "$V" --not-published
[ "$(n_lines "$EVENT" "$LOG")" = 2 ] && pass "two reset lines in the audit log" || fail "reset count" "$(cat "$LOG")"
case "$(tail -1 "$LOG")" in
    *"set aside: sessions/$V.json.reset-$STAMP2, assets/$V.tsv.reset-$STAMP2; registry held: K2.app.tar.gz $NEW_APP, k2-daemon-linux-x86_64 $OLD_DAEMON; session: base $B2, 2 signature(s), "*"compute evidence: none; 2 earlier SIGNED line(s)"*)
        pass "…the second line counts only the re-run's two signatures (no compute evidence this time)" ;;
    *) fail "second reset line" "$(tail -1 "$LOG")" ;;
esac
[ -e "$SESS/$V.json.reset-$STAMP1" ] && [ -e "$SESS/$V.json.reset-$STAMP2" ] && [ -e "$REG/$V.tsv.reset-$STAMP1" ] \
    && pass "both resets' aside files are kept" || fail "aside files" "$(ls "$SESS" "$REG")"
check "status: unused after the second reset" 0 '"unused": true' "$K" status "$V"
check "a third run (base B3) approves" 0 "signing session" sa k2sa_open_session "$V" "$B3" "${ASSETS[@]}"
sign_bytes "…and signs once more under $V" K2.app.tar.gz "$V" "app build four"
check "used again: one SIGNED line after the last reset" 0 '"unused": false' "$K" status "$V"
cp "$LOG" "$tmp/log-before3"
check "a reset in the same second as an earlier one is refused (aside names are never replaced)" 3 "already exists" \
    "$ADM" reset-unpublished "$V" --not-published
cmp -s "$LOG" "$tmp/log-before3" && [ -e "$SESS/$V.json" ] && pass "…before writing the audit line or moving anything" || fail "same-second refusal changed state"
at 180
check "the third reset" 0 "$V reset" "$ADM" reset-unpublished "$V" --not-published
check "right after a reset: nothing to reset (the SIGNED lines before it no longer count)" 3 "$V has nothing to reset" \
    "$ADM" reset-unpublished "$V" --not-published
check "no session after a reset: signing waits for the re-approval" 3 "no approved signing session for $V" \
    env K2SIGN_TEST_EVIDENCE=accept "$K" sign u2 K2.app.tar.gz "$V" raw

echo "== the wrapper: scripts/k2sign/reset-unpublished.sh =="
STUBS="$tmp/stubs"; mkdir -p "$STUBS"
cat > "$STUBS/gh" <<'SH'
#!/bin/bash
case "$1 $2" in
    "api repos/Alakazam-211/K2") echo Alakazam-211/K2 ;;
    "api repos/"*) echo "gh: Not Found (HTTP 404)" >&2; exit 1 ;;
    "release view") [ -n "${STUB_RELEASE:-}" ] && { echo '{"tagName":"x"}'; exit 0; }; echo "release not found" >&2; exit 1 ;;
    *) echo "gh stub: $*" >&2; exit 9 ;;
esac
SH
cat > "$STUBS/git" <<'SH'
#!/bin/bash
[ "$1" = -C ] && shift 2
case "$1" in
    ls-remote) [ -z "${STUB_TAG:-}" ] || printf '%s\t%s\n' 0123456789abcdef0123456789abcdef01234567 "${@: -1}"; exit 0 ;;
    remote) echo https://example.invalid/origin.git ;;
    *) echo "git stub: $*" >&2; exit 9 ;;
esac
SH
cat > "$STUBS/curl" <<'SH'
#!/bin/bash
out=""; url="${@: -1}"
while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift ;; esac; shift; done
[ -z "${STUB_NET_DOWN:-}" ] || { echo "curl: (6) Could not resolve host" >&2; exit 6; }
case "$url" in
    https://dl.k5.dev/*) printf 'not found' > "$out"; printf 404 ;;
    *k2-feed/latest.json) printf '{"version": "%s"}\n' "${STUB_FEED_VERSION:-0.46.20}" > "$out"; printf 200 ;;
    *) printf '{"version": "0.46.20", "url": "https://github.com/x/y/releases/download/v0.46.20/a"}\n' > "$out"; printf 200 ;;
esac
SH
chmod +x "$STUBS/gh" "$STUBS/git" "$STUBS/curl"
export K2RU_GH="$STUBS/gh" K2RU_GIT="$STUBS/git" K2RU_CURL="$STUBS/curl"
cp "$REPO/scripts/lib/release-repo.sh" "$TREE/scripts/lib/"
mkdir -p "$TREE/brand/k2" "$TREE/brand/k5"
cp "$REPO/brand/k2/brand.toml" "$TREE/brand/k2/"; cp "$REPO/brand/k5/brand.toml" "$TREE/brand/k5/"
W=0.46.40
"$ADM" approve "$W" "$B1" K2.app.tar.gz >/dev/null 2>"$tmp/e" || fail "admin approve $W" "$(cat "$tmp/e")"
sign_bytes "u2 signs K2.app.tar.gz under $W" K2.app.tar.gz "$W" "w build one"
RU="$TREE/scripts/k2sign/reset-unpublished.sh"
check "a tag on origin refuses" 3 "origin has the tag v$W" env STUB_TAG=1 bash "$RU" "$W"
check "a GitHub release refuses" 3 "Alakazam-211/K2 has a GitHub release v$W" env STUB_RELEASE=1 bash "$RU" "$W"
check "a feed naming the version refuses" 3 "k2-feed/latest.json names $W" env STUB_FEED_VERSION="$W" bash "$RU" "$W"
check "a feed it can't read refuses" 3 "can't read https://" env STUB_NET_DOWN=1 bash "$RU" "$W"
mv "$TREE/scripts/lib/release-repo.sh" "$tmp/release-repo.sh"
check "no release-repo.sh: refused (fails closed, even where bash 3.2 runs on past it)" 3 "the checks did not all run and pass" bash "$RU" "$W"
mv "$tmp/release-repo.sh" "$TREE/scripts/lib/release-repo.sh"
cp "$TREE/brand/k5/brand.toml" "$tmp/k5.toml"; grep -v '^update_feed' "$tmp/k5.toml" > "$TREE/brand/k5/brand.toml"
check "a feed URL it can't find: refused" 3 "can't read the feed URLs" bash "$RU" "$W"
cp "$tmp/k5.toml" "$TREE/brand/k5/brand.toml"
[ -e "$SESS/$W.json" ] && [ -e "$REG/$W.tsv" ] && [ "$(n_lines "$EVENT" "$AUDIT/$W/signatures.tsv")" = 0 ] \
    && pass "…the refusals never reached the signer" || fail "wrapper refusal reached the signer"
check "all clear: it checks, prints, then resets" 0 "$W reset" bash "$RU" "$W"
for t in "ok: no tag v$W on origin" "ok: no tag v$W on github.com/Alakazam-211/K2" "repo AlakazamLabs/K5: no such repo" \
         "ok: no GitHub release v$W on Alakazam-211/K2 (gh: release not found)" "k2-feed/latest.json names 0.46.20, not $W" \
         "k2-feed/daemon-latest.json names 0.46.20" "dl.k5.dev/k5/releases/latest/download/latest.json is not there (404)" \
         "releases/download/k5-feed/daemon-latest.json names 0.46.20" "dl.k5.dev/k5/releases/download/v$W/latest.json is not there (404)" \
         "reset-unpublished $W --not-published"; do
    grep -qF -- "$t" "$tmp/out" && pass "…prints: $t" || fail "wrapper output: $t" "$(cat "$tmp/out")"
done
[ ! -e "$SESS/$W.json" ] && [ "$(n_lines "$EVENT" "$AUDIT/$W/signatures.tsv")" = 1 ] && pass "…and the signer reset $W" || fail "wrapper reset"
check "the verb is listed among the admin verbs" 2 "reset-unpublished" "$ADM" no-such-verb

finish
