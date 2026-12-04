#!/usr/bin/env bash
# `k2 vault run` from an agent's own session, end to end: a real daemon under
# a temp HOME (worktree build, air-gapped), two hired agents whose chats run
# an `exec cat` shim (it records the environment K2 gave it), and the CLI
# under test (bash, or the k5 binary through K5_CLI_UNDER_TEST) with that
# session's passport and cell socket. The run helper is the daemon's own
# binary, as in the field.
#
# From 0.46.11 to 0.46.20 every agent got
#   owner_only: a person does this ... It can't be requested.
# because /cli/vault/run and /cli/vault/run-helper weren't agent verbs. Here:
#   1. the agent keeps a secret in its own workspace;
#   2. `k2 vault run --secret NAME -- cmd`: the command gets the value in its
#      environment, and neither the passport nor any K2 token;
#   3. a name that isn't there: exit 4, "no such secret", no owner_only and
#      no "It can't be requested.";
#   4. the other workspace's agent can't run it: by name it isn't there
#      (exit 4), by its scope it is out of its reach (exit 3).
#
# Build first: cargo build -p k2-ptyd -p k2-daemon (CARGO_TARGET_DIR honoured).
# Both CLIs: bash scripts/cli-parity.sh <k5-cli> -- vault_run_agent_passport.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2CLI="$CLI_UNDER_TEST"
for v in $(env | cut -d= -f1 | grep -E '^(K2|K5|K2SO)_' | grep -v '^K5_CLI_UNDER_TEST$' || true); do unset "$v"; done
command -v python3 >/dev/null || { echo "FAIL: python3 is required" >&2; exit 1; }

DAEMON=""
for cand in "${CARGO_TARGET_DIR:-$ROOT/target}/debug/k2-daemon" "${CARGO_TARGET_DIR:-$ROOT/target}/release/k2-daemon"; do
    [ -x "$cand" ] && { DAEMON="$cand"; break; }
done
[ -n "$DAEMON" ] || { echo "FAIL: build k2-daemon first" >&2; exit 1; }

# Short: the cell sockets live under this HOME and must stay under ~104 bytes.
SANDBOX="$(mktemp -d /tmp/k2vra-XXXXXX)"
SANDBOX="$(cd "$SANDBOX" && pwd -P)"
PIDS=()
pass=0
HOME_A="$SANDBOX/h"
SHIM="$SANDBOX/shim"
cleanup() {
    for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null || true; done
    sleep 0.3
    for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill -9 "$p" 2>/dev/null || true; done
    rm -rf "$SANDBOX"
}
trap cleanup EXIT
fail() {
    echo "FAIL: $*" >&2
    echo "--- daemon log tail" >&2; tail -30 "$SANDBOX/daemon.log" >&2 || true
    exit 1
}
ok() { pass=$((pass + 1)); echo "  ok  $*"; }
has() { grep -Fq -- "$2" <<<"$1" || fail "missing '$2' in: $1"; }
hasnt() { if grep -Fq -- "$2" <<<"$1"; then fail "unexpected '$2' in: $1"; fi; }
run() { set +e; out="$("$@" 2>"$SANDBOX/stderr")"; rc=$?; err="$(cat "$SANDBOX/stderr")"; set -e; }

mkdir -p "$HOME_A/tmp" "$HOME_A/run" "$SHIM"
cat >"$SHIM/claude" <<EOF
#!/bin/sh
case "\$1" in --version|-v|version) echo "0.0.0-shim"; exit 0 ;; esac
env >"$SHIM/claude.env"
exec cat
EOF
chmod +x "$SHIM/claude"
TMPDIR="$HOME_A/tmp" XDG_RUNTIME_DIR="$HOME_A/run" K2_RUNTIME_DIR= HOME="$HOME_A" K2_AIRGAP=1 \
    K2_TEST_AGENT_SHIM_DIR="$SHIM" K2_HEARTBEAT_NO_SELF_HEAL=1 \
    "$DAEMON" >"$SANDBOX/daemon.log" 2>&1 &
PIDS+=("$!")
for _ in $(seq 1 150); do
    [ -s "$HOME_A/.k2/heartbeat.port" ] && [ -s "$HOME_A/.k2/heartbeat.token" ] && break
    sleep 0.2
done
[ -s "$HOME_A/.k2/heartbeat.port" ] || fail "the daemon wrote its port"
PORT="$(cat "$HOME_A/.k2/heartbeat.port")"
OWNER="$(cat "$HOME_A/.k2/heartbeat.token")"
for _ in $(seq 1 150); do
    curl -sf "http://127.0.0.1:$PORT/boot-status" | grep -q '"ready"' && break
    sleep 0.2
done
ok "daemon up on $PORT"

owner_k2() {
    env -i HOME="$HOME_A" PATH="$PATH" K2_AIRGAP=1 K2_PORT="$PORT" "$K2CLI" "$@"
}
# The agent's CLI: what K2 put in its session (passport, cell socket, port,
# folder), nothing else. RUN_OUT is the test's own, for the child to write.
agent_k2() {
    local envf="$1" dir="$2"; shift 2
    local pp sock
    pp="$(sed -n 's/^K2_HOOK_TOKEN=//p' "$envf" | head -1)"
    sock="$(sed -n 's/^K2_HOOK_SOCK=//p' "$envf" | head -1)"
    env -i HOME="$HOME_A" PATH="$PATH" K2_AIRGAP=1 K2_HOST=127.0.0.1 K2_PORT="$PORT" \
        K2_HOOK_TOKEN="$pp" K2_HOOK_SOCK="$sock" K2_PROJECT_PATH="$dir" RUN_OUT="$SANDBOX/child" "$K2CLI" "$@"
}
hire() {
    local dir="$SANDBOX/w/$1"
    mkdir -p "$SANDBOX/w"
    owner_k2 agent hire "$dir" --name "$1" --json >"$SANDBOX/hire.json" || fail "hire $1: $(cat "$SANDBOX/hire.json")"
    echo "$dir"
}
handle_of() {
    curl -s "http://127.0.0.1:$PORT/cli/projects/list?token=$OWNER" |
        python3 -c 'import json,sys
d=json.load(sys.stdin); want=sys.argv[1]
rows=d if isinstance(d,list) else (d.get("projects") or d.get("items") or [])
for p in rows:
    if p.get("path")==want: print(p.get("handle") or p.get("name")); break' "$1"
}
# Start the agent's pinned chat; keep the environment K2 gave it.
session_env_of() {
    rm -f "$SHIM/claude.env"
    owner_k2 agent restart "$1" --harness claude --json >/dev/null || fail "start the pinned chat of $1"
    for _ in $(seq 1 100); do [ -s "$SHIM/claude.env" ] && break; sleep 0.1; done
    [ -s "$SHIM/claude.env" ] || fail "the chat of $1 never started"
    cp "$SHIM/claude.env" "$2"
    grep -q '^K2_HOOK_TOKEN=.' "$2" || fail "no passport in the session of $1"
    local sock; sock="$(sed -n 's/^K2_HOOK_SOCK=//p' "$2" | head -1)"
    [ -S "$sock" ] || fail "no cell socket for $1 ($sock)"
}

VALUE="k2test-vrun-$RANDOM$RANDOM$RANDOM"

echo "== two agents, each in its own session =="
AGENT="$(hire runagent)"
OTHER="$(hire runother)"
HA="$(handle_of "$AGENT")"; [ -n "$HA" ] || fail "no handle for $AGENT"
session_env_of "$AGENT" "$SANDBOX/a.env"
session_env_of "$OTHER" "$SANDBOX/b.env"
PP="$(sed -n 's/^K2_HOOK_TOKEN=//p' "$SANDBOX/a.env" | head -1)"
ok "each agent has a passport and a cell socket"

echo "== the agent keeps a secret =="
run agent_k2 "$SANDBOX/a.env" "$AGENT" vault set PROBE_KEY --kind password --delivery env --ceiling env < <(printf %s "$VALUE")
[ "$rc" = 0 ] || fail "vault set exit $rc: $out $err"
ok "vault set PROBE_KEY (env)"

echo "== vault run reaches the vault =="
# The child writes the value and its environment's names to files the test
# reads (its output would be masked).
CHILD='printf "%s" "$PROBE_KEY" >"$RUN_OUT.value"; env >"$RUN_OUT.env"'
run agent_k2 "$SANDBOX/a.env" "$AGENT" vault run --secret PROBE_KEY -- sh -c "$CHILD"
[ "$rc" = 0 ] || fail "vault run exit $rc: $out $err"
hasnt "$err" "owner_only"
[ "$(cat "$SANDBOX/child.value")" = "$VALUE" ] || fail "the command didn't get the value"
hasnt "$(cat "$SANDBOX/child.env")" "$PP"
hasnt "$(cut -d= -f1 "$SANDBOX/child.env")" "K2_HOOK_TOKEN"
has "$(cat "$SANDBOX/child.env")" "K2_NO_OWNER_FALLBACK=1"
ok "the command got PROBE_KEY, and not the passport"

run agent_k2 "$SANDBOX/a.env" "$AGENT" vault run --secret K2_AUDIT_PROBE_NOPE -- true
[ "$rc" = 4 ] || fail "a missing secret: exit $rc (want 4): $out $err"
has "$err" "no such secret"
hasnt "$err" "owner_only"
hasnt "$err" "It can't be requested."
ok "a missing secret is exit 4, no such secret"

echo "== the other workspace's agent =="
rm -f "$SANDBOX/child.value"
run agent_k2 "$SANDBOX/b.env" "$OTHER" vault run --secret PROBE_KEY -- sh -c "$CHILD"
[ "$rc" = 4 ] || fail "the other agent by name: exit $rc (want 4): $out $err"
[ ! -e "$SANDBOX/child.value" ] || fail "the other agent's command ran"
run agent_k2 "$SANDBOX/b.env" "$OTHER" vault run --secret PROBE_KEY --scope "ws:$HA" -- sh -c "$CHILD"
# Named by its scope: the one answer for another workspace's name it
# can't reach, as fetch, env-file and file give it. Exit 3, never the value.
[ "$rc" = 3 ] || fail "the other agent by scope: exit $rc (want 3): $out $err"
has "$err" "secret_out_of_reach"
[ ! -e "$SANDBOX/child.value" ] || fail "the other agent's command ran"
hasnt "$out$err" "$VALUE"
ok "refused by name and by --scope ws:$HA; nothing ran"

hasnt "$(cat "$SANDBOX/daemon.log")" "$VALUE"
echo "PASS: $pass checks"
