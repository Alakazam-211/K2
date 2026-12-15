#!/usr/bin/env bash
# scripts/k2-feed.sh: K2's fixed update feed (0.46.20). A K2 release's
# latest.json, daemon-latest.json and SHA256SUMS go onto the k2-feed tag
# (brand/k2's feeds name it), with the scripts people run
# (install-daemon.sh and provision-k2-server.sh, read back like the rest,
# refused unless they read the K2 feed), never forward to another
# product's version (0.47.0 is K5), never backwards, and never from another
# brand's build. `latest` holds releases/latest to the feed's K2 release;
# `preflight` refuses a brand-k2 release of 0.47.0 or above.
#
# How: a gh stand-in first on PATH keeps releases as folders under
# $FAKE/<tag>/ (download, view, create, upload) and logs each call.
# Hermetic: no network, a temp folder. Loud. Needs node and python3.
# Bites: K2_FEED_SCRIPT names another copy of the script.
# Run with: bash tests/packaging/k2-feed.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
FEED_SCRIPT="${K2_FEED_SCRIPT:-$ROOT/scripts/k2-feed.sh}"
pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
show() { printf '%s\n' "$1" | sed 's/^/      | /' >&2; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-feed-test.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT
FAKE="$WORK/github"
STUBS="$WORK/stubs"
LOG="$WORK/gh.log"
mkdir -p "$FAKE" "$STUBS"

cat >"$STUBS/gh" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
echo "gh $*" >>"$GH_LOG"
if [ "${1:-}" = api ]; then
    [ ! -f "$GH_FAKE/API_DOWN" ] || { echo "error connecting to api.github.com" >&2; exit 1; }
    # gh api repos/<repo>/releases/tags/<tag>: <tag>.meta.json (watch)
    case "$2" in
        "repos/$GH_WANT_REPO/releases/tags/"*)
            [ $# -eq 2 ] || { echo "gh stand-in: $*" >&2; exit 2; }
            m="$GH_FAKE/${2##*/}.meta.json"
            [ -f "$m" ] || { echo "HTTP 404: Not Found" >&2; exit 1; }
            cat "$m"; exit 0 ;;
    esac
    [ "$2" = "repos/$GH_WANT_REPO/releases/latest" ] || { echo "gh stand-in: $*" >&2; exit 2; }
    # gh api repos/<repo>/releases/latest: LATEST.json (watch)
    if [ $# -eq 2 ]; then
        [ -f "$GH_FAKE/LATEST.json" ] || { echo "HTTP 404: Not Found" >&2; exit 1; }
        cat "$GH_FAKE/LATEST.json"; exit 0
    fi
    # gh api repos/<repo>/releases/latest --jq .tag_name
    [ "$3 $4" = "--jq .tag_name" ] || { echo "gh stand-in: $*" >&2; exit 2; }
    [ -f "$GH_FAKE/LATEST" ] || { echo "HTTP 404" >&2; exit 1; }
    cat "$GH_FAKE/LATEST"; exit 0
fi
[ "${1:-}" = release ] || { echo "gh stand-in: $*" >&2; exit 2; }
sub="$2"; tag="$3"; shift 3
pats=(); dir=""; files=(); create_flags=""
while [ $# -gt 0 ]; do
    case "$1" in
        -R|--repo) [ "$2" = "$GH_WANT_REPO" ] || { echo "gh stand-in: repo $2" >&2; exit 2; }; shift 2 ;;
        -p) pats+=("$2"); shift 2 ;;
        -D) dir="$2"; shift 2 ;;
        --clobber) shift ;;
        --title|--notes) shift 2 ;;
        --prerelease|--latest=false) create_flags="$create_flags $1"; shift ;;
        *) files+=("$1"); shift ;;
    esac
done
rel="$GH_FAKE/$tag"
case "$sub" in
    view) [ -d "$rel" ] ;;
    create)
        [ ! -d "$rel" ] || { echo "release $tag exists" >&2; exit 1; }
        mkdir -p "$rel"; echo "$create_flags" >"$rel.flags" ;;
    upload)
        [ -d "$rel" ] || { echo "release not found" >&2; exit 1; }
        for f in "${files[@]}"; do cp "$f" "$rel/"; done ;;
    download)
        [ -d "$rel" ] || { echo "release not found" >&2; exit 1; }
        mkdir -p "$dir"; n=0
        for p in "${pats[@]}"; do
            for f in "$rel"/$p; do [ -f "$f" ] && { cp "$f" "$dir/"; n=$((n + 1)); }; done
        done
        [ "$n" -gt 0 ] || { echo "no assets match the file pattern" >&2; exit 1; } ;;
    *) echo "gh stand-in: release $sub" >&2; exit 2 ;;
esac
EOF
chmod +x "$STUBS/gh"
# The release repo, as the release tooling reads it.
REPO="$(bash -c 'source "$1/scripts/lib/release-repo.sh"; printf %s "$K2_RELEASE_REPO_DEFAULT"' _ "$ROOT")"

# release <version> [manifest version]: a release v<version> on the fake
# GitHub whose manifests name <manifest version> (default <version>).
release() {
    local v="$1" mv="${2:-$1}" d="$FAKE/v$1"
    mkdir -p "$d"
    printf '{"version":"%s","platforms":{"darwin-aarch64":{"url":"u","k2_signatures":{}}}}\n' "$mv" >"$d/latest.json"
    printf '{"version":"%s","artifacts":{"linux-x86_64":{"url":"u","sig":"s","sha256":"0","sig2":"t"}}}\n' "$mv" >"$d/daemon-latest.json"
    printf '%064d  K2_%s_amd64.deb\n' 0 "$v" >"$d/SHA256SUMS-linux-x86_64.txt"
    echo "binary" >"$d/K2.app.tar.gz"
}

# feed <args...>: run the script; sets OUT, RC; clears the log.
feed() {
    : >"$LOG"
    set +e
    OUT="$(env PATH="$STUBS:$PATH" GH_LOG="$LOG" GH_FAKE="$FAKE" GH_WANT_REPO="$REPO" bash "$FEED_SCRIPT" "$@" 2>&1)"
    RC=$?
    set -e
}
INST="$ROOT/scripts/install-daemon.sh"
PROV="$ROOT/scripts/provision-k2-server.sh"
feed_version() { python3 -I -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$FAKE/k2-feed/$1"; }
uploads() { grep -c '^gh release upload' "$LOG" || true; }

echo "== the feed tag is brand/k2's =="
case "$(node "$ROOT/scripts/brand-values.mjs" shell | grep '^BRAND_UPDATE_FEED=')" in
    "BRAND_UPDATE_FEED='https://github.com/$REPO/releases/download/k2-feed/latest.json'") ok "brand/k2's app feed is the k2-feed tag" ;;
    *) bad "brand/k2's app feed is not on k2-feed" ;;
esac
grep -qxF "daemon = \"https://github.com/$REPO/releases/download/k2-feed/daemon-latest.json\"" "$ROOT/brand/k2/brand.toml" \
    && ok "brand/k2's daemon feed is the k2-feed tag" || bad "brand/k2's daemon feed is not on k2-feed"

echo "== the first publish makes the k2-feed release, never Latest =="
release 0.46.20
feed publish 0.46.20 --repo "$REPO" --installer "$INST" --provision "$PROV"
[ "$RC" -eq 0 ] && ok "publish 0.46.20: exit 0" || { bad "publish 0.46.20: exit $RC"; show "$OUT"; }
[ "$(cat "$FAKE/k2-feed.flags" 2>/dev/null)" = " --prerelease --latest=false" ] && ok "made as a prerelease, --latest=false" \
    || { bad "k2-feed was not made as a prerelease that is never Latest"; show "$(cat "$LOG")"; }
for f in latest.json daemon-latest.json SHA256SUMS-linux-x86_64.txt; do
    cmp -s "$FAKE/v0.46.20/$f" "$FAKE/k2-feed/$f" && ok "k2-feed/$f is v0.46.20's" || bad "k2-feed/$f is not v0.46.20's"
done
[ ! -e "$FAKE/k2-feed/K2.app.tar.gz" ] && ok "only the feed files, no bundle" || bad "the bundle went onto the feed"
cmp -s "$INST" "$FAKE/k2-feed/install-daemon.sh" && ok "k2-feed/install-daemon.sh is this tree's installer" || bad "the installer is not on k2-feed"
grep -q '^gh release download k2-feed .*-p install-daemon.sh' "$LOG" && ok "the installer is read back" || { bad "the installer is not read back"; show "$(cat "$LOG")"; }
cmp -s "$PROV" "$FAKE/k2-feed/provision-k2-server.sh" && ok "k2-feed/provision-k2-server.sh is this tree's provisioning script" || bad "the provisioning script is not on k2-feed"
grep -q '^gh release download k2-feed .*-p provision-k2-server.sh' "$LOG" && ok "the provisioning script is read back" || { bad "the provisioning script is not read back"; show "$(cat "$LOG")"; }
feed check 0.46.20 --repo "$REPO"
[ "$RC" -eq 0 ] && ok "check 0.46.20: the feed is v0.46.20's" || { bad "check 0.46.20: exit $RC"; show "$OUT"; }

echo "== a newer K2 release moves the feed forward =="
release 0.46.21
feed publish 0.46.21 --repo "$REPO" --installer "$INST" --provision "$PROV"
[ "$RC" -eq 0 ] && [ "$(feed_version latest.json)" = 0.46.21 ] && [ "$(feed_version daemon-latest.json)" = 0.46.21 ] \
    && ok "publish 0.46.21: the feed names 0.46.21" || { bad "publish 0.46.21"; show "$OUT"; }
grep -q '^gh release create' "$LOG" && bad "made k2-feed a second time" || ok "the release is made once"
feed check 0.46.20 --repo "$REPO"
[ "$RC" -eq 1 ] && ok "check 0.46.20 after 0.46.21: exit 1" || { bad "check 0.46.20 after 0.46.21: exit $RC"; show "$OUT"; }

echo "== never backwards =="
feed publish 0.46.20 --repo "$REPO" --installer "$INST" --provision "$PROV"
[ "$RC" -eq 0 ] && [ "$(feed_version latest.json)" = 0.46.21 ] && [ "$(uploads)" = 0 ] \
    && ok "publish 0.46.20 after 0.46.21: nothing changed" || { bad "the feed went backwards"; show "$OUT"; }
case "$OUT" in *"already names v0.46.21"*) ok "says why" ;; *) bad "no reason"; show "$OUT" ;; esac

echo "== never another product's version (0.47.0 is K5) =="
for v in 0.47.0 0.48.0 1.0.0; do
    release "$v"
    feed publish "$v" --repo "$REPO" --installer "$INST" --provision "$PROV"
    [ "$RC" -eq 1 ] && ok "publish $v: exit 1" || { bad "publish $v: exit $RC"; show "$OUT"; }
    case "$OUT" in *"is not a K2 version"*) ok "publish $v: says why" ;; *) bad "publish $v: no reason"; show "$OUT" ;; esac
    [ "$(uploads)" = 0 ] && [ "$(feed_version latest.json)" = 0.46.21 ] && ok "publish $v: nothing uploaded" || bad "publish $v: uploaded"
done

echo "== manifests that name another version are refused =="
release 0.46.22 0.47.0
feed publish 0.46.22 --repo "$REPO" --installer "$INST" --provision "$PROV"
[ "$RC" -eq 1 ] && [ "$(uploads)" = 0 ] && ok "v0.46.22 holding 0.47.0 manifests: refused, nothing uploaded" || { bad "mismatched manifests: exit $RC"; show "$OUT"; }
case "$OUT" in *"names version '0.47.0', not 0.46.22"*) ok "says which file" ;; *) bad "no reason"; show "$OUT" ;; esac

echo "== another brand's build never writes the K2 feed =="
release 0.46.23
: >"$LOG"
set +e
OUT="$(env PATH="$STUBS:$PATH" GH_LOG="$LOG" GH_FAKE="$FAKE" GH_WANT_REPO="$REPO" K2_BRAND_DIR=brand/k5 bash "$FEED_SCRIPT" publish 0.46.23 --repo "$REPO" 2>&1)"
RC=$?
set -e
[ "$RC" -eq 0 ] && [ ! -s "$LOG" ] && [ "$(feed_version latest.json)" = 0.46.21 ] \
    && ok "brand k5: exit 0, no gh call, the feed unchanged" || { bad "brand k5 touched the feed (exit $RC)"; show "$OUT"; show "$(cat "$LOG")"; }
case "$OUT" in *"brand 'k5' is not K2"*) ok "brand k5: says why" ;; *) bad "brand k5: no reason"; show "$OUT" ;; esac

echo "== local: the checks alone =="
feed local "$FAKE/v0.46.21" 0.46.21
[ "$RC" -eq 0 ] && ok "local 0.46.21: exit 0" || { bad "local 0.46.21: exit $RC"; show "$OUT"; }
feed local "$FAKE/v0.47.0" 0.47.0
[ "$RC" -eq 1 ] && ok "local 0.47.0: exit 1" || { bad "local 0.47.0: exit $RC"; show "$OUT"; }

echo "== the installer must be K2's for this feed =="
release 0.46.24
sed 's#releases/download/k2-feed/daemon-latest.json#releases/latest/download/daemon-latest.json#' "$INST" >"$WORK/old-installer.sh"
feed publish 0.46.24 --repo "$REPO" --installer "$WORK/old-installer.sh" --provision "$PROV"
[ "$RC" -eq 1 ] && [ "$(uploads)" = 0 ] && [ "$(feed_version latest.json)" = 0.46.21 ] \
    && ok "an installer that reads releases/latest: refused, nothing uploaded" || { bad "the old installer went up (exit $RC)"; show "$OUT"; }
case "$OUT" in *"doesn't read the K2 feed"*) ok "says why" ;; *) bad "no reason"; show "$OUT" ;; esac
grep -v '^K2_FEED_BASE=' "$PROV" >"$WORK/old-provision.sh"
feed publish 0.46.24 --repo "$REPO" --installer "$INST" --provision "$WORK/old-provision.sh"
[ "$RC" -eq 1 ] && [ "$(uploads)" = 0 ] && [ "$(feed_version latest.json)" = 0.46.21 ] \
    && ok "a provisioning script that doesn't read the K2 feed: refused, nothing uploaded" || { bad "the old provisioning script went up (exit $RC)"; show "$OUT"; }
case "$OUT" in *"provision-k2-server.sh doesn't read the K2 feed"*) ok "says why" ;; *) bad "no reason"; show "$OUT" ;; esac
# No --installer: the one at tag v<version>, from a small repo of its own.
R="$WORK/repo"
mkdir -p "$R/scripts/lib" "$R/brand" "$R/crates/k2-release-keys/src"
cp "$FEED_SCRIPT" "$R/scripts/k2-feed.sh"
cp "$ROOT/scripts/lib/release-repo.sh" "$R/scripts/lib/"
cp "$ROOT/scripts/brand-values.mjs" "$R/scripts/"
cp -R "$ROOT/brand/k2" "$ROOT/brand/k5" "$R/brand/"
cp "$ROOT/crates/k2-release-keys/src/lib.rs" "$R/crates/k2-release-keys/src/"
cp "$INST" "$R/scripts/install-daemon.sh"
cp "$PROV" "$R/scripts/provision-k2-server.sh"
git -C "$R" init -q && git -C "$R" add -A \
    && git -C "$R" -c user.name=t -c user.email=t@example.invalid commit -qm t && git -C "$R" tag v0.46.25
echo "# changed after the tag" >>"$R/scripts/install-daemon.sh"
echo "# changed after the tag" >>"$R/scripts/provision-k2-server.sh"
release 0.46.25
: >"$LOG"
set +e
OUT="$(env PATH="$STUBS:$PATH" GH_LOG="$LOG" GH_FAKE="$FAKE" GH_WANT_REPO="$REPO" bash "$R/scripts/k2-feed.sh" publish 0.46.25 --repo "$REPO" 2>&1)"
RC=$?
set -e
[ "$RC" -eq 0 ] && [ "$(feed_version latest.json)" = 0.46.25 ] && ok "no --installer: published" || { bad "no --installer: exit $RC"; show "$OUT"; }
git -C "$R" show v0.46.25:scripts/install-daemon.sh | cmp -s - "$FAKE/k2-feed/install-daemon.sh" \
    && ok "no --installer: the installer at tag v0.46.25, not the changed file" || bad "no --installer: not the tag's installer"
git -C "$R" show v0.46.25:scripts/provision-k2-server.sh | cmp -s - "$FAKE/k2-feed/provision-k2-server.sh" \
    && ok "no --provision: the provisioning script at tag v0.46.25, not the changed file" || bad "no --provision: not the tag's script"

echo "== latest: releases/latest must be the feed's K2 release =="
latest() { printf '%s' "$1" >"$FAKE/LATEST"; feed_env_latest; }
feed_env_latest() {
    : >"$LOG"
    set +e
    OUT="$(env PATH="$STUBS:$PATH" GH_LOG="$LOG" GH_FAKE="$FAKE" GH_WANT_REPO="$REPO" K2_FEED_LATEST_TRIES=2 K2_FEED_LATEST_WAIT=0 \
        bash "$FEED_SCRIPT" latest --repo "$REPO" 2>&1)"
    RC=$?
    set -e
}
latest v0.46.25
[ "$RC" -eq 0 ] && ok "releases/latest v0.46.25 = the feed's: exit 0" || { bad "latest v0.46.25: exit $RC"; show "$OUT"; }
latest v0.47.0
[ "$RC" -eq 1 ] && ok "releases/latest v0.47.0 (K5): exit 1" || { bad "latest v0.47.0: exit $RC"; show "$OUT"; }
case "$OUT" in *"another product's release"*"gh release edit v0.46.25"*"--latest"*) ok "says why and how to fix it" ;; *) bad "no reason"; show "$OUT" ;; esac
latest v0.46.21
[ "$RC" -eq 1 ] && ok "releases/latest v0.46.21, the feed v0.46.25: exit 1" || { bad "latest mismatch: exit $RC"; show "$OUT"; }
case "$OUT" in *"names v0.46.25"*) ok "says which" ;; *) bad "no reason"; show "$OUT" ;; esac
: >"$LOG"
set +e
OUT="$(env PATH="$STUBS:$PATH" GH_LOG="$LOG" GH_FAKE="$FAKE" GH_WANT_REPO="$REPO" K2_BRAND_DIR=brand/k5 K2_FEED_LATEST_TRIES=1 K2_FEED_LATEST_WAIT=0 \
    bash "$FEED_SCRIPT" latest --repo "$REPO" 2>&1)"
RC=$?
set -e
[ "$RC" -eq 1 ] && grep -q '^gh release download k2-feed ' "$LOG" \
    && ok "brand k5's release checks it too (against K2's feed): v0.46.21 refused" || { bad "brand k5 latest: exit $RC"; show "$OUT"; show "$(cat "$LOG")"; }

echo "== preflight and brand =="
for v in 0.47.0 v0.47.1 1.0.0; do
    feed preflight "$v"
    [ "$RC" -eq 1 ] && case "$OUT" in *"refusing a K2 release of ${v#v}"*) true ;; *) false ;; esac \
        && ok "preflight $v (brand k2): refused" || { bad "preflight $v: exit $RC"; show "$OUT"; }
done
feed preflight 0.46.21
[ "$RC" -eq 0 ] && ok "preflight 0.46.21 (brand k2): exit 0" || { bad "preflight 0.46.21: exit $RC"; show "$OUT"; }
set +e
OUT="$(K2_BRAND_DIR=brand/k5 bash "$FEED_SCRIPT" preflight 0.47.0 2>&1)"; RC=$?
set -e
[ "$RC" -eq 0 ] && ok "preflight 0.47.0 (brand k5): exit 0" || { bad "preflight 0.47.0 brand k5: exit $RC"; show "$OUT"; }
feed brand
[ "$RC" -eq 0 ] && [ "$OUT" = k2 ] && ok "brand: k2" || { bad "brand"; show "$OUT"; }

echo "== a K5 note on the feed (scripts/k2-successor.sh): check and publish keep it =="
# note <file>: give a feed manifest a successor block (check and publish
# don't verify it; k2-successor.sh status does).
note() { python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["successor"]={"name":"K5","k2_signatures":{"X":"y"}}; json.dump(m, open(sys.argv[1],"w"))' "$1"; }
has_note() { python3 -I -c 'import json,sys; sys.exit(0 if "successor" in json.load(open(sys.argv[1])) else 1)' "$1"; }
note "$FAKE/k2-feed/latest.json"; note "$FAKE/k2-feed/daemon-latest.json"
feed check 0.46.25 --repo "$REPO"
[ "$RC" -eq 0 ] && case "$OUT" in *"with the K5 note"*) true ;; *) false ;; esac \
    && ok "check: the release's manifests plus a note pass, and say so" || { bad "check with a note: exit $RC"; show "$OUT"; }
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["platforms"]["darwin-aarch64"]["url"]="v"; json.dump(m, open(sys.argv[1],"w"))' "$FAKE/k2-feed/latest.json"
feed check 0.46.25 --repo "$REPO"
[ "$RC" -eq 1 ] && ok "check: any other difference beside the note still fails" || { bad "check with an edit: exit $RC"; show "$OUT"; }
release 0.46.25
note "$FAKE/k2-feed/latest.json"; note "$FAKE/k2-feed/daemon-latest.json"
feed publish 0.46.25 --repo "$REPO" --installer "$INST" --provision "$PROV"
[ "$RC" -eq 0 ] && has_note "$FAKE/k2-feed/latest.json" && has_note "$FAKE/k2-feed/daemon-latest.json" \
    && ok "re-publishing the same version keeps the note (a re-run never withdraws it)" || { bad "the note was dropped (exit $RC)"; show "$OUT"; }
case "$OUT" in *"keeps the K5 note"*) ok "says so" ;; *) bad "no line"; show "$OUT" ;; esac
release 0.46.26
feed publish 0.46.26 --repo "$REPO" --installer "$INST" --provision "$PROV"
[ "$RC" -eq 0 ] && ! has_note "$FAKE/k2-feed/latest.json" && ! has_note "$FAKE/k2-feed/daemon-latest.json" \
    && ok "a new version doesn't carry the note (its signature names the old version)" || { bad "the note rode a new version"; show "$OUT"; }

echo "== watch: the daily guard =="
BR="$(grep -v '^#' "$ROOT/brand/k2-bridge-version.txt" | grep -v '^$' | head -n1)"
rm -rf "$FAKE"; mkdir -p "$FAKE"
release "$BR"
feed publish "$BR" --repo "$REPO" --installer "$INST" --provision "$PROV"
meta_latest() { printf '{"tag_name":"%s","draft":%s,"prerelease":%s}\n' "$1" "$2" "$3" >"$FAKE/LATEST.json"; }
meta_feed() { printf '{"tag_name":"k2-feed","draft":%s,"prerelease":%s}\n' "$1" "$2" >"$FAKE/k2-feed.meta.json"; }
watchrun() { feed watch --repo "$REPO"; }
meta_latest "v$BR" false false; meta_feed false true
watchrun
[ "$RC" -eq 0 ] && case "$OUT" in *"OK: releases/latest is v$BR"*"OK: no K5 note"*) true ;; *) false ;; esac \
    && ok "watch: all good, exit 0" || { bad "watch all good: exit $RC"; show "$OUT"; }
meta_latest v0.47.0 false false; watchrun
[ "$RC" -eq 1 ] && case "$OUT" in *"FAIL: releases/latest is 'v0.47.0"*) true ;; *) false ;; esac \
    && ok "watch: releases/latest on K5's tag fails" || { bad "latest K5: exit $RC"; show "$OUT"; }
meta_latest "v$BR" false true; watchrun
[ "$RC" -eq 1 ] && ok "watch: releases/latest marked prerelease fails" || { bad "latest prerelease: exit $RC"; show "$OUT"; }
rm -f "$FAKE/LATEST.json"; watchrun
[ "$RC" -eq 1 ] && case "$OUT" in *"has no Latest release"*) true ;; *) false ;; esac \
    && ok "watch: no Latest at all fails" || { bad "no latest: exit $RC"; show "$OUT"; }
meta_latest "v$BR" false false; meta_feed false false; watchrun
[ "$RC" -eq 1 ] && case "$OUT" in *"FAIL: k2-feed is"*) true ;; *) false ;; esac \
    && ok "watch: k2-feed no longer a prerelease fails" || { bad "feed not prerelease: exit $RC"; show "$OUT"; }
rm -f "$FAKE/k2-feed.meta.json"; watchrun
[ "$RC" -eq 1 ] && ok "watch: no k2-feed release fails" || { bad "no feed release: exit $RC"; show "$OUT"; }
meta_feed false true
cp "$FAKE/k2-feed/daemon-latest.json" "$WORK/dl.keep"
python3 -I -c 'import json,sys; m=json.load(open(sys.argv[1])); m["version"]="0.47.0"; json.dump(m, open(sys.argv[1],"w"))' "$FAKE/k2-feed/daemon-latest.json"
watchrun
[ "$RC" -eq 1 ] && case "$OUT" in *"daemon-latest.json names '0.47.0'"*) true ;; *) false ;; esac \
    && ok "watch: a K5 version on the K2 feed fails" || { bad "K5 on the feed: exit $RC"; show "$OUT"; }
cp "$WORK/dl.keep" "$FAKE/k2-feed/daemon-latest.json"
note "$FAKE/k2-feed/latest.json"; note "$FAKE/k2-feed/daemon-latest.json"
watchrun
[ "$RC" -eq 1 ] && case "$OUT" in *"K5 note on k2-feed doesn't verify"*) true ;; *) false ;; esac \
    && ok "watch: a note that doesn't verify fails" || { bad "forged note: exit $RC"; show "$OUT"; }
cp "$FAKE/v$BR/latest.json" "$FAKE/v$BR/daemon-latest.json" "$FAKE/k2-feed/"
touch "$FAKE/API_DOWN"; watchrun
[ "$RC" -eq 3 ] && case "$OUT" in *"CHECK-ERROR"*) true ;; *) false ;; esac && ! case "$OUT" in *"FAIL:"*) true ;; *) false ;; esac \
    && ok "watch: GitHub's API down is 'couldn't check' (exit 3), not a pass" || { bad "API down: exit $RC"; show "$OUT"; }
rm -f "$FAKE/API_DOWN"
watchrun
[ "$RC" -eq 0 ] && ok "watch: back to good" || { bad "watch after: exit $RC"; show "$OUT"; }

echo ""
echo "k2-feed: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
