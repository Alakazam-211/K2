# BEGIN_CLI_ADMIN_AGENT
# ── `k2 admin-agent` — the K5 Admin Agent's switches (people) ────────
# An agent the owner lets manage other agents' permissions, never another
# admin agent and never itself. The daemon owns every rule; these are the
# people's verbs (/cli/admin-agent/{beta,switch,list,setup,undo,rules,
# release}) and the admin agent's own (/cli/admin-agent/{agents,show,set,
# pause,hire,retire,refresh,cards,answer,records,limits,policy}).
#
# Hidden while off. With the server switch off (every server today: the
# rules it needs aren't in this build) every surface prints today's bytes:
# `k2 admin-agent …` is an unknown command, `k2 help` has no line for it,
# `k2 study admin-agent` is an unknown topic, and it is not in
# `k2 --schema`. Where the CLI learns it:
#   - `beta`: one GET /cli/admin-agent/beta. A 200 means the switch can be
#     turned on here; anything else (409 admin_agents_not_available, no
#     daemon) is today's unknown command.
#   - every other verb, the help and the study page: /boot-status lists
#     admin-agents-v1 (the switch reads on), --max-time 1, cached per
#     process. Any failure = off.
#
# Owner only, both ways, from a terminal outside K2: on a Mac or Windows
# PC the daemon asks this computer's own check at once; otherwise it
# answers vault_presence_required with the check to get, which is asked
# here (the vault socket) and the verb is sent again with its token.

_K2_ADMIN_AGENTS_BOOT=""

# /boot-status lists admin-agents-v1 (cell socket inside a K2 cell, else TCP).
_admin_agents_listed() {
    if [ -z "$_K2_ADMIN_AGENTS_BOOT" ]; then
        _K2_ADMIN_AGENTS_BOOT=0
        local sock out="" _K2_CFG=""
        sock="$(_hook_sock)"
        if [ -n "${SCOPED_TOKEN:-}" ] && [ -n "$sock" ] && [ -S "$sock" ] && ! _cli_skip_uds; then
            out="$(_K2_CURL_TRIES=1 _k2_curl "$_K2_CFG" -s -G --unix-socket "$sock" "http://localhost/boot-status" \
                --connect-timeout 1 --max-time 1 2>/dev/null)" || out=""
        elif [ -n "${PORT:-}" ]; then
            # TCP: in a session whose cell socket isn't there, the passport,
            # never the owner token from disk (_k2_sock_fallback_token).
            local base _K2_TCP_TOKEN="${TOKEN:-}"
            _k2_sock_fallback_token "$sock" ""
            _k2_cfg_auth "$_K2_TCP_TOKEN"
            _k2_daemon_base base; out="$(_K2_CURL_TRIES=1 _k2_curl "$_K2_CFG" -s -G "${base}/boot-status" \
                --connect-timeout 1 --max-time 1 2>/dev/null)" || out=""
        fi
        if [ -n "$out" ] && printf '%s' "$out" | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    sys.exit(1)
f = v.get("features") if isinstance(v, dict) else None
sys.exit(0 if isinstance(f, list) and "admin-agents-v1" in f else 1)
' 2>/dev/null; then
            _K2_ADMIN_AGENTS_BOOT=1
        fi
    fi
    [ "$_K2_ADMIN_AGENTS_BOOT" = 1 ]
}

# `beta`: the server switch can be turned on here (its status answers 200).
_admin_agents_available() {
    [ -n "${PORT:-}" ] || return 1
    local raw
    raw="$(_compute_send GET /cli/admin-agent/beta "" tcp 2>/dev/null)" || return 1
    _compute_split "$raw"
    [ "$_CP_STATUS" = "200" ]
}

_admin_agent_usage() {
    cat <<'EOF'
Usage: k2 admin-agent <command>

An admin agent manages your other agents' permissions with its own
judgement and what its person tells it. It never acts on itself or on
another admin agent, never reads or receives a secret, never touches
people's logins, roles, phones or money, and never turns a fence off.
Only the owner turns it on or off, with this computer's own check.

People (a terminal outside K2):
  k2 admin-agent beta on|off|status [--json]   the server switch; off is never held back
  k2 admin-agent on <workspace> [--json]       make an agent an admin agent (the owner)
  k2 admin-agent off <workspace> [--json]      turn one agent's switch off (the owner)
  k2 admin-agent setup [--json]                make the server's lead agent its admin agent (the owner)
  k2 admin-agent list [--json]                 the admin agents
  k2 admin-agent undo <change> [--json]        undo one change it made
  k2 admin-agent release <handle> [--json]     free a folder and handle a retire held (the owner)
  k2 admin-agent policy <workspace> [--json]   its policy, rule by rule
  k2 admin-agent policy add <workspace> "<rule>" <scope>
  k2 admin-agent policy accept|reject|remove <workspace> <id>

The admin agent (its own session):
  k2 admin-agent agents [--json]               the agents it manages and their switches
  k2 admin-agent show <workspace> [--json]
  k2 admin-agent set <workspace> <switch> on|off --why "<one line>" [--source person|policy:<id>] [--core <core>]
  k2 admin-agent pause <workspace> --why "…" [--source …]      its heartbeats off, its session stopped
  k2 admin-agent hire <dir> --why "…" --source …  [--template <stored>]   a new agent, no permissions
  k2 admin-agent retire <workspace> --why "…" [--source …]     never forced; its name stays held
  k2 admin-agent refresh <workspace> --why "…" --source … [--note "…"]   its pinned chat starts again
  k2 admin-agent cards [--json]                open cards from the agents it manages
  k2 admin-agent answer <request id> allow|deny [--reason "…"]
  k2 admin-agent records [--workspace <ws>] [--tail N] [--json]
  k2 admin-agent limits [--json]
  k2 admin-agent policy [--json]               its accepted and proposed rules
  k2 admin-agent policy propose "<rule>" <scope>   a rule for its person to accept
  <scope>: --effect allow|ask --switch <switches|*> --agents <agents|*> --direction on|off|both

Rules: k2 study admin-agent
EOF
}

# The people's verbs never run from inside a K2 terminal (an agent's
# session never carries the owner's check).
_admin_agent_people_only() {
    if [ -n "${SCOPED_TOKEN:-}" ] || _envn_any HOOK_SOCK HOOK_TOKEN; then
        echo "admin_agent_person_only: the owner does this from a terminal outside K2 (or Settings → Workspaces / Agents → <agent> → Permissions). Agents: don't run it; tell your owner." >&2
        exit 3
    fi
}

# POST a switch body; on vault_presence_required for an admin-agent step,
# take this computer's check over the vault socket and send it again.
_admin_agent_send_checked() {
    local path="$1" body="$2" raw sid act tok
    raw="$(_compute_send POST "$path" "$body" tcp)"
    _compute_split "$raw"
    if [ "$_CP_STATUS" != "200" ]; then
        read -r act sid < <(printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
try:
    d = json.loads(sys.stdin.read() or "{}")
except Exception:
    d = {}
e = d.get("error") if isinstance(d, dict) else None
c = d.get("confirm") if isinstance(d, dict) else None
ok = isinstance(e, dict) and e.get("code") == "vault_presence_required" and isinstance(c, dict) and c.get("action") in ("admin-agent", "admin-agents")
print((c.get("action") + " " + (c.get("secretId") or "")) if ok else "")')
        if [ -n "${act:-}" ] && [ -n "${sid:-}" ] && [ -S "$(_vault_sock)" ]; then
            tok="$(_vault_confirm_token "$act" "$sid" "")" || exit 3
            body="$(printf '%s' "$body" | K2_AA_TOK="$tok" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
v["confirmToken"] = os.environ["K2_AA_TOK"]
print(json.dumps(v))')"
            tok=""
            raw="$(_compute_send POST "$path" "$body" tcp)"
            body=""
            _compute_split "$raw"
        fi
    fi
    [ "$_CP_STATUS" = "200" ] || _compute_fail "$_CP_STATUS" "$_CP_BODY"
}

# k2 admin-agent beta on|off|status [--json]
_admin_agent_beta() {
    local mode="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$mode" ]; then mode="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    case "${mode:-status}" in
        status) _compute_call GET /cli/admin-agent/beta "" tcp ;;
        on|off) _admin_agent_people_only; _admin_agent_send_checked /cli/admin-agent/beta "$(_compute_json K2_CJ_mode="$mode")" ;;
        *) echo "Error: the switch is on, off or status (got '$mode')" >&2; exit 2 ;;
    esac
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
state = "on" if v.get("on") else "off"
if "changed" in v and not v["changed"]:
    print("Admin agents were already %s on this server." % state)
else:
    print("Admin agents are %s on this server." % state)'
}

# k2 admin-agent on|off <workspace> [--json]
_admin_agent_switch() {
    local mode="$1" ws="" json_out=0
    shift
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$ws" ]; then ws="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$ws" ] || { _admin_agent_usage >&2; exit 2; }
    _admin_agent_people_only
    _admin_agent_send_checked /cli/admin-agent/switch "$(_compute_json K2_CJ_workspace="$ws" K2_CJ_mode="$mode")"
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | K2_AA_WS="$ws" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
ws = os.environ["K2_AA_WS"]
if not v.get("changed"):
    print("%s was already %s." % (ws, "an admin agent" if v.get("on") else "not an admin agent"))
elif v.get("on"):
    print("%s is an admin agent now. It manages your other agents’ permissions; you are told of every change." % ws)
else:
    print("%s is not an admin agent any more." % ws)'
}

# k2 admin-agent list [--json]
_admin_agent_list() {
    local json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            *) echo "Unknown argument: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
        esac
    done
    _compute_call GET /cli/admin-agent/list "" tcp
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
agents = v.get("agents") or []
print("Admin agents: %s on this server; %d agent(s)." % ("on" if v.get("on") else "off", len(agents)))
for a in agents:
    print("  %s" % a.get("workspace"))'
}

# ── the admin agent's own verbs (its live main session) ─────────────
# The daemon checks it is an admin agent's live main session; any other
# caller gets a plain 403. Sent the session's own way (the cell socket,
# else TCP with the passport), never with the owner token.

# A GET's query: each `key value` pair, URL-encoded.
_admin_agent_query() {
    python3 -c '
import sys, urllib.parse
a = sys.argv[1:]
print(urllib.parse.urlencode([(a[i], a[i + 1]) for i in range(0, len(a) - 1, 2) if a[i + 1]]))' "$@"
}

# Print the answer: --json as it came, else the reader's lines.
_admin_agent_show() {
    local json_out="$1" mode="$2"
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | K2_AA_MODE="$mode" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
m = os.environ["K2_AA_MODE"]
def sw(s):
    on = sorted(k for k, x in (s or {}).items() if x is True)
    return ", ".join(on) if on else "none on"
if m == "agents":
    a = v.get("agents") or []
    print("%d agent(s) you manage:" % len(a))
    for x in a:
        print("  %s: %s" % (x.get("handle"), sw(x.get("switches"))))
elif m == "show":
    print("%s: %s" % (v.get("handle"), sw(v.get("switches"))))
    for c in v.get("openCards") or []:
        print("  open card %s: %s" % (c.get("id"), c.get("action")))
elif m == "set":
    if v.get("filed"):
        print("Filed a card for a person: %s (%s). Keep working; they answer it." % (v.get("card"), v.get("action")))
    else:
        print("Done: %s is %s for %s (change %s). Your person was told and can undo it." % (v.get("switch"), "on" if v.get("value") else "off", v.get("workspace"), v.get("action")))
elif m == "cards":
    c = v.get("cards") or []
    print("%d open card(s) from agents you manage:" % len(c))
    for x in c:
        print("  %s  %s  %s: %s" % (x.get("id"), x.get("workspace"), x.get("action"), x.get("why")))
elif m == "answer":
    print("Added to the card, which stays open for a person: %s" % v.get("note"))
elif m == "records":
    r = v.get("records") or []
    print("%d change(s), %s:" % (len(r), v.get("note")))
    for x in r:
        print("  %s  %s %s %s=%s  %s" % (x.get("id"), x.get("kind"), x.get("target"), x.get("writer"), x.get("value"), x.get("outcome")))
elif m == "limits":
    for x in v.get("limits") or []:
        left = x.get("left")
        print("  %s: %s%s" % (x.get("cap"), x.get("max"), "" if left is None else " (%s left)" % left))
elif m == "policy":
    r = v.get("rules") or []
    print("%d rule(s):" % len(r))
    for x in r:
        sc = x.get("scope") or {}
        print("  %s [%s] %s (%s %s for %s, %s)" % (x.get("id"), x.get("state"), x.get("text"), sc.get("effect", "?"), ",".join(sc.get("switches") or []), ",".join(sc.get("agents") or []), sc.get("direction", "?")))
elif m == "propose":
    print("Proposed as rule %s. It is your policy once your person accepts it." % v.get("id"))
else:
    print(json.dumps(v))'
}

# k2 admin-agent agents|cards|limits|policy [--json]
_admin_agent_get() {
    local verb="$1" json_out=0
    shift
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            *) echo "Unknown argument: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
        esac
    done
    _compute_call GET "/cli/admin-agent/$verb" ""
    _admin_agent_show "$json_out" "$verb"
}

# k2 admin-agent show <workspace> [--json]
_admin_agent_show_one() {
    local ws="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$ws" ]; then ws="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$ws" ] || { _admin_agent_usage >&2; exit 2; }
    _compute_call GET /cli/admin-agent/show "$(_admin_agent_query workspace "$ws")"
    _admin_agent_show "$json_out" show
}

# k2 admin-agent set <workspace> <switch> on|off --why "…" [--source person|policy:<id>] [--core <core>] [--json]
_admin_agent_set() {
    local ws="" sw="" val="" why="" src="" core="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --why) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; why="$2"; shift 2 ;;
            --source) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; src="$2"; shift 2 ;;
            --core) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; core="$2"; shift 2 ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$ws" ]; then ws="$1"; elif [ -z "$sw" ]; then sw="$1"; elif [ -z "$val" ]; then val="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    case "$val" in on) val=true ;; off) val=false ;; *) echo "Error: the switch goes on or off (got '$val')" >&2; exit 2 ;; esac
    [ -n "$ws" ] && [ -n "$sw" ] && [ -n "$why" ] || { _admin_agent_usage >&2; exit 2; }
    local body
    body="$(K2_AA_WS="$ws" K2_AA_SW="$sw" K2_AA_VAL="$val" K2_AA_WHY="$why" K2_AA_SRC="$src" K2_AA_CORE="$core" python3 -c '
import json, os
e = os.environ
v = {"workspace": e["K2_AA_WS"], "switch": e["K2_AA_SW"], "value": e["K2_AA_VAL"] == "true", "why": e["K2_AA_WHY"]}
if e["K2_AA_SRC"]:
    v["source"] = e["K2_AA_SRC"]
if e["K2_AA_CORE"]:
    v["core"] = e["K2_AA_CORE"]
print(json.dumps(v))')"
    _compute_call POST /cli/admin-agent/set "$body"
    _admin_agent_show "$json_out" set
}

# k2 admin-agent answer <request id> allow|deny [--reason "…"] [--json]
_admin_agent_answer() {
    local id="" dec="" reason="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --reason) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; reason="$2"; shift 2 ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$id" ]; then id="$1"; elif [ -z "$dec" ]; then dec="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$id" ] && [ -n "$dec" ] || { _admin_agent_usage >&2; exit 2; }
    _compute_call POST /cli/admin-agent/answer "$(_compute_json K2_CJ_id="$id" K2_CJ_decision="$dec" K2_CJ_reason="$reason")"
    _admin_agent_show "$json_out" answer
}

# k2 admin-agent records [--workspace <ws>] [--tail N] [--json]
_admin_agent_records() {
    local ws="" tail="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --workspace) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; ws="$2"; shift 2 ;;
            --tail) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; tail="$2"; shift 2 ;;
            *) echo "Unknown argument: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
        esac
    done
    _compute_call GET /cli/admin-agent/records "$(_admin_agent_query workspace "$ws" tail "$tail")"
    _admin_agent_show "$json_out" records
}

# k2 admin-agent policy [propose "<rule>"]            (the admin agent)
# k2 admin-agent policy <workspace> [--json]          (a person)
# k2 admin-agent policy add <workspace> "<rule>"      (the owner)
# k2 admin-agent policy accept|reject|remove <workspace> <id>
# A rule's body: its words and its scope (what it allows, or says to ask
# first about). Every field is sent; the daemon refuses a scope that names
# no switch, agent or direction. With a workspace: a person's add.
_admin_agent_rule_body() {
    K2_AA_TEXT="$1" K2_AA_WS="$2" K2_AA_EFFECT="$3" K2_AA_SW="$4" K2_AA_AG="$5" K2_AA_DIR="$6" python3 -c '
import json, os
e = os.environ
split = lambda v: [x.strip() for x in v.split(",") if x.strip()]
v = {"text": e["K2_AA_TEXT"], "scope": {"effect": e["K2_AA_EFFECT"], "switches": split(e["K2_AA_SW"]), "agents": split(e["K2_AA_AG"]), "direction": e["K2_AA_DIR"]}}
if e["K2_AA_WS"]:
    v["workspace"] = e["K2_AA_WS"]
    v["op"] = "add"
print(json.dumps(v))'
}

_admin_agent_policy() {
    local json_out=0 args=() effect="" switches="" agents="" direction=""
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --effect) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; effect="$2"; shift 2 ;;
            --switch|--switches) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; switches="$2"; shift 2 ;;
            --agents) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; agents="$2"; shift 2 ;;
            --direction) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; direction="$2"; shift 2 ;;
            *) args+=("$1"); shift ;;
        esac
    done
    set -- ${args[@]+"${args[@]}"}
    if [ -n "${SCOPED_TOKEN:-}" ]; then
        case "${1:-}" in
            '') _compute_call GET /cli/admin-agent/policy ""; _admin_agent_show "$json_out" policy ;;
            propose) [ $# -eq 2 ] && [ -n "$effect" ] && [ -n "$switches" ] && [ -n "$agents" ] && [ -n "$direction" ] || { _admin_agent_usage >&2; exit 2; }
                _compute_call POST /cli/admin-agent/policy/propose "$(_admin_agent_rule_body "$2" "" "$effect" "$switches" "$agents" "$direction")"
                _admin_agent_show "$json_out" propose ;;
            *) echo "admin_agent_person_only: only a person changes an admin agent's policy; propose a rule instead (k2 admin-agent policy propose \"…\")" >&2; exit 3 ;;
        esac
        return 0
    fi
    case "${1:-}" in
        add) [ $# -eq 3 ] && [ -n "$effect" ] && [ -n "$switches" ] && [ -n "$agents" ] && [ -n "$direction" ] || { _admin_agent_usage >&2; exit 2; }
            _compute_call POST /cli/admin-agent/rules/edit "$(_admin_agent_rule_body "$3" "$2" "$effect" "$switches" "$agents" "$direction")" tcp ;;
        accept|reject|remove) [ $# -eq 3 ] || { _admin_agent_usage >&2; exit 2; }
            case "$3" in *[!0-9]*|'') echo "Error: the rule's id is a number (got '$3')" >&2; exit 2 ;; esac
            _compute_call POST /cli/admin-agent/rules/edit "$(K2_AA_WS="$2" K2_AA_OP="$1" K2_AA_ID="$3" python3 -c '
import json, os
print(json.dumps({"workspace": os.environ["K2_AA_WS"], "op": os.environ["K2_AA_OP"], "id": int(os.environ["K2_AA_ID"])}))')" tcp ;;
        '') _admin_agent_usage >&2; exit 2 ;;
        *) [ $# -eq 1 ] || { _admin_agent_usage >&2; exit 2; }
            _compute_call GET /cli/admin-agent/rules "$(_admin_agent_query workspace "$1")" tcp
            _admin_agent_show "$json_out" policy; return 0 ;;
    esac
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print("Rule %s: %s." % (v.get("id"), "changed" if v.get("changed") else "nothing to change"))'
}

# k2 admin-agent undo <change id> [--json]   (a person)
_admin_agent_undo() {
    local id="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$id" ]; then id="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    case "$id" in *[!0-9]*|'') echo "Error: the change's id is a number (got '$id')" >&2; exit 2 ;; esac
    _admin_agent_people_only
    _compute_call POST /cli/admin-agent/undo "$(K2_AA_ID="$id" python3 -c 'import json, os; print(json.dumps({"action": int(os.environ["K2_AA_ID"])}))')" tcp
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
if v.get("changed"):
    print("Undone: %s is %s for %s again." % (v.get("switch"), "on" if v.get("value") else "off", v.get("workspace")))
else:
    print("Change %s was already undone." % v.get("action"))'
}

# k2 admin-agent setup [--json]   (the owner: the server's Kessel, both switches, one check)
_admin_agent_setup() {
    local json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            *) echo "Unknown argument: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
        esac
    done
    _admin_agent_people_only
    _admin_agent_send_checked /cli/admin-agent/setup "{}"
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    echo "Your server's lead agent manages your other agents' permissions now. You can turn this off any time."
}

# k2 admin-agent pause|retire|refresh <workspace> --why "…" [--source person|policy:<id>] [--note "…"] [--json]
# k2 admin-agent hire <dir> --why "…" --source person|policy:<id> [--template <stored>] [--json]
_admin_agent_act() {
    local verb="$1" target="" why="" src="" note="" tpl="" json_out=0
    shift
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            --why) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; why="$2"; shift 2 ;;
            --source) [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; src="$2"; shift 2 ;;
            --note) [ "$verb" = refresh ] && [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; note="$2"; shift 2 ;;
            --template) [ "$verb" = hire ] && [ $# -ge 2 ] || { _admin_agent_usage >&2; exit 2; }; tpl="$2"; shift 2 ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$target" ]; then target="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$target" ] && [ -n "$why" ] || { _admin_agent_usage >&2; exit 2; }
    local body
    body="$(K2_AA_VERB="$verb" K2_AA_T="$target" K2_AA_WHY="$why" K2_AA_SRC="$src" K2_AA_NOTE="$note" K2_AA_TPL="$tpl" python3 -c '
import json, os
e = os.environ
v = {("dir" if e["K2_AA_VERB"] == "hire" else "workspace"): e["K2_AA_T"], "why": e["K2_AA_WHY"]}
for k, n in (("source", "K2_AA_SRC"), ("note", "K2_AA_NOTE"), ("template", "K2_AA_TPL")):
    if e[n]:
        v[k] = e[n]
print(json.dumps(v))')"
    _compute_call POST "/cli/admin-agent/$verb" "$body"
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | K2_AA_VERB="$verb" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
verb = os.environ["K2_AA_VERB"]
if verb == "pause":
    print("Paused %s: %d heartbeat(s) off%s (change %s). Your person was told." % (v.get("workspace"), len(v.get("heartbeatsPaused") or []), ", its session stopped" if v.get("sessionStopped") else "", v.get("action")))
elif verb == "hire":
    print("Hired %s at %s with no permissions%s (change %s). Your person was told." % (v.get("handle"), v.get("path"), ", fenced" if v.get("fenced") else "", v.get("action")))
elif verb == "retire":
    print("Retired %s; its folder and handle stay held until a person releases them (change %s). Your person was told." % (v.get("workspace"), v.get("action")))
else:
    print("Refreshed %s pinned chat (change %s). Your person was told." % (v.get("workspace"), v.get("action")))'
}

# k2 admin-agent release <handle|folder> [--json]   (the owner)
_admin_agent_release() {
    local name="" json_out=0
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _admin_agent_usage; return 0 ;;
            --json) json_out=1; shift ;;
            -*) echo "Unknown flag: $1" >&2; _admin_agent_usage >&2; exit 2 ;;
            *) if [ -z "$name" ]; then name="$1"; else _admin_agent_usage >&2; exit 2; fi; shift ;;
        esac
    done
    [ -n "$name" ] || { _admin_agent_usage >&2; exit 2; }
    _admin_agent_people_only
    _compute_call POST /cli/admin-agent/release "$(_compute_json K2_CJ_name="$name")" tcp
    if [ "$json_out" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print(("Released %s." if v.get("released") else "%s was not held.") % v.get("name"))'
}

_study_page_admin_agent() {
    cat <<'EOF'
%include cli/text/study/_admin-agent.txt
EOF
}

# For `k2 study`: the topic exists only inside a K2 cell (as the
# permissions topic: outside one, `k2 study` sends no request) and only
# while the switch reads on.
_admin_agent_study_on() {
    [ -n "${SCOPED_TOKEN:-}" ] && _admin_agents_listed
}

cmd_admin_agent() {
    local sub="${1:-}"
    case "$sub" in
        beta)
            if ! _admin_agents_listed && ! _admin_agents_available; then
                echo "Unknown command: admin-agent" >&2
                cmd_help
                exit 1
            fi
            shift
            _admin_agent_beta "$@"
            ;;
        *)
            if ! _admin_agents_listed; then
                echo "Unknown command: admin-agent" >&2
                cmd_help
                exit 1
            fi
            case "$sub" in
                ''|-h|--help|help) _admin_agent_usage ;;
                on|off) shift; _admin_agent_switch "$sub" "$@" ;;
                list) shift; _admin_agent_list "$@" ;;
                setup) shift; _admin_agent_setup "$@" ;;
                undo) shift; _admin_agent_undo "$@" ;;
                policy) shift; _admin_agent_policy "$@" ;;
                agents|cards|limits) shift; _admin_agent_get "$sub" "$@" ;;
                show) shift; _admin_agent_show_one "$@" ;;
                set) shift; _admin_agent_set "$@" ;;
                pause|hire|retire|refresh) shift; _admin_agent_act "$sub" "$@" ;;
                release) shift; _admin_agent_release "$@" ;;
                answer) shift; _admin_agent_answer "$@" ;;
                records) shift; _admin_agent_records "$@" ;;
                *) echo "Unknown admin-agent command: $sub" >&2; _admin_agent_usage >&2; exit 2 ;;
            esac
            ;;
    esac
}
# END_CLI_ADMIN_AGENT
