# BEGIN_CLI_HOME_GROUP
# `k2 home-group list | add` (0.47.1, prd-hire-placement-v1): a person's
# Home groups (the group bar on Home), and putting an agent in one:
#   GET  /cli/agents/home-groups       {ok, person, groups[{id, name}], focusGroupsOn}
#   POST /cli/agents/home-groups/add   {workspace, group, dryRun?}
# Rides the hire family's `id` tool (agent-teams): inside a K2 terminal it
# sends the session's passport, never the owner token. The owner and a
# signed-in person use their own Home groups; an agent uses its person's
# (the server owner's) while "Let this agent hire agents" is on, and puts
# only an agent it hired in one. Anything else is refused
# home_group_needs_person (exit 3): a person does it on Home (right-click
# the agent, Move to group…). Making a Home group is the person's.
# Exit: 0 ok · 1 error · 2 bad usage · 3 refused · 4 not found or ambiguous.

cmd_help_home_group() {
    cat <<'EOF'
%include cli/text/help/home-group.txt
EOF
}

_hg_usage() {
    if [ "${_HG_JSON:-false}" = true ]; then
        HINT="$1" python3 -c 'import json,os
print(json.dumps({"error": {"code": "usage", "hint": os.environ["HINT"] + " (usage: k2 home-group list | add <group> <workspace>)"}}))' >&2
    else
        echo "Error (usage): $1 (usage: k2 home-group list | add <group> <workspace>)" >&2
    fi
    exit 2
}

# Read "<body>\n<status>" on stdin; print the body of a good answer, else
# the error (its hint, and the permission card's line when there is one)
# and exit 3 (refused), 4 (not found or ambiguous) or 1.
_hg_check_answer() {
    WHAT="$1" HG_JSON="${_HG_JSON:-false}" python3 -c '
import json, os, sys
raw = sys.stdin.read()
body, _, status = raw.rpartition("\n")
try:
    status = int(status)
except ValueError:
    status = 0
as_json = os.environ["HG_JSON"] == "true"
def fail(code, hint, rc):
    if as_json:
        print(json.dumps({"error": {"code": code, "hint": hint}}), file=sys.stderr)
    else:
        print("Error (%s): %s" % (code, hint), file=sys.stderr)
    sys.exit(rc)
if status == 0:
    fail("daemon_unreachable", "no answer from the K2 daemon (%s)" % os.environ["WHAT"], 1)
try:
    d = json.loads(body)
except Exception:
    fail("daemon_error", "unparseable answer (HTTP %d): %s" % (status, body[:300]), 1)
err = d.get("error") if isinstance(d, dict) else None
if status >= 300 or err:
    if isinstance(err, dict):
        code, hint = err.get("code") or "error", err.get("hint") or err.get("message") or ""
    else:
        code, hint = "error", str(err or "HTTP %d" % status)
    if as_json:
        print(json.dumps(d), file=sys.stderr)
    else:
        print("Error (%s): %s" % (code, hint), file=sys.stderr)
    sys.exit(3 if status in (401, 403) else 4 if status == 404 or code in ("ambiguous", "no_home_groups") else 1)
sys.stdout.write(body)
'
}

cmd_home_group() {
    if _wants_help "$@"; then cmd_help_home_group; exit 0; fi
    # The bare noun (or flags only) is the list.
    local verb="list"
    case "${1:-}" in ""|-*) ;; *) verb="$1"; shift ;; esac
    local _HG_JSON=false dry_run=false args=() a ended=false
    for a in "$@"; do
        if [ "$ended" = true ]; then args+=("$a"); continue; fi
        case "$a" in
            --) ended=true ;;
            --json) _HG_JSON=true ;;
            --dry-run) dry_run=true ;;
            -*) _hg_usage "unknown flag '$a'" ;;
            *) args+=("$a") ;;
        esac
    done
    local n=${#args[@]} raw body
    case "$verb" in
        list|ls)
            [ "$n" -eq 0 ] || _hg_usage "list takes no arguments"
            [ "$dry_run" = false ] || _hg_usage "--dry-run goes with add"
            raw="$(cli_send_json GET /cli/agents/home-groups)"
            body="$(printf '%s' "$raw" | _hg_check_answer "/cli/agents/home-groups")" || exit $?
            printf '%s' "$body" | HG_JSON="$_HG_JSON" python3 -c '
import json, os, sys
d = json.loads(sys.stdin.read())
if os.environ["HG_JSON"] == "true":
    print(json.dumps(d))
    sys.exit(0)
groups = d.get("groups") if isinstance(d, dict) and isinstance(d.get("groups"), list) else []
groups = [g for g in groups if isinstance(g, dict)]
if not groups:
    print("No Home groups yet. They are made on Home (the group bar), by the person.")
    sys.exit(0)
for g in groups:
    print("  %-24s %s" % (str(g.get("name") or "?"), str(g.get("id") or "")))
'
            ;;
        add)
            [ "$n" -eq 2 ] || _hg_usage "add takes a group and a workspace"
            body="$(GROUP="${args[0]}" WS="${args[1]}" DRY="$dry_run" python3 -c '
import json, os
ws = os.environ["WS"]
if "/" in ws or ws in (".", ".."):
    ws = os.path.abspath(os.path.expanduser(ws))
b = {"group": os.environ["GROUP"], "workspace": ws}
if os.environ["DRY"] == "true":
    b["dryRun"] = True
print(json.dumps(b))')"
            raw="$(cli_send_json POST /cli/agents/home-groups/add "$body")"
            body="$(printf '%s' "$raw" | _hg_check_answer "/cli/agents/home-groups/add")" || exit $?
            printf '%s' "$body" | HG_JSON="$_HG_JSON" python3 -c '
import json, os, sys
d = json.loads(sys.stdin.read())
if os.environ["HG_JSON"] == "true":
    print(json.dumps(d))
    sys.exit(0)
if not isinstance(d, dict):
    d = {}
g = d.get("group") if isinstance(d.get("group"), dict) else {}
g = str(g.get("name") or "?")
w = str(d.get("workspace") or "it")
if d.get("dryRun"):
    print("DRY RUN: %s would go in Home group %s." % (w, g))
elif d.get("changed"):
    print("%s is in Home group %s now." % (w, g))
else:
    print("%s is in Home group %s already." % (w, g))
'
            ;;
        *) _hg_usage "unknown verb '$verb'" ;;
    esac
}
# END_CLI_HOME_GROUP
