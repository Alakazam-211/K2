# ── `k2 sudo` and `k2 server-login` (0.47.1, prd-agent-toolchains-v1) ──
# Thin: the daemon parses sudo's words (k2_root_proto::sudo, one parser),
# decides from the caller's fence at the moment of the request, runs an
# install through the root helper, and refuses any other root command with
# its `Ask with: k2 permission request sudo.run …` line (a card for that
# exact command). Both are `id` tools
# and locked: inside a K2 terminal they send the session's passport, never
# the owner token. In an agent's session, plain `sudo` reaches `k2 sudo`
# through the sudo shim (scripts/k2-sudo, staged as ~/.k2/bin/sudo), which
# sets SUDO_SHIM=1; then `log`, `whoami` and `help` are commands to run,
# never this CLI's verbs.

_sudo_usage() {
    cat <<'EOF'
%include cli/text/help/sudo.txt
EOF
}

_server_login_usage() {
    cat <<'EOF'
%include cli/text/help/server-login.txt
EOF
}

_study_page_sudo() {
    cat <<'EOF'
%include cli/text/study/sudo.txt
EOF
}

# The request body for POST /cli/sudo/run: sudo's words as typed, the
# folder, and text piped in. Stdin is read only when it is a pipe, a file
# or a socket (never a terminal), up to 64 KiB, and a pipe nobody writes
# to is given up on after a second, so an open but silent stdin never
# hangs the command. More than 64 KiB, or bytes that aren't text, are
# refused for a command that reads stdin (tee, gpg, dd …: it would write
# something else than was piped) and dropped for any other (yes | sudo
# apt-get … needs none). Exit 2 with the reason on stderr.
_SUDO_BODY_PY='
import json, os, select, stat, sys, time
args = sys.argv[2:]
shim = sys.argv[1] == "1"
CAP = 64 * 1024
READERS = {"tee", "gpg", "apt-key", "dd", "cat", "sh", "bash", "dash", "zsh", "python", "python3",
           "perl", "chpasswd", "debconf-set-selections", "crontab", "base64", "sponge", "patch", "install"}
VALUE_SHORT = set("ugpDTCUrth")
VALUE_LONG = {"--user", "--group", "--prompt", "--chdir", "--command-timeout", "--close-from",
              "--other-user", "--role", "--type", "--host"}

def command_word():
    i = 0
    while i < len(args):
        a = args[i]
        if a == "--":
            i += 1
            break
        if not a.startswith("-") or a == "-":
            break
        if a.startswith("--"):
            if "=" not in a and a in VALUE_LONG:
                i += 1
        else:
            body = a[1:]
            for j, c in enumerate(body):
                if c in VALUE_SHORT:
                    if j == len(body) - 1:
                        i += 1
                    break
        i += 1
    while i < len(args) and "=" in args[i] and not args[i].startswith("=") and args[i].split("=", 1)[0].replace("_", "a").isalnum():
        i += 1
    return os.path.basename(args[i]) if i < len(args) else ""

def read_stdin():
    try:
        st = os.fstat(0)
    except OSError:
        return None
    if os.isatty(0):
        return None
    mode = st.st_mode
    if stat.S_ISREG(mode):
        return os.read(0, CAP + 1) if st.st_size else b""
    if not (stat.S_ISFIFO(mode) or stat.S_ISSOCK(mode)):
        return None
    out = b""
    wait = 1.0
    while len(out) <= CAP:
        r, _, _ = select.select([0], [], [], wait)
        if not r:
            break
        chunk = os.read(0, min(65536, CAP + 1 - len(out)))
        if not chunk:
            break
        out += chunk
        wait = 5.0
    return out

data = read_stdin()
body = {"args": args, "shim": shim}
try:
    body["cwd"] = os.getcwd()
except OSError:
    body["cwd"] = "/"
if data:
    reader = command_word() in READERS
    text = None
    if len(data) <= CAP:
        try:
            text = data.decode("utf-8")
        except UnicodeDecodeError:
            text = None
    if text is not None and "\0" not in text:
        body["stdin"] = text
    elif reader:
        why = "is over 64 KiB" if len(data) > CAP else "is not text"
        print("sudo: what was piped in " + why + ", so nothing ran: write it to a file of your own first, then sudo cp it (or sudo tee with less)", file=sys.stderr)
        sys.exit(2)
print(json.dumps(body))
'

# Render one /cli/sudo answer (body on stdin). $1 = HTTP status. Prints
# the command's output to stdout and stderr, notices and reasons to
# stderr, and exits with the code `k2 sudo` ends with: the command's own
# once it ran (124 out of time, 130 stopped); a refusal's by its status
# (403 is 3, as every wall). A root command that isn't an install ends
# with the daemon's `Ask with: k2 permission request sudo.run …` line:
# the card for that exact command. A fenced agent's refusal has none.
_SUDO_RENDER_PY='
import json, os, sys
code = sys.argv[1]
raw = sys.stdin.read()
def exit_for(c):
    return {"200": 0, "400": 2, "413": 2, "403": 3, "404": 4}.get(c, 1)
try:
    d = json.loads(raw)
except Exception:
    sys.stderr.write("sudo: the server answered HTTP %s: %s\n" % (code, raw.strip()[:300]))
    sys.exit(exit_for(code) or 1)
if not isinstance(d, dict):
    d = {}
for n in d.get("notices") or []:
    sys.stderr.write(str(n) + "\n")
st = d.get("status")
if code == "200" and st == "local":
    t = d.get("text") or ""
    sys.stdout.write(t if t.endswith("\n") or not t else t + "\n")
    sys.exit(0)
if code == "200" and st == "done":
    def stream(c, f, name):
        if not isinstance(c, dict):
            return
        f.write(c.get("head") or "")
        f.flush()
        if c.get("dropped"):
            sys.stderr.write("\n[sudo: %d bytes of %s not kept]\n" % (c["dropped"], name))
            sys.stderr.flush()
        f.write(c.get("tail") or "")
        f.flush()
    stream(d.get("stdout"), sys.stdout, "output")
    stream(d.get("stderr"), sys.stderr, "errors")
    if d.get("timedOut"):
        sys.stderr.write("sudo: it ran out of time, so it was stopped\n")
        sys.exit(124)
    if d.get("stopped"):
        sys.stderr.write("sudo: stopped\n")
        sys.exit(130)
    ex = d.get("exit")
    sys.exit(ex if isinstance(ex, int) and 0 <= ex <= 255 else 1)
e = d.get("error")
msg = d.get("message") or ""
c = d.get("code") or ""
if isinstance(e, dict):
    c = c or e.get("code") or ""
    msg = msg or e.get("hint") or e.get("message") or ""
elif isinstance(e, str) and not msg:
    msg = e
sys.stderr.write("sudo: " + (msg or ("refused (HTTP %s)" % code)) + (" [%s]" % c if c else "") + "\n")
p = d.get("permission")
if isinstance(p, dict) and isinstance(p.get("tail"), str) and p["tail"]:
    p = dict(p, command=sys.argv[2] + " " + p["tail"])
if isinstance(p, dict):
    if p.get("command"):
        sys.stderr.write("Ask with: " + p["command"] + "\n")
    elif p.get("requestable") is False:
        if isinstance(p.get("hint"), str) and p["hint"]:
            sys.stderr.write(p["hint"] + "\n")
        sys.stderr.write("It can\x27t be requested.\n")
        if p.get("feedback") is True and os.environ.get("_K2_NO_CARD_FEEDBACK"):
            sys.stderr.write(os.environ["_K2_NO_CARD_FEEDBACK"] + "\n")
sys.exit(exit_for(code) or 1)
'

# `<field>` of a JSON body on stdin, as text ("" when not a string).
_sudo_field() {
    python3 -c '
import json, sys
try:
    d = json.loads(sys.stdin.read() or "{}")
except Exception:
    d = {}
v = d.get(sys.argv[1]) if isinstance(d, dict) else None
print(v if isinstance(v, str) else "")' "$1"
}

_sudo_render() {
    # _sudo_render <raw "body\nstatus"> — never returns.
    local raw="$1" rc=0
    _sidecar_split "$raw"
    if [ "$_SC_STATUS" = "000" ]; then
        echo "sudo: ${_K2_PRODUCT_NAME} isn't answering, so nothing ran" >&2
        exit 1
    fi
    printf '%s' "$_SC_BODY" | python3 -c "$_SUDO_RENDER_PY" "$_SC_STATUS" "$_K2_CLI_NAME" || rc=$?
    exit "$rc"
}

# Ctrl-C (or TERM) while a root command runs: stop it (exec stop).
_sudo_stop() {
    local id="$1"
    trap - INT TERM
    _sidecar_send POST /cli/sudo/cancel "{\"id\":\"$id\"}" >/dev/null 2>&1 || true
    echo "" >&2
    echo "sudo: stopped ($id)" >&2
    exit 130
}

# A root command that answered "running" (a long install): wait for its
# end on status (long-poll, 25 s a call). Ctrl-C stops it.
_sudo_follow() {
    local id="$1" raw st misses=0
    [[ "$id" =~ ^rr_[0-9a-f]{16}$ ]] || { echo "sudo: the server answered with no run id" >&2; exit 1; }
    trap '_sudo_stop "$id"' INT TERM
    while :; do
        raw="$(_K2_SEND_MAX_TIME=60 _sidecar_send GET /cli/sudo/status "id=${id}&wait=25")"
        _sidecar_split "$raw"
        if [ "$_SC_STATUS" = "000" ]; then
            misses=$((misses + 1))
            [ "$misses" -lt 5 ] || { echo "sudo: ${_K2_PRODUCT_NAME} stopped answering; the command may still be running ($id)" >&2; exit 1; }
            sleep 2
            continue
        fi
        misses=0
        st="$(printf '%s' "$_SC_BODY" | _sudo_field status)"
        [ "$st" = running ] && continue
        trap - INT TERM
        _sudo_render "$raw"
    done
}

cmd_sudo() {
    local shim=0
    [ "$(_envn SUDO_SHIM)" = "1" ] && shim=1
    # Bare, -h and --help: this page, nothing sent (their tool id is
    # empty, so they never carry a credential). sudo -h is sudo's help too.
    case "${1:-}" in
        ""|--help|-h) _sudo_usage; return 0 ;;
    esac
    # This CLI's own words, never from the shim (there they are commands).
    if [ "$shim" = 0 ]; then
        case "$1" in
            help) _sudo_usage; return 0 ;;
            log) shift; _sudo_log "$@"; return ;;
            whoami) shift; _sudo_whoami "$@"; return ;;
        esac
    fi
    local body raw st rc=0
    body="$(python3 -c "$_SUDO_BODY_PY" "$shim" "$@")" || rc=$?
    [ "$rc" -eq 0 ] || exit 1
    # The route answers when the command ends (its timeout is at most an
    # hour), or at once with "running" and its id, followed on status.
    raw="$(_K2_SEND_MAX_TIME=3720 _sidecar_send POST /cli/sudo/run "$body")"
    _sidecar_split "$raw"
    st=""
    [ "$_SC_STATUS" = "000" ] || st="$(printf '%s' "$_SC_BODY" | _sudo_field status)"
    case "$st" in
        passthrough)
            printf '%s' "$_SC_BODY" | python3 -c '
import json, sys
for n in (json.loads(sys.stdin.read() or "{}").get("notices") or []):
    print(n, file=sys.stderr)'
            exec /usr/bin/sudo "$@" ;;
        running)
            _sudo_follow "$(printf '%s' "$_SC_BODY" | _sudo_field id)" ;;
        *) _sudo_render "$raw" ;;
    esac
}

_sudo_log() {
    local as_json=0 limit="50" raw
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) as_json=1 ;;
            --limit) [ $# -gt 1 ] || { echo "usage: ${_K2_CLI_NAME} sudo log [--limit N] [--json]" >&2; exit 2; }; limit="$2"; shift ;;
            --limit=*) limit="${1#--limit=}" ;;
            -h|--help) _sudo_usage; return 0 ;;
            *) echo "usage: ${_K2_CLI_NAME} sudo log [--limit N] [--json]" >&2; exit 2 ;;
        esac
        shift
    done
    [[ "$limit" =~ ^[0-9]+$ ]] && [ "$limit" -ge 1 ] && [ "$limit" -le 1000 ] || { echo "usage: --limit 1 to 1000" >&2; exit 2; }
    raw="$(_sidecar_send GET /cli/sudo/log "limit=${limit}")"
    _sudo_plain "$as_json" log "$raw"
}

_sudo_whoami() {
    local as_json=0 raw
    case "${1:-}" in
        "") ;;
        --json) as_json=1 ;;
        -h|--help) _sudo_usage; return 0 ;;
        *) echo "usage: ${_K2_CLI_NAME} sudo whoami [--json]" >&2; exit 2 ;;
    esac
    raw="$(_sidecar_send GET /cli/sudo/whoami "")"
    _sudo_plain "$as_json" whoami "$raw"
}

# The read and owner verbs' answers: --json prints the body; otherwise a
# few plain lines. A refusal: its reason on stderr, the exit for its status.
_SUDO_PLAIN_PY='
import json, sys
verb, code, cli = sys.argv[1], sys.argv[2], sys.argv[3]
raw = sys.stdin.read()
try:
    d = json.loads(raw)
except Exception:
    d = None
if code != "200" or not isinstance(d, dict):
    msg, c = "", ""
    if isinstance(d, dict):
        e = d.get("error")
        c = d.get("code") or (e.get("code") if isinstance(e, dict) else "") or ""
        msg = d.get("message") or (e.get("hint") or e.get("message") if isinstance(e, dict) else (e if isinstance(e, str) else "")) or ""
        if verb == "agents-nopasswd" and c == "needs_yes":
            print(msg, file=sys.stderr)
            sys.exit(0)
    print("%s: %s%s" % (verb, msg or ("HTTP " + code + ": " + raw.strip()[:300]), (" [%s]" % c) if c else ""), file=sys.stderr)
    p = d.get("permission") if isinstance(d, dict) else None
    if isinstance(p, dict) and p.get("command"):
        print("Ask with: " + p["command"], file=sys.stderr)
    sys.exit(0)

def nopasswd_line(d):
    n = d.get("nopasswd")
    out = d.get("nopasswdOutside") or d.get("stillGrantedBy") or []
    if n == "on":
        s = "on: agents that aren\x27t fenced run sudo with no password and no card (still logged)"
    elif n == "on-outside":
        s = "on (set outside %s: %s)" % (d.get("productName") or sys.argv[4], ", ".join(out) or "a sudoers file")
    else:
        s = "off"
    return s

if verb == "whoami":
    root = d.get("root")
    words = {"none": "no root (this agent is fenced; the owner turns the fence off to give it root)" if d.get("fenced") else "no root",
             "installs+cards": "installs run with no card; any other root command is refused with an Ask with: line for a card for that exact command",
             "passthrough": "real sudo with no password and no card (the owner\x27s switch; still logged)"}
    print("root        : " + words.get(root, str(root)))
    print("fenced      : " + ("yes" if d.get("fenced") else "no"))
    print("owner switch: " + nopasswd_line(d))
    if d.get("helper") is False:
        print("helper      : this server\x27s root helper can\x27t run commands for agents (missing or too old)")
    sys.exit(0)
if verb == "log":
    rows = d.get("rows") or d.get("entries") or []
    if not rows:
        print("No root commands yet.")
    # auth_audit rows: ts, event, user, outcome, and the run in detail
    # (workspace, argv as one line, cwd, kind, approval, exit, code).
    for r in rows:
        det = r.get("detail") if isinstance(r.get("detail"), dict) else {}
        when = r.get("ts") or ""
        who = det.get("workspace") or r.get("user") or "?"
        if r.get("event") == "server-login":
            print("%s  %s  server-login %s  %s" % (when, r.get("user") or "?", det.get("change") or "", r.get("outcome") or ""))
            continue
        how = det.get("kind") or det.get("approval") or ""
        if det.get("timedOut"):
            res = "timed out"
        elif det.get("stopped"):
            res = "stopped"
        elif isinstance(det.get("exit"), int):
            res = "exit %d" % det["exit"]
        else:
            res = r.get("outcome") or ""
            if det.get("code") or det.get("why"):
                res += " (%s)" % (det.get("code") or det.get("why"))
        argv = det.get("argv")
        print("%s  %s  %s  %s  %s" % (when, who, how, res, argv if isinstance(argv, str) else " ".join(argv or [])))
    sys.exit(0)

# server-login status, setup, rotate, agents-nopasswd.
for m in d.get("notices") or []:
    print(m)
if d.get("message"):
    print(d["message"])
if "user" in d or "passwordSet" in d:
    pw = "not set"
    if d.get("passwordSet"):
        pw = "set, kept in the owner\x27s vault (SERVER_LOGIN)" if d.get("inVault") else "set, not in the vault (" + cli + " server-login rotate makes one that is)"
    print("user          : %s" % (d.get("user") or "?"))
    print("password      : " + pw)
    print("owner sudo    : " + ("on (asks for the password every time)" if d.get("sudoRule") else "off"))
    print("agents\x27 sudo  : " + nopasswd_line(d))
    if d.get("helper") is False:
        print("root helper   : missing here, or it does not offer exec and login (a newer root helper does)")
user = d.get("user") or "this server\x27s user"
for f in d.get("stillGrantedBy") or []:
    if verb == "agents-nopasswd":
        print("Still on: %s gives %s sudo without a password. %s didn\x27t write it and won\x27t change it; remove it yourself if you want sudo to ask for the password." % (f, user, sys.argv[4]))
'

_sudo_plain() {
    # _sudo_plain <as_json> <verb> <raw "body\nstatus">
    local as_json="$1" verb="$2" raw="$3"
    _sidecar_split "$raw"
    if [ "$_SC_STATUS" = "000" ]; then
        echo "${_K2_CLI_NAME} ${verb}: ${_K2_PRODUCT_NAME} isn't answering" >&2
        exit 1
    fi
    if [ "$as_json" = "1" ]; then
        printf '%s\n' "$_SC_BODY"
    else
        printf '%s' "$_SC_BODY" | python3 -c "$_SUDO_PLAIN_PY" "$verb" "$_SC_STATUS" "$_K2_CLI_NAME" "$_K2_PRODUCT_NAME"
    fi
    exit "$(_sidecar_exit_for "$_SC_STATUS")"
}

# The owner check a refusal names (vault_presence_required + confirm), as
# "<action> <secretId>", else nothing.
_server_login_confirm() {
    printf '%s' "${1:-}" | python3 -c '
import json, sys
try:
    d = json.loads(sys.stdin.read() or "{}")
except Exception:
    d = {}
e = d.get("error") if isinstance(d, dict) else None
c = d.get("confirm") if isinstance(d, dict) else None
code = (e.get("code") if isinstance(e, dict) else None) or d.get("code")
if code == "vault_presence_required" and isinstance(c, dict) and c.get("action"):
    print("%s %s" % (c["action"], c.get("secretId") or ""))'
}

_SERVER_LOGIN_WARNING="Agents will have full control of this server: they can change anything, read any file and turn off ${_K2_PRODUCT_NAME}'s protections. Fenced agents still have no root."

cmd_server_login() {
    local sub="${1:-}"
    case "$sub" in
        ""|help|--help|-h) _server_login_usage; return 0 ;;
        status|setup|rotate|agents-nopasswd) shift ;;
        *) echo "${_K2_CLI_NAME} server-login: unknown command '$sub' (${_K2_CLI_NAME} server-login --help)" >&2; exit 2 ;;
    esac
    if _wants_help "$@"; then _server_login_usage; return 0; fi
    local as_json=0 sudo_rule=0 yes=0 state="" raw body confirm action sid tok
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) as_json=1 ;;
            --sudo-rule) [ "$sub" = setup ] || { echo "usage: --sudo-rule goes with setup" >&2; exit 2; }; sudo_rule=1 ;;
            --yes|-y) [ "$sub" = agents-nopasswd ] || { echo "usage: --yes goes with agents-nopasswd on" >&2; exit 2; }; yes=1 ;;
            on|off) [ "$sub" = agents-nopasswd ] && [ -z "$state" ] || { echo "usage: ${_K2_CLI_NAME} server-login --help" >&2; exit 2; }; state="$1" ;;
            *) echo "${_K2_CLI_NAME} server-login $sub: unexpected '$1' (${_K2_CLI_NAME} server-login --help)" >&2; exit 2 ;;
        esac
        shift
    done
    case "$sub" in
        status)
            raw="$(_sidecar_send GET /cli/server-login/status "")"
            _sudo_plain "$as_json" status "$raw" ;;
        setup)
            if [ "$sudo_rule" = 1 ]; then body='{"sudoRule":true}'; else body='{"sudoRule":false}'; fi
            raw="$(_sidecar_send POST /cli/server-login/setup "$body")"
            _sudo_plain "$as_json" setup "$raw" ;;
        rotate)
            raw="$(_sidecar_send POST /cli/server-login/rotate '{}')"
            _sudo_plain "$as_json" rotate "$raw" ;;
        agents-nopasswd)
            [ -n "$state" ] || { echo "usage: ${_K2_CLI_NAME} server-login agents-nopasswd on --yes | off" >&2; exit 2; }
            if [ "$state" = on ]; then
                if [ "$yes" != 1 ]; then
                    echo "$_SERVER_LOGIN_WARNING" >&2
                    echo "Nothing changed. To turn it on: ${_K2_CLI_NAME} server-login agents-nopasswd on --yes" >&2
                    exit 1
                fi
                body='{"on":true,"confirm":"yes"}'
            else
                body='{"on":false}'
            fi
            raw="$(_sidecar_send POST /cli/server-login/agents-nopasswd "$body")"
            # The owner's own check, when the route asks for one and this is
            # the owner's own shell, outside any agent's session (as k2 desktop enable).
            # A K2 shell tab acts as the login that opened it: the daemon
            # asks for a check only in an Owner login's tab, and that check
            # is the login's own sign-in password, which Settings takes. The
            # vault socket refuses a K2 tab, and its
            # check is the owner token's, never a login's, so say where.
            confirm="$(_server_login_confirm "${raw%$'\n'*}")"
            if [ -n "$confirm" ] && _envn_any HOOK_SOCK HOOK_TOKEN; then
                echo "This tab acts as the Owner login that opened it, and turning this on needs that login's own sign-in password, which a ${_K2_PRODUCT_NAME} tab can't ask for. Turn it on in Settings → General: ${_K2_PRODUCT_NAME} asks for your password there. Nothing changed." >&2
            elif [ -n "$confirm" ] && [ -S "$(_vault_sock)" ]; then
                action="${confirm%% *}"
                sid="${confirm#* }"
                tok="$(_vault_confirm_token "$action" "$sid" "")" || exit 3
                raw="$(_sidecar_send POST /cli/server-login/agents-nopasswd "$(_with_confirm_token "$body" "$tok")")"
            fi
            _sudo_plain "$as_json" agents-nopasswd "$raw" ;;
    esac
}
