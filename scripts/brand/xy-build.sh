#!/usr/bin/env bash
# The xy build: the CI brand (brand/xy) built and judged, so a build for a
# brand other than ours can prove no other name is left in what it prints.
#
#   bash scripts/brand/xy-build.sh
#
# 0. The name policy on brand/xy (scripts/brand.sh lint).
# 1. cargo check of the workspace's crates (rust-check's list, and the k5
#    binary) with K2_BRAND_DIR=brand/xy, every target, -D warnings.
#    Then k2-brand's tests and k2-client's hosts, brand and host golden
#    tests (cargo test) for xy: the hosts and the release and update URLs
#    follow the brand file, and so do the account database bases (xy
#    lists none: no default, and no served base taken). Then the Connect
#    rules for a brand that isn't
#    ours (the `brand_rule_` tests of k2-core and the daemon, and the host
#    goldens of k2-node and the daemon): it refuses any names entry
#    outside its own box zone, k2.dev above all; it never asks the legacy
#    tunnel certificate; a peer's bare label means its own zone, and a
#    full host is dialed as given; its air-gap refusal names its own zone;
#    and it sends no bearer to a federation peer.
# 2. cargo build of every program a brand's Linux build ships, for xy
#    (scripts/brand/shipped-bins-linux.txt): k5's pages and its --schema
#    are rewritten to the command xy when building (crates/k5-cli/build.rs),
#    the marked ones carry the xy brand mark
#    (scripts/brand/check-brand-mark.py), and none carries the shell CLI
#    (brand/xy says cli.no_bash = true; scripts/brand/check-no-bash.py
#    --bins, which refuses a listed program that is not there). The bite:
#    k5, the root helper and the daemon built from a copy of brand/xy that
#    says no_bash = false carry it, each its own way, and the check finds
#    each: k5's gzip member and its BLAKE3, the root helper's raw deflate
#    copy and its sha256, the daemon's plain text. XY_BASH_BITE=0 leaves
#    this bite out (it says so). None holds the switch to K5's words or a
#    test-rig marker either (tests/packaging/bridge-release-strings.sh).
# 3. What that binary prints for every help and study form
#    (scripts/brand/collect-outputs.sh), read by the three output judges
#    (scripts/brand/output-judges.py). Every form must print, less the rows
#    named in scripts/brand/collect-outputs-unprinted.txt: the count must
#    match exactly.
#    Its update family names its own feed's host in its error lines,
#    never GitHub (scripts/brand/check-update-output.sh).
# 4. A bite: the same corpus with `Run k2 msg k2 hi` planted fails judges a
#    and b, with `XY` planted fails judge c, with an unfilled `{cli}` slot
#    planted fails judge d (an unfilled `{company}` too), with our sign-in
#    name planted fails judges e and f (it says K2), and with our product,
#    zone and company in prose planted fails judge f (each on its own line,
#    so every name is proved). In a study page too: K2, our home folder
#    (~/.k2) and non-K2 in its prose fail judge f, a bare k2 that ends a
#    wrapped line before a verb fails judges a and b, and the product
#    alone at a line's start before a verb fails judge c. And
#    collect-outputs with the token and the
#    port planted in ~/.k2 (not xy's own home) fails on the count.
# 5. The k2.dev report (scripts/brand/k2dev-report.py, its classes in
#    scripts/brand/k2dev-classes.tsv): every k2.dev string in the corpus,
#    contacted or an identifier, visible or hidden, and the keep file's
#    k2.dev rows by number, written to the corpus as k2dev-report.txt, its
#    summary in an M line. K2DEV_RULE=report (the default) never fails;
#    K2DEV_RULE=block fails on any contacted, visible or unclassified one.
# 6. No MPL-covered file was written or changed by any of it
#    (scripts/brand/check-no-mpl-touch.py, its list in
#    scripts/brand/mpl-files.tsv): recorded before step 1 at this commit,
#    checked last from a copy taken then, with every crate rustc compiled
#    (the xy target's dep-info) proved, and the MPL crates this build uses
#    required among them.
#
# The target folder (K2's ruling): the xy build gets a folder of its own,
# made for this run under the node's temp directory ($TMPDIR), never the
# shared cache and never a folder in $CARGO_TARGET_DIR. It starts cold, so
# the free space there is checked first: under XY_MIN_FREE_GB (default 40)
# nothing is built and the run fails with a line asking to resubmit on a
# node with more free disk. The folder is removed on every way out, with an
# M line that says so.
#
# XY_BUILD_OUT=<folder>: also write the review files there before the
# judges run (the corpus as corpus.tgz, the debt rows the judges would
# ask for as xy-debt.txt, the forms that fell through), and the k2.dev
# report (k2dev-report.txt) once it is made.
# Runs cargo and the CLI: on K2 Compute (Linux) only.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
# Each step ends with an M line, "M xy step <n>=<rc> (<min> min): <name>",
# so a run cut short still shows how far it got.
STEP_N=0 STEP_NAME="" STEP_AT=$SECONDS
step_done() { [ "$STEP_N" = 0 ] || echo "M xy step $STEP_N=$1 ($(( (SECONDS - STEP_AT) / 60 )) min): $STEP_NAME"; }
step() { step_done 0; STEP_N=$((STEP_N + 1)) STEP_NAME="$*" STEP_AT=$SECONDS; echo ""; echo "── xy build: $* ──"; }

export RUSTFLAGS="${RUSTFLAGS:--D warnings}"
export K2_BRAND_DIR=brand/xy
XY_MIN_FREE_GB="${XY_MIN_FREE_GB:-40}"

step "the xy brand's names pass the name policy"
bash scripts/brand.sh lint brand/xy

# Free disk for the xy folder, before anything builds.
XY_PARENT="${TMPDIR:-/tmp}"
free_gb="$(df -Pk "$XY_PARENT" | awk 'NR == 2 { print int($4 / 1048576) }')"
echo "M xy target: ${free_gb:-unknown} GB free under $XY_PARENT (want $XY_MIN_FREE_GB)"
if [ -z "$free_gb" ] || [ "$free_gb" -lt "$XY_MIN_FREE_GB" ]; then
    echo "M xy build=1 failed: [disk: ${free_gb:-unknown} GB free under $XY_PARENT, want $XY_MIN_FREE_GB; nothing was built; resubmit on a node with more free disk, never in the shared folder]"
    exit 1
fi
XY_TARGET="$(mktemp -d "$XY_PARENT/k2-xy-build.XXXXXX")"
W="$(mktemp -d "$XY_PARENT/k2-xy-corpus.XXXXXX")"
# Its size is printed before it goes, and over XY_MAX_TARGET_GB (default
# 50) the run fails even when everything passed: a job of ours once drained
# a node's disk, and the xy folder must stay well under that node's
# budget. Debug builds here carry no debuginfo (CARGO_PROFILE_DEV_DEBUG=0),
# which the checks don't read and which is most of a debug build's size.
XY_MAX_TARGET_GB="${XY_MAX_TARGET_GB:-50}"
cleanup() {
    local rc=$? kb
    step_done "$rc"
    kb="$(du -sk "$XY_TARGET" 2>/dev/null | awk '{ print $1 }')"
    echo "M xy target size: $(du -sh "$XY_TARGET" 2>/dev/null | awk '{ print $1 }') (${kb:-0} KB; limit ${XY_MAX_TARGET_GB} GB)"
    rm -rf "$XY_TARGET" "$W"
    echo "M xy target removed: $([ -e "$XY_TARGET" ] && echo no || echo yes)"
    if [ "${kb:-0}" -gt $((XY_MAX_TARGET_GB * 1048576)) ]; then
        echo "M xy build=1 failed: [the xy target folder grew past ${XY_MAX_TARGET_GB} GB]"
        exit 1
    fi
    exit "$rc"
}
# Killed (the job's time limit sends TERM): exit 143, so the step's M
# line says the step didn't pass (a bare EXIT trap saw the last command's 0).
trap 'exit 143' TERM
trap cleanup EXIT
export CARGO_TARGET_DIR="$XY_TARGET"
export CARGO_PROFILE_DEV_DEBUG=0
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
# What the MPL list's installed files hold before any brand step runs (the
# check at the end proves the rest against git and the crate archives).
# The check runs from a copy taken now, outside the tree.
cp scripts/brand/check-no-mpl-touch.py "$W/check-no-mpl-touch.py"
python3 "$W/check-no-mpl-touch.py" before --tree "$ROOT" --list "$ROOT/scripts/brand/mpl-files.tsv" \
    --state "$W/mpl-before.json"
# The record's sha256 stays in this shell, out of the build's reach.
MPL_STATE_SHA="$(python3 -c 'import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], "rb").read()).hexdigest())' "$W/mpl-before.json")"

step "cargo check, K2_BRAND_DIR=brand/xy"
cargo check --locked -p k2-core -p k2-client -p k2-daemon -p k2-node-proto -p k2-node \
    -p k2-root-proto -p k2-root-helper -p k2-app-engine -p k2-ptyd -p k2-release-keys -p k2-export \
    -p k2-deskd-proto -p k2-deskd -p k2-deckrender -p k2-scenerender -p k2-brand -p k5-cli --all-targets

step "the root helper's canned texts name no brand, K2_BRAND_DIR=brand/xy"
# k2-root-proto is built into our root helper and into a partner's daemon:
# its canned texts must not carry this build's names (brand_free_text_tests).
cargo test --locked -p k2-root-proto --lib brand_free_text_tests

step "k2-brand's tests and k2-client's hosts, brand and host golden tests, K2_BRAND_DIR=brand/xy"
# The hosts, the release and update URLs and the host golden follow the
# brand file: these tests hold for xy too (the literal values are pinned
# only for brand k2). k2-client's other modules (install, paths, launchd,
# the home's migration) still have tests that assume brand k2's names;
# they join this step as they are made brand-free.
cargo test --locked -p k2-brand
cargo test --locked -p k2-client --lib -- hosts:: brand:: account_db::
cargo test --locked -p k2-client --test brand_hosts

step "the Connect rules for a brand that isn't ours, K2_BRAND_DIR=brand/xy"
# Each `brand_rule_` test holds in every brand and asserts the partner
# side when the brand isn't ours: these runs are the xy build fed a k2.dev
# names block, an xy box that never asks the legacy certificate path, and
# an xy build that sends no bearer to a federation peer.
cargo test --locked -p k2-core --lib -- brand_rule_
cargo test --locked -p k2-daemon --lib -- brand_rule_
cargo test --locked -p k2-node --test brand_hosts
cargo test --locked -p k2-daemon --test it_misc -- brand_hosts::
# The real daemon holding its names list answers in its own zone.
cargo test --locked -p k2-daemon --test kept_zone_names_integration

# The programs a brand's Linux build ships, from their one list. Each is
# built on its own (`-p <crate> --bin <program>`): one cargo call with
# several --bin flags builds only those bins of every -p, so a -p without
# its own --bin builds no program at all (the root helper was left out
# that way once).
LIST=scripts/brand/shipped-bins-linux.txt
SHIPPED="$(sed -e 's/#.*//' "$LIST" | awk 'NF { print $1 }')"
MARKED="$(sed -e 's/#.*//' "$LIST" | awk '$2 == "marked" { print $1 }')"
[ -n "$SHIPPED" ] || { echo "xy build: $LIST names no program" >&2; exit 1; }
step "cargo build of every program the brand ships ($(echo $SHIPPED)), K2_BRAND_DIR=brand/xy"
for b in $SHIPPED; do
    cargo build --locked -p "$b" --bin "$b"
    echo "M xy build $b=0 ($(( (SECONDS - STEP_AT) / 60 )) min into the step)"
done
BIN="$XY_TARGET/debug/k5-cli"
step "the marked programs carry the xy brand mark, and only it ($(echo $MARKED))"
python3 scripts/brand/check-brand-mark.py --brand xy $(for b in $MARKED; do printf '%s ' "$XY_TARGET/debug/$b"; done)

step "no xy program carries the shell CLI (cli.no_bash = true): every one in $LIST"
# A time limit far above what the check takes (about 10 s on the daemon
# since it reads packed streams a piece at a time): a slow check fails
# here, with its step named, well inside the job's 2 h.
CHECK_NO_BASH_TIMES=1 timeout 10m python3 scripts/brand/check-no-bash.py --cli cli/k2 --bins "$LIST" "$XY_TARGET/debug"

step "no xy program carries the switch to K5 or a test-rig marker (PRD bridge 18, T23): every one in $LIST"
bash tests/packaging/bridge-release-strings.sh --brand xy $(for b in $SHIPPED; do printf '%s ' "$XY_TARGET/debug/$b"; done)

step "what the xy binary prints"
bash scripts/brand/collect-outputs.sh "$BIN" brand/xy "$W/corpus"
if [ -n "${XY_BUILD_OUT:-}" ]; then
    mkdir -p "$XY_BUILD_OUT"
    tar -C "$W" -czf "$XY_BUILD_OUT/corpus.tgz" corpus
    cp "$W/fell-through.txt" "$XY_BUILD_OUT/"
    python3 scripts/brand/output-judges.py --brand brand/xy --write-debt "$W/corpus" > "$XY_BUILD_OUT/xy-debt.txt" 2>/dev/null || true
    echo "review files in $XY_BUILD_OUT: corpus.tgz, fell-through.txt, xy-debt.txt ($(wc -l < "$XY_BUILD_OUT/xy-debt.txt" | tr -d ' ') rows)"
fi

step "the update family names its own feed's host, never GitHub"
bash scripts/brand/check-update-output.sh "$BIN" brand/xy

step "the output judges"
python3 scripts/brand/output-judges.py --brand brand/xy "$W/corpus"

step "the bite: planted names fail the judges"
for plant in 'Run k2 msg k2 hi' 'XY keeps your agents' 'Run {cli} app list' 'Sign in with K2 Connect' 'Tell {company} about it' \
    'Globex Desk is built on K2.' 'Its boxes are named under acme.k2.dev' 'K5 keeps your agents' 'Ask Kessel' 'Write to Alakazam Labs' \
    'Our nameservers are ns1.k5.dev and mx.k5.dev'; do
    rm -rf "$W/bite"
    cp -R "$W/corpus" "$W/bite"
    # sed reads all of sort's output: head would close the pipe early, and
    # under pipefail sort's SIGPIPE (141) would end the run.
    first="$(find "$W/bite" -name '*.out' | sort | sed -n 1p)"
    printf '%s\n' "$plant" >> "$first"
    rc=0
    python3 scripts/brand/output-judges.py --brand brand/xy "$W/bite" > /dev/null 2> "$W/bite.err" || rc=$?
    case "$plant" in
        'Run k2'*) want="FAILED (a, b)" ;;
        'Run {cli}'*|'Tell {company}'*) want="FAILED (d)" ;;
        'Sign in'*) want="FAILED (e, f)" ;;
        'Globex'*|'Its boxes'*|'K5'*|'Ask'*|'Write'*|'Our nameservers'*) want="FAILED (f)" ;;
        *) want="FAILED (c)" ;;
    esac
    if [ "$rc" != 1 ] || ! grep -qF "$want" "$W/bite.err"; then
        echo "xy build: the planted line '$plant' did not fail as it should (rc $rc):" >&2
        cat "$W/bite.err" >&2
        exit 1
    fi
    echo "planted '$plant': $want, as it should"
done
# The same in a study page: our product and our home folder in its prose,
# a bare k2 that ends a wrapped line before a verb, and the product alone
# at the start of a line before a verb. Lines a plant spans are | apart.
page="$W/corpus/study+what.out"
[ -s "$page" ] || { echo "xy build: no study page $page to plant in" >&2; exit 1; }
for plant in 'K2 keeps your agents.' 'Keep your widget in ~/.k2/zen.' 'it does not stop non-K2 load' \
    'publish its records, then k2|    hostmail domain check.' '|  Globex Desk logs sales'; do
    rm -rf "$W/bite"
    cp -R "$W/corpus" "$W/bite"
    printf '%s\n' "$plant" | tr '|' '\n' >> "$W/bite/study+what.out"
    rc=0
    python3 scripts/brand/output-judges.py --brand brand/xy "$W/bite" > /dev/null 2> "$W/bite.err" || rc=$?
    case "$plant" in
        'publish'*) want="FAILED (a, b)" ;;
        '|'*) want="FAILED (c)" ;;
        *) want="FAILED (f)" ;;
    esac
    if [ "$rc" != 1 ] || ! grep -qF "$want" "$W/bite.err" || ! grep -qF "study+what.out:" "$W/bite.err"; then
        echo "xy build: the line '$plant' planted in study what did not fail as it should (rc $rc):" >&2
        cat "$W/bite.err" >&2
        exit 1
    fi
    echo "planted '$plant' in study what: $want, as it should"
done

step "the bite: the token and the port in ~/.k2, not xy's own home, fail collect-outputs on the count"
# A copy of scripts/brand with collect-outputs planting in ~/.k2 (the way it
# did before brands had homes of their own); the rest of the tree linked.
BR="$W/bite-root"
mkdir -p "$BR/scripts"
cp -R scripts/brand "$BR/scripts/brand"
for d in brand cli crates; do ln -s "$ROOT/$d" "$BR/$d"; done
sed 's|^token_dir="\$S/home/\$khome"$|token_dir="$S/home/.k2"|' scripts/brand/collect-outputs.sh > "$BR/scripts/brand/collect-outputs.sh"
grep -qx 'token_dir="$S/home/.k2"' "$BR/scripts/brand/collect-outputs.sh" \
    || { echo "xy build: the bite did not move the token and the port to ~/.k2 (no token_dir line to patch)" >&2; exit 1; }
rc=0
bash "$BR/scripts/brand/collect-outputs.sh" "$BIN" brand/xy "$W/bite-home/corpus" > "$W/bite-home.out" 2> "$W/bite-home.err" || rc=$?
cat "$W/bite-home.out"
if [ "$rc" != 1 ] || ! grep -qF "FAILED: the binary answered" "$W/bite-home.err" \
    || ! grep -qF "the token and the port are in ~/.k2 (the brand's home: ~/" "$W/bite-home.out" \
    || grep -qF "(the brand's home: ~/.k2)" "$W/bite-home.out"; then
    echo "xy build: collect-outputs with the token in ~/.k2 did not fail on the count as it should (rc $rc):" >&2
    tail -30 "$W/bite-home.err" >&2
    exit 1
fi
grep -F "FAILED: the binary answered" "$W/bite-home.err"
echo "token in ~/.k2: collect-outputs FAILED on the count, as it should"

# After the bites, which copy the corpus: the report is written into it.
step "the k2.dev report, K2DEV_RULE=${K2DEV_RULE:-report}: every k2.dev string the xy build prints, classed"
rc=0
python3 scripts/brand/k2dev-report.py --out "$W/corpus/k2dev-report.txt" "$W/corpus" > "$W/k2dev.out" || rc=$?
cat "$W/k2dev.out"
[ -z "${XY_BUILD_OUT:-}" ] || cp "$W/corpus/k2dev-report.txt" "$XY_BUILD_OUT/"
echo "M $(sed -n 1p "$W/k2dev.out")"
[ "$rc" = 0 ] || exit "$rc"
# XY_BASH_BITE=0 leaves out the no_bash = false bite (it rebuilds k5, the
# root helper and the daemon for a second brand, most of a run's time):
# a run that does says so in an M line. The nightly soak runs it.
if [ "${XY_BASH_BITE:-1}" = 0 ]; then
    echo "M xy bite no_bash=false: NOT RUN (XY_BASH_BITE=0; the nightly soak runs it)"
else
    step "the bite: xy with no_bash = false carries the shell CLI in k5, the root helper and the daemon, and the check finds each"
    BITE_BRAND="$W/xy-bash"
    mkdir -p "$BITE_BRAND"
    # The whole brand folder (its [look] icons are read at build time since
    # the brand icons, 1c92cbbf6e / 31f3a6d9c8), then the flipped brand file.
    cp -R brand/xy/. "$BITE_BRAND/"
    sed 's/^no_bash = true$/no_bash = false/' brand/xy/brand.toml > "$BITE_BRAND/brand.toml"
    grep -qx 'no_bash = false' "$BITE_BRAND/brand.toml" || { echo "xy build: brand/xy has no 'no_bash = true' line to flip" >&2; exit 1; }
    # Each program and what the check must name in it: <program>|<finding>.
    BITES="k5-cli|a gzip member that inflates to the shell CLI, byte for byte
k5-cli|the shell CLI's BLAKE3 (hex), as text
k2-root-helper|a raw deflate stream that inflates to the shell CLI, byte for byte
k2-root-helper|the shell CLI's sha256 (hex), as text
k2-daemon|the shell CLI's first two lines, as text"
    for b in k5-cli k2-root-helper k2-daemon; do
        K2_BRAND_DIR="$BITE_BRAND" cargo build --locked -p "$b" --bin "$b"
        echo "M xy bite build $b=0 ($(( (SECONDS - STEP_AT) / 60 )) min into the step)"
    done
    rc=0
    CHECK_NO_BASH_TIMES=1 timeout 10m python3 scripts/brand/check-no-bash.py --cli cli/k2 "$XY_TARGET/debug/k5-cli" \
        "$XY_TARGET/debug/k2-root-helper" "$XY_TARGET/debug/k2-daemon" > /dev/null 2> "$W/bite-nb.err" || rc=$?
    grep -F "check-no-bash: time" "$W/bite-nb.err" || true
    if [ "$rc" = 124 ]; then
        echo "xy build: check-no-bash on the no_bash = false build ran past its 10 min limit" >&2
        cat "$W/bite-nb.err" >&2
        exit 1
    fi
    if [ "$rc" != 1 ] || ! grep -qF "REFUSED: the build carries the shell CLI" "$W/bite-nb.err"; then
        echo "xy build: the no_bash = false build was not refused as it should be (rc $rc):" >&2
        cat "$W/bite-nb.err" >&2
        exit 1
    fi
    while IFS='|' read -r b want; do
        line="$(grep -F "check-no-bash: $XY_TARGET/debug/$b: at byte " "$W/bite-nb.err" | grep -F ": $want" | sed -n 1p)"
        if [ -z "$line" ]; then
            echo "xy build: the no_bash = false $b was not refused for '$want':" >&2
            cat "$W/bite-nb.err" >&2
            exit 1
        fi
        echo "$line"
        echo "M xy bite $b=0: refused for '$want'"
    done <<< "$BITES"
    echo "no_bash = false: k5, the root helper and the daemon refused, each for its own copy, as they should be"
fi

step "the xy build wrote or changed no MPL-covered file (scripts/brand/mpl-files.tsv)"
python3 "$W/check-no-mpl-touch.py" check --tree "$ROOT" --state "$W/mpl-before.json" --state-sha256 "$MPL_STATE_SHA" \
    --target-dir "$XY_TARGET" --require-built cssparser,dtoa-short,option-ext

step_done 0
STEP_N=0
echo ""
echo "xy build: passed"
