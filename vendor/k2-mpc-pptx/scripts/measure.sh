#!/bin/sh
# The pack's measurements: each #[ignore]d measurement test below, run alone in a release build
# (`--ignored --exact`, its figures printed with `--nocapture`), with the kit beside this repo as
# scripts/check.sh has it. Not a row of scripts/check.sh: a measurement asserts only what the
# test itself asserts, and its figures are read, not compared. Run on a node.
#
# Each run echoes its command and profile, and fails unless the test's own result line reads
# exactly 1 passed (a run of no test is no measurement). The script's exit is the runs' exit.
#
#   scripts/measure.sh     exit 0: every measurement ran and passed; non-zero: not
set -eu
cd "$(dirname "$0")/.."

# measure PACKAGE TEST-FILE TEST-NAME
measure() {
  echo "measure.sh: profile release: cargo test --release --locked -p $1 --test $2 -- --ignored --exact $3 --nocapture"
  if out=$(cargo test --release --locked -p "$1" --test "$2" -- --ignored --exact "$3" --nocapture 2>&1); then
    printf '%s\n' "$out"
  else
    printf '%s\n' "$out"
    echo "measure.sh: $3: FAILED (cargo test exited non-zero)"
    exit 1
  fi
  n=$(printf '%s\n' "$out" | grep -c '^test result: ok\. 1 passed; 0 failed; 0 ignored;' || true)
  if [ "$n" != 1 ]; then
    echo "measure.sh: $3: FAILED (not exactly one test result reading 1 passed)"
    exit 1
  fi
  echo "measure.sh: $3: 1 passed"
}

measure k2-mpc-pptx measure measure_heap_verb_p99_and_slide_show
echo "measure.sh: ok"
