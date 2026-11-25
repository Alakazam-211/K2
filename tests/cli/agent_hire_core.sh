#!/usr/bin/env bash
# 0.45.6 agent hire (prd-agent-hire-templates-v1 "build A"): `k2 agent hire`
# runs its create/persona/register/db steps on the daemon's shared hire core
# (POST /cli/agents/hire); the people's verbs for recipe hires, team links,
# the hire root and the `k2 msg who` sender check work end to end.
#
# Sandbox daemon under a temp HOME (worktree build), air-gapped, no member
# launches, an empty agent shim dir so nothing real can spawn. No vault
# confirm here (that needs a person; the Rust tests cover the mint).
# bash-only: reads cli/k2 as source; the parity gate skips it for the binary.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2_CLI="$CLI_BASH_SOURCE"
[ -x "$K2_CLI" ] || { echo "FAIL: $K2_CLI not executable" >&2; exit 1; }
command -v jq >/dev/null || { echo "FAIL: jq is required" >&2; exit 1; }

for v in $(env | cut -d= -f1 | grep -E '^(K2|K2SO)_' || true); do unset "$v"; done
export K2_AIRGAP=1
SHIM_DIR="$(mktemp -d -t k2-hire-shim-XXXXXX)"
export K2_TEST_AGENT_SHIM_DIR="$SHIM_DIR"

source "$SCRIPT_DIR/_sandbox_daemon.sh"
sandbox_daemon_start
trap '_sandbox_daemon_cleanup; rm -rf "$SHIM_DIR"' EXIT

WORK="$SANDBOX_HOME/work"
mkdir -p "$WORK"

k2() {
    env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 \
        K2_PORT="$K2SO_PORT" K2_PROJECT_PATH="$WORK" "$K2_CLI" "$@"
}

pass=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "  PASS: $*"; pass=$((pass + 1)); }
step_status() { jq -r --arg s "$1" '[.actions[] | select(.step == $s) | .status] | first // ""'; }

echo "== tool policy: agent team/instances carry the passport =="
eval "$(sed -n '/^# BEGIN_CLI_TOOL_POLICY/,/^# END_CLI_TOOL_POLICY/p' "$K2_CLI")"
[ "$(_cli_tool_id_for_verb agent team)" = "agent-teams" ] || fail "agent team tool id"
[ "$(_cli_tool_id_for_verb agent instances)" = "agent-teams" ] || fail "agent instances tool id"
[ "$(_cli_tool_default_mode agent-teams)" = "id" ] || fail "agent-teams is an id tool"
_cli_tool_is_locked agent-teams || fail "agent-teams is locked"
[ "$(_cli_tool_id_for_verb agent hire)" = "" ] || fail "agent hire stays open until noun tiers S6"
[ "$(_cli_tool_id_for_verb agent)" = "" ] || fail "bare agent unchanged"
ok "sub-verb aware mapping (HT14)"

echo "== k2 agent hire runs on the daemon hire core =="
dir="$WORK/core-$RANDOM$RANDOM"
out="$(k2 agent hire "$dir" --name "Core Agent" --template worker --db-access read --json)"
[ "$(jq -r .ok <<<"$out")" = "true" ] || fail "hire: $out"
[ "$(step_status register-workspace <<<"$out")" = "done" ] || fail "register via core: $out"
[ "$(step_status write-persona <<<"$out")" = "done" ] || fail "persona via core: $out"
[ "$(step_status set-db-access <<<"$out")" = "done" ] || fail "db access via core: $out"
# 0.46.12: `worker` is the General template; the daemon writes the persona.
grep -q "You are Core Agent. You help" "$dir/.k2/agent/ROLE.md" || fail "template persona written: $(cat "$dir/.k2/agent/ROLE.md")"
grep -q '^id = "general"' "$dir/.k2/agent/template.lock" || fail "template lock written"
[ "$(step_status apply-template <<<"$out")" = "done" ] || fail "apply-template via core: $out"
[ -f "$dir/.k2/wiki/About my person.md" ] || fail "starter note written"
conf="$(k2 agent conf "$dir" --json)"
[ "$(jq -r .name <<<"$conf")" = "Core Agent" ] || fail "name: $conf"
again="$(k2 agent hire "$dir" --name "Core Agent" --template worker --db-access read --json)"
[ "$(jq -r .changed <<<"$again")" = "false" ] || fail "re-hire converges: $again"
ok "create + converge"

echo "== a new agent's folder is a git repo (0.46.19) =="
step_reason() { jq -r --arg s "$1" '[.actions[] | select(.step == $s) | .reason] | first // ""'; }
[ "$(step_status git-init <<<"$out")" = "done" ] || fail "git-init on the first hire: $out"
[ "$(step_reason git-init <<<"$again")" = "already a workspace" ] || fail "a re-hire adds no repo: $again"
[ -d "$dir/.git" ] && [ -f "$dir/.gitignore" ] || fail "repo and .gitignore in $dir"
[ "$(git -C "$dir" symbolic-ref HEAD)" = "refs/heads/main" ] || fail "on main"
[ -z "$(git -C "$dir" rev-list --all)" ] || fail "no commit is made"
git -C "$dir" check-ignore -q .k2/inbox/m.md || fail ".k2/inbox ignored"
! git -C "$dir" check-ignore -q .k2/wiki/Home.md || fail ".k2/wiki stays in"
d2="$WORK/plain-$RANDOM$RANDOM"
plan_txt="$(k2 agent hire "$d2" --dry-run)"
grep -q '^  \[would apply\]  git-init: a git repo on main' <<<"$plan_txt" || fail "dry run shows the step: $plan_txt"
[ ! -e "$d2" ] || fail "a dry run writes nothing"
nogit="$(k2 agent hire "$d2" --no-git --json)"
[ "$(step_status git-init <<<"$nogit")" = "skipped" ] && [ "$(step_reason git-init <<<"$nogit")" = "no-git" ] || fail "--no-git: $nogit"
[ ! -e "$d2/.git" ] && [ ! -e "$d2/.gitignore" ] || fail "--no-git makes neither"
parent="$WORK/repo-$RANDOM$RANDOM"
mkdir -p "$parent" && git -C "$parent" init -q -b main
head_before="$(cat "$parent/.git/HEAD")"
plan_txt="$(k2 agent hire "$parent/agent" --dry-run)"
grep -q "^  \[skipped\]      git-init  (already inside a repo at $parent)" <<<"$plan_txt" || fail "dry run names the repo: $plan_txt"
inside="$(k2 agent hire "$parent/agent" --json)"
[ "$(step_status git-init <<<"$inside")" = "skipped" ] || fail "inside a repo: $inside"
case "$(step_reason git-init <<<"$inside")" in "already inside a repo at "*) ;; *) fail "reason: $inside" ;; esac
[ ! -e "$parent/agent/.git" ] && [ ! -e "$parent/.gitignore" ] || fail "no nested repo, nothing in the parent"
[ "$(cat "$parent/.git/HEAD")" = "$head_before" ] || fail "the parent's repo untouched"
mine="$WORK/mine-$RANDOM$RANDOM"
mkdir -p "$mine" && printf 'node_modules/\n' >"$mine/.gitignore"
k2 agent hire "$mine" --json >/dev/null || fail "hire into a folder with a .gitignore"
[ -d "$mine/.git" ] && [ "$(cat "$mine/.gitignore")" = "node_modules/" ] || fail "its own .gitignore kept"
ok "git-init: made, --no-git, inside a repo, own .gitignore kept, dry run"

echo "== template hire with no <dir>, list, show =="
k2 agent hire-root set "$SANDBOX_HOME/agents" >/dev/null
plan="$(k2 agent hire --template writer --name "Max Example" --dry-run --json)"
[ "$(jq -r .dryRun <<<"$plan")" = "true" ] || fail "dry run: $plan"
case "$(jq -r .path <<<"$plan")" in "$SANDBOX_HOME/agents/"*) ;; *) fail "no-dir path under the hire root: $plan" ;; esac
[ ! -e "$(jq -r .path <<<"$plan")" ] || fail "a dry run writes nothing"
k2 agent hire --template writer --name "Max Example" --json >"$SANDBOX_HOME/writer.json" || fail "no-dir hire: $(cat "$SANDBOX_HOME/writer.json")"
wpath="$(jq -r .path "$SANDBOX_HOME/writer.json")"
[ -f "$wpath/.k2/wiki/Voice and style.md" ] || fail "writer starter in $wpath"
k2 agent template list | grep -q "^  general " || fail "list shows general"
k2 agent template show qa | grep -q "^Reviewer (reviewer)" || fail "qa is the Reviewer"
set +e; k2 agent template show boss >/dev/null 2>&1; rc=$?; set -e
[ "$rc" = "4" ] || fail "unknown template exits 4 (got $rc)"
set +e; k2 agent hire "$wpath" --template ops >/dev/null 2>&1; rc=$?; set -e
[ "$rc" = "3" ] || fail "a second template on one agent is refused with 3 (got $rc)"
ok "template hire, list, show"

echo "== hire root =="
k2 agent hire-root set "$SANDBOX_HOME/agents" >/dev/null
root="$(k2 agent hire-root)"
case "$root" in *"/agents") ;; *) fail "hire root: $root" ;; esac
case "$root" in *"(default)"*) fail "root still default: $root" ;; esac
ok "owner sets the hire root"

echo "== recipe hire, team, links, retire =="
recipe="$WORK/desk.json"
cat >"$recipe" <<'JSON'
{
  "team": { "name": "CLI Desk" },
  "members": [
    { "role": "librarian", "lead": true, "persona": "Index plan sets." },
    { "role": "sme", "heartbeats": [{ "name": "digest", "frequency": "daily", "spec": { "time": "07:00" } }] }
  ],
  "onBehalfOf": "cli test"
}
JSON
plan="$(k2 agent instances hire "$recipe" --dry-run --json)"
[ "$(jq -r '.plan.members[0].handle' <<<"$plan")" = "cli-desk-librarian" ] || fail "plan: $plan"
hired="$(k2 agent instances hire "$recipe" --key cli-desk-1 --json)"
inst="$(jq -r .instance <<<"$hired")"
[ "${inst#inst_}" != "$inst" ] || fail "instance id: $hired"
again="$(k2 agent instances hire "$recipe" --key cli-desk-1 --json)"
[ "$(jq -r .changed <<<"$again")" = "false" ] || fail "idempotent: $again"
k2 agent instances | grep -q "$inst" || fail "instances list"
link="$(k2 agent team link "$inst" "$dir" --scope '{"planSets":["ps-1"]}' --json)"
lid="$(jq -r .link.id <<<"$link")"
view="$(k2 agent team --workspace "$dir" --json)"
[ "$(jq -r '.servedBy[0].id' <<<"$view")" = "$lid" ] || fail "served by: $view"
served="$(k2 agent team served --workspace cli-desk-librarian)"
grep -q "$lid" <<<"$served" || fail "desk serves: $served"
set +e
env -i HOME="$SANDBOX_HOME" PATH="$PATH" K2_AIRGAP=1 K2_PORT="$K2SO_PORT" K2_PROJECT_PATH="$dir" \
    "$K2_CLI" connections remove cli-desk-librarian >"$WORK/rm.out" 2>"$WORK/rm.err"
rc=$?
set -e
[ "$rc" -ne 0 ] || fail "manual remove of a link edge must refuse"
grep -q "belongs to team link" "$WORK/rm.err" "$WORK/rm.out" || fail "refusal names the link: $(cat "$WORK/rm.err" "$WORK/rm.out")"
k2 agent team unlink "$lid" | grep -q "Unlinked" || fail "unlink"
ret="$(k2 agent instances retire "$inst" --json)"
[ "$(jq -r .status <<<"$ret")" = "retired" ] || fail "retire: $ret"
[ ! -e "$SANDBOX_HOME/agents/cli-desk-librarian" ] || fail "retired folder archived"
ok "recipe hire → link → unlink → retire"

echo "== sender check =="
set +e
k2 msg who m_0000000000 >/dev/null 2>"$WORK/who.err"
rc=$?
set -e
[ "$rc" = "4" ] || fail "unknown delivery id exit 4, got $rc: $(cat "$WORK/who.err")"
grep -q "never sent it" "$WORK/who.err" || fail "who refusal text: $(cat "$WORK/who.err")"
ok "k2 msg who refuses an id K2 never sent"

echo "== api-key create: hire limits need --hire =="
set +e
k2 api-key create --label x --max-live 3 >/dev/null 2>"$WORK/ak.err"
rc=$?
set -e
[ "$rc" = "2" ] || fail "limits without --hire exit 2, got $rc"
ok "limits without --hire refused"

echo
echo "Results: $pass passed"
