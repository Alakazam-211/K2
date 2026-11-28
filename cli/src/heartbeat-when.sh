
# ── Wake-when heartbeats (prd-heartbeat-when-v1, 0.46.19) ───────────────
# `heartbeat add NAME --when '<cmd>' | --when-file <script>`, `edit` with a
# check's flags, and `heartbeat signal check NAME [--dry-run]`. The daemon
# makes the heartbeat, its check job (<name>.when) and the pairing, runs the
# check, and writes every line these print (`text`): the CLI only sends.

# The reply's `text` lines on stdout. Exit 1 when the check failed.
_HBW_TEXT_PY='
import json, sys
try:
    d = json.loads(sys.stdin.read())
except Exception as e:
    print(f"Error: {e}", file=sys.stderr); sys.exit(1)
if not isinstance(d, dict):
    print("Error: unexpected reply from the daemon", file=sys.stderr); sys.exit(1)
lines = d.get("text")
if not isinstance(lines, list):
    print("Error: this daemon is older than wake-when heartbeats (--when). Update the host.", file=sys.stderr); sys.exit(1)
for l in lines:
    print(l)
sys.exit(1 if d.get("result") == "failed" else 0)
'

_HBW_NO_CLOCK="Error: A wake-when heartbeat has no clock: it wakes when its check finds something. Drop --daily, or make two heartbeats."

# A wake-when flag → its request parameter.
_hbw_param() {
    case "$1" in
        --check-every) echo checkEvery ;;
        --check-cron) echo checkCron ;;
        --cooldown) echo cooldown ;;
        --timeout) echo timeout ;;
        --fail-after) echo failAfter ;;
        --cwd) echo cwd ;;
    esac
}

# Send a wake-when write and print what the daemon says.
_hbw_send() {
    local endpoint="$1" params="$2" as_json="$3" resp
    resp=$(cli_send cli_request_post "$endpoint" "$params")
    if printf '%s' "$resp" | python3 -c "import json,sys; d=json.loads(sys.stdin.read()); sys.exit(0 if isinstance(d,dict) and 'error' in d else 1)" 2>/dev/null; then
        printf '%s' "$resp" | _hb_print_err
        return $?
    fi
    if [ "$as_json" = 1 ]; then
        printf '%s\n' "$resp"
        return 0
    fi
    printf '%s' "$resp" | python3 -c "$_HBW_TEXT_PY"
}

# `heartbeat add` and `edit` with a check's flags: one parser. $1 = add|edit.
_hbw_write() {
    local verb="$1"; shift
    local name="" when="" when_file="" have_when=0 have_file=0
    local instructions="" instructions_file="" have_instructions=0 tz="" have_tz=0 as_json=0
    local -a wp=()
    if [[ $# -gt 0 && "$1" != --* ]]; then
        name="$1"; shift
    fi
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --name) _need_value "$@"; name="$2"; shift 2 ;;
            --when) _need_value "$@"; when="$2"; have_when=1; shift 2 ;;
            --when-file) _need_value "$@"; when_file="$2"; have_file=1; shift 2 ;;
            --check-every|--check-cron|--cooldown|--timeout|--fail-after|--cwd)
                _need_value "$@"; wp+=("$(_hbw_param "$1")=$(urlencode "$2")"); shift 2 ;;
            --instructions) _need_value "$@"; instructions="$2"; have_instructions=1; shift 2 ;;
            --instructions-file) _need_value "$@"; instructions_file="$2"; have_instructions=1; shift 2 ;;
            --tz)
                [ $# -ge 2 ] || { echo "Error: --tz needs a zone (for example America/New_York), or server" >&2; exit 2; }
                tz="$2"; have_tz=1; shift 2 ;;
            --json) as_json=1; shift ;;
            --daily|--weekly|--monthly|--yearly|--hourly|--time|--days|--months|--start|--end|--every|--unit)
                echo "$_HBW_NO_CLOCK" >&2; exit 2 ;;
            *) echo "Error: unknown flag for a wake-when heartbeat: $1 (see 'k2 help heartbeat')" >&2; exit 2 ;;
        esac
    done
    if [ -z "$name" ]; then
        if [ "$verb" = add ]; then
            echo "Usage: k2 heartbeat add <name> --when '<command>'|--when-file <script> [--check-every 15m|--check-cron '<cron>'] [--cooldown 10m] [--timeout 1m] [--fail-after 3] [--cwd <dir>] [--instructions \"...\"|--instructions-file <path>]" >&2
        else
            echo "Usage: k2 heartbeat edit <name> [--when '<command>'|--when-file <script>] [--check-every 15m|--check-cron '<cron>'] [--cooldown 10m] [--timeout 1m] [--fail-after 3] [--cwd <dir>] [--instructions \"...\"]" >&2
        fi
        exit 1
    fi
    if [ "$have_when" = 1 ] && [ "$have_file" = 1 ]; then
        echo "Error: give --when '<command>' or --when-file <script>, not both" >&2
        exit 2
    fi
    if [ -n "$instructions_file" ]; then
        [ -f "$instructions_file" ] || { echo "Error: --instructions-file not found: $instructions_file" >&2; exit 1; }
        instructions="$(cat "$instructions_file")"
    fi
    local params="name=$(urlencode "$name")" p
    [ "$have_when" = 1 ] && params="${params}&when=$(urlencode "$when")"
    [ "$have_file" = 1 ] && params="${params}&whenFile=$(urlencode "$when_file")"
    for p in ${wp[@]+"${wp[@]}"}; do
        params="${params}&${p}"
    done
    if [ "$have_instructions" = 1 ]; then
        if [ "$verb" = edit ] && [ -z "$(printf '%s' "$instructions" | tr -d '[:space:]')" ]; then
            echo "Error: instructions cannot be blank" >&2
            exit 1
        fi
        [ -n "$instructions" ] && params="${params}&instructions=$(urlencode "$instructions")"
    fi
    [ "$have_tz" = 1 ] && params="${params}&tz=$(urlencode "$tz")"
    _hbw_send "/cli/heartbeat/$verb" "$params" "$as_json"
}

# The words of `heartbeat add` / `edit` name a check: --when, --when-file,
# or (edit) one of a check's own flags.
_hbw_wants() {
    local verb="$1" a; shift
    for a in "$@"; do
        case "$a" in
            --when|--when-file) return 0 ;;
            --check-every|--check-cron|--cooldown|--fail-after|--cwd|--timeout)
                [ "$verb" = edit ] && return 0 ;;
        esac
    done
    return 1
}

cmd_heartbeat_check() {
    local name="" dry=0 as_json=0
    while [[ $# -gt 0 ]]; do
        case "$1" in
            --dry-run) dry=1; shift ;;
            --json) as_json=1; shift ;;
            -*) echo "Error: unknown flag for heartbeat signal check: $1" >&2; exit 2 ;;
            *) [ -z "$name" ] && name="$1"; shift ;;
        esac
    done
    [ -z "$name" ] && { echo "Usage: k2 heartbeat signal check <name> [--dry-run] [--json]" >&2; exit 1; }
    local params="name=$(urlencode "$name")"
    [ "$dry" = 1 ] && params="${params}&dryRun=1"
    _hbw_send "/cli/heartbeat/check" "$params" "$as_json"
}
