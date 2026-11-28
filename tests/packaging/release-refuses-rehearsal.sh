#!/usr/bin/env bash
# scripts/release.sh never runs with K5_REHEARSAL set (to any value, even
# empty): a rehearsal build is not for anyone. It refuses before anything
# else, for a release, a dry run and --gates-only alike. The bite: the same
# preamble with the refusal taken out goes on.
#   bash tests/packaging/release-refuses-rehearsal.sh
# Offline: release.sh stops at its first check, so nothing is built, locked
# or signed.
set -euo pipefail
HERE="$(cd "$(dirname "$0")/../.." && pwd)"
REL="$HERE/scripts/release.sh"
T="$(mktemp -d)"
trap 'rm -rf "$T"' EXIT
unset K5_REHEARSAL
pass=0
ok() { pass=$((pass + 1)); }
die() { echo "FAIL: $*" >&2; exit 1; }

for v in 1 0 yes ""; do
    for args in "0.0.0" "--dry-run 0.0.0" "--gates-only"; do
        rc=0
        # shellcheck disable=SC2086
        out="$(env K5_REHEARSAL="$v" bash "$REL" $args 2>&1)" || rc=$?
        [ "$rc" = 1 ] || die "K5_REHEARSAL='$v' release.sh $args: exit $rc, wanted 1: $out"
        [ "$out" = "ERROR: K5_REHEARSAL is set (${v:-empty}): a rehearsal build is not for anyone, and release.sh never runs with it. Unset it and run again." ] \
            || die "K5_REHEARSAL='$v' release.sh $args said more than its refusal (it ran something first): $out"
        ok
    done
done

# The refusal is release.sh's first check, right after set -euo pipefail.
first="$(grep -n -m1 -v -e '^#' -e '^$' "$REL" | cut -d: -f2-)"
[ "$first" = "set -euo pipefail" ] || die "release.sh does not start with set -euo pipefail: $first"; ok
second="$(sed -n '/^set -euo pipefail$/,$p' "$REL" | grep -v -e '^#' -e '^$' | sed -n 2p)"
[ "$second" = 'if [ -n "${K5_REHEARSAL+set}" ]; then' ] || die "release.sh's first check is not the rehearsal refusal: $second"; ok

# The bite: the preamble up to its first other check, with and without the
# refusal; without it the script goes on.
sed -n '1,/^if \[ "\${1:-}" = "--gates-only" \]; then$/p' "$REL" | sed '$d' > "$T/pre.sh"
printf 'echo REACHED\n' >> "$T/pre.sh"
rc=0; out="$(K5_REHEARSAL=1 bash "$T/pre.sh" 2>&1)" || rc=$?
[ "$rc" = 1 ] && [[ "$out" != *REACHED* ]] || die "the preamble with its refusal (rc $rc): $out"; ok
grep -c '^if \[ -n "\${K5_REHEARSAL+set}" \]; then$' "$T/pre.sh" | grep -qx 1 || die "the bite found no refusal line to take out"
sed 's/^if \[ -n "\${K5_REHEARSAL+set}" \]; then$/if false; then/' "$T/pre.sh" > "$T/bite.sh"
rc=0; out="$(K5_REHEARSAL=1 bash "$T/bite.sh" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [ "$out" = REACHED ] || die "bite: the preamble without its refusal did not go on (rc $rc): $out"; ok
rc=0; out="$(bash "$T/pre.sh" 2>&1)" || rc=$?
[ "$rc" = 0 ] && [ "$out" = REACHED ] || die "the preamble without K5_REHEARSAL (rc $rc): $out"; ok

echo "release-refuses-rehearsal: $pass passed"
