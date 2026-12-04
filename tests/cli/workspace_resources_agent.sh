#!/usr/bin/env bash
# 0.47.0 (Rosson 2026-12-04): an agent always manages its OWN workspace's
# resources, with its own passport. Against a REAL daemon, from a real
# pinned chat's passport (agent CLIs are `exec cat` shims):
#
#   1. over the cell socket: `workspace resources add <relative file>`,
#      `list` and `remove`, no --workspace (the agent's own), round trip;
#      the owner's list sees the same rows;
#   2. over TCP (the socket missing): the same round trip with the passport;
#   3. another workspace (--workspace B, by path and by handle): refused,
#      own_workspace_only, nothing written to B (no card for it: the
#      walls test another_workspace_s_resources_have_no_card; turning an
#      agent's cards on here would take a person's confirm, 0.46.20);
#   4. the fence: `..` out of the workspace and a symlink to a file outside
#      are refused (path_escape), nothing written;
#   5. a person (owner token) still reaches any workspace.
#
# Sandbox daemon under a temp HOME (worktree build), air-gapped.
# Build first: cargo build -p k2-daemon (CARGO_TARGET_DIR honoured).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not executable" >&2; exit 1; }
command -v jq >/dev/null || { echo "FAIL: jq is required" >&2; exit 1; }
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

for v in $(env | cut -d= -f1 | grep -E '^(K2|K2SO|K5)_' || true); do unset "$v"; done
export K2_AIRGAP=1
# The sandbox HOME holds the pinned chat's cell socket, and a Unix socket
# path is capped near 104 bytes: a long TMPDIR (a compute job's) makes the
# daemon fall back to TCP only, and part 1 needs the socket.
export TMPDIR=/tmp
SHIM_DIR="$(mktemp -d -t k2-wsres-agent-shim-XXXXXX)"
cat >"$SHIM_DIR/claude" <<EOF
#!/bin/sh
case "\$1" in --version|-v|version) echo "0.0.0-shim"; exit 0 ;; esac
env >"$SHIM_DIR/claude.env"
exec cat
EOF
chmod +x "$SHIM_DIR/claude"
export K2_TEST_AGENT_SHIM_DIR="$SHIM_DIR"

source "$SCRIPT_DIR/_sandbox_daemon.sh"
sandbox_daemon_start
trap '_sandbox_daemon_cleanup; rm -rf "$SHIM_DIR"' EXIT

pass=0
fail() { echo "FAIL: $*" >&2; echo "--- daemon log tail" >&2; tail -40 "$SANDBOX_HOME/daemon.log" >&2; exit 1; }
ok() { echo "  PASS: $*"; pass=$((pass + 1)); }
run() { set +e; out="$("$@" 2>&1)"; rc=$?; set -e; }
has() { grep -Fq -- "$2" <<<"$1" || fail "missing '$2' in: $1"; }
hasnt() { if grep -Fq -- "$2" <<<"$1"; then fail "unexpected '$2' in: $1"; fi; }

# The owner, outside K2.
k2() {
    env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 \
        K2_PORT="$K2SO_PORT" "$K2_CLI" "$@"
}
PASSPORT="" SOCK=""
# The agent (A's pinned chat), in A's folder <cwd>, with its cell socket.
as_agent_in() {
    local cwd="$1"; shift
    (cd "$cwd" && env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 K2_HOST=127.0.0.1 \
        K2_PORT="$K2SO_PORT" K2_HOOK_TOKEN="$PASSPORT" K2_HOOK_SOCK="$SOCK" \
        K2_PROJECT_PATH="$A" "$K2_CLI" "$@")
}
# The same agent whose socket is gone: the CLI goes over TCP with the passport.
as_agent_tcp_in() {
    local cwd="$1"; shift
    (cd "$cwd" && env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 K2_HOST=127.0.0.1 \
        K2_PORT="$K2SO_PORT" K2_HOOK_TOKEN="$PASSPORT" K2_HOOK_SOCK="$SHIM_DIR/not-a-socket.sock" \
        K2_PROJECT_PATH="$A" "$K2_CLI" "$@")
}
rows_of() { # <workspace> → the owner's row count
    k2 workspace resources list --workspace "$1" --json | jq '.docs | length'
}

mkdir -p "$SANDBOX_HOME/work"
A="$SANDBOX_HOME/work/wsres-a-$RANDOM$RANDOM"
B="$SANDBOX_HOME/work/wsres-b-$RANDOM$RANDOM"
k2 agent hire "$A" --name "Resourceful" --json >"$SANDBOX_HOME/hire-a.json" || fail "hire A: $(cat "$SANDBOX_HOME/hire-a.json")"
k2 agent hire "$B" --name "Neighbour" --json >"$SANDBOX_HOME/hire-b.json" || fail "hire B: $(cat "$SANDBOX_HOME/hire-b.json")"
A="$(cd "$A" && pwd -P)"
B="$(cd "$B" && pwd -P)"
mkdir -p "$A/play"
printf 'dxf' >"$A/play/cad-sampler.dxf"
printf 'b' >"$B/b.txt"
OUTSIDE="$SANDBOX_HOME/work/outside-$RANDOM.txt"
printf 'secret-ish' >"$OUTSIDE"
ln -s "$OUTSIDE" "$A/play/link.txt"

k2 agent restart "$A" --harness claude --json >/dev/null || fail "start A's pinned chat"
for _ in $(seq 1 100); do [ -s "$SHIM_DIR/claude.env" ] && break; sleep 0.1; done
PASSPORT="$(sed -n 's/^K2_HOOK_TOKEN=//p' "$SHIM_DIR/claude.env" | head -1)"
SOCK="$(sed -n 's/^K2_HOOK_SOCK=//p' "$SHIM_DIR/claude.env" | head -1)"
[ -n "$PASSPORT" ] || fail "the pinned chat got no passport"
[ -S "$SOCK" ] || fail "the pinned chat's cell socket is not a socket: '$SOCK'"
A_ID="$(k2 workspace resources list --workspace "$A" --json | jq -r .workspaceId)"
[ -n "$A_ID" ] && [ "$A_ID" != null ] || fail "A's id"

round_trip() { # <runner> <label>
    local runner="$1" label="$2" stored
    run "$runner" "$A" workspace resources add play/cad-sampler.dxf
    [ "$rc" = 0 ] || fail "$label add exit $rc: $out"
    stored="$out"
    [ "$stored" = "$A/play/cad-sampler.dxf" ] || fail "$label add printed '$stored'"
    [ "$(rows_of "$A")" = 1 ] || fail "$label: the owner's list of A after add"
    run "$runner" "$A/play" workspace resources list --json
    [ "$rc" = 0 ] || fail "$label list exit $rc: $out"
    [ "$(jq -r .workspaceId <<<"$out")" = "$A_ID" ] || fail "$label list is A's: $out"
    [ "$(jq -r '.docs[0].filePath' <<<"$out")" = "$stored" ] || fail "$label list row: $out"
    run "$runner" "$A" workspace resources list
    [ "$rc" = 0 ] || fail "$label plain list exit $rc: $out"
    has "$out" "cad-sampler.dxf"
    run "$runner" "$A" workspace resources remove play/cad-sampler.dxf
    [ "$rc" = 0 ] || fail "$label remove exit $rc: $out"
    [ "$(rows_of "$A")" = 0 ] || fail "$label: the owner's list of A after remove"
    run "$runner" "$A" workspace resources list --json
    [ "$(jq '.docs | length' <<<"$out")" = 0 ] || fail "$label list after remove: $out"
}

echo "== 1. the agent's own workspace over the cell socket =="
round_trip as_agent_in "socket"
# --workspace naming its own workspace is fine too.
run as_agent_in "$A" workspace resources add play/cad-sampler.dxf --workspace "$A"
[ "$rc" = 0 ] || fail "own --workspace add exit $rc: $out"
run as_agent_in "$A" workspace resources remove play/cad-sampler.dxf --workspace "$A"
[ "$rc" = 0 ] || fail "own --workspace remove exit $rc: $out"
ok "add (relative file), list, remove on its own workspace over the socket; --workspace <own> too"

echo "== 2. the same over TCP with the passport =="
round_trip as_agent_tcp_in "tcp"
ok "add, list, remove on its own workspace over TCP"

echo "== 3. another workspace: refused, nothing written =="
B_ID="$(k2 workspace resources list --workspace "$B" --json | jq -r .workspaceId)"
for target in "$B" "$B_ID"; do
    run as_agent_in "$A" workspace resources add "$B/b.txt" --workspace "$target"
    [ "$rc" != 0 ] || fail "agent add to B ($target) exit 0: $out"
    has "$out" "an agent manages only its own workspace's resources"
    run as_agent_in "$A" workspace resources list --workspace "$target" --json
    [ "$rc" != 0 ] || fail "agent list of B ($target) exit 0: $out"
    has "$out" "an agent manages only its own workspace's resources"
    run as_agent_tcp_in "$A" workspace resources add "$B/b.txt" --workspace "$target"
    [ "$rc" != 0 ] || fail "agent TCP add to B ($target) exit 0: $out"
    has "$out" "an agent manages only its own workspace's resources"
done
[ "$(rows_of "$B")" = 0 ] || fail "an agent's refused add wrote to B"
k2 workspace resources add "$B/b.txt" --workspace "$B" >/dev/null || fail "owner add to B"
run as_agent_in "$A" workspace resources remove "$B/b.txt" --workspace "$B"
[ "$rc" != 0 ] || fail "agent remove from B exit 0: $out"
[ "$(rows_of "$B")" = 1 ] || fail "an agent's refused remove changed B"
ok "add, list and remove on B (path or id, socket or TCP): own_workspace_only, B unchanged"

echo "== 4. the fence =="
run as_agent_in "$A/play" workspace resources add "../../$(basename "$OUTSIDE")"
[ "$rc" != 0 ] || fail "'..' escape exit 0: $out"
has "$out" "path_escape"
run as_agent_in "$A" workspace resources add play/link.txt
[ "$rc" != 0 ] || fail "symlink escape exit 0: $out"
has "$out" "path_escape"
[ "$(rows_of "$A")" = 0 ] || fail "an escape wrote a row"
ok "'..' and a symlink out of the workspace: path_escape, nothing written"

echo "== 5. a person still reaches any workspace =="
k2 workspace resources add "$A/play/cad-sampler.dxf" --workspace "$A" >/dev/null || fail "owner add to A"
[ "$(rows_of "$A")" = 1 ] || fail "owner add to A"
ok "the owner adds to A and B"

echo ""
echo "Results: $pass passed, 0 failed"
