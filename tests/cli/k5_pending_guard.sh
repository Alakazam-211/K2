#!/usr/bin/env bash
# The shell CLI's guard for the switch to K5 (PRD 11.2; T34/T44's CLI rows;
# the Steward's L3 review M1 and M3): _k5_pending_in counts anything at
# takeover-pending.json in ~/.k2 or ~/.k5 (fail closed); _k5_home_is_k5s
# counts only ~/.k2 as a link into the real ~/.k5, or no ~/.k2 beside a
# ~/.k5 folder, never a marker file alone; _k5_real_home ignores $HOME; and
# _k5_home_guard exits 77 in both cases and makes nothing.
# bash-only: reads cli/k2 as source.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_BASH_SOURCE"

T="$(cd "$(mktemp -d -t k2-k5-pending-XXXXXX)" && pwd -P)"
trap 'rm -rf "$T"' EXIT
pass=0
die() { echo "FAIL: $*" >&2; exit 1; }
ok() { pass=$((pass + 1)); }

for f in _k5_real_home _k5_pending_in _k5_home_is_k5s _k5_home_guard; do
    body="$(sed -n "/^$f()/,/^}/p" "$K2_CLI")"
    [ -n "$body" ] || die "no $f in cli/k2"
    eval "$body"
done
grep -q '^# >>> k5-bridge' "$K2_CLI" && grep -q '^# <<< k5-bridge' "$K2_CLI" || die "the strippable section's markers are missing"
ok

# Pending, fail closed: every shape counts.
n=0
for shape in file empty dir dangling k5-only; do
    n=$((n + 1)); h="$T/p$n"; mkdir -p "$h/.k2" "$h/.k5"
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

# K5's folder: a link into the real ~/.k5, or no ~/.k2 beside ~/.k5.
h="$T/moved"; mkdir -p "$h/.k5"; ln -s "$h/.k5" "$h/.k2"
_k5_home_is_k5s "$h" || die "a link into ~/.k5 isn't K5's folder"; ok
h="$T/k5only"; mkdir -p "$h/.k5"
_k5_home_is_k5s "$h" || die "no ~/.k2 beside ~/.k5 isn't K5's folder"; ok
[ ! -e "$h/.k2" ] || die "the check made ~/.k2"; ok
# Not K5's: a marker in a real ~/.k2 (forged or stray), a person's own
# link elsewhere, a fresh home, a ~/.k5 that is itself a link.
h="$T/forged"; mkdir -p "$h/.k2" "$h/.k5"
printf '{"marker":"k5-home-takeover","v":1,"owner":{"binary":"/opt/k5"}}' > "$h/.k2/takeover.json"
cp "$h/.k2/takeover.json" "$h/.k5/takeover.json"
if _k5_home_is_k5s "$h"; then die "a marker in a real ~/.k2 stops K2"; fi; ok
h="$T/ownlink"; mkdir -p "$h" "$T/disk"; ln -s "$T/disk" "$h/.k2"
if _k5_home_is_k5s "$h"; then die "a person's own link counts as K5's"; fi; ok
h="$T/fresh"; mkdir -p "$h"
if _k5_home_is_k5s "$h"; then die "a fresh home counts as K5's"; fi; ok
h="$T/k5link"; mkdir -p "$h" "$T/elsewhere"; ln -s "$T/elsewhere" "$h/.k5"; ln -s "$T/elsewhere" "$h/.k2"
if _k5_home_is_k5s "$h"; then die "a ~/.k5 link counts as K5's folder"; fi; ok

# The real home comes from the user record, not $HOME.
want="$(_k5_real_home)"
got="$(HOME="$T/not-home" K2_HOME="$T/not-home/.k2" _k5_real_home)"
[ "$want" = "$got" ] || die "_k5_real_home follows \$HOME ($want vs $got)"
case "$got" in "$T"*) die "_k5_real_home is the fake home" ;; esac
ok

# The guard: 77 with its line for a pending flag, then for K5's folder.
h="$T/guard"; mkdir -p "$h/.k2"; : > "$h/.k2/takeover-pending.json"
_k5_real_home() { printf '%s\n' "$h"; }
set +e
out="$( (_k5_home_guard) 2>&1)"; code=$?
set -e
[ "$code" = 77 ] || die "guard exit $code, not 77 ($out)"
case "$out" in *"switch to K5 is under way"*) ;; *) die "guard line: $out" ;; esac
ok
h="$T/moved"
set +e
out="$( (_k5_home_guard) 2>&1)"; code=$?
set -e
[ "$code" = 77 ] || die "moved: guard exit $code, not 77 ($out)"
case "$out" in *"home is K5's now"*) ;; *) die "moved: guard line: $out" ;; esac
ok
h="$T/forged"
( _k5_home_guard ) || die "a forged marker in a real ~/.k2 refused the start"
ok

echo "k5_pending_guard: $pass checks passed"
