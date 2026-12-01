#!/usr/bin/env bash
# K5's home-move boot hooks (lane L4: home_rewrite::at_boot and
# home_move::finish_after_ready) are linked only into a build that receives
# the switch (brand k5); brand k2 and every partner brand have none (the
# Steward's v2.4 review, rule 6).
#
#   l4-boot-symbols.sh <brand>=<path to k2-daemon>...
#   l4-boot-symbols.sh --self-test
#
# Each binary must exist and `nm` must read it: a missing file or an
# unreadable symbol table fails, so "0 symbols" always means a binary that
# was read. Brand k5 must have them; any other brand must not.
set -euo pipefail
export LC_ALL=C
PATTERN='home_rewrite7at_boot|home_move18finish_after_ready'

check() {
    local fail=0 pair brand bin n
    command -v nm >/dev/null || { echo "l4-boot-symbols: FAILED: no nm on this machine"; return 1; }
    [ $# -gt 0 ] || { echo "l4-boot-symbols: FAILED: no binaries given"; return 1; }
    for pair in "$@"; do
        brand="${pair%%=*}"
        bin="${pair#*=}"
        if [ ! -f "$bin" ]; then
            echo "l4-boot-symbols: FAILED: the $brand daemon $bin is missing"
            fail=1
            continue
        fi
        local syms
        if ! syms="$(nm "$bin" 2>/dev/null)" || [ -z "$syms" ]; then
            echo "l4-boot-symbols: FAILED: nm can't read the $brand daemon $bin"
            fail=1
            continue
        fi
        n="$(grep -c -E "$PATTERN" <<< "$syms" || true)"
        echo "L4 boot symbols in the $brand daemon ($bin): $n"
        case "$brand" in
            k5) [ "$n" -gt 0 ] || { echo "l4-boot-symbols: FAILED: brand k5 lacks the home move"; fail=1; } ;;
            *) [ "$n" -eq 0 ] || { echo "l4-boot-symbols: FAILED: brand $brand links the home move"; fail=1; } ;;
        esac
    done
    return $fail
}

if [ "${1:-}" = "--self-test" ]; then
    t="$(mktemp -d)"
    trap 'rm -rf "$t"' EXIT
    pass=0
    # A missing binary fails (it never counts as "0 symbols").
    if check "k2=$t/no-such-daemon" >/dev/null; then echo "l4-boot-symbols self-test: FAILED: a missing binary passed"; exit 1; fi
    pass=$((pass + 1))
    # A file nm can't read fails too.
    echo "not a program" > "$t/text"
    if check "xy=$t/text" >/dev/null; then echo "l4-boot-symbols self-test: FAILED: an unreadable file passed"; exit 1; fi
    pass=$((pass + 1))
    # No binaries at all fails.
    if check >/dev/null; then echo "l4-boot-symbols self-test: FAILED: no binaries passed"; exit 1; fi
    pass=$((pass + 1))
    echo "l4-boot-symbols self-test: $pass passed"
    exit 0
fi
check "$@"
