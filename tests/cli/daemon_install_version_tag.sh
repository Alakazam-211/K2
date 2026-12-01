#!/usr/bin/env bash
# `k2 daemon install --version` takes the release with or without its v.
#
# Regression: the manifest URL template already adds the tag's v
# (.../releases/download/v%s/daemon-latest.json), so `--version v0.46.7`
# asked for .../download/vv0.46.7/... and failed. Now 0.46.7 and v0.46.7
# both ask for .../download/v0.46.7/daemon-latest.json and install that
# release; a release older than the first one signed with the update keys
# is refused in both spellings before any request.
#
# Hermetic: env -i, a temp HOME, stubs on PATH for uname (Linux x86_64) and
# curl (logs each call; answers only the v0.46.7 manifest URL, refuses the
# rest). `--dry-run --no-service`: nothing is downloaded or written. Loud.
# Run with: bash tests/cli/daemon_install_version_tag.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }
has() {
    case "$2" in
        *"$3"*) ok "$1" ;;
        *) bad "$1 (missing $(printf %q "$3"))"; printf '%s\n' "$2" | sed 's/^/      | /' >&2 ;;
    esac
}

WORK="$(mktemp -d -t k2-install-version-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
STUBS="$WORK/stubs"
H="$WORK/home"
LOG="$WORK/curl.log"
mkdir -p "$STUBS" "$H/.k2"
WANT_URL="https://github.com/Alakazam-211/K2/releases/download/v0.46.7/daemon-latest.json"
cat >"$WORK/manifest.json" <<'EOF'
{
  "version": "0.46.7",
  "platforms": {
    "linux-x86_64": {
      "url": "https://github.com/Alakazam-211/K2/releases/download/v0.46.7/k2-daemon-linux-x86_64",
      "sha256": "0000000000000000000000000000000000000000000000000000000000000000",
      "sig2": "https://github.com/Alakazam-211/K2/releases/download/v0.46.7/k2-daemon-linux-x86_64.sig2"
    }
  }
}
EOF
REAL_UNAME="$(command -v uname)"
cat >"$STUBS/uname" <<EOF
#!/bin/sh
case "\${1:-}" in
    -s) echo Linux ;;
    -m) echo x86_64 ;;
    *) exec "$REAL_UNAME" "\$@" ;;
esac
EOF
cat >"$STUBS/curl" <<EOF
#!/bin/sh
printf 'curl %s\n' "\$*" >>"\$STUB_LOG"
# The body goes where -o says (a GitHub fetch follows each redirect itself).
out=""; prev=""
for a in "\$@"; do
    [ "\$prev" = "-o" ] && out="\$a"
    prev="\$a"
done
for a in "\$@"; do
    if [ "\$a" = "$WANT_URL" ]; then
        if [ -n "\$out" ]; then cat "$WORK/manifest.json" >"\$out"; else cat "$WORK/manifest.json"; fi
        exit 0
    fi
done
echo "stub curl: refusing \$*" >&2
exit 22
EOF
chmod +x "$STUBS/uname" "$STUBS/curl"

# run <args...>: `k2 daemon install --dry-run --no-service <args>`; sets OUT, RC.
run() {
    : >"$LOG"
    set +e
    OUT="$(env -i PATH="$STUBS:/usr/bin:/bin" HOME="$H" STUB_LOG="$LOG" \
        "$K2" daemon install --dry-run --no-service "$@" 2>&1)"
    RC=$?
    set -e
}

for v in 0.46.7 v0.46.7; do
    echo "== --version $v =="
    run --version "$v"
    [ "$RC" -eq 0 ] && ok "$v: exit 0" || bad "$v: exit $RC (want 0)"
    # One request, for that URL, following no redirect on curl's own
    # (tests/cli/update_github_redirects.sh covers the redirects).
    n="$(grep -c . "$LOG" || true)"
    if [ "$n" = 1 ] && grep -q " $WANT_URL\$" "$LOG" && grep -q -- ' --no-location --proto =https ' "$LOG"; then
        ok "$v: asked for exactly $WANT_URL, https only, no curl -L"
    else
        bad "$v: the requests were not exactly $WANT_URL"; sed 's/^/      | /' "$LOG" >&2
    fi
    if grep -q '/download/vv' "$LOG"; then bad "$v: a vv URL was asked for"; else ok "$v: no vv URL"; fi
    has "$v: the dry run's manifest url" "$OUT" "  manifest url:   $WANT_URL"
    has "$v: the manifest's version" "$OUT" "  manifest ver:   0.46.7"
    has "$v: the requested version" "$OUT" "  requested ver:  0.46.7"
done

for v in 0.46.5 v0.46.5; do
    echo "== --version $v (older than the first release signed with the update keys) =="
    run --version "$v"
    [ "$RC" -eq 1 ] && ok "$v: exit 1" || bad "$v: exit $RC (want 1)"
    has "$v: says why" "$OUT" "Versions before 0.46.6 are signed with the retired update key"
    if [ -s "$LOG" ]; then bad "$v: sent a request:"; sed 's/^/      | /' "$LOG" >&2; else ok "$v: sent nothing"; fi
done

# 0.46.20: no --version reads K2's fixed feed (the k2-feed release), never
# releases/latest, and another product's manifest (0.47.0 is K5) is refused
# with its line. A file:// manifest stands in for the feed's answer.
echo "== no --version: the k2-feed manifest =="
FEED_URL="https://github.com/Alakazam-211/K2/releases/download/k2-feed/daemon-latest.json"
WANT_URL="$FEED_URL"
sed -i.bak "s#$(printf '%s' "https://github.com/Alakazam-211/K2/releases/download/v0.46.7/daemon-latest.json")#$FEED_URL#" "$STUBS/curl"
run
[ "$RC" -eq 0 ] && ok "feed: exit 0" || bad "feed: exit $RC (want 0)"
has "feed: the dry run's manifest url" "$OUT" "  manifest url:   $FEED_URL"
if grep -q 'releases/latest' "$LOG"; then bad "feed: asked releases/latest"; sed 's/^/      | /' "$LOG" >&2; else ok "feed: never asked releases/latest"; fi
for mv in 0.47.0 0.48.1 1.0.0; do
    echo "== another product's manifest ($mv) =="
    sed "s/0\.46\.7/$mv/g" "$WORK/manifest.json" >"$WORK/other.json"
    run --manifest-url "file://$WORK/other.json"
    [ "$RC" -eq 1 ] && ok "$mv: exit 1" || bad "$mv: exit $RC (want 1)"
    has "$mv: says why" "$OUT" "$mv is a different product (K5), not a K2 update: K2 installs only K2 updates. Use Upgrade to K5 instead."
    case "$OUT" in *"Dry run"*|*"manifest url:"*) bad "$mv: went on to the dry run"; printf '%s\n' "$OUT" | sed 's/^/      | /' >&2 ;; *) ok "$mv: stopped before the dry run" ;; esac
done
echo "== a K2 manifest through the same path (0.46.21) =="
sed "s/0\.46\.7/0.46.21/g" "$WORK/manifest.json" >"$WORK/k2.json"
run --manifest-url "file://$WORK/k2.json"
[ "$RC" -eq 0 ] && ok "0.46.21: exit 0" || { bad "0.46.21: exit $RC (want 0)"; printf '%s\n' "$OUT" | sed 's/^/      | /' >&2; }
has "0.46.21: the manifest's version" "$OUT" "  manifest ver:   0.46.21"

echo ""
echo "daemon_install_version_tag: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
