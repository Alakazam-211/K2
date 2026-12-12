#!/bin/sh
# The public-corpus job: fetches the public files crates/psd/tests/corpus/manifest.tsv names
# (scripts/fetch-corpus.sh: by checksum, a neutral User-Agent, nothing committed) into DIR, then
# runs the tests that read them, each by name: they are #[ignore]d in the gate (scripts/check.sh)
# and fail without PSD_PUBLIC_CORPUS. PSD_TOOLS_ORACLE, when the caller sets it, passes through
# (tests/pack_corpus.rs's cross-check). Any Linux runner with a checkout, the kit beside it, curl
# and network.
#
#   scripts/public-corpus.sh [DIR]     (default: a new temporary folder)
set -eu
cd "$(dirname "$0")/.."
DIR=${1:-$(mktemp -d)}
sh scripts/fetch-corpus.sh "$DIR"
PSD_PUBLIC_CORPUS=$DIR cargo test -q --locked -p k2-mpc-psd \
  --test pack_anchor --test pack_corpus --test records_corpus --test roundtrip_corpus \
  -- --ignored --exact --nocapture \
  every_public_corpus_node_follows_the_packs_rules \
  every_public_corpus_file_indexes_and_agrees_with_both_readers \
  every_public_corpus_file_matches_the_full_reader \
  every_public_corpus_file_round_trips
# The round-trip table through the verbs, optimised: each of its cells runs the kit's whole verb
# path on files up to 87 MB (about 6 s a cell unoptimised, near an hour in all).
PSD_PUBLIC_CORPUS=$DIR cargo test -q --locked --release -p k2-mpc-psd --test verbs_corpus \
  -- --ignored --exact --nocapture every_public_corpus_file_round_trips_through_the_verbs
echo "public corpus: ok"
