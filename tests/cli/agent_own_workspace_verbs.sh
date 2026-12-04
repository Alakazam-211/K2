#!/usr/bin/env bash
# 0.47.0 (Rosson 2026-12-04): an agent manages its own workspace's basics
# with its own passport. From an agent's terminal (A's pinned chat), the
# four verbs the audit named, end to end against a real daemon:
#
#   1. k2 sessions model <m> --session <id>: its own workspace's session
#      passes (any answer but a refusal); B's session is exit 3,
#      own_workspace_only;
#   2. k2 sessions main set <id>: its own workspace's main chat moves to a
#      past conversation on disk; --workspace B is exit 3;
#   3. k2 agent identity --name: its display name changes (the handle
#      stays a person's: a body naming one is refused);
#   4. k2 skills create, list, write-opt-in, remove: in its own folder
#      only, never B's.
#
# Run against either CLI: K5_CLI_UNDER_TEST=<k5 binary> for the native one
# (tests/cli/_cli_under_test.sh). Sandbox daemon under a temp HOME
# (worktree build), air-gapped; the agent CLI is an `exec cat` shim.
# Build first: cargo build -p k2-daemon (CARGO_TARGET_DIR honoured).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_UNDER_TEST"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not executable" >&2; exit 1; }
command -v jq >/dev/null || { echo "FAIL: jq is required" >&2; exit 1; }

# The test process's own K2 variables only (never a CLI call of ours).
for v in $(env | cut -d= -f1 | grep -E '^(K2|K2SO|K5)_' || true); do unset "$v"; done
export K2_AIRGAP=1
SHIM_DIR="$(mktemp -d -t k2-ownws-shim-XXXXXX)"
cat >"$SHIM_DIR/claude" <<EOF
#!/bin/sh
case "\$1" in --version|-v|version) echo "0.0.0-shim"; exit 0 ;; esac
env >"$SHIM_DIR/claude.\$\$.env"
exec cat
EOF
chmod +x "$SHIM_DIR/claude"
export K2_TEST_AGENT_SHIM_DIR="$SHIM_DIR"

source "$SCRIPT_DIR/_sandbox_daemon.sh"
sandbox_daemon_start
trap '_sandbox_daemon_cleanup; rm -rf "$SHIM_DIR"' EXIT

k2() {
    env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 \
        K2_PORT="$K2SO_PORT" ${K2_PROJECT_PATH:+K2_PROJECT_PATH="$K2_PROJECT_PATH"} "$K2_CLI" "$@"
}
PASSPORT=""
SID=""
# A's pinned chat: its passport and session, its folder the project.
as_agent() {
    env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 K2_HOST=127.0.0.1 \
        K2_PORT="$K2SO_PORT" K2_HOOK_TOKEN="$PASSPORT" K2_SESSION_ID="$SID" \
        K2_HOOK_SOCK="$SHIM_DIR/not-a-socket.sock" K2_PROJECT_PATH="$A" "$K2_CLI" "$@"
}

pass=0
fail() { echo "FAIL: $*" >&2; echo "--- daemon log tail" >&2; tail -40 "$SANDBOX_HOME/daemon.log" >&2; exit 1; }
ok() { echo "  PASS: $*"; pass=$((pass + 1)); }
run() { set +e; out="$("$@" 2>&1)"; rc=$?; set -e; }
has() { grep -Fq -- "$2" <<<"$1" || fail "missing '$2' in: $1"; }
hasnt() { if grep -Fq -- "$2" <<<"$1"; then fail "unexpected '$2' in: $1"; fi; }
# The env file of the shim a start just ran (the newest one).
started_env() {
    local before="$1" f
    for _ in $(seq 1 100); do
        f="$(ls -t "$SHIM_DIR"/claude.*.env 2>/dev/null | head -1 || true)"
        if [ -n "$f" ] && [ "$f" != "$before" ] && [ -s "$f" ]; then printf '%s' "$f"; return 0; fi
        sleep 0.1
    done
    return 1
}
# A past Claude conversation of <folder> on disk, as Claude writes it.
transcript() {
    local dir sid
    dir="$SANDBOX_HOME/.claude/projects/$(python3 -c 'import os, re, sys; print(re.sub(r"[^A-Za-z0-9-]", "-", os.path.realpath(sys.argv[1])))' "$1")"
    sid="$(python3 -c 'import uuid; print(uuid.uuid4())')"
    mkdir -p "$dir"
    python3 -c 'import json, sys; print(json.dumps({"type": "user", "cwd": sys.argv[1], "message": {"role": "user", "content": "the old chat"}}))' "$(python3 -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$1")" >"$dir/$sid.jsonl"
    printf '%s' "$sid"
}

A="$SANDBOX_HOME/work/own-a-$RANDOM$RANDOM"
B="$SANDBOX_HOME/work/own-b-$RANDOM$RANDOM"
mkdir -p "$SANDBOX_HOME/work"
k2 agent hire "$A" --name "Manager" --json >"$SANDBOX_HOME/hire-a.json" || fail "hire A: $(cat "$SANDBOX_HOME/hire-a.json")"
k2 agent hire "$B" --name "Companion" --json >"$SANDBOX_HOME/hire-b.json" || fail "hire B: $(cat "$SANDBOX_HOME/hire-b.json")"
k2 agent restart "$A" --harness claude --json >/dev/null || fail "start A's pinned chat"
A_ENV="$(started_env "")" || fail "A's pinned chat never started"
PASSPORT="$(sed -n 's/^K[25]_HOOK_TOKEN=//p' "$A_ENV" | head -1)"
SID="$(sed -n 's/^K[25]_SESSION_ID=//p' "$A_ENV" | head -1)"
[ -n "$PASSPORT" ] && [ -n "$SID" ] || fail "A's pinned chat got no passport or session id"
k2 agent restart "$B" --harness claude --json >/dev/null || fail "start B's pinned chat"
B_ENV="$(started_env "$A_ENV")" || fail "B's pinned chat never started"
B_SID="$(sed -n 's/^K[25]_SESSION_ID=//p' "$B_ENV" | head -1)"
[ -n "$B_SID" ] && [ "$B_SID" != "$SID" ] || fail "B's session id"

echo "== 1. k2 sessions model =="
run as_agent sessions model opus --session "$SID" --json
[ "$rc" != 3 ] || fail "its own session refused: $out"
hasnt "$out" "own_workspace_only"
hasnt "$out" "Invalid or missing auth token"
run as_agent sessions model opus --json
[ "$rc" != 3 ] || fail "its own session (from K2_SESSION_ID) refused: $out"
hasnt "$out" "own_workspace_only"
run as_agent sessions model opus --session "$B_SID"
[ "$rc" = 3 ] || fail "B's session: exit $rc: $out"
has "$out" "own_workspace_only"
ok "sessions model: its own sessions pass, B's is exit 3 own_workspace_only"

echo "== 2. k2 sessions main set =="
PAST="$(transcript "$A")"
run as_agent sessions main set "$PAST" --json
[ "$rc" = 0 ] || fail "main set (own): exit $rc: $out"
[ "$(jq -r '.main.conversationId' <<<"$out")" = "$PAST" ] || fail "the pin didn't move: $out"
run as_agent sessions main --json
[ "$(jq -r '.main.conversationId' <<<"$out")" = "$PAST" ] || fail "main reads the new pin: $out"
B_PAST="$(transcript "$B")"
run as_agent sessions main set "$B_PAST" --workspace "$B"
[ "$rc" = 3 ] || fail "main set --workspace B: exit $rc: $out"
has "$out" "only on its own workspace"
ok "sessions main set: its own main chat moves; B's is exit 3"

echo "== 3. k2 agent identity (display name) =="
run as_agent agent identity --name "Manager Two" --json
[ "$rc" = 0 ] || fail "identity --name: exit $rc: $out"
[ "$(jq -r '.displayName' <<<"$out")" = "Manager Two" ] || fail "displayName: $out"
run k2 agent identity "$A" --json
[ "$(jq -r '.displayName' <<<"$out")" = "Manager Two" ] || fail "the owner reads the new name: $out"
handle_before="$(jq -r '.handle' <<<"$out")"
run as_agent agent identity "$B" --name "Not mine" --json
[ "$rc" = 3 ] || fail "identity of B: exit $rc: $out"
run k2 agent identity "$B" --json
[ "$(jq -r '.displayName' <<<"$out")" != "Not mine" ] || fail "B's name changed"
run as_agent workspace set-handle "$A" renamed-own --i-know-this-breaks-federation
[ "$rc" != 0 ] || fail "set-handle: exit 0: $out"
has "$out" "a person changes this workspace's handle"
hasnt "$out" "Settings"
run k2 agent identity "$A" --json
[ "$(jq -r '.handle' <<<"$out")" = "$handle_before" ] || fail "the handle changed: $out"
ok "agent identity: its display name changes; B's and its handle don't"

echo "== 4. k2 skills =="
run as_agent skills create own-notes
[ "$rc" = 0 ] || fail "skills create: exit $rc: $out"
has "$out" "Created skill: own-notes"
[ -f "$A/.k2/skills/own-notes/SKILL.md" ] || fail "no SKILL.md in A"
[ ! -e "$B/.k2/skills/own-notes" ] || fail "a skill in B"
run as_agent skills list
[ "$rc" = 0 ] || fail "skills list: exit $rc: $out"
has "$out" "own-notes"
run as_agent skills write-opt-in k2-agent
[ "$rc" = 0 ] || fail "skills write-opt-in: exit $rc: $out"
has "$out" "Wrote "
[ -f "$A/.k2/skills/k2-agent/SKILL.md" ] || fail "no k2-agent SKILL.md in A"
run as_agent skills write-opt-in nope
[ "$rc" = 1 ] || fail "an unknown opt-in skill: exit $rc: $out"
run as_agent skills remove own-notes
[ "$rc" = 0 ] || fail "skills remove: exit $rc: $out"
has "$out" "Removed skill"
[ ! -e "$A/.k2/skills/own-notes" ] || fail "own-notes still in A"
# Another workspace named by the CLI's project: refused, nothing made.
run env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 K2_HOST=127.0.0.1 \
    K2_PORT="$K2SO_PORT" K2_HOOK_TOKEN="$PASSPORT" K2_SESSION_ID="$SID" \
    K2_HOOK_SOCK="$SHIM_DIR/not-a-socket.sock" K2_PROJECT_PATH="$B" "$K2_CLI" skills create in-b
[ "$rc" != 0 ] || fail "skills create in B: exit 0: $out"
[ ! -e "$B/.k2/skills/in-b" ] || fail "a skill in B"
ok "skills: create, list, write-opt-in, remove in its own folder; B refused"

echo "PASS: $pass checks"
