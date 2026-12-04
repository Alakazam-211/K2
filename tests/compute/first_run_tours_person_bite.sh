#!/usr/bin/env bash
# The guided tours' person check has teeth: the end-to-end tests in
# crates/k2-daemon/src/first_run_tours_e2e_tests.rs pass on this checkout,
# and fail when the tours read leaks another person's rows.
#
#   cargo build -p k2-ptyd --bins
#   bash tests/compute/first_run_tours_person_bite.sh [real|bitten|both]
#   k2 compute run --sha <c> --os linux --mem 40G -- bash -c 'cargo build -p k2-ptyd --bins && bash tests/compute/first_run_tours_person_bite.sh'
#
# real    the tests on this checkout: they must pass.
# bitten  a copy of this commit (git archive, so a read-only git index on
#         the node is never touched) whose `first_run::load_tours` reads
#         every person's rows (`WHERE person_key = ?1 OR 1 = 1`): the
#         Member test must fail on a test assertion, not on the build.
# Each prints an RC line (0: as expected); the script exits 1 if any is not.
set -o pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
MODE="${1:-both}"
FILTER='test(first_run_tours_e2e)'
MEMBER_TEST='first_run_tours_e2e_a_member_reads_and_writes_only_their_own_person'
FAIL=0
rc_line() { # name rc [why]
    echo "RC $1=$2${3:+ ($3)}"
    [ "$2" = 0 ] || FAIL=1
}

run_tests() { # dir log
    (cd "$1" && cargo nextest run -p k2-daemon --no-fail-fast --hide-progress-bar --status-level fail --final-status-level fail -E "$FILTER") >"$2" 2>&1
}

if [ "$MODE" = real ] || [ "$MODE" = both ]; then
    LOG="$(mktemp "${TMPDIR:-/tmp}/tours-real.XXXXXX")"
    run_tests "$ROOT" "$LOG"; rc=$?
    grep -E '^\s*(Summary|FAIL|PASS) ' "$LOG" | tail -n 8
    if [ "$rc" = 0 ] && grep -qE 'Summary .* [1-9][0-9]* tests? run: [0-9]+ passed' "$LOG"; then
        rc_line real 0 "the tests pass on the real read"
    else
        tail -n 60 "$LOG"
        rc_line real 1 "the tests did not pass on the real read (nextest exit $rc)"
    fi
fi

if [ "$MODE" = bitten ] || [ "$MODE" = both ]; then
    W="$(mktemp -d "${TMPDIR:-/tmp}/tours-bite.XXXXXX")"
    mkdir -p "$W/src"
    (cd "$ROOT" && git archive HEAD) | tar -x -C "$W/src"
    F="$W/src/crates/k2-core/src/first_run.rs"
    OLD='finished_at FROM first_run_tour WHERE person_key = ?1",'
    NEW='finished_at FROM first_run_tour WHERE person_key = ?1 OR 1 = 1",'
    n="$(grep -cF "$OLD" "$F")"
    if [ "$n" != 1 ]; then
        rc_line bitten 1 "the read to break is not there once (found $n)"
    else
        python3 - "$F" "$OLD" "$NEW" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
open(p, "w").write(s.replace(old, new))
PY
        grep -nF "$NEW" "$F"
        LOG="$W/bitten.log"
        run_tests "$W/src" "$LOG"; rc=$?
        grep -E '^\s*(Summary|FAIL|PASS) ' "$LOG" | tail -n 8
        grep -m1 -E "panicked at|assertion" "$LOG" || true
        if [ "$rc" != 0 ] && grep -qE "FAIL .*${MEMBER_TEST}" "$LOG"; then
            rc_line bitten 0 "the Member test fails on the leaking read"
        else
            tail -n 60 "$LOG"
            rc_line bitten 1 "the leaking read was not caught (nextest exit $rc)"
        fi
    fi
fi

echo "RC overall=$FAIL"
exit "$FAIL"
