# ── 0.46.20 password resets: k2 users reset-owner-password | reset-link
#
# reset-owner-password (root only, a Linux server): when no Owner can sign
# in. It runs the root helper's root-only entry (protocol 24,
# namespaces.ownerreset) as a CHILD of this root process, never by exec: the
# helper checks that the program above it runs as root, and that it runs
# outside K2's agents. The new password goes on the helper's stdin only:
# never argv, never the environment. The helper hands it to the daemon.
#
# reset-link: POST /cli/users/reset-link. An Owner (any login but an
# Owner) or an Admin (Member and Voice & Chat only logins) makes a one-time
# link, 30 minutes, on the server's own sign-in address.

_USERS_ROOT_HELPERS="/usr/local/libexec/k2-root-helper /usr/lib/k2/k2-root-helper"

# The exact words the daemon says too (k2_root_proto::owner_reset).
_USERS_HELPER_TOO_OLD="this server's root helper is too old for an owner reset; update it"

_users_reset_owner_password() {
    local login="" from_stdin=0 v
    while [ $# -gt 0 ]; do
        case "$1" in
            --password-stdin) from_stdin=1; shift ;;
            --password|--password=*|--pass|--pass=*)
                echo "Error: the new password is read from stdin only (--password-stdin), never the command line." >&2
                return 2 ;;
            --help|-h) _users_usage; return 0 ;;
            -*) echo "Error: unknown flag '$1'" >&2; return 2 ;;
            *)
                if [ -z "$login" ]; then login="$1"; shift
                else echo "Error: unexpected argument '$1'" >&2; return 2; fi ;;
        esac
    done
    if [ -z "$login" ] || [ "$from_stdin" != 1 ]; then
        echo "Usage: sudo k2 users reset-owner-password <login> --password-stdin" >&2
        return 2
    fi
    for v in K2_PASSWORD K5_PASSWORD K2_NEW_PASSWORD K5_NEW_PASSWORD; do
        if [ -n "${!v:-}" ]; then
            echo "Error: a password in the environment (\$$v) is never used: the new password is read from stdin only. Unset it." >&2
            return 2
        fi
    done
    if [ "$(uname -s)" != "Linux" ]; then
        echo "Error: reset-owner-password is for a Linux server's root helper. On a Mac or a Windows PC the owner resets it in person: k2 users set-password $login (this computer's own check)." >&2
        return 2
    fi
    if [ "$(id -u)" != "0" ]; then
        echo "Error: run it as root, from your own shell on the server: sudo k2 users reset-owner-password $login --password-stdin" >&2
        return 3
    fi
    local helper="" h
    for h in $_USERS_ROOT_HELPERS; do
        if [ -x "$h" ]; then helper="$h"; break; fi
    done
    if [ -z "$helper" ]; then
        echo "Error: this server has no root helper; install it first (k2 root-helper status says how)." >&2
        return 1
    fi
    # The helper must announce the reset (its flag, never the number alone).
    if ! "$helper" helper version 2>/dev/null | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    sys.exit(1)
ok = isinstance(v, dict) and (v.get("namespaces") or {}).get("ownerreset") is True and int(v.get("protocol") or 0) >= 24
sys.exit(0 if ok else 1)'; then
        echo "Error: $_USERS_HELPER_TOO_OLD (k2 root-helper status)" >&2
        return 3
    fi
    local out rc=0
    if [ -t 0 ]; then
        # A terminal: ask twice, hidden; the password goes to the helper on
        # its stdin from a builtin (never argv).
        local pw
        pw="$(_users_read_password 0)" || return 1
        out="$(printf '%s\n' "$pw" | "$helper" owner-reset password "$login")" || rc=$?
        pw=""
        unset pw
    else
        # Piped: the helper reads this stdin itself (no copy here).
        out="$("$helper" owner-reset password "$login")" || rc=$?
    fi
    if [ "$rc" != 0 ]; then
        case "$rc" in 2) return 2 ;; 3|77) return 3 ;; *) return 1 ;; esac
    fi
    printf '%s' "$out" | python3 -c '
import json, sys
d = json.loads(sys.stdin.read() or "{}")
login = d.get("login") or "?"
print("Password reset for owner login %s." % login)
print("It is temporary: %s chooses a new one at the next sign-in." % login)
n = d.get("sessionsEnded")
print("Signed out everywhere%s." % ((" (%d sessions and paired phones)" % n) if isinstance(n, int) else ""))
print("%s sees a notice in the app and on a paired phone: your password was reset by an administrator of this server." % login)'
}

_users_reset_link() {
    local user="" as_json=0
    while [ $# -gt 0 ]; do
        case "$1" in
            --json) as_json=1; shift ;;
            --help|-h) _users_usage; return 0 ;;
            -*) echo "Error: unknown flag '$1'" >&2; return 2 ;;
            *)
                if [ -z "$user" ]; then user="$1"; shift
                else echo "Error: unexpected argument '$1'" >&2; return 2; fi ;;
        esac
    done
    if [ -z "$user" ]; then
        echo "Usage: k2 users reset-link <username> [--json]" >&2
        return 2
    fi
    local body resp code
    body="$(USERNAME="$user" python3 -c 'import json, os; print(json.dumps({"username": os.environ["USERNAME"]}))')"
    resp="$(_users_post_checked "/cli/users/reset-link" "$body")" || resp=""
    code="$(printf '%s' "$resp" | python3 -c '
import json, sys
try:
    d = json.loads(sys.stdin.read() or "{}")
except Exception:
    d = {}
e = d.get("error") if isinstance(d, dict) else None
print(e.get("code", "") if isinstance(e, dict) else "")')"
    if [ "$code" = "confirm_required" ] && [ -t 0 ]; then
        # A login makes it: its own password again (hidden, never argv).
        local pw
        pw="$(python3 -c '
import getpass, sys
try:
    sys.stdout.write(getpass.getpass("Your own password (to make the link): "))
except (EOFError, KeyboardInterrupt):
    sys.exit(1)')" || return 1
        body="$(printf '%s' "$pw" | USERNAME="$user" python3 -c 'import json, os, sys; print(json.dumps({"username": os.environ["USERNAME"], "confirmPassword": sys.stdin.read()}))')"
        pw=""
        unset pw
        resp="$(cli_send cli_post_json "/cli/users/reset-link" "$body")" || resp=""
        body=""
    fi
    printf '%s' "$resp" | AS_JSON="$as_json" python3 -c '
import json, os, sys
raw = sys.stdin.read()
try:
    d = json.loads(raw) if raw.strip() else {}
except Exception:
    sys.stderr.write("Error: daemon returned an unparseable response: %r\n" % (raw[:200],)); sys.exit(1)
err = d.get("error") if isinstance(d, dict) else None
if err is not None or not (isinstance(d, dict) and d.get("ok")):
    if isinstance(err, dict):
        code, hint = err.get("code") or "", err.get("hint") or err.get("code") or "error"
    else:
        code, hint = "", str(err or raw[:200] or "empty response")
    sys.stderr.write("Error: %s\n" % hint)
    refused = code in ("not_allowed", "person_only", "role_required", "confirm_failed", "confirm_required",
                       "confirm_locked", "vault_presence_required", "owner_only") or "forbidden" in hint.lower() or "token" in hint.lower()
    sys.exit(3 if refused else 1)
if os.environ.get("AS_JSON") == "1":
    print(json.dumps(d)); sys.exit(0)
print("Reset link for %s (works once, for %s minutes; shown only now):" % (d.get("username"), d.get("minutes", 30)))
print("  %s" % d.get("link"))
print("Send it to them yourself. A new link for %s cancels this one." % d.get("username"))
if d.get("cancelled"):
    print("(It cancelled %d older link%s.)" % (d["cancelled"], "" if d["cancelled"] == 1 else "s"))'
}
