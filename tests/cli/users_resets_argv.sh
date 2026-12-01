#!/usr/bin/env bash
# 0.46.20 password resets, the CLI side: `k2 users reset-owner-password`
# never takes a password (argv, stdin flag) and never runs as root: it
# prints the root helper's own command. `k2 users reset-link` needs a
# login.
#
# No daemon, no real ~/.k2 (hermetic HOME, dead port).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
source "$SCRIPT_DIR/_hermetic_cli.sh"
hermetic_cli_env

fail() { echo "FAIL: $*" >&2; exit 1; }
[ -x "$K2" ] || fail "$K2 not found/executable"

OUT="$(mktemp -t k2-resets-XXXXXX)"
trap 'rm -f "$OUT"; hermetic_cli_cleanup' EXIT

# expect <code> <words> -- <command…>: the exit code and a phrase in the output.
expect() {
    local want="$1" words="$2"; shift 3
    local rc=0
    "$@" </dev/null >"$OUT" 2>&1 || rc=$?
    [ "$rc" = "$want" ] || fail "$* exited $rc, want $want: $(cat "$OUT")"
    grep -qF -- "$words" "$OUT" || fail "$*: no '$words' in: $(cat "$OUT")"
}

# k2 never takes the password, on argv or as a stdin flag.
for flag in "--password hunter22" "--password=hunter22" "--pass hunter22" "--password-stdin"; do
    # shellcheck disable=SC2086  # the flag and its value are two words
    expect 2 "this command never takes the password" -- "$K2" users reset-owner-password rosa $flag
    grep -qF hunter22 "$OUT" && fail "the refused password was echoed ($flag)"
done
expect 2 "Usage: k2 users reset-owner-password <login>" -- "$K2" users reset-owner-password
expect 2 "unexpected argument" -- "$K2" users reset-owner-password rosa extra
# Never as root; on a Linux server it prints the root helper's command.
if [ "$(id -u)" = "0" ]; then
    expect 2 "do not run this CLI with sudo" -- "$K2" users reset-owner-password rosa
elif [ "$(uname -s)" != "Linux" ]; then
    expect 2 "for a Linux server's root helper" -- "$K2" users reset-owner-password rosa
elif [ ! -x /usr/local/libexec/k2-root-helper ] && [ ! -x /usr/lib/k2/k2-root-helper ]; then
    expect 1 "this server has no root helper" -- "$K2" users reset-owner-password rosa
else
    rc=0
    "$K2" users reset-owner-password rosa </dev/null >"$OUT" 2>&1 || rc=$?
    case "$rc" in
        0) grep -qF "reset-owner-password rosa" "$OUT" || fail "no root command printed: $(cat "$OUT")"
           grep -qE "^  sudo /usr/(local/libexec|lib/k2)/k2-root-helper reset-owner-password rosa$" "$OUT" || fail "the command isn't the root helper's: $(cat "$OUT")" ;;
        3) grep -qF "too old for an owner reset; update it" "$OUT" || fail "exit 3 without the too-old words: $(cat "$OUT")" ;;
        *) fail "reset-owner-password exited $rc: $(cat "$OUT")" ;;
    esac
fi
# A reset link names a login.
expect 2 "Usage: k2 users reset-link" -- "$K2" users reset-link
expect 2 "unknown flag" -- "$K2" users reset-link mia --password x

echo "users_resets_argv: ok"
