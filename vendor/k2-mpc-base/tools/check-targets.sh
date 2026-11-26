#!/bin/sh
# Fail unless every test target, test-only feature and #[ignore] of the kit is accounted for in
# tools/targets.txt, and each gate part named there really runs what it is named for. Text only:
# the manifests, the sources and tools/tests/full.sh are read, nothing is built: the kit's
# `mpc-tools targets` (tools/README.md, "mpc-tools") with the kit's settings, below. Its tools
# binary builds on Linux (a job); elsewhere MPC_TOOLS names a built one.
#
#   tools/check-targets.sh [ROOT]       (default: the repo root)
#
# The targets: those of every workspace member (the root Cargo.toml's `members`) and of each
# manifest in EXTRA_MANIFESTS below (crates with a workspace of their own), found as cargo finds
# them: the lib (its unit tests, kind `lib`; its doc examples, kind `doctest`), bins, integration
# tests, examples and benches, auto-discovered or declared, with their `required-features` and
# `test` flags. Every [features] entry of those manifests is a `feature` row.
#
# tools/targets.txt, one row per line (`#` comments and blank lines aside):
#   PACKAGE|KIND|NAME|FEATURES|PARTS
# KIND is lib, doctest, bin, test, example, bench, fuzz-bin, feature or ignore. FEATURES is the
# `--features` list the parts pass (comma-separated, sorted; empty for none, `all` for
# --all-features). A target may have one row per feature list. PARTS is one of:
#   PART[,PART...]            each part runs the target with exactly those features;
#   built-only:PART: REASON   the part builds it (cargo build, check, clippy, --no-run) and no
#                             part runs it, for REASON;
#   excluded: REASON          no part runs or builds it, for REASON (a doctest row may say so
#                             only while the crate's docs hold no runnable example);
# for a feature row: the parts that enable it (a feature with no `product:` reason is
# test-only), `product: REASON` (a feature a host may turn on; not checked), or `excluded:
# REASON` (a test-only feature no part turns on, for REASON: its targets' rows say why);
# for an ignore row (NAME is FILE::FN, FILE relative to the package): `pending ruling: ...`, an
# #[ignore] whose runner is not settled yet, allowed while the ruling is outstanding.
# A row whose PARTS holds `pending ruling` is pending: CHECK_TARGETS_LANDING=1 (the mode for the
# commit that lands a change) reports each pending row as a finding, so the list must be empty
# when a change lands; without it pending rows are allowed and counted.
#
# A part's commands are read from its `case` arm in tools/tests/full.sh, with any file the arm
# sources (`. tools/tests/X.sh`): each `cargo test`, `cargo nextest run`, `tests` (the file's
# nextest runner: no doc examples), `cargo build`, `check` and `clippy`, its -p, --workspace,
# --exclude, --manifest-path, --features, --all-features, --no-default-features, and target flags
# (--lib, --doc, --bins, --bin, --tests, --test, --examples, --example, --benches, --bench,
# --all-targets) read as cargo reads them; `--no-run` and a harness `--list` build without
# running. An arm variable set by
# `NAME=$(for f in GLOB; do printf ' --test %s' ...; done)` is expanded from the files on disk; a
# command with any other `$` is unreadable: a row its part's other commands don't satisfy is
# reported as unreadable, not as unselected.
#
# Findings, each `check-targets: KIND: WHAT`:
#   new         a target or feature with no row;
#   stale       a row for no target, feature or #[ignore] (or a pending ignore that names its
#               runner now);
#   unselected  a row's part doesn't run (or, built-only, build) the target with the row's
#               features, or doesn't exist; an excluded doctest whose crate has doc examples;
#   feature     a test-only feature that a part named on its row doesn't enable, or with no
#               part: enabled means the part's command turns it on, through --features,
#               --all-features, another feature or a workspace dependency's `features` (its
#               dev-dependencies too, for a test build);
#   ignore      an #[ignore] whose reason names no runner: a script (`PATH.sh`) that names the
#               test, or `run by name: PATH`, a file that names it; and no pending row;
#   pending     (landing mode only) a pending row;
#   format      a row that can't be read, or a second row for the same target and features;
#   unreadable  a part named on a row whose commands can't be read.
# Exit 0 clean, 1 findings, 2 usage.
set -eu
case $# in 0|1) ;; *) echo "usage: check-targets.sh [ROOT]" >&2; exit 2 ;; esac
case ${1:-} in -*) echo "usage: check-targets.sh [ROOT]" >&2; exit 2 ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=${1:-$(cd "$HERE/.." && pwd)}
[ -d "$ROOT" ] || { echo "check-targets: no directory $ROOT" >&2; exit 2; }
# manifests with a workspace of their own whose targets count too, paths from the root (PATH, or
# PATH?PACKAGE for a crate a release cut leaves out: PATH missing, PACKAGE's rows are not
# checked), and the package metadata key that makes a crate's bins fuzz targets (none in a public
# cut)
EXTRA_MANIFESTS="tools/mpc-tools/Cargo.toml"
FUZZ_KEY=
set --
for m in $EXTRA_MANIFESTS; do set -- "$@" --extra "$m"; done
[ -z "$FUZZ_KEY" ] || set -- "$@" --fuzz-key "$FUZZ_KEY"
exec sh "$HERE/mpc-tools.sh" targets "$ROOT" --runner tools/tests/full.sh --rows tools/targets.txt "$@" \
  --landing "${CHECK_TARGETS_LANDING:-0}"
