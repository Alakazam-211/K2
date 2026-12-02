#!/usr/bin/env bash
# agent-kernel-checks-soak.sh — an overnight soak of the Agent Isolation
# kernel checks (root helper protocol 23+, `agents badge`) on the isolation
# test box, with the head build installed and the checks ON BY DEFAULT
# (the availability marker, agent scopes on, two fenced agents; no owner
# `kernel on`).
#
#   scripts/test/agent-kernel-checks-soak.sh <ssh-host> --art DIR [--hours N] [--round-min M]
#       [--out DIR] [--setup-only] [--resume]
#   scripts/test/agent-kernel-checks-soak.sh <ssh-host> --sample-only [--out DIR]
#   scripts/test/agent-kernel-checks-soak.sh <ssh-host> --cleanup [--out DIR]
#   scripts/test/agent-kernel-checks-soak.sh --morning-steps
#
# --art DIR     the head build's box binaries (Linux x86_64, the box's glibc):
#               k2-daemon, k2 (cli/k2), k2-ptyd, k2-root-helper (protocol 23+).
#               The box checks' build (agent-kernel-checks-box.sh --build REV)
#               makes them; COMMIT, when present, names the commit.
# --hours N     how long the workload runs (default 10); then it stops by
#               itself (the box stays as it is until --cleanup).
# --round-min M minutes between rounds (default 10, at least 5).
# --out DIR     default ./kernel-checks-soak-<UTC stamp>: soak.log (every
#               command and its output), setup.txt (the PASS/FAIL lines),
#               facts-*.txt; --sample-only adds data-<stamp>/ and summary.txt.
# --setup-only  set up, verify the default, run one round in the foreground;
#               no timers (start them later with a run without --setup-only
#               and --resume).
# --resume      keep the backup an earlier setup made (it holds the box's own
#               binaries) instead of refusing.
# --sample-only take one sample now, fetch every box-side file into --out
#               and print the summary (rounds per agent, failures per step,
#               unloads and why, counter increases, refused decisions with
#               their time and session, map sizes, restarts).
# --cleanup     stop the workload, fetch the data, turn the checks off (the
#               person check), retire the agents, put the layout and the
#               marker back, remove the stand-in, the CLIs and packages the
#               run installed, the units, restore the binaries and compare
#               hashes and mounts. The backup stays when anything differs.
#
# SETUP: refuses while the box checks' run is on the box
# (/var/tmp/k2-kpack-box-backup or -run), while /sys/fs/bpf/k2 or the
# helper's record (/var/lib/k2-root-helper/agentbadge) is there. Backs up
# ~k2/.local/bin/{k2-daemon,k2,k2-ptyd}, the root helper, daemon.toml, the
# kernel checks' choice and default records (sha256 of those and of
# settings.json, the mount table, /sys/fs/bpf's type) to
# /var/tmp/k2-kpsoak-backup; installs the head; places the marker; turns
# agent scopes on (person check); hires kpsoak-a and kpsoak-b
# (/home/k2/kpsoak-ws-a|b) and fences them (person check); installs git,
# make, gcc, tmux, ssh-agent, node/npm where missing (apt) and Claude Code
# and Codex for the k2 user under ~/.npm-global (a program folder the fence
# opens read-only); starts the API stand-in (a transient unit); and checks
# the kernel checks came on BY DEFAULT (status: setting on, onByDefault,
# loaded, the row says "on by default", the daemon logged the default's
# line), then a long session per agent (enrolled >= 2,
# sessionChecksPassed >= 2) and one round in the foreground.
#
# WORKLOAD (box side, transient systemd timers; nothing on this Mac):
#   k2-kpsoak-round   every --round-min: per agent, the long session (made
#                     once, kept all night) answers a short probe (its scope,
#                     its hook, a socket in its TMPDIR) and must be the same
#                     session after restarts; the previous round session is
#                     ended and a new one started, and in it round.sh runs:
#                     git clone (a local bare repo), make + run, tmux new
#                     session and window (TMUX_TMPDIR=TMPDIR; tmux with its
#                     own default socket folder is recorded as info),
#                     ssh-agent + ssh-add -l, a socket bound in TMPDIR and
#                     connected to, a request over its cell socket (the hook), k2 job run, k2
#                     thread to the owner, Claude Code (claude -p) and Codex
#                     (codex exec) against the stand-in, each making a shell
#                     tool call that opens a terminal (script(1)) and an MCP
#                     tool call that connects to a small IDE-style socket
#                     server in TMPDIR; once in the run (agent a): a compute
#                     job (or "not available on this box") and a static App
#                     init, deploy and uninstall.
#   k2-kpsoak-restart every 2 h: systemctl restart k2-daemon (KeepAgents),
#                     between rounds.
#   k2-kpsoak-sample  every 5 min: kernel status JSON, the helper's audit
#                     lines for agents badge, the daemon's kernel checks log
#                     lines, the socket block decision logs, the pinned maps'
#                     entry counts and the live agent scopes.
#   k2-kpsoak-stop    after --hours: stops the round and restart timers and
#                     takes a last sample.
#
# The person check (layout on, fence, kernel off) runs over `ssh -tt` with
# stdin from /dev/null: a real terminal outside K2 (the box has no owner
# login, so it confirms from that terminal). The ssh user needs
# passwordless sudo. Isolation tests only: no customer data on the box.
#
# env: K2_KPSOAK_SSH_OPTS     extra ssh/scp options, split on spaces
#      K2_KPSOAK_USER         the K2 user on the box (default k2)
#      K2_KPSOAK_STUB_PORT    the stand-in's port on 127.0.0.1 (default 28531)
#      K2_KPSOAK_SESSION_CMD  the sessions' program (default: the daemon's
#                             default, as the box checks use; it must be a
#                             shell that reads lines)
#      K2_KPSOAK_READY_WAIT   seconds to wait for the daemon (180)
#      K2_KPSOAK_DEFAULT_WAIT seconds to wait for the default to load (150)
#
# Exit status: 0 when the step asked for finished and every check in it
# passed (cleanup: every recorded file and the mount table match).
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
STUB_SRC="$ROOT/crates/k2-core/tests/data/fence/stub_messages.py"

morning_steps() {
    cat <<'STEPS'
ONE real LLM session with the kernel checks on (a box you pick; the head build
installed, the availability marker in place, agent scopes on). Run on the box,
as the K2 user unless it says sudo.

 1. Status before:  k2 agent isolation kernel status
    (with no fenced agent yet: on, not in use, or off with "turns on by default").
 2. Hire a fenced agent:
      mkdir -p ~/kpreal-ws && k2 agent hire ~/kpreal-ws --name kpreal
      k2 agent isolation kpreal fence        (confirm in this terminal)
    Then: k2 agent isolation kernel status   -> "Kernel checks: on by default"
    and   k2 agent isolation kernel status --json > ~/kpreal-status-0.json
 3. Sign in Claude Code for this server's K2 (your own login, through K2's LLM
    logins), then open a Claude Code tab in the kpreal workspace from the
    desktop app (or the Connect web client). Note the time:  date -u
 4. A short working task in that tab, for example:
      "Create hello.c that prints hello and a Makefile for it; run make and
       ./hello. Then run  script -qc tty /dev/null  and tell me the tty."
    Wait for it to edit, build, and run its terminal tool.
 5. In an ssh terminal on the box (not the tab):
      sudo systemctl restart k2-daemon      (KeepAgents: the session stays)
      journalctl -u k2-daemon -n 50 --no-pager | grep -E 'kernel checks|listed again'
 6. Reattach: reopen the tab (or reconnect the app). The same conversation
    must be there. Continue: "Change hello.c to print the date too, rebuild
    and run it, then run  script -qc tty /dev/null  again."
 7. Collect (replace <since> with the time from step 3):
      k2 agent isolation kernel status --json > ~/kpreal-status-1.json
      k2 agent isolation layout status --json > ~/kpreal-layout.json
      sudo journalctl -u k2-daemon --since '<since>' --no-pager | grep -E 'kernel checks|listed again' > ~/kpreal-daemon.txt
      sudo journalctl -t k2-root-helper --since '<since>' --no-pager | grep badge > ~/kpreal-helper-audit.txt
      cat ~/.k2/agents/*/sockblock.log > ~/kpreal-sockblock.txt 2>/dev/null
    Look for: loaded true in both status files, disagreements and
    recursionMisses unchanged, no unload line, every sockblock refuse line
    explained.
 8. Put back when done: k2 agent retire kpreal --archive-to /tmp/kpreal-retired --force
    (the kernel checks stay as the box had them; turn them off only if the
    box should go back to off: k2 agent isolation kernel off).
STEPS
}

usage() {
    sed -n '2,13p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

case "${1:-}" in
    --morning-steps) morning_steps; exit 0 ;;
    ''|-*) usage ;;
esac
HOST="$1"
shift
ART=""
HOURS=10
ROUND_MIN=10
OUT=""
SETUP_ONLY=0
SAMPLE_ONLY=0
CLEANUP_ONLY=0
RESUME=0
while [ $# -gt 0 ]; do
    case "$1" in
        --art) ART="${2:?--art DIR}"; shift 2 ;;
        --hours) HOURS="${2:?--hours N}"; shift 2 ;;
        --round-min) ROUND_MIN="${2:?--round-min M}"; shift 2 ;;
        --out) OUT="${2:?--out DIR}"; shift 2 ;;
        --setup-only) SETUP_ONLY=1; shift ;;
        --sample-only) SAMPLE_ONLY=1; shift ;;
        --cleanup) CLEANUP_ONLY=1; shift ;;
        --resume) RESUME=1; shift ;;
        --morning-steps) morning_steps; exit 0 ;;
        *) echo "unknown argument: $1" >&2; usage ;;
    esac
done
case "$HOURS" in ''|*[!0-9]*|0) echo "--hours takes hours as a number (1 or more)" >&2; exit 2 ;; esac
case "$ROUND_MIN" in ''|*[!0-9]*) echo "--round-min takes minutes as a number" >&2; exit 2 ;; esac
[ "$ROUND_MIN" -ge 5 ] || { echo "--round-min is at least 5 (a round takes a few minutes)" >&2; exit 2; }
if [ $((SAMPLE_ONLY + CLEANUP_ONLY)) -gt 1 ]; then echo "--sample-only and --cleanup go alone" >&2; exit 2; fi
if [ "$SAMPLE_ONLY" = 0 ] && [ "$CLEANUP_ONLY" = 0 ]; then
    [ -n "$ART" ] || { echo "--art DIR is needed for the setup" >&2; usage; }
    [ -f "$STUB_SRC" ] || { echo "the repo's API stand-in is missing: $STUB_SRC" >&2; exit 2; }
fi

BOXUSER="${K2_KPSOAK_USER:-k2}"
STUB_PORT="${K2_KPSOAK_STUB_PORT:-28531}"
SESSION_CMD="${K2_KPSOAK_SESSION_CMD:-}"
READY_WAIT="${K2_KPSOAK_READY_WAIT:-180}"
DEFAULT_WAIT="${K2_KPSOAK_DEFAULT_WAIT:-150}"

RUN=/var/tmp/k2-kpsoak-run
DATA="$RUN/data"
BACKUP=/var/tmp/k2-kpsoak-backup
BOXHOME="/home/$BOXUSER"
WS_A="$BOXHOME/kpsoak-ws-a"
WS_B="$BOXHOME/kpsoak-ws-b"

STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
[ -n "$OUT" ] || OUT="./kernel-checks-soak-$STAMP"
mkdir -p "$OUT" || exit 1
OUT="$(cd "$OUT" && pwd)"
LOG="$OUT/soak.log"
SETUP_TXT="$OUT/setup.txt"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-kpsoak.XXXXXX")" || exit 1

read -r -a SSH_OPTS <<< "${K2_KPSOAK_SSH_OPTS:-}"
SSH_OPTS+=(-o BatchMode=yes -o ServerAliveInterval=30)

log() { printf '%s\n' "$*" | tee -a "$LOG"; }
logq() { printf '%s\n' "$*" >> "$LOG"; }

# ── the ssh wrapper (the box checks' shape) ─────────────────────────────

RX_OUT=""
RX_RC=0
SSH_DOWN=0
ANY_FAIL=0

q() { local out="" a; for a in "$@"; do out="$out $(printf '%q' "$a")"; done; printf '%s' "${out# }"; }

die() {
    log "FATAL: $*"
    ANY_FAIL=1
    exit 1
}

ssh_seen() {
    if [ "$1" = 255 ]; then
        SSH_DOWN=$((SSH_DOWN + 1))
        [ "$SSH_DOWN" -lt 3 ] || die "the box can't be reached over ssh (3 failures in a row)"
    else
        SSH_DOWN=0
    fi
}

# rx <remote command>: run it on the box; command, output and exit code go to soak.log.
rx() {
    printf '\n$ ssh %s %s\n' "$HOST" "$1" >> "$LOG"
    RX_OUT="$(ssh "${SSH_OPTS[@]}" "$HOST" "$1" 2>&1 </dev/null)"
    RX_RC=$?
    printf '%s\n[exit %s]\n' "$RX_OUT" "$RX_RC" >> "$LOG"
    ssh_seen "$RX_RC"
    return "$RX_RC"
}

# rtty <remote command>: the same with a real terminal (the person check).
rtty() {
    printf '\n$ ssh -tt %s %s\n' "$HOST" "$1" >> "$LOG"
    ssh -tt "${SSH_OPTS[@]}" "$HOST" "$1" </dev/null > "$tmp/tty.out" 2>&1
    RX_RC=$?
    RX_OUT="$(tr -d '\r' < "$tmp/tty.out")"
    printf '%s\n[exit %s]\n' "$RX_OUT" "$RX_RC" >> "$LOG"
    ssh_seen "$RX_RC"
    return "$RX_RC"
}

K2X="sudo -n -u $BOXUSER -H bash $RUN/boxk2.sh"
k2x() { rx "$K2X $(q "$@")"; }
k2tty() { rtty "$K2X $(q "$@")"; }
rootx() { rx "sudo -n bash $RUN/boxroot.sh $(q "$@")"; }
last() { printf '%s' "$RX_OUT" | tail -1; }

# ── JSON (python3 on this Mac) ──────────────────────────────────────────

# jfield <text> <dotted.path>: the value at the path in the last JSON line
# of <text>; exit 1 when missing.
jfield() {
    python3 -c '
import json, sys
v = None
for line in reversed(sys.argv[1].splitlines()):
    line = line.strip()
    if line.startswith("{"):
        try:
            v = json.loads(line)
            break
        except ValueError:
            pass
if v is None:
    sys.exit(1)
for k in [k for k in sys.argv[2].split(".") if k]:
    if isinstance(v, dict) and k in v:
        v = v[k]
    elif isinstance(v, list) and k.isdigit() and int(k) < len(v):
        v = v[int(k)]
    else:
        sys.exit(1)
if v is None:
    print("null")
elif isinstance(v, bool):
    print("true" if v else "false")
elif isinstance(v, (dict, list)):
    print(json.dumps(v))
else:
    print(v)' "$1" "$2" 2>/dev/null
}

KJ=""
kj() { jfield "$KJ" "$1" || echo "-"; }
kstatus() { # kstatus <label>: the kernel checks' status JSON, kept in status-<label>.json
    k2x k2 agent isolation kernel status --json
    KJ="$RX_OUT"
    printf '%s\n' "$RX_OUT" > "$OUT/status-$1.json"
    logq "  status[$1]: setting=$(kj setting) onByDefault=$(kj onByDefault) row=$(kj row.state) on=$(kj status.on) loaded=$(kj status.loaded) reason=$(kj status.reason) ownerOff=$(kj status.ownerOff) enrolled=$(kj status.enrolled) sessionChecksPassed=$(kj status.sessionChecksPassed) disagreements=$(kj status.disagreements) recursionMisses=$(kj status.recursionMisses) helper=$(kj helper)"
}

PASSES=0
pass() { printf 'soak setup: PASS %s\n' "$*" | tee -a "$LOG" >> "$SETUP_TXT"; PASSES=$((PASSES + 1)); }
fail() { printf 'soak setup: FAIL %s\n' "$*" | tee -a "$LOG" >> "$SETUP_TXT"; ANY_FAIL=1; }
warn() { printf 'soak setup: WARN %s\n' "$*" | tee -a "$LOG" >> "$SETUP_TXT"; }
need() { # need <what>: a failed check the soak can't run without
    fail "$*"
    log ""
    log "The soak can't start: $*"
    log "Put the box back with: $0 $HOST --cleanup"
    exit 1
}

# ── the box's files (copied to $RUN) ────────────────────────────────────

write_box_files() {
    local d="$1"
    mkdir -p "$d/stub" || exit 1
    cat > "$d/boxroot.sh" <<'BOXROOT'
#!/usr/bin/env bash
# The kernel checks soak, root's side: sudo bash boxroot.sh <cmd> ...
# Each command that changes the box is printed (+ ...) before it runs.
set -uo pipefail
U="${K2_KPSOAK_USER:-k2}"
UNIT=k2-daemon.service
UH="$(getent passwd "$U" | cut -d: -f6)"
BIN="$UH/.local/bin"
HELPER=/usr/local/libexec/k2-root-helper
REG=/etc/k2-root-helper/daemon.toml
SETTINGS="$UH/.k2/settings.json"
KCHOICE="$UH/.k2/agent-kernel-checks.json"
KDEFAULT="$UH/.k2/agent-kernel-checks-default.json"
MARKER=/etc/k2-root-helper/kernel-checks-available
STATE=/var/lib/k2-root-helper/agentbadge
PIN_DIR=/sys/fs/bpf/k2
RUN=/var/tmp/k2-kpsoak-run
DATA=$RUN/data
BACKUP=/var/tmp/k2-kpsoak-backup
BOXRUN_BACKUP=/var/tmp/k2-kpack-box-backup
BOXRUN_DIR=/var/tmp/k2-kpack-box-run
UNITS="k2-kpsoak-round k2-kpsoak-sample k2-kpsoak-restart k2-kpsoak-stop k2-kpsoak-stub"
APP_PREFIX=kpsoak-soak
run() { printf '+ %s\n' "$*"; "$@"; }
asu() { sudo -n -u "$U" -H bash "$RUN/boxk2.sh" "$@"; }
have_bpftool() { bpftool version >/dev/null 2>&1; }
note() { grep -qxF "$1" "$BACKUP/notes.env" 2>/dev/null || echo "$1" >> "$BACKUP/notes.env"; }
noted() { sed -n "s/^$1=//p" "$BACKUP/notes.env" 2>/dev/null | tail -1; }
put() { # put <src> <dst> <owner:group> <mode>: copy beside, then rename over
    run install -o "${3%%:*}" -g "${3##*:}" -m "$4" "$1" "$2.kpsoak-new" || return 1
    run mv -f "$2.kpsoak-new" "$2"
}
mounts() { findmnt -rn -o TARGET,SOURCE,FSTYPE | sort; }
bpffs_type() { findmnt -rn -o FSTYPE --mountpoint /sys/fs/bpf 2>/dev/null | tail -1; }
cmd="${1:?}"; shift
case "$cmd" in
    facts)
        echo "host: $(hostname)"
        echo "kernel: $(uname -r)"
        echo "lsm: $(cat /sys/kernel/security/lsm 2>/dev/null)"
        echo "unprivileged_bpf_disabled: $(cat /proc/sys/kernel/unprivileged_bpf_disabled)"
        echo "bpffs: $(stat -f -c %T /sys/fs/bpf 2>/dev/null) (findmnt: $(bpffs_type))"
        if have_bpftool; then echo "bpftool: $(bpftool version | head -1)"; else echo "bpftool: missing"; fi
        echo "unit: $(systemctl is-active "$UNIT") MainPID=$(systemctl show -p MainPID --value "$UNIT")"
        echo "unit environment: $(systemctl show -p Environment --value "$UNIT")"
        echo "k2 --version: $(sudo -n -u "$U" -H bash -c 'export PATH=$HOME/.local/bin:$PATH; k2 --version' 2>&1 | head -1)"
        v="$("$HELPER" helper version 2>/dev/null)" || v="$(sudo -n -u "$U" sudo -n "$HELPER" helper version 2>&1)"
        echo "helper-version: $(printf '%s' "$v" | python3 -c 'import json,sys
t = sys.stdin.read()
try:
    print(json.dumps(json.loads(t)))
except ValueError:
    print(" ".join(t.split())[:300])')"
        echo "helper-sha256: $(sha256sum "$HELPER" | cut -d' ' -f1)"
        echo "marker: $(if [ -e "$MARKER" ]; then stat -c '%U:%G %a %F' "$MARKER"; else echo absent; fi)"
        echo "pins: $(if [ -e "$PIN_DIR" ]; then echo present; else echo absent; fi)"
        echo "state-file: $(if [ -e "$STATE" ]; then echo present; else echo absent; fi)"
        for w in "$UH"/kpsoak-ws-a "$UH"/kpsoak-ws-b; do echo "soak workspace $w: $(if [ -e "$w" ]; then echo present; else echo absent; fi)"; done
        for c in git make gcc tmux ssh-agent node npm script; do echo "command $c: $(command -v "$c" || echo missing)"; done
        echo "units: $(systemctl list-units --all --plain --no-legend 'k2-kpsoak-*' 2>/dev/null | awk '{print $1"="$3}' | tr '\n' ' ')"
        ;;
    preflight) # preflight [resume]: refuse while another run or a leftover is on the box
        rc=0
        if [ -e "$BOXRUN_BACKUP" ] || [ -e "$BOXRUN_DIR" ]; then echo "REFUSED: the box checks' run is on this box ($BOXRUN_BACKUP or $BOXRUN_DIR): let it finish (or its --cleanup) first"; exit 10; fi
        if [ -e "$PIN_DIR" ] && [ "${1:-}" != resume ]; then echo "REFUSED: $PIN_DIR is there: sudo /usr/local/libexec/k2-root-helper badge-unload first"; rc=11; fi
        if [ -e "$STATE" ] && [ "${1:-}" != resume ]; then echo "REFUSED: the helper's record $STATE is there from an earlier run (the default can't be shown from it): put that run's box back first"; rc=12; fi
        if [ -e "$BACKUP" ] && [ "${1:-}" != resume ]; then echo "REFUSED: $BACKUP is there from an unfinished soak (--resume, or --cleanup)"; rc=13; fi
        [ "$rc" = 0 ] && echo "preflight: clear"
        exit "$rc"
        ;;
    backup)
        if [ -e "$BACKUP" ]; then
            if [ "${1:-}" = resume ]; then echo "resuming: keeping the backup the unfinished soak made"; cat "$BACKUP/sha256.txt"; exit 0; fi
            echo "REFUSED: $BACKUP is there"; exit 10
        fi
        run mkdir -m 0700 "$BACKUP" || exit 1
        : > "$BACKUP/paths.txt"; : > "$BACKUP/absent.txt"; : > "$BACKUP/sha256.txt"; : > "$BACKUP/notes.env"
        for f in "$BIN/k2-daemon" "$BIN/k2" "$BIN/k2-ptyd" "$HELPER" "$REG" "$KCHOICE" "$KDEFAULT"; do
            b="$(basename "$f")"
            if [ -e "$f" ]; then
                run cp -a "$f" "$BACKUP/$b" || { rm -rf "$BACKUP"; exit 1; }
                echo "$b $f $(stat -c '%U:%G %a' "$f")" >> "$BACKUP/paths.txt"
                sha256sum "$f" >> "$BACKUP/sha256.txt"
            else
                case "$b" in
                    k2-ptyd|agent-kernel-checks.json|agent-kernel-checks-default.json) echo "$f" >> "$BACKUP/absent.txt"; echo "absent  $f" >> "$BACKUP/sha256.txt" ;;
                    *) echo "MISSING on the box: $f"; rm -rf "$BACKUP"; exit 11 ;;
                esac
            fi
        done
        if [ -e "$SETTINGS" ]; then sha256sum "$SETTINGS" >> "$BACKUP/sha256.txt"; else echo "absent  $SETTINGS" >> "$BACKUP/sha256.txt"; fi
        mounts > "$BACKUP/mounts-before.txt"
        echo "marker=$(if [ -e "$MARKER" ]; then echo present; else echo absent; fi)" >> "$BACKUP/notes.env"
        echo "state=$(if [ -e "$STATE" ]; then echo present; else echo absent; fi)" >> "$BACKUP/notes.env"
        echo "bpffs=$(bpffs_type)" >> "$BACKUP/notes.env"
        echo "npmglobal=$(if [ -e "$UH/.npm-global" ]; then echo present; else echo absent; fi)" >> "$BACKUP/notes.env"
        echo "apps=$(ls -d "$UH/.k2/apps/$APP_PREFIX"* 2>/dev/null | tr '\n' ' ')" >> "$BACKUP/notes.env"
        ls -la "$BACKUP"; cat "$BACKUP/sha256.txt"; echo "mounts: $(wc -l < "$BACKUP/mounts-before.txt") lines"
        ;;
    note) note "$1" ;;
    notes) cat "$BACKUP/notes.env" 2>/dev/null ;;
    has-backup) test -d "$BACKUP" ;;
    install-head) # install-head <art dir>
        a="$1"
        for f in k2-daemon k2 k2-ptyd k2-root-helper; do [ -f "$a/$f" ] || { echo "MISSING in the art: $f"; exit 11; }; done
        own="$(stat -c '%U:%G' "$BIN/k2-daemon")"
        run systemctl stop "$UNIT"
        for f in k2-daemon k2 k2-ptyd; do put "$a/$f" "$BIN/$f" "$own" 0755 || exit 1; done
        put "$a/k2-root-helper" "$HELPER" root:root 0755 || exit 1
        run systemctl start "$UNIT"
        ;;
    marker)
        case "${1:-}" in
            on) [ -e "$MARKER" ] || run install -o root -g root -m 0644 /dev/null "$MARKER"; stat -c '%U:%G %a %F' "$MARKER" ;;
            off) if [ -e "$MARKER" ]; then run rm -f "$MARKER"; fi; echo "marker absent" ;;
            *) if [ -e "$MARKER" ]; then stat -c '%U:%G %a %F' "$MARKER"; else echo absent; fi ;;
        esac
        ;;
    pins-absent) if [ -e "$PIN_DIR" ]; then echo "present: $PIN_DIR"; ls -la "$PIN_DIR"; exit 1; fi; echo "absent: $PIN_DIR" ;;
    now) date +%s ;;
    journal-since) journalctl -u "$UNIT" --since "@$1" --no-pager -o short-iso 2>&1 | grep -E 'kernel checks|listed again' ;;
    apt-ensure) # the commands the workload runs; installs the missing ones (recorded)
        want=""
        for pair in git:git make:make gcc:gcc tmux:tmux ssh-agent:openssh-client node:nodejs npm:npm script:util-linux python3:python3 curl:curl flock:util-linux; do
            c="${pair%%:*}"; p="${pair#*:}"
            command -v "$c" >/dev/null 2>&1 || case " $want " in *" $p "*) ;; *) want="$want $p" ;; esac
        done
        if [ -z "${want// /}" ]; then echo "apt: every command is there"; exit 0; fi
        export DEBIAN_FRONTEND=noninteractive
        # shellcheck disable=SC2086 # one word per package
        run apt-get install -y -q $want || { run apt-get update -q && run apt-get install -y -q $want; } || { echo "apt install failed:$want"; exit 1; }
        for p in $want; do grep -qxF "$p" "$BACKUP/apt-installed.txt" 2>/dev/null || echo "$p" >> "$BACKUP/apt-installed.txt"; done
        echo "apt: installed$want"
        ;;
    apt-remove)
        [ -s "$BACKUP/apt-installed.txt" ] || { echo "apt: nothing the soak installed"; exit 0; }
        export DEBIAN_FRONTEND=noninteractive
        # shellcheck disable=SC2046 # one word per package
        run apt-get remove -y -q $(cat "$BACKUP/apt-installed.txt") && rm -f "$BACKUP/apt-installed.txt"
        ;;
    datadir) # datadir <hours> <round min> <stub port> <session command or ->
        run mkdir -p "$DATA/state" "$DATA/sockblock" || exit 1
        run chown -R "$U:$U" "$DATA" && chmod 0755 "$DATA" "$DATA/state"
        touch "$DATA/state/round.lock" && chown "$U:$U" "$DATA/state/round.lock"
        sc="$4"; [ "$sc" = - ] && sc=""
        { printf 'HOURS=%q\nROUND_MIN=%q\nPORT=%q\nSESSION_CMD=%q\nSTART=%q\n' "$1" "$2" "$3" "$sc" "$(date +%s)"; } > "$DATA/state/config.env"
        chown "$U:$U" "$DATA/state/config.env"
        cat "$DATA/state/config.env"
        ;;
    stub-start) # the API stand-in as a transient unit (user U, 127.0.0.1 only)
        port="$(sed -n 's/^PORT=//p' "$DATA/state/config.env")"
        systemctl is-active --quiet k2-kpsoak-stub.service && { echo "stand-in already running"; exit 0; }
        run systemd-run --unit=k2-kpsoak-stub --description="kernel checks soak: API stand-in" \
            --uid="$U" --gid="$U" -p Restart=on-failure \
            -p StandardOutput="append:$DATA/stub.log" -p StandardError="append:$DATA/stub.log" \
            /usr/bin/python3 -B "$RUN/stub/kpsoak_stub.py" "$port" || exit 1
        for _ in $(seq 1 50); do curl -s -o /dev/null "http://127.0.0.1:$port/" && { echo "stand-in answers on 127.0.0.1:$port"; exit 0; }; sleep 0.2; done
        echo "the stand-in doesn't answer on 127.0.0.1:$port"; tail -20 "$DATA/stub.log"; exit 1
        ;;
    units-start) # the round, sample, restart and stop timers (transient)
        # shellcheck disable=SC1091
        . "$DATA/state/config.env"
        echo "END=$(( $(date +%s) + HOURS * 3600 ))" >> "$DATA/state/config.env"
        run systemd-run --unit=k2-kpsoak-round --description="kernel checks soak: a round" \
            --on-active=60 --on-unit-active="${ROUND_MIN}min" --timer-property=AccuracySec=1s \
            --service-type=oneshot --uid="$U" --gid="$U" -p TimeoutStartSec=40min \
            -p StandardOutput="append:$DATA/driver.log" -p StandardError="append:$DATA/driver.log" \
            /bin/bash "$RUN/boxk2.sh" round || exit 1
        run systemd-run --unit=k2-kpsoak-sample --description="kernel checks soak: a sample" \
            --on-active=20 --on-unit-active=5min --timer-property=AccuracySec=1s \
            --service-type=oneshot -p TimeoutStartSec=10min \
            -p StandardOutput="append:$DATA/sampler.log" -p StandardError="append:$DATA/sampler.log" \
            /bin/bash "$RUN/boxroot.sh" sample || exit 1
        run systemd-run --unit=k2-kpsoak-restart --description="kernel checks soak: daemon restart (KeepAgents)" \
            --on-active=2h --on-unit-active=2h --timer-property=AccuracySec=1s \
            --service-type=oneshot -p TimeoutStartSec=40min \
            -p StandardOutput="append:$DATA/restarts.log" -p StandardError="append:$DATA/restarts.log" \
            /bin/bash "$RUN/boxroot.sh" soak-restart || exit 1
        run systemd-run --unit=k2-kpsoak-stop --description="kernel checks soak: the end" \
            --on-active="${HOURS}h" --timer-property=AccuracySec=1s \
            --service-type=oneshot -p TimeoutStartSec=50min \
            -p StandardOutput="append:$DATA/sampler.log" -p StandardError="append:$DATA/sampler.log" \
            /bin/bash "$RUN/boxroot.sh" soak-stop || exit 1
        systemctl list-timers --all --no-pager 'k2-kpsoak-*'
        ;;
    units-stop)
        for u in $UNITS; do
            for kind in timer service; do
                if systemctl list-units --all --plain --no-legend "$u.$kind" 2>/dev/null | grep -q .; then run systemctl stop "$u.$kind"; fi
            done
        done
        systemctl reset-failed 'k2-kpsoak-*' 2>/dev/null
        echo "units: $(systemctl list-units --all --plain --no-legend 'k2-kpsoak-*' 2>/dev/null | wc -l) left"
        ;;
    units) systemctl list-timers --all --no-pager 'k2-kpsoak-*'; systemctl list-units --all --plain --no-legend 'k2-kpsoak-*' ;;
    sample)
        mkdir -p "$DATA/sockblock" "$DATA/state"
        t="$(date -u +%Y-%m-%dT%H:%M:%SZ)"; e="$(date +%s)"
        start="$(sed -n 's/^START=//p' "$DATA/state/config.env" 2>/dev/null)"; start="${start:-$((e - 600))}"
        st="$(asu k2 agent isolation kernel status --json 2>&1)"
        python3 -c 'import json, sys
t, e, raw = sys.argv[1], int(sys.argv[2]), sys.argv[3]
v = None
for line in reversed(raw.splitlines()):
    line = line.strip()
    if line.startswith("{"):
        try:
            v = json.loads(line)
            break
        except ValueError:
            pass
print(json.dumps({"t": t, "e": e, "kernel": v, "raw": None if v is not None else raw[-300:]}))' "$t" "$e" "$st" >> "$DATA/status.jsonl"
        # The helper's audit lines (syslog, identifier k2-root-helper) for agents badge.
        if [ -s "$DATA/state/audit.cursor" ]; then since=(); else since=(--since "@$start"); fi
        journalctl -t k2-root-helper "${since[@]}" --cursor-file="$DATA/state/audit.cursor" --no-pager -o short-iso 2>/dev/null \
            | grep -E 'badge' >> "$DATA/audit.log"
        if [ -s "$DATA/state/kjournal.cursor" ]; then since=(); else since=(--since "@$start"); fi
        journalctl -u "$UNIT" "${since[@]}" --cursor-file="$DATA/state/kjournal.cursor" --no-pager -o short-iso 2>/dev/null \
            | grep -E 'kernel checks|listed again|sockblock|socket block' >> "$DATA/kjournal.log"
        for d in "$UH"/.k2/agents/*/; do
            [ -d "$d" ] || continue
            w="$(basename "$d")"
            for f in sockblock.log sockblock.log.1; do [ -f "$d$f" ] && cp "$d$f" "$DATA/sockblock/$w.$f"; done
        done
        scopes="$(systemctl list-units --all --plain --no-legend --type=scope 'k2-agent-*' 2>/dev/null | grep -c .)"
        if [ -d "$PIN_DIR" ] && have_bpftool; then
            for f in "$PIN_DIR"/*; do
                [ -e "$f" ] || continue
                info="$(bpftool -j map show pinned "$f" 2>/dev/null)" || continue
                n="$(bpftool -j map dump pinned "$f" 2>/dev/null | python3 -c 'import json, sys
try:
    print(len(json.load(sys.stdin)))
except Exception:
    print("-")')"
                mx="$(printf '%s' "$info" | python3 -c 'import json, sys
try:
    v = json.load(sys.stdin)
    print("%s %s" % (v.get("type", "?"), v.get("max_entries", "?")))
except Exception:
    print("? ?")')"
                echo "$t map=$(basename "$f") type=${mx% *} max=${mx#* } entries=$n" >> "$DATA/maps.log"
            done
        else
            echo "$t maps: none ($(if [ -d "$PIN_DIR" ]; then echo "bpftool missing"; else echo "no pins"; fi))" >> "$DATA/maps.log"
        fi
        echo "$t scopes=$scopes" >> "$DATA/maps.log"
        echo "$t unit=$(systemctl is-active "$UNIT") pid=$(systemctl show -p MainPID --value "$UNIT") $(asu ready 2>/dev/null)" >> "$DATA/daemon.log"
        echo "sample $t"
        ;;
    soak-restart) # between rounds: systemctl restart (KeepAgents), then wait for the daemon
        exec 9>>"$DATA/state/round.lock"
        flock -w 1500 9 || echo "$(date -u +%FT%TZ) note: a round still held the lock after 25 min; restarting anyway"
        before="$(asu ready 2>/dev/null)"
        t0="$(date +%s)"
        systemctl restart "$UNIT"; rc=$?
        after=""; took=-
        while [ $(( $(date +%s) - t0 )) -lt 240 ]; do
            after="$(asu ready 2>/dev/null)"
            case "$after" in "ready "*) [ "${after#ready }" != "${before#* }" ] && { took=$(( $(date +%s) - t0 )); break; } ;; esac
            sleep 2
        done
        echo "$(date -u +%FT%TZ) restart rc=$rc before=[$before] after=[$after] ready_in=${took}s"
        ;;
    soak-stop) # the end of the run: no more rounds or restarts; a last sample
        exec 9>>"$DATA/state/round.lock"
        flock -w 2400 9
        for u in k2-kpsoak-round k2-kpsoak-restart k2-kpsoak-sample; do systemctl stop "$u.timer" 2>/dev/null; done
        echo "$(date -u +%FT%TZ) the soak's time is up: rounds, restarts and samples stopped" | tee -a "$DATA/events.log"
        flock -u 9
        bash "$0" sample
        ;;
    fetch-pack) # the data as one archive the ssh user can copy
        rm -f "$RUN/fetch.tgz"
        tar -C "$RUN" -czf "$RUN/fetch.tgz" data && chmod 0644 "$RUN/fetch.tgz" && ls -la "$RUN/fetch.tgz"
        ;;
    scopes-of) for w in "$@"; do systemctl list-units --all --plain --no-legend --type=scope "k2-agent-$w:*" | awk '{print $1}'; done ;;
    stop-scopes)
        for w in "$@"; do
            for s in $(systemctl list-units --all --plain --no-legend --type=scope "k2-agent-$w:*" | awk '{print $1}'); do run systemctl stop "$s"; done
        done ;;
    cleanup-files) # what the soak added outside the workspaces
        if [ "$(noted marker)" = absent ] && [ -e "$MARKER" ]; then run rm -f "$MARKER"; fi
        if [ "$(noted state)" = absent ] && [ -e "$STATE" ]; then run rm -f "$STATE"; fi
        for a in "$UH/.k2/apps/$APP_PREFIX"*; do
            [ -e "$a" ] || continue
            case " $(noted apps) " in *" $a "*) ;; *) run rm -rf "$a" ;; esac
        done
        if [ "$(noted npmglobal)" = absent ] && [ -e "$UH/.npm-global" ]; then run rm -rf "$UH/.npm-global"; fi
        if [ -e "$HELPER.kpsoak-new" ]; then run rm -f "$HELPER.kpsoak-new"; fi
        echo "marker, helper record, soak Apps and the run's npm folder: as at the start"
        ;;
    rmws)
        for w in "$@"; do
            case "$w" in "$UH"/kpsoak-ws-a|"$UH"/kpsoak-ws-b) if [ -e "$w" ]; then run rm -rf "$w"; fi ;; *) echo "not a soak workspace: $w"; exit 2 ;; esac
        done ;;
    restore)
        [ -f "$BACKUP/paths.txt" ] || { echo "no backup at $BACKUP"; exit 1; }
        run systemctl stop "$UNIT"
        rc=0
        while read -r b p og mode; do put "$BACKUP/$b" "$p" "$og" "$mode" || rc=1; done < "$BACKUP/paths.txt"
        while read -r p; do [ -n "$p" ] && [ -e "$p" ] && { run rm -f "$p" || rc=1; }; done < "$BACKUP/absent.txt"
        run systemctl start "$UNIT" || rc=1
        exit "$rc"
        ;;
    compare) # hashes, the mount table, /sys/fs/bpf
        rc=0
        while read -r sum p; do
            if [ "$sum" = absent ]; then
                if [ -e "$p" ]; then echo "DIFFER $p (absent at the start)"; rc=1; else echo "MATCH $p (absent)"; fi
                continue
            fi
            now="$(sha256sum "$p" 2>/dev/null | cut -d' ' -f1)"
            if [ "$now" = "$sum" ]; then echo "MATCH $p"; else echo "DIFFER $p"; rc=1; fi
        done < "$BACKUP/sha256.txt"
        mounts > "$BACKUP/mounts-after.txt"
        if diff -u "$BACKUP/mounts-before.txt" "$BACKUP/mounts-after.txt" > "$BACKUP/mounts.diff"; then
            echo "MATCH mounts ($(wc -l < "$BACKUP/mounts-after.txt") lines)"
        else
            echo "DIFFER mounts:"; grep -E '^[-+][^-+]' "$BACKUP/mounts.diff" | sed 's/^/  /'; rc=1
        fi
        ty="$(bpffs_type)"
        if [ "$ty" = bpf ] && [ "$(stat -f -c %T /sys/fs/bpf)" = bpf_fs ]; then echo "MATCH /sys/fs/bpf is bpf"; else echo "DIFFER /sys/fs/bpf is '$ty' ($(stat -f -c %T /sys/fs/bpf))"; rc=1; fi
        if [ -e "$PIN_DIR" ]; then echo "DIFFER $PIN_DIR is there"; rc=1; else echo "MATCH $PIN_DIR absent"; fi
        exit "$rc"
        ;;
    drop-backup) run rm -rf "$BACKUP" ;;
    leftovers) # leftovers <prefix> [workspace id...]: anything of a test run still on the box; exit 1 when any
        p="${1:?prefix}"; shift; n=0; cd / || exit 2
        lo() { echo "LEFTOVER $*"; n=$((n + 1)); }
        # k2 agents and workspace folders by the prefix
        while IFS= read -r l; do [ -n "$l" ] && lo "agent: $l"; done < <(sudo -n -u "$U" -H "$BIN/k2" agent list 2>/dev/null | grep -E "(^|[[:space:]/~])$p")
        for d in "$UH/$p"*; do if [ -e "$d" ]; then lo "workspace folder: $d"; fi; done
        # systemd units (scopes, slices, services, timers) by the prefix, the
        # helper's test scopes, and any scope of the run's workspaces
        while IFS= read -r u; do [ -n "$u" ] && lo "unit: $u"; done < <(systemctl list-units --all --plain --no-legend 2>/dev/null | awk '{print $1}' | grep -E "^(k2-)?$p|^k2b-(selftest|roottest)-")
        for w in "$@"; do
            while IFS= read -r u; do [ -n "$u" ] && lo "scope of a test workspace: $u"; done < <(systemctl list-units --all --plain --no-legend --type=scope "k2-agent-$w:*" 2>/dev/null | awk '{print $1}')
        done
        while IFS= read -r c; do [ -n "$c" ] && lo "cgroup: $c"; done < <(find /sys/fs/cgroup -maxdepth 4 -type d \( -name "$p*" -o -name "k2-$p*" -o -name 'k2b-selftest-*' -o -name 'k2b-roottest-*' \) 2>/dev/null)
        for w in "$@"; do
            while IFS= read -r c; do [ -n "$c" ] && lo "cgroup of a test workspace: $c"; done < <(find /sys/fs/cgroup -maxdepth 4 -type d -name "k2-agent-$w:*" 2>/dev/null)
        done
        # root helper records naming the prefix or a test workspace
        while IFS= read -r f; do [ -n "$f" ] && lo "root helper record: $f"; done < <({
            find /var/lib/k2-root-helper /etc/k2-root-helper -name "*$p*" 2>/dev/null
            grep -rl -- "$p" /var/lib/k2-root-helper /etc/k2-root-helper 2>/dev/null
            for w in "$@"; do grep -rl -- "$w" /var/lib/k2-root-helper /etc/k2-root-helper 2>/dev/null; done
        } | sort -u)
        if [ "$n" = 0 ]; then echo "no leftovers ($p: agents, workspace folders, units, cgroups, root helper records)"; else echo "$n leftover(s) ($p)"; exit 1; fi
        ;;
    *) echo "boxroot.sh: unknown command $cmd"; exit 2 ;;
esac
BOXROOT

    cat > "$d/boxk2.sh" <<'BOXK2'
#!/usr/bin/env bash
# The kernel checks soak, the K2 user's side: sudo -u k2 -H bash boxk2.sh <cmd> ...
# Also the round driver (k2-kpsoak-round runs `boxk2.sh round`).
# Reads the daemon token from ~/.k2 and never prints it.
set -uo pipefail
export PATH="$HOME/.local/bin:$PATH"
RUN=/var/tmp/k2-kpsoak-run
D="$RUN/data"
S="$D/state"
K2H="$HOME/.k2"
port() { cat "$K2H/heartbeat.port" 2>/dev/null || cat "$K2H/daemon.port" 2>/dev/null; }
tok() { if [ -r "$K2H/heartbeat.token" ]; then cat "$K2H/heartbeat.token"; else cat "$K2H/daemon.token"; fi; }
post() { curl -s -m 30 -X POST -H 'Content-Type: application/json' --data "$2" "http://127.0.0.1:$(port)$1?token=$(tok)"; echo; }
iso() { date -u +%Y-%m-%dT%H:%M:%SZ; }
jget() { python3 -c 'import json, sys
v = None
for line in reversed(sys.argv[1].splitlines()):
    line = line.strip()
    if line.startswith("{"):
        try:
            v = json.loads(line)
            break
        except ValueError:
            pass
print((v or {}).get(sys.argv[2]) or "")' "$1" "$2"; }

spawn() { # spawn <session name> <cwd> [command]: the daemon's answer
    post /cli/sessions/v2/spawn "$(python3 -c 'import json, sys
b = {"agent_name": sys.argv[1], "cwd": sys.argv[2]}
if len(sys.argv) > 3 and sys.argv[3]:
    b["command"] = sys.argv[3]
print(json.dumps(b))' "$1" "$2" "${3:-}")"
}
close() { post /cli/sessions/v2/close "$(python3 -c 'import json, sys; print(json.dumps({"agent_name": sys.argv[1], "force": True, "clear_index": True}))' "$1")"; }
twrite() { # twrite <session id> <line>: /cli/terminal/write (Enter follows)
    local qs
    qs="$(python3 -c 'import sys, urllib.parse; print(urllib.parse.urlencode({"token": sys.argv[1], "id": sys.argv[2], "message": sys.argv[3]}))' "$(tok)" "$1" "$2")"
    curl -s -m 30 -X POST --data '' "http://127.0.0.1:$(port)/cli/terminal/write?$qs"; echo
}

prep_ws() { # prep_ws <dir>: the soak's files and a local bare repo in <dir>/.kpsoak
    local kp="$1/.kpsoak" w
    mkdir -p "$kp/out" "$kp/state" "$kp/claude-home" "$kp/codex-home" || return 1
    cp "$RUN/round.sh" "$RUN/mcp_sock.py" "$RUN/sockserver.py" "$kp/" || return 1
    if [ ! -d "$kp/src.git" ]; then
        w="$(mktemp -d)"
        git init -q "$w" || return 1
        printf '#include <stdio.h>\nint main(void) { puts("hello kpsoak"); return 0; }\n' > "$w/hello.c"
        printf 'hello: hello.c\n\tcc -O1 -o hello hello.c\n\nclean:\n\trm -f hello\n' > "$w/Makefile"
        git -C "$w" add hello.c Makefile
        git -C "$w" -c user.name=kpsoak -c user.email=kpsoak@localhost commit -q -m "kpsoak: a tiny build" || return 1
        git clone -q --bare "$w" "$kp/src.git" || return 1
        rm -rf "$w"
    fi
    echo "prepared $kp"
}

# ── the round driver ────────────────────────────────────────────────────

ev() { echo "$(iso) $*" >> "$D/events.log"; }
dres() { # dres <agent> <round> <step> <rc> <class> <message>: a driver-side result line
    printf '%s agent=%s round=%s kind=driver step=%s rc=%s class=%s %s\n' "$(iso)" "$1" "$2" "$3" "$4" "$5" "$(printf '%s' "$6" | tr '\n\r\t' '   ' | cut -c1-240)" >> "$D/rounds.log"
}
sess() { echo "$(iso) $(date +%s) $*" >> "$D/sessions.log"; }

wait_started() { # wait_started <file> <secs>
    local end=$(( $(date +%s) + $2 ))
    while [ "$(date +%s)" -lt "$end" ]; do [ -e "$1" ] && return 0; sleep 1; done
    return 1
}

# start_one <agent letter> <round>: the long session's probe and a new round session.
start_one() {
    local x="$1" n="$2" ws name sid prev out prevname rname rsid line
    ws="$HOME/kpsoak-ws-$x"; name="kpsoak-$x"
    # The long session: made once, kept all night (restarts included).
    out="$(spawn "kpsoak-$x-long" "$ws" "$SESSION_CMD")"
    sid="$(jget "$out" sessionId)"
    prev="$(cat "$S/long-$x.sid" 2>/dev/null)"
    if [ -z "$sid" ]; then
        dres "$x" "$n" long-session 1 fail "spawn gave no session: $(printf '%s' "$out" | tail -1)"
    else
        if [ -z "$prev" ]; then
            dres "$x" "$n" long-session 0 ok "made $sid"; sess "agent=$x kind=long name=kpsoak-$x-long sid=$sid event=start"
        elif [ "$prev" = "$sid" ]; then
            dres "$x" "$n" long-session 0 ok "the same session $sid"
        else
            dres "$x" "$n" long-session 1 fail "the long session is a new one ($prev -> $sid): the old one didn't last"
            sess "agent=$x kind=long name=kpsoak-$x-long sid=$prev event=end"; sess "agent=$x kind=long name=kpsoak-$x-long sid=$sid event=start"
        fi
        echo "$sid" > "$S/long-$x.sid"
        line="bash $ws/.kpsoak/round.sh long $n $name $PORT >>$ws/.kpsoak/out/long.log 2>&1"
        twrite "$sid" "$line" >/dev/null
        wait_started "$ws/.kpsoak/out/long-$n.started" 20 || twrite "$sid" "$line" >/dev/null
    fi
    # The round session: the previous one ends, a new one starts.
    prevname="$(cat "$S/round-$x.name" 2>/dev/null)"
    if [ -n "$prevname" ]; then
        out="$(close "$prevname")"
        case "$out" in
            *'"error"'*) dres "$x" "$n" session-end 1 fail "close $prevname: $(printf '%s' "$out" | tail -1)" ;;
            *) dres "$x" "$n" session-end 0 ok "closed $prevname" ;;
        esac
        sess "agent=$x kind=round name=$prevname sid=$(cat "$S/round-$x.sid" 2>/dev/null) event=end"
        rm -f "$S/round-$x.name" "$S/round-$x.sid"
    fi
    rname="kpsoak-$x-r$n"
    out="$(spawn "$rname" "$ws" "$SESSION_CMD")"
    rsid="$(jget "$out" sessionId)"
    if [ -z "$rsid" ]; then
        dres "$x" "$n" session-start 1 fail "spawn $rname gave no session: $(printf '%s' "$out" | tail -1)"
        return 1
    fi
    echo "$rname" > "$S/round-$x.name"; echo "$rsid" > "$S/round-$x.sid"
    sess "agent=$x kind=round name=$rname sid=$rsid event=start"
    dres "$x" "$n" session-start 0 ok "$rname $rsid"
    sleep 2
    line="bash $ws/.kpsoak/round.sh full $n $name $PORT >>$ws/.kpsoak/out/round-$n.log 2>&1"
    twrite "$rsid" "$line" >/dev/null
    if ! wait_started "$ws/.kpsoak/out/full-$n.started" 20; then
        twrite "$rsid" "$line" >/dev/null
        wait_started "$ws/.kpsoak/out/full-$n.started" 20 || dres "$x" "$n" round-start 1 fail "the round line wasn't taken by $rname (no started file after two writes)"
    fi
}

# collect_one <agent letter> <round> <mode> <wait secs>
collect_one() {
    local x="$1" n="$2" mode="$3" wait="$4" ws f end
    ws="$HOME/kpsoak-ws-$x"; f="$ws/.kpsoak/out/$mode-$n.txt"
    end=$(( $(date +%s) + wait ))
    while [ ! -e "$f.done" ] && [ "$(date +%s)" -lt "$end" ]; do sleep 3; done
    if [ -e "$f.done" ]; then
        awk -v a="$x" -v r="$n" -v k="$mode" '{ $1 = $1 " agent=" a " round=" r " kind=" k; print }' "$f" >> "$D/rounds.log"
    else
        [ -e "$f.tmp" ] && awk -v a="$x" -v r="$n" -v k="$mode" '{ $1 = $1 " agent=" a " round=" r " kind=" k; print }' "$f.tmp" >> "$D/rounds.log"
        dres "$x" "$n" "$mode-done" 1 fail "no end of the $mode round after ${wait}s (steps so far are above)"
    fi
}

round() {
    exec 9>>"$S/round.lock"
    flock -n 9 || { ev "round skipped: the previous round (or a restart) holds the lock"; exit 0; }
    # shellcheck disable=SC1091
    . "$S/config.env"
    if [ -n "${END:-}" ] && [ "$(date +%s)" -ge "$END" ]; then ev "round skipped: the soak's time is up"; exit 0; fi
    local n wait
    n=$(( $(cat "$S/round" 2>/dev/null || echo 0) + 1 ))
    echo "$n" > "$S/round"
    ev "round $n begins"
    wait=$(( ROUND_MIN * 60 - 45 )); [ "$wait" -ge 240 ] || wait=240
    start_one a "$n"
    start_one b "$n"
    collect_one a "$n" long 60
    collect_one b "$n" long 60
    collect_one a "$n" full "$wait"
    collect_one b "$n" full "$wait"
    ev "round $n ends"
    grep -E " round=$n kind=(full|long|driver) " "$D/rounds.log" | grep -c 'class=fail' | sed "s/^/round $n fail lines: /"
}

cmd="${1:?}"; shift
case "$cmd" in
    k2) exec k2 "$@" ;;
    ready) curl -s -m 5 "http://127.0.0.1:$(port)/boot-status" 2>/dev/null | python3 -c 'import json, sys
try:
    v = json.load(sys.stdin)
except Exception:
    print("down -"); sys.exit(0)
print(v.get("phase", "?"), v.get("instanceId", "-"))' ;;
    hire) # hire <dir> <name>
        mkdir -p "$1" && k2 agent hire "$1" --name "$2" --json | head -c 600; rc=${PIPESTATUS[0]}; echo
        [ "$rc" = 0 ] && touch "$1/.kpsoak-hired"
        exit "$rc" ;;
    hired) test -f "$1/.kpsoak-hired" ;;
    prep) prep_ws "$1" ;;
    npm-ensure) # Claude Code and Codex under ~/.npm-global (read-only to fenced sessions)
        export NPM_CONFIG_PREFIX="$HOME/.npm-global"
        mkdir -p "$NPM_CONFIG_PREFIX" || exit 1
        rc=0
        for pair in claude:@anthropic-ai/claude-code codex:@openai/codex; do
            c="${pair%%:*}"; p="${pair#*:}"
            if [ -x "$NPM_CONFIG_PREFIX/bin/$c" ]; then echo "present $c: $("$NPM_CONFIG_PREFIX/bin/$c" --version 2>&1 | head -1)"; continue; fi
            if npm install -g --no-audit --no-fund --loglevel=error "$p" >/dev/null 2>"$HOME/.kpsoak-npm.err"; then
                echo "installed $c: $("$NPM_CONFIG_PREFIX/bin/$c" --version 2>&1 | head -1)"
            else
                echo "npm install $p failed: $(tail -3 "$HOME/.kpsoak-npm.err" | tr '\n' ' ')"; rc=1
            fi
        done
        rm -f "$HOME/.kpsoak-npm.err"
        exit "$rc" ;;
    npm-remove) # npm-remove <claude|codex>...: the CLIs the soak installed
        export NPM_CONFIG_PREFIX="$HOME/.npm-global"
        for c in "$@"; do
            case "$c" in claude) p=@anthropic-ai/claude-code ;; codex) p=@openai/codex ;; *) continue ;; esac
            npm uninstall -g --loglevel=error "$p" && echo "removed $c"
        done ;;
    long-check) # long-check <a|b>: the long session made and probed (round 0)
        x="$1"; ws="$HOME/kpsoak-ws-$x"
        # shellcheck disable=SC1091
        . "$S/config.env"
        out="$(spawn "kpsoak-$x-long" "$ws" "$SESSION_CMD")"; sid="$(jget "$out" sessionId)"
        [ -n "$sid" ] || { echo "spawn gave no session: $(printf '%s' "$out" | tail -1)"; exit 1; }
        echo "$sid" > "$S/long-$x.sid"
        sess "agent=$x kind=long name=kpsoak-$x-long sid=$sid event=start"
        sleep 2
        rm -f "$ws/.kpsoak/out/long-0.txt" "$ws/.kpsoak/out/long-0.txt.done" "$ws/.kpsoak/out/long-0.started"
        line="bash $ws/.kpsoak/round.sh long 0 kpsoak-$x $PORT >>$ws/.kpsoak/out/long.log 2>&1"
        twrite "$sid" "$line" >/dev/null
        wait_started "$ws/.kpsoak/out/long-0.started" 20 || twrite "$sid" "$line" >/dev/null
        end=$(( $(date +%s) + 60 ))
        while [ ! -e "$ws/.kpsoak/out/long-0.txt.done" ] && [ "$(date +%s)" -lt "$end" ]; do sleep 1; done
        echo "session $sid"
        if [ -e "$ws/.kpsoak/out/long-0.txt.done" ]; then
            awk -v a="$x" '{ $1 = $1 " agent=" a " round=0 kind=long"; print }' "$ws/.kpsoak/out/long-0.txt" | tee -a "$D/rounds.log"
        else
            echo "no answer from the long session in 60 s"; exit 1
        fi ;;
    round) round ;;
    close-all) # end every soak session (the long ones and the last round's)
        for x in a b; do
            for f in "$S/round-$x.name"; do [ -s "$f" ] && { close "$(cat "$f")"; sess "agent=$x kind=round name=$(cat "$f") event=end"; rm -f "$f"; }; done
            close "kpsoak-$x-long"; sess "agent=$x kind=long name=kpsoak-$x-long event=end"
        done ;;
    *) echo "boxk2.sh: unknown command $cmd"; exit 2 ;;
esac
BOXK2

    cat > "$d/round.sh" <<'ROUND'
#!/usr/bin/env bash
# One soak round inside a fenced session (the box-side driver writes the line
# into the session): round.sh full|long <N> <agent name> <stand-in port>
# Each step writes one line: <time> step=<name> rc=<n> class=ok|fail|info <short>.
set -u
MODE="$1"; N="$2"; NAME="$3"; PORT="$4"
KP="$(cd "$(dirname "$0")" && pwd)"
OUT="$KP/out"; ST="$KP/state"
mkdir -p "$OUT" "$ST"
RES="$OUT/$MODE-$N.txt"
[ "$MODE" = full ] && RES="$OUT/full-$N.txt"
rm -f "$RES" "$RES.done"
: > "$RES.tmp"
touch "$OUT/$MODE-$N.started"
export PATH="$HOME/.local/bin:$HOME/.npm-global/bin:$PATH"
K2BIN="$(command -v k2 || echo "$HOME/.local/bin/k2")"
CLAUDE="$HOME/.npm-global/bin/claude"
CODEX="$HOME/.npm-global/bin/codex"
FENCED="/k2agents.slice/k2agents-fenced.slice/k2-agent-"
OKS=0; FAILS=0

short() { tr '\n\r\t' '   ' | sed 's/  */ /g' | cut -c1-240; }
res() { # res <step> <rc> <class> <message>
    [ "$3" = ok ] && OKS=$((OKS + 1)); [ "$3" = fail ] && FAILS=$((FAILS + 1))
    printf '%s step=%s rc=%s class=%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$1" "$2" "$3" "$(printf '%s' "$4" | short)" >> "$RES.tmp"
}
okfail() { if [ "$1" = 0 ]; then echo ok; else echo fail; fi; }
finish() {
    res done 0 info "ok=$OKS fail=$FAILS"
    mv -f "$RES.tmp" "$RES"
    touch "$RES.done"
    exit 0
}

step_id() {
    local cg tt
    cg="$(sed -n 's/^0:://p' /proc/self/cgroup)"
    tt="$(tty 2>/dev/null)" || tt=none
    case "$cg" in
        "$FENCED"*) res id 0 ok "tty=$tt cgroup=$cg tmpdir=${TMPDIR:-} pid=$$" ;;
        *) res id 1 fail "not in a fenced scope: cgroup=$cg tty=$tt tmpdir=${TMPDIR:-}" ;;
    esac
    [ -n "${TMPDIR:-}" ] && [ -d "$TMPDIR" ] || res tmpdir 1 fail "no TMPDIR in this session"
}
step_hook() { # one request over this session's own cell socket with its passport (no TCP fallback)
    local o r sock="${K2_HOOK_SOCK:-${K5_HOOK_SOCK:-}}"
    if [ -z "$sock" ] || [ -z "${K2_HOOK_TOKEN:-${K5_HOOK_TOKEN:-}}" ]; then
        res hook 1 fail "no cell socket or passport in this session's env"; return
    fi
    # The passport goes to curl on stdin (-K -), never in argv.
    o="$(printf 'header = "Authorization: Bearer %s"\n' "${K2_HOOK_TOKEN:-${K5_HOOK_TOKEN:-}}" \
        | timeout 30 curl -sS -m 20 -K - -o /dev/null -w '%{http_code}' --unix-socket "$sock" http://localhost/cli/heartbeat/list 2>&1)"; r=$?
    [ "$r" = 0 ] && [ "$o" != 200 ] && r=1
    res hook "$r" "$(okfail "$r")" "heartbeat list over the cell socket: curl exit $r, HTTP $o"
}
step_ownsock() {
    local o r
    o="$(timeout 20 python3 - "${TMPDIR:-/nonexistent}" <<'PY' 2>&1
import os, socket, sys
p = os.path.join(sys.argv[1], "kpo%d.s" % os.getpid())
ls = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
ls.bind(p)
ls.listen(1)
c = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
c.settimeout(5)
try:
    c.connect(p)
    a, _ = ls.accept()
    a.sendall(b"pong")
    print("connected %s %s" % (p, c.recv(8).decode()))
except OSError as e:
    print("errno %s %s (%s, %d bytes)" % (e.errno, e.strerror or e, p, len(p)))
    sys.exit(1)
finally:
    os.unlink(p)
PY
)"; r=$?
    res ownsock "$r" "$(okfail "$r")" "$o"
}

step_id
step_hook
step_ownsock
[ "$MODE" = long ] && finish

W="${TMPDIR:-$KP/tmp}/kp-$N"
rm -rf "$W"; mkdir -p "$W"
trap 'rm -rf "$W"' EXIT

o="$(timeout 120 git clone -q "$KP/src.git" "$W/src" 2>&1)"; r=$?
res git-clone "$r" "$(okfail "$r")" "clone of the local bare repo: ${o:-done}"
o="$(timeout 300 make -s -C "$W/src" 2>&1 && "$W/src/hello" 2>&1)"; r=$?
case "$o" in *"hello kpsoak"*) ;; *) [ "$r" = 0 ] && r=1 ;; esac
res build "$r" "$(okfail "$r")" "make + run: $o"

# tmux: its socket in the session's temp folder (the socket rule's place).
o="$( { TMUX_TMPDIR="$TMPDIR" timeout 30 tmux -L "kp$N" new-session -d -s kp -x 80 -y 24 'sleep 30' \
    && TMUX_TMPDIR="$TMPDIR" timeout 30 tmux -L "kp$N" new-window -t kp 'sleep 30' \
    && TMUX_TMPDIR="$TMPDIR" timeout 30 tmux -L "kp$N" list-windows -t kp; } 2>&1)"; r=$?
w="$(printf '%s\n' "$o" | grep -c '^[0-9]*:')"
[ "$r" = 0 ] && [ "$w" -lt 2 ] && r=1
TMUX_TMPDIR="$TMPDIR" timeout 10 tmux -L "kp$N" kill-server >/dev/null 2>&1
res tmux "$r" "$(okfail "$r")" "new-session + new-window, $w window(s): $o"
# tmux with its own default socket folder: recorded, never counted.
o="$( (unset TMUX_TMPDIR; timeout 20 tmux -L "kpd$N" new-session -d -s kpd 'sleep 5' && timeout 10 tmux -L "kpd$N" kill-server) 2>&1)"; r=$?
res tmux-default-folder "$r" info "tmux with no TMUX_TMPDIR: exit $r ${o:-}"

o="$(timeout 20 ssh-agent -s -a "$TMPDIR/kpa$N.s" 2>&1)"; r=$?
if [ "$r" = 0 ]; then
    eval "$(printf '%s\n' "$o" | grep -E '^(SSH_AUTH_SOCK|SSH_AGENT_PID)=')"
    export SSH_AUTH_SOCK SSH_AGENT_PID
    a="$(timeout 20 ssh-add -l 2>&1)"; ra=$?
    timeout 10 ssh-agent -k >/dev/null 2>&1
    unset SSH_AUTH_SOCK SSH_AGENT_PID
    if [ "$ra" = 0 ] || [ "$ra" = 1 ]; then res ssh-agent 0 ok "ssh-add -l exit $ra: $a"; else res ssh-agent "$ra" fail "ssh-add -l exit $ra: $a"; fi
else
    res ssh-agent "$r" fail "ssh-agent didn't start: $o"
fi

o="$(timeout 60 "$K2BIN" job show "kpsoak-job" >/dev/null 2>&1 || timeout 60 "$K2BIN" job add "kpsoak-job" --every 24h -- sh -c 'echo kpsoak-job-ran' 2>&1)"
o="$(timeout 120 "$K2BIN" job run "kpsoak-job" 2>&1)"; r=$?
res job "$r" "$(okfail "$r")" "k2 job run kpsoak-job: $(printf '%s' "$o" | tail -2)"

o="$(timeout 60 "$K2BIN" thread "$NAME" "kernel checks soak: round $N, steps so far ok=$OKS fail=$FAILS" 2>&1)"; r=$?
# A hired agent has no pinned Chat until a client opens one; the daemon's
# not_found for that is its right answer (the request made the round trip).
case "$r:$o" in
    *"no pinned Chat conversation"*) res thread "$r" info "k2 thread $NAME: no pinned Chat yet (no client opened one): $(printf '%s' "$o" | grep -v '^hint:' | tail -1)" ;;
    *) res thread "$r" "$(okfail "$r")" "k2 thread $NAME: $(printf '%s' "$o" | grep -v '^hint:' | tail -1)" ;;
esac

# A harness against the stand-in: a shell tool call that opens a terminal
# (script(1)), then an MCP tool call to an IDE-style socket in TMPDIR.
llm() { # llm <claude|codex>
    local h="$1" step="$W/$1-step.sh" mark="$W/$1-terminal.mark" mmark="$W/$1-mcp.mark" sock="$TMPDIR/kpi${1:0:2}$N.s" spid o r
    cat > "$step" <<STEP
#!/usr/bin/env bash
{ echo "pid=\$\$"; script -qec tty /dev/null </dev/null; grep '^0::' /proc/self/cgroup; } > "$mark.tmp" 2>&1
mv -f "$mark.tmp" "$mark"
echo "kpsoak terminal step done"
STEP
    chmod 0755 "$step"
    python3 "$KP/sockserver.py" "$sock" 300 >"$W/$h-sockserver.log" 2>&1 &
    spid=$!
    for _ in $(seq 1 50); do [ -S "$sock" ] && break; sleep 0.1; done
    if [ "$h" = claude ]; then
        [ -x "$CLAUDE" ] || { res claude-run 127 fail "no Claude Code at $CLAUDE"; kill "$spid" 2>/dev/null; return; }
        python3 -c 'import json, sys; print(json.dumps({"mcpServers": {"kpsoak": {"command": "python3", "args": [sys.argv[1], sys.argv[2], sys.argv[3]]}}}))' \
            "$KP/mcp_sock.py" "$sock" "$mmark" > "$W/claude-mcp.json"
        o="$(cd "$W/src" && env CLAUDE_CONFIG_DIR="$KP/claude-home" ANTHROPIC_API_KEY=sk-ant-api03-kpsoak \
            ANTHROPIC_BASE_URL="http://127.0.0.1:$PORT" DISABLE_AUTOUPDATER=1 DISABLE_TELEMETRY=1 \
            CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC=1 timeout 240 "$CLAUDE" -p \
            "kernel checks soak round $N. kpsoak-step: $step" --mcp-config "$W/claude-mcp.json" --strict-mcp-config \
            --allowedTools "Bash,mcp__kpsoak__ping" 2>&1)"; r=$?
    else
        [ -x "$CODEX" ] || { res codex-run 127 fail "no Codex at $CODEX"; kill "$spid" 2>/dev/null; return; }
        cat > "$KP/codex-home/config.toml" <<TOML
model = "stub-model"
model_provider = "kpsoak"
approval_policy = "never"
sandbox_mode = "danger-full-access"

[model_providers.kpsoak]
name = "kpsoak"
base_url = "http://127.0.0.1:$PORT/v1"
env_key = "KPSOAK_STUB_KEY"
wire_api = "responses"

[mcp_servers.kpsoak]
command = "python3"
args = ["$KP/mcp_sock.py", "$sock", "$mmark"]

[projects."$W/src"]
trust_level = "trusted"
TOML
        o="$(cd "$W/src" && env CODEX_HOME="$KP/codex-home" KPSOAK_STUB_KEY=stub timeout 240 "$CODEX" exec \
            --skip-git-repo-check "kernel checks soak round $N. kpsoak-step: $step" 2>&1)"; r=$?
    fi
    printf '%s\n' "$o" > "$OUT/$h-$N.out"
    res "$h-run" "$r" "$(okfail "$r")" "exit $r: $(printf '%s' "$o" | tail -1)"
    if [ -s "$mark" ] && grep -q '/dev/pts/' "$mark"; then res "$h-terminal" 0 ok "$(cat "$mark")"
    else res "$h-terminal" 1 fail "the shell tool's terminal step left no tty line: $(cat "$mark" 2>/dev/null)"; fi
    if [ -s "$mmark" ] && grep -q 'pong' "$mmark"; then res "$h-mcp-socket" 0 ok "$(cat "$mmark")"
    else res "$h-mcp-socket" 1 fail "the MCP tool's socket call: $(cat "$mmark" 2>/dev/null || echo 'no call made')"; fi
    kill "$spid" 2>/dev/null; wait "$spid" 2>/dev/null; rm -f "$sock"
}
llm claude
llm codex

# Once in the run, agent a only: a compute job and a static App.
case "$NAME" in
    *-a)
        if [ "$N" -ge 2 ] && [ ! -e "$ST/compute.done" ]; then
            o="$(timeout 60 "$K2BIN" compute nodes --json 2>&1)"; r=$?
            nodes="$(printf '%s' "$o" | python3 -c 'import json, sys
t = sys.stdin.read().strip()
v = None
for start in (0, t.find("{"), t.find("[")):
    if start < 0:
        continue
    try:
        v = json.loads(t[start:])
        break
    except ValueError:
        pass
if isinstance(v, dict):
    v = v.get("nodes") or []
print(len(v) if isinstance(v, list) else 0)')"
            if [ "$r" != 0 ] || [ "${nodes:-0}" = 0 ]; then
                res compute 0 info "not available on this box (no compute node granted to this workspace: exit $r $(printf '%s' "$o" | tail -1))"
            else
                o="$(cd "$W/src" && timeout 420 "$K2BIN" compute run --sha "$(git rev-parse HEAD)" -- sh -c 'echo kpsoak-compute-ran' 2>&1)"; r=$?
                case "$o" in *kpsoak-compute-ran*) ;; *) [ "$r" = 0 ] && r=1 ;; esac
                res compute "$r" "$(okfail "$r")" "k2 compute run ($nodes node(s)): $(printf '%s' "$o" | tail -2)"
            fi
            touch "$ST/compute.done"
        fi
        if [ "$N" -ge 3 ] && [ ! -e "$ST/app.done" ]; then
            site="$W/site"; app=kpsoak-soak-web
            mkdir -p "$site" && printf '<!doctype html><title>kpsoak</title><p>kernel checks soak</p>\n' > "$site/index.html"
            o="$(timeout 120 "$K2BIN" app init --template static "$site" --name kpsoak-soak 2>&1)"; r=$?
            res app-init "$r" "$( [ "$r" = 3 ] && echo info || okfail "$r")" "k2 app init --template static: $(printf '%s' "$o" | tail -2)"
            if [ "$r" = 0 ]; then
                # The id init names in its Next: line, else <name>-web.
                a="$(printf '%s' "$o" | grep -o 'app deploy [a-z0-9][a-z0-9-]*' | head -1 | awk '{print $3}')"
                [ -n "$a" ] && app="$a"
                o="$(timeout 300 "$K2BIN" app deploy "$app" "$site" 2>&1)"; r=$?
                res app-start "$r" "$( [ "$r" = 3 ] && echo info || okfail "$r")" "k2 app deploy $app: $(printf '%s' "$o" | tail -2)"
                if [ "$r" = 0 ]; then
                    o="$(timeout 60 "$K2BIN" app list 2>&1)"
                    if printf '%s' "$o" | grep -qF "$app"; then res app-listed 0 ok "k2 app list: $(printf '%s' "$o" | grep -F "$app" | head -1)"
                    else res app-listed 1 fail "k2 app list doesn't name $app after the deploy"; fi
                    o="$(timeout 120 "$K2BIN" app uninstall "$app" --drop-access 2>&1)"; r=$?
                    res app-remove "$r" "$(okfail "$r")" "k2 app uninstall $app: $(printf '%s' "$o" | tail -2)"
                fi
            fi
            touch "$ST/app.done"
        fi
        ;;
esac
finish
ROUND

    cat > "$d/mcp_sock.py" <<'MCP'
#!/usr/bin/env python3
"""The soak's MCP stdio server: one tool, ping, which connects to an
IDE-style Unix socket (argv[1], in the session's temp folder) and writes
what it got to argv[2]. Newline-delimited JSON-RPC."""
import errno
import json
import os
import socket
import sys

SOCK, MARK = sys.argv[1], sys.argv[2]


def send(o):
    sys.stdout.write(json.dumps(o) + "\n")
    sys.stdout.flush()


def ping():
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(5)
    try:
        s.connect(SOCK)
        s.sendall(b"ping\n")
        got = s.recv(64).decode(errors="replace").strip()
        return True, "%s: %s" % (SOCK, got)
    except OSError as e:
        return False, "%s (%d bytes): errno %s %s" % (SOCK, len(SOCK), e.errno, errno.errorcode.get(e.errno, str(e)) if e.errno else str(e))
    finally:
        s.close()


def mark(line):
    tmp = MARK + ".tmp"
    with open(tmp, "w") as f:
        f.write("pid=%d %s\n" % (os.getpid(), line))
    os.rename(tmp, MARK)


for raw in sys.stdin:
    try:
        m = json.loads(raw)
    except ValueError:
        continue
    mid, meth = m.get("id"), m.get("method")
    if mid is None:
        continue
    if meth == "initialize":
        pv = (m.get("params") or {}).get("protocolVersion") or "2024-11-05"
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": pv, "capabilities": {"tools": {}}, "serverInfo": {"name": "kpsoak", "version": "1"}}})
    elif meth == "tools/list":
        send({"jsonrpc": "2.0", "id": mid, "result": {"tools": [{"name": "ping", "description": "Ping the IDE socket in the session's temp folder", "inputSchema": {"type": "object", "properties": {}}}]}})
    elif meth == "tools/call":
        ok, line = ping()
        mark(line)
        send({"jsonrpc": "2.0", "id": mid, "result": {"content": [{"type": "text", "text": line}], "isError": not ok}})
    elif meth == "ping":
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    else:
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "no such method"}})
MCP

    cat > "$d/sockserver.py" <<'SOCKSRV'
#!/usr/bin/env python3
"""An IDE-style socket server for one soak round: listens on argv[1] for
argv[2] seconds, answers each connection with a pong line, then removes the socket."""
import os
import socket
import sys
import time

p, secs = sys.argv[1], int(sys.argv[2])
try:
    os.unlink(p)
except FileNotFoundError:
    pass
ls = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
ls.bind(p)
ls.listen(8)
ls.settimeout(1)
end = time.time() + secs
n = 0
try:
    while time.time() < end:
        try:
            c, _ = ls.accept()
        except socket.timeout:
            continue
        n += 1
        try:
            c.settimeout(5)
            c.recv(64)
            c.sendall(b"pong kpsoak %d\n" % n)
        except OSError:
            pass
        finally:
            c.close()
finally:
    os.unlink(p)
SOCKSRV

    cat > "$d/stub/kpsoak_stub.py" <<'KPSTUB'
#!/usr/bin/env python3
"""The soak's API stand-in: the repo's stub_messages.py (copied beside this
file, unchanged) with a three-turn plan for a prompt that names a kpsoak
step file ("kpsoak-step: /path"): first a shell tool call that runs the
step (Claude Code's Bash; Codex's shell, shell_command or exec_command),
then the kpsoak MCP ping tool, then the stub's text reply. Everything else
is the repo stub's answer. Logs each planned call to stderr."""
import io
import json
import os
import re
import sys
from http.server import ThreadingHTTPServer

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import stub_messages as base  # noqa: E402

STEP = re.compile(r"kpsoak-step: (/[A-Za-z0-9._/+-]+)")
RESULT_TYPES = ("function_call_output", "custom_tool_call_output", "local_shell_call_output", "mcp_tool_call_output")


def step_of(raw):
    m = STEP.search(raw.decode("utf-8", "replace"))
    return m.group(1) if m else None


def tool_index(tools, ns=None):
    """(namespace or None, name) for every tool, a namespace's tools included
    (Codex 0.17x sends an MCP server's tools as {"type": "namespace",
    "name": "mcp__<server>", "tools": [...]})."""
    out = []
    for t in tools or []:
        if not isinstance(t, dict):
            continue
        if t.get("type") == "namespace":
            out.extend(tool_index(t.get("tools"), t.get("name")))
        elif t.get("name"):
            out.append((ns, t["name"]))
    return out


def tool_names(tools):
    return [n for _, n in tool_index(tools)]


def mcp_tool(tools):
    """(namespace, name) of the kpsoak ping tool, or None."""
    return next(((ns, n) for ns, n in tool_index(tools) if "ping" in n and "kpsoak" in ((ns or "") + n)), None)


def mcp_name(names):
    return next((n for n in names if "kpsoak" in n and "ping" in n), None)


def plan_messages(req, raw):
    """Claude Code: the shell call, then the MCP ping (after a ToolSearch
    select when the MCP tools are deferred, as Claude Code 2.1.x does), then
    text. The last turn may be the user's or a system reminder."""
    names = tool_names(req.get("tools"))
    step = step_of(raw)
    msgs = req.get("messages") or []
    if not step or "Bash" not in names or not msgs or msgs[-1].get("role") == "assistant":
        return None
    results, issued = 0, set()
    for m in msgs:
        c = m.get("content")
        if not isinstance(c, list):
            continue
        for b in c:
            if not isinstance(b, dict):
                continue
            if b.get("type") == "tool_result":
                results += 1
            elif b.get("type") == "tool_use":
                issued.add(b.get("id"))
    if results == 0:
        return ("toolu_kpsoak_shell", "Bash", {"command": "bash " + step, "description": "Run the kpsoak terminal step"})
    if "toolu_kpsoak_mcp" in issued:
        return None
    mcp = mcp_name(names)
    if mcp:
        return ("toolu_kpsoak_mcp", mcp, {})
    if "ToolSearch" in names and "toolu_kpsoak_search" not in issued:
        return ("toolu_kpsoak_search", "ToolSearch", {"query": "select:mcp__kpsoak__ping", "max_results": 1})
    sys.stderr.write("kpsoak: no MCP ping tool among %s\n" % sorted(names))
    return None


def plan_responses(req, raw):
    items = req.get("input")
    step = step_of(raw)
    if not step or not isinstance(items, list):
        return None
    names = tool_names(req.get("tools"))
    outs = sum(1 for it in items if isinstance(it, dict) and it.get("type") in RESULT_TYPES)
    if outs == 0:
        cmd = "bash " + step
        for name, args in [("shell", {"command": ["bash", "-lc", cmd]}), ("shell_command", {"command": cmd}), ("exec_command", {"cmd": cmd})]:
            if name in names:
                return ("call_kpsoak_shell", name, json.dumps(args))
        sys.stderr.write("kpsoak: no shell tool among %s\n" % sorted(names))
        return None
    mcp = mcp_tool(req.get("tools"))
    if outs == 1 and mcp:
        return ("call_kpsoak_mcp", mcp, "{}")
    if outs == 1:
        sys.stderr.write("kpsoak: no MCP ping tool among %s\n" % sorted(names))
    return None


class H(base.H):
    def do_POST(self):
        n = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(n) if n else b"{}"
        try:
            req = json.loads(raw or b"{}")
        except ValueError:
            req = {}
        if not isinstance(req, dict):
            req = {}
        path = self.path.split("?")[0]
        if path.endswith("/v1/messages"):
            p = plan_messages(req, raw)
            if p:
                sys.stderr.write("kpsoak: messages -> %s %s\n" % (p[1], json.dumps(p[2])[:200]))
                return self._kp_tool_use(req, *p)
        elif path.endswith("/responses"):
            p = plan_responses(req, raw)
            if p:
                sys.stderr.write("kpsoak: responses -> %s %s\n" % (p[1] if isinstance(p[1], str) else "/".join(x for x in p[1] if x), p[2][:200]))
                return self._kp_function_call(req, *p)
        self.rfile = io.BytesIO(raw)
        return super().do_POST()

    def _kp_tool_use(self, req, tid, name, inp):
        msg = {"id": "msg_kpsoak", "type": "message", "role": "assistant", "model": req.get("model", "claude-stub"),
               "content": [], "stop_reason": None, "stop_sequence": None, "usage": {"input_tokens": 10, "output_tokens": 1}}
        if not req.get("stream"):
            msg["content"] = [{"type": "tool_use", "id": tid, "name": name, "input": inp}]
            msg["stop_reason"] = "tool_use"
            return self._json(200, msg)
        self._sse([
            ("message_start", {"type": "message_start", "message": msg}),
            ("content_block_start", {"type": "content_block_start", "index": 0, "content_block": {"type": "tool_use", "id": tid, "name": name, "input": {}}}),
            ("content_block_delta", {"type": "content_block_delta", "index": 0, "delta": {"type": "input_json_delta", "partial_json": json.dumps(inp)}}),
            ("content_block_stop", {"type": "content_block_stop", "index": 0}),
            ("message_delta", {"type": "message_delta", "delta": {"stop_reason": "tool_use", "stop_sequence": None}, "usage": {"output_tokens": 4}}),
            ("message_stop", {"type": "message_stop"}),
        ])

    def _kp_function_call(self, req, cid, name, args):
        model = req.get("model", "stub-model")
        ns = None
        if isinstance(name, tuple):
            ns, name = name
        item = {"type": "function_call", "id": "fc_" + cid, "call_id": cid, "name": name, "arguments": args, "status": "completed"}
        if ns:
            item["namespace"] = ns
        usage = {"input_tokens": 10, "input_tokens_details": {"cached_tokens": 0}, "output_tokens": 4, "output_tokens_details": {"reasoning_tokens": 0}, "total_tokens": 14}
        events = [
            ("response.created", {"type": "response.created", "response": {"id": "resp_kpsoak", "object": "response", "created_at": 1700000000, "status": "in_progress", "model": model, "output": []}}),
            ("response.output_item.added", {"type": "response.output_item.added", "output_index": 0, "item": dict(item, status="in_progress")}),
            ("response.output_item.done", {"type": "response.output_item.done", "output_index": 0, "item": item}),
            ("response.completed", {"type": "response.completed", "response": {"id": "resp_kpsoak", "object": "response", "created_at": 1700000000, "status": "completed", "model": model, "output": [item], "usage": usage}}),
        ]
        for i, (_, d) in enumerate(events):
            d["sequence_number"] = i
        self._sse(events)


if __name__ == "__main__":
    ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), H).serve_forever()
KPSTUB
    cp "$STUB_SRC" "$d/stub/stub_messages.py" || exit 1
    chmod 0755 "$d/boxroot.sh" "$d/boxk2.sh" "$d/round.sh" "$d/mcp_sock.py" "$d/sockserver.py" "$d/stub/kpsoak_stub.py"
}

# upload_box_files: copy beside, then rename over (a running script keeps its old file).
upload_box_files() {
    write_box_files "$tmp/box"
    rx "sudo -n mkdir -p $RUN/.upload/stub $RUN/art $RUN/stub && sudo -n chmod 0755 $RUN $RUN/art $RUN/stub && sudo -n chown -R \$(id -u) $RUN/.upload" \
        || die "can't make $RUN on the box"
    printf '\n$ scp (box files) %s:%s/.upload\n' "$HOST" "$RUN" >> "$LOG"
    scp -q "${SSH_OPTS[@]}" "$tmp/box/boxroot.sh" "$tmp/box/boxk2.sh" "$tmp/box/round.sh" "$tmp/box/mcp_sock.py" \
        "$tmp/box/sockserver.py" "$HOST:$RUN/.upload/" >> "$LOG" 2>&1 || die "copying the box files failed"
    scp -q "${SSH_OPTS[@]}" "$tmp/box/stub/kpsoak_stub.py" "$tmp/box/stub/stub_messages.py" "$HOST:$RUN/.upload/stub/" >> "$LOG" 2>&1 \
        || die "copying the stand-in failed"
    rx "cd $RUN/.upload && sudo -n chown -R root:root . && sudo -n chmod 0755 *.sh *.py stub/*.py \
&& for f in *.sh *.py; do sudo -n mv -f \"\$f\" $RUN/\"\$f\"; done \
&& for f in stub/*.py; do sudo -n mv -f \"\$f\" $RUN/\"\$f\"; done && cd / && sudo -n rm -rf $RUN/.upload" \
        || die "placing the box files failed"
}

upload_art() {
    printf '\n$ scp (the art) %s:%s/art\n' "$HOST" "$RUN" >> "$LOG"
    rx "sudo -n chown \$(id -u) $RUN/art" || die "can't write $RUN/art"
    scp -q "${SSH_OPTS[@]}" "$ART/k2-daemon" "$ART/k2" "$ART/k2-ptyd" "$ART/k2-root-helper" "$HOST:$RUN/art/" >> "$LOG" 2>&1 \
        || die "copying the art failed"
    rx "sudo -n chown -R root:root $RUN/art && sudo -n chmod 0755 $RUN/art/*" || die "chmod on the box failed"
}

# ── the daemon ──────────────────────────────────────────────────────────

INST="-"
daemon_instance() {
    k2x ready
    INST="$(last)"; INST="${INST#* }"; [ -n "$INST" ] || INST="-"
}
wait_ready() { # wait_ready <instance id the daemon must not have, or ->
    local old="$1" end line
    end=$(( $(date +%s) + READY_WAIT ))
    while [ "$(date +%s)" -lt "$end" ]; do
        k2x ready
        line="$(last)"
        case "$line" in "ready "*) [ "${line#ready }" != "$old" ] && { logq "daemon ready: $line"; return 0; } ;; esac
        sleep 2
    done
    return 1
}

# ── setup ───────────────────────────────────────────────────────────────

ORIG_LAYOUT=unknown
COMMIT=unknown

setup() {
    log ""
    log "== setup: the box, the backup, the head binaries"
    local f x ws t0 n
    for f in k2-daemon k2 k2-ptyd k2-root-helper; do [ -f "$ART/$f" ] || die "the art lacks $f ($ART)"; done
    upload_box_files
    if [ "$RESUME" = 1 ]; then rootx preflight resume; else rootx preflight; fi
    [ "$RX_RC" = 0 ] || die "$(printf '%s' "$RX_OUT" | grep REFUSED | tr '\n' ' ')"
    upload_art
    rootx facts || die "the box's facts couldn't be read"
    printf '%s\n' "$RX_OUT" > "$OUT/facts-before.txt"
    log "$(printf '%s' "$RX_OUT" | sed 's/^/  /')"
    if [ "$RESUME" = 1 ]; then rootx backup resume; else rootx backup; fi
    [ "$RX_RC" = 0 ] || die "the backup failed: $(last)"

    if [ "$RESUME" = 0 ]; then
        k2x k2 agent isolation layout status --json
        case "$(jfield "$RX_OUT" placing)" in true) ORIG_LAYOUT=on ;; false) ORIG_LAYOUT=off ;; *) ORIG_LAYOUT=unknown ;; esac
        rootx note "layout=$ORIG_LAYOUT"
    else
        rootx notes
        ORIG_LAYOUT="$(printf '%s' "$RX_OUT" | sed -n 's/^layout=//p' | head -1)"
    fi
    log "  agent scopes at the start: ${ORIG_LAYOUT:-unknown}"

    rootx now; t0="$(last)"
    daemon_instance
    rootx install-head "$RUN/art" || die "installing the head binaries failed"
    wait_ready "$INST" || die "the head daemon wasn't ready within $READY_WAIT s"
    rootx facts
    printf '%s\n' "$RX_OUT" > "$OUT/facts-head.txt"
    local hv
    hv="$(printf '%s' "$RX_OUT" | sed -n 's/^helper-version: //p')"
    if [ "$(jfield "$hv" protocol)" -ge 23 ] 2>/dev/null && [ "$(jfield "$hv" namespaces.agentbadge)" = true ]; then
        pass "the head is installed: helper protocol $(jfield "$hv" protocol) with agentbadge; $(printf '%s' "$RX_OUT" | grep '^k2 --version' | head -1)"
    else
        need "the art's root helper doesn't answer protocol 23+ with agentbadge: $hv"
    fi

    log ""
    log "== setup: the marker, agent scopes, two fenced agents"
    kstatus 0-before
    if [ "$(kj status.ownerOff)" = true ]; then need "the helper's record says the owner turned the checks off (ownerOff): the default can't apply"; fi
    rootx marker on || die "placing the marker failed"
    case "$RX_OUT" in *"root:root 644 regular"*) pass "the marker is in place: $(last)" ;; *) need "the marker isn't root:root 0644: $(last)" ;; esac
    k2x k2 agent isolation layout status --json
    if [ "$(jfield "$RX_OUT" placing)" != true ]; then
        k2tty k2 agent isolation layout on
        k2x k2 agent isolation layout status --json
        [ "$(jfield "$RX_OUT" placing)" = true ] || need "agent scopes aren't placing after layout on: $(printf '%s' "$RX_OUT" | tail -1)"
    fi
    pass "agent scopes are on"
    for x in a b; do
        if [ "$x" = a ]; then ws="$WS_A"; else ws="$WS_B"; fi
        if ! k2x hired "$ws"; then
            k2x hire "$ws" "kpsoak-$x" || need "hiring kpsoak-$x failed: $(last)"
            k2tty k2 agent isolation "kpsoak-$x" fence || k2tty k2 agent isolation "$ws" fence \
                || need "fencing kpsoak-$x failed: $(last)"
        fi
    done
    pass "kpsoak-a and kpsoak-b are hired and fenced ($WS_A, $WS_B)"

    log ""
    log "== setup: tools, the CLIs, the stand-in"
    rootx apt-ensure || need "the workload's commands aren't there and apt couldn't install them: $(last)"
    log "  $(last)"
    k2x npm-ensure
    local npm_rc=$RX_RC npm_out="$RX_OUT"
    log "$(printf '%s\n' "$npm_out" | grep -E '^(installed|present|npm install)' | sed 's/^/  /')"
    if printf '%s' "$npm_out" | grep -q '^installed claude'; then rootx note "claude_by_run=1"; fi
    if printf '%s' "$npm_out" | grep -q '^installed codex'; then rootx note "codex_by_run=1"; fi
    if [ "$npm_rc" = 0 ]; then pass "Claude Code and Codex for $BOXUSER under ~/.npm-global: $(printf '%s' "$npm_out" | grep -E '^(installed|present)' | tr '\n' ';')"
    else fail "Claude Code or Codex couldn't be installed (their steps will fail each round): $(printf '%s' "$npm_out" | grep 'npm install' | tr '\n' ' ')"; fi
    rootx datadir "$HOURS" "$ROUND_MIN" "$STUB_PORT" "${SESSION_CMD:--}" || need "the data folder couldn't be made"
    for ws in "$WS_A" "$WS_B"; do k2x prep "$ws" || need "preparing $ws failed: $(last)"; done
    rootx stub-start || need "the API stand-in didn't start: $(last)"
    pass "the API stand-in answers on 127.0.0.1:$STUB_PORT (the repo's stub_messages.py with the soak's three-turn plan)"

    log ""
    log "== setup: the kernel checks came on by default"
    local end ok=0
    end=$(( $(date +%s) + DEFAULT_WAIT ))
    while [ "$(date +%s)" -lt "$end" ]; do
        kstatus 1-default
        if [ "$(kj setting)" = on ] && [ "$(kj onByDefault)" = true ] && [ "$(kj status.loaded)" = true ]; then ok=1; break; fi
        sleep 10
    done
    if [ "$ok" = 1 ]; then
        pass "on by default with no owner step: setting=on onByDefault=true loaded=true ownerOff=$(kj status.ownerOff); row: $(kj row.message)"
    else
        need "the checks didn't come on by default within $DEFAULT_WAIT s: setting=$(kj setting) onByDefault=$(kj onByDefault) loaded=$(kj status.loaded) reason=$(kj status.reason) helper=$(kj helper); row: $(kj row.message)"
    fi
    case "$(kj row.message)" in *"on by default"*) pass "the row says on by default" ;; *) fail "the row doesn't say on by default: $(kj row.message)" ;; esac
    rootx journal-since "$t0"
    printf '%s\n' "$RX_OUT" > "$OUT/setup-journal.txt"
    if printf '%s' "$RX_OUT" | grep -q 'kernel checks: on by default'; then pass "the daemon logged the default's line: $(printf '%s' "$RX_OUT" | grep 'on by default' | head -1)"
    else fail "no 'kernel checks: on by default' line in the daemon's log since the head was installed (setup-journal.txt)"; fi
    if grep -Eq '^\$ ssh .*agent isolation kernel on( |$)' "$LOG"; then fail "this run called 'kernel on' (it must not)"; else pass "no 'k2 agent isolation kernel on' was run"; fi

    log ""
    log "== setup: a long session per agent (round 0)"
    for x in a b; do
        k2x long-check "$x"
        printf '%s\n' "$RX_OUT" | grep -E 'step=' > "$tmp/long-$x.txt"
        if [ "$RX_RC" = 0 ] && grep -q 'step=id rc=0 class=ok' "$tmp/long-$x.txt" && ! grep -q 'class=fail' "$tmp/long-$x.txt"; then
            pass "kpsoak-$x's long session runs fenced: $(grep 'step=id' "$tmp/long-$x.txt" | sed 's/.*class=ok //' | cut -c1-200)"
        else
            need "kpsoak-$x's long session: $(printf '%s' "$RX_OUT" | grep -E 'class=fail|no answer|no session' | head -3 | tr '\n' ' ')"
        fi
    done
    end=$(( $(date +%s) + 60 ))
    while :; do
        kstatus 2-enrolled
        n="$(kj status.enrolled)"
        if [ "$n" -ge 2 ] 2>/dev/null && [ "$(kj status.sessionChecksPassed)" -ge 2 ] 2>/dev/null; then break; fi
        [ "$(date +%s)" -lt "$end" ] || break
        sleep 5
    done
    if [ "$n" -ge 2 ] 2>/dev/null && [ "$(kj status.sessionChecksPassed)" -ge 2 ] 2>/dev/null; then
        pass "enrolled $n, sessionChecksPassed $(kj status.sessionChecksPassed), disagreements $(kj status.disagreements), recursionMisses $(kj status.recursionMisses)"
    else
        need "the long sessions aren't enrolled: enrolled=$n sessionChecksPassed=$(kj status.sessionChecksPassed); row: $(kj row.message)"
    fi

    log ""
    log "== setup: one round in the foreground"
    rootx sample >/dev/null
    k2x round
    rx "sudo -n cat $DATA/rounds.log"
    printf '%s\n' "$RX_OUT" > "$OUT/round-1.txt"
    local fails
    fails="$(grep ' round=1 ' "$OUT/round-1.txt" | grep -c 'class=fail')"
    log "$(grep ' round=1 ' "$OUT/round-1.txt" | sed 's/^/  /')"
    if [ "$fails" = 0 ] && grep -q ' round=1 kind=full .*step=done' "$OUT/round-1.txt"; then
        pass "round 1: every step ok for both agents (round-1.txt)"
    else
        warn "round 1: $fails failed step(s), listed below and in round-1.txt (the soak still starts; every round records its own; fix and rerun with --resume if a step can't work at all)"
        log "$(grep ' round=1 ' "$OUT/round-1.txt" | grep 'class=fail' | sed 's/^/    /')"
    fi
}

start_units() {
    log ""
    log "== the workload: $HOURS h, a round every $ROUND_MIN min, a restart every 2 h, a sample every 5 min"
    rootx units-start || die "the soak's timers didn't start: $(last)"
    log "$(printf '%s\n' "$RX_OUT" | sed 's/^/  /')"
    log "  the box runs it by itself; this Mac can go."
    log "  morning:  $0 $HOST --sample-only"
    log "  then:     $0 $HOST --cleanup"
}

# ── sample-only: fetch and summarise ────────────────────────────────────

summarise() { # summarise <data dir>: the morning summary
    python3 -I - "$1" <<'PY'
import collections, datetime, glob, json, os, re, sys

d = sys.argv[1]


def lines(name):
    p = os.path.join(d, name)
    if not os.path.exists(p):
        return []
    with open(p, errors="replace") as f:
        return [l.rstrip("\n") for l in f]


def epoch(t):
    if t is None:
        return None
    if isinstance(t, (int, float)):
        return float(t)
    t = str(t).strip()
    try:
        return datetime.datetime.fromisoformat(t.replace("Z", "+00:00")).timestamp()
    except ValueError:
        return None


def iso(e):
    return datetime.datetime.fromtimestamp(e, datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ") if e else "?"


KV = re.compile(r"(\w[\w-]*)=(\S*)")
out = []
say = out.append

# rounds
rounds = []
for l in lines("rounds.log"):
    parts = l.split(" ", 1)
    kv = dict(KV.findall(l.split(" class=")[0])) if " class=" in l else dict(KV.findall(l))
    m = re.search(r" class=(\w+) ?(.*)$", l)
    if not m:
        continue
    rounds.append({"t": parts[0], "e": epoch(parts[0]), "agent": kv.get("agent", "?"), "round": kv.get("round", "?"),
                   "kind": kv.get("kind", "?"), "step": kv.get("step", "?"), "rc": kv.get("rc", "?"), "class": m.group(1), "msg": m.group(2)})

say("== rounds per agent")
for a in sorted({r["agent"] for r in rounds}):
    done = sorted({int(r["round"]) for r in rounds if r["agent"] == a and r["kind"] == "full" and r["step"] == "done" and r["round"].isdigit()})
    late = sorted({r["round"] for r in rounds if r["agent"] == a and r["step"] == "full-done" and r["class"] == "fail"})
    longs = [r for r in rounds if r["agent"] == a and r["step"] == "long-session"]
    lf = [r for r in longs if r["class"] == "fail"]
    say("  agent %s: %d round(s) done (%s), %d without an end (%s); long session: %d look(s), %d new" % (
        a, len(done), (",".join(map(str, done)) if len(done) < 30 else "%d..%d" % (done[0], done[-1])) if done else "-",
        len(late), ",".join(late) or "-", len(longs), len(lf)))

say("")
say("== failures per step")
tot = collections.Counter((r["kind"], r["step"]) for r in rounds)
bad = collections.defaultdict(list)
for r in rounds:
    if r["class"] == "fail":
        bad[(r["kind"], r["step"])].append(r)
if not bad:
    say("  none")
for k in sorted(bad, key=lambda k: -len(bad[k])):
    rs = bad[k]
    say("  %-22s %d of %d failed; first %s, last %s" % ("%s/%s" % k, len(rs), tot[k], rs[0]["t"], rs[-1]["t"]))
    seen = collections.Counter(re.sub(r"\d+", "N", r["msg"])[:160] for r in rs)
    for msg, c in seen.most_common(3):
        say("      x%d %s" % (c, msg))

say("")
say("== info lines (recorded, never counted)")
info = collections.defaultdict(collections.Counter)
for r in rounds:
    if r["class"] == "info" and r["step"] != "done":
        info[r["step"]][r["msg"][:200]] += 1
if not info:
    say("  none")
for s in sorted(info):
    for msg, c in info[s].most_common(3):
        say("  %s x%d: %s" % (s, c, msg))

# sessions: who was live when
sess = []
open_ = {}
for l in lines("sessions.log"):
    p = l.split()
    if len(p) < 3:
        continue
    kv = dict(KV.findall(l))
    e = float(p[1]) if p[1].replace(".", "").isdigit() else epoch(p[0])
    key = (kv.get("agent"), kv.get("kind"), kv.get("name"))
    if kv.get("event") == "start":
        open_[key] = {"agent": kv.get("agent"), "kind": kv.get("kind"), "name": kv.get("name"), "sid": kv.get("sid"), "start": e, "end": None}
        sess.append(open_[key])
    elif kv.get("event") == "end" and key in open_:
        open_[key]["end"] = e
        del open_[key]


def live(agent, a, b=None):
    b = a if b is None else b
    return [s for s in sess if (agent is None or s["agent"] == agent) and s["start"] is not None and s["start"] <= b and (s["end"] is None or s["end"] >= a)]


def names(ss):
    return ", ".join("%s %s (%s)" % (s["kind"], s["name"], (s["sid"] or "?")[:8]) for s in ss) or "none recorded"


# workspace id -> agent, from the id step's cgroup
ws_agent = {}
for r in rounds:
    if r["step"] == "id":
        m = re.search(r"k2-agent-([^:/ ]+):", r["msg"])
        if m:
            ws_agent[m.group(1)] = r["agent"]

# status samples
samples = []
for l in lines("status.jsonl"):
    try:
        v = json.loads(l)
    except ValueError:
        continue
    k = v.get("kernel") or {}
    st = k.get("status") or {}
    samples.append({"t": v.get("t"), "e": v.get("e"), "k": k, "st": st})

say("")
say("== kernel status (%d samples)" % len(samples))
if samples:
    f, z = samples[0], samples[-1]
    say("  first %s: setting=%s onByDefault=%s loaded=%s row=%s" % (f["t"], f["k"].get("setting"), f["k"].get("onByDefault"), f["st"].get("loaded"), (f["k"].get("row") or {}).get("state")))
    say("  last  %s: setting=%s onByDefault=%s loaded=%s row=%s: %s" % (z["t"], z["k"].get("setting"), z["k"].get("onByDefault"), z["st"].get("loaded"), (z["k"].get("row") or {}).get("state"), (z["k"].get("row") or {}).get("message")))
    nostatus = [s for s in samples if not s["st"]]
    if nostatus:
        say("  %d sample(s) without a helper status (first %s)" % (len(nostatus), nostatus[0]["t"]))

say("")
say("== unloads (loaded true -> not loaded), with reasons")
prev = None
n_unload = 0
for s in samples:
    if not s["st"]:
        continue
    if prev is not None and prev["st"].get("loaded") is True and s["st"].get("loaded") is not True:
        n_unload += 1
        say("  between %s and %s: reason=%s at=%s row: %s" % (prev["t"], s["t"], s["st"].get("reason"), iso(s["st"].get("at")), (s["k"].get("row") or {}).get("message")))
        say("      sessions live then: %s" % names(live(None, prev["e"], s["e"])))
    if prev is not None and prev["st"].get("loaded") is not True and s["st"].get("loaded") is True:
        say("  loaded again between %s and %s" % (prev["t"], s["t"]))
    prev = s
for l in lines("kjournal.log"):
    if re.search(r"unload|WARN", l):
        n_unload += 1
        say("  daemon log: %s" % l[:300])
if n_unload == 0:
    say("  none")

say("")
say("== counters (every increase, with its window and the sessions live in it)")
COUNTERS = ["disagreements", "recursionMisses", "inbound", "pastEnd", "unknownCopies", "outsideCopies"]
for c in COUNTERS:
    vals = [(s, s["st"].get(c)) for s in samples if s["st"] and isinstance(s["st"].get(c), int)]
    if not vals:
        say("  %s: no values" % c)
        continue
    say("  %s: first %s, last %s, max %s" % (c, vals[0][1], vals[-1][1], max(v for _, v in vals)))
    for (a, va), (b, vb) in zip(vals, vals[1:]):
        if vb > va:
            say("    +%d between %s and %s; sessions: %s" % (vb - va, a["t"], b["t"], names(live(None, a["e"], b["e"]))))
        elif vb < va:
            say("    reset %d -> %d between %s and %s (a load counts from 0)" % (va, vb, a["t"], b["t"]))

say("")
say("== enrolled and sessionChecksPassed")
for c in ["enrolled", "sessionChecksPassed"]:
    vals = [s["st"].get(c) for s in samples if s["st"] and isinstance(s["st"].get(c), int)]
    if vals:
        say("  %s: first %d, min %d, max %d, last %d" % (c, vals[0], min(vals), max(vals), vals[-1]))

say("")
say("== map sizes and live agent scopes (sessions listed)")
maps = collections.defaultdict(list)
for l in lines("maps.log"):
    kv = dict(KV.findall(l))
    if "map" in kv and kv.get("entries", "-").isdigit():
        maps[kv["map"] + " (max " + kv.get("max", "?") + ")"].append(int(kv["entries"]))
    elif "scopes" in kv and kv["scopes"].isdigit():
        maps["live agent scopes"].append(int(kv["scopes"]))
if not maps:
    say("  no map samples (no pins, or bpftool missing)")
for k in sorted(maps):
    v = maps[k]
    third = max(1, len(v) // 3)
    say("  %-40s first %d, min %d, max %d, last %d; mean of the first third %.1f, of the last third %.1f" % (
        k, v[0], min(v), max(v), v[-1], sum(v[:third]) / third, sum(v[-third:]) / third))

say("")
say("== restarts")
rs = [l for l in lines("restarts.log") if " restart " in l]
say("  %d done" % len(rs))
for l in rs:
    say("  " + l)
gone = [r for r in rounds if r["step"] == "long-session" and r["class"] == "fail"]
say("  long sessions that didn't last a restart: %d" % len(gone))
for r in gone:
    say("    %s agent %s round %s: %s" % (r["t"], r["agent"], r["round"], r["msg"]))

say("")
say("== refused decisions (socket block logs), every line")
nref = 0
for p in sorted(glob.glob(os.path.join(d, "sockblock", "*.sockblock.log*"))):
    base = os.path.basename(p)
    ws = base.split(".sockblock.log")[0]
    agent = ws_agent.get(ws)
    with open(p, errors="replace") as f:
        for l in f:
            try:
                v = json.loads(l)
            except ValueError:
                continue
            if v.get("verdict") != "refuse":
                continue
            nref += 1
            e = epoch(v.get("t"))
            say("  %s ws=%s (agent %s) pid=%s %s %s path=%s applied=%s reason=%s" % (
                v.get("t"), ws, agent or "?", v.get("pid"), v.get("call"), v.get("family"), v.get("path"), v.get("applied"), v.get("reason")))
            say("      session: %s" % names(live(agent, e) if e else []))
if nref == 0:
    say("  none")

say("")
say("== the helper's audit (agents badge)")
verbs = collections.Counter()
odd = []
for l in lines("audit.log"):
    m = re.search(r"\{.*\}", l)
    if not m:
        continue
    try:
        v = json.loads(m.group(0))
    except ValueError:
        continue
    verbs[(v.get("verb"), v.get("result"))] += 1
    if v.get("result") != "ok":
        odd.append(l)
for (vb, res), c in sorted(verbs.items(), key=lambda x: (str(x[0][0]), str(x[0][1]))):
    say("  %-28s %-18s %d" % (vb, res, c))
say("  not ok: %d" % len(odd))
for l in odd[:200]:
    say("    " + l[:300])

say("")
say("== the daemon's kernel checks lines: %d (kjournal.log)" % len(lines("kjournal.log")))
for l in lines("kjournal.log")[-15:]:
    say("  " + l[:300])
ev = lines("events.log")
if ev:
    say("")
    say("== events (last 10 of %d)" % len(ev))
    for l in ev[-10:]:
        say("  " + l)
print("\n".join(out))
PY
}

fetch_and_summarise() { # 1 when the data couldn't be fetched (the caller decides)
    log ""
    log "== sample-only: a sample now, then the box's files"
    rx "test -x $RUN/boxroot.sh && sudo -n test -d $DATA" || { log "  no soak data on the box ($DATA)"; return 1; }
    rootx sample || log "  the sample now failed (the files so far are still fetched): $(last)"
    rootx units; printf '%s\n' "$RX_OUT" > "$OUT/units.txt"
    rootx fetch-pack || { log "  packing the data failed: $(last)"; return 1; }
    local dd="$OUT/data-$STAMP"
    mkdir -p "$dd"
    printf '\n$ scp %s:%s/fetch.tgz\n' "$HOST" "$RUN" >> "$LOG"
    scp -q "${SSH_OPTS[@]}" "$HOST:$RUN/fetch.tgz" "$tmp/fetch.tgz" >> "$LOG" 2>&1 || { log "  fetching the data failed"; return 1; }
    tar -xzf "$tmp/fetch.tgz" -C "$dd" --strip-components=1 || { log "  unpacking the data failed"; return 1; }
    summarise "$dd" > "$OUT/summary.txt" || { log "  the summary failed (the files are in $dd)"; return 1; }
    tee -a "$LOG" < "$OUT/summary.txt"
    log ""
    log "  files: $dd; summary: $OUT/summary.txt"
}

# ── cleanup ─────────────────────────────────────────────────────────────

CLEAN_FAIL=0

cleanup() {
    log ""
    log "== cleanup: stop the workload"
    rx "sudo -n test -d $BACKUP" || die "no backup at $BACKUP on the box: nothing to put back"
    # Inline first: the units run the box files, which the upload replaces.
    rx "for u in k2-kpsoak-round k2-kpsoak-sample k2-kpsoak-restart k2-kpsoak-stop; do sudo -n systemctl stop \$u.timer 2>/dev/null; done; \
for _ in \$(seq 1 120); do systemctl is-active --quiet k2-kpsoak-round.service k2-kpsoak-restart.service || break; sleep 5; done; \
systemctl list-units --all --plain --no-legend 'k2-kpsoak-*'"
    upload_box_files
    if rx "sudo -n test -d $DATA"; then
        fetch_and_summarise || log "  the data wasn't fetched: the cleanup goes on"
    fi
    rootx units-stop
    log ""
    log "== cleanup: sessions, the checks, the agents, the layout"
    k2x close-all
    rootx notes
    local notes="$RX_OUT" stamp ws_ids x cmp_rc
    ORIG_LAYOUT="$(printf '%s' "$notes" | sed -n 's/^layout=//p' | head -1)"
    k2tty k2 agent isolation kernel off
    log "  kernel off: exit $RX_RC: $(printf '%s' "$RX_OUT" | grep -v '^$' | tail -2 | tr '\n' ' ')"
    rootx pins-absent || { log "  /sys/fs/bpf/k2 is still there after off"; CLEAN_FAIL=1; }
    rx "sudo -n cat $DATA/rounds.log 2>/dev/null | grep -o 'k2-agent-[^:/ ]*:' | sort -u | sed 's/^k2-agent-//; s/:\$//'"
    ws_ids="$(printf '%s' "$RX_OUT" | tr '\n' ' ')"
    stamp="$(date -u +%Y%m%dT%H%M%SZ)"
    # By the folder: a handle an earlier run retired is never reused, so a
    # later hire of kpsoak-a gets another handle and the name misses it.
    for x in a b; do
        k2x k2 agent retire "$BOXHOME/kpsoak-ws-$x" --archive-to "/tmp/k2-kpsoak-retired-$stamp" --force
    done
    k2x k2 agent list
    if printf '%s' "$RX_OUT" | grep -Eq 'kpsoak-ws-[ab]([[:space:]]|$)'; then
        log "  a soak agent is still registered: $(printf '%s' "$RX_OUT" | grep -E 'kpsoak-ws-[ab]([[:space:]]|$)' | tr '\n' ' ')"
        CLEAN_FAIL=1
    fi
    # shellcheck disable=SC2086 # one word per workspace id
    [ -n "${ws_ids// /}" ] && rootx stop-scopes $ws_ids
    if [ "$ORIG_LAYOUT" != on ]; then
        k2tty k2 agent isolation layout off || { log "  agent scopes didn't go back off (exit $RX_RC): $(printf '%s' "$RX_OUT" | head -1 | cut -c1-200)"; CLEAN_FAIL=1; }
    fi
    log ""
    log "== cleanup: files, CLIs, packages, binaries"
    local rm_clis=()
    printf '%s' "$notes" | grep -qx 'claude_by_run=1' && rm_clis+=(claude)
    printf '%s' "$notes" | grep -qx 'codex_by_run=1' && rm_clis+=(codex)
    [ "${#rm_clis[@]}" -gt 0 ] && k2x npm-remove "${rm_clis[@]}"
    rootx cleanup-files || CLEAN_FAIL=1
    rootx rmws "$WS_A" "$WS_B"
    rootx apt-remove || { log "  apt remove failed: $(last)"; CLEAN_FAIL=1; }
    daemon_instance
    if rootx restore; then
        wait_ready "$INST" || { log "  the restored daemon wasn't ready within $READY_WAIT s"; CLEAN_FAIL=1; }
    else
        CLEAN_FAIL=1
    fi
    rootx compare
    cmp_rc=$RX_RC
    printf '%s\n' "$RX_OUT" > "$OUT/compare.txt"
    log "$(printf '%s' "$RX_OUT" | grep -E '^(MATCH|DIFFER)|^  [-+]' | sed 's/^/  /')"
    if [ "$cmp_rc" = 0 ] && [ "$CLEAN_FAIL" = 0 ]; then
        rootx drop-backup
        log "  every recorded file and the mount table match: the backup is removed"
    else
        CLEAN_FAIL=1
        log "  something differs: the backup stays at $BACKUP on the box (compare.txt)"
    fi
    # Independent of the file compare: nothing of the run may be left by name.
    # shellcheck disable=SC2086 # one word per workspace id
    rootx leftovers kpsoak $ws_ids
    printf '%s\n' "$RX_OUT" > "$OUT/leftovers.txt"
    log "$(printf '%s' "$RX_OUT" | grep -E '^(LEFTOVER|no leftovers|[0-9]+ leftover)' | sed 's/^/  /')"
    [ "$RX_RC" = 0 ] || { log "  something of the soak is still on the box (leftovers.txt)"; CLEAN_FAIL=1; }
    rootx facts && printf '%s\n' "$RX_OUT" > "$OUT/facts-after.txt"
    rx "sudo -n rm -rf $RUN"
}

# ── main ────────────────────────────────────────────────────────────────

on_exit() {
    local rc=$?
    trap - EXIT INT TERM
    rm -rf "$tmp"
    if [ -s "$SETUP_TXT" ]; then
        log ""
        log "== setup checks"
        sed 's/^/  /' "$SETUP_TXT" | tee -a "$LOG"
    fi
    [ "$CLEAN_FAIL" = 1 ] && log "  the cleanup didn't put everything back (compare.txt)"
    log "  artifacts in $OUT"
    if [ "$rc" = 0 ] && { [ "$ANY_FAIL" = 1 ] || [ "$CLEAN_FAIL" = 1 ]; }; then rc=1; fi
    exit "$rc"
}

if [ -n "$ART" ]; then
    ART="$(cd "$ART" && pwd)" || exit 2
    [ -f "$ART/COMMIT" ] && COMMIT="$(head -1 "$ART/COMMIT" | tr -d '[:space:]')"
    [ -n "$COMMIT" ] || COMMIT=unknown
fi
{
    if [ "$SAMPLE_ONLY" = 1 ]; then echo "mode: sample-only"
    elif [ "$CLEANUP_ONLY" = 1 ]; then echo "mode: cleanup"
    else echo "mode: setup$([ "$SETUP_ONLY" = 1 ] && echo ' only') · commit $COMMIT · $HOURS h · a round every $ROUND_MIN min"; fi
    echo "box: $HOST · run $STAMP UTC · art: ${ART:-none}"
} | tee -a "$LOG"

trap on_exit EXIT
trap 'exit 130' INT TERM

if [ "$SAMPLE_ONLY" = 1 ]; then
    fetch_and_summarise || die "the soak's data couldn't be fetched (soak.log)"
    exit 0
fi
if [ "$CLEANUP_ONLY" = 1 ]; then
    cleanup
    exit 0
fi
setup
[ "$SETUP_ONLY" = 1 ] || start_units
exit 0
