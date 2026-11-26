# BEGIN_CLI_ADMIN_AGENT
# ── `k2 admin-agent` — the K5 Admin Agent's switches (people) ────────
# An agent the owner lets manage other agents' permissions, never another
# admin agent and never itself. The daemon owns every rule; these are the
# people's verbs, over /cli/admin-agent/{beta,switch,list}.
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
            local base
            _k2_cfg_auth "${TOKEN:-}"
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

An admin agent manages your other agents' permissions: it tightens on its
own and recommends each loosening on a card you approve with one tap. It
never acts on itself or on another admin agent. Only the owner turns it on
or off, with this computer's own check, from a terminal outside K2.

People (the owner, a terminal outside K2):
  k2 admin-agent beta on|off|status [--json]   the server switch; off is never held back
  k2 admin-agent on <workspace> [--json]       make an agent an admin agent
  k2 admin-agent off <workspace> [--json]      turn one agent's switch off
  k2 admin-agent list [--json]                 the admin agents (an admin may read it)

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
    print("%s is an admin agent now. It recommends every loosening on a card you approve." % ws)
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
                *) echo "Unknown admin-agent command: $sub" >&2; _admin_agent_usage >&2; exit 2 ;;
            esac
            ;;
    esac
}
# END_CLI_ADMIN_AGENT
