#!/usr/bin/env bash
# Help never acts, on every command (0.46.20): `<cmd> --help` and `<cmd> -h`
# change nothing: --help on every command `k2 --schema` lists and every
# top-level verb the router has an arm for, -h on every top-level verb.
# The stub daemon may be asked to read (a GET: the permission probe, a
# help page's own read), but it gets no POST, PUT, PATCH or DELETE, and
# the CLI writes no file in the workspace folder or in HOME. One file is
# not the command's: the k5 binary keeps the shell CLI it carries unpacked
# at ~/.k2/run/cli/k2-<12 hex digits>.sh, written by the first line it
# hands on, whatever the line is. Only that name is left out, and only when
# the program under test isn't the shell CLI.
#
# Regression (agent feedback 3da0d19c, 0.46.18): `k2 done --help` ran the
# command and marked the task done, and with no K2_AGENT_NAME it said
# "--agent required" instead of the help. The per-family tests
# (agent_help_never_acts.sh, help_acts_10.sh, the *_help_no_request.sh
# files) each cover their own verbs; this one walks them all, so a new
# verb that runs on --help fails here before an agent finds it.
#
# A help word that is another flag's value (`--blocked --help`) is a help
# request too: `k2 done --blocked --help` is the help, not a task marked
# blocked with the reason "--help".
#
# How: a python stub daemon on a free loopback port records every request.
# HOME is a temp dir, no real daemon, no network. Each run has 20 s.
# Loud: every failure is named and the script exits 1.
# Run with: bash tests/cli/help_never_acts_every_verb.sh
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "$0")" && pwd)"
. "$SCRIPT_DIR/_cli_under_test.sh"; K2="$CLI_UNDER_TEST"
source "$SCRIPT_DIR/_hermetic_cli.sh"
hermetic_cli_env
ROUTER="$SCRIPT_DIR/../../cli/src/router.sh"

pass=0
fail=0
ok() { pass=$((pass + 1)); }
bad() { echo "  FAIL: $1" >&2; fail=$((fail + 1)); }

WORK="$(mktemp -d -t k2-help-every-XXXXXX)"
STUB_PID=""
cleanup() {
    if [ -n "${STUB_PID:-}" ]; then
        kill "$STUB_PID" 2>/dev/null || true
        wait "$STUB_PID" 2>/dev/null || true
    fi
    rm -rf "$WORK"
    hermetic_cli_cleanup
}
trap cleanup EXIT

REQ_LOG="$WORK/requests.log"
: >"$REQ_LOG"
mkdir -p "$WORK/proj/.k2"

python3 - "$WORK" <<'PYEOF' &
import sys, urllib.parse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
work = sys.argv[1]
class H(BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass
    def _handle(self):
        n = int(self.headers.get("Content-Length") or 0)
        if n:
            self.rfile.read(n)
        path = urllib.parse.urlparse(self.path).path
        with open(work + "/requests.log", "a") as f:
            f.write("%s %s\n" % (self.command, path))
        raw = b"{}"
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(raw)))
        self.end_headers()
        self.wfile.write(raw)
    do_GET = do_POST = do_PUT = do_PATCH = do_DELETE = _handle
srv = ThreadingHTTPServer(("127.0.0.1", 0), H)
with open(work + "/port", "w") as f:
    f.write(str(srv.server_address[1]))
srv.serve_forever()
PYEOF
STUB_PID=$!
for _ in $(seq 1 50); do
    [ -s "$WORK/port" ] && break
    sleep 0.1
done
[ -s "$WORK/port" ] || { echo "FAIL: the stub daemon never wrote its port" >&2; exit 1; }
export K2_PORT="$(cat "$WORK/port")"
export K2_HOOK_TOKEN="owner-token-for-test"
export K2_PROJECT_PATH="$WORK/proj"
# An agent's identity, as in a K2 terminal: a verb that acts for "the
# calling agent" (done, msg, remind) has someone to act as.
export K2_AGENT_NAME="help-test-agent"
cd "$WORK/proj"

# Every command the schema lists, then every router arm's words.
CMDS="$WORK/commands"
"$K2" --schema 2>/dev/null | python3 -c '
import json, sys
for c in json.load(sys.stdin)["commands"]:
    print(c["name"])
' >"$CMDS"
[ "$(wc -l <"$CMDS")" -gt 100 ] || { echo "FAIL: k2 --schema listed too few commands" >&2; exit 1; }
grep -E '^    [a-z][a-z0-9|_-]*\)' "$ROUTER" | sed -E 's/^ +//; s/\)$//' | tr '|' '\n' >>"$CMDS"
# `help` itself is no command to act on.
sort -u "$CMDS" | grep -vxE 'help|help-advanced' >"$CMDS.u"
n_cmds="$(wc -l <"$CMDS.u" | tr -d ' ')"
# -h too for every top-level verb (one word); --help for every command.
TOP="$WORK/top"
grep -vE ' ' "$CMDS.u" >"$TOP"

tree_sum() {
    # Every file under the workspace and HOME, with its size and time. Left
    # out: caches, and `k2 zen`'s once-per-workspace hint marker
    # (.garden-changes-hint), which its help line prints and records as any
    # zen line does: a hint, not the command's work.
    local unpacks=""
    [ "$K2" = "$CLI_BASH_SOURCE" ] || unpacks="$HOME/.k2/run/cli"
    python3 - "$unpacks" "$WORK/proj" "$HOME" <<'PYEOF'
import os, re, sys
rows = []
unpacks = sys.argv[1]
for top in sys.argv[2:]:
    for d, dirs, files in os.walk(top):
        dirs[:] = [x for x in dirs if x not in ("cache", ".cache", "k5-cli")]
        for f in files:
            if f == ".garden-changes-hint":
                continue
            p = os.path.join(d, f)
            if unpacks and d == unpacks and re.fullmatch(r"k2-[0-9a-f]{12}\.sh", f):
                continue
            try:
                st = os.lstat(p)
            except OSError:
                continue
            rows.append("%s %d %d" % (p, st.st_size, int(st.st_mtime)))
print("\n".join(sorted(rows)))
PYEOF
}
BEFORE="$(tree_sum)"

# A pinned perl alarm stands in for timeout(1), which macOS lacks.
with_timeout() {
    perl -e 'alarm shift; exec @ARGV or die "exec: $!"' 20 "$@"
}

while IFS= read -r cmd; do
    # shellcheck disable=SC2086 # the command's words split on purpose
    set -- $cmd
    hs="--help"
    if grep -qxF -- "$cmd" "$TOP"; then hs="--help -h"; fi
    for h in $hs; do
        : >"$REQ_LOG"
        set +e
        with_timeout "$K2" "$@" "$h" </dev/null >"$WORK/out" 2>"$WORK/err"
        rc=$?
        set -e
        if [ "$rc" -eq 142 ]; then
            bad "k2 $cmd $h: still running after 20 s"
        fi
        if grep -vE '^GET ' "$REQ_LOG" >"$WORK/writes"; then
            bad "k2 $cmd $h: sent a request that changes state:"
            sed 's/^/      | /' "$WORK/writes" >&2
        else
            ok
        fi
    done
done <"$CMDS.u"

# A help word another flag would take as its value is still the help.
for words in "done --blocked" "done --agent"; do
    # shellcheck disable=SC2086
    set -- $words
    for h in --help -h; do
        : >"$REQ_LOG"
        set +e
        with_timeout "$K2" "$@" "$h" </dev/null >"$WORK/out" 2>"$WORK/err"
        rc=$?
        set -e
        [ "$rc" -eq 0 ] && ok || bad "k2 $words $h: exit $rc (want 0, the help)"
        grep -q 'done' "$WORK/out" && ok || bad "k2 $words $h: no help on stdout"
        [ -s "$REQ_LOG" ] && bad "k2 $words $h: sent $(cat "$REQ_LOG")" || ok
    done
done

# `k2 done --help` with no agent name is the help, not "--agent required".
: >"$REQ_LOG"
set +e
env -u K2_AGENT_NAME -u K5_AGENT_NAME "$K2" done --help </dev/null >"$WORK/out" 2>"$WORK/err"
rc=$?
set -e
[ "$rc" -eq 0 ] && ok || bad "k2 done --help without an agent name: exit $rc"
grep -q 'agent required' "$WORK/err" && bad "k2 done --help without an agent name: $(cat "$WORK/err")" || ok
[ -s "$REQ_LOG" ] && bad "k2 done --help without an agent name: sent a request" || ok

AFTER="$(tree_sum)"
if [ "$BEFORE" != "$AFTER" ]; then
    bad "a help run changed a file in the workspace or HOME:"
    diff <(printf '%s\n' "$BEFORE") <(printf '%s\n' "$AFTER") | sed 's/^/      | /' >&2 || true
fi

echo "help never acts, every verb: $n_cmds commands, $pass passed, $fail failed"
[ "$fail" -eq 0 ]
