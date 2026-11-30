#!/usr/bin/env bash
# Claude Code under a real Landlock fence (k2-core agent_fence): installs
# Claude Code from npm into target/, starts a local stand-in for the
# Messages API (crates/k2-core/tests/data/fence/stub_messages.py), checks
# one turn unfenced, then runs the ignored test
# agent_fence::claude_tests::fenced_claude_code_runs_turns_on_a_real_kernel
# (three fenced turns; it prints every refused file operation Claude Code
# reports).
#
# Needs: Linux with Landlock, node and npm on PATH, the npm registry, cargo.
#
#   scripts/ci/fence-claude-code-run.sh [<claude-code version>]   (default: latest)
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
VER="${1:-latest}"
PREFIX="$ROOT/target/k2-fence-claude-code"
mkdir -p "$PREFIX"
npm install --prefix "$PREFIX" --no-audit --no-fund --loglevel=error "@anthropic-ai/claude-code@$VER" >/dev/null
BIN="$PREFIX/node_modules/.bin/claude"
echo "fence-claude-code-run: Claude Code $("$BIN" --version)"
PORT="${K2_JOB_PORT_BASE:-28431}"
python3 -B "$ROOT/crates/k2-core/tests/data/fence/stub_messages.py" "$PORT" 2>"$PREFIX/stub.log" &
STUB_PID=$!
trap 'kill "$STUB_PID" 2>/dev/null || true' EXIT
for _ in $(seq 100); do
    if curl -s -o /dev/null "http://127.0.0.1:$PORT/"; then break; fi
    sleep 0.1
done
STUB="http://127.0.0.1:$PORT"
NODE_PREFIX="$(dirname "$(dirname "$(readlink -f "$(command -v node)")")")"
# One turn unfenced first: the stand-in and the install work.
SANITY_HOME="$(mktemp -d)"
out="$(cd "$SANITY_HOME" && HOME="$SANITY_HOME" ANTHROPIC_API_KEY=sk-ant-api03-fence-test ANTHROPIC_BASE_URL="$STUB" \
    DISABLE_AUTOUPDATER=1 DISABLE_TELEMETRY=1 CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 "$BIN" -p "turn zero" 2>&1)" || {
    echo "fence-claude-code-run: Claude Code failed unfenced: $out"; tail -20 "$PREFIX/stub.log"; exit 1; }
case "$out" in
    *"pong from the stub"*) echo "fence-claude-code-run: unfenced turn answered" ;;
    *) echo "fence-claude-code-run: unfenced turn got no answer: $out"; tail -20 "$PREFIX/stub.log"; exit 1 ;;
esac
rm -rf "$SANITY_HOME"
export K2_TEST_CLAUDE_BIN="$BIN" K2_TEST_CLAUDE_STUB="$STUB" K2_TEST_CLAUDE_RO="$NODE_PREFIX:$PREFIX"
cargo test -p k2-core --lib -- --ignored --exact --nocapture agent_fence::claude_tests::fenced_claude_code_runs_turns_on_a_real_kernel
echo "fence-claude-code-run: stand-in requests:"
tail -20 "$PREFIX/stub.log"
