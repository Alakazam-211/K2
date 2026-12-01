#!/usr/bin/env bash
# Grok or Gemini under a real Landlock fence (k2-core agent_fence):
# installs the CLI into target/ (Grok with xAI's installer, Gemini from
# npm), starts a local stand-in for its model API
# (crates/k2-core/tests/data/fence/stub_messages.py), then runs the
# ignored test agent_fence::cli_tests::fenced_<cli>_runs_turns_on_a_real_kernel
# (one turn unfenced, three fenced; it prints every refused file operation
# the CLI reports).
#
# Needs: Linux with Landlock, cargo, curl; for Gemini node and npm; the
# installers' sites.
#
#   scripts/ci/fence-cli-run.sh grok|gemini
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
CLI="${1:?grok or gemini}"
PREFIX="$ROOT/target/k2-fence-$CLI"
rm -rf "$PREFIX"
mkdir -p "$PREFIX"
case "$CLI" in
    grok)
        curl -fsSL https://x.ai/cli/install.sh -o "$PREFIX/install.sh"
        mkdir -p "$PREFIX/home"
        HOME="$PREFIX/home" bash "$PREFIX/install.sh" >"$PREFIX/install.log" 2>&1
        export K2_TEST_GROK_BIN="$PREFIX/home/.grok/bin/grok"
        echo "fence-cli-run: $("$K2_TEST_GROK_BIN" --version)"
        export K2_TEST_CLI_RO="$PREFIX"
        ;;
    gemini)
        npm install --prefix "$PREFIX" --no-audit --no-fund --loglevel=error @google/gemini-cli >/dev/null
        export K2_TEST_GEMINI_BIN="$PREFIX/node_modules/.bin/gemini"
        echo "fence-cli-run: Gemini $("$K2_TEST_GEMINI_BIN" --version)"
        NODE_PREFIX="$(dirname "$(dirname "$(readlink -f "$(command -v node)")")")"
        export K2_TEST_CLI_RO="$NODE_PREFIX:$PREFIX"
        ;;
    *) echo "fence-cli-run: grok or gemini, not $CLI" >&2; exit 2 ;;
esac
PORT="$(( ${K2_JOB_PORT_BASE:-28431} + 2 ))"
python3 -B "$ROOT/crates/k2-core/tests/data/fence/stub_messages.py" "$PORT" 2>"$PREFIX/stub.log" &
STUB_PID=$!
trap 'kill "$STUB_PID" 2>/dev/null || true' EXIT
for _ in $(seq 100); do
    if curl -s -o /dev/null "http://127.0.0.1:$PORT/"; then break; fi
    sleep 0.1
done
export K2_TEST_CLI_STUB="http://127.0.0.1:$PORT"
rc=0
cargo test -p k2-core --lib -- --ignored --exact --nocapture "agent_fence::cli_tests::fenced_${CLI}_runs_turns_on_a_real_kernel" || rc=$?
echo "fence-cli-run: stand-in requests:"
tail -30 "$PREFIX/stub.log" | cut -c1-300
exit "$rc"
