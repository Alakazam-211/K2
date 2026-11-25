#!/usr/bin/env bash
# A k2-ptyd left running by a test, found without ps or pgrep (a macOS
# compute job's sandbox refuses both).
#
#   mac-leftover-ptyd.sh mark FILE              note the start: the check
#                                               reads only pid files newer
#   mac-leftover-ptyd.sh check [--since FILE] [--expect]
#   mac-leftover-ptyd.sh bite K2_PTYD           the check must catch a real
#                                               k2-ptyd left running, then
#                                               come back clean once it ends
#
# Every k2-ptyd writes its pid into <its K2 home>/run/ptyd/lock, and a
# test's K2 home is under /tmp or $TMPDIR. `check` finds each such pid
# file (newer than FILE, with --since) and probes its pid with `kill -0`.
# It fails, naming the reason, when:
#   - a pid still lives: a k2-ptyd outlived the tests;
#   - find fails for any reason but "Permission denied";
#   - a pid file holds no pid;
#   - the probe answers anything but "No such process" (a pid it may not
#     signal is not a gone one);
#   - with --expect, no pid file is found at all (the tests start
#     k2-ptyd, so the check would be looking in the wrong place).
# Where it looks: K2_LEFTOVER_PTYD_DIRS (space-separated; tests set it),
# else /tmp and $TMPDIR.
#
# `bite` starts K2_PTYD from a temp home under /tmp, requires `check` to
# FAIL naming it, ends it, requires `check` to pass, and removes the home.
set -euo pipefail

dirs() {
    if [ -n "${K2_LEFTOVER_PTYD_DIRS:-}" ]; then
        # shellcheck disable=SC2086 # a list on purpose
        printf '%s\n' $K2_LEFTOVER_PTYD_DIRS
    else
        printf '%s\n' /tmp/ "${TMPDIR:-/tmp}/"
    fi
}

# 0: gone; 1: alive; exits 1 when it can't tell.
probe() {
    local err
    if err=$(kill -0 "$1" 2>&1); then return 1; fi
    case "$err" in *"No such process"*) return 0 ;; esac
    echo "mac-leftover-ptyd: FAILED: cannot tell whether pid $1 lives: ${err:-no answer}" >&2
    exit 1
}

check() {
    local since="" expect=0 work rc=0 f pid n=0 left=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --since) since="${2:?--since needs a file}"; shift ;;
            --expect) expect=1 ;;
            *) echo "usage: mac-leftover-ptyd.sh check [--since FILE] [--expect]" >&2; exit 2 ;;
        esac
        shift
    done
    if [ -n "$since" ] && [ ! -f "$since" ]; then
        echo "mac-leftover-ptyd: FAILED: no start mark at $since" >&2
        exit 1
    fi
    work="$(mktemp -d)"
    # shellcheck disable=SC2046 # one argument per directory
    find $(dirs) -maxdepth 6 -path '*/run/ptyd/lock' -type f ${since:+-newer "$since"} > "$work/found" 2> "$work/err" || rc=$?
    if [ "$rc" -ne 0 ] && grep -v "Permission denied" "$work/err" | grep -q .; then
        echo "mac-leftover-ptyd: FAILED: could not search for k2-ptyd pid files (find exit $rc):" >&2
        grep -v "Permission denied" "$work/err" >&2
        rm -rf "$work"
        exit 1
    fi
    sort -u "$work/found" | sed '/^$/d' > "$work/locks"
    while read -r f; do
        n=$((n + 1))
        pid="$(tr -dc '0-9' < "$f")"
        if [ -z "$pid" ]; then
            echo "mac-leftover-ptyd: FAILED: $f holds no pid" >&2
            rm -rf "$work"
            exit 1
        fi
        if ! probe "$pid"; then
            echo "mac-leftover-ptyd: LEFT RUNNING: k2-ptyd pid $pid ($f)" >&2
            left=$((left + 1))
        fi
    done < "$work/locks"
    rm -rf "$work"
    if [ "$expect" = 1 ] && [ "$n" = 0 ]; then
        echo "mac-leftover-ptyd: FAILED: no k2-ptyd pid file found, though the tests start k2-ptyd: the check cannot see the test homes (looked in: $(dirs | tr '\n' ' '))" >&2
        exit 1
    fi
    if [ "$left" -gt 0 ]; then
        echo "mac-leftover-ptyd: FAILED: $left k2-ptyd outlived the tests ($n pid files checked)" >&2
        exit 1
    fi
    echo "mac-leftover-ptyd: ok ($n k2-ptyd pid files checked, none left running)"
}

bite() {
    local ptyd="${1:?usage: mac-leftover-ptyd.sh bite K2_PTYD}" home mark out pid i rc=0
    [ -x "$ptyd" ] || { echo "mac-leftover-ptyd: bite: no k2-ptyd program at $ptyd" >&2; exit 2; }
    home="$(mktemp -d /tmp/k2-leftover-bite.XXXXXX)"
    mark="$home/start.mark"
    touch "$mark"
    perl -e 'my $t = time - 2; utime($t, $t, $ARGV[0]) or die "utime: $!\n"' "$mark"
    mkdir -p "$home/.k2/bin/ptyd/bite"
    cp "$ptyd" "$home/.k2/bin/ptyd/bite/k2-ptyd"
    K2_HOME="$home/.k2" "$home/.k2/bin/ptyd/bite/k2-ptyd" --launch < /dev/null > /dev/null 2> "$home/launch.err" || {
        cat "$home/launch.err" >&2
        echo "mac-leftover-ptyd: bite: FAILED: its k2-ptyd did not start" >&2
        exit 1
    }
    for i in $(seq 1 100); do [ -s "$home/.k2/run/ptyd/lock" ] && break; sleep 0.1; done
    pid="$(tr -dc '0-9' < "$home/.k2/run/ptyd/lock" 2>/dev/null || true)"
    [ -n "$pid" ] || { echo "mac-leftover-ptyd: bite: FAILED: its k2-ptyd wrote no pid file" >&2; exit 1; }
    echo "mac-leftover-ptyd: bite: a k2-ptyd left running from $home (pid $pid)"
    out="$(K2_LEFTOVER_PTYD_DIRS=/tmp/ check --since "$mark" --expect 2>&1)" || rc=$?
    echo "$out"
    if [ "$rc" = 0 ] || ! echo "$out" | grep -q "LEFT RUNNING: k2-ptyd pid $pid "; then
        kill "$pid" 2>/dev/null || true
        echo "mac-leftover-ptyd: bite: FAILED: the check did not catch it (exit $rc)" >&2
        exit 1
    fi
    echo "mac-leftover-ptyd: bite: the check fails, as it must (exit $rc)"
    kill "$pid"
    for i in $(seq 1 100); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
    if kill -0 "$pid" 2>/dev/null; then
        kill -9 "$pid" 2>/dev/null || true
        echo "mac-leftover-ptyd: bite: FAILED: its k2-ptyd ignored SIGTERM" >&2
        exit 1
    fi
    K2_LEFTOVER_PTYD_DIRS=/tmp/ check --since "$mark" --expect
    echo "mac-leftover-ptyd: bite: clean once it ended"
    rm -rf "$home"
    [ ! -e "$home" ] || { echo "mac-leftover-ptyd: bite: FAILED: could not remove $home" >&2; exit 1; }
    echo "mac-leftover-ptyd: bite: ok"
}

case "${1-}" in
    mark) [ $# = 2 ] || { echo "usage: mac-leftover-ptyd.sh mark FILE" >&2; exit 2; }
        # Two seconds back, so a pid file written in the same second as the
        # mark (a file system with whole-second times) is still newer.
        touch "$2"
        perl -e 'my $t = time - 2; utime($t, $t, $ARGV[0]) or die "utime: $!\n"' "$2" ;;
    check) shift; check "$@" ;;
    bite) [ $# = 2 ] || { echo "usage: mac-leftover-ptyd.sh bite K2_PTYD" >&2; exit 2; }
        bite "$2" ;;
    *) echo "usage: mac-leftover-ptyd.sh mark FILE | check [--since FILE] [--expect] | bite K2_PTYD" >&2; exit 2 ;;
esac
