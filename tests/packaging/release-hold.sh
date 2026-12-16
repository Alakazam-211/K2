#!/usr/bin/env bash
# release-hold.sh — K2_RELEASE_HOLD=1 (build now, publish later) and
# scripts/release-promote.sh, stubbed. Never runs release.sh for real: its
# publishing steps (8.6 R2, 9 gh release create, 10's manifest base, 10.65
# k2-feed + releases/latest, 10.8 K5's feeds, 10.9 the hold record) are cut
# out of release.sh as written and run against stand-ins for gh, curl and the
# scripts they call (publish-web-bundles.sh, k2-feed.sh, k5-feed.sh,
# linux-sums.sh); release-promote.sh runs as written against the same ones.
# Then two dry runs of the whole release.sh in the dry-run fixture.
#
#  - held: no call that touches R2, a feed or Latest (only the build of the
#    web client, the read-only releases/latest check), the release is
#    created --latest=false, and the record has every asset's sha256, the
#    manifests and the web client; without the hold the same steps publish
#    (the control);
#  - promote makes exactly the held calls, in order (K5: R2, the
#    releases/latest check, dl, github, release-complete.json; K2 on its
#    newest line: R2, Latest, k2-feed, the check), and again on a second
#    run without writing release-complete.json twice;
#  - promote refuses, and calls nothing, when an asset changed, one is
#    added, the manifests differ, a newer release is out, the record is a
#    dry run's, or the tag moved; it accepts the late Arch package only with
#    its one SHA256SUMS line;
#  - --dry-run publishes nothing; --record re-records after a fix by hand;
#  - resume: a held run's marker makes a later run say K2_RELEASE_HOLD=1 or
#    =0; a resumed held run holds the same steps; deferred legs refuse it.
#
# Run with: bash tests/packaging/release-hold.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$ROOT/scripts/release.sh"
pass=0
fail=0
pass() { echo "  PASS: $1"; pass=$((pass + 1)); }
fail() { echo "  FAIL: $1" >&2; [ -z "${2:-}" ] || printf '        %s\n' "$2" >&2; fail=$((fail + 1)); }
check() { if eval "$1"; then pass "$2"; else fail "$2" "${3:-}"; fi; }

for v in $(env | grep -E '^K2(SO)?_' | cut -d= -f1); do unset "$v"; done
tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-release-hold-test.XXXXXX")"
tmp="$(cd "$tmp" && pwd -P)"
# The steps it runs call `shasum -a 256` (a Mac has it; Arch keeps it off PATH).
. "$ROOT/tests/packaging/_shasum.sh"; need_shasum "$tmp"
trap '[ -n "${KEEP:-}" ] || rm -rf "$tmp"' EXIT
export HOME="$tmp/home"
mkdir -p "$HOME"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.invalid GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.invalid
export GIT_CONFIG_NOSYSTEM=1
REAL_GIT="$(command -v git)"
REPO="AlakazamLabs/K5"
V5=0.47.95
V2=0.46.95

# ── release.sh's steps, as written ──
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
cut("step9", "# ── Step 9: Create the GitHub release (attaches", ["# ── Step 9.5"])
cut("step10base", 'VERIFY_BASE="https://github.com/', ['VERIFY_FAILED=""'])
cut("step1065", "# ── Step 10.65", ["# What isn't green"])
cut("step108", "# What isn't green", ["k2dry_step 10.7"])
cut("step109", "# ── Step 10.9", ['\necho ""\necho "═══'])
PY

# ── The project: a git repo with both tags, an origin that has them, the
# real hold lib, promote and exception file; stand-ins for the rest ──
P="$tmp/proj"
mkdir -p "$P/scripts/lib" "$tmp/bin"
cp "$ROOT/scripts/lib/release-hold.sh" "$ROOT/scripts/lib/release-hold.py" "$ROOT/scripts/lib/release-line.sh" "$ROOT/scripts/lib/rc-version.sh" "$P/scripts/lib/"
cp "$ROOT/scripts/release-promote.sh" "$ROOT/scripts/release-exceptions.py" "$ROOT/scripts/release-exceptions.tsv" "$P/scripts/"
printf 'installer\n' > "$P/scripts/install-daemon.sh"
printf 'provision\n' > "$P/scripts/provision-k2-server.sh"
cat > "$P/scripts/publish-web-bundles.sh" <<'STUB'
#!/usr/bin/env bash
echo "publish-web $* out=${K2_WEB_OUT_DIR:-default}" >> "$STUB_CALLS"
root="$(cd "$(dirname "$0")/.." && pwd)"
case " $* " in
    *" --build-only "*)
        mkdir -p "$root/out/web/app/$1/assets" "$root/out/web/loader"
        echo "<html>$1</html>" > "$root/out/web/app/$1/index.html"
        echo "js" > "$root/out/web/app/$1/assets/a.js"
        echo "<html>loader</html>" > "$root/out/web/loader/index.html" ;;
    *" --prepared "*)
        [ -f "$K2_WEB_OUT_DIR/app/$1/index.html" ] && [ -f "$K2_WEB_OUT_DIR/loader/index.html" ] \
            || { echo "stub: nothing prepared in $K2_WEB_OUT_DIR" >&2; exit 1; } ;;
esac
exit "${STUB_WEB_RC:-0}"
STUB
cat > "$P/scripts/k2-feed.sh" <<'STUB'
#!/usr/bin/env bash
echo "k2-feed $*" >> "$STUB_CALLS"
STUB
cat > "$P/scripts/k5-feed.sh" <<'STUB'
#!/usr/bin/env bash
echo "k5-feed $*" >> "$STUB_CALLS"
case "$1" in
    dl) exit "${STUB_DL_RC:-0}" ;;
    check-complete) [ -f "$GHS/assets/release-complete.json" ] ;;
    complete) case " $* " in *" --dry-run "*) ;; *) echo '{"complete": true}' > "$GHS/assets/release-complete.json" ;; esac ;;
esac
STUB
cat > "$P/scripts/linux-sums.sh" <<'STUB'
#!/usr/bin/env bash
echo "linux-sums $*" >> "$STUB_CALLS"
exit "${STUB_SUMS_RC:-0}"
STUB
chmod +x "$P/scripts/"*.sh
(
    cd "$P"
    "$REAL_GIT" init -q -b main .
    "$REAL_GIT" add -A
    "$REAL_GIT" commit -q -m "chore(release): v$V5"
    "$REAL_GIT" tag -a "v$V5" -m "K5 v$V5"
    "$REAL_GIT" tag -a "v$V2" -m "K2 v$V2"
    "$REAL_GIT" clone -q --bare . "$tmp/origin.git"
    "$REAL_GIT" remote add origin "$tmp/origin.git"
)

# gh: a release kept in $GHS (assets/ holds its files; latest, tags).
cat > "$tmp/bin/gh" <<'STUB'
#!/usr/bin/env bash
echo "gh $*" >> "$STUB_CALLS"
mkdir -p "$GHS/assets"
files_of() { # the file arguments (no flags, no flag values)
    local skip=0 a
    for a in "$@"; do
        if [ "$skip" = 1 ]; then skip=0; continue; fi
        case "$a" in --repo|-R|--title|--notes-file|--notes|-p|-D|--pattern|--dir) skip=1 ;; -*) ;; *) printf '%s\n' "$a" ;; esac
    done
}
case "$1 $2" in
    "release create")
        shift 3
        files_of "$@" | while IFS= read -r f; do cp "${f%%#*}" "$GHS/assets/"; done
        case " $* " in *" --latest=false "*) ;; *) echo "$TAG" > "$GHS/latest" ;; esac
        exit 0 ;;
    "release upload")
        shift 3
        files_of "$@" | while IFS= read -r f; do cp "${f%%#*}" "$GHS/assets/"; done
        exit 0 ;;
    "release edit")
        case " $* " in *" --latest "*) echo "$3" > "$GHS/latest" ;; esac
        exit 0 ;;
    "release download")
        pats=() dir="."
        while [ $# -gt 0 ]; do case "$1" in -p|--pattern) pats+=("$2"); shift 2 ;; -D|--dir) dir="$2"; shift 2 ;; *) shift ;; esac; done
        mkdir -p "$dir"; n=0
        for f in "$GHS/assets/"*; do
            b="$(basename "$f")"
            for p in "${pats[@]}"; do
                # shellcheck disable=SC2053
                if [[ "$b" == $p ]]; then cp "$f" "$dir/$b"; n=$((n + 1)); break; fi
            done
        done
        [ "$n" -gt 0 ] || { echo "no assets match the file pattern" >&2; exit 1; } ;;
    "api repos/$STUB_REPO/releases/latest")
        cat "$GHS/latest" 2>/dev/null || echo v0.46.20 ;;
    "api --paginate")
        cat "$GHS/tags" 2>/dev/null || printf 'v0.46.20\nk2-feed\nk5-feed\n' ;;
    "api repos/$STUB_REPO/releases/tags/"*)
        [ ! -e "$GHS/apifail" ] || { echo "HTTP 502: Bad Gateway" >&2; exit 1; }
        python3 -I - "$GHS" "${2##*/}" <<'PY'
import hashlib, json, os, sys
g, tag = sys.argv[1], sys.argv[2]
d = os.path.join(g, "assets")
nodigest = set(open(os.path.join(g, "nodigest")).read().split()) if os.path.exists(os.path.join(g, "nodigest")) else set()
assets = []
for n in sorted(os.listdir(d)):
    b = open(os.path.join(d, n), "rb").read()
    assets.append({"name": n, "size": len(b), "digest": None if n in nodigest else "sha256:" + hashlib.sha256(b).hexdigest()})
print(json.dumps({"tag_name": tag, "draft": os.path.exists(os.path.join(g, "draft")), "prerelease": False, "assets": assets}))
PY
        ;;
    *) echo "gh stub: $*" >&2; exit 9 ;;
esac
STUB
cat > "$tmp/bin/curl" <<'STUB'
#!/usr/bin/env bash
echo "curl $*" >> "$STUB_CALLS"
for a; do u="$a"; done
case "$u" in
    */releases/latest/download/*)
        [ "$(cat "$GHS/latest" 2>/dev/null)" = "$TAG" ] || exit 22
        cat "$GHS/assets/${u##*/}" ;;
    *) exit 22 ;;
esac
STUB
chmod +x "$tmp/bin/"*
export STUB_REPO="$REPO"

# run_release <name> <brand> <version> [env…]: release.sh's held-or-not
# steps against the stand-ins, as release.sh runs them (k2rh_init after
# GH_LATEST_FLAG, then 8.6, 9, 10's base, 10.65, 10.8, 10.9, the summary).
# Its own gh state ($tmp/gh-<name>) and audit dir ($tmp/audit-<name>).
run_release() {
    local name="$1" brand="$2" version="$3" rc=0
    shift 3
    export STUB_CALLS="$tmp/calls-$name" GHS="$tmp/gh-$name"
    : > "$STUB_CALLS"
    mkdir -p "$GHS" "$tmp/dist-$name"
    rm -rf "$P/out"
    # Step 9's one-shot `gh release create` (K2_RELEASE_UPLOAD_PARALLEL=0):
    # this test reads its flags; tests/packaging/release-upload.sh covers the
    # default uploader, which passes the same flags to its draft and publish.
    (cd "$P" && env PATH="$tmp/bin:$PATH" VERSION="$version" TAG="v$version" PROJECT_DIR="$P" RELEASE_REPO="$REPO" \
        RELEASE_BRAND_ID="$brand" K2_RELEASE_AUDIT_DIR="$tmp/audit-$name" DIST_DIR="$tmp/dist-$name" K2_RELEASE_UPLOAD_PARALLEL=0 "$@" \
        bash -c 'set -euo pipefail
            k2dry_on() { return 1; }; k2dry_would() { echo "[dry] would: $*"; }; k2dry_step() { :; }
            k2dry_skip() { :; }; k2dry_fail() { echo "dry fail: $*"; }
            _rt_step() { :; }; _rt_start() { :; }; _rt_end() { :; }
            source scripts/lib/release-line.sh
            K2_RELEASE_LINE_MODE="${T_LINE:-newest}"; K2_RELEASE_LINE_OF="${VERSION%.*}"; K2_RELEASE_MAIN_LINE=0.47; K2_RELEASE_LATEST_BEFORE=v0.46.20
            K2RX_DEFERRED="${T_DEFERRED:-}"
            GH_LATEST_FLAG=(); [ "$RELEASE_BRAND_ID" = k2 ] && ! k2rl_maintenance || GH_LATEST_FLAG=(--latest=false)
            source scripts/lib/release-hold.sh
            k2rh_init || exit 1
            [ "${T_STOP_AFTER_INIT:-0}" = 0 ] || { echo "LATEST_FLAG ${GH_LATEST_FLAG[*]-}"; exit 0; }
            # What Steps 2-8.55 leave behind.
            if [ "$RELEASE_BRAND_ID" = k5 ]; then P=K5; else P=K2; fi
            K2RN_APP_MANIFEST=latest.json; K2RN_BRAND_DIR="brand/$RELEASE_BRAND_ID"
            K5_DMG_ASSET=""; [ "$RELEASE_BRAND_ID" != k5 ] || K5_DMG_ASSET="K5_${VERSION}_aarch64.dmg"
            ARCH_PKG_NAME="$(echo "$P" | tr KA ka)-${VERSION}-x86_64.pkg.tar.zst"
            LATEST_JSON="$DIST_DIR/latest.json"
            printf "{\"version\": \"%s\", \"platforms\": {}}\n" "$VERSION" > "$LATEST_JSON"
            printf "{\"version\": \"%s\", \"artifacts\": {}}\n" "$VERSION" > "$DIST_DIR/daemon-latest.json"
            echo dmg > "$DIST_DIR/${P}_${VERSION}_aarch64.dmg"; echo sig2 > "$DIST_DIR/${P}_${VERSION}_aarch64.dmg.sig2"
            echo app > "$DIST_DIR/$P.app.tar.gz"
            echo deb > "$DIST_DIR/${P}_${VERSION}_amd64.deb"
            (cd "$DIST_DIR" && shasum -a 256 "${P}_${VERSION}_amd64.deb" > SHA256SUMS-linux-x86_64.txt)
            ASSETS=("$DIST_DIR/${P}_${VERSION}_aarch64.dmg" "$DIST_DIR/${P}_${VERSION}_aarch64.dmg.sig2" "$DIST_DIR/$P.app.tar.gz"
                "$LATEST_JSON" "$DIST_DIR/daemon-latest.json" "$DIST_DIR/${P}_${VERSION}_amd64.deb" "$DIST_DIR/SHA256SUMS-linux-x86_64.txt")
            NOTES_SRC=/dev/null
            VERIFY_FAILED="" WIN_PATCH_FAILED="" U2_VERIFY_FAILED="" DAEMON_SIGN_FAILED="${T_DAEMON_SIGN_FAILED:-}" ROOT_HELPER_SIGN_FAILED="${T_HELPER_SIGN_FAILED:-}"
            K2_NODE_SIGN_FAILED="" APP_ENGINE_SIGN_FAILED="" LINUX_SUMS_FAILED="" ARCH_PKG_FAILED=""
            ARCH_PKG_PENDING="${T_ARCH_PENDING:-}" K5_FEEDS_FAILED="" K5_FEEDS_HELD="" K5_FEEDS_DEFERRED=""
            for f in "$@"; do source "$f"; done
            echo "VERIFY_BASE $VERIFY_BASE"
            echo "NOT_GREEN [$(k2_release_not_green)]"
            echo "K5_FEEDS_FAILED [${K5_FEEDS_FAILED}] K2_FEED_FAILED [${K2_FEED_FAILED}]"
            echo "RECORD_FAILED [${K2RH_RECORD_FAILED}]"
            if k2rh_on; then k2rh_summary; fi' \
        _ "$tmp/step86.sh" "$tmp/step9.sh" "$tmp/step10base.sh" "$tmp/step1065.sh" "$tmp/step108.sh" "$tmp/step109.sh") \
        > "$tmp/out-$name" 2>&1 || rc=$?
    echo "$rc"
}
# promote <name> <version> [args/env…]: release-promote.sh against run <name>'s release.
promote() {
    local name="$1" version="$2" out="$3" rc=0
    shift 3
    export STUB_CALLS="$tmp/pcalls-$out" GHS="$tmp/gh-$name"
    : > "$STUB_CALLS"
    (cd "$P" && env PATH="$tmp/bin:$PATH" TAG="v$version" K2_RELEASE_AUDIT_DIR="$tmp/audit-$name" \
        K2_PROMOTE_LATEST_WAIT=0 K2_PROMOTE_VERIFY_WAIT=0 K2_PROMOTE_VERIFY_TRIES=1 \
        bash scripts/release-promote.sh "$version" "$@") > "$tmp/pout-$out" 2>&1 || rc=$?
    echo "$rc"
}
has() { grep -qF -- "$2" "$tmp/out-$1"; }
phas() { grep -qF -- "$2" "$tmp/pout-$1"; }
called() { grep -qF -- "$2" "$tmp/calls-$1"; }
pcalled() { grep -qF -- "$2" "$tmp/pcalls-$1"; }
# The calls that publish (R2 upload, a feed, Latest): none may be in a held run's log.
publishing() { grep -E '^(publish-web .*--prepared|publish-web [0-9.]+ --skip-if-no-creds|k5-feed (dl|github|beta|complete)|k2-feed publish|gh release edit .*--latest( |$))' "$1" || true; }
# The calls promote makes, in order, without the reads (gh api/download, curl, check-complete).
writes() { grep -Ev '^(gh api|gh release download|curl |k5-feed check-complete)' "$tmp/pcalls-$1" || true; }

echo "== held K5 release (brand k5, the newest line) =="
rc="$(run_release k5 k5 "$V5" K2_RELEASE_HOLD=1)"
H="$tmp/audit-k5/$V5/hold"
check '[ "$rc" = 0 ]' "the held run's steps pass" "rc=$rc $(tail -20 "$tmp/out-k5")"
check '[ -z "$(publishing "$tmp/calls-k5")" ]' "no call touches R2, a feed or Latest" "$(publishing "$tmp/calls-k5")"
check '[ "$(grep -c "^publish-web" "$tmp/calls-k5")" = 1 ] && called k5 "publish-web $V5 --build-only out=default"' \
    "Step 8.6 only builds the web client (--build-only), it uploads nothing" "$(grep publish-web "$tmp/calls-k5")"
check '[ "$(grep "^k2-feed" "$tmp/calls-k5")" = "k2-feed latest --repo $REPO" ] && ! grep -q "^k5-feed" "$tmp/calls-k5"' \
    "the only feed script call is k2-feed.sh latest (it reads); no k5-feed.sh at all" "$(grep -E "^k[25]-feed" "$tmp/calls-k5")"
check 'grep -q "^gh release create v$V5 .* --latest=false" "$tmp/calls-k5" && ! grep -q "^gh release edit" "$tmp/calls-k5"' \
    "the GitHub release is created --latest=false, never edited" "$(grep "^gh release" "$tmp/calls-k5")"
check 'has k5 "VERIFY_BASE https://github.com/$REPO/releases/download/v$V5"' "Step 10 reads the manifests at the tag, not releases/latest"
check '[ -f "$H/requested" ] && [ -f "$H/hold.json" ] && [ -f "$H/assets.json" ] && cmp -s "$H/manifests/latest.json" "$tmp/dist-k5/latest.json" && cmp -s "$H/manifests/daemon-latest.json" "$tmp/dist-k5/daemon-latest.json" && [ -f "$H/sums/SHA256SUMS-linux-x86_64.txt" ]' \
    "the record: hold.json, assets.json, the manifests, the SHA256SUMS file" "$(ls -R "$H" 2>&1)"
hj() { python3 -I "$ROOT/scripts/lib/release-hold.py" get "$1/hold.json" "$2"; }
check '[ "$(hj "$H" latest.intent)" = not-latest ] && [ "$(hj "$H" web.intent)" = publish ] && [ "$(hj "$H" web.held)" = true ] && [ "$(hj "$H" k5_feeds.intent)" = publish ] && [ "$(hj "$H" k2_feed.intent)" = skip ] && [ "$(hj "$H" dry)" = false ] && [ "$(hj "$H" commit)" = "$(git -C "$P" rev-parse "v$V5^{commit}")" ]' \
    "hold.json: K5 is not Latest, R2 + K5 feeds would publish, the web client is kept, the tag's commit" "$(cat "$H/hold.json")"
check '[ "$(grep -c "\"name\"" "$H/assets.json")" = 7 ] && grep -q "\"digest\": \"sha256:$(shasum -a 256 "$tmp/dist-k5/K5_${V5}_aarch64.dmg" | cut -d" " -f1)\"" "$H/assets.json"' \
    "assets.json: all 7 assets, with their sha256 (the DMG's checked)" "$(cat "$H/assets.json")"
check '[ -f "$H/web/app/$V5/index.html" ] && [ -f "$H/web/loader/index.html" ]' "the web client is kept in the hold folder"
check 'has k5 "HELD: v$V5 is NOT live" && has k5 "bash scripts/release-promote.sh $V5 --dry-run" && has k5 "K2_RELEASE_AUDIT_DIR=$tmp/audit-k5 bash scripts/release-promote.sh $V5" && has k5 "R2 web publish" && has k5 "K5'"'"'s feeds"' \
    "the summary says what is published, what is held and the promote command" "$(tail -25 "$tmp/out-k5")"
check 'has k5 "/releases/download/v$V5/K5_${V5}_aarch64.dmg"' "the summary names the disk image's public URL"

echo "== the same steps without the hold (the control) =="
rc="$(run_release k5live k5 "$V5")"
check '[ "$rc" = 0 ] && called k5live "publish-web $V5 --skip-if-no-creds out=default" && called k5live "k5-feed dl $V5" && called k5live "k5-feed github $V5" && called k5live "k5-feed beta $V5 --repo $REPO" && called k5live "k5-feed complete $V5 --commit"' \
    "unheld, Steps 8.6 and 10.8 publish (R2, dl, github, the beta feed, complete)" "rc=$rc $(cat "$tmp/calls-k5live")"
check '[ ! -e "$tmp/audit-k5live/$V5/hold" ] && ! has k5live "HELD"' "unheld: no record, no held summary"

echo "== Step 10.5 failed: no feed moves to an unsigned Linux file (S2) =="
rc="$(run_release k5uns k5 "$V5" T_HELPER_SIGN_FAILED=1)"
check '[ "$rc" = 0 ] && ! grep -qE "^k5-feed (dl|github|beta|complete)" "$tmp/calls-k5uns" && has k5uns "dl.k5.dev and k5-feed NOT moved: Step 10.5 did not sign root-helper" && has k5uns "K5_FEEDS_FAILED [dl.k5.dev + k5-feed not moved (Step 10.5 did not sign root-helper), release-complete.json held]"' \
    "brand k5, unheld, the root helper not signed: no dl.k5.dev upload, no k5-feed, no release-complete.json; the run fails (K5_FEEDS_FAILED)" "rc=$rc $(grep -E "^k5-feed" "$tmp/calls-k5uns"; tail -8 "$tmp/out-k5uns")"
rc="$(run_release k2uns k2 "$V2" T_DAEMON_SIGN_FAILED=1)"
check '[ "$rc" = 0 ] && ! grep -q "^k2-feed publish" "$tmp/calls-k2uns" && grep -q "^k2-feed latest" "$tmp/calls-k2uns" && has k2uns "k2-feed NOT moved: Step 10.5 did not sign linux-daemons" && has k2uns "K2_FEED_FAILED [1]"' \
    "brand k2, unheld, the Linux daemons not signed: k2-feed not moved (the releases/latest check still reads), K2_FEED_FAILED" "rc=$rc $(grep -E "^k2-feed" "$tmp/calls-k2uns"; tail -8 "$tmp/out-k2uns")"
rc="$(run_release k5unsh k5 "$V5" T_HELPER_SIGN_FAILED=1 K2_RELEASE_HOLD=1)"
check '[ "$rc" = 0 ] && [ -z "$(publishing "$tmp/calls-k5unsh")" ] && [ "$(hj "$tmp/audit-k5unsh/$V5/hold" not_green)" = root-helper ]' \
    "held: still nothing published, and root-helper is recorded not green (promote refuses it)" "rc=$rc $(publishing "$tmp/calls-k5unsh")"

echo "== a release candidate: held, and the beta feed is the one feed it moves =="
RC5=0.47.6-rc.1
rc="$(run_release k5rc k5 "$RC5")"
check '[ "$rc" = 0 ] && [ "$(grep -E "^k5-feed" "$tmp/calls-k5rc")" = "k5-feed beta $RC5 --repo $REPO" ] && [ "$(publishing "$tmp/calls-k5rc")" = "k5-feed beta $RC5 --repo $REPO" ]' \
    "an rc (held whatever is set) moves the beta feed and nothing else: no dl, github, complete, R2 or Latest" "rc=$rc $(grep -E "^k[25]-feed|^publish-web|^gh release" "$tmp/calls-k5rc"; tail -8 "$tmp/out-k5rc")"
check 'has k5rc "a release candidate moves only the beta feed" && has k5rc "K5_FEEDS_FAILED []"' "  (the held line says so; nothing failed)" "$(tail -12 "$tmp/out-k5rc")"
rc="$(run_release k5rcoff k5 "$RC5" K2_BETA_FEED=0)"
check '[ "$rc" = 0 ] && ! grep -q "^k5-feed" "$tmp/calls-k5rcoff" && has k5rcoff "k5-beta-feed is not moved to $RC5 (K2_BETA_FEED=0"' \
    "K2_BETA_FEED=0: an rc moves no feed at all, and says the beta feed is held" "rc=$rc $(grep "^k5-feed" "$tmp/calls-k5rcoff"; tail -8 "$tmp/out-k5rcoff")"
rc="$(run_release k5rcuns k5 "$RC5" T_HELPER_SIGN_FAILED=1)"
check '[ "$rc" = 0 ] && ! grep -q "^k5-feed" "$tmp/calls-k5rcuns" && has k5rcuns "K5_FEEDS_FAILED [k5-beta-feed not moved (Step 10.5 did not sign root-helper)]"' \
    "an rc with an unsigned Linux file: the beta feed does not move, K5_FEEDS_FAILED says so" "rc=$rc $(grep "^k5-feed" "$tmp/calls-k5rcuns"; tail -8 "$tmp/out-k5rcuns")"
rc="$(run_release k5rcng k5 "$RC5" T_ARCH_PENDING=1)"
check '[ "$rc" = 0 ] && ! grep -q "^k5-feed" "$tmp/calls-k5rcng" && has k5rcng "the beta feed (k5-beta-feed) NOT moved: the run is not green (arch-pending)"' \
    "an rc that is not green: the beta feed does not move" "rc=$rc $(grep "^k5-feed" "$tmp/calls-k5rcng"; tail -8 "$tmp/out-k5rcng")"
rc="$(run_release k5liveoff k5 "$V5" K2_BETA_FEED=0)"
check '[ "$rc" = 0 ] && called k5liveoff "k5-feed github $V5" && ! called k5liveoff "k5-feed beta" && has k5liveoff "k5-beta-feed) NOT moved: K2_BETA_FEED=0"' \
    "unheld release with K2_BETA_FEED=0: k5-feed moves, the beta feed does not" "rc=$rc $(grep "^k5-feed" "$tmp/calls-k5liveoff")"

echo "== promote the held K5 release =="
rc="$(promote k5 "$V5" p1 --dry-run)"
check '[ "$rc" = 0 ] && [ -z "$(writes p1 | grep -v -- "--dry-run" | grep -v "^k2-feed latest")" ] && pcalled p1 "publish-web $V5 --prepared --skip-if-no-creds --dry-run" && pcalled p1 "k5-feed dl $V5 --repo $REPO --dry-run"' \
    "--dry-run: every check, the steps' own dry runs, nothing published" "rc=$rc $(cat "$tmp/pcalls-p1") $(tail -5 "$tmp/pout-p1")"
check '[ ! -f "$tmp/gh-k5/assets/release-complete.json" ] && [ ! -f "$H/promoted.json" ]' "--dry-run writes no release-complete.json and no promoted.json"
rc="$(promote k5 "$V5" p2)"
expect="publish-web $V5 --prepared --skip-if-no-creds out=$H/web
k2-feed latest --repo $REPO
k5-feed dl $V5 --repo $REPO
k5-feed github $V5 --repo $REPO
k5-feed beta $V5 --repo $REPO
k5-feed complete $V5 --commit $(git -C "$P" rev-parse "v$V5^{commit}") --repo $REPO"
check '[ "$rc" = 0 ] && [ "$(writes p2)" = "$expect" ]' \
    "promote makes exactly the held calls, in order: R2 (the kept copy), the releases/latest check, dl, github, beta, release-complete.json" \
    "rc=$rc; got: $(writes p2); $(tail -15 "$tmp/pout-p2")"
check '! pcalled p2 "gh release edit" && phas p2 "is never Latest here"' "a K5 release is not made Latest (releases/latest stays the last K2)"
check '[ -f "$H/promoted.json" ] && phas p2 "is live"' "promoted.json is written"
rc="$(promote k5 "$V5" p3)"
check '[ "$rc" = 0 ] && phas p3 "promoted before at" && phas p3 "release-complete.json is already on v$V5" && ! pcalled p3 "k5-feed complete"' \
    "run again: it passes, every step again, release-complete.json left as it is" "rc=$rc $(tail -12 "$tmp/pout-p3")"

echo "== promote refuses what isn't the held release =="
cp -R "$tmp/gh-k5" "$tmp/gh-k5x"; cp -R "$tmp/audit-k5" "$tmp/audit-k5x"; rm -f "$tmp/gh-k5x/assets/release-complete.json"
echo "other bytes" > "$tmp/gh-k5x/assets/K5_${V5}_aarch64.dmg"
rc="$(promote k5x "$V5" bad1)"
check '[ "$rc" = 1 ] && phas bad1 "changed since the hold: K5_${V5}_aarch64.dmg" && phas bad1 "nothing was published" && [ -z "$(writes bad1)" ]' \
    "a changed asset: refused before any step (no call)" "rc=$rc $(cat "$tmp/pout-bad1") $(writes bad1)"
cp "$tmp/dist-k5/K5_${V5}_aarch64.dmg" "$tmp/gh-k5x/assets/"
echo "extra" > "$tmp/gh-k5x/assets/extra.bin"
rc="$(promote k5x "$V5" bad2)"
check '[ "$rc" = 1 ] && phas bad2 "new since the hold: extra.bin" && [ -z "$(writes bad2)" ]' "an added asset: refused, no call" "rc=$rc $(cat "$tmp/pout-bad2")"
rm "$tmp/gh-k5x/assets/extra.bin" "$tmp/gh-k5x/assets/K5.app.tar.gz"
rc="$(promote k5x "$V5" bad3)"
check '[ "$rc" = 1 ] && phas bad3 "gone since the hold: K5.app.tar.gz" && [ -z "$(writes bad3)" ]' "a missing asset: refused, no call" "rc=$rc $(cat "$tmp/pout-bad3")"
cp "$tmp/dist-k5/K5.app.tar.gz" "$tmp/gh-k5x/assets/"
printf '{"version": "%s", "platforms": {"x": 1}}\n' "$V5" > "$tmp/audit-k5x/$V5/hold/manifests/latest.json"
rc="$(promote k5x "$V5" bad4)"
check '[ "$rc" = 1 ] && phas bad4 "latest.json is not the one the held run saved" && [ -z "$(writes bad4)" ]' "manifests that aren't the saved ones: refused, no call" "rc=$rc $(cat "$tmp/pout-bad4")"
cp "$tmp/dist-k5/latest.json" "$tmp/audit-k5x/$V5/hold/manifests/latest.json"
echo nodigest > /dev/null; printf 'K5_%s_aarch64.dmg\n' "$V5" > "$tmp/gh-k5x/nodigest"
rc="$(promote k5x "$V5" nod --dry-run)"
check '[ "$rc" = 0 ] && pcalled nod "gh release download v$V5 -R $REPO -p K5_${V5}_aarch64.dmg"' "an asset GitHub gives no digest for is downloaded and hashed" "rc=$rc $(tail -5 "$tmp/pout-nod")"
rm "$tmp/gh-k5x/nodigest"
printf 'v0.46.20\nv%s\nv0.47.96\nk5-feed\n' "$V5" > "$tmp/gh-k5x/tags"
rc="$(promote k5x "$V5" newer)"
check '[ "$rc" = 1 ] && phas newer "a newer release of the same product is out (v0.47.96)" && [ -z "$(writes newer)" ]' "a newer K5 release is out: refused" "rc=$rc $(cat "$tmp/pout-newer")"
printf 'v0.46.20\nv0.46.96\nv%s\n' "$V5" > "$tmp/gh-k5x/tags"
rc="$(promote k5x "$V5" otherprod --dry-run)"
check '[ "$rc" = 0 ]' "a newer K2 (another product) doesn't stop a K5 promote" "rc=$rc $(tail -5 "$tmp/pout-otherprod")"
rm "$tmp/gh-k5x/tags"
touch "$tmp/gh-k5x/draft"
rc="$(promote k5x "$V5" draft)"
check '[ "$rc" = 1 ] && phas draft "the release is a draft now" && [ -z "$(writes draft)" ]' "a release that went back to draft: refused" "rc=$rc $(cat "$tmp/pout-draft")"
rm "$tmp/gh-k5x/draft"
python3 -I "$ROOT/scripts/lib/release-hold.py" write "$tmp/audit-k5x/$V5/hold/hold.json" dry:=true
rc="$(promote k5x "$V5" dryrec)"
check '[ "$rc" = 1 ] && phas dryrec "a dry run'"'"'s record" && [ -z "$(writes dryrec)" ]' "a dry run's record: refused" "rc=$rc $(cat "$tmp/pout-dryrec")"
python3 -I "$ROOT/scripts/lib/release-hold.py" write "$tmp/audit-k5x/$V5/hold/hold.json" dry:=false commit=0000000000000000000000000000000000000000
rc="$(promote k5x "$V5" tagmoved)"
check '[ "$rc" = 1 ] && phas tagmoved "but the held run tagged 0000000000000000000000000000000000000000" && [ -z "$(writes tagmoved)" ]' "the tag isn't the held commit: refused" "rc=$rc $(cat "$tmp/pout-tagmoved")"
python3 -I "$ROOT/scripts/lib/release-hold.py" write "$tmp/audit-k5x/$V5/hold/hold.json" commit="$(git -C "$P" rev-parse "v$V5^{commit}")"
echo "tampered" >> "$tmp/audit-k5x/$V5/hold/web/loader/index.html"
rc="$(promote k5x "$V5" web)"
check '[ "$rc" = 1 ] && phas web "is not the one recorded" && [ -z "$(writes web)" ]' "a kept web client that changed: refused" "rc=$rc $(cat "$tmp/pout-web")"
rc="$(K2_BRAND_DIR=brand/k2 promote k5 "$V5" branddir)"
check '[ "$rc" = 1 ] && phas branddir "but $V5 was released from brand/k5"' "K2_BRAND_DIR of another brand: refused" "rc=$rc $(cat "$tmp/pout-branddir")"
rc="$(promote nothing 0.47.97 nohold)"
check '[ "$rc" = 1 ] && phas nohold "no held release for 0.47.97"' "no record: refused" "rc=$rc $(cat "$tmp/pout-nohold")"

echo "== --record after a fix by hand =="
echo "resigned" > "$tmp/gh-k5x/assets/K5.app.tar.gz"
rc="$(promote k5x "$V5" rec --record)"
check '[ "$rc" = 0 ] && phas rec "changed since the hold: K5.app.tar.gz" && phas rec "recorded:" && [ -z "$(writes rec)" ] && ls "$tmp/audit-k5x/$V5/hold/history/" | grep -q .' \
    "--record shows what changed, records it (the old record kept), publishes nothing" "rc=$rc $(cat "$tmp/pout-rec")"
cp "$tmp/dist-k5/K5_${V5}_aarch64.dmg" "$tmp/gh-k5x/assets/"
rc="$(promote k5x "$V5" afterrec --dry-run)"
check '[ "$rc" = 1 ] && phas afterrec "is not the one recorded"' "after --record, the asset check passes (only the tampered web copy still refuses)" "rc=$rc $(tail -4 "$tmp/pout-afterrec")"

echo "== a record that stopped part way =="
mkdir -p "$tmp/gh-k5f"; touch "$tmp/gh-k5f/apifail"
rc="$(run_release k5f k5 "$V5" K2_RELEASE_HOLD=1)"
Hf="$tmp/audit-k5f/$V5/hold"
check '[ "$rc" = 0 ] && has k5f "RECORD_FAILED [1]" && has k5f "THE HOLD RECORD IS INCOMPLETE" && [ -f "$Hf/hold.json" ] && [ ! -f "$Hf/assets.json" ]' \
    "GitHub unreadable at Step 10.9: hold.json is written, assets.json isn't, the run says so (release.sh then exits 1)" "rc=$rc $(tail -12 "$tmp/out-k5f")"
rc="$(promote k5f "$V5" partial)"
check '[ "$rc" = 1 ] && phas partial "the record has no assets.json" && [ -z "$(writes partial)" ]' "promote refuses a record without assets" "rc=$rc $(cat "$tmp/pout-partial")"
rm "$tmp/gh-k5f/apifail"
rc="$(promote k5f "$V5" partialrec --record)"
check '[ "$rc" = 0 ] && phas partialrec "recorded no assets" && [ -f "$Hf/assets.json" ] && [ -f "$Hf/manifests/latest.json" ]' "--record finishes it" "rc=$rc $(cat "$tmp/pout-partialrec")"
rc="$(promote k5f "$V5" partialdry --dry-run)"
check '[ "$rc" = 0 ]' "then promote's checks pass" "rc=$rc $(tail -5 "$tmp/pout-partialdry")"

echo "== the K5 pointers wait for K2's successor note =="
cp -R "$tmp/gh-k5" "$tmp/gh-k5n"; cp -R "$tmp/audit-k5" "$tmp/audit-k5n"; rm -f "$tmp/gh-k5n/assets/release-complete.json" "$tmp/audit-k5n/$V5/hold/promoted.json"
rc="$(STUB_DL_RC=4 promote k5n "$V5" note)"
check '[ "$rc" = 4 ] && phas note "held for K2'"'"'s successor note" && ! pcalled note "k5-feed github" && pcalled note "k5-feed complete" && [ ! -f "$tmp/audit-k5n/$V5/hold/promoted.json" ]' \
    "dl exit 4: k5-feed not moved, release-complete.json still written (as release.sh), promote exits 4" "rc=$rc $(tail -8 "$tmp/pout-note")"

echo "== a late Arch package =="
rc="$(run_release k5a k5 "$V5" K2_RELEASE_HOLD=1 T_ARCH_PENDING=1)"
Ha="$tmp/audit-k5a/$V5/hold"
check '[ "$rc" = 0 ] && [ "$(hj "$Ha" arch.pending)" = true ] && [ "$(hj "$Ha" not_green)" = arch-pending ]' "held while the Arch package builds: recorded as pending, not green" "rc=$rc $(cat "$Ha/hold.json")"
cp -R "$tmp/gh-k5a" "$tmp/gh-k5b"; cp -R "$tmp/audit-k5a" "$tmp/audit-k5b"
echo arch > "$tmp/gh-k5a/assets/k5-$V5-x86_64.pkg.tar.zst"
(cd "$tmp/gh-k5a/assets" && shasum -a 256 "k5-$V5-x86_64.pkg.tar.zst" >> SHA256SUMS-linux-x86_64.txt)
rc="$(promote k5a "$V5" arch)"
check '[ "$rc" = 0 ] && phas arch "arrived after the hold and its SHA256SUMS-linux-x86_64.txt line matches" && pcalled arch "linux-sums check $V5" && pcalled arch "k5-feed complete"' \
    "the Arch package and its one SUMS line arrived late: accepted, checked, then green (release-complete.json)" "rc=$rc $(tail -20 "$tmp/pout-arch")"
echo arch > "$tmp/gh-k5b/assets/k5-$V5-x86_64.pkg.tar.zst"
printf '%064d  k5-%s-x86_64.pkg.tar.zst\n' 0 "$V5" >> "$tmp/gh-k5b/assets/SHA256SUMS-linux-x86_64.txt"
rc="$(promote k5b "$V5" archbad)"
check '[ "$rc" = 1 ] && phas archbad "not one line for k5-$V5-x86_64.pkg.tar.zst with GitHub'"'"'s digest" && [ -z "$(writes archbad)" ]' \
    "a late Arch package whose SUMS line is not its digest: refused" "rc=$rc $(cat "$tmp/pout-archbad")"
rm "$tmp/gh-k5b/assets/k5-$V5-x86_64.pkg.tar.zst"; cp "$tmp/gh-k5a/assets/SHA256SUMS-linux-x86_64.txt" "$tmp/gh-k5b/assets/"
rc="$(STUB_SUMS_RC=1 promote k5b "$V5" archsums)"
check '[ "$rc" = 1 ] && phas archsums "changed since the hold: SHA256SUMS-linux-x86_64.txt"' "a SUMS file that changed without the package: refused" "rc=$rc $(cat "$tmp/pout-archsums")"
cp "$tmp/gh-k5/assets/SHA256SUMS-linux-x86_64.txt" "$tmp/gh-k5b/assets/" 2>/dev/null || true
cp "$tmp/dist-k5a/SHA256SUMS-linux-x86_64.txt" "$tmp/gh-k5b/assets/"
rc="$(STUB_SUMS_RC=1 promote k5b "$V5" archwait)"
check '[ "$rc" = 1 ] && phas archwait "not promoted: not green (arch-pending)" && phas archwait "Nothing was published" && [ -z "$(writes archwait | grep -v "^linux-sums check")" ]' \
    "still no Arch package: refused before the first upload (no R2, dl.k5.dev, k5-feed or release-complete.json)" "rc=$rc; got: $(writes archwait); $(tail -10 "$tmp/pout-archwait")"
rc="$(STUB_SUMS_RC=1 promote k5b "$V5" archwaitdry --dry-run)"
check '[ "$rc" = 1 ] && phas archwaitdry "not promoted: not green (arch-pending)" && ! pcalled archwaitdry "k5-feed dl" && ! pcalled archwaitdry "publish-web"' \
    "--dry-run refuses it too (the rehearsal says what the real promote would do)" "rc=$rc $(tail -6 "$tmp/pout-archwaitdry")"
rc="$(STUB_SUMS_RC=1 promote k5b "$V5" archclear --clear arch-pending)"
check '[ "$rc" = 1 ] && phas archclear "does not check out on v$V5 yet" && [ "$(hj "$tmp/audit-k5b/$V5/hold" not_green)" = arch-pending ] && [ -z "$(writes archclear | grep -v "^linux-sums check")" ]' \
    "--clear arch-pending while linux-sums.sh check still fails: refused, the entry stays" "rc=$rc $(tail -6 "$tmp/pout-archclear")"
rc="$(promote k5b "$V5" clearother --clear windows)"
check '[ "$rc" = 1 ] && phas clearother "'"'"'windows'"'"' is not on $V5'"'"'s not-green list"' "--clear of an entry the run didn't record: refused" "rc=$rc $(tail -4 "$tmp/pout-clearother")"

echo "== a held run with a failed signer is not promoted (only --clear after a verified fix) =="
cp -R "$tmp/gh-k5" "$tmp/gh-k5r"; cp -R "$tmp/audit-k5" "$tmp/audit-k5r"
rm -f "$tmp/gh-k5r/assets/release-complete.json" "$tmp/audit-k5r/$V5/hold/promoted.json"
Hr="$tmp/audit-k5r/$V5/hold"
python3 -I "$ROOT/scripts/lib/release-hold.py" write "$Hr/hold.json" 'not_green:=["root-helper"]'
rc="$(promote k5r "$V5" sig1)"
check '[ "$rc" = 1 ] && phas sig1 "not promoted: not green (root-helper)" && phas sig1 "--clear root-helper" && [ -z "$(writes sig1)" ]' \
    "not_green root-helper: refused before anything is published (no R2, dl.k5.dev, k5-feed)" "rc=$rc; got: $(writes sig1); $(tail -8 "$tmp/pout-sig1")"
rc="$(promote k5r "$V5" sig1dry --dry-run)"
check '[ "$rc" = 1 ] && [ -z "$(writes sig1dry | grep -v -- "--dry-run")" ] && ! pcalled sig1dry "k5-feed dl"' "and its --dry-run refuses too" "rc=$rc $(tail -4 "$tmp/pout-sig1dry")"
rc="$(promote k5r "$V5" sig2 --clear root-helper)"
check '[ "$rc" = 1 ] && [ "$(hj "$Hr" not_green)" = root-helper ] && [ -z "$(writes sig2)" ]' \
    "--clear root-helper with no signed helper on the release: refused, the entry stays" "rc=$rc $(tail -6 "$tmp/pout-sig2")"
if command -v minisign >/dev/null 2>&1; then
    K="$tmp/rhkey"; mkdir -p "$K"
    minisign -G -W -p "$K/k.pub" -s "$K/k.key" >/dev/null 2>&1
    echo "helper bytes" > "$tmp/gh-k5r/assets/k2-root-helper-linux-x86_64"
    minisign -S -s "$K/k.key" -m "$tmp/gh-k5r/assets/k2-root-helper-linux-x86_64" -x "$tmp/gh-k5r/assets/k2-root-helper-linux-x86_64.sig" \
        -t "file:k2-root-helper-linux-x86_64 version:0.0.1 protocol:9" >/dev/null 2>&1
    rc="$(promote k5r "$V5" sig3 --clear root-helper)"
    check '[ "$rc" = 1 ] && phas sig3 "new since the hold: k2-root-helper-linux-x86_64" && [ "$(hj "$Hr" not_green)" = root-helper ]' "a fix by hand that isn't --record'ed first: --clear refuses (the release isn't the held one)" "rc=$rc $(tail -6 "$tmp/pout-sig3")"
    promote k5r "$V5" sig4 --record >/dev/null
    rc="$(K2_ROOT_HELPER_PUB="$K/k.pub" promote k5r "$V5" sig5 --clear root-helper)"
    check '[ "$rc" = 1 ] && phas sig5 "does not name file:k2-root-helper-linux-x86_64 and version:$V5" && [ "$(hj "$Hr" not_green)" = root-helper ]' \
        "a signature for another version: refused, the entry stays" "rc=$rc $(tail -6 "$tmp/pout-sig5")"
    minisign -S -s "$K/k.key" -m "$tmp/gh-k5r/assets/k2-root-helper-linux-x86_64" -x "$tmp/gh-k5r/assets/k2-root-helper-linux-x86_64.sig" \
        -t "file:k2-root-helper-linux-x86_64 version:$V5 protocol:9" >/dev/null 2>&1
    promote k5r "$V5" sig6 --record >/dev/null
    rc="$(K2_ROOT_HELPER_PUB="$tmp/no.pub" promote k5r "$V5" sig7 --clear root-helper)"
    check '[ "$rc" = 1 ] && phas sig7 "no root-helper public key" && [ "$(hj "$Hr" not_green)" = root-helper ]' "no public key to check with: refused" "rc=$rc $(tail -4 "$tmp/pout-sig7")"
    rc="$(K2_ROOT_HELPER_PUB="$K/k.pub" promote k5r "$V5" sig8 --clear root-helper)"
    check '[ "$rc" = 0 ] && phas sig8 "k2-root-helper-linux-x86_64.sig verifies" && [ -z "$(hj "$Hr" not_green)" ] && [ -n "$(hj "$Hr" cleared.root-helper)" ] && [ -z "$(writes sig8)" ] && ls "$Hr/history/"*/hold.json >/dev/null' \
        "a verified fix: --clear takes it off (the old record kept), publishing nothing" "rc=$rc $(tail -6 "$tmp/pout-sig8")"
    rc="$(promote k5r "$V5" sig9)"
    check '[ "$rc" = 0 ] && pcalled sig9 "k5-feed dl $V5" && pcalled sig9 "k5-feed complete $V5"' "then promote runs" "rc=$rc $(tail -8 "$tmp/pout-sig9")"
else
    fail "minisign is needed for the --clear root-helper checks"
fi
python3 -I "$ROOT/scripts/lib/release-hold.py" write "$Hr/hold.json" 'not_green:=["mystery"]'
rc="$(promote k5r "$V5" sig10 --clear mystery)"
check '[ "$rc" = 1 ] && phas sig10 "there is no check for '"'"'mystery'"'"' here"' "an entry with no check can't be cleared" "rc=$rc $(tail -4 "$tmp/pout-sig10")"

echo "== held K2 release (brand k2, newest line: it would be Latest) =="
rc="$(run_release k2 k2 "$V2" K2_RELEASE_HOLD=1)"
H2="$tmp/audit-k2/$V2/hold"
check '[ "$rc" = 0 ] && grep -q "^gh release create v$V2 .* --latest=false" "$tmp/calls-k2" && [ -z "$(publishing "$tmp/calls-k2")" ] && [ "$(grep "^k2-feed" "$tmp/calls-k2")" = "k2-feed latest --repo $REPO" ]' \
    "held: created --latest=false, no k2-feed publish, no R2 upload" "rc=$rc $(cat "$tmp/calls-k2")"
check '[ "$(hj "$H2" latest.intent)" = latest ] && [ "$(hj "$H2" k2_feed.intent)" = publish ] && [ "$(hj "$H2" k5_feeds.intent)" = skip ]' \
    "hold.json: it would have been Latest, k2-feed would publish" "$(cat "$H2/hold.json")"
check 'has k2 "promote marks v$V2 Latest" && has k2 "the K2 update feed: k2-feed is not moved"' "the summary says Latest and k2-feed are held"
rc="$(run_release k2live k2 "$V2")"
check '[ "$rc" = 0 ] && ! grep -q "^gh release create v$V2 .*--latest=false" "$tmp/calls-k2live" && called k2live "k2-feed publish $V2" && has k2live "VERIFY_BASE https://github.com/$REPO/releases/latest/download"' \
    "unheld (the control): Latest at create, k2-feed published, Step 10 reads releases/latest" "rc=$rc $(cat "$tmp/calls-k2live")"
rc="$(promote k2 "$V2" k2p)"
expect="publish-web $V2 --prepared --skip-if-no-creds out=$H2/web
gh release edit v$V2 -R $REPO --latest
k2-feed publish $V2 --repo $REPO
k2-feed latest --repo $REPO"
check '[ "$rc" = 0 ] && [ "$(writes k2p)" = "$expect" ] && [ "$(cat "$tmp/gh-k2/latest")" = "v$V2" ]' \
    "promote: R2, Latest, k2-feed, the releases/latest check, in order (no K5 feed)" "rc=$rc; got: $(writes k2p); $(tail -12 "$tmp/pout-k2p")"
check 'pcalled k2p "curl -fsSL --max-time 20 https://github.com/$REPO/releases/latest/download/latest.json" && phas k2p "releases/latest/download/daemon-latest.json names $V2"' \
    "after Latest, the updaters' releases/latest endpoints are read (Step 10)" "$(tail -12 "$tmp/pout-k2p")"
rc="$(promote k2 "$V2" k2p2)"
check '[ "$rc" = 0 ] && phas k2p2 "v$V2 is already Latest" && ! pcalled k2p2 "gh release edit"' "run again: Latest is already set, not edited again" "rc=$rc $(tail -8 "$tmp/pout-k2p2")"

echo "== maintenance line (web app/<version>/ only, not Latest) =="
rc="$(run_release k2mlive k2 "$V2" T_LINE=maintenance)"
check '[ "$rc" = 0 ] && [ "$(grep -c "^publish-web" "$tmp/calls-k2mlive")" = 1 ] && called k2mlive "publish-web $V2 --skip-if-no-creds --app-only out=default"' \
    "unheld maintenance: Step 8.6 uploads app/$V2/ only (--app-only: no loader, no app/current.json)" "rc=$rc $(grep publish-web "$tmp/calls-k2mlive")"
rc="$(run_release k2m k2 "$V2" K2_RELEASE_HOLD=1 T_LINE=maintenance)"
H3="$tmp/audit-k2m/$V2/hold"
check '[ "$rc" = 0 ] && [ -z "$(publishing "$tmp/calls-k2m")" ] && [ "$(grep -c "^publish-web" "$tmp/calls-k2m")" = 1 ] && called k2m "publish-web $V2 --build-only out=default" && [ "$(hj "$H3" web.intent)" = app-only ] && [ "$(hj "$H3" web.held)" = true ] && [ "$(hj "$H3" latest.intent)" = not-latest ]' \
    "held maintenance: the web client built and kept, nothing uploaded; web app-only, Latest not intended" "rc=$rc $(cat "$tmp/calls-k2m") web.intent=$(hj "$H3" web.intent) web.held=$(hj "$H3" web.held)"
rc="$(promote k2m "$V2" k2mp)"
expect="publish-web $V2 --prepared --skip-if-no-creds --app-only out=$H3/web
k2-feed publish $V2 --repo $REPO"
check '[ "$rc" = 0 ] && [ "$(writes k2mp)" = "$expect" ] && phas k2mp "a maintenance release that is not Latest" && phas k2mp "the loader and app/current.json are left as they are"' \
    "promote: app/$V2/ only from the kept copy (--app-only), then k2-feed; Latest checked, not moved" "rc=$rc; got: $(writes k2mp); $(tail -8 "$tmp/pout-k2mp")"

echo "== resume, and the switch's values =="
rc="$(run_release r1 k5 "$V5" K2_RELEASE_HOLD=1 T_STOP_AFTER_INIT=1)"
check '[ "$rc" = 0 ] && [ -f "$tmp/audit-r1/$V5/hold/requested" ] && has r1 "LATEST_FLAG --latest=false"' "a held run marks the version held when it starts" "rc=$rc $(cat "$tmp/out-r1")"
rc="$(run_release r1 k5 "$V5" K2_RELEASE_RESUME=8)"
check '[ "$rc" = 1 ] && has r1 "was started with K2_RELEASE_HOLD=1" && [ ! -s "$tmp/calls-r1" ]' \
    "a resume that doesn't say K2_RELEASE_HOLD: refused before anything" "rc=$rc $(cat "$tmp/out-r1")"
rc="$(run_release r1 k5 "$V5" K2_RELEASE_RESUME=8 K2_RELEASE_HOLD=1)"
check '[ "$rc" = 0 ] && [ -z "$(publishing "$tmp/calls-r1")" ] && grep -q "^gh release create v$V5 .* --latest=false" "$tmp/calls-r1" && [ -f "$tmp/audit-r1/$V5/hold/hold.json" ]' \
    "K2_RELEASE_RESUME=8 K2_RELEASE_HOLD=1: held like the first run, the record written" "rc=$rc $(cat "$tmp/calls-r1")"
rc="$(run_release r1 k5 "$V5" K2_RELEASE_RESUME=8 K2_RELEASE_HOLD=0)"
check '[ "$rc" = 0 ] && has r1 "this run publishes everything" && called r1 "k5-feed dl $V5" && ls "$tmp/audit-r1/$V5/hold/" | grep -q "^requested.cleared-" && [ ! -f "$tmp/audit-r1/$V5/hold/requested" ]' \
    "K2_RELEASE_HOLD=0 on a held version: publishes, the marker is cleared" "rc=$rc $(head -5 "$tmp/out-r1")"
rc="$(run_release bad k5 "$V5" K2_RELEASE_HOLD=yes)"
check '[ "$rc" = 1 ] && has bad "K2_RELEASE_HOLD must be 1, 0 or unset"' "K2_RELEASE_HOLD=yes: refused" "rc=$rc"
rc="$(run_release def k5 "$V5" K2_RELEASE_HOLD=1 T_DEFERRED=linux)"
check '[ "$rc" = 1 ] && has def "K2_RELEASE_HOLD=1 with deferred legs (linux"' "held with deferred legs: refused" "rc=$rc $(cat "$tmp/out-def")"

echo "== publish-web-bundles.sh --prepared / --build-only (the real script) =="
W="$tmp/web"
mkdir -p "$W/out/app/9.9.9" "$W/out/loader" "$W/bin"
echo app > "$W/out/app/9.9.9/index.html"; echo loader > "$W/out/loader/index.html"
printf '#!/bin/bash\necho "aws $*" >> "%s/aws.log"\n' "$W" > "$W/bin/aws"
printf '#!/bin/bash\necho "bun $*" >> "%s/bun.log"\nexit 1\n' "$W" > "$W/bin/bun"
chmod +x "$W/bin/"*
wrc=0
(cd "$ROOT" && env PATH="$W/bin:$PATH" R2_ENV_FILE=/nonexistent R2_ACCESS_KEY_ID=k R2_SECRET_ACCESS_KEY=s R2_ACCOUNT_ID=a K2_WEB_OUT_DIR="$W/out" \
    bash scripts/publish-web-bundles.sh 9.9.9 --prepared) > "$W/out.txt" 2>&1 || wrc=$?
check '[ "$wrc" = 0 ] && grep -qF "$W/out/app/9.9.9" "$W/aws.log" && grep -qF "$W/out/loader/index.html" "$W/aws.log" && grep -qF "app/current.json" "$W/aws.log" && [ ! -e "$W/bun.log" ]' \
    "--prepared uploads the out folder given (app, loader, current.json), builds nothing" "rc=$wrc $(cat "$W/out.txt") $(cat "$W/aws.log" 2>&1)"
wrc=0
(cd "$ROOT" && env PATH="$W/bin:$PATH" R2_ENV_FILE=/nonexistent R2_ACCESS_KEY_ID=k R2_SECRET_ACCESS_KEY=s K2_WEB_OUT_DIR="$W/none" \
    bash scripts/publish-web-bundles.sh 9.9.9 --prepared) > "$W/out2.txt" 2>&1 || wrc=$?
check '[ "$wrc" = 1 ] && grep -qF -- "--prepared: $W/none/app/9.9.9/index.html is missing" "$W/out2.txt"' "--prepared with nothing prepared: refused" "rc=$wrc $(cat "$W/out2.txt")"
: > "$W/aws.log"; wrc=0
(cd "$ROOT" && env PATH="$W/bin:$PATH" R2_ENV_FILE=/nonexistent R2_ACCESS_KEY_ID= R2_SECRET_ACCESS_KEY= VITE_K2_SERVED_ZONES=example.com \
    bash scripts/publish-web-bundles.sh 9.9.9 --build-only) > "$W/out3.txt" 2>&1 || wrc=$?
check '[ "$wrc" != 0 ] && grep -qF "bun run vite:build:web" "$W/bun.log" && ! grep -q "Missing R2 credentials" "$W/out3.txt" && [ ! -s "$W/aws.log" ]' \
    "--build-only needs no credentials and goes to the build (this stub build fails), uploading nothing" "rc=$wrc $(cat "$W/out3.txt")"
wrc=0
(cd "$ROOT" && env PATH="$W/bin:$PATH" K2_WEB_OUT_DIR="$W/out" bash scripts/publish-web-bundles.sh 9.9.9 --build-only) > "$W/out4.txt" 2>&1 || wrc=$?
check '[ "$wrc" = 2 ] && grep -qF "K2_WEB_OUT_DIR is for --prepared only" "$W/out4.txt"' "K2_WEB_OUT_DIR without --prepared: refused" "rc=$wrc $(cat "$W/out4.txt")"
# --app-only (a maintenance release): app/<ver>/ alone; the loader and
# app/current.json are never written.
mkdir -p "$W/apponly/app/9.9.9"
echo app > "$W/apponly/app/9.9.9/index.html"
: > "$W/aws.log"; wrc=0
(cd "$ROOT" && env PATH="$W/bin:$PATH" R2_ENV_FILE=/nonexistent R2_ACCESS_KEY_ID=k R2_SECRET_ACCESS_KEY=s R2_ACCOUNT_ID=a K2_WEB_OUT_DIR="$W/apponly" \
    bash scripts/publish-web-bundles.sh 9.9.9 --prepared --app-only) > "$W/out5.txt" 2>&1 || wrc=$?
check '[ "$wrc" = 0 ] && [ "$(grep -c . "$W/aws.log")" = 1 ] && grep -qF "aws s3 sync $W/apponly/app/9.9.9 s3://k2-web-bundles/app/9.9.9/" "$W/aws.log" && ! grep -q "loader\|current.json" "$W/aws.log" && grep -qF "Published web bundle app/9.9.9/ only (--app-only)" "$W/out5.txt"' \
    "--prepared --app-only: one upload, app/9.9.9/; no loader (none prepared), no app/current.json" "rc=$wrc $(cat "$W/out5.txt") aws: $(cat "$W/aws.log")"
: > "$W/aws.log"; wrc=0
(cd "$ROOT" && env PATH="$W/bin:$PATH" R2_ENV_FILE=/nonexistent R2_ACCESS_KEY_ID=k R2_SECRET_ACCESS_KEY=s R2_ACCOUNT_ID=a \
    bash scripts/publish-web-bundles.sh 9.9.9 --app-only --dry-run --skip-if-no-creds) > "$W/out6.txt" 2>&1 || wrc=$?
check '[ "$wrc" = 0 ] && [ ! -s "$W/aws.log" ] && grep -qF "[dry-run] aws s3 sync" "$W/out6.txt" && grep -qF "s3://k2-web-bundles/app/9.9.9/" "$W/out6.txt" && ! grep -q "loader files\|app/current.json =" "$W/out6.txt" && grep -qF "loader  : left as it is (--app-only: no loader, no app/current.json)" "$W/out6.txt"' \
    "--app-only --dry-run: lists app/9.9.9/ only (no loader, no app/current.json), writes nothing" "rc=$wrc $(cat "$W/out6.txt")"
wrc=0
(cd "$ROOT" && env PATH="$W/bin:$PATH" R2_ENV_FILE=/nonexistent R2_ACCESS_KEY_ID=k R2_SECRET_ACCESS_KEY=s R2_ACCOUNT_ID=a \
    bash scripts/publish-web-bundles.sh 9.9.9 --dry-run --skip-if-no-creds) > "$W/out7.txt" 2>&1 || wrc=$?
check '[ "$wrc" = 0 ] && [ ! -s "$W/aws.log" ] && grep -qF "[dry-run] aws s3 sync" "$W/out7.txt" && grep -qF "[dry-run] aws s3 cp loader files" "$W/out7.txt" && grep -qF "[dry-run] would write app/current.json" "$W/out7.txt"' \
    "without --app-only (the newest line) the dry run lists app/9.9.9/, the loader and app/current.json, as before" "rc=$wrc $(cat "$W/out7.txt")"
for bad in "--app-only --prune" "--app-only --build-only"; do
    wrc=0
    # shellcheck disable=SC2086
    (cd "$ROOT" && env PATH="$W/bin:$PATH" R2_ENV_FILE=/nonexistent bash scripts/publish-web-bundles.sh 9.9.9 $bad) > "$W/out8.txt" 2>&1 || wrc=$?
    check '[ "$wrc" = 2 ] && grep -q "^ERROR: " "$W/out8.txt" && [ ! -s "$W/aws.log" ]' "$bad: refused (exit 2), nothing uploaded" "rc=$wrc $(cat "$W/out8.txt")"
done
check 'python3 -I -c "import sys; s=open(sys.argv[1]).read(); i=s.index; assert i(\"if [ \\\"\$BUILD_ONLY\\\" -eq 1 ]; then\n  echo \\\"\\\"\n  echo \\\"✓ Built (not uploaded)\") < i(\"if [ \\\"\$have_aws\\\" -eq 1 ]; then\n  upload_with_aws\")" "$ROOT/scripts/publish-web-bundles.sh"' \
    "--build-only exits before the first upload"

echo "== release.sh wiring =="
check 'python3 -I -c "import sys; s=open(sys.argv[1]).read(); i=s.index; assert i(\"    GH_LATEST_FLAG=(--latest=false)\nfi\n# ── Held release\") < i(\"k2rh_init || exit 1\") < i(\"elif k2rh_on; then\n    # Held (K2_RELEASE_HOLD=1)\") < i(\"gh release create \\\"\$TAG\\\"\") < i(\"if k2rh_on; then\n    k2dry_step 10.9\")" "$REL"' \
    "release.sh order: the hold is decided after every other Latest rule, before Step 8.6, 9 and the record"
check 'grep -q "^source \"\$PROJECT_DIR/scripts/lib/release-hold.sh\"$" "$REL" && bash -n "$REL" && bash -n "$ROOT/scripts/release-promote.sh" && bash -n "$ROOT/scripts/lib/release-hold.sh"' "bash -n"

echo "== the whole release.sh, dry, held (the dry-run fixture) =="
skipped=""
if [ "$(uname -s)" != Darwin ]; then
    # release.sh itself is macOS-only (BSD sed -i '', ditto:
    # tests/packaging/release-dry-run.sh). Said loudly, and in the summary:
    # this part ran nowhere unless the test also runs on a Mac.
    skipped="the whole release.sh, dry, held (macOS only: run this test on a Mac for it)"
    echo "  SKIP: $skipped" >&2
else
    work="$tmp/fx"
    mkdir -p "$work"
    src="$work/src" stub="$work/stub" T_LOG="$work/log-fixture"
    mkdir -p "$src" "$stub" "$T_LOG"
    V=0.46.96
    export T_LOG REAL_GIT
    # shellcheck source=tests/packaging/fixtures/release-dry-fixture.sh
    source "$ROOT/tests/packaging/fixtures/release-dry-fixture.sh"
    k2_release_dry_fixture >/dev/null
    cd "$ROOT"
    dryrun() {
        local name="$1" rc=0
        shift
        mkdir -p "$work/log-$name"; : > "$work/log-$name/forbidden.log"
        (cd "$src" && env PATH="$stub:$PATH" T_LOG="$work/log-$name" K2_RELEASE_LOCK="$work/k2-release.lock" \
            K2_RELEASE_NODE_BIN="$work/no-k2-node" K2_RELEASE_DRY_ROOT="$work/dry-$name" K2_RELEASE_HOLD=1 "$@" \
            bash scripts/release.sh --dry-run "$V") > "$work/$name.out" 2>&1 || rc=$?
        echo "$rc"
    }
    rc="$(dryrun k5 K2_BRAND_DIR=brand/k5 K2_SKIP_WINDOWS_NSIS=1 K2_ROSETTA_PROBE=false)"
    L="$work/log-k5"
    check '[ "$rc" = 0 ] && grep -qx "DRY_EXIT=0" "$work/k5.out"' "brand k5, held: the rehearsal passes" "rc=$rc $(tail -30 "$work/k5.out")"
    check 'grep -q "^publish-web $V --build-only --dry-run" "$L/ran.log" && ! grep -q "^publish-web" "$L/forbidden.log"' \
        "Step 8.6 builds (its dry run), never publishes" "$(grep publish-web "$L/ran.log" "$L/forbidden.log")"
    check '! grep -qE "would: bash scripts/k5-feed.sh|would: bash scripts/k2-feed.sh publish|would: gh release edit" "$work/k5.out" && grep -qF "K5'"'"'s feeds HELD" "$work/k5.out"' \
        "no K5 feed, k2-feed or Latest step would run" "$(grep -n "would:" "$work/k5.out")"
    check 'grep -q "would: gh release create v$V .*--latest=false" "$work/k5.out"' "the release would be created --latest=false" "$(grep "release create" "$work/k5.out")"
    hd="$(find "$work/dry-k5" -type d -name hold | head -1)"
    check '[ -n "$hd" ] && [ "$(hj "$hd" dry)" = true ] && [ -f "$hd/manifests/latest.json" ] && [ ! -e "$HOME/k2-release-audit" ]' \
        "the record goes to the rehearsal's run dir (dry: promote refuses it), never the real audit dir" "$hd $(ls -R "$work/dry-k5" | head -30)"
    check 'grep -qF "HELD: v$V is NOT live" "$work/k5.out" && [ ! -s "$L/forbidden.log" ]' "the held summary; no publishing stand-in was called" "$(cat "$L/forbidden.log")"
    rc="$(dryrun k2win K2_SKIP_WINDOWS_NSIS=0)"
    L="$work/log-k2win"
    check '[ "$rc" = 0 ] && grep -qx "DRY_EXIT=0" "$work/k2win.out"' "brand k2 with Windows, held: the rehearsal passes" "rc=$rc $(tail -30 "$work/k2win.out")"
    check 'grep -q "would: gh release edit v$V --notes-file .*--latest=false" "$work/k2win.out" && grep -q "would: gh release create v$V .*--latest=false" "$work/k2win.out"' \
        "Step 9.5's Windows notes edit keeps it off Latest too (K2 would otherwise be Latest)" "$(grep -n "release edit\|release create" "$work/k2win.out")"
    check 'grep -qF "the K2 update feed: k2-feed is not moved" "$work/k2win.out" && ! grep -q "would: bash scripts/k2-feed.sh publish" "$work/k2win.out"' \
        "Step 10.65 holds k2-feed" "$(grep -n "10.65\|k2-feed" "$work/k2win.out")"
fi

echo ""
echo "release-hold: $pass passed, $fail failed${skipped:+, 1 part SKIPPED: $skipped}"
[ "$fail" -eq 0 ]
