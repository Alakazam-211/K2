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
    # gh api repos/<repo>/releases/latest --jq .tag_name
    [ "$2" = "repos/$GH_WANT_REPO/releases/latest" ] && [ "$3 $4" = "--jq .tag_name" ] || { echo "gh stand-in: $*" >&2; exit 2; }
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
REPO="Alakazam-211/K2"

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
grep -q '^daemon = "https://github.com/Alakazam-211/K2/releases/download/k2-feed/daemon-latest.json"$' "$ROOT/brand/k2/brand.toml" \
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

echo ""
echo "k2-feed: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
