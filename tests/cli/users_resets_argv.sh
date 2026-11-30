#!/usr/bin/env bash
# 0.46.20 password resets, the CLI side: `k2 users reset-owner-password`
# takes the new password on stdin only (an argv password or one in the
# environment is refused before anything runs), needs --password-stdin, is
# for a Linux server's root only; `k2 users reset-link` needs a login.
#
# No daemon, no root helper, no real ~/.k2 (hermetic HOME, dead port).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
source "$SCRIPT_DIR/_hermetic_cli.sh"
hermetic_cli_env

fail() { echo "FAIL: $*" >&2; exit 1; }
[ -x "$K2" ] || fail "$K2 not found/executable"

OUT="$(mktemp -t k2-resets-XXXXXX)"
trap 'rm -f "$OUT"; hermetic_cli_cleanup' EXIT

# expect <code> <words> -- <command…>: the exit code and a phrase on stderr.
expect() {
    local want="$1" words="$2"; shift 3
    local rc=0
    "$@" </dev/null >"$OUT" 2>&1 || rc=$?
    [ "$rc" = "$want" ] || fail "$* exited $rc, want $want: $(cat "$OUT")"
    grep -qF -- "$words" "$OUT" || fail "$*: no '$words' in: $(cat "$OUT")"
}

# The password never rides argv.
expect 2 "stdin only" -- "$K2" users reset-owner-password rosa --password hunter22
expect 2 "stdin only" -- "$K2" users reset-owner-password rosa --password=hunter22 --password-stdin
expect 2 "stdin only" -- "$K2" users reset-owner-password rosa --pass hunter22
grep -qF hunter22 "$OUT" && fail "the refused password was echoed"
# --password-stdin is required, and so is a login.
expect 2 "Usage: sudo k2 users reset-owner-password" -- "$K2" users reset-owner-password rosa
expect 2 "Usage: sudo k2 users reset-owner-password" -- "$K2" users reset-owner-password --password-stdin
expect 2 "unexpected argument" -- "$K2" users reset-owner-password rosa extra --password-stdin
# Nor the environment.
for v in K2_PASSWORD K5_PASSWORD K2_NEW_PASSWORD K5_NEW_PASSWORD; do
    expect 2 "never used" -- env "$v=hunter22" "$K2" users reset-owner-password rosa --password-stdin
    grep -qF hunter22 "$OUT" && fail "the refused password was echoed ($v)"
done
# A Linux server's root only.
if [ "$(uname -s)" != "Linux" ]; then
    expect 2 "for a Linux server's root helper" -- "$K2" users reset-owner-password rosa --password-stdin
elif [ "$(id -u)" != "0" ]; then
    expect 3 "run it as root" -- "$K2" users reset-owner-password rosa --password-stdin
fi
# A reset link names a login.
expect 2 "Usage: k2 users reset-link" -- "$K2" users reset-link
expect 2 "unknown flag" -- "$K2" users reset-link mia --password x

echo "users_resets_argv: ok"
