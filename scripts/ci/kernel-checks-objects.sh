#!/usr/bin/env bash
# The kernel checks' program objects: rebuild and compare (PRD loader bar).
#
# The five programs are assembled instruction by instruction in Rust
# (crates/k2-root-proto/src/agent_badge/progs.rs); their bytes are data the
# builder computes, so no eBPF compiler, linker or nightly is involved. The
# committed objects (agent_badge/objects/*.k2bprog, with their listings)
# are what the root helper embeds and hash-pins. This script rebuilds them
# on this machine and fails on any byte difference, any listing
# difference, or a pin that doesn't match. Run it on each architecture we
# build on (a Linux x86_64 node and an arm64 Mac mini):
#   k2 compute run --sha <c> -- bash scripts/ci/kernel-checks-objects.sh
set -euo pipefail
cd "$(dirname "$0")/../.."
echo "== machine: $(uname -sm)"
echo "== rustc: $(rustc -vV | tr '\n' ' ')"
echo "== committed objects:"
if command -v sha256sum >/dev/null; then sum=sha256sum; else sum="shasum -a 256"; fi
(cd crates/k2-root-proto/src/agent_badge/objects && $sum ./*.k2bprog)
echo "== the pins in objects.rs:"
grep -E '^\s+\("k2b_[a-z_]+", "[0-9a-f]{64}"\),' crates/k2-root-proto/src/agent_badge/objects.rs
echo "== rebuild and compare:"
out="$(cargo test -p k2-root-proto --lib agent_badge::tests::the_committed_objects_are_the_builders_output_and_match_their_pins -- --exact 2>&1)" || { printf '%s\n' "$out" | tail -20; echo "== FAIL: the rebuild and compare test failed"; exit 1; }
printf '%s\n' "$out" | tail -5
# The test must have run (a filter that matches nothing passes with 0).
printf '%s\n' "$out" | grep -q '^test result: ok\. 1 passed; 0 failed' || { echo "== FAIL: the rebuild and compare test didn't run (expected 1 passed)"; exit 1; }
echo "== OK: the rebuilt objects match the committed bytes, listings and pins"
