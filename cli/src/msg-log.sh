# ── k2 msg log / k2 msg show (0.47.5) ────────────────────────────────
# Read this workspace's own messages: the ones it sent and the ones sent
# to it, federated ones too, from the delivery records the daemon writes
# (GET /cli/msg/log, /cli/msg/show). An agent reads its own workspace's
# only; the owner or an Admin names one with --workspace (default: this
# folder's). Read only: nothing is sent.

_msg_log_usage() {
    cat <<'EOF'
Usage: k2 msg log [--with <workspace|agent::host>] [--since <time>] [--dir in|out] [--limit N] [--json]

List this workspace's messages, newest first: the ones it sent and the
ones sent to it (messages to and from other servers too). One line each:
  <id>  <time, UTC>  <in|out|self>  <state>  <other side>  <summary>
  --with <ws>      only messages to or from this workspace (or agent::host)
  --since <time>   only messages at or after a UTC time (2026-12-11T16:00:00Z,
                   "2026-12-11 16:00", 2026-12-11), or an age (30m, 2h, 1d)
  --dir in|out     only the ones sent to it (in) or by it (out)
  --limit N        how many (default 20, at most 500)
  --workspace <ws> people only: which workspace (default: this folder's).
                   An agent reads its own workspace's messages only.
  --json           the daemon's answer as JSON

States:
  typed_in         typed in with Enter while the agent's prompt was idle
  typed_in_busy    typed in while the agent was mid-turn: its own CLI queued
                   it, and K2 can't see whether the agent read it
  waiting for a permission prompt to be answered (held_at_prompt in --json)
                   the agent has a question open on its screen, so nothing
                   was typed; it goes in when that is answered, or to the
                   recipient's inbox after 24 hours
  failed           not typed in (k2 msg show <id> says why)
  pending          no outcome yet (still sending, or the daemon stopped)
  sent_remote, queued_remote, declined_remote
                   to another server: it took it, it waits in this server's
                   outbox, or the other server declined it
  delivered, not_delivered
                   a message from before this list (no more detail)

k2 msg show <id> prints one message in full. A workspace named "log" or
"show" is reached with k2 msg -- log "text".
EOF
}

_msg_show_usage() {
    cat <<'EOF'
Usage: k2 msg show <m_…> [--json]

One of this workspace's messages in full: who sent it, to whom, when, its
state, the session it was typed into, the tries, whether the agent was
woken or mid-turn, any error, and its text. <m_…> is the id in
[from … · m_…] or from k2 msg log.
  --workspace <ws> people only: which workspace (default: this folder's)
  --json           the daemon's answer as JSON
Exit 4 when this workspace has no such message.
EOF
}

# _msg_log_read <log|show> <json>: print the daemon's answer.
_msg_log_read() {
    ML_MODE="$1" ML_JSON="$2" python3 -c '
import json, os, sys
raw = sys.stdin.read()
try:
    d = json.loads(raw)
except Exception:
    print("Error: daemon answered: %s" % raw[:300], file=sys.stderr); sys.exit(1)
err = d.get("error") if isinstance(d, dict) else None
if err:
    code = err.get("code", "") if isinstance(err, dict) else ""
    hint = err.get("hint", "") if isinstance(err, dict) else str(err)
    print("Error: %s%s" % ((code + ": ") if code else "", hint), file=sys.stderr)
    sys.exit({"not_found": 4, "usage": 2, "forbidden": 3}.get(code, 1))
if not isinstance(d, dict):
    print("Error: daemon answered: %s" % raw[:300], file=sys.stderr); sys.exit(1)
if os.environ.get("ML_JSON") == "true":
    print(json.dumps(d, indent=2)); sys.exit(0)
def f(m, k):
    v = m.get(k)
    return "" if v is None else str(v)
if os.environ.get("ML_MODE") == "show":
    view = d.get("view")
    for r in (view if isinstance(view, list) else []):
        if isinstance(r, list) and len(r) == 2:
            print("%-9s %s" % ("" if r[0] is None else str(r[0]), "" if r[1] is None else str(r[1])))
    t = d.get("text")
    if isinstance(t, str):
        print("")
        print(t)
    sys.exit(0)
# A held message and the agent pane states read as plain words
# (\x27: an apostrophe inside this single-quoted program).
WORDS = {"held_in_pane": "held in the agent\x27s pane", "waiting_in_turn": "waiting for the agent\x27s turn",
         "accepted": "accepted by the agent", "refused": "refused by the agent",
         "held_at_prompt": "waiting for a permission prompt to be answered"}
items = d.get("items")
rows = [m for m in (items if isinstance(items, list) else []) if isinstance(m, dict)]
for m in rows:
    st = f(m, "state")
    line = "%s  %s  %-4s  %-13s  %s" % (f(m, "id"), f(m, "time"), f(m, "dir"), WORDS.get(st, st), f(m, "peer"))
    s = f(m, "summary")
    print(line + ("  " + s if s else ""))
if not rows:
    print("No messages.")
if d.get("more") is True:
    print("Older ones match too: --limit N (up to 500) or --since <time>.")
'
}

cmd_msg_log() {
    local with="" since="" dir="" limit="" ws="" as_json=false
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _msg_log_usage; return 0 ;;
            --json) as_json=true; shift ;;
            --with|--since|--dir|--limit|--workspace)
                [ $# -ge 2 ] || { echo "k2 msg log: $1 needs a value (k2 msg log --help)" >&2; exit 2; }
                case "$1" in
                    --with) with="$2" ;;
                    --since) since="$2" ;;
                    --dir) dir="$2" ;;
                    --limit) limit="$2" ;;
                    --workspace) ws="$2" ;;
                esac
                shift 2 ;;
            *) echo "k2 msg log: unknown word '$1' (k2 msg log --help)" >&2; exit 2 ;;
        esac
    done
    local q=()
    [ -n "$ws" ] && q+=("workspace=$(urlencode "$ws")")
    [ -n "$with" ] && q+=("with=$(urlencode "$with")")
    [ -n "$since" ] && q+=("since=$(urlencode "$since")")
    [ -n "$dir" ] && q+=("dir=$(urlencode "$dir")")
    [ -n "$limit" ] && q+=("limit=$(urlencode "$limit")")
    cli_request "/cli/msg/log" ${q[@]+"${q[@]}"} | _msg_log_read log "$as_json"
}

cmd_msg_show() {
    local id="" ws="" as_json=false
    while [ $# -gt 0 ]; do
        case "$1" in
            -h|--help) _msg_show_usage; return 0 ;;
            --json) as_json=true; shift ;;
            --workspace)
                [ $# -ge 2 ] || { echo "k2 msg show: --workspace needs a value (k2 msg show --help)" >&2; exit 2; }
                ws="$2"; shift 2 ;;
            -*) echo "Usage: k2 msg show <m_…> [--json]  (unknown flag $1)" >&2; exit 2 ;;
            *)
                [ -z "$id" ] || { echo "Usage: k2 msg show <m_…> [--json]  (one id only)" >&2; exit 2; }
                id="$1"; shift ;;
        esac
    done
    [ -n "$id" ] || { echo "Usage: k2 msg show <m_…> [--json]  (the id in [from … · m_…], or from k2 msg log)" >&2; exit 2; }
    local q=("id=$(urlencode "$id")")
    [ -n "$ws" ] && q+=("workspace=$(urlencode "$ws")")
    cli_request "/cli/msg/show" "${q[@]}" | _msg_log_read show "$as_json"
}
