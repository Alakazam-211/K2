#!/usr/bin/env bash
# release-line.sh — release.sh's release lines (scripts/lib/release-line.sh),
# stubbed. Never runs release.sh, a real git push or gh: the lib runs against
# stand-ins, and release.sh's Step 8.6 (R2 web publish), Steps 8.9 + 9 (push,
# tag, gh release create) and Step 10.65 (the K2 feed, releases/latest) are
# cut out of release.sh as written and run against the same stand-ins.
#
#  - a maintenance release (its line older than origin/main's, or
#    K2_RELEASE_LINE=maintenance): pushes release/<line> (made at the approved
#    base when origin has none), never main; uploads only its own
#    app/<version>/ to R2 (--app-only: no loader, no app/current.json);
#    creates the release --latest=false and checks releases/latest didn't
#    move; still publishes k2-feed; prints the banner;
#  - releases/latest on the same line: the run asks for K2_RELEASE_MAKE_LATEST
#    (0 or 1) before anything is spent;
#  - the newest line: exactly as before (HEAD:main, the web publish, the
#    brand's Latest rule, `k2-feed.sh latest`).
#
# Run with: bash tests/packaging/release-line.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$ROOT/scripts/release.sh"
LIB="$ROOT/scripts/lib/release-line.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; echo "        $2" >&2; fail=$((fail + 1)); }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# The steps, as written in release.sh.
python3 -I - "$REL" "$tmp" <<'PY'
import sys
s, out = open(sys.argv[1]).read(), sys.argv[2]
def cut(name, start, ends):
    i = s.find(start)
    if i < 0:
        sys.exit("release.sh has no %r" % start)
    j = min((s.find(e, i + len(start)) for e in ends if s.find(e, i + len(start)) > 0), default=-1)
    if j < 0:
        sys.exit("release.sh: nothing ends %r" % start)
    open("%s/%s.sh" % (out, name), "w").write(s[i:j])
cut("step86", "# ── Step 8.6: Publish hosted-web SPA", ["# ── Step 8.65"])
cut("step89", "_rt_start 8.9:push-tag", ["# ── Step 9.5"])
cut("step1065", "# ── Step 10.65", ["# ── Step 10.8", "k2dry_step 10.7"])
cut("init", "# ── Release lines", ["\n\n"])
PY

mkdir -p "$tmp/bin" "$tmp/proj/scripts/lib"
cp "$LIB" "$tmp/proj/scripts/lib/release-line.sh"
cat > "$tmp/bin/git" <<'STUB'
#!/usr/bin/env bash
echo "git $*" >> "$STUB_CALLS"
case "$1" in
    fetch) [ "${STUB_FETCH_FAIL:-0}" = 0 ] ;;
    show) [ -n "${STUB_MAIN_VERSION:-}" ] || { echo "fatal: invalid object name" >&2; exit 128; }
          printf '{"name": "k2", "version": "%s"}\n' "$STUB_MAIN_VERSION" ;;
    ls-remote) exit "${STUB_LSREMOTE_RC:-0}" ;;
    log) echo "${STUB_HEAD_SUBJECT:-chore(release): $TAG}" ;;
    rev-parse)
        case "${*: -1}" in
            HEAD^) echo "b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0" ;;
            *) echo "c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1c1" ;;
        esac ;;
    push|tag) [ "${STUB_PUSH_FAIL:-0}" = 0 ] || { echo "! [rejected] (non-fast-forward)" >&2; exit 1; } ;;
    *) echo "git stub: $*" >&2; exit 9 ;;
esac
STUB
cat > "$tmp/bin/gh" <<'STUB'
#!/usr/bin/env bash
echo "gh $*" >> "$STUB_CALLS"
if [ "$1 $2" = "api repos/Alakazam-211/K2/releases/latest" ]; then
    n="$(cat "$STUB_LATEST_READS" 2>/dev/null || echo 0)"; echo $((n + 1)) > "$STUB_LATEST_READS"
    v="${STUB_LATEST-v0.46.20}"
    [ "$n" -ge 1 ] && [ -n "${STUB_LATEST_AFTER+set}" ] && v="$STUB_LATEST_AFTER"
    [ "${STUB_LATEST_ERR:-0}" = 0 ] || { echo "HTTP 502: Bad Gateway" >&2; exit 1; }
    [ -n "$v" ] || { echo "HTTP 404: Not Found (https://api.github.com/...)" >&2; exit 1; }
    echo "$v"; exit 0
fi
[ "$1 $2" = "release create" ] && exit 0
echo "gh stub: $*" >&2; exit 9
STUB
cat > "$tmp/proj/scripts/publish-web-bundles.sh" <<'STUB'
#!/usr/bin/env bash
echo "publish-web-bundles $*" >> "$STUB_CALLS"
STUB
cat > "$tmp/proj/scripts/k2-feed.sh" <<'STUB'
#!/usr/bin/env bash
echo "k2-feed $*" >> "$STUB_CALLS"
[ "$1" != latest ] || [ "${STUB_FEED_LATEST_FAIL:-0}" = 0 ]
STUB
cat > "$tmp/proj/scripts/private-docs-gate.sh" <<'STUB'
#!/usr/bin/env bash
exit 0
STUB
chmod +x "$tmp/bin/git" "$tmp/bin/gh" "$tmp/proj/scripts/"*.sh

# run <name> <version> <steps…>: a bash with the lib, stand-ins for the
# release.sh helpers the steps call, k2rl_init + k2rl_preflight (as Step 0
# does), then each step as cut out. Echoes the exit code.
run() {
    local name="$1" version="$2" rc=0
    shift 2
    export STUB_CALLS="$tmp/calls-$name" STUB_LATEST_READS="$tmp/reads-$name"
    : > "$STUB_CALLS"; rm -f "$STUB_LATEST_READS"
    # Step 9's one-shot `gh release create` (K2_RELEASE_UPLOAD_PARALLEL=0):
    # the flags it gets are what this test reads; the default uploader passes
    # the same GH_LATEST_FLAG to its draft and its publish
    # (tests/packaging/release-upload.sh).
    PATH="$tmp/bin:$PATH" VERSION="$version" TAG="v$version" PROJECT_DIR="$tmp/proj" RELEASE_REPO="Alakazam-211/K2" K2RN_PRODUCT=K2 \
        K2_RELEASE_UPLOAD_PARALLEL=0 \
        RELEASE_BRAND_ID="${STUB_BRAND:-k2}" STUB_MAIN_VERSION="${STUB_MAIN_VERSION-0.47.4}" \
        bash -c 'set -euo pipefail
            k2dry_on() { [ "${STUB_DRY:-0}" = 1 ]; }
            k2dry_would() { echo "[dry] would: $*"; }
            k2dry_step() { :; }; k2dry_fail() { echo "dry fail: $*"; }
            _rt_step() { :; }; _rt_start() { :; }; _rt_end() { :; }
            k2_shadow_tree_check() { :; }; k2rh_on() { return 1; }
            ASSETS=(K2.app.tar.gz K2.app.tar.gz.sig); NOTES_SRC=/dev/null; K2RX_DEFERRED=""
            LATEST_JSON=/dev/null; DIST_DIR=/nonexistent; K2_RELEASE_TREE_REF=c1c1
            GH_LATEST_FLAG=(); [ "$RELEASE_BRAND_ID" = k2 ] || GH_LATEST_FLAG=(--latest=false)
            source "$1"; shift
            source "$1"; shift
            for f in "$@"; do source "$f"; done
            echo "LATEST_FLAG ${GH_LATEST_FLAG[*]-}"
            echo "LATEST_FAILED ${K2_LATEST_FAILED:-}"' \
        _ "$LIB" "$tmp/init.sh" "$@" > "$tmp/out-$name" 2>&1 || rc=$?
    echo "$rc"
}
has() { grep -qF -- "$2" "$tmp/out-$1"; }
called() { grep -qF -- "$2" "$tmp/calls-$1"; }
ALL=("$tmp/step86.sh" "$tmp/step89.sh" "$tmp/step1065.sh")

echo "== the lib =="
# shellcheck source=/dev/null
source "$LIB"
[ "$(k2rl_line 0.46.21)" = 0.46 ] && [ "$(k2rl_line v0.47.4)" = 0.47 ] && [ -z "$(k2rl_line 0.46)" ] \
    && pass "a version's line is its major.minor" || fail "k2rl_line" "$(k2rl_line 0.46.21) $(k2rl_line v0.47.4)"
k2rl_line_lt 0.46 0.47 && k2rl_line_lt 0.9 0.10 && k2rl_line_lt 0.47 1.0 && ! k2rl_line_lt 0.47 0.47 && ! k2rl_line_lt 0.48 0.47 \
    && pass "lines compare numerically (0.9 < 0.10)" || fail "k2rl_line_lt" "compare"

echo "== maintenance: 0.46.21 while origin/main is 0.47.4 =="
rc="$(STUB_MAIN_VERSION=0.47.4 run same-line 0.46.21 "${ALL[@]}")"
[ "$rc" = 1 ] && has same-line "releases/latest is v0.46.20, on this same line 0.46" && has same-line "K2_RELEASE_MAKE_LATEST=1" \
    && has same-line "K2_RELEASE_MAKE_LATEST=0" && pass "releases/latest on the same line: refused until K2_RELEASE_MAKE_LATEST says 0 or 1" \
    || fail "same-line Latest" "rc=$rc $(cat "$tmp/out-same-line")"
! called same-line "git push" && ! called same-line "release create" && ! called same-line "publish-web-bundles" \
    && pass "…before anything is pushed, published or created" || fail "same-line refusal did work" "$(cat "$tmp/calls-same-line")"

rc="$(K2_RELEASE_MAKE_LATEST=0 run maint 0.46.21 "${ALL[@]}")"
[ "$rc" = 0 ] && pass "K2_RELEASE_MAKE_LATEST=0: the maintenance run goes through" || fail "maintenance run" "rc=$rc $(cat "$tmp/out-maint")"
has maint "maintenance release on line 0.46: pushes release/0.46, web app/0.46.21/ only, not latest" \
    && pass "the banner: maintenance release on line 0.46: pushes release/0.46, web app/0.46.21/ only, not latest" || fail "banner" "$(cat "$tmp/out-maint")"
called maint "git push origin HEAD:refs/heads/release/0.46" && ! called maint "HEAD:main" \
    && pass "Step 8.9 pushes release/0.46, never main" || fail "push target" "$(cat "$tmp/calls-maint")"
called maint "git ls-remote --exit-code --heads origin refs/heads/release/0.46" && ! called maint "b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0:refs/heads" \
    && pass "…release/0.46 exists on origin: no branch made" || fail "existing branch" "$(cat "$tmp/calls-maint")"
called maint "git tag -fa v0.46.21" && called maint "git push origin refs/tags/v0.46.21 --force" \
    && pass "…then the tag, as before" || fail "tag" "$(cat "$tmp/calls-maint")"
[ "$(grep -c "^publish-web-bundles " "$tmp/calls-maint")" = 1 ] && grep -qx "publish-web-bundles 0.46.21 --skip-if-no-creds --app-only" "$tmp/calls-maint" \
    && has maint "app/0.46.21/ only: a maintenance release on line 0.46 leaves the loader and app/current.json to line 0.47" \
    && pass "Step 8.6 uploads only app/0.46.21/ (--app-only: no loader, no app/current.json)" || fail "web publish" "$(cat "$tmp/calls-maint"; cat "$tmp/out-maint")"
grep -q "^gh release create v0.46.21 .* --latest=false$" "$tmp/calls-maint" \
    && pass "Step 9: gh release create … --latest=false" || fail "--latest=false" "$(cat "$tmp/calls-maint")"
called maint "k2-feed publish 0.46.21" && pass "Step 10.65 still publishes K2's own feed (k2-feed)" || fail "feed" "$(cat "$tmp/calls-maint")"
! called maint "k2-feed latest" && has maint "releases/latest is still v0.46.20" && has maint "LATEST_FAILED " \
    && ! has maint "LATEST_FAILED 1" && pass "…and checks releases/latest stayed v0.46.20 (not k2-feed.sh latest)" \
    || fail "latest check" "$(cat "$tmp/out-maint")"

rc="$(K2_RELEASE_MAKE_LATEST=0 STUB_LSREMOTE_RC=2 run newbranch 0.46.21 "$tmp/step89.sh")"
[ "$rc" = 0 ] && called newbranch "git push origin b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0:refs/heads/release/0.46" \
    && [ "$(grep -n 'refs/heads/release/0.46$' "$tmp/calls-newbranch" | head -1 | cut -d: -f1)" -lt "$(grep -n 'HEAD:refs/heads/release/0.46' "$tmp/calls-newbranch" | cut -d: -f1)" ] \
    && pass "no release/0.46 on origin: made at the approved base (the release commit's parent) first, then the release commit" \
    || fail "new branch" "rc=$rc $(cat "$tmp/calls-newbranch")"
rc="$(K2_RELEASE_MAKE_LATEST=0 STUB_LSREMOTE_RC=128 run lserr 0.46.21 "$tmp/step89.sh")"
[ "$rc" != 0 ] && ! called lserr "git push" && ! called lserr "git tag" && has lserr "can't ask origin whether release/0.46 exists" \
    && pass "origin can't be asked: stops before any push or tag" || fail "ls-remote error" "rc=$rc $(cat "$tmp/calls-lserr")"
rc="$(K2_RELEASE_MAKE_LATEST=0 STUB_PUSH_FAIL=1 run nonff 0.46.21 "$tmp/step89.sh")"
[ "$rc" != 0 ] && ! called nonff "git tag" && ! called nonff "release create" \
    && pass "a refused push (release/0.46 moved on) stops before the tag and the release" || fail "non-ff" "rc=$rc $(cat "$tmp/calls-nonff")"
rc="$(K2_RELEASE_MAKE_LATEST=0 STUB_LATEST_AFTER=v0.46.21 run moved 0.46.21 "$tmp/step1065.sh")"
[ "$rc" = 0 ] && has moved "LATEST_FAILED 1" && has moved "but it was v0.46.20 when this maintenance release started" \
    && pass "releases/latest moved during the run: Step 10.65 flags it (with the fix)" || fail "moved Latest" "rc=$rc $(cat "$tmp/out-moved")"
rc="$(STUB_DRY=1 K2_RELEASE_MAKE_LATEST=0 run dry 0.46.21 "$tmp/step89.sh")"
[ "$rc" = 0 ] && has dry "would: git push origin HEAD:refs/heads/release/0.46" && ! called dry "git push" \
    && pass "the dry run names release/0.46 and pushes nothing" || fail "dry run" "rc=$rc $(cat "$tmp/out-dry")"

rc="$(K2_RELEASE_MAKE_LATEST=1 run make-latest 0.46.21 "${ALL[@]}")"
[ "$rc" = 0 ] && grep -q "^gh release create v0.46.21 .*--notes-file /dev/null$" "$tmp/calls-make-latest" && called make-latest "k2-feed latest" \
    && has make-latest "maintenance release on line 0.46: pushes release/0.46, web app/0.46.21/ only, made Latest (K2_RELEASE_MAKE_LATEST=1)" \
    && called make-latest "HEAD:refs/heads/release/0.46" && grep -qx "publish-web-bundles 0.46.21 --skip-if-no-creds --app-only" "$tmp/calls-make-latest" \
    && pass "K2_RELEASE_MAKE_LATEST=1: Latest (no --latest=false) and k2-feed.sh latest; still release/0.46 and app/0.46.21/ only" \
    || fail "make latest" "rc=$rc $(cat "$tmp/calls-make-latest")"
rc="$(STUB_LATEST=v0.47.9 run other-line 0.46.21 "$tmp/step89.sh")"
[ "$rc" = 0 ] && grep -q "^gh release create v0.46.21 .* --latest=false$" "$tmp/calls-other-line" \
    && pass "releases/latest on another line: --latest=false with no question" || fail "other-line Latest" "rc=$rc $(cat "$tmp/out-other-line")"
rc="$(STUB_LATEST="" run no-latest 0.46.21 "$tmp/step89.sh")"
[ "$rc" = 0 ] && grep -q "^gh release create v0.46.21 .* --latest=false$" "$tmp/calls-no-latest" \
    && pass "no Latest release at all (404): --latest=false" || fail "no Latest" "rc=$rc $(cat "$tmp/out-no-latest")"

echo "== refusals before anything is spent =="
rc="$(STUB_LATEST_ERR=1 run latest-err 0.46.21)"
[ "$rc" = 1 ] && has latest-err "can't read Alakazam-211/K2's releases/latest" && pass "releases/latest unreadable: refused" || fail "latest err" "rc=$rc $(cat "$tmp/out-latest-err")"
rc="$(K2_RELEASE_MAKE_LATEST=yes run bad-make 0.46.21)"
[ "$rc" = 1 ] && has bad-make "K2_RELEASE_MAKE_LATEST must be 0 or 1" && pass "K2_RELEASE_MAKE_LATEST=yes: refused" || fail "bad make" "rc=$rc"
rc="$(K2_RELEASE_MAKE_LATEST=1 STUB_BRAND=k5 STUB_MAIN_VERSION=0.48.1 run k5-latest 0.47.6)"
[ "$rc" = 1 ] && has k5-latest "K2_RELEASE_MAKE_LATEST=1 is for brand k2 only" && pass "K2_RELEASE_MAKE_LATEST=1 for brand k5: refused" || fail "k5 make latest" "rc=$rc $(cat "$tmp/out-k5-latest")"
rc="$(K2_WEB_MANIFEST_K5=1 K2_RELEASE_MAKE_LATEST=0 run k5-web 0.46.21)"
[ "$rc" = 1 ] && has k5-web "K2_WEB_MANIFEST_K5=1 in a maintenance release" && pass "K2_WEB_MANIFEST_K5=1 in maintenance: refused" || fail "k5 web" "rc=$rc"
rc="$(STUB_MAIN_VERSION="" run no-main 0.46.21)"
[ "$rc" = 1 ] && has no-main "can't read origin/main's package.json version" && pass "origin/main unreadable: refused (fails closed)" || fail "no main" "rc=$rc $(cat "$tmp/out-no-main")"
rc="$(STUB_FETCH_FAIL=1 run no-fetch 0.46.21)"
[ "$rc" = 1 ] && has no-fetch "can't read origin/main's package.json version" && pass "git fetch fails: refused" || fail "no fetch" "rc=$rc"
rc="$(K2_RELEASE_LINE=newest run bad-line 0.47.5)"
[ "$rc" = 1 ] && has bad-line "K2_RELEASE_LINE must be maintenance or unset" && pass "K2_RELEASE_LINE=newest: refused (only maintenance or unset)" || fail "bad line" "rc=$rc"

echo "== the newest line: as before =="
rc="$(run newest 0.47.5 "${ALL[@]}")"
[ "$rc" = 0 ] && pass "0.47.5 while origin/main is 0.47.4: runs" || fail "newest" "rc=$rc $(cat "$tmp/out-newest")"
called newest "git push origin HEAD:main" && ! called newest "refs/heads/release/" && ! called newest "ls-remote" \
    && pass "Step 8.9 pushes HEAD:main (no branch lookup)" || fail "newest push" "$(cat "$tmp/calls-newest")"
grep -qx "publish-web-bundles 0.47.5 --skip-if-no-creds" "$tmp/calls-newest" \
    && pass "Step 8.6 publishes the whole web client (app, loader, app/current.json: no --app-only)" || fail "newest web" "$(cat "$tmp/calls-newest")"
grep -q "^gh release create v0.47.5 .*--notes-file /dev/null$" "$tmp/calls-newest" \
    && pass "Step 9: brand k2's release is Latest, as before (no --latest=false)" || fail "newest latest" "$(cat "$tmp/calls-newest")"
called newest "k2-feed latest --repo Alakazam-211/K2" && pass "Step 10.65 runs k2-feed.sh latest, as before" || fail "newest 10.65" "$(cat "$tmp/calls-newest")"
! has newest "maintenance release" && ! called newest "releases/latest" && pass "no banner, no releases/latest read" || fail "newest extras" "$(cat "$tmp/out-newest")"
rc="$(STUB_BRAND=k5 run newest-k5 0.47.5 "$tmp/step89.sh")"
[ "$rc" = 0 ] && grep -q "^gh release create v0.47.5 .* --latest=false$" "$tmp/calls-newest-k5" \
    && pass "brand k5 on the newest line: --latest=false, as before" || fail "k5 newest" "rc=$rc $(cat "$tmp/calls-newest-k5")"
rc="$(STUB_MAIN_VERSION=0.47.4 run newer 0.48.0 "$tmp/step89.sh")"
[ "$rc" = 0 ] && called newer "git push origin HEAD:main" && pass "a newer line than main's (0.48.0): the newest line, HEAD:main" || fail "newer line" "rc=$rc"
rc="$(K2_SKIP_WEB_PUBLISH=1 run skip-web 0.47.5 "$tmp/step86.sh")"
[ "$rc" = 0 ] && ! called skip-web "publish-web-bundles" && has skip-web "K2_SKIP_WEB_PUBLISH=1" \
    && pass "K2_SKIP_WEB_PUBLISH=1 skips Step 8.6 on any line" || fail "skip web" "rc=$rc $(cat "$tmp/out-skip-web")"
rc="$(K2_SKIP_WEB_PUBLISH=1 K2_RELEASE_MAKE_LATEST=0 run skip-web-maint 0.46.21 "$tmp/step86.sh")"
[ "$rc" = 0 ] && ! called skip-web-maint "publish-web-bundles" && has skip-web-maint "K2_SKIP_WEB_PUBLISH=1" \
    && pass "K2_SKIP_WEB_PUBLISH=1 on a maintenance release: nothing uploaded" || fail "skip web maint" "rc=$rc $(cat "$tmp/out-skip-web-maint")"
rc="$(K2_WEB_BUNDLE_PRUNE=1 K2_RELEASE_MAKE_LATEST=0 run prune-maint 0.46.21 "$tmp/step86.sh")"
[ "$rc" = 0 ] && grep -qx "publish-web-bundles 0.46.21 --skip-if-no-creds --app-only" "$tmp/calls-prune-maint" \
    && pass "K2_WEB_BUNDLE_PRUNE=1 on a maintenance release: still app/0.46.21/ only, no --prune" || fail "prune maint" "rc=$rc $(cat "$tmp/calls-prune-maint")"
rc="$(K2_WEB_BUNDLE_PRUNE=1 run prune-newest 0.47.5 "$tmp/step86.sh")"
[ "$rc" = 0 ] && grep -qx "publish-web-bundles 0.47.5 --skip-if-no-creds --prune" "$tmp/calls-prune-newest" \
    && pass "K2_WEB_BUNDLE_PRUNE=1 on the newest line: --prune, as before" || fail "prune newest" "rc=$rc $(cat "$tmp/calls-prune-newest")"
rc="$(STUB_DRY=1 K2_RELEASE_MAKE_LATEST=0 run dry86 0.46.21 "$tmp/step86.sh")"
[ "$rc" = 0 ] && grep -qx "publish-web-bundles 0.46.21 --skip-if-no-creds --app-only --dry-run" "$tmp/calls-dry86" \
    && has dry86 "(uploads app/0.46.21/ only to R2)" && pass "the dry run of a maintenance release: --app-only --dry-run" || fail "dry 8.6" "rc=$rc $(cat "$tmp/calls-dry86") $(cat "$tmp/out-dry86")"
rc="$(K2_RELEASE_LINE=maintenance K2_RELEASE_MAKE_LATEST=0 STUB_LATEST=v0.47.4 run forced 0.47.5 "$tmp/step89.sh")"
[ "$rc" = 0 ] && called forced "HEAD:refs/heads/release/0.47" && has forced "K2_RELEASE_LINE=maintenance" \
    && pass "K2_RELEASE_LINE=maintenance makes any run a maintenance release (release/0.47)" || fail "forced" "rc=$rc $(cat "$tmp/out-forced")"

echo "== release.sh wiring (static) =="
grep -q '^source "\$PROJECT_DIR/scripts/lib/release-line.sh"$' "$REL" && pass "release.sh sources release-line.sh" || fail "source" "no source line"
grep -q '^git push origin HEAD:main$' "$REL" && fail "a bare push to main is left in release.sh" "$(grep -n 'HEAD:main$' "$REL")" \
    || pass "no bare 'git push origin HEAD:main' left (k2rl_push does it)"
grep -q '^k2rl_push$' "$REL" && pass "Step 8.9 calls k2rl_push" || fail "k2rl_push" "not called"
grep -q 'k2rl_init "\$VERSION"' "$REL" && grep -q 'k2rl_preflight "\$RELEASE_REPO" "\$RELEASE_BRAND_ID"' "$REL" && grep -q '^k2rl_banner$' "$REL" \
    && pass "Step 0 calls k2rl_init, k2rl_preflight and k2rl_banner" || fail "step 0 wiring" "missing"

echo
echo "release-line.sh: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
