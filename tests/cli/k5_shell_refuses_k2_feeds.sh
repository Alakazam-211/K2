#!/usr/bin/env bash
# K5's copy of the shell CLI refuses every verb that downloads from K2's
# feeds; K2's copy runs them as before (the Steward, 12-03).
#
# The shell's `daemon install` and `update` (--app, --list) fetch from K2's
# release repo. K5 carries the shell (brand/k5's cli.no_bash is false) and
# shares K2's update keys, so a fallback to it would put K2's daemon on a
# K5 computer. Brand k5's copy (scripts/build-cli.sh --brand k5, the copy
# the k5 program embeds) refuses each of them with one line naming the k5
# command, exit 1, before any request. Brand k2's (cli/k2) is unchanged:
# each still asks K2's feed. Help, and `update --cli` (no download), are
# not refused in either.
#
# This is about the shell's own bytes, so it runs the two copies of the
# bash and never K5_CLI_UNDER_TEST. How: a curl stub first on PATH logs
# every call and refuses it. Hermetic: env -i, a temp HOME, no daemon, no
# network. Loud. Run with: bash tests/cli/k5_shell_refuses_k2_feeds.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
. "$ROOT/tests/cli/_cli_under_test.sh"
K2_SHELL="$CLI_BASH_SOURCE"

pass=0
fail=0
ok() { echo "  PASS: $1"; pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d -t k5-shell-feeds-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
STUBS="$WORK/stubs"
H="$WORK/home"
# Brand k5's runs get a fresh K5 machine's home (no ~/.k2: beside K2's home
# an undecided K5 holds every verb: crates/k5-cli/tests/shell_home_parity.rs).
H5="$WORK/home-k5"
LOG="$WORK/curl.log"
mkdir -p "$STUBS" "$H/.k2" "$H5"
cat >"$STUBS/curl" <<'EOF'
#!/bin/sh
printf 'curl %s\n' "$*" >>"$STUB_LOG"
echo "stub curl: refusing $*" >&2
exit 22
EOF
chmod +x "$STUBS/curl"

K5_SHELL="$WORK/k5-shell"
bash "$ROOT/scripts/build-cli.sh" --brand k5 --out "$K5_SHELL" >/dev/null
[ -x "$K5_SHELL" ] || { echo "FAIL: build-cli --brand k5 wrote no copy" >&2; exit 1; }
cmp -s "$K5_SHELL" "$K2_SHELL" && { echo "FAIL: brand k5's copy is cli/k2 byte for byte" >&2; exit 1; }
K2_COPY="$WORK/k2-shell"
bash "$ROOT/scripts/build-cli.sh" --brand k2 --out "$K2_COPY" >/dev/null
cmp -s "$K2_COPY" "$K2_SHELL" || { echo "FAIL: brand k2's copy is not cli/k2" >&2; exit 1; }
# Brand k2's `daemon install` checks the user record's home before its feed
# (_k5_home_guard), not $HOME: run cli/k2 with that home pinned to the temp
# one, or a computer switched to K5 stops it at exit 77 before any request.
. "$ROOT/tests/cli/_pin_real_home.sh"
pin_real_home_copy "$K2_SHELL" "$WORK/k2-shell-pinned"
K2_SHELL="$WORK/k2-shell-pinned"

LINE="Use the k5 command to install or update K5: this shell CLI doesn't download K5 or its daemon."

# run SHELL ARGS...: sets OUT (stdout and stderr) and RC; clears the log.
run() {
    local shell="$1"; shift
    : >"$LOG"
    set +e
    local home="$H"
    [ "$shell" = "$K5_SHELL" ] && home="$H5"
    OUT="$(env -i PATH="$STUBS:/usr/bin:/bin" HOME="$home" STUB_LOG="$LOG" bash "$shell" "$@" 2>&1)"
    RC=$?
    set -e
}
show() { printf '%s\n' "$OUT" | sed 's/^/      | /' >&2; }

FEED_VERBS=("daemon install" "update" "update --app" "update --list" "update --app --list")

echo "== brand k5's shell: every feed verb refuses, before any request =="
for verb in "${FEED_VERBS[@]}"; do
    # shellcheck disable=SC2086
    run "$K5_SHELL" $verb
    label="k5: $verb"
    [ "$RC" -eq 1 ] && ok "$label: exit 1" || { bad "$label: exit $RC (want 1)"; show; }
    [ "$OUT" = "$LINE" ] && ok "$label: the one line" || { bad "$label: not just the line"; show; }
    if [ -s "$LOG" ]; then bad "$label: sent a request"; sed 's/^/      | /' "$LOG" >&2; else ok "$label: sent nothing"; fi
done

echo "== brand k2's shell: every feed verb still asks K2's feed =="
for verb in "${FEED_VERBS[@]}"; do
    # shellcheck disable=SC2086
    run "$K2_SHELL" $verb
    label="k2: $verb"
    case "$OUT" in *"$LINE"*) bad "$label: refused like k5"; show ;; *) ok "$label: not refused" ;; esac
    if grep -q "https://github.com/AlakazamLabs/K5/releases/download/k2-feed/daemon-latest.json\|https://api.github.com/repos/AlakazamLabs/K5/releases" "$LOG"; then
        ok "$label: asked K2's feed"
    else
        bad "$label: never asked K2's feed"; show; sed 's/^/      | /' "$LOG" >&2
    fi
done

echo "== both: help and update --cli are not refused =="
for shell in "$K5_SHELL" "$K2_SHELL"; do
    name=k2; [ "$shell" = "$K5_SHELL" ] && name=k5
    for verb in "daemon install --help" "update --help" "update --cli"; do
        # shellcheck disable=SC2086
        run "$shell" $verb
        label="$name: $verb"
        case "$OUT" in *"$LINE"*) bad "$label: refused"; show ;; *) ok "$label: not refused" ;; esac
        if [ -s "$LOG" ]; then bad "$label: sent a request"; sed 's/^/      | /' "$LOG" >&2; else ok "$label: sent nothing"; fi
    done
done

echo ""
echo "k5_shell_refuses_k2_feeds: $pass passed, $fail failed"
[ "$fail" -eq 0 ]
