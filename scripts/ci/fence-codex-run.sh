#!/usr/bin/env bash
# Codex under a real Landlock fence (k2-core agent_fence): installs Codex
# from npm into target/, starts a local stand-in for the Responses API
# (crates/k2-core/tests/data/fence/stub_messages.py), then runs the ignored
# test agent_fence::codex_tests::fenced_codex_runs_turns_on_a_real_kernel
# (one turn unfenced, three fenced; it prints every refused file operation
# Codex reports).
#
# Needs: Linux with Landlock, node and npm on PATH, the npm registry, cargo.
#
#   scripts/ci/fence-codex-run.sh [<codex version>]   (default: latest)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
VER="${1:-latest}"
PREFIX="$ROOT/target/k2-fence-codex"
mkdir -p "$PREFIX"
npm install --prefix "$PREFIX" --no-audit --no-fund --loglevel=error "@openai/codex@$VER" >/dev/null
BIN="$PREFIX/node_modules/.bin/codex"
echo "fence-codex-run: $("$BIN" --version)"
PORT="$(( ${K2_JOB_PORT_BASE:-28431} + 1 ))"
python3 -B "$ROOT/crates/k2-core/tests/data/fence/stub_messages.py" "$PORT" 2>"$PREFIX/stub.log" &
STUB_PID=$!
trap 'kill "$STUB_PID" 2>/dev/null || true' EXIT
for _ in $(seq 100); do
    if curl -s -o /dev/null "http://127.0.0.1:$PORT/"; then break; fi
    sleep 0.1
done
NODE_PREFIX="$(dirname "$(dirname "$(readlink -f "$(command -v node)")")")"
export K2_TEST_CODEX_BIN="$BIN" K2_TEST_CODEX_STUB="http://127.0.0.1:$PORT" K2_TEST_CODEX_RO="$NODE_PREFIX:$PREFIX"
cargo test -p k2-core --lib -- --ignored --exact --nocapture agent_fence::codex_tests::fenced_codex_runs_turns_on_a_real_kernel
echo "fence-codex-run: stand-in requests:"
tail -20 "$PREFIX/stub.log"
