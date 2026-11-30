#!/usr/bin/env bash
# The shell CLI's pending refusal (the switch to K5, PRD 11.2; T34/T44's
# CLI rows): _k5_pending_in counts anything at takeover-pending.json in
# ~/.k2 or ~/.k5 (fail closed), _k5_real_home ignores $HOME, and
# _k5_home_guard exits 77 on a pending flag before any marker read.
# bash-only: reads cli/k2 as source.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_BASH_SOURCE"

T="$(cd "$(mktemp -d -t k2-k5-pending-XXXXXX)" && pwd -P)"
trap 'rm -rf "$T"' EXIT
pass=0
die() { echo "FAIL: $*" >&2; exit 1; }
ok() { pass=$((pass + 1)); }

for f in _k5_real_home _k5_pending_in _k5_home_guard; do
    body="$(sed -n "/^$f()/,/^}/p" "$K2_CLI")"
    [ -n "$body" ] || die "no $f in cli/k2"
    eval "$body"
done

# Fail closed: every shape counts.
n=0
for shape in file empty dir dangling k5-only; do
    n=$((n + 1)); h="$T/h$n"; mkdir -p "$h/.k2" "$h/.k5"
    case "$shape" in
        file) printf '{"marker":"k5-takeover-pending","v":1}' > "$h/.k2/takeover-pending.json" ;;
        empty) : > "$h/.k2/takeover-pending.json" ;;
        dir) mkdir "$h/.k2/takeover-pending.json" ;;
        dangling) ln -s /nonexistent/flag "$h/.k2/takeover-pending.json" ;;
        k5-only) printf x > "$h/.k5/takeover-pending.json" ;;
    esac
    _k5_pending_in "$h" || die "$shape: not pending"
    ok
done
h="$T/clean"; mkdir -p "$h/.k2"
if _k5_pending_in "$h"; then die "a clean home is pending"; fi
ok

# The real home comes from the user record, not $HOME.
want="$(_k5_real_home)"
got="$(HOME="$T/not-home" K2_HOME="$T/not-home/.k2" _k5_real_home)"
[ "$want" = "$got" ] || die "_k5_real_home follows \$HOME ($want vs $got)"
case "$got" in "$T"*) die "_k5_real_home is the fake home" ;; esac
ok

# The guard: with a pending flag in the real home it exits 77 first. The
# real home can't be faked here, so stand in for its lookup.
h="$T/guard"; mkdir -p "$h/.k2"; : > "$h/.k2/takeover-pending.json"
_k5_real_home() { printf '%s\n' "$h"; }
_k5_home_owner() { die "the marker was read before the pending check"; }
_k5_daemon_program() { echo /nonexistent; }
set +e
out="$( (_k5_home_guard) 2>&1)"; code=$?
set -e
[ "$code" = 77 ] || die "guard exit $code, not 77 ($out)"
case "$out" in *"switch to K5 is under way"*) ;; *) die "guard line: $out" ;; esac
ok

echo "k5_pending_guard: $pass checks passed"
