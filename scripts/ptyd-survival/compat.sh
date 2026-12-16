#!/bin/bash
# k2-ptyd compatibility CI (prd-k2-ptyd-v1 P66, §12 item 15): HEAD's
# controllers against older hosts, and older controllers against HEAD's
# host, both ways, Linux and macOS.
#
#   scripts/ptyd-survival/compat.sh [--no-daemon] [REV...]   (default: v0.47.4 v0.47.5-rc.6)
#
# REV is a tag or a commit (K2 compute jobs have the history but no tags:
# pass the tags' commits, e.g. `$(git rev-parse 'v0.46.3^{commit}')`).
#
# For each REV, that release's k2-ptyd is built from its own source (the
# crate, the crates it has path dependencies on (kessel-pty, k2-brand),
# the brand files and tray icon k2-brand's build reads, and Cargo.lock, from `git archive`,
# built standalone in a temp dir; the repo is only read), with its tests.
# Then, the old host / new controller way:
#
# Steps 1, 2 and 5 use a 0.3.0 host's features (upgrade, holds): for a REV
# whose host is older they are skipped, said so in the result.
#
#  1. HEAD's host library tests (k2-ptyd's tests/ptyd.rs and fuzz_proto.rs:
#     handshake refusals with a wrong key or protocol, attach, holds,
#     upgrade and failed exec) run against REV's k2-ptyd binary.
#  2. HEAD's restart proof (tests/restart_k5.rs) runs against REV's
#     binary: a controller killed and replaced resumes the same child; its
#     upgrade scenario execs REV's running host into HEAD's binary in place.
#  3. (daemon) K2_PTYD_BIN=<REV's k2-ptyd>: every ptyd launch of HEAD's
#     daemon is the old binary. The restart, crash, adoption, heartbeat and
#     stop cases must all pass.
#  4. (daemon) The S7 upgrade case with the OLD ptyd already running
#     (agents in it) and HEAD's k2-ptyd as the daemon's binary, minimum
#     version raised: the daemon asks for an in-place upgrade (a 0.1.x
#     ptyd answers `unsupported`, and the daemon keeps it and adopts).
#
# and the new host / old controller way:
#
#  5. REV's own host library tests (its tests/ptyd.rs and fuzz_proto.rs,
#     built against REV's client code) run against HEAD's k2-ptyd binary.
#
# --no-daemon skips 3 and 4 (no k2-daemon build). Any handshake refusal,
# survival failure, unknown REV or build failure fails the run (exit != 0).
# Never touches the real ~/.k2, the keychain or a running daemon (every
# case uses scratch homes).
#
# Honours CARGO_TARGET_DIR (compute nodes set one).
set -euo pipefail
cd "$(dirname "$0")/../.."
for v in $(env | grep -E '^(K2_|K2SO_)' | cut -d= -f1); do unset "$v"; done
# Compute jobs start with an empty env; the daemon's shell sessions need one.
export SHELL="${SHELL:-/bin/bash}"
# A compute job's checkout belongs to another uid: let git read it.
g() { git -c safe.directory="$PWD" "$@"; }

daemon=1
revs=()
for a in "$@"; do
    case "$a" in
        --no-daemon) daemon=0 ;;
        *) revs+=("$a") ;;
    esac
done
[ ${#revs[@]} -gt 0 ] || revs=(v0.47.4 v0.47.5-rc.6)
target="${CARGO_TARGET_DIR:-$PWD/target}"
work="$(mktemp -d "${TMPDIR:-/tmp}/k2-ptyd-compat-XXXXXX")"
head_bin="$target/debug/k2-ptyd"
restore_head() { [ -f "$work/k2-ptyd-HEAD" ] && cp "$work/k2-ptyd-HEAD" "$head_bin"; rm -rf "$work"; }
trap restore_head EXIT

# test_exes <cargo --message-format=json output>: the integration test
# executables (kind "test") it built, one per line.
test_exes() {
    grep '"kind":\["test"\]' "$1" | sed -n 's/.*"executable":"\([^"]*\)".*/\1/p'
}

# run_suite <what> <exe…>: run each test executable; all must pass.
run_suite() {
    local what="$1"; shift
    local exe
    [ $# -gt 0 ] || { echo "FAIL: $what: no test executables" >&2; exit 1; }
    for exe in "$@"; do
        echo "   $(basename "$exe")"
        "$exe" 2>&1 | tail -25
    done
}

echo "== HEAD $(g rev-parse --short HEAD): building k2-ptyd, its tests and restart proof"
cargo build -p k2-ptyd --bins
head_ptyd="$work/k2-ptyd-HEAD"
cp "$head_bin" "$head_ptyd"
cargo test -p k2-ptyd --no-run --message-format=json > "$work/head-tests.json"
# (No mapfile: macOS ships bash 3.2.)
head_lib_tests=()
while IFS= read -r l; do head_lib_tests+=("$l"); done < <(test_exes "$work/head-tests.json" | grep -E '/(ptyd|fuzz_proto)-[0-9a-f]+$')
restart_k5=$(test_exes "$work/head-tests.json" | grep -E '/restart_k5-[0-9a-f]+$' || true)
[ -n "$restart_k5" ] || { echo "FAIL: HEAD has no restart_k5 test" >&2; exit 1; }
if [ "$daemon" = 1 ]; then
    cargo test -p k2-daemon --test ptyd_survival_integration --no-run
fi

upgrade_test=a_restart_upgrades_an_old_ptyd_in_place_or_keeps_one_that_cannot
results=()
for rev in "${revs[@]}"; do
    commit=$(g rev-parse -q --verify "$rev^{commit}") || { echo "FAIL: $rev is not in this repo (git fetch --tags)" >&2; exit 1; }
    tag="${commit:0:10}"
    src="$work/src-$tag"
    mkdir -p "$src"
    # The crate, the crates it names by path (one level: kessel-pty and
    # k2-brand have none of their own), and what k2-brand's build reads.
    deps=$(g show "$commit:crates/k2-ptyd/Cargo.toml" | sed -n 's/^[A-Za-z0-9_-]* *= *{ *path *= *"\.\.\/\([^"]*\)".*/\1/p')
    paths=(crates/k2-ptyd Cargo.lock)
    for d in $deps; do paths+=("crates/$d"); done
    # k2-brand's build reads the brand file and the default tray icon.
    case " $(echo $deps) " in
        *" k2-brand "*)
            for extra in brand resources/tray-icon.png; do
                if g cat-file -e "$commit:$extra" 2>/dev/null; then paths+=("$extra"); fi
            done
            ;;
    esac
    g archive "$commit" "${paths[@]}" | tar -x -C "$src"
    crate="$src/crates/k2-ptyd"
    # Standalone: detach from the workspace, keep the release's dependency pins.
    printf '\n[workspace]\n' >> "$crate/Cargo.toml"
    cp "$src/Cargo.lock" "$crate/Cargo.lock"
    tdir="$work/target-$tag"
    CARGO_TARGET_DIR="$tdir" cargo build --manifest-path "$crate/Cargo.toml" --bins
    CARGO_TARGET_DIR="$tdir" cargo test --manifest-path "$crate/Cargo.toml" --no-run --message-format=json > "$work/tests-$tag.json"
    rev_lib_tests=()
    while IFS= read -r l; do rev_lib_tests+=("$l"); done < <(test_exes "$work/tests-$tag.json" | grep -E '/(ptyd|fuzz_proto)-[0-9a-f]+$')
    old="$work/k2-ptyd-$tag"
    cp "$tdir/debug/k2-ptyd" "$old"
    echo "== $rev ($tag, path deps: $(echo $deps)): $("$old" --version) vs HEAD $("$head_ptyd" --version)"

    old_version=$("$old" --version | awk '{print $2}')
    lib_cases=1
    case "$old_version" in 0.0.*|0.1.*|0.2.*) lib_cases=0 ;; esac
    if [ "$lib_cases" = 1 ]; then
        echo "-- $rev 1: HEAD's host library tests against $rev's host"
        cp "$old" "$head_bin"
        run_suite "$rev 1" ${head_lib_tests[@]+"${head_lib_tests[@]}"}
        cp "$head_ptyd" "$head_bin"

        echo "-- $rev 2: HEAD's restart proof against $rev's host, upgraded in place to HEAD's"
        RESTART_PTYD_BIN="$old" RESTART_UPGRADE_TO="$head_ptyd" "$restart_k5" 2>&1 | tail -25
    else
        echo "-- $rev 1, 2: skipped (host $old_version predates 0.3.0)"
    fi

    if [ "$daemon" = 1 ]; then
        echo "-- $rev 3: HEAD daemon, every ptyd launch is $rev's"
        K2_PTYD_BIN="$old" cargo test -p k2-daemon --test ptyd_survival_integration -- --skip "$upgrade_test" 2>&1 | tee "$work/survival-$tag.log"
        # Every survival case but the upgrade one (the harness grows; the
        # count isn't fixed). pipefail already failed the run on a red test.
        grep -qE "test result: ok\. [1-9][0-9]* passed; 0 failed" "$work/survival-$tag.log" || { echo "FAIL: $rev: the survival cases did not pass" >&2; exit 1; }
        echo "-- $rev 4: $rev's ptyd already running, HEAD's k2-ptyd as the daemon's binary, upgrade asked"
        K2_PTYD_BIN="$head_ptyd" K2_PTYD_PRELAUNCH_BIN="$old" \
            cargo test -p k2-daemon --test ptyd_survival_integration -- "$upgrade_test" --exact 2>&1 | tee "$work/upgrade-$tag.log"
        grep -q "test result: ok. 1 passed" "$work/upgrade-$tag.log" || { echo "FAIL: $rev: the upgrade case did not pass" >&2; exit 1; }
    fi

    if [ "$lib_cases" = 1 ]; then
        echo "-- $rev 5: $rev's host library tests (its own client code) against HEAD's host"
        cp "$head_ptyd" "$tdir/debug/k2-ptyd"
        run_suite "$rev 5" ${rev_lib_tests[@]+"${rev_lib_tests[@]}"}
        cp "$old" "$tdir/debug/k2-ptyd"
    fi

    results+=("ok: HEAD and $rev ($tag, $("$old" --version)) both ways$([ "$daemon" = 1 ] || echo ", without the daemon cases")$([ "$lib_cases" = 1 ] || echo ", daemon cases only (host predates 0.3.0)")")
done

echo "== P66 compatibility ($(uname -s) $(uname -m)):"
printf '%s\n' "${results[@]}"
