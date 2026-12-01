# ── `k2 permission` — permission cards (Beta) ────────────────────────
# PRD prd-agent-settings-cards-v1 rev 3.1 §11. The family exists only while
# the server's "Permission cards (Beta)" switch is on (the default from
# 0.46.11) and, for an agent, its own "Can ask for permission cards" switch
# too (off until a person turns it on). Otherwise `k2 permission …` says
# so, who turns it on and what to do meanwhile (_permission_off, 0.46.20;
# it was an unknown command), `k2 help` has no line for it, and `k2 study
# permissions` is an unknown topic. It is not in `k2 --schema` or the CLI
# explorer during Beta.
#
# The probe (§11.2): `GET /cli/permission/enabled`, --max-time 1. Inside a
# K2 cell it asks with the session passport (both switches); outside one,
# `k2 permission …` asks with the owner credential (the server switch).
# In an agent's session with no passport it asks nothing: off.
# `k2 help` / `k2 study` probe only inside a cell. Any failure = off.
# `k2 permission beta …` outside a cell skips the probe: it is how the
# owner turns the switch on from a terminal.

_K2_PERMISSION_ON=""

# One probe; prints nothing. Succeeds only on 200 {"enabled":true}.
_permission_probe() {
    local tok="$1" sock out="" _K2_CFG=""
    [ -n "$tok" ] || return 1
    sock="$(_hook_sock)"
    if [ -n "${SCOPED_TOKEN:-}" ] && [ "$tok" = "$SCOPED_TOKEN" ] && [ -n "$sock" ] && [ -S "$sock" ] && ! _cli_skip_uds; then
        _k2_cfg_add header "Authorization: Bearer ${tok}"
        out="$(_K2_CURL_TRIES=1 _k2_curl "$_K2_CFG" -s -G --unix-socket "$sock" "http://localhost/cli/permission/enabled" \
            --connect-timeout 1 --max-time 1 -w $'\n%{http_code}' 2>/dev/null)" || out=""
    elif [ -n "${PORT:-}" ]; then
        # TCP: the passport when that is what the caller asks with; else
        # $TOKEN through _k2_sock_fallback_token, so a session never sends
        # the owner token from disk. A session with no passport sends
        # nothing: permission cards read off (a help page that asks must
        # still print, so it is not the senders' one line and exit 1).
        local base _K2_TCP_TOKEN="$tok"
        if [ -z "${SCOPED_TOKEN:-}" ] || [ "$tok" != "$SCOPED_TOKEN" ]; then
            [ "$tok" = "${TOKEN:-}" ] || return 1
            if [ -z "${SCOPED_TOKEN:-}" ] && [ -n "$sock" ] && ! _cli_skip_uds && _k2_token_is_session_owner; then
                return 1
            fi
            _k2_sock_fallback_token "$sock" ""
        fi
        _k2_cfg_auth "$_K2_TCP_TOKEN"
        _k2_daemon_base base; out="$(_K2_CURL_TRIES=1 _k2_curl "$_K2_CFG" -s -G "${base}/cli/permission/enabled" \
            --connect-timeout 1 --max-time 1 -w $'\n%{http_code}' 2>/dev/null)" || out=""
    fi
    [[ "$out" == *$'\n200' ]] || return 1
    out="${out%$'\n200'}"
    _K2_PERMISSION_BODY="$out"
    printf '%s' "$out" | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    sys.exit(1)
sys.exit(0 if isinstance(v, dict) and v.get("enabled") is True else 1)
' 2>/dev/null
}

# For `k2 help` / `k2 study`: inside a K2 cell only, cached per process.
_permission_cli_enabled() {
    if [ -z "$_K2_PERMISSION_ON" ]; then
        _K2_PERMISSION_ON=0
        if [ -n "${SCOPED_TOKEN:-}" ] && _permission_probe "$SCOPED_TOKEN"; then
            _K2_PERMISSION_ON=1
        fi
    fi
    [ "$_K2_PERMISSION_ON" = 1 ]
}

# A help or study page through this filter names `k2 permission request`
# only where it exists (0.46.14): a line ending " #if-cards" is printed
# (without the tag) only while permission cards are on for this caller, a
# line ending " #if-no-cards" only while they're off; every other line as
# it is. Off, `k2 permission request` has no card to send, so those pages say
# what the owner can do instead.
_perm_lines() {
    local on=0 line
    if _permission_cli_enabled; then on=1; fi
    while IFS= read -r line || [ -n "$line" ]; do
        case "$line" in
            *' #if-cards') if [ "$on" = 1 ]; then printf '%s\n' "${line% #if-cards}"; fi ;;
            *' #if-no-cards') if [ "$on" = 0 ]; then printf '%s\n' "${line% #if-no-cards}"; fi ;;
            *) printf '%s\n' "$line" ;;
        esac
    done
    return 0
}

# For `k2 permission <sub>`: does the family exist for this caller?
_permission_family_available() {
    local sub="${1:-}"
    if [ -n "${SCOPED_TOKEN:-}" ]; then
        _permission_cli_enabled
        return
    fi
    [ "$sub" = "beta" ] && return 0
    _permission_probe "${TOKEN:-}"
}

_permission_usage() {
    cat <<'EOF'
Usage: k2 permission <command> (Beta)

Ask a person to allow what K2 refused you. Every refusal ends with the
exact command to run ("Ask with: …"), or "It can't be requested."

Agents (in a K2 terminal):
  k2 permission request <action> [key=value …] --why "<one line>" [--to <login>[,<login>…]] [--dry-run]
                                                   --to: only these people are asked (owners or
                                                   admins who may answer, or owner); else the
                                                   owner's default, else everyone who may answer
                                                   (--assign is the same flag, as on k2 app)
  k2 permission update <id> --why "<new facts>"   once, on a denied request
  k2 permission status [<id>]                      check once; never loop
  k2 permission cancel <id>
  k2 permission list [--area <area>] [--search <word>]

People (a terminal outside K2):
  k2 permission pending                            what waits on you
  k2 permission approve <id>
  k2 permission deny <id> [--reason "…"]
  k2 permission beta on|off|status                 the server switch (owner; on by default)
  k2 permission approvers [<login>[,<login>…]|everyone]
                                                   who agents' cards ask when an agent names no
                                                   one (owner to change; everyone by default)
  k2 permission agent <workspace> on|off           one agent's "Let this agent ask for
                                                   permission" (owner or admin; off until
                                                   someone turns it on)

Rules: k2 study permissions
EOF
    _permission_usage_tiers
}

# ── Two kinds of card (prd-permission-card-tiers-v1 §8.1) ────────────
# Behind the owner's `cardTiers` build switch: the daemon lists
# `card-tiers-v1` in /boot-status while it is on. With it off, every
# `k2 permission` byte is today's: no help lines, and `general`,
# `answers` and `agent <ws> general` are today's unknown command / usage.
#
# Where the CLI learns it (a help page sends no request it didn't before):
#   - the family's own probe answered (admin cards on): its body says
#     "cardTiers": true;
#   - otherwise (admin cards off, or a verb that must be sure): one
#     GET /boot-status, --max-time 1, cached per process. Any failure = off.
# The tier verbs never call /cli/permission/*, so they work while the
# admin server switch is off.

_K2_PERMISSION_BODY=""
_K2_CARD_TIERS_BOOT=""

# The family probe's body said the tiers are on.
_card_tiers_in_probe() {
    case "$_K2_PERMISSION_BODY" in
        *'"cardTiers":true'*|*'"cardTiers": true'*) return 0 ;;
    esac
    return 1
}

# One GET /boot-status (the cell socket inside a K2 cell, else TCP); true
# when its features list card-tiers-v1. Over TCP in a session, the
# passport, never the owner token from disk (_k2_sock_fallback_token); a
# session with no passport sends nothing and reads off (a help page that
# asks must still print, so it is not the senders' one line and exit 1).
_card_tiers_listed() {
    if [ -z "$_K2_CARD_TIERS_BOOT" ]; then
        _K2_CARD_TIERS_BOOT=0
        local sock out="" _K2_CFG=""
        sock="$(_hook_sock)"
        if [ -n "${SCOPED_TOKEN:-}" ] && [ -n "$sock" ] && [ -S "$sock" ] && ! _cli_skip_uds; then
            out="$(_K2_CURL_TRIES=1 _k2_curl "$_K2_CFG" -s -G --unix-socket "$sock" "http://localhost/boot-status" \
                --connect-timeout 1 --max-time 1 2>/dev/null)" || out=""
        elif [ -n "${PORT:-}" ] && { [ -n "${SCOPED_TOKEN:-}" ] || [ -z "$sock" ] || _cli_skip_uds || ! _k2_token_is_session_owner; }; then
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
sys.exit(0 if isinstance(f, list) and "card-tiers-v1" in f else 1)
' 2>/dev/null; then
            _K2_CARD_TIERS_BOOT=1
        fi
    fi
    [ "$_K2_CARD_TIERS_BOOT" = 1 ]
}

# For a tier verb: are the tiers on? The probe's word when it said so,
# else /boot-status.
_card_tiers_on() {
    _card_tiers_in_probe || _card_tiers_listed
}

# The help's tier lines, only while the tiers are on. Help never sends a
# request of its own: when the family's probe answered, its body decides;
# when no probe ran (`k2 permission beta --help` skips it), the help is
# today's, byte for byte; /boot-status only when the admin family isn't
# there (the tier verbs' own check already asked it).
_permission_usage_tiers() {
    if [ -n "$_K2_PERMISSION_BODY" ]; then
        _card_tiers_in_probe || return 0
    elif [ "${_K2_PERMISSION_FAMILY:-1}" = 0 ]; then
        _card_tiers_listed || return 0
    else
        return 0
    fi
    cat <<'EOF'

Two kinds of card (people, a terminal outside K2):
  k2 permission general on|off|status        agents asking their own person: choices, secrets
                                             and similar questions about their own things
                                             (owner; on by default)
  k2 permission agent <workspace> [admin|general] on|off
                                             one agent's switch (owner or admin; admin is the
                                             default word, so the form above still works;
                                             general is on until someone turns it off)
  k2 permission answers [--workspace <ws>] [--tier general|admin] [--tail N] [--json]
                                             the card answer record (owner or admin)
  k2 permission answers verify [--json]      check the record (tamper-evident up to the last
                                             vault anchor; later rows are self-reported)
EOF
}

# Is this command line one of the tier verbs, which work while the admin
# family is absent?
_permission_tier_words() {
    case "${1:-}" in
        general|answers) return 0 ;;
        agent) [ "${3:-}" = general ] ;;
        *) return 1 ;;
    esac
}

# `k2 permission general on|off|status` (owner).
_permission_general() {
    _permission_people_only general
    case "${1:-status}" in
        on|off)
            [ $# -le 1 ] || { echo "Usage: k2 permission general on|off|status" >&2; exit 2; }
            _permission_print general "$(cli_send_json POST /cli/settings/update "{\"generalCards\":$([ "$1" = on ] && echo true || echo false)}")"
            ;;
        status)
            local raw status body
            raw="$(cli_send_json GET /cli/cards/agents)"
            status="${raw##*$'\n'}"
            [ "${status:0:1}" = 2 ] || _permission_print general "$raw"
            body="${raw%$'\n'*}"
            printf '%s' "$body" | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    print("Error: no answer from the K2 daemon", file=sys.stderr); sys.exit(1)
def oo(x):
    return "on" if x is True else ("off" if x is False else "unknown")
print("Agents can ask their person (this server): %s" % oo(v.get("generalCards")))
print("Admin permission cards (this server): %s" % oo(v.get("permissionCards")))
agents = [a for a in (v.get("agents") or []) if isinstance(a, dict)]
if agents:
    w = max([len("Agent")] + [len(str(a.get("handle") or a.get("workspace") or "?")) for a in agents])
    print("")
    print("%-*s  %-18s  %s" % (w, "Agent", "Can ask its person", "Can ask for admin permission"))
    for a in agents:
        print("%-*s  %-18s  %s" % (w, a.get("handle") or a.get("workspace") or "?", oo(a.get("general")), oo(a.get("admin"))))
' || exit 1
            ;;
        *) echo "Usage: k2 permission general on|off|status" >&2; exit 2 ;;
    esac
}

# `k2 permission agent <workspace> general on|off` (owner or admin).
_permission_agent_general() {
    _permission_people_only agent
    local ws="${1:-}" onoff="${3:-}"
    if [ -z "$ws" ] || [ $# -ne 3 ]; then
        echo "Usage: k2 permission agent <workspace> [admin|general] on|off" >&2; exit 2
    fi
    case "$onoff" in on|off) ;; *) echo "Usage: k2 permission agent <workspace> [admin|general] on|off" >&2; exit 2 ;; esac
    _permission_print agent-general "$(cli_send_json POST /cli/agent-access/set "$(K2_PW="$ws" K2_PV="$onoff" python3 -c 'import json,os; print(json.dumps({"workspace": os.environ["K2_PW"], "toggle": "general_cards", "value": os.environ["K2_PV"] == "on"}))')")"
}

# `k2 permission answers verify`: GET /cli/cards/answers/verify, asked
# again from resume_after_seq while it answers incomplete (at most 50
# times). Exits 0 when the record checks out, 1 when it doesn't or can't
# be checked.
_permission_answers_verify() {
    local json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) json=1; shift ;;
            *) echo "Usage: k2 permission answers verify [--json]" >&2; exit 2 ;;
        esac
    done
    local raw status body q="" i=0
    while :; do
        raw="$(cli_send_json GET /cli/cards/answers/verify "$q")"
        status="${raw##*$'\n'}"
        [ "${status:0:1}" = 2 ] || _permission_print answers "$raw"
        body="${raw%$'\n'*}"
        q="$(printf '%s' "$body" | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    sys.exit(1)
if not isinstance(v, dict):
    sys.exit(1)
r = v.get("resume_after_seq")
if v.get("kind") == "incomplete" and isinstance(r, int):
    print("after_seq=%d" % r)
' 2>/dev/null)" || { echo "Error: no answer from the K2 daemon" >&2; exit 1; }
        i=$((i + 1))
        if [ -z "$q" ] || [ "$i" -ge 50 ]; then break; fi
    done
    printf '%s' "$body" | K2_PJ="$json" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
k = v.get("kind")
miss = v.get("missing_writes") or 0
if os.environ["K2_PJ"] == "1":
    print(json.dumps(v, indent=2))
    sys.exit(0 if k == "ok" and not miss else 1)
rows, total = v.get("rows", 0), v.get("total", 0)
un = v.get("unanchored_rows") or 0
if k == "ok" and v.get("anchors") != "checked":
    print("Checked without the vault anchors (%s): %s rows, each linked to the one before, all self-reported." % ("none saved yet" if v.get("anchors") == "none" else "the vault is locked or off", rows))
elif k == "ok":
    print("The record checks out: %s rows, each linked to the one before." % rows)
elif k == "broken":
    print("BROKEN at row %s: that row or one before it was changed." % v.get("broken_at"))
elif k == "anchor_mismatch":
    print("ANCHOR MISMATCH at row %s: the record does not match what the vault kept." % (v.get("broken_at") or v.get("last_anchor_seq")))
elif k == "truncated":
    print("TRUNCATED: rows are missing from the end (the vault kept a later row).")
elif k == "anchors_broken":
    print("VAULT LOG BROKEN: the vault audit log fails its check (rows were cut or changed), so the record cannot be checked against it.")
elif k == "incomplete":
    print("Checked %s of %s rows before the time ran out; run it again." % (rows, total))
elif k == "unavailable":
    print("The record cannot be checked right now (the vault is locked or the record cannot be read).")
else:
    print("Unknown result: %s" % k)
if v.get("last_anchor_seq") is not None:
    print("Last vault anchor: row %s. Tamper-evident up to it; %s later row%s self-reported." % (v["last_anchor_seq"], un, " is" if un == 1 else "s are"))
elif v.get("anchors") == "none" and k != "ok":
    print("No vault anchor yet: every row is self-reported.")
if miss:
    print("%s answer%s could not be written to the record." % (miss, "" if miss == 1 else "s"))
sys.exit(0 if k == "ok" and not miss else 1)
'
    exit $?
}

# `k2 permission answers [--workspace <ws>] [--tier general|admin]
# [--tail N] [--json]` (owner or admin): GET /cli/cards/answers, paged by
# after_seq (500 a page, at most 40 pages); the last N rows (20).
_permission_answers() {
    _permission_people_only answers
    if [ "${1:-}" = verify ]; then
        shift
        _permission_answers_verify "$@"
    fi
    local ws="" tier="" tail=20 json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --workspace) _need_value "$@"; ws="${2:-}"; shift 2 ;;
            --tier) _need_value "$@"; tier="${2:-}"; shift 2 ;;
            --tail) _need_value "$@"; tail="${2:-}"; shift 2 ;;
            --json) json=1; shift ;;
            *) echo "Usage: k2 permission answers [--workspace <ws>] [--tier general|admin] [--tail N] [--json]" >&2; exit 2 ;;
        esac
    done
    case "$tier" in ""|general|admin) ;; *) echo "Error: --tier is general or admin" >&2; exit 2 ;; esac
    case "$tail" in ''|*[!0-9]*) echo "Error: --tail takes a number of rows" >&2; exit 2 ;; esac
    local filt="" after=0 i=0 rows="" raw status body page next
    [ -n "$ws" ] && filt="${filt}&workspace=$(urlencode "$ws")"
    [ -n "$tier" ] && filt="${filt}&tier=$tier"
    while [ "$i" -lt 40 ]; do
        raw="$(cli_send_json GET /cli/cards/answers "after_seq=${after}&limit=500${filt}")"
        status="${raw##*$'\n'}"
        [ "${status:0:1}" = 2 ] || _permission_print answers "$raw"
        body="${raw%$'\n'*}"
        # Each row as one JSON line, then "#next <after_seq|-> <rows>".
        page="$(printf '%s' "$body" | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    sys.exit(1)
r = v.get("rows") if isinstance(v, dict) else None
if not isinstance(r, list):
    sys.exit(1)
for x in r:
    print(json.dumps(x, sort_keys=True))
n = v.get("next_after_seq")
print("#next %s %d" % (n if isinstance(n, int) else "-", len(r)))
' 2>/dev/null)" || { echo "Error: the K2 daemon sent no rows list" >&2; exit 1; }
        next="${page##*$'\n'}"
        if [ "$page" = "$next" ]; then page=""; else page="${page%$'\n'*}"; fi
        [ -n "$page" ] && rows="${rows}${page}"$'\n'
        set -- $next
        i=$((i + 1))
        if [ "$3" != 500 ] || [ "$2" = - ] || [ "$2" -le "$after" ]; then break; fi
        after="$2"
    done
    printf '%s' "$rows" | K2_PT="$tail" K2_PJ="$json" python3 -c '
import json, os, sys, time
rows = [json.loads(l) for l in sys.stdin.read().splitlines() if l.strip()]
n = int(os.environ["K2_PT"])
rows = rows[-n:] if n else []
if os.environ["K2_PJ"] == "1":
    print(json.dumps({"rows": rows}, indent=2))
    sys.exit(0)
if not rows:
    print("No card answers yet.")
    sys.exit(0)
def when(ts):
    try:
        return time.strftime("%Y-%m-%d %H:%M", time.localtime(int(ts)))
    except Exception:
        return str(ts)
def who(r):
    if r.get("approver_kind") == "k2":
        return "(closed by K2)"
    return r.get("approver_name") or r.get("approver_id") or "?"
def kind(r):
    return r.get("kind", "?") + ((":" + r["action"]) if r.get("action") else "")
def asker(r):
    return "K2" if r.get("asked_by_kind") == "k2" else (r.get("asked_by_workspace_id") or "-")
def where(r):
    p, s = r.get("place") or "none", r.get("surface") or "none"
    return p if s == "none" else "%s/%s" % (p, s)
head = ("Seq", "When", "Tier", "Card", "Asked by", "Answered by", "Answer", "Where")
table = [head] + [(str(r.get("seq", "?")), when(r.get("at")), r.get("tier", "?"), kind(r), asker(r), who(r), r.get("decision", "?"), where(r)) for r in rows]
w = [max(len(t[i]) for t in table) for i in range(len(head))]
for t in table:
    print("  ".join(c.ljust(w[i]) for i, c in enumerate(t)).rstrip())
' || exit 1
}

# Print a family answer ("<body>\n<status>" from cli_send_json) and exit
# with the documented code: 2xx 0, 400 2, 404 4, 403/409/429 3, else 1.
_permission_print() {
    local verb="$1" raw="$2" json="${3:-0}"
    local status="${raw##*$'\n'}" body="${raw%$'\n'*}"
    if [ "$status" = "000" ] || [ -z "$status" ]; then
        echo "Error: no answer from the K2 daemon" >&2
        exit 1
    fi
    if [ "$json" = 1 ] && [ "${status:0:1}" = 2 ]; then
        printf '%s\n' "$body"
        exit 0
    fi
    printf '%s' "$body" | _k2_hint_fill | K2_PV="$verb" K2_PS="$status" python3 -c '
import json, os, sys, time
verb, status = os.environ["K2_PV"], int(os.environ["K2_PS"])
raw = sys.stdin.read()
try:
    v = json.loads(raw)
except Exception:
    v = None
def when(ts):
    try:
        return time.strftime("%Y-%m-%d %H:%M", time.localtime(int(ts)))
    except Exception:
        return str(ts)
def expires_in(ts):
    try:
        s = int(ts) - int(time.time())
    except Exception:
        return ""
    if s <= 0:
        return "expired"
    d, h = s // 86400, (s % 86400) // 3600
    if d >= 1:
        return "expires in %d day%s" % (d, "" if d == 1 else "s")
    return "expires in %d hour%s" % (max(h, 1), "" if h == 1 else "s")
def people(r):
    out = []
    for p in r or []:
        if isinstance(p, dict):
            n = p.get("login") or p.get("name") or "?"
            role = p.get("role")
            out.append("%s (%s)" % (n, role) if role else n)
        else:
            out.append(str(p))
    return ", ".join(out) or "nobody yet"
if status >= 300 or not isinstance(v, dict):
    e = v.get("error") if isinstance(v, dict) else None
    code = e.get("code") if isinstance(e, dict) else (e if isinstance(e, str) else "error")
    hint = (e.get("hint") or e.get("message")) if isinstance(e, dict) else (v.get("hint") or v.get("message") if isinstance(v, dict) else None)
    if code == "recently_denied" and isinstance(v, dict):
        d = v.get("denied") or (e if isinstance(e, dict) else {})
        msg = "Denied by %s at %s" % (d.get("by", "?"), when(d.get("at"))) if d.get("by") else "Denied"
        if d.get("reason"):
            msg += ": \"%s\"" % d["reason"]
        print(msg + ".", file=sys.stderr)
        until = d.get("askAgainAt") or d.get("until")
        rid = d.get("id") or v.get("id") or "<id>"
        print("Ask again after %s, or add facts: k2 permission update %s --why \"…\"" % (when(until) if until else "24 hours", rid), file=sys.stderr)
    else:
        print("Error [%s]: %s" % (code, hint or raw.strip()[:300] or "status %d" % status), file=sys.stderr)
    sys.exit(0)
st = v.get("status")
if verb == "request":
    if v.get("dryRun") or ("text" in v and "id" not in v):
        print("Dry run: nothing was sent.")
        print("Card: %s" % (v.get("text") or ""))
        if v.get("consequences"):
            print("What it means: %s" % v["consequences"])
        print("Shown to: %s" % people(v.get("routedTo") or v.get("approvers")))
        if v.get("expiresIn"):
            print("Expires: %s" % v["expiresIn"])
    elif st == "already_pending" or v.get("code") == "already_pending":
        print("Already asked: %s (pending). Nothing new sent." % v.get("id", "?"))
    elif st == "already_done" or v.get("code") == "already_done":
        print("Already on: nothing to ask. Run your command again.")
    else:
        exp = expires_in(v.get("expiresAt"))
        print("Asked: %s (%s%s). Shown to: %s." % (v.get("id", "?"), st or "pending", "; " + exp if exp else "", people(v.get("routedTo"))))
        print("Card raised on your Thread%s: they answer it there (desktop, phone or web); you get one [permission:%s] turn with the answer." % (" (" + v["addr"] + ")" if v.get("addr") else "", v.get("id", "?")))
        if v.get("text"):
            print("Card: %s" % v["text"] + ("" if not v.get("duration") else " Lasts: %s." % v["duration"]))
elif verb in ("update", "cancel", "approve", "deny", "beta", "agent"):
    print(v.get("message") or v.get("hint") or "OK.")
elif verb == "general":
    s = v.get("settings", v)
    g = s.get("generalCards") if isinstance(s, dict) else None
    print("Agents can ask their person: %s." % ("on" if g is True else "off" if g is False else "unknown"))
elif verb == "agent-general":
    g = v.get("agentsCanAskPerson")
    print("%s can ask its person: %s." % (v.get("workspace") or "The agent", "on" if g is True else "off" if g is False else "unknown"))
else:
    [a.update(command="k2 <tail>".replace("<tail>", a["tail"])) for a in (v.get("actions") if verb == "list" and isinstance(v.get("actions"), list) else []) if isinstance(a, dict) and isinstance(a.get("tail"), str) and a["tail"]]; print(json.dumps(v, indent=2))
' || true
    case "$status" in
        2??) exit 0 ;;
        400|413) exit 2 ;;
        404) exit 4 ;;
        403|409|429) exit 3 ;;
        *) exit 1 ;;
    esac
}

# People verbs are refused inside a K2 terminal (§11.1): a person answers
# from a terminal outside K2, the app or the phone.
_permission_people_only() {
    if [ -n "${SCOPED_TOKEN:-}" ]; then
        echo "Error [person_only]: k2 permission $1 is for people, from a terminal outside K2 (or the K2 app). An agent asks with k2 permission request." >&2
        exit 3
    fi
}

_permission_request() {
    local action="" why="" dry=0 json=0 to="" kv=()
    while [ $# -gt 0 ]; do
        case "$1" in
            --why) [ $# -ge 2 ] || { echo "Error: --why needs a value" >&2; exit 2; }; why="$2"; shift 2 ;;
            --why=*) why="${1#--why=}"; shift ;;
            # 0.46.16: only these people are asked (each must be able to answer).
            # 0.46.17: --assign is the same flag (k2 app's name for it).
            --to|--assign) [ $# -ge 2 ] && [ -n "$2" ] || { echo "Error: $1 needs one or more logins, comma-separated ($1 ada,owner)" >&2; exit 2; }; to="$2"; shift 2 ;;
            --to=*|--assign=*) to="${1#*=}"; [ -n "$to" ] || { echo "Error: ${1%%=*} needs one or more logins, comma-separated (${1%%=*} ada,owner)" >&2; exit 2; }; shift ;;
            --dry-run) dry=1; shift ;;
            --json) json=1; shift ;;
            -h|--help) _permission_usage; exit 0 ;;
            --*) echo "Error: unknown flag '$1'" >&2; _permission_usage >&2; exit 2 ;;
            *=*) kv+=("$1"); shift ;;
            *)
                if [ -z "$action" ]; then action="$1"; shift
                else echo "Error: unexpected argument '$1' (values are key=value)" >&2; exit 2; fi ;;
        esac
    done
    [ -n "$action" ] || { echo "Usage: k2 permission request <action> [key=value …] --why \"<one line>\"" >&2; exit 2; }
    [ -n "$why" ] || { echo "Error [bad_why]: --why is required: one line, at most 200 characters, saying what you need it for" >&2; exit 2; }
    local body
    body="$(K2_PA="$action" K2_PW="$why" K2_PD="$dry" K2_PT="$to" python3 -c '
import json, os, sys
params = {}
for a in sys.argv[1:]:
    k, _, v = a.partition("=")
    params[k] = v
out = {"action": os.environ["K2_PA"], "params": params, "why": os.environ["K2_PW"]}
if os.environ["K2_PT"]:
    out["to"] = os.environ["K2_PT"]
if os.environ["K2_PD"] == "1":
    out["dryRun"] = True
print(json.dumps(out))
' "${kv[@]+"${kv[@]}"}")"
    _permission_print request "$(cli_send_json POST /cli/permission/request "$body")" "$json"
}

_permission_cmd() {
    # Help wins: -h or --help anywhere before `--` prints the usage and
    # sends nothing (`permission beta on --help` turned the switch on).
    if _wants_help "$@"; then _permission_usage; return 0; fi
    local sub="${1:-}"
    [ $# -gt 0 ] && shift
    case "$sub" in
        ""|help|-h|--help) _permission_usage ;;
        request|ask) _permission_request "$@" ;;
        update)
            local id="${1:-}" why=""
            [ -n "$id" ] && shift
            while [ $# -gt 0 ]; do
                case "$1" in
                    --why) _need_value "$@"; why="${2:-}"; shift 2 ;;
                    *) echo "Error: unexpected argument '$1'" >&2; exit 2 ;;
                esac
            done
            [ -n "$id" ] && [ -n "$why" ] || { echo "Usage: k2 permission update <id> --why \"<new facts>\"" >&2; exit 2; }
            _permission_print update "$(cli_send_json POST /cli/permission/update "$(K2_PI="$id" K2_PW="$why" python3 -c 'import json,os; print(json.dumps({"id": os.environ["K2_PI"], "why": os.environ["K2_PW"]}))')")"
            ;;
        status)
            local q=""
            [ -n "${1:-}" ] && q="id=$(urlencode "$1")"
            _permission_print status "$(cli_send_json GET /cli/permission/status "$q")"
            ;;
        cancel)
            [ -n "${1:-}" ] || { echo "Usage: k2 permission cancel <id>" >&2; exit 2; }
            _permission_print cancel "$(cli_send_json POST /cli/permission/cancel "$(K2_PI="$1" python3 -c 'import json,os; print(json.dumps({"id": os.environ["K2_PI"]}))')")"
            ;;
        list)
            local q="" area="" search=""
            while [ $# -gt 0 ]; do
                case "$1" in
                    --area) _need_value "$@"; area="${2:-}"; shift 2 ;;
                    --search) _need_value "$@"; search="${2:-}"; shift 2 ;;
                    *) echo "Error: unexpected argument '$1'" >&2; exit 2 ;;
                esac
            done
            [ -n "$area" ] && q="area=$(urlencode "$area")"
            [ -n "$search" ] && q="${q}${q:+&}search=$(urlencode "$search")"
            _permission_print list "$(cli_send_json GET /cli/permission/list "$q")"
            ;;
        pending)
            _permission_people_only pending
            _permission_print pending "$(cli_send_json GET /cli/permission/pending)"
            ;;
        approve|deny)
            _permission_people_only "$sub"
            local id="${1:-}" reason=""
            [ -n "$id" ] && shift
            while [ $# -gt 0 ]; do
                case "$1" in
                    --reason) _need_value "$@"; reason="${2:-}"; shift 2 ;;
                    *) echo "Error: unexpected argument '$1'" >&2; exit 2 ;;
                esac
            done
            [ -n "$id" ] || { echo "Usage: k2 permission $sub <id>" >&2; exit 2; }
            local pending answer body
            pending="$(cli_send_json GET /cli/permission/pending)"
            [ "$sub" = approve ] && answer="Allow" || answer="Deny"
            body="$(printf '%s' "${pending%$'\n'*}" | K2_PI="$id" K2_PA="$answer" K2_PR="$reason" python3 -c '
import json, os, sys
try:
    v = json.load(sys.stdin)
except Exception:
    sys.exit(1)
rid = os.environ["K2_PI"]
for r in v.get("requests") or []:
    if r.get("requestId") == rid:
        if os.environ["K2_PA"] == "Allow" and (r.get("proof") or {}).get("kind") == "confirm":
            print("CONFIRM")
            sys.exit(0)
        out = {"addr": r.get("addr"), "id": r.get("cardId"), "answer": os.environ["K2_PA"]}
        if os.environ["K2_PR"]:
            out["reason"] = os.environ["K2_PR"]
        print(json.dumps(out))
        sys.exit(0)
sys.exit(4)
' 2>/dev/null)" || {
                echo "Error [not_found]: no request $id waits on you (k2 permission pending)" >&2
                exit 4
            }
            if [ "$body" = "CONFIRM" ]; then
                echo "Error [vault_confirm_required]: $id needs the same confirm Settings takes. Approve it in the K2 app, on your phone, or in Settings." >&2
                exit 3
            fi
            _permission_print "$sub" "$(cli_send_json POST /cli/thread/answer "$body")"
            ;;
        beta)
            _permission_people_only beta
            case "${1:-status}" in
                on|off)
                    _permission_print beta "$(cli_send_json POST /cli/settings/update "{\"permissionCards\":$([ "$1" = on ] && echo true || echo false)}")"
                    ;;
                status)
                    local raw
                    raw="$(cli_send_json GET /cli/settings/get)"
                    printf '%s' "${raw%$'\n'*}" | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    print("Error: no answer from the K2 daemon", file=sys.stderr); sys.exit(1)
s = v.get("settings", v) if isinstance(v, dict) else {}
print("Let agents ask with permission cards: %s" % ("on" if s.get("permissionCards") is True else "off"))
'
                    ;;
                *) echo "Usage: k2 permission beta on|off|status" >&2; exit 2 ;;
            esac
            ;;
        approvers)
            # 0.46.16: who agents' cards ask when an agent names no one
            # (`permissionApprovers`; Settings → Access → Permission Cards).
            _permission_people_only approvers
            if [ $# -eq 0 ]; then
                local raw
                raw="$(cli_send_json GET /cli/settings/get)"
                printf '%s' "${raw%$'\n'*}" | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    print("Error: no answer from the K2 daemon", file=sys.stderr); sys.exit(1)
s = v.get("settings", v) if isinstance(v, dict) else {}
names = s.get("permissionApprovers") or []
print("Cards from agents ask: %s" % (", ".join(names) if names else "everyone who may answer (an owner or admin)"))
'
            else
                [ $# -eq 1 ] || { echo "Usage: k2 permission approvers [<login>[,<login>…]|everyone]" >&2; exit 2; }
                local body
                body="$(K2_PL="$1" python3 -c '
import json, os
raw = os.environ["K2_PL"].strip()
names = [] if raw.lower() == "everyone" else [n.strip() for n in raw.split(",") if n.strip()]
print(json.dumps({"permissionApprovers": names}))
')"
                _permission_print beta "$(cli_send_json POST /cli/settings/update "$body")"
            fi
            ;;
        general|answers)
            if ! _card_tiers_on; then
                echo "Error: unknown k2 permission command: $sub" >&2
                _permission_usage >&2
                exit 2
            fi
            if [ "$sub" = general ]; then _permission_general "$@"; else _permission_answers "$@"; fi
            ;;
        agent)
            # Two kinds of card: `agent <ws> general on|off`, and `agent <ws>
            # admin on|off` = today's `agent <ws> on|off`.
            if [ "${2:-}" = general ] && _card_tiers_on; then
                _permission_agent_general "$@"
            fi
            if [ "${2:-}" = admin ] && [ $# -eq 3 ] && _card_tiers_on; then
                set -- "$1" "$3"
            fi
            _permission_people_only agent
            local ws="${1:-}" onoff="${2:-}"
            case "$onoff" in on|off) ;; *) echo "Usage: k2 permission agent <workspace> on|off" >&2; exit 2 ;; esac
            _permission_print agent "$(cli_send_json POST /cli/agent-access/set "$(K2_PW="$ws" K2_PV="$onoff" python3 -c 'import json,os; print(json.dumps({"workspace": os.environ["K2_PW"], "toggle": "permission_cards", "value": os.environ["K2_PV"] == "on"}))')")"
            ;;
        *)
            echo "Error: unknown k2 permission command: $sub" >&2
            _permission_usage >&2
            exit 2
            ;;
    esac
}

# `k2 permission …` while the family is off for this caller (0.46.20,
# agent feedback 983bce27 and 2ccee574): the verb always exists, so a
# refusal's "Ask with:" line or a help page that names it is never an
# unknown command. It says what is off, who turns it on and what to do
# meanwhile, on stderr, exit 3; a help line prints the same on stdout,
# exit 0. An agent (a session passport) can't tell which switch is off:
# both are named. The send-feedback line only where agents may send it
# (_sf_agents_off_here).
_permission_off() {
    local out=2 rc=3
    if [ $# -eq 0 ] || [ "${1:-}" = help ] || _wants_help "$@"; then out=1; rc=0; fi
    if [ -n "${SCOPED_TOKEN:-}" ]; then
        {
            echo "Error: permission cards are off for this agent, so k2 permission has no card to send."
            echo "  Either this server's \"Permission cards (Beta)\" switch is off (the owner turns it on:"
            echo "  k2 permission beta on), or this agent's \"Let this agent ask for permission\" switch is"
            echo "  off (the owner or an admin turns it on: Settings → Access → Permission Cards, or"
            echo "  k2 permission agent <workspace> on from a terminal outside K2)."
            echo "Meanwhile, ask your person: k2 tickets ask \"<what you need, and why>\" (they answer in K2)."
            if ! _sf_agents_off_here; then
                echo "A problem with K2 itself: k2 send-feedback."
            fi
        } >&"$out"
    else
        {
            echo "Error: permission cards are off on this server (or K2 didn't answer), so k2 permission has"
            echo "  nothing to do. The owner turns them on: k2 permission beta on (or Settings → Access →"
            echo "  Permission Cards)."
        } >&"$out"
    fi
    exit "$rc"
}

# `k2 permission …` from the router: the family's verbs, or (off for this
# caller) _permission_off.
cmd_permission() {
    _K2_PERMISSION_FAMILY=1
    if ! _permission_family_available "${1:-}"; then
        # Two kinds of card: the tier verbs work while the admin family is
        # absent (they never call /cli/permission/*).
        if ! _permission_tier_words "$@" || ! _card_tiers_listed; then
            _permission_off "$@"
        fi
        _K2_PERMISSION_FAMILY=0
    fi
    # An `id` tool: inside a K2 cell the daemon sees the session passport,
    # never the owner token (outside one, the owner credential as usual).
    if [ -n "${SCOPED_TOKEN:-}" ] && [ -n "$(_hook_sock)" ]; then
        TOKEN="$SCOPED_TOKEN"
    fi
    _permission_cmd "$@"
}
# END_CLI_PERMISSION

# BEGIN_CLI_APPROVE
# `k2 approve` — signed approvals (prd-signed-approvals-v1 S1). An agent
# asks a person to approve exact bytes that a relying party wrote; the
# person approves on their phone (Face ID) and the phone signs the bytes.
# The daemon only carries them (/cli/approve/*); the relying party checks
# the signature itself. An `id` tool: inside a K2 terminal the daemon sees
# the session passport, never the owner token.
_approve_usage() {
    cat <<'EOF'
%include cli/text/help/approve.txt
EOF
}

# Print one request (agent view) in plain words.
_approve_print() {
    printf '%s' "$1" | python3 -c '
import json, sys, time
v = json.load(sys.stdin)
rows = v.get("requests")
def t(s):
    return time.strftime("%H:%M:%S UTC", time.gmtime(s)) if s else "-"
def line(r):
    out = "%s  %-9s  %s  to %s, answer by %s" % (r["id"], r["state"], r.get("kind", ""), r.get("person", ""), t(r.get("answerBy")))
    if r.get("state") in ("approved", "declined") and r.get("device"):
        out += "  (on %s)" % r["device"]
    return out
if rows is None:
    print(line(v))
elif not rows:
    print("No approval requests from this agent.")
else:
    for r in rows:
        print(line(r))
'
}

# Write the approval record of an approved request to a file.
_approve_write_record() {
    local body="$1" out="$2"
    printf '%s' "$body" | K2_AP_OUT="$out" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
rec = v.get("recordText")
if v.get("state") != "approved" or not isinstance(rec, str) or not rec:
    print("Error: %s is %s; there is no approval record to write" % (v.get("id"), v.get("state")), file=sys.stderr)
    sys.exit(1)
# Exactly as the phone wrote it: the relying party reads it strictly.
with open(os.environ["K2_AP_OUT"], "w") as f:
    f.write(rec)
print("Wrote the approval record to %s. Give it to the relying party: it checks the signature." % os.environ["K2_AP_OUT"])
'
}

# Wait for a final state; exit 0 approved, 1 otherwise.
_approve_wait() {
    local id="$1" out="$2" json="$3" state
    while :; do
        _compute_call GET /cli/approve/wait "id=$(urlencode "$id")&timeout=45"
        state="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("state",""))')"
        [ "$state" = waiting ] || break
    done
    if [ "$json" = 1 ]; then printf '%s\n' "$_CP_BODY"; else _approve_print "$_CP_BODY"; fi
    [ "$state" = approved ] || exit 1
    if [ -n "$out" ]; then _approve_write_record "$_CP_BODY" "$out" >&2 || exit 1; fi
}

_approve_request() {
    local payload="" to="" wait=0 out="" json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --payload) _need_value "$@"; payload="${2:-}"; shift 2 ;;
            --to) _need_value "$@"; to="${2:-}"; shift 2 ;;
            --wait) wait=1; shift ;;
            --out) _need_value "$@"; out="${2:-}"; shift 2 ;;
            --json) json=1; shift ;;
            -h|--help) _approve_usage; return 0 ;;
            *) echo "Error: unexpected argument '$1' (k2 approve --help)" >&2; exit 2 ;;
        esac
    done
    [ -n "$payload" ] || { echo "Usage: k2 approve request --payload <file> [--to <login>] [--wait] [--out <file>]" >&2; exit 2; }
    [ -f "$payload" ] || { echo "Error: no payload file at $payload" >&2; exit 2; }
    [ -z "$out" ] || [ "$wait" = 1 ] || { echo "Error: --out needs --wait (or use k2 approve status <id> --out <file> later)" >&2; exit 2; }
    local body
    body="$(K2_AP_FILE="$payload" K2_AP_TO="$to" python3 -c '
import base64, json, os
with open(os.environ["K2_AP_FILE"], "rb") as f:
    b = f.read()
out = {"payload_b64": base64.b64encode(b).decode("ascii")}
if os.environ["K2_AP_TO"]:
    out["to"] = os.environ["K2_AP_TO"]
print(json.dumps(out))
')"
    _compute_call POST /cli/approve/request "$body"
    local id
    id="$(printf '%s' "$_CP_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin)["id"])')"
    if [ "$wait" = 1 ]; then
        [ "$json" = 1 ] || echo "Asked: $id. Waiting for the answer on their phone…" >&2
        _approve_wait "$id" "$out" "$json"
        return 0
    fi
    if [ "$json" = 1 ]; then printf '%s\n' "$_CP_BODY"; return 0; fi
    _approve_print "$_CP_BODY"
    echo "They approve on their phone. Check with: k2 approve status $id (or ask again with --wait)."
}

# `k2 approve keys` (agent-access-signed-on-v1, 0.46.20): a person's phone
# approver keys, for turning an agent's permissions ON from that phone.
# The daemon enrols only from the person's own desktop sign-in (never a
# phone, the owner token or a passport), so `enrol` signs in as --login
# for this one run (the password typed, hidden), and signs out after.
# list and remove use this terminal's own credential.

# METHOD PATH PAYLOAD TOKEN: one TCP request with TOKEN as the Bearer
# (curl config on stdin, never argv). "<body>\n<status>" on stdout.
_approve_keys_send() {
    local method="$1" path="$2" payload="${3:-}" tok="${4:-}" out _K2_CFG=""
    if [ "$method" = GET ]; then
        _k2_cfg_auth "$tok"
        out="$(_k2_curl "$_K2_CFG" -s -G "${BASE_URL}${path}" \
            --connect-timeout 5 --max-time 60 -w $'\n%{http_code}' 2>/dev/null || printf '\n000'; printf x)"
    else
        _k2_cfg_add url "${BASE_URL}${path}"
        _k2_cfg_auth "$tok"
        _k2_cfg_add data-raw "$payload"
        out="$(_k2_curl "$_K2_CFG" -s -X POST --connect-timeout 5 --max-time 60 \
            -H "Content-Type: application/json" -w $'\n%{http_code}' 2>/dev/null || printf '\n000'; printf x)"
    fi
    printf '%s' "${out%x}"
}

# The answer's body and status; a refusal prints its line and exits
# (3 refused, 2 a bad request, 1 anything else).
_approve_keys_check() {
    local raw="$1"
    _AK_STATUS="${raw##*$'\n'}"
    _AK_BODY="${raw%$'\n'*}"
    [ "$_AK_STATUS" = 200 ] && return 0
    if [ "$_AK_STATUS" = 000 ] || [ -z "$_AK_BODY" ]; then
        echo "Error: no answer from the K2 daemon (is K2 running? k2 daemon status)" >&2
        exit 1
    fi
    printf '%s' "$_AK_BODY" | K2_AK_STATUS="$_AK_STATUS" python3 -c '
import json, os, sys
st = int(os.environ["K2_AK_STATUS"])
raw = sys.stdin.read()
try:
    v = json.loads(raw)
except Exception:
    v = {}
e = v.get("error") if isinstance(v, dict) else None
if isinstance(e, dict):
    sys.stderr.write("Error [%s]: %s\n" % (e.get("code", "error"), e.get("hint", "")))
elif isinstance(e, str):
    sys.stderr.write("Error [%s]: %s\n" % (e, v.get("message", "")))
else:
    sys.stderr.write("Error: unexpected answer from the K2 daemon (HTTP %d): %s\n" % (st, raw[:300]))
sys.exit(3 if st in (401, 403) else 2 if 400 <= st < 500 else 1)
'
    exit $?
}

_approve_keys_print() {
    printf '%s' "$1" | K2_AK_JSON="$2" python3 -c '
import json, os, sys
v = json.load(sys.stdin)
if os.environ["K2_AK_JSON"] == "1":
    print(json.dumps(v)); sys.exit(0)
keys = v.get("keys") or []
if not keys:
    print("No phone approver keys. Enrol a phone from your computer: k2 approve keys enrol --login <you>")
safe = lambda s: "".join(c if c.isprintable() else "?" for c in str(s or ""))
for k in keys:
    print("%s  %-10s  %s  phone %s  %s" % (k["keyId"], k["kind"], safe(k["person"]), safe(k["deviceId"]), k.get("words") or ""))
'
}

_approve_keys_enrol() {
    local user="" bundle="" device="" json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --login) _need_value "$@"; user="${2:-}"; shift 2 ;;
            --bundle) _need_value "$@"; bundle="${2:-}"; shift 2 ;;
            --device) _need_value "$@"; device="${2:-}"; shift 2 ;;
            --json) json=1; shift ;;
            *) echo "Error: unexpected argument '$1' (k2 approve --help)" >&2; exit 2 ;;
        esac
    done
    [ -n "$user" ] || { echo "Usage: k2 approve keys enrol --login <you> [--device <id>] [--bundle <file>] [--json]" >&2; exit 2; }
    _k2_password_transport_ok
    local pw="" raw tok
    if [ -t 0 ]; then
        _k2_read_hidden pw "Password for ${user}: "
    else
        IFS= read -r pw || pw=""
    fi
    [ -n "$pw" ] || { echo "Error: enrolling needs your own sign-in's password." >&2; exit 2; }
    # The password reaches python on stdin, never argv or the environment.
    raw="$(_approve_keys_send POST /cli/auth/login "$(printf '%s' "$pw" | K2_AK_USER="$user" python3 -c '
import json, os, sys
print(json.dumps({"username": os.environ["K2_AK_USER"], "password": sys.stdin.read()}))
')" "")"
    _approve_keys_check "$raw"
    tok="$(printf '%s' "$_AK_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("token",""))')"
    [ -n "$tok" ] || { pw=""; echo "Error: the sign-in gave no session" >&2; exit 1; }
    # Sign out of this run's session however it ends.
    _AK_TOKEN="$tok"
    trap '_approve_keys_send POST /cli/auth/logout "{}" "$_AK_TOKEN" >/dev/null 2>&1 || true' EXIT
    if [ -z "$device" ]; then
        _approve_keys_check "$(_approve_keys_send POST /cli/approve/keys/challenge "{}" "$tok")"
        device="$(printf '%s' "$_AK_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
phones = v.get("phones") or []
safe = lambda s: "".join(c if c.isprintable() else "?" for c in str(s or ""))
if len(phones) == 1:
    print(phones[0]["deviceId"]); sys.exit(0)
if not phones:
    sys.stderr.write("No paired phone: pair one first (k2 users pair-phone).\n")
else:
    sys.stderr.write("Your paired phones (pick one with --device <id>):\n" + "".join("  %s  %s\n" % (safe(p["deviceId"]), safe(p["name"])) for p in phones))
sys.exit(2)
')" || { pw=""; exit 2; }
    fi
    _approve_keys_check "$(_approve_keys_send POST /cli/approve/keys/challenge "$(_compute_json "K2_CJ_deviceId=$device")" "$tok")"
    printf '%s' "$_AK_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
sys.stderr.write("Challenge for this phone (good for %d minutes, once): %s\n" % (v["expiresInSecs"] // 60, v["challenge"]))
sys.stderr.write("On the phone: K2 -> Settings -> Approver keys -> Enrol, enter this challenge, then send the file it makes to this computer.\n")
'
    if [ -z "$bundle" ]; then
        printf 'Path of the enrolment file the phone made: ' >&2
        IFS= read -r bundle </dev/tty 2>/dev/null || IFS= read -r bundle || bundle=""
    fi
    [ -n "$bundle" ] && [ -f "$bundle" ] || { pw=""; echo "Error: no enrolment file at '${bundle}'" >&2; exit 2; }
    # You present: a one-use confirm for this phone, with the same password.
    _approve_keys_check "$(_approve_keys_send POST /cli/vault/confirm/finish "$(printf '%s' "$pw" | K2_AK_SID="${user}:${device}" python3 -c '
import json, os, sys
print(json.dumps({"action": "approver-key-enrol", "secretId": os.environ["K2_AK_SID"], "method": "connect-password", "password": sys.stdin.read()}))
')" "$tok")"
    pw=""
    local confirm
    confirm="$(printf '%s' "$_AK_BODY" | python3 -c 'import json,sys; print(json.load(sys.stdin).get("token",""))')"
    local body
    body="$(K2_AK_FILE="$bundle" K2_AK_DEVICE="$device" K2_AK_CONFIRM="$confirm" python3 -c '
import json, os, sys
try:
    with open(os.environ["K2_AK_FILE"], "rb") as f:
        b = json.loads(f.read(65537))
except Exception as e:
    sys.stderr.write("Error: %s is not an enrolment file (%s)\n" % (os.environ["K2_AK_FILE"], e)); sys.exit(2)
print(json.dumps({"bundle": b, "deviceId": os.environ["K2_AK_DEVICE"], "confirmToken": os.environ["K2_AK_CONFIRM"]}))
')" || exit $?
    confirm=""
    _approve_keys_check "$(_approve_keys_send POST /cli/approve/keys/add "$body" "$tok")"
    if [ "$json" = 1 ]; then printf '%s\n' "$_AK_BODY"; return 0; fi
    _approve_keys_print "$_AK_BODY" 0
    echo "Enrolled. That phone can now ask to turn permissions on; you approve each with Face ID."
}

_study_page_phone_approvals() {
    cat <<'EOF'
%include cli/text/study/phone-approvals.txt
EOF
}

_approve_keys() {
    local verb="${1:-}"
    [ $# -gt 0 ] && shift
    case "$verb" in
        enrol|enroll) _approve_keys_enrol "$@" ;;
        list)
            local json=0
            case "${1:-}" in --json) json=1 ;; "") ;; *) echo "Usage: k2 approve keys list [--json]" >&2; exit 2 ;; esac
            _approve_keys_check "$(_approve_keys_send GET /cli/approve/keys/list "" "${TOKEN:-}")"
            _approve_keys_print "$_AK_BODY" "$json"
            ;;
        remove)
            [ -n "${1:-}" ] || { echo "Usage: k2 approve keys remove <key-id>" >&2; exit 2; }
            _approve_keys_check "$(_approve_keys_send POST /cli/approve/keys/remove "$(_compute_json "K2_CJ_keyId=$1")" "${TOKEN:-}")"
            printf '%s' "$_AK_BODY" | python3 -c '
import json, sys
v = json.load(sys.stdin)
print("Removed %d keys of phone %s (%s)." % (v["removed"], v["deviceId"], v["person"]))
'
            ;;
        *) echo "Usage: k2 approve keys enrol --login <you> | list [--json] | remove <key-id>" >&2; exit 2 ;;
    esac
}

_approve_cmd() {
    # -h/--help anywhere prints the usage and changes nothing (0.46.17:
    # `k2 approve cancel <id> -h` cancelled it). verify, show and key-id
    # hand their words to k2-approve, which has its own help.
    case "${1:-}" in
        verify|show|key-id) ;;
        *) if _wants_help "$@"; then _approve_usage; return 0; fi ;;
    esac
    local sub="${1:-}"
    [ $# -gt 0 ] && shift
    case "$sub" in
        ""|help|-h|--help) _approve_usage ;;
        request) _approve_request "$@" ;;
        keys) _approve_keys "$@" ;;
        verify|show|key-id)
            # The relying party's side runs k2-approve locally (no daemon).
            if declare -F cmd_approve_local >/dev/null; then cmd_approve_local "$sub" "$@"; exit $?; fi
            echo "Error: k2 approve $sub needs the k2-approve program, which this K2 doesn't have yet" >&2
            exit 2
            ;;
        status)
            local id="" out="" json=0
            while [ $# -gt 0 ]; do
                case "$1" in
                    --out) _need_value "$@"; out="${2:-}"; shift 2 ;;
                    --json) json=1; shift ;;
                    -*) echo "Usage: k2 approve status [<id>] [--out <file>] [--json]" >&2; exit 2 ;;
                    *) id="$1"; shift ;;
                esac
            done
            [ -z "$out" ] || [ -n "$id" ] || { echo "Error: --out needs a request id" >&2; exit 2; }
            _compute_call GET /cli/approve/status "${id:+id=$(urlencode "$id")}"
            if [ "$json" = 1 ]; then printf '%s\n' "$_CP_BODY"; else _approve_print "$_CP_BODY"; fi
            [ -z "$out" ] || _approve_write_record "$_CP_BODY" "$out" || exit 1
            ;;
        cancel)
            [ -n "${1:-}" ] || { echo "Usage: k2 approve cancel <id>" >&2; exit 2; }
            _compute_call POST /cli/approve/cancel "$(_compute_json "K2_CJ_id=$1")"
            echo "Cancelled: $1. The card on the Thread says so."
            ;;
        agents)
            if [ -n "${1:-}" ]; then
                case "${2:-}" in on|off) ;; *) echo "Usage: k2 approve agents [<workspace> on|off]" >&2; exit 2 ;; esac
                _compute_call POST /cli/approve/agents "$(_compute_json "K2_CJ_workspace=$1" "K2_CJ_on_b=$([ "$2" = on ] && echo 1 || echo 0)")"
                echo "approve.request is $2 for $1."
            else
                _compute_call GET /cli/approve/agents ""
                printf '%s' "$_CP_BODY" | python3 -c '
import json, sys
rows = json.load(sys.stdin).get("agents") or []
print("\n".join("%s  (turned on by %s)" % (r["workspace"], r["grantedBy"]) for r in rows) if rows else "No agent may ask for signed approvals yet.")
'
            fi
            ;;
        *)
            echo "Error: unknown k2 approve command: $sub" >&2
            _approve_usage >&2
            exit 2
            ;;
    esac
}

cmd_approve() {
    _K2_REFUSAL_AREA=""
    _approve_cmd "$@"
}
# END_CLI_APPROVE

# BEGIN_CLI_ORGANIZATION
# `k2 organization` — the Org Chart (prd-org-chart-v1, 0.46.11): orgs of
# agents, their heads, the lines between them and the daily server
# bulletin. One tool, no short form. The daemon owns everything
# (/cli/organization/*); this is the thin front-end. An `id` tool: inside
# a K2 terminal the daemon sees the session passport, never the owner token.
cmd_help_organization() {
    cat <<'EOF'
%include cli/text/help/organization.txt
EOF
}

# The renderer: the answer's body on stdin, K2_OV verb, K2_OS status, K2_OJ
# json (1/0). Prints, then exits with the documented code. Where it raises
# (an answer it can't read), the hook after `raw` prints the same
# "unexpected answer" line as an answer that is no object, exit 1, never a
# traceback.
_ORG_PY='
import json, os, sys
verb, status, as_json = os.environ["K2_OV"], int(os.environ["K2_OS"]), os.environ["K2_OJ"] == "1"
raw = sys.stdin.read(); sys.excepthook = lambda t, e, tb: None if issubclass(t, KeyboardInterrupt) else sys.stderr.write("Error: unexpected answer from the K2 daemon (HTTP %d): %s\n" % (status, raw[:300]))
try:
    v = json.loads(raw)
except Exception:
    v = None
def code_for(st):
    if 200 <= st < 300:
        return 0
    if st in (401, 403):
        return 3
    if 400 <= st < 500:
        return 2
    return 1
rc = code_for(status)
if not isinstance(v, dict):
    sys.stderr.write("Error: unexpected answer from the K2 daemon (HTTP %d): %s\n" % (status, raw[:300]))
    sys.exit(rc or 1)
b = v.get("bulletin")
if isinstance(b, dict) and "unread" in b:
    v.pop("bulletin")
if rc != 0:
    e = v.get("error")
    if isinstance(e, dict):
        sys.stderr.write("Error [%s]: %s\n" % (e.get("code", "error"), e.get("hint") or e.get("message") or ""))
    else:
        sys.stderr.write("Error: %s\n" % (v.get("message") or e or raw[:300]))
    sys.exit(rc)
held = verb == "reach" and v.get("status") in ("card", "ticket", "open")
if as_json:
    print(json.dumps(v))
    sys.exit(2 if held else 0)
w = sys.stdout.write
def handle(r):
    return r.get("handle") if isinstance(r, dict) else "none yet"
def org_lines(o):
    head = o.get("head")
    w("%s · head: %s\n" % (o.get("name"), handle(head) if head else "none yet"))
    if o.get("purpose"):
        w("  Purpose: %s\n" % o["purpose"])
    ms = o.get("members") or []
    if ms:
        w("  Members: %s\n" % ", ".join(("%s (head)" % m["handle"]) if m.get("isHead") else m["handle"] for m in ms))
        for m in ms:
            if m.get("role"):
                w("    %s: %s\n" % (m["handle"], m["role"]))
    else:
        w("  Members: none yet\n")
    bl = o.get("bulletin")
    if bl and bl.get("lines"):
        w("  Bulletin:\n")
        for l in bl["lines"]:
            w("    %s\n" % l)
    else:
        w("  Bulletin: none yet\n")
if verb == "bulletin":
    w(v.get("text", ""))
elif verb == "bulletin-read":
    pass
elif verb == "status":
    w("%s: %s\n" % (v.get("day"), "unread (read it: k2 organization bulletin)" if v.get("unread") else "read"))
elif verb == "list":
    orgs = v.get("orgs") or []
    if not orgs:
        w("No orgs yet. An Owner or Admin makes one: k2 organization create <name>\n")
    for o in orgs:
        org_lines(o)
elif verb == "show":
    o = v.get("org") or {}
    org_lines(o)
    for l in o.get("lines") or []:
        word = "above" if l.get("kind") == "below" else "beside"
        w("  Line: %s %s %s\n" % (l["a"]["name"], word, l["b"]["name"]))
elif verb == "mine":
    o = v.get("org")
    if not o:
        w(v.get("next", "You are in no org.") + "\n")
    else:
        head = v.get("head")
        if v.get("isHead"):
            w("You are %s head.\n" % (o["name"] + chr(39) + "s"))
        elif not head:
            w("You are in %s. It has no head yet.\n" % o["name"])
        elif v.get("connectedToHead"):
            w("You are in %s. Head: %s (connected: k2 msg %s \"...\").\n" % (o["name"], head["handle"], head["handle"]))
        else:
            w("You are in %s. Head: %s (not connected: k2 organization reach %s --why \"...\").\n" % (o["name"], head["handle"], o["name"]))
        org_lines(o)
elif verb == "reach":
    w((v.get("text") or "") + "\n")
elif verb == "night":
    g = v.get("governor") or {}
    mc = g.get("machine") or {}
    c = v.get("counts") or {}
    w("%s (night of %s, %s): runs spread %s-%s, last call %s, new day %s.\n" % (
        "Tonight" if v.get("tonight") else "Last night", v.get("night"), v.get("zone"),
        v.get("runAt"), v.get("spreadEndsAt"), v.get("lastCallAt"), v.get("dayStartsAt")))
    free = mc.get("availableBytes")
    load = mc.get("load1")
    w("This computer: %s at a time (%s cores%s%s).\n" % (
        g.get("slots"), mc.get("cores"),
        ", %.1f GiB free" % (free / 1073741824.0) if isinstance(free, (int, float)) else "",
        ", load %.1f" % load if isinstance(load, (int, float)) else ""))
    if g.get("holding"):
        w("Holding new starts: %s.\n" % g["holding"])
    w("Queued %s · running %s · done %s · skipped %s%s\n" % (
        c.get("queued", 0), c.get("running", 0), c.get("done", 0), c.get("skipped", 0),
        (" · failed %s" % c["failed"]) if c.get("failed") else ""))
    for o in v.get("orgs") or []:
        state = o.get("state")
        if state == "done" and o.get("wrote"):
            state = "done (wrote its bulletin)"
        elif state == "skipped":
            state = "skipped (the bulletin stays as it was)"
        w("  %s  %s · head: %s · %s\n" % (o.get("due"), o["org"]["name"], o["head"]["handle"], state))
elif verb == "updates":
    us = v.get("updates") or []
    if not us:
        w("No updates for %s since last night.\n" % (v.get("org") or {}).get("name", "your org"))
    for u in us:
        w("%s: %s\n" % (u["from"]["handle"], u["body"]))
elif verb == "ask":
    q = v.get("queued") or []
    w("Asked %s now.\n" % (", ".join(v.get("asked") or []) or "nobody"))
    if q:
        w("Queued: %s (K2 asks %s).\n" % (", ".join(q), v.get("spacing") or "one at a time"))
    w("Their answers: k2 organization updates\n")
    for n in v.get("notDelivered") or []:
        w("Not delivered to %s (%s); the ask is stored.\n" % (n.get("member"), n.get("why")))
elif verb == "update":
    h = (v.get("head") or {}).get("handle", "the head")
    if v.get("deliveredNow"):
        w("Sent to %s.\n" % h)
    else:
        w("Stored for %s (heads read updates at night: k2 organization updates).\n" % h)
elif verb == "bulletin-set":
    n = len(v.get("lines") or [])
    w("%s bulletin now has %d line%s; every agent sees it at once.\n" % (v["org"]["name"] + chr(39) + "s", n, "" if n == 1 else "s"))
elif verb == "link":
    l = v.get("line") or {}
    word = "above" if l.get("kind") == "below" else "beside"
    w("Linked: %s %s %s.\n" % (l.get("a", {}).get("name"), word, l.get("b", {}).get("name")))
elif verb == "unlink":
    w("Unlinked.\n")
elif verb == "delete":
    w("Deleted %s; its members left (the agents stay).\n" % v["deleted"]["name"])
elif verb in ("add", "remove") and v.get("changed") is False:
    w("No change.\n")
    org_lines(v.get("org") or {})
elif verb in ("create", "rename", "purpose", "add", "move", "remove", "head"):
    org_lines(v.get("org") or {})
else:
    print(json.dumps(v))
sys.exit(2 if held else 0)
'

# Send METHOD PATH PAYLOAD, print the answer for VERB, exit with its code.
_org_call() {
    local verb="$1" method="$2" path="$3" payload="${4:-}" json="${_ORG_JSON:-0}"
    local raw status body
    raw="$(cli_send_json "$method" "$path" "$payload")"
    status="${raw##*$'\n'}"
    body="${raw%$'\n'*}"
    if [ -z "$raw" ] || [ "$status" = "000" ] || [ "$status" = "$raw" ]; then
        echo "Error: no answer from the K2 daemon (is K2 running? k2 daemon status)" >&2
        exit 1
    fi
    local rc=0
    printf '%s' "$body" | K2_OV="$verb" K2_OS="$status" K2_OJ="$json" python3 -c "$_ORG_PY" || rc=$?
    exit "$rc"
}

# JSON object from key=value pairs (strings), via python (no quoting bugs).
_org_json() {
    python3 -c '
import json, sys
out = {}
args = sys.argv[1:]
for a in args:
    k, _, v = a.partition("=")
    if k.endswith("[]"):
        out.setdefault(k[:-2], []).append(v)
    else:
        out[k] = v
print(json.dumps(out))
' "$@"
}

_org_usage_err() {
    echo "Error: $1" >&2
    echo "See: k2 organization --help" >&2
    exit 2
}

cmd_organization() {
    local verb="${1:-}"
    [ $# -gt 0 ] && shift
    case "$verb" in
        ''|--help|-h|help) cmd_help_organization; exit 0 ;;
    esac
    if _wants_help "$@"; then cmd_help_organization; exit 0; fi
    # An `id` tool: inside a K2 cell the daemon sees the session passport.
    if [ -n "${SCOPED_TOKEN:-}" ] && [ -n "$(_hook_sock)" ]; then
        TOKEN="$SCOPED_TOKEN"
    fi
    _ORG_JSON=0
    local args=() a peek=0 file="" why="" purpose="" member="" org="" since=""
    while [ $# -gt 0 ]; do
        a="$1"
        case "$a" in
            --json) _ORG_JSON=1; shift ;;
            --peek) peek=1; shift ;;
            --file) [ $# -ge 2 ] || _org_usage_err "--file needs a path"; file="$2"; shift 2 ;;
            --file=*) file="${a#--file=}"; shift ;;
            --why) [ $# -ge 2 ] || _org_usage_err "--why needs one line"; why="$2"; shift 2 ;;
            --why=*) why="${a#--why=}"; shift ;;
            --purpose) [ $# -ge 2 ] || _org_usage_err "--purpose needs text"; purpose="$2"; shift 2 ;;
            --purpose=*) purpose="${a#--purpose=}"; shift ;;
            --member) [ $# -ge 2 ] || _org_usage_err "--member needs an agent"; member="$2"; shift 2 ;;
            --member=*) member="${a#--member=}"; shift ;;
            --org) [ $# -ge 2 ] || _org_usage_err "--org needs an org"; org="$2"; shift 2 ;;
            --org=*) org="${a#--org=}"; shift ;;
            --since) [ $# -ge 2 ] || _org_usage_err "--since needs a unix time"; since="$2"; shift 2 ;;
            --) shift; while [ $# -gt 0 ]; do args+=("$1"); shift; done ;;
            --*) _org_usage_err "unknown flag '$a'" ;;
            *) args+=("$a"); shift ;;
        esac
    done
    local n=${#args[@]}
    local P="/cli/organization"
    case "$verb" in
        bulletin)
            local sub="${args[0]:-}"
            case "$sub" in
                '')
                    if [ "$peek" = 1 ]; then _org_call bulletin GET "$P/bulletin" "peek=1"; fi
                    _org_call bulletin GET "$P/bulletin" ""
                    ;;
                read) _org_call bulletin-read POST "$P/bulletin/read" "{}" ;;
                show)
                    local o="${args[1]:-$org}"
                    [ -n "$o" ] || _org_usage_err "name the org: k2 organization bulletin show <org>"
                    _org_call show GET "$P/show" "org=$(urlencode "$o")"
                    ;;
                set)
                    local lines=() i
                    if [ -n "$file" ]; then
                        [ -f "$file" ] || _org_usage_err "no file '$file'"
                        lines+=("$(cat "$file")")
                    fi
                    for ((i = 1; i < n; i++)); do lines+=("${args[$i]}"); done
                    [ ${#lines[@]} -gt 0 ] || _org_usage_err "give the lines: k2 organization bulletin set \"<line 1>\" … (or --file <path>)"
                    local kv=() l
                    for l in "${lines[@]}"; do kv+=("lines[]=$l"); done
                    [ -n "$org" ] && kv+=("org=$org")
                    _org_call bulletin-set POST "$P/bulletin/set" "$(_org_json "${kv[@]}")"
                    ;;
                *) _org_usage_err "bulletin takes no argument, or read, set or show" ;;
            esac
            ;;
        status) _org_call status GET "$P/bulletin/status" "" ;;
        list) _org_call list GET "$P/list" "" ;;
        show)
            [ "$n" -ge 1 ] || _org_usage_err "name the org: k2 organization show <org>"
            _org_call show GET "$P/show" "org=$(urlencode "${args[0]}")"
            ;;
        mine) _org_call mine GET "$P/mine" "" ;;
        night) _org_call night GET "$P/night" "" ;;
        chart) _ORG_JSON=1; _org_call chart GET "$P/chart" "" ;;
        reach)
            [ "$n" -ge 1 ] || _org_usage_err "name the org (or its head): k2 organization reach <org> --why \"<one line>\""
            [ -n "$why" ] || _org_usage_err "say why in one line: k2 organization reach ${args[0]} --why \"<one line>\""
            _org_call reach POST "$P/reach" "$(_org_json "org=${args[0]}" "why=$why")"
            ;;
        updates)
            local q=""
            [ -n "$org" ] && q="org=$(urlencode "$org")"
            [ -n "$since" ] && q="${q:+$q&}since=$(urlencode "$since")"
            _org_call updates GET "$P/updates" "$q"
            ;;
        ask)
            [ "$n" -ge 1 ] || _org_usage_err "give the question: k2 organization ask \"<question>\" [--member <agent>]"
            local kv=("question=${args[*]}")
            [ -n "$member" ] && kv+=("member=$member")
            _org_call ask POST "$P/ask" "$(_org_json "${kv[@]}")"
            ;;
        update)
            [ "$n" -ge 1 ] || _org_usage_err "give the news: k2 organization update \"<text>\""
            local kv=("text=${args[*]}")
            [ -n "$org" ] && kv+=("org=$org")
            _org_call update POST "$P/update" "$(_org_json "${kv[@]}")"
            ;;
        create)
            [ "$n" -ge 1 ] || _org_usage_err "name the org: k2 organization create <name> [--purpose \"…\"]"
            _org_call create POST "$P/create" "$(_org_json "name=${args[*]}" "purpose=$purpose")"
            ;;
        rename)
            [ "$n" -ge 2 ] || _org_usage_err "k2 organization rename <org> <new name>"
            _org_call rename POST "$P/rename" "$(_org_json "org=${args[0]}" "name=${args[*]:1}")"
            ;;
        purpose)
            [ "$n" -ge 1 ] || _org_usage_err "k2 organization purpose <org> \"<short paragraph>\""
            local p="${args[*]:1}"
            [ -n "$purpose" ] && p="$purpose"
            _org_call purpose POST "$P/purpose" "$(_org_json "org=${args[0]}" "purpose=$p")"
            ;;
        delete)
            [ "$n" -eq 1 ] || _org_usage_err "k2 organization delete <org>"
            _org_call delete POST "$P/delete" "$(_org_json "org=${args[0]}")"
            ;;
        add)
            [ "$n" -eq 2 ] || _org_usage_err "k2 organization add <org> <agent>"
            _org_call add POST "$P/member/add" "$(_org_json "org=${args[0]}" "agent=${args[1]}")"
            ;;
        move)
            [ "$n" -eq 2 ] || _org_usage_err "k2 organization move <agent> <org>"
            _org_call move POST "$P/member/move" "$(_org_json "agent=${args[0]}" "org=${args[1]}")"
            ;;
        remove)
            [ "$n" -eq 2 ] || _org_usage_err "k2 organization remove <org> <agent>"
            _org_call remove POST "$P/member/remove" "$(_org_json "org=${args[0]}" "agent=${args[1]}")"
            ;;
        head)
            [ "$n" -eq 2 ] || _org_usage_err "k2 organization head <org> <agent|none>"
            _org_call head POST "$P/head" "$(_org_json "org=${args[0]}" "agent=${args[1]}")"
            ;;
        link)
            [ "$n" -eq 3 ] || _org_usage_err "k2 organization link <a> above|below|beside <b>"
            case "${args[1]}" in
                above|below|beside) ;;
                *) _org_usage_err "say how they sit: above (a over b), below (a under b) or beside. Never top to top." ;;
            esac
            # The route's kinds: below (a over b), under (a under b), beside.
            local lk="${args[1]}"
            case "$lk" in above) lk=below ;; below) lk=under ;; esac
            _org_call link POST "$P/line/add" "$(_org_json "a=${args[0]}" "kind=$lk" "b=${args[2]}")"
            ;;
        unlink)
            [ "$n" -eq 2 ] || _org_usage_err "k2 organization unlink <a> <b>"
            _org_call unlink POST "$P/line/remove" "$(_org_json "a=${args[0]}" "b=${args[1]}")"
            ;;
        position|place|layout|arrange)
            _org_usage_err "there is no position verb: the chart lays itself out (a person drags cards on the Org Chart tab)"
            ;;
        *)
            echo "Unknown organization command: $verb" >&2
            cmd_help_organization >&2
            exit 2
            ;;
    esac
}
# END_CLI_ORGANIZATION

