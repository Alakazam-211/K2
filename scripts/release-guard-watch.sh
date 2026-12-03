#!/usr/bin/env bash
# release-guard-watch.sh — the second, independent daily guard on K2's
# update path (0.47.0 checklist H10; the Steward's item 3). bash 3.2.
#
# K2 Web's relwatch runs on the ops box; an outage there stops it, the
# cert watch and K2 Web's alert inbox together. This one runs from a K2
# heartbeat on the K2 workspace (rosson.k2.dev, later rosson-main) and
# checks the same things itself (scripts/k2-feed.sh watch):
#   - releases/latest is the last K2 release, published (installs before
#     0.46.20 read it; a K5 release must never become Latest);
#   - the k2-feed release is a prerelease and both its manifests name that
#     K2 release (0.46.20 and later read them);
#   - a K5 note on the feed, if any, verifies.
# It must be green before the first K5 release is published.
#
#   bash scripts/release-guard-watch.sh [--repo <owner/name>]
#
# On a failed check: a line in the person's Thread every run that fails
# (k2 thread <addr>), and a priority-1 fyi card (k2 tickets ask) once per
# distinct failure, so a standing failure doesn't stack cards. A check that
# couldn't run (GitHub's API or the network) alarms on the second run in a
# row, so a guard that can't look never reads as green. The state clears
# when everything passes.
#
# Env: K2_RELEASE_GUARD_STATE (default $HOME/.local/state/k2-release-guard:
# watch.log, last-fail, check-errors), K2_RELEASE_GUARD_THREAD (the Thread
# address, default k2), K2_RELEASE_REPO. The k2 calls run as the heartbeat's
# own session (its K2_* environment is kept).
# Exit: 0 green (or one run that couldn't check), 1 alarm raised, 2 usage.
# Tests: tests/packaging/release-guard-watch.sh.
set -uo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
STATE="${K2_RELEASE_GUARD_STATE:-$HOME/.local/state/k2-release-guard}"
THREAD="${K2_RELEASE_GUARD_THREAD:-k2}"
args=()
while [ $# -gt 0 ]; do
    case "$1" in
        --repo) [ $# -ge 2 ] || { echo "usage: release-guard-watch.sh [--repo <owner/name>]" >&2; exit 2; }; args+=(--repo "$2"); shift 2 ;;
        *) echo "usage: release-guard-watch.sh [--repo <owner/name>]" >&2; exit 2 ;;
    esac
done
mkdir -p "$STATE" || { echo "release-guard-watch: can't make $STATE" >&2; exit 1; }
now="$(date -u +%Y-%m-%dT%H:%M:%SZ)"

out="$(bash "$HERE/k2-feed.sh" watch ${args[@]+"${args[@]}"} 2>&1)"
rc=$?
printf '%s\n' "$out" | sed "s/^/$now	/" >>"$STATE/watch.log"
printf '%s\n' "$out"

# raise <one-line reason>: the Thread line every time, the card once per reason.
raise() {
    local why="$1"
    k2 thread "$THREAD" "Release guard FAILED (the daily check of K2's update path, from this workspace): $why. Until it's fixed, a K5 build could reach K2 installs. Re-run: bash scripts/release-guard-watch.sh" >/dev/null 2>&1 \
        || echo "release-guard-watch: the Thread line didn't go out (k2 thread $THREAD)" >&2
    if [ "$(cat "$STATE/last-fail" 2>/dev/null)" != "$why" ]; then
        if k2 tickets ask "Release guard: K2's update path check failed" --kind fyi --priority 1 \
            --body "$why. K2 installs follow releases/latest (before 0.46.20) and the k2-feed tag (0.46.20); until this is fixed a K5 build could reach them. From the K2 workspace's daily release guard (scripts/release-guard-watch.sh), beside K2 Web's relwatch." >/dev/null 2>&1; then
            printf '%s' "$why" >"$STATE/last-fail"
        else
            echo "release-guard-watch: the card didn't go out (k2 tickets ask); it is tried again next run" >&2
        fi
    fi
    echo "release-guard-watch: ALARM: $why" >&2
}

case "$rc" in
    0)
        rm -f "$STATE/last-fail" "$STATE/check-errors"
        echo "release-guard-watch: green"
        exit 0 ;;
    1)
        rm -f "$STATE/check-errors"
        raise "$(printf '%s\n' "$out" | grep '^FAIL:' | sed 's/^FAIL: //' | head -n 3 | tr '\n' ';' | sed 's/;$//; s/;/; /g')"
        exit 1 ;;
    3)
        n=$(( $(cat "$STATE/check-errors" 2>/dev/null || echo 0) + 1 ))
        echo "$n" >"$STATE/check-errors"
        if [ "$n" -ge 2 ]; then
            raise "the check couldn't run for $n runs in a row (GitHub's API or the network): $(printf '%s\n' "$out" | grep '^CHECK-ERROR:' | head -n 1 | sed 's/^CHECK-ERROR: //')"
            exit 1
        fi
        echo "release-guard-watch: couldn't check this run (1 in a row); the next failure alarms"
        exit 0 ;;
    *)
        raise "the check itself failed (k2-feed.sh watch exit $rc): $(printf '%s\n' "$out" | tail -n 1)"
        exit 1 ;;
esac
