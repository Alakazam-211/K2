#!/usr/bin/env bash
# agent-kernel-checks-box.sh — the Agent Isolation kernel checks' box checks
# (experimental, off by default; root helper protocol 23,
# k2_root_proto::agent_badge) as ONE captured run on the isolation test box,
# with the head build installed: every step's command and output in a log,
# and one "box check N: PASS|FAIL <line>" per check (PRD kernel checks v2,
# section 8, box checks 1-8).
#
#   scripts/test/agent-kernel-checks-box.sh <ssh-host> --art DIR [--out DIR]
#       [--only N[,N...]] [--keep] [--resume] [--gate-job ID [--gate-commit REV]] [--gate-host USER@HOST]
#   scripts/test/agent-kernel-checks-box.sh <ssh-host> --build REV [--out DIR] [...]
#   scripts/test/agent-kernel-checks-box.sh <ssh-host> --cleanup
#
# --art DIR   the head build's box binaries (Linux x86_64, glibc of the box):
#             k2-daemon, k2 (cli/k2), k2-ptyd, k2-root-helper (protocol 23)
#             and k2-root-helper-bad-pin (the same helper built with the
#             test-only feature badge-test-bad-pin: its object pins never
#             match). The build writes COMMIT (the commit it built); the
#             first line of box.log names it.
# --build REV builds DIR on K2 Compute at REV (never on this Mac) and uses it:
#               k2 compute run --sha <c> --distro ubuntu@24.04 --needs cmake@3 \
#                 --cpus 8 --mem 28G --stall-timeout off --artifact 'box-bins/*' \
#                 -- bash scripts/test/agent-kernel-checks-box.sh --build-job
#             (--build-job, inside the job: cargo build -p k2-daemon --bin
#             k2-daemon; -p k2-ptyd --bin k2-ptyd; -p k2-root-helper; again
#             with --features badge-test-bad-pin, kept as
#             k2-root-helper-bad-pin; cp cli/k2; git rev-parse HEAD > COMMIT.)
# --out DIR   default ./kernel-checks-box-<UTC stamp>: box.log (everything),
#             checks.txt (the PASS/FAIL lines), probes.txt (each in-session
#             result line, verbatim), status/ (kernel status JSON per step),
#             bpftool/ (listings), facts-*.txt, gate-*.log.
# --only      run only these checks (step 0 and the final step always run;
#             each check sets up what it needs itself).
# --keep      leave the box as the run left it (no final step); put it back
#             later with --cleanup.
# --resume    step 0 finds the backup of an unfinished run: keep it (it holds
#             the box's own binaries) instead of refusing.
# --gate-job  a finished build job of scripts/agent-isolation-kernel-gate.sh
#             at the art's commit: check 7 runs the named gate twice from
#             this Mac (pack off, pack on). Without it, check 7 prints the
#             commands.
# --gate-commit the commit the gate job built, when it isn't the art's (a
#             gate fix after the art was built); default the art's COMMIT.
# --cleanup   only the final step (the backup must be on the box).
#
# The box: Linux with the K2 server installed as a system unit
# (k2-daemon.service, user k2, binaries in ~k2/.local/bin, the root helper
# at /usr/local/libexec/k2-root-helper, its registration
# /etc/k2-root-helper/daemon.toml), agent slices set up, bpftool for the
# running kernel (linux-tools), python3. The ssh user needs passwordless
# sudo. Isolation tests only: no customer data on it.
#
# Step 0 records the box, backs up its binaries and daemon.toml (and the
# sha256 of those and of ~k2/.k2/settings.json) to
# /var/tmp/k2-kpack-box-backup (refused while that exists from an
# unfinished run, unless --resume), refuses while /sys/fs/bpf/k2 exists,
# and installs the head binaries. The final step (on every exit, unless
# --keep) turns the checks off, retires the test agents, puts the layout
# back, removes the drop-in, the marker and the helper's record, puts the
# backed-up binaries back, restarts, and prints MATCH or DIFFER per
# recorded file; the backup goes only when every file matches.
#
# The person check (kernel on/off, layout on, fence) runs over `ssh -tt`
# with stdin from /dev/null: a real terminal outside K2 (the box has no
# owner login, so it confirms from that terminal).
#
# env: K2_KPACK_SSH_OPTS  extra ssh/scp options, split on spaces
#      K2_KPACK_USER      the K2 user on the box (default k2)
#      K2_KPACK_FILE_WAIT seconds to wait for an in-session result (25)
#      K2_KPACK_READY_WAIT seconds to wait for the daemon (180)
#      K2_KPACK_TICK_WAIT seconds for one tick after the marker goes (70)
#      K2_KPACK_HELPER_WAIT seconds for the daemon to see a helper swap (60)
#      K2_KPACK_SESSION_CMD the test sessions' program (default /bin/bash:
#                         the probes need a shell that reads lines; the
#                         daemon's own default starts the agent's harness)
#
# Exit status: 0 only when every check run PASSed and the final step put
# every recorded file back. A part skipped by design counts as passed only
# when the line names the row that covers it elsewhere.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
OUT_REL="box-bins"

build_job() {
    cd "$ROOT" || exit 1
    export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
    local T="${CARGO_TARGET_DIR:-target}"
    grep -Eq '^badge-test-bad-pin *=' crates/k2-root-helper/Cargo.toml \
        || { echo "FATAL: k2-root-helper has no badge-test-bad-pin feature at this commit" >&2; exit 1; }
    rm -rf "$OUT_REL" && mkdir -p "$OUT_REL" || exit 1
    cargo build --locked -p k2-daemon --bin k2-daemon || exit 1
    cargo build --locked -p k2-ptyd --bin k2-ptyd || exit 1
    cargo build --locked -p k2-root-helper --bin k2-root-helper || exit 1
    cp "$T/debug/k2-daemon" "$T/debug/k2-ptyd" "$T/debug/k2-root-helper" "$OUT_REL/" || exit 1
    cargo build --locked -p k2-root-helper --bin k2-root-helper --features badge-test-bad-pin || exit 1
    cp "$T/debug/k2-root-helper" "$OUT_REL/k2-root-helper-bad-pin" || exit 1
    cp cli/k2 "$OUT_REL/k2" || exit 1
    if command -v strip >/dev/null; then
        strip --strip-debug "$OUT_REL/k2-daemon" "$OUT_REL/k2-ptyd" "$OUT_REL/k2-root-helper" "$OUT_REL/k2-root-helper-bad-pin" || exit 1
    fi
    (git rev-parse HEAD 2>/dev/null || echo unknown) > "$OUT_REL/COMMIT"
    (cd "$OUT_REL" && sha256sum k2-daemon k2-ptyd k2-root-helper k2-root-helper-bad-pin k2 COMMIT) || exit 1
    echo "box-bins: built"
}

if [ "${1:-}" = "--build-job" ]; then
    build_job
    exit $?
fi

usage() {
    sed -n '2,12p' "$0" | sed 's/^# \{0,1\}//' >&2
    exit 2
}

HOST="${1:-}"
case "$HOST" in ''|-*) usage ;; esac
shift
ART=""
BUILD_REV=""
OUT=""
ONLY=""
KEEP=0
RESUME=0
CLEANUP_ONLY=0
GATE_JOB=""
GATE_HOST=""
GATE_COMMIT=""
while [ $# -gt 0 ]; do
    case "$1" in
        --art) ART="${2:?--art DIR}"; shift 2 ;;
        --build) BUILD_REV="${2:?--build REV}"; shift 2 ;;
        --out) OUT="${2:?--out DIR}"; shift 2 ;;
        --only) ONLY="${2:?--only N[,N...]}"; shift 2 ;;
        --keep) KEEP=1; shift ;;
        --resume) RESUME=1; shift ;;
        --cleanup) CLEANUP_ONLY=1; shift ;;
        --gate-job) GATE_JOB="${2:?--gate-job ID}"; shift 2 ;;
        --gate-host) GATE_HOST="${2:?--gate-host USER@HOST}"; shift 2 ;;
        --gate-commit) GATE_COMMIT="${2:?--gate-commit REV}"; shift 2 ;;
        *) echo "unknown argument: $1" >&2; usage ;;
    esac
done
if [ -n "$ONLY" ] && ! printf '%s' "$ONLY" | grep -Eq '^[1-8](,[1-8])*$'; then
    echo "--only takes check numbers 1-8, comma separated" >&2
    exit 2
fi
if [ "$CLEANUP_ONLY" = 0 ] && [ -z "$ART" ] && [ -z "$BUILD_REV" ]; then
    echo "one of --art DIR or --build REV is needed" >&2
    usage
fi

FILE_WAIT="${K2_KPACK_FILE_WAIT:-25}"
READY_WAIT="${K2_KPACK_READY_WAIT:-180}"
TICK_WAIT="${K2_KPACK_TICK_WAIT:-70}"
HELPER_WAIT="${K2_KPACK_HELPER_WAIT:-60}"
BOXUSER="${K2_KPACK_USER:-k2}"
SESSION_CMD="${K2_KPACK_SESSION_CMD:-/bin/bash}"

# Box paths (the PRD's names: k2_root_proto::agent_badge MARKER, STATE_FILE, PIN_DIR).
RUN=/var/tmp/k2-kpack-box-run
BACKUP=/var/tmp/k2-kpack-box-backup
BOXHOME="/home/$BOXUSER"
WS_A="$BOXHOME/kpack-ws-a"
WS_B="$BOXHOME/kpack-ws-b"
HELPER_PATH=/usr/local/libexec/k2-root-helper
PROGS="k2b_pty_new k2b_pty_kill k2b_dev k2b_unix_conn k2b_unix_send"
C1_PROG="k2_agent_ttys"
SCOPE_PFX="/k2agents.slice/k2agents-fenced.slice/k2-agent-"

STAMP="$(date -u +%Y%m%dT%H%M%SZ)"
[ -n "$OUT" ] || OUT="./kernel-checks-box-$STAMP"
mkdir -p "$OUT/status" "$OUT/bpftool" || exit 1
OUT="$(cd "$OUT" && pwd)"
LOG="$OUT/box.log"
CHECKS="$OUT/checks.txt"
PROBES="$OUT/probes.txt"
: > "$CHECKS"
: > "$PROBES"

tmp="$(mktemp -d "${TMPDIR:-/tmp}/k2-kpack-box.XXXXXX")" || exit 1

read -r -a SSH_OPTS <<< "${K2_KPACK_SSH_OPTS:-}"
SSH_OPTS+=(-o BatchMode=yes -o ServerAliveInterval=30)

sha256_local() { if command -v sha256sum >/dev/null; then sha256sum "$1" | cut -d' ' -f1; else shasum -a 256 "$1" | cut -d' ' -f1; fi; }

log() { printf '%s\n' "$*" | tee -a "$LOG"; }
logq() { printf '%s\n' "$*" >> "$LOG"; }

# ── the one ssh wrapper ─────────────────────────────────────────────────

RX_OUT=""
RX_RC=0
SSH_DOWN=0
FATAL=0
IN_CLEANUP=0

q() { local out="" a; for a in "$@"; do out="$out $(printf '%q' "$a")"; done; printf '%s' "${out# }"; }

# rx <remote command>: run it on the box; the command, its output and its
# exit code go to box.log; the output stays in RX_OUT.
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

ssh_seen() {
    if [ "$1" = 255 ]; then
        SSH_DOWN=$((SSH_DOWN + 1))
        if [ "$SSH_DOWN" -ge 3 ] && [ "$IN_CLEANUP" = 0 ]; then
            die "the box can't be reached over ssh (3 failures in a row)"
        fi
    else
        SSH_DOWN=0
    fi
}

K2X="sudo -n -u $BOXUSER -H bash $RUN/boxk2.sh"
k2x() { rx "$K2X $(q "$@")"; }
k2tty() { rtty "$K2X $(q "$@")"; }
rootx() { rx "sudo -n bash $RUN/boxroot.sh $(q "$@")"; }

# ── JSON (python3 on this Mac) ──────────────────────────────────────────

# jfield <text> <dotted.path>: the value at the path in the last JSON line
# of <text> (true/false/null, numbers, strings bare); exit 1 when missing.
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

jline() { # the last JSON line of <text>
    printf '%s\n' "$1" | python3 -c '
import json, sys
last = ""
for line in sys.stdin:
    line = line.strip()
    if line.startswith("{"):
        try:
            json.loads(line)
            last = line
        except ValueError:
            pass
print(last)'
}

# ── checks ──────────────────────────────────────────────────────────────

C_N=""
C_OPEN=0
C_FAIL=0
C_NOTES=()
C_COVER=()
ANY_FAIL=0
RAN=()

want() { [ -z "$ONLY" ] || printf ',%s,' "$ONLY" | grep -q ",$1,"; }

check_begin() {
    C_N="$1"; C_OPEN=1; C_FAIL=0; C_NOTES=(); C_COVER=(); PSEQ=0
    RAN+=("$1")
    log ""
    log "== box check $1: $2"
}
ok() { log "  ok: $*"; }
bad() { log "  NOT OK: $*"; C_FAIL=1; C_NOTES+=("$*"); }
note() { log "  note: $*"; }
covered() { log "  covered elsewhere: $*"; C_COVER+=("$*"); }
incomplete() { log "  incomplete: $*"; C_FAIL=1; C_NOTES+=("incomplete: $*"); }
check_end() { # check_end <one line for a pass>
    local line word extra=""
    if [ "${#C_COVER[@]}" -gt 0 ]; then extra=" (covered elsewhere: ${#C_COVER[@]} part(s), named in box.log)"; fi
    if [ "$C_FAIL" = 0 ]; then
        word=PASS; line="$1$extra"
    else
        word=FAIL; ANY_FAIL=1
        line="$(printf '%s; ' "${C_NOTES[@]}")"; line="${line%; }"
        [ "${#line}" -le 400 ] || line="${line:0:400}..."
    fi
    printf 'box check %s: %s %s\n' "$C_N" "$word" "$line" | tee -a "$LOG" >> "$CHECKS"
    C_OPEN=0
}

die() {
    log "FATAL: $*"
    FATAL=1
    if [ "$C_OPEN" = 1 ]; then
        printf 'box check %s: FAIL the box can'"'"'t continue: %s\n' "$C_N" "$*" | tee -a "$LOG" >> "$CHECKS"
        C_OPEN=0
        ANY_FAIL=1
    fi
    exit 1
}

# ── the box's files (copied to $RUN) ────────────────────────────────────

write_box_files() {
    local d="$1"
    mkdir -p "$d" || exit 1
    cat > "$d/boxroot.sh" <<'BOXROOT'
#!/usr/bin/env bash
# The kernel checks' box run, root's side: sudo bash boxroot.sh <cmd> ...
# Each command that changes the box is printed (+ ...) before it runs.
set -uo pipefail
U="${K2_KPACK_USER:-k2}"
UNIT=k2-daemon.service
UH="$(getent passwd "$U" | cut -d: -f6)"
BIN="$UH/.local/bin"
HELPER=/usr/local/libexec/k2-root-helper
REG=/etc/k2-root-helper/daemon.toml
SETTINGS="$UH/.k2/settings.json"
KSETTING="$UH/.k2/agent-kernel-checks.json"
MARKER=/etc/k2-root-helper/kernel-checks-available
STATE=/var/lib/k2-root-helper/agentbadge
PIN_DIR=/sys/fs/bpf/k2
BACKUP=/var/tmp/k2-kpack-box-backup
DROPIN_DIR=/run/systemd/system/$UNIT.d
DROPIN=$DROPIN_DIR/k2-kpack-sockblock.conf
CG=/sys/fs/cgroup
TOP=$CG/k2agents.slice
run() { printf '+ %s\n' "$*"; "$@"; }
have_bpftool() { bpftool version >/dev/null 2>&1; }
put() { # put <src> <dst> [owner:group] [mode]: copy beside, then rename over
    if [ -n "${3:-}" ]; then
        run install -o "${3%%:*}" -g "${3##*:}" -m "${4:-0755}" "$1" "$2.kpack-new" || return 1
    else
        run cp -a "$1" "$2.kpack-new" || return 1
    fi
    run mv -f "$2.kpack-new" "$2"
}
names_of() { # names_of <cgroup dir>: the program names attached there
    bpftool -j cgroup show "$1" 2>/dev/null | python3 -c '
import json, sys
try:
    v = json.load(sys.stdin)
except ValueError:
    v = []
print(" ".join(sorted(str(p.get("name", "?")) for p in (v or []))) or "-")'
}
cmd="${1:?}"; shift
case "$cmd" in
    facts)
        echo "host: $(hostname)"
        echo "kernel: $(uname -r)"
        echo "lsm: $(cat /sys/kernel/security/lsm 2>/dev/null)"
        echo "lockdown: $(cat /sys/kernel/security/lockdown 2>/dev/null)"
        echo "unprivileged_bpf_disabled: $(cat /proc/sys/kernel/unprivileged_bpf_disabled)"
        echo "bpffs: $(stat -f -c %T /sys/fs/bpf 2>/dev/null)"
        if have_bpftool; then echo "bpftool: $(bpftool version | head -1)"; else echo "bpftool: missing"; fi
        echo "unit: $(systemctl is-active "$UNIT") MainPID=$(systemctl show -p MainPID --value "$UNIT")"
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
        echo "agent slices: $(if [ -d "$TOP/k2agents-fenced.slice" ]; then echo present; else echo absent; fi)"
        for w in "$UH"/kpack-ws-a "$UH"/kpack-ws-b; do echo "test workspace $w: $(if [ -e "$w" ]; then echo present; else echo absent; fi)"; done
        ;;
    backup)
        if [ -e "$BACKUP" ]; then
            if [ "${1:-}" = resume ]; then echo "resuming: keeping the backup the unfinished run made"; ls -la "$BACKUP"; cat "$BACKUP/sha256.txt"; exit 0; fi
            echo "REFUSED: $BACKUP is there from an unfinished run (finish it with --resume, or put the box back with --cleanup)"
            exit 10
        fi
        run mkdir -m 0700 "$BACKUP" || exit 1
        : > "$BACKUP/paths.txt"; : > "$BACKUP/absent.txt"; : > "$BACKUP/sha256.txt"; : > "$BACKUP/notes.env"
        for f in "$BIN/k2-daemon" "$BIN/k2" "$BIN/k2-ptyd" "$HELPER" "$REG" "$KSETTING"; do
            b="$(basename "$f")"
            if [ -e "$f" ]; then
                run cp -a "$f" "$BACKUP/$b" || { rm -rf "$BACKUP"; exit 1; }
                echo "$b $f" >> "$BACKUP/paths.txt"
                sha256sum "$f" >> "$BACKUP/sha256.txt"
            else
                case "$b" in
                    k2-ptyd|agent-kernel-checks.json) echo "$f" >> "$BACKUP/absent.txt"; echo "absent  $f" >> "$BACKUP/sha256.txt" ;;
                    *) echo "MISSING on the box: $f"; rm -rf "$BACKUP"; exit 11 ;;
                esac
            fi
        done
        if [ -e "$SETTINGS" ]; then sha256sum "$SETTINGS" >> "$BACKUP/sha256.txt"; else echo "absent  $SETTINGS" >> "$BACKUP/sha256.txt"; fi
        echo "unpriv=$(cat /proc/sys/kernel/unprivileged_bpf_disabled)" >> "$BACKUP/notes.env"
        echo "marker=$(if [ -e "$MARKER" ]; then echo present; else echo absent; fi)" >> "$BACKUP/notes.env"
        ls -la "$BACKUP"; cat "$BACKUP/sha256.txt"
        ;;
    note) # note key=value (kept once per line)
        grep -qxF "$1" "$BACKUP/notes.env" 2>/dev/null || echo "$1" >> "$BACKUP/notes.env"
        ;;
    notes) cat "$BACKUP/notes.env" 2>/dev/null ;;
    has-backup) test -d "$BACKUP" ;;
    pins-absent) if [ -e "$PIN_DIR" ]; then echo "present: $PIN_DIR"; ls -la "$PIN_DIR"; exit 1; fi; echo "absent: $PIN_DIR" ;;
    pins-stat) stat -c '%U %a' "$PIN_DIR" && ls -la "$PIN_DIR" ;;
    install-head) # install-head <art dir>
        a="$1"
        for f in k2-daemon k2 k2-ptyd k2-root-helper; do [ -f "$a/$f" ] || { echo "MISSING in the art: $f"; exit 11; }; done
        own="$(stat -c '%U:%G' "$BIN/k2-daemon")"
        run systemctl stop "$UNIT"
        for f in k2-daemon k2 k2-ptyd; do put "$a/$f" "$BIN/$f" "$own" 0755 || exit 1; done
        put "$a/k2-root-helper" "$HELPER" root:root 0755 || exit 1
        run systemctl start "$UNIT"
        ;;
    install-helper) put "$1" "$HELPER" root:root 0755 && sha256sum "$HELPER" ;;
    orig-helper-version) "$BACKUP/k2-root-helper" helper version 2>/dev/null || sudo -n -u "$U" sudo -n "$BACKUP/k2-root-helper" helper version ;;
    install-helper-orig) put "$BACKUP/k2-root-helper" "$HELPER" root:root 0755 && sha256sum "$HELPER" ;;
    helper-sha) sha256sum "$HELPER" | cut -d' ' -f1 ;;
    helper-version) "$HELPER" helper version 2>/dev/null || sudo -n -u "$U" sudo -n "$HELPER" helper version ;;
    restart) run systemctl restart "$UNIT" ;;
    unit) echo "$(systemctl is-active "$UNIT") $(systemctl show -p MainPID --value "$UNIT")" ;;
    now) date +%s ;;
    marker)
        case "${1:-}" in
            on) [ -e "$MARKER" ] || run install -o root -g root -m 0644 /dev/null "$MARKER"; stat -c '%U:%G %a %F' "$MARKER" ;;
            off) if [ -e "$MARKER" ]; then run rm -f "$MARKER"; fi; echo "marker absent" ;;
            *) if [ -e "$MARKER" ]; then stat -c '%U:%G %a %F' "$MARKER"; else echo absent; fi ;;
        esac
        ;;
    dropin)
        case "${1:-}" in
            on) if [ ! -e "$DROPIN" ]; then
                    run mkdir -p "$DROPIN_DIR"
                    printf '[Service]\nEnvironment=K2_AGENT_SOCKBLOCK=enforce\n' > "$DROPIN"
                    echo "+ wrote $DROPIN:"; cat "$DROPIN"
                    run systemctl daemon-reload
                fi ;;
            off) if [ -e "$DROPIN" ]; then run rm -f "$DROPIN"; run systemctl daemon-reload; fi; echo "drop-in absent" ;;
            *) if [ -e "$DROPIN" ]; then echo present; else echo absent; fi ;;
        esac
        ;;
    bpf-listing) # the box's BPF objects, and how many are ours (k2b-count)
        if ! have_bpftool; then
            echo "bpftool: missing"
            echo "pins:"; ls -la "$PIN_DIR" 2>&1
            exit 0
        fi
        echo "--- bpftool prog show (program lines)"; bpftool prog show | grep -E '^[0-9]+:'
        echo "--- bpftool link show"; bpftool link show | grep -E '^[0-9]+:'
        echo "--- bpftool cgroup tree (ours and the device rule)"; bpftool cgroup tree 2>/dev/null | grep -E "^/|k2b_|k2_agent_ttys"
        python3 - <<'PY'
import json, subprocess
def j(*a):
    try:
        r = subprocess.run(["bpftool", "-j", *a], capture_output=True, text=True, timeout=60)
        return json.loads(r.stdout or "null")
    except Exception:
        return None
progs = j("prog", "show") or []
ours = {p.get("id"): p.get("name", "") for p in progs if str(p.get("name", "")).startswith("k2b_")}
links = [l for l in (j("link", "show") or []) if l.get("prog_id") in ours]
found = []
def walk(v, cg=""):
    if isinstance(v, dict):
        cg = v.get("cgroup", cg)
        if str(v.get("name", "")).startswith("k2b_"):
            found.append((cg, v.get("name")))
        for x in v.values():
            walk(x, cg)
    elif isinstance(v, list):
        for x in v:
            walk(x, cg)
walk(j("cgroup", "tree") or [])
print("k2b programs: " + (" ".join(sorted(set(ours.values()))) or "-"))
for cg, n in found:
    print("k2b on cgroup: %s %s" % (cg, n))
print("k2b-count: prog=%d link=%d cgroup=%d" % (len(ours), len(links), len(found)))
PY
        echo "pins: $(if [ -e "$PIN_DIR" ]; then ls "$PIN_DIR" | tr '\n' ' '; else echo absent; fi)"
        ;;
    cg-show) # cg-show <cgroup path under /sys/fs/cgroup>
        if ! have_bpftool; then echo "bpftool: missing"; exit 3; fi
        bpftool cgroup show "$CG$1"
        echo "names: $(names_of "$CG$1")"
        ;;
    cg-attach-dev) # a k2b_dev copy (the pinned program) on a test scope, by hand
        if ! have_bpftool; then echo "bpftool: missing"; exit 3; fi
        # Only a test scope under the agent slices; an empty or other path
        # would put the copy on the cgroup root (every process of the box).
        case "${1:-}" in
            /k2agents.slice/?*.scope) ;;
            *) echo "refused: not a scope under /k2agents.slice: '${1:-}'"; exit 3 ;;
        esac
        run bpftool cgroup attach "$CG$1" device pinned "$PIN_DIR/dev" multi && echo "names: $(names_of "$CG$1")"
        ;;
    ours-elsewhere) # programs on the slices, the daemon's and ptyd's cgroups, this login's
        if ! have_bpftool; then echo "bpftool: missing"; exit 3; fi
        pid="$(pgrep -u "$U" -x k2-ptyd | head -1)"
        ptyd_cg=""; [ -n "$pid" ] && ptyd_cg="$(sed -n 's/^0:://p' "/proc/$pid/cgroup")"
        login_cg="$(sed -n 's/^0:://p' /proc/$$/cgroup)"
        for pair in "top-slice:/k2agents.slice" "open-slice:/k2agents.slice/k2agents-open.slice" \
            "fenced-slice:/k2agents.slice/k2agents-fenced.slice" \
            "daemon:$(systemctl show -p ControlGroup --value "$UNIT")" "ptyd:${ptyd_cg:-?}" "login:$login_cg"; do
            label="${pair%%:*}"; path="${pair#*:}"
            if [ -d "$CG$path" ]; then echo "$label $path names: $(names_of "$CG$path")"; else echo "$label $path names: (no such cgroup)"; fi
        done
        ;;
    unpriv)
        case "${1:-}" in
            set) grep -q '^unpriv_was=' "$BACKUP/notes.env" || echo "unpriv_was=$(cat /proc/sys/kernel/unprivileged_bpf_disabled)" >> "$BACKUP/notes.env"
                 run sysctl -w kernel.unprivileged_bpf_disabled="$2" ;;
            restore) was="$(sed -n 's/^unpriv_was=//p' "$BACKUP/notes.env" 2>/dev/null | head -1)"
                 if [ -n "$was" ] && [ "$(cat /proc/sys/kernel/unprivileged_bpf_disabled)" != "$was" ]; then run sysctl -w kernel.unprivileged_bpf_disabled="$was"; fi
                 sed -i '/^unpriv_was=/d' "$BACKUP/notes.env" 2>/dev/null
                 echo "unprivileged_bpf_disabled=$(cat /proc/sys/kernel/unprivileged_bpf_disabled)" ;;
            *) cat /proc/sys/kernel/unprivileged_bpf_disabled ;;
        esac
        ;;
    bpffs-cover) # a small tmpfs over /sys/fs/bpf for a moment (the bpffs and its pins stay mounted underneath)
        case "${1:-}" in
            on) [ "$(stat -f -c %T /sys/fs/bpf)" = bpf_fs ] || { echo "SKIP: /sys/fs/bpf is not a BPF filesystem now"; exit 12; }
                [ ! -e "$PIN_DIR" ] || { echo "SKIP: $PIN_DIR is there"; exit 12; }
                echo "bpffs_covered=1" >> "$BACKUP/notes.env"
                run mount -t tmpfs -o size=64k,mode=0700 k2-kpack-cover /sys/fs/bpf || { sed -i '/^bpffs_covered=/d' "$BACKUP/notes.env"; echo "SKIP: the cover mount failed"; exit 12; }
                echo "/sys/fs/bpf is now: $(stat -f -c %T /sys/fs/bpf)" ;;
            off) if grep -q '^bpffs_covered=1' "$BACKUP/notes.env" 2>/dev/null; then
                    for _ in 1 2 3; do grep -q " /sys/fs/bpf .* - tmpfs k2-kpack-cover " /proc/self/mountinfo || break; run umount /sys/fs/bpf; done
                    sed -i '/^bpffs_covered=/d' "$BACKUP/notes.env"
                 fi
                 echo "/sys/fs/bpf is now: $(stat -f -c %T /sys/fs/bpf)" ;;
        esac
        ;;
    badge-unload) # the root-only unload, from this root shell (sudo's parent is root's)
        run sudo -n "$HELPER" badge-unload
        rc=$?; echo "exit $rc"; exit "$rc"
        ;;
    state-file) # the helper's record: on and whether something is loaded
        if [ ! -e "$STATE" ]; then echo "state-file: absent"; exit 0; fi
        python3 -c 'import json,sys
v = json.load(open(sys.argv[1]))
print(json.dumps({"on": v.get("on"), "loaded": v.get("loaded") is not None, "reason": v.get("reason")}))' "$STATE"
        ;;
    journal-since) journalctl -u "$UNIT" --since "@$1" --no-pager -o cat 2>&1 | grep -E 'kernel checks|listed again' ;;
    scopes-of) # scopes-of <ws>...: the live scopes of those workspaces
        for w in "$@"; do systemctl list-units --all --plain --no-legend --type=scope "k2-agent-$w:*" | awk '{print $1}'; done ;;
    stop-scopes)
        for w in "$@"; do
            for s in $(systemctl list-units --all --plain --no-legend --type=scope "k2-agent-$w:*" | awk '{print $1}'); do run systemctl stop "$s"; done
        done ;;
    cleanup-files)
        if [ -e "$DROPIN" ]; then run rm -f "$DROPIN"; run systemctl daemon-reload; fi
        if [ -e "$MARKER" ]; then run rm -f "$MARKER"; fi
        if [ -e "$STATE" ]; then run rm -f "$STATE"; fi
        if [ -e "$HELPER.kpack-new" ]; then run rm -f "$HELPER.kpack-new"; fi
        echo "drop-in, marker and the helper's record removed"
        ;;
    rmws)
        for w in "$@"; do
            case "$w" in "$UH"/kpack-ws-a|"$UH"/kpack-ws-b) if [ -e "$w" ]; then run rm -rf "$w"; fi ;; *) echo "not a test workspace: $w"; exit 2 ;; esac
        done ;;
    restore)
        [ -f "$BACKUP/paths.txt" ] || { echo "no backup at $BACKUP"; exit 1; }
        run systemctl stop "$UNIT"
        rc=0
        while read -r b p; do put "$BACKUP/$b" "$p" || rc=1; done < "$BACKUP/paths.txt"
        while read -r p; do [ -n "$p" ] && [ -e "$p" ] && { run rm -f "$p" || rc=1; }; done < "$BACKUP/absent.txt"
        run systemctl start "$UNIT" || rc=1
        exit "$rc"
        ;;
    compare)
        rc=0
        while read -r sum p; do
            if [ "$sum" = absent ]; then
                if [ -e "$p" ]; then echo "DIFFER $p (absent at the start)"; rc=1; else echo "MATCH $p (absent)"; fi
                continue
            fi
            now="$(sha256sum "$p" 2>/dev/null | cut -d' ' -f1)"
            if [ "$now" = "$sum" ]; then echo "MATCH $p"; else echo "DIFFER $p"; rc=1; fi
        done < "$BACKUP/sha256.txt"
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
# The kernel checks' box run, the K2 user's side: sudo -u k2 -H bash boxk2.sh <cmd> ...
# Reads the daemon token from ~/.k2 and never prints it.
set -uo pipefail
export PATH="$HOME/.local/bin:$PATH"
RUN="$(cd "$(dirname "$0")" && pwd)"
K2H="$HOME/.k2"
port() { cat "$K2H/heartbeat.port" 2>/dev/null || cat "$K2H/daemon.port" 2>/dev/null; }
tok() { if [ -r "$K2H/heartbeat.token" ]; then cat "$K2H/heartbeat.token"; else cat "$K2H/daemon.token"; fi; }
post() { curl -s -m 30 -X POST -H 'Content-Type: application/json' --data "$2" "http://127.0.0.1:$(port)$1?token=$(tok)"; echo; }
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
        [ "$rc" = 0 ] && mkdir -p "$1/.kpack/out" && cp "$RUN/probe.py" "$1/.kpack/probe.py" && touch "$1/.kpack/hired"
        exit "$rc" ;;
    hired) test -f "$1/.kpack/hired" ;;
    spawn) # spawn <agent_name> <cwd> [command]
        post /cli/sessions/v2/spawn "$(python3 -c 'import json,sys
b = {"agent_name": sys.argv[1], "cwd": sys.argv[2]}
if len(sys.argv) > 3 and sys.argv[3]:
    b["command"] = sys.argv[3]
print(json.dumps(b))' "$1" "$2" "${3:-}")" ;;
    write) post /cli/terminal/write "$(python3 -c 'import json,sys; print(json.dumps({"id": sys.argv[1], "message": sys.argv[2]}))' "$1" "$2")" ;; # types the line; the daemon sends Enter after it
    rm-out) rm -f "$1" ;;
    waitfile) # waitfile <path> <secs>
        end=$(( $(date +%s) + $2 ))
        while [ "$(date +%s)" -lt "$end" ]; do [ -s "$1" ] && { cat "$1"; exit 0; }; sleep 1; done
        echo "no result in $1 after $2 s"; exit 1 ;;
    outside) # a probe from outside any agent scope (a control)
        o="$(mktemp -u /tmp/k2-kpack-outside.XXXXXX)"; python3 "$RUN/probe.py" "$1" "$o" "${2:-}"; cat "$o"; rm -f "$o" ;;
    listen-start) # listen-start <sock> <secs> <pidfile> <log>
        setsid python3 "$RUN/listen.py" "$1" "$2" "$3" </dev/null >"$4" 2>&1 &
        for _ in $(seq 1 50); do [ -S "$1" ] && { echo "listening on $1"; exit 0; }; sleep 0.1; done
        echo "no listener at $1"; cat "$4"; exit 1 ;;
    listen-stop) if [ -f "$1" ]; then kill "$(cat "$1")" 2>/dev/null; rm -f "$1"; fi; echo "listener stopped" ;;
    *) echo "boxk2.sh: unknown command $cmd"; exit 2 ;;
esac
BOXK2

    cat > "$d/probe.py" <<'PROBE'
#!/usr/bin/env python3
# One probe for the kernel checks' box run: one case, one result line,
# written to <out> by rename. Run inside a session, or outside as a control.
#   probe.py id|ownpty|open|newpty|connect|ownsock|hook <out> [arg]
import errno, os, shutil, socket, subprocess, sys


def err(e):
    if e.errno is None:
        return "error %s" % str(e)[:120]
    return "errno %d %s" % (e.errno, errno.errorcode.get(e.errno, "?"))


def open_path(p):
    try:
        fd = os.open(p, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        os.close(fd)
        return "opened"
    except OSError as e:
        return err(e)


def connect(p):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(5)
    try:
        s.connect(p)
        return "connected"
    except OSError as e:
        return err(e)
    finally:
        s.close()


def hook():
    # The session's own hook: one request over its cell socket
    # ($K2_HOOK_SOCK) with its passport, as the k2 CLI makes it, and no TCP
    # fallback. A plain shell cell has no whoami identity (neither the
    # canonical cell nor a sidecar), so the route is one any cell may call.
    # The passport stays in this process; only the status line is written.
    p = os.environ.get("K2_HOOK_SOCK") or os.environ.get("K5_HOOK_SOCK") or ""
    t = os.environ.get("K2_HOOK_TOKEN") or os.environ.get("K5_HOOK_TOKEN") or ""
    if not p or not t:
        return "hook: no cell socket or passport in this session's env"
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(10)
    try:
        s.connect(p)
        s.sendall(("GET /cli/heartbeat/list HTTP/1.1\r\nHost: localhost\r\n"
                   "Authorization: Bearer %s\r\nConnection: close\r\n\r\n" % t).encode())
        head = b""
        while b"\r\n" not in head:
            b = s.recv(4096)
            if not b:
                break
            head += b
        status = head.split(b"\r\n", 1)[0].decode("latin-1")
        parts = status.split(" ")
        code = parts[1] if len(parts) > 1 else "?"
        return "hook: exit %d HTTP %s over the cell socket" % (0 if code == "200" else 1, code)
    except OSError as e:
        return "hook: " + err(e)
    finally:
        s.close()


def ownsock():
    d = os.environ.get("TMPDIR") or ""
    if not d:
        return "ownsock: no TMPDIR"
    p = os.path.join(d, "kpack-own-%d.sock" % os.getpid())
    r, w = os.pipe()
    pid = os.fork()
    if pid == 0:
        os.close(r)
        try:
            ls = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            ls.bind(p)
            ls.listen(1)
            os.write(w, b"1")
            ls.settimeout(10)
            try:
                c, _ = ls.accept()
                c.close()
            except OSError:
                pass
        except OSError:
            os.write(w, b"0")
        os._exit(0)
    os.close(w)
    ready = os.read(r, 1)
    os.close(r)
    res = connect(p) if ready == b"1" else "the child could not bind"
    os.waitpid(pid, 0)
    try:
        os.unlink(p)
    except OSError:
        pass
    return "ownsock %s: %s" % (p, res)


def main():
    case, out = sys.argv[1], sys.argv[2]
    arg = sys.argv[3] if len(sys.argv) > 3 else ""
    try:
        if case == "id":
            try:
                tty = os.ttyname(0)
            except OSError as e:
                tty = "none(" + err(e) + ")"
            cg = ""
            with open("/proc/self/cgroup") as f:
                for l in f:
                    if l.startswith("0::"):
                        cg = l[3:].strip()
            line = "id: tty=%s pid=%d cgroup=%s tmpdir=%s" % (tty, os.getpid(), cg, os.environ.get("TMPDIR", ""))
        elif case == "ownpty":
            tty = os.ttyname(0)
            line = "ownpty %s: %s" % (tty, open_path(tty))
        elif case == "open":
            line = "open %s: %s" % (arg, open_path(arg))
        elif case == "newpty":
            m, s = os.openpty()
            name = os.ttyname(s)
            os.close(s)
            line = "newpty %s: %s" % (name, open_path(name))
            os.close(m)
        elif case == "connect":
            line = "connect %s: %s" % (arg, connect(arg))
        elif case == "ownsock":
            line = ownsock()
        elif case == "hook":
            line = hook()
        else:
            line = "%s: unknown case" % case
    except Exception as e:
        line = "%s: failed %s %s" % (case, type(e).__name__, str(e)[:160])
    tmp = out + ".tmp"
    with open(tmp, "w") as f:
        f.write(line + "\n")
    os.rename(tmp, out)


main()
PROBE

    cat > "$d/listen.py" <<'LISTEN'
#!/usr/bin/env python3
# An outside listener for the kernel checks' box run: listen.py <sock> <secs> <pidfile>
import os, socket, sys, time
p, secs, pidf = sys.argv[1], int(sys.argv[2]), sys.argv[3]
try:
    os.unlink(p)
except FileNotFoundError:
    pass
ls = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
ls.bind(p)
ls.listen(8)
with open(pidf, "w") as f:
    f.write(str(os.getpid()))
ls.settimeout(1)
end = time.time() + secs
while time.time() < end:
    try:
        c, _ = ls.accept()
        c.close()
    except socket.timeout:
        pass
os.unlink(p)
LISTEN
    chmod 0755 "$d/boxroot.sh" "$d/boxk2.sh" "$d/probe.py" "$d/listen.py"
}

# ── the daemon, the switch, status ──────────────────────────────────────

ART_HELPER_SHA=""
ORIG_PROTOCOL=""
HAVE_BPFTOOL=1
ST_SEQ=0
KJ=""

INST="-"
daemon_instance() { # INST: the running daemon's instance id (or -)
    k2x ready
    INST="$(printf '%s' "$RX_OUT" | tail -1)"
    INST="${INST#* }"
    [ -n "$INST" ] || INST="-"
}

# wait_ready <instance id the daemon must not have, or ->
wait_ready() {
    local old="$1" end line
    end=$(( $(date +%s) + READY_WAIT ))
    while [ "$(date +%s)" -lt "$end" ]; do
        k2x ready
        line="$(printf '%s' "$RX_OUT" | tail -1)"
        case "$line" in
            "ready "*) [ "${line#ready }" != "$old" ] && { logq "daemon ready: $line"; return 0; } ;;
        esac
        sleep 2
    done
    return 1
}

restart_daemon() {
    daemon_instance
    rootx restart || die "systemctl restart k2-daemon.service failed"
    wait_ready "$INST" || die "the daemon wasn't ready within $READY_WAIT s after a restart"
}

# kstatus <label>: the kernel checks' status JSON, kept in status/.
kstatus() {
    ST_SEQ=$((ST_SEQ + 1))
    k2x k2 agent isolation kernel status --json
    KJ="$(jline "$RX_OUT")"
    printf '%s\n' "$KJ" > "$OUT/status/$(printf '%02d' "$ST_SEQ")-$1.json"
    log "  status[$1]: setting=$(kj setting) row=$(kj row.state) on=$(kj status.on) loaded=$(kj status.loaded) reason=$(kj status.reason) enrolled=$(kj status.enrolled) sessionChecksPassed=$(kj status.sessionChecksPassed) disagreements=$(kj status.disagreements) helper=$(kj helper)"
    log "  row: $(kj row.message)"
}
kj() { jfield "$KJ" "$1" || echo "-"; }

# kswitch on|off: the owner's switch with the person check (a real terminal).
KS_RC=0
kswitch() {
    k2tty k2 agent isolation kernel "$1"
    KS_RC=$RX_RC
    log "  kernel $1: exit $KS_RC: $(printf '%s' "$RX_OUT" | grep -v '^$' | tail -3 | tr '\n' ' ')"
    return "$KS_RC"
}

# wait_helper head|old: until the daemon sees the helper now installed (its
# helper state is kept for 30 s).
wait_helper() {
    local end h
    end=$(( $(date +%s) + HELPER_WAIT ))
    while [ "$(date +%s)" -lt "$end" ]; do
        k2x k2 agent isolation kernel status --json
        h="$(jfield "$(jline "$RX_OUT")" helper || echo -)"
        if [ "$1" = head ] && [ "$h" = null ]; then return 0; fi
        if [ "$1" = old ] && [ "$h" != null ] && [ "$h" != - ]; then return 0; fi
        sleep 5
    done
    return 1
}

ensure_head_helper() {
    rootx helper-sha
    if [ "$(printf '%s' "$RX_OUT" | tail -1)" != "$ART_HELPER_SHA" ]; then
        rootx install-helper "$RUN/art/k2-root-helper" || die "installing the head root helper failed"
        wait_helper head || die "the daemon hasn't picked up the head root helper within $HELPER_WAIT s"
    fi
}

ensure_marker() { rootx marker on || die "placing the marker failed"; }

ensure_layout_on() {
    k2x k2 agent isolation layout status --json
    if [ "$(jfield "$(jline "$RX_OUT")" placing)" != true ]; then
        k2tty k2 agent isolation layout on
        k2x k2 agent isolation layout status --json
        [ "$(jfield "$(jline "$RX_OUT")" placing)" = true ] || die "agent scopes aren't placing after layout on"
    fi
}

ensure_sockblock() {
    rootx dropin
    if [ "$(printf '%s' "$RX_OUT" | tail -1)" != present ]; then
        rootx dropin on || die "the socket block drop-in failed"
        restart_daemon
    fi
}

ensure_loaded() {
    kstatus "${1:-loaded}"
    [ "$(kj status.loaded)" = true ] && return 0
    kswitch on
    kstatus "${1:-loaded}-after-on"
    [ "$(kj status.loaded)" = true ]
}

ensure_off() {
    kstatus "${1:-off}"
    if [ "$(kj status.on)" = true ] || [ "$(kj setting)" = on ]; then
        kswitch off
        kstatus "${1:-off}-after-off"
    fi
    [ "$(kj status.on)" != true ]
}

ensure_agents() {
    local x ws
    for x in a b; do
        if [ "$x" = a ]; then ws="$WS_A"; else ws="$WS_B"; fi
        if ! k2x hired "$ws"; then
            k2x hire "$ws" "kpack-$x" || die "hiring the test agent kpack-$x failed"
            k2tty k2 agent isolation "kpack-$x" fence || k2tty k2 agent isolation "$ws" fence \
                || die "fencing the test agent kpack-$x failed"
        fi
    done
}

# ── sessions and in-session probes ──────────────────────────────────────

S_TAG=()
S_SID=()
S_WS=()
S_TTY=()
S_CG=()
WS_IDS=""
PSEQ=0
PROBE_LINE=""

sidx() { local i=0; while [ "$i" -lt "${#S_TAG[@]}" ]; do [ "${S_TAG[$i]}" = "$1" ] && { echo "$i"; return 0; }; i=$((i + 1)); done; return 1; }
s_cg() { local i; i="$(sidx "$1")" && printf '%s' "${S_CG[$i]}"; }
s_tty() { local i; i="$(sidx "$1")" && printf '%s' "${S_TTY[$i]}"; }

# probe <tag> <case> [arg]: write one probe line into the session, read the
# result file it writes in its workspace; PROBE_LINE holds the line.
probe() {
    local tag="$1" case="$2" arg="${3:-}" i ws sid out line
    PROBE_LINE=""
    i="$(sidx "$tag")" || { PROBE_LINE="no session $tag"; return 1; }
    ws="${S_WS[$i]}"; sid="${S_SID[$i]}"
    PSEQ=$((PSEQ + 1))
    out="$ws/.kpack/out/${C_N:-0}-$tag-$case-$PSEQ.txt"
    line="python3 $ws/.kpack/probe.py $case $out"
    [ -n "$arg" ] && line="$line $arg"
    k2x rm-out "$out"
    k2x write "$sid" "$line"
    if ! k2x waitfile "$out" "$FILE_WAIT"; then
        k2x write "$sid" "$line"
        k2x waitfile "$out" "$FILE_WAIT"
    fi
    PROBE_LINE="$(printf '%s' "$RX_OUT" | tail -1)"
    printf '[box check %s] %s %s: %s\n' "${C_N:-0}" "$tag" "$case" "$PROBE_LINE" >> "$PROBES"
    logq "  probe $tag $case: $PROBE_LINE"
    [ "$RX_RC" = 0 ]
}

OPENED='*: opened'
EPERM='*: errno 1 EPERM'
REFUSED='*: errno 111 ECONNREFUSED'
CONNECTED='*: connected'
HOOKOK='hook: exit 0*'

# expect_probe <tag> <case> <arg> <glob> <what>
expect_probe() {
    probe "$1" "$2" "$3"
    # shellcheck disable=SC2254 # the glob is the pattern on purpose
    case "$PROBE_LINE" in
        $4) ok "$5: $PROBE_LINE" ;;
        *) bad "$5: $PROBE_LINE" ;;
    esac
}

# spawn_session <tag> <a|b>: a session of that test agent; its tty and
# scope come from an id probe written into it.
spawn_session() {
    local tag="$1" ws sid i cg
    if [ "$2" = a ]; then ws="$WS_A"; else ws="$WS_B"; fi
    k2x spawn "kpack-$tag" "$ws" "$SESSION_CMD"
    sid="$(jfield "$(jline "$RX_OUT")" sessionId)" || { bad "session $tag didn't start: $(printf '%s' "$RX_OUT" | tail -1)"; return 1; }
    S_TAG+=("$tag"); S_SID+=("$sid"); S_WS+=("$ws"); S_TTY+=(""); S_CG+=("")
    i=$(( ${#S_TAG[@]} - 1 ))
    sleep 2
    probe "$tag" id
    case "$PROBE_LINE" in
        "id: "*) ;;
        *) bad "session $tag answers no probe: $PROBE_LINE"; return 1 ;;
    esac
    S_TTY[$i]="$(printf '%s' "$PROBE_LINE" | sed -n 's/.* tty=\([^ ]*\).*/\1/p')"
    cg="$(printf '%s' "$PROBE_LINE" | sed -n 's/.* cgroup=\([^ ]*\).*/\1/p')"
    S_CG[$i]="$cg"
    printf '%s %s %s %s %s\n' "$tag" "$sid" "$ws" "${S_TTY[$i]}" "$cg" >> "$OUT/sessions.txt"
    case "$cg" in
        "$SCOPE_PFX"*)
            local w="${cg#"$SCOPE_PFX"}"; w="${w%%:*}"
            case " $WS_IDS " in *" $w "*) ;; *) WS_IDS="$WS_IDS $w"; rootx note "scopews=$w" ;; esac
            ok "session $tag ($sid) runs in its fenced scope ${cg##*/} on ${S_TTY[$i]}" ;;
        *) bad "session $tag is not in a fenced agent scope (cgroup $cg)"; return 1 ;;
    esac
}

# SCOPE_NAMES: the program names on a scope (bpftool cgroup show), or "missing"
SCOPE_NAMES=""
scope_names() {
    SCOPE_NAMES=missing
    [ "$HAVE_BPFTOOL" = 1 ] || return 0
    rootx cg-show "$1"
    SCOPE_NAMES="$(printf '%s' "$RX_OUT" | sed -n 's/^names: //p' | tail -1)"
    [ -n "$SCOPE_NAMES" ] || SCOPE_NAMES="(none: $(printf '%s' "$RX_OUT" | tail -1))"
}

has_name() { case " $1 " in *" $2 "*) return 0 ;; *) return 1 ;; esac; }

bpf_listing() { # bpf_listing <label>: kept in bpftool/; K2B_COUNT holds "prog=N link=N cgroup=N"
    rootx bpf-listing
    printf '%s\n' "$RX_OUT" > "$OUT/bpftool/$1.txt"
    K2B_COUNT="$(printf '%s' "$RX_OUT" | sed -n 's/^k2b-count: //p' | tail -1)"
    K2B_PROGS="$(printf '%s' "$RX_OUT" | sed -n 's/^k2b programs: //p' | tail -1)"
}
K2B_COUNT=""
K2B_PROGS=""

nothing_of_ours() { # nothing_of_ours <label>: no pins, no k2b_* program, link or cgroup copy
    if rootx pins-absent; then ok "no /sys/fs/bpf/k2 ($1)"; else bad "/sys/fs/bpf/k2 is there ($1)"; fi
    bpf_listing "$1"
    if [ "$HAVE_BPFTOOL" = 0 ]; then
        note "bpftool is missing: the pins and the helper's record stand in ($1)"
        rootx state-file
        case "$RX_OUT" in *'"loaded": true'*) bad "the helper's record says loaded ($1)" ;; *) ok "the helper's record: $(printf '%s' "$RX_OUT" | tail -1)" ;; esac
    elif [ "$K2B_COUNT" = "prog=0 link=0 cgroup=0" ]; then
        ok "zero k2b_* in bpftool prog, link and cgroup tree ($1)"
    else
        bad "k2b_* still in bpftool ($1): ${K2B_COUNT:-no count}"
    fi
}

# ── step 0 ──────────────────────────────────────────────────────────────

BACKUP_OURS=0
ORIG_LAYOUT="unknown"
COMMIT="unknown"

step0() {
    log ""
    log "== step 0: the box, the backup, the head binaries"
    local f
    for f in k2-daemon k2 k2-ptyd k2-root-helper k2-root-helper-bad-pin; do
        [ -f "$ART/$f" ] || die "the art lacks $f ($ART)"
    done
    ART_HELPER_SHA="$(sha256_local "$ART/k2-root-helper")"
    write_box_files "$tmp/box"
    rx "sudo -n rm -rf $RUN && mkdir -p $RUN/art && chmod 0755 $RUN $RUN/art" || die "can't make $RUN on the box"
    printf '\n$ scp (box files and the art) %s:%s\n' "$HOST" "$RUN" >> "$LOG"
    scp -q "${SSH_OPTS[@]}" "$tmp/box/boxroot.sh" "$tmp/box/boxk2.sh" "$tmp/box/probe.py" "$tmp/box/listen.py" "$HOST:$RUN/" >> "$LOG" 2>&1 \
        || die "copying the box files failed"
    scp -q "${SSH_OPTS[@]}" "$ART/k2-daemon" "$ART/k2" "$ART/k2-ptyd" "$ART/k2-root-helper" "$ART/k2-root-helper-bad-pin" "$HOST:$RUN/art/" >> "$LOG" 2>&1 \
        || die "copying the art failed"
    rx "chmod 0755 $RUN/* $RUN/art/*" || die "chmod on the box failed"

    rootx facts || die "the box's facts couldn't be read"
    printf '%s\n' "$RX_OUT" > "$OUT/facts-before.txt"
    log "$(printf '%s' "$RX_OUT" | sed 's/^/  /')"
    case "$RX_OUT" in *"bpftool: missing"*) HAVE_BPFTOOL=0; log "  note: bpftool is missing on the box: per-scope listings can't run (apt install linux-tools-\$(uname -r))" ;; esac
    case "$RX_OUT" in *"pins: present"*) die "refused: /sys/fs/bpf/k2 is there: run sudo /usr/local/libexec/k2-root-helper badge-unload on the box first" ;; esac
    if [ "$RESUME" = 0 ]; then
        case "$RX_OUT" in *"test workspace "*": present"*) die "refused: a test workspace (~$BOXUSER/kpack-ws-a or -b) is there from an earlier run (--resume, or --cleanup)" ;; esac
    fi

    if [ "$RESUME" = 1 ]; then rootx backup resume; else rootx backup; fi
    case "$RX_RC" in
        0) ;;
        10) die "refused: $BACKUP is there from an unfinished run (pass --resume, or --cleanup)" ;;
        *) die "the backup failed" ;;
    esac
    BACKUP_OURS=1
    rootx orig-helper-version
    ORIG_PROTOCOL="$(jfield "$(jline "$RX_OUT")" protocol || echo "?")"
    case "$ORIG_PROTOCOL" in
        ''|*[!0-9]*) [ "$RESUME" = 0 ] && ORIG_PROTOCOL="$(jfield "$(sed -n 's/^helper-version: //p' "$OUT/facts-before.txt")" protocol || echo "?")" ;;
    esac
    log "  the box's own root helper: protocol $ORIG_PROTOCOL"

    if [ "$RESUME" = 0 ]; then
        k2x k2 agent isolation layout status --json
        case "$(jfield "$(jline "$RX_OUT")" placing)" in true) ORIG_LAYOUT=on ;; false) ORIG_LAYOUT=off ;; *) ORIG_LAYOUT=unknown ;; esac
        rootx note "layout=$ORIG_LAYOUT"
    else
        rootx notes
        ORIG_LAYOUT="$(printf '%s' "$RX_OUT" | sed -n 's/^layout=//p' | head -1)"
        WS_IDS=" $(printf '%s' "$RX_OUT" | sed -n 's/^scopews=//p' | tr '\n' ' ')"
    fi
    log "  agent scopes at the start: ${ORIG_LAYOUT:-unknown}"

    daemon_instance
    rootx install-head "$RUN/art" || die "installing the head binaries failed"
    wait_ready "$INST" || die "the head daemon wasn't ready within $READY_WAIT s"
    rootx facts
    printf '%s\n' "$RX_OUT" > "$OUT/facts-head.txt"
    log "$(printf '%s' "$RX_OUT" | grep -E '^(k2 --version|helper-version|unit):' | sed 's/^/  head: /')"
    [ "$(jfield "$(printf '%s' "$RX_OUT" | sed -n 's/^helper-version: //p')" protocol)" -ge 23 ] 2>/dev/null \
        || die "the art's root helper doesn't answer protocol 23 or later"
    [ "$(jfield "$(printf '%s' "$RX_OUT" | sed -n 's/^helper-version: //p')" namespaces.agentbadge)" = true ] \
        || die "the art's root helper doesn't announce agentbadge"
    wait_helper head || die "the daemon hasn't picked up the head root helper within $HELPER_WAIT s"
}

# ── the checks ──────────────────────────────────────────────────────────

check1() {
    check_begin 1 "the setting off"
    kstatus 1-off
    if [ "$(kj setting)" = off ] && [ "$(kj row.state)" = off ]; then ok "status says off: $(kj row.message)"; else bad "status isn't off: setting=$(kj setting) row=$(kj row.state)"; fi
    if [ "$(kj status.on)" = true ] || [ "$(kj status.loaded)" = true ]; then bad "the helper says on=$(kj status.on) loaded=$(kj status.loaded)"; else ok "the helper's record: on=$(kj status.on) loaded=$(kj status.loaded)"; fi
    nothing_of_ours "1-off"
    rootx state-file
    case "$RX_OUT" in *'"on": true'*) bad "the helper's record file says on" ;; *) ok "the helper's record file: $(printf '%s' "$RX_OUT" | tail -1)" ;; esac
    covered "the pack verbs answer badge_off while off: helper row off_means_nothing_loads_and_the_verbs_answer_badge_off (T-S3)"
    note "C1's box checks 1-16 are out of scope here: they are run by C1's own box run (scripts/test/agent-terminal-devices-root.sh and its box checks)"
    check_end "status off; no /sys/fs/bpf/k2; no k2b_* program, link or cgroup copy"
}

check2() {
    check_begin 2 "the availability marker"
    k2x k2 agent isolation layout status --json
    if [ "$(jfield "$(jline "$RX_OUT")" placing)" = true ]; then
        k2tty k2 agent isolation layout off
        note "agent scopes were on: turned off for this check (they come back in check 3)"
    fi
    rootx marker off
    kswitch on
    if [ "$KS_RC" = 3 ] && printf '%s' "$RX_OUT" | grep -q 'not available'; then
        ok "without the marker, kernel on is refused as not available (exit 3)"
    else
        bad "without the marker, kernel on gave exit $KS_RC: $(printf '%s' "$RX_OUT" | tail -1)"
    fi
    kstatus 2-no-marker
    [ "$(kj status.on)" = true ] && bad "the helper says on after a refused on"
    rootx marker on || die "placing the marker failed"
    case "$RX_OUT" in *"root:root 644 regular"*) ok "marker placed: $(printf '%s' "$RX_OUT" | tail -1)" ;; *) bad "the marker isn't root:root 0644: $(printf '%s' "$RX_OUT" | tail -1)" ;; esac
    if kswitch on; then ok "with the marker, kernel on works (person check)"; else bad "with the marker, kernel on gave exit $KS_RC"; fi
    kstatus 2-on-scopes-off
    if [ "$(kj setting)" = on ] && [ "$(kj status.on)" = true ]; then ok "status says on"; else bad "status isn't on: setting=$(kj setting) on=$(kj status.on)"; fi
    if [ "$(kj status.loaded)" != true ] && [ "$(kj row.state)" = not_in_use ]; then
        ok "with agent scopes off: not in use (reason $(kj status.reason)): $(kj row.message)"
    else
        bad "with agent scopes off it should be not in use: row=$(kj row.state) loaded=$(kj status.loaded)"
    fi
    check_end "refused as not available without the marker (exit 3); on with it; not in use while agent scopes are off"
}

# Check 3's state, built where missing: the head helper, the marker, agent
# scopes, the socket block enforcing, the checks loaded, two fenced agents
# with one session each.
base_state() {
    ensure_head_helper
    ensure_marker
    ensure_layout_on
    ensure_sockblock
    if ! ensure_loaded "${C_N}-loaded"; then
        bad "the checks don't load: reason $(kj status.reason): $(kj row.message)"
        return 1
    fi
    ensure_agents
    sidx a >/dev/null || spawn_session a a
    sidx b >/dev/null || spawn_session b b
}

check3() {
    check_begin 3 "on: loaded, enrolled, the scopes, in-session rows"
    base_state || { check_end "-"; return; }
    kstatus 3-loaded
    [ "$(kj status.loaded)" = true ] && ok "loaded: $(kj row.message)" || bad "not loaded: $(kj row.message)"
    if [ "$(kj status.enrolled)" -ge 2 ] 2>/dev/null; then ok "enrolled $(kj status.enrolled)"; else bad "enrolled $(kj status.enrolled), want 2"; fi
    if [ "$(kj status.sessionChecksPassed)" -ge 2 ] 2>/dev/null; then ok "sessionChecksPassed $(kj status.sessionChecksPassed)"; else bad "sessionChecksPassed $(kj status.sessionChecksPassed), want >= 2"; fi
    [ "$(kj status.disagreements)" = 0 ] && ok "disagreements 0" || bad "disagreements $(kj status.disagreements)"
    bpf_listing 3-loaded
    if [ "$HAVE_BPFTOOL" = 1 ]; then
        local p missing=""
        for p in $PROGS; do has_name "$K2B_PROGS" "$p" || missing="$missing $p"; done
        [ -z "$missing" ] && ok "the 5 programs are loaded: $K2B_PROGS" || bad "programs missing:$missing (have: $K2B_PROGS)"
    else
        note "bpftool is missing: the program names can't be listed; the pins stand in"
    fi
    rootx pins-stat
    case "$(printf '%s' "$RX_OUT" | head -1)" in "root 700") ok "/sys/fs/bpf/k2 is root's, 0700" ;; *) bad "/sys/fs/bpf/k2 mode: $(printf '%s' "$RX_OUT" | head -1)" ;; esac
    local t n
    for t in a b; do
        scope_names "$(s_cg "$t")"; n="$SCOPE_NAMES"
        if [ "$n" = missing ]; then incomplete "bpftool is missing: the programs on session $t's scope can't be listed"
        elif has_name "$n" k2b_dev && has_name "$n" "$C1_PROG"; then ok "session $t's scope has k2b_dev and $C1_PROG: $n"
        else bad "session $t's scope: $n (want k2b_dev and $C1_PROG)"; fi
    done
    if [ "$HAVE_BPFTOOL" = 1 ]; then
        rootx ours-elsewhere
        printf '%s\n' "$RX_OUT" > "$OUT/bpftool/3-elsewhere.txt"
        if printf '%s' "$RX_OUT" | grep -q 'k2b_'; then bad "a k2b_ program outside the enrolled scopes: $(printf '%s' "$RX_OUT" | grep k2b_ | tr '\n' ' ')"
        else ok "nothing of ours on the slices, the daemon's, ptyd's or this login's cgroup"; fi
    fi
    # In-session rows (C1's device rule and the socket block also decide here).
    expect_probe a ownpty "" "$OPENED" "a: its own pty by name"
    expect_probe a open "$(s_tty b)" "$EPERM" "a: another session's pty"
    expect_probe a newpty "" "$EPERM" "a: a pty it made itself, reopened by name (T-A2 on the real scope)"
    local sock="$WS_A/.kpack/outside.sock"
    k2x listen-start "$sock" 900 "$WS_A/.kpack/outside.pid" "$WS_A/.kpack/outside.log" || bad "the outside listener didn't start"
    k2x outside connect "$sock"
    case "$(printf '%s' "$RX_OUT" | tail -1)" in $CONNECTED) ok "control: an outside connect to $sock works" ;; *) bad "control: an outside connect: $(printf '%s' "$RX_OUT" | tail -1)" ;; esac
    expect_probe a connect "$sock" "$REFUSED" "a: a socket outside its temp folder, bound by an outside process"
    expect_probe a hook "" "$HOOKOK" "a: its own hook (its cell socket)"
    expect_probe a ownsock "" "$CONNECTED" "a: a socket its own child binds in its TMPDIR"
    expect_probe b ownpty "" "$OPENED" "b: its own pty by name"
    expect_probe b open "$(s_tty a)" "$EPERM" "b: another session's pty"
    expect_probe b hook "" "$HOOKOK" "b: its own hook (its cell socket)"
    covered "T-A1 (the own pty left untagged needs a test build): root row badge_root_both_device_programs_on_one_scope_each_refuse"
    check_end "loaded (5 programs), enrolled $(kj status.enrolled), sessionChecksPassed $(kj status.sessionChecksPassed); k2b_dev and $C1_PROG on each enrolled scope, nothing elsewhere; in-session rows as wanted"
}

check4() {
    check_begin 4 "T-K12 (turned off and on with sessions running), T-K11 (daemon restart)"
    base_state || { check_end "-"; return; }
    # T-K12
    kswitch off || bad "kernel off gave exit $KS_RC"
    kstatus 4-off
    [ "$(kj status.on)" != true ] && ok "off: $(kj row.message)" || bad "still on after off"
    if rootx pins-absent; then ok "no pins after off"; else bad "pins after off"; fi
    local t
    for t in a b; do
        expect_probe "$t" ownpty "" "$OPENED" "$t (checks off): its own pty"
        expect_probe "$t" hook "" "$HOOKOK" "$t (checks off): its hook"
    done
    kswitch on || bad "kernel on gave exit $KS_RC"
    kstatus 4-on-again
    [ "$(kj status.loaded)" = true ] && ok "loaded again" || bad "not loaded again: $(kj row.message)"
    local without
    without="$(printf '%s' "$(kj row.lines)" | grep -Eo '[0-9]+ fenced session\(s\) run without them' | grep -Eo '^[0-9]+')"
    if [ "${without:-0}" -ge 2 ]; then ok "the running sessions count as without them: $without"; else bad "the running sessions don't count as without them: $(kj row.lines)"; fi
    for t in a b; do
        expect_probe "$t" hook "" "$HOOKOK" "$t (loaded again): its hook connects"
        expect_probe "$t" ownpty "" "$OPENED" "$t (loaded again): its own pty"
    done
    if spawn_session a4 a; then
        kstatus 4-new-session
        if [ "$(kj status.enrolled)" -ge 1 ] 2>/dev/null; then ok "the new session is enrolled (enrolled $(kj status.enrolled))"; else bad "the new session isn't enrolled (enrolled $(kj status.enrolled))"; fi
        local n
        scope_names "$(s_cg a4)"; n="$SCOPE_NAMES"
        if [ "$n" = missing ]; then incomplete "bpftool is missing: the new scope's programs can't be listed"
        elif has_name "$n" k2b_dev && has_name "$n" "$C1_PROG"; then ok "the new scope has k2b_dev and $C1_PROG"
        else bad "the new scope: $n"; fi
        expect_probe a4 ownpty "" "$OPENED" "a4: its own pty"
        expect_probe a4 hook "" "$HOOKOK" "a4: its hook"
    fi
    # T-K11
    local t0 old unit_before
    rootx now; t0="$(printf '%s' "$RX_OUT" | tail -1)"
    restart_daemon
    kstatus 4-after-restart
    [ "$(kj status.loaded)" = true ] && ok "still loaded after the restart" || bad "not loaded after the restart: $(kj row.message)"
    [ "$(kj status.disagreements)" = 0 ] && ok "disagreements 0 after the restart" || bad "disagreements $(kj status.disagreements) after the restart"
    for t in a b a4; do
        sidx "$t" >/dev/null || continue
        expect_probe "$t" ownpty "" "$OPENED" "$t (after the restart): the session survived, its own pty"
        expect_probe "$t" hook "" "$HOOKOK" "$t (after the restart): its hook"
    done
    rootx journal-since "$t0"
    printf '%s\n' "$RX_OUT" > "$OUT/4-journal.txt"
    local listed
    listed="$(printf '%s' "$RX_OUT" | sed -n 's/.*loaded; \([0-9]*\) running session hook socket(s) listed again.*/\1/p' | tail -1)"
    if [ -n "$listed" ] && [ "$listed" -ge "${#S_TAG[@]}" ]; then ok "the daemon log: $listed running session hook socket(s) listed again"
    else bad "the daemon log's listed-again line: '${listed:-none}' (want >= ${#S_TAG[@]})"; fi
    covered "a hook rebound by the failed-hold path: helper row allow_lists_the_hook_socket_and_a_rebind_replaces_the_old_entry and daemon row boot_follows_the_root_helper_not_the_setting_file (T-K11)"
    check_end "off and on with sessions running: they keep working, a new one is enrolled; after a restart the sessions survive, $listed hook socket(s) listed again, disagreements 0"
}

# break_part <tag> <reason key> <what>: after the part is broken: on, then
# status "on, not in use: <reason>", then the caller puts it back and a new
# fenced session still starts with C1's rule only.
part_on_expect() {
    kswitch on || bad "$1: kernel on gave exit $KS_RC"
    kstatus "5$1-broken"
    if [ "$(kj status.on)" = true ] && [ "$(kj status.loaded)" != true ] && [ "$(kj status.reason)" = "$2" ] && [ "$(kj row.state)" = not_in_use ]; then
        ok "$1 ($3): $(kj row.message)"
    else
        bad "$1 ($3): on=$(kj status.on) loaded=$(kj status.loaded) reason=$(kj status.reason), want on, not loaded, $2: $(kj row.message)"
    fi
}
part_session() { # a new fenced session with C1's rule only
    local tag="$1" n
    if spawn_session "$tag" a; then
        scope_names "$(s_cg "$tag")"; n="$SCOPE_NAMES"
        if [ "$n" = missing ]; then incomplete "bpftool is missing: session $tag's scope can't be listed"
        elif has_name "$n" "$C1_PROG" && ! has_name "$n" k2b_dev; then ok "session $tag started with C1's rule only: $n"
        else bad "session $tag's scope: $n (want $C1_PROG, no k2b_dev)"; fi
        expect_probe "$tag" ownpty "" "$OPENED" "$tag: its own pty"
    fi
}

check5() {
    check_begin 5 "break each part: as if off each time, no session refused"
    base_state || { check_end "-"; return; }
    # (a) a wrong hash: the bad-pin helper
    ensure_off 5a-before
    rootx install-helper "$RUN/art/k2-root-helper-bad-pin" || bad "5a: installing the bad-pin helper failed"
    part_on_expect a hash_mismatch "the bad-pin helper"
    ensure_head_helper
    part_session a5a
    ensure_off 5a-after
    # (b) kernel.unprivileged_bpf_disabled = 0 for a moment
    rootx unpriv
    local was
    was="$(printf '%s' "$RX_OUT" | tail -1)"
    if [ "$was" = 2 ]; then
        rootx unpriv set 0 || bad "5b: sysctl failed"
        part_on_expect b unprivileged_bpf_allowed "unprivileged_bpf_disabled=0"
        rootx unpriv restore
        [ "$(printf '%s' "$RX_OUT" | tail -1)" = "unprivileged_bpf_disabled=$was" ] && ok "5b: put back to $was" || bad "5b: not put back: $(printf '%s' "$RX_OUT" | tail -1)"
        part_session a5b
    else
        incomplete "5b skipped by design: kernel.unprivileged_bpf_disabled is $was (1 can't be lowered until a reboot; the part needs 2); not covered elsewhere"
    fi
    ensure_off 5b-after
    # (c) no BPF filesystem at /sys/fs/bpf for a moment: a small tmpfs over
    # it (the bpffs and every pin stay mounted underneath), never an unmount.
    if rootx bpffs-cover on; then
        part_on_expect c bpffs_missing "a tmpfs over /sys/fs/bpf"
        rootx bpffs-cover off
        case "$RX_OUT" in *"is now: bpf_fs"*) ok "5c: /sys/fs/bpf is the bpffs again" ;; *) die "5c: /sys/fs/bpf wasn't put back: $(printf '%s' "$RX_OUT" | tail -1)" ;; esac
        part_session a5c
    else
        incomplete "5c skipped by design: $(printf '%s' "$RX_OUT" | grep SKIP | tail -1); not covered elsewhere"
    fi
    ensure_off 5c-after
    covered "a renamed kernel function (a test build): root row badge_root_a_failed_load_leaves_nothing and helper row a_failed_load_unloads_and_records_why (attach_point_only_clone)"
    covered "a tiny tag array (a test build): root row badge_root_high_pty_numbers_and_churn (T-C10)"
    check_end "hash_mismatch, unprivileged_bpf_allowed and bpffs_missing each give on, not in use; a new fenced session starts with C1's rule each time"
}

check6() {
    check_begin 6 "off with live sessions and a k2b_dev copy (T-S10); the downgrade to 22 (T-S12)"
    base_state || { check_end "-"; return; }
    ensure_off 6-before
    spawn_session b6 b
    kswitch on || bad "kernel on gave exit $KS_RC"
    kstatus 6-loaded
    [ "$(kj status.loaded)" = true ] || bad "not loaded: $(kj row.message)"
    spawn_session a6 a
    local n copy_txt="with a k2b_dev copy on a test scope"
    if [ "$HAVE_BPFTOOL" = 0 ]; then
        copy_txt="no copy attached here (bpftool missing)"
        covered "a leftover k2b_dev copy (bpftool missing here): root row badge_root_load_passes_and_unload_leaves_nothing (T-S10)"
    elif sidx b6 >/dev/null; then
        # The pinned k2b_dev attached by hand on b6's scope (an unenrolled
        # test scope of ours): a copy the off must detach too.
        rootx cg-attach-dev "$(s_cg b6)"
        n="$(printf '%s' "$RX_OUT" | sed -n 's/^names: //p' | tail -1)"
        if has_name "$n" k2b_dev; then ok "a k2b_dev copy attached by hand on the test scope of b6: $n"; else bad "the k2b_dev copy didn't attach: $(printf '%s' "$RX_OUT" | tail -1)"; fi
    else
        bad "no test scope (session b6) for the k2b_dev copy"
    fi
    covered "a copy left unpinned by an earlier load: root row badge_root_load_passes_and_unload_leaves_nothing (T-S10)"
    kswitch off || bad "kernel off gave exit $KS_RC"
    kstatus 6-off
    [ "$(kj status.on)" != true ] && ok "off: $(kj row.message)" || bad "still on after off"
    nothing_of_ours "6-after-off"
    expect_probe a6 ownpty "" "$OPENED" "a6 (after off): its own pty"
    expect_probe a6 hook "" "$HOOKOK" "a6 (after off): its hook"
    # The downgrade: the box's own helper back.
    if [ "${ORIG_PROTOCOL:-?}" -lt 23 ] 2>/dev/null; then
        local before after
        rootx unit; before="$(printf '%s' "$RX_OUT" | tail -1)"
        rootx install-helper-orig || bad "putting back the box's own helper failed"
        if wait_helper old; then
            kstatus 6-helper-22
            case "$(kj helper)" in *"below protocol 23"*) ok "status: $(kj helper)" ;; *) bad "status after the downgrade: helper=$(kj helper)" ;; esac
        else
            bad "the daemon doesn't say the helper is below 23 within $HELPER_WAIT s"
        fi
        rootx unit; after="$(printf '%s' "$RX_OUT" | tail -1)"
        if [ "$before" = "$after" ] && [ "${after%% *}" = active ]; then ok "the daemon kept running ($after)"; else bad "the daemon changed: $before -> $after"; fi
        nothing_of_ours "6-helper-22"
    else
        bad "the box's own helper is protocol ${ORIG_PROTOCOL:-?}: no downgrade to 22 to run"
    fi
    covered "a downgrade with disable made to fail goes ahead: helper row a_rollback_unloads_the_checks_first_and_proceeds (T-S12)"
    check_end "off leaves zero k2b_* ($copy_txt) and the sessions run; with helper ${ORIG_PROTOCOL} the daemon keeps running and status says the helper doesn't serve the checks"
}

check7() {
    check_begin 7 "the named gate on the head, pack off and pack on"
    local hostpart="${HOST#*@}" gh
    gh="${GATE_HOST:-k2iso@$hostpart}"
    if [ -z "$GATE_JOB" ]; then
        log "  run from this Mac (the build once, then both runs through this script):"
        log "    K2_ISO_HOST=$gh K2_ISO_BUILD_ONLY=1 scripts/agent-isolation-kernel-gate.sh $COMMIT"
        log "    scripts/test/agent-kernel-checks-box.sh $HOST --art $ART --only 7 --gate-job <job id it printed>"
        log "  (the two runs it makes: K2_ISO_HOST=$gh K2_ISO_REUSE_JOB=<job> scripts/agent-isolation-kernel-gate.sh $COMMIT, with the checks off, then on)"
        bad "not run here: no --gate-job"
        check_end "-"
        return
    fi
    local gc="${GATE_COMMIT:-$COMMIT}"
    [ "$gc" != unknown ] || { bad "the art has no COMMIT: the gate needs the commit (or --gate-commit)"; check_end "-"; return; }
    [ "$gc" = "$COMMIT" ] || log "  the gate's commit: $gc (the art's: $COMMIT)"
    base_state || { check_end "-"; return; }
    local mode rc
    for mode in off on; do
        if [ "$mode" = off ]; then ensure_off "7-pack-off" || bad "the checks aren't off"; else ensure_loaded "7-pack-on" || bad "the checks aren't loaded"; fi
        log "  \$ K2_ISO_HOST=$gh K2_ISO_REUSE_JOB=$GATE_JOB scripts/agent-isolation-kernel-gate.sh $gc   (pack $mode)"
        (cd "$ROOT" && K2_ISO_HOST="$gh" K2_ISO_REUSE_JOB="$GATE_JOB" bash scripts/agent-isolation-kernel-gate.sh "$gc") \
            > "$OUT/gate-pack-$mode.log" 2>&1 </dev/null
        rc=$?
        logq "$(cat "$OUT/gate-pack-$mode.log")"
        if [ "$rc" = 0 ] && grep -qx 'isolation-kernel: ok.' "$OUT/gate-pack-$mode.log"; then ok "pack $mode: isolation-kernel: ok. (gate-pack-$mode.log)"
        else bad "pack $mode: the gate exited $rc: $(tail -1 "$OUT/gate-pack-$mode.log")"; fi
        # The runner's own line says what the kernel had loaded during the run.
        local before
        before="$(grep -m1 '^kernel checks (before the run):' "$OUT/gate-pack-$mode.log")"
        case "$mode:$before" in
            "off:"*"pins: none "*|"on:"*"programs in the kernel: k2b_"*) ok "pack $mode as the run saw it: ${before#kernel checks }" ;;
            *) bad "pack $mode, but the run saw: ${before:-no kernel checks line}" ;;
        esac
        # The gate's M1b bite moves the root helper aside for a moment; the
        # daemon answers from its last look until it looks again.
        wait_helper head || bad "the daemon hasn't seen the head root helper again within $HELPER_WAIT s after the gate"
    done
    kstatus 7-after
    check_end "the gate passed with the checks off and on (gate-pack-off.log, gate-pack-on.log)"
}

check8() {
    check_begin 8 "the marker removed while on; disable without it; the root-only unload"
    base_state || { check_end "-"; return; }
    kstatus 8-loaded
    [ "$(kj status.loaded)" = true ] || bad "not loaded at the start: $(kj row.message)"
    rootx marker off
    local start end now gone=0 took=""
    start="$(date +%s)"; end=$((start + TICK_WAIT))
    while :; do
        now="$(date +%s)"
        kstatus 8-poll
        if [ "$(kj status.loaded)" != true ] && rootx pins-absent; then gone=1; took=$((now - start)); break; fi
        [ "$now" -ge "$end" ] && break
        sleep 5
    done
    if [ "$gone" = 1 ]; then ok "unloaded ${took} s after the marker went (within $TICK_WAIT s): $(kj row.message)"
    else bad "still loaded $TICK_WAIT s after the marker went"; fi
    [ "$(kj row.state)" = not_available ] && ok "status says not available" || bad "status row after the marker went: $(kj row.state)"
    if kswitch off; then ok "kernel off works without the marker"; else bad "kernel off without the marker gave exit $KS_RC"; fi
    kstatus 8-off-no-marker
    [ "$(kj status.on)" != true ] && ok "the helper's record is off" || bad "the helper's record still on"
    # The root-only unload from a root shell.
    ensure_marker
    kswitch on || bad "kernel on gave exit $KS_RC"
    kstatus 8-before-unload
    [ "$(kj status.loaded)" = true ] || bad "not loaded before the root-only unload: $(kj row.message)"
    if rootx badge-unload; then ok "sudo /usr/local/libexec/k2-root-helper badge-unload from a root shell: $(printf '%s' "$RX_OUT" | grep -v '^+' | head -1)"
    else bad "badge-unload from a root shell: exit $RX_RC: $(printf '%s' "$RX_OUT" | tail -2 | tr '\n' ' ')"; fi
    nothing_of_ours "8-after-badge-unload"
    rootx state-file
    case "$RX_OUT" in *'"on": false'*) ok "the helper's record after badge-unload: $(printf '%s' "$RX_OUT" | tail -1)" ;; *) bad "the helper's record after badge-unload: $(printf '%s' "$RX_OUT" | tail -1)" ;; esac
    kstatus 8-after-unload
    [ "$(kj status.loaded)" != true ] && ok "status: $(kj row.message)" || bad "status still loaded after badge-unload"
    kswitch off
    covered "a downgrade to 22 with disable made to fail goes ahead with its log line: helper row a_rollback_unloads_the_checks_first_and_proceeds (T-S12)"
    check_end "unloaded ${took:-?} s after the marker went; off works without it; badge-unload from a root shell leaves nothing"
}

# ── the final step ──────────────────────────────────────────────────────

CLEAN_FAIL=0

cleanup() {
    IN_CLEANUP=1
    log ""
    log "== final step: put the box back"
    k2x listen-stop "$WS_A/.kpack/outside.pid"
    k2tty k2 agent isolation kernel off
    if ! rootx pins-absent; then
        # The root-only unload needs a protocol-23 helper.
        rx "test -x $RUN/art/k2-root-helper" && rootx install-helper "$RUN/art/k2-root-helper"
        rootx badge-unload
        rootx pins-absent || { log "  /sys/fs/bpf/k2 is still there"; CLEAN_FAIL=1; }
    fi
    local x stamp
    stamp="$(date -u +%Y%m%dT%H%M%SZ)"
    # By the folder: a handle retired by an earlier run is never reused, so a
    # later hire of kpack-a gets another handle and the name no longer finds it.
    for x in a b; do
        k2x k2 agent retire "$BOXHOME/kpack-ws-$x" --archive-to "/tmp/k2-kpack-retired-$stamp" --force
    done
    k2x k2 agent list
    if printf '%s' "$RX_OUT" | grep -Eq 'kpack-ws-[ab]([[:space:]]|$)'; then
        log "  a test agent is still registered: $(printf '%s' "$RX_OUT" | grep -E 'kpack-ws-[ab]([[:space:]]|$)' | tr '\n' ' ')"
        CLEAN_FAIL=1
    fi
    rootx notes
    WS_IDS="$(printf '%s\n' $WS_IDS $(printf '%s' "$RX_OUT" | sed -n 's/^scopews=//p') | sort -u | tr '\n' ' ')"
    if [ -z "$ORIG_LAYOUT" ] || [ "$ORIG_LAYOUT" = unknown ]; then
        ORIG_LAYOUT="$(printf '%s' "$RX_OUT" | sed -n 's/^layout=//p' | head -1)"
    fi
    # shellcheck disable=SC2086 # one word per workspace id
    [ -n "${WS_IDS// /}" ] && rootx stop-scopes $WS_IDS
    if [ "$ORIG_LAYOUT" != on ]; then
        k2tty k2 agent isolation layout off || { log "  agent scopes didn't go back off (exit $RX_RC): $(printf '%s' "$RX_OUT" | head -1 | cut -c1-200)"; CLEAN_FAIL=1; }
    fi
    rootx unpriv restore
    rootx bpffs-cover off
    rootx cleanup-files || CLEAN_FAIL=1
    rootx rmws "$WS_A" "$WS_B"
    daemon_instance
    if rootx restore; then
        wait_ready "$INST" || { log "  the restored daemon wasn't ready within $READY_WAIT s"; CLEAN_FAIL=1; }
    else
        CLEAN_FAIL=1
    fi
    rootx compare
    local cmp_rc=$RX_RC
    printf '%s\n' "$RX_OUT" > "$OUT/compare.txt"
    log "$(printf '%s' "$RX_OUT" | grep -E '^(MATCH|DIFFER) ' | sed 's/^/  /')"
    if [ "$cmp_rc" = 0 ]; then
        rootx drop-backup
        log "  every recorded file matches: the backup is removed"
    else
        CLEAN_FAIL=1
        log "  a recorded file differs: the backup stays at $BACKUP on the box"
    fi
    # Independent of the file compare: nothing of the run may be left by name.
    # shellcheck disable=SC2086 # one word per workspace id
    rootx leftovers kpack $WS_IDS
    printf '%s\n' "$RX_OUT" > "$OUT/leftovers.txt"
    log "$(printf '%s' "$RX_OUT" | grep -E '^(LEFTOVER|no leftovers|[0-9]+ leftover)' | sed 's/^/  /')"
    [ "$RX_RC" = 0 ] || { log "  something of the run is still on the box (leftovers.txt)"; CLEAN_FAIL=1; }
    rootx facts && printf '%s\n' "$RX_OUT" > "$OUT/facts-after.txt"
    if printf '%s' "$RX_OUT" | grep -q '^test workspace .*: present'; then
        log "  a test workspace is still there after the final step (see facts-after.txt)"
        CLEAN_FAIL=1
    fi
    rx "sudo -n rm -rf $RUN"
}

on_exit() {
    local rc=$?
    trap - EXIT INT TERM
    if [ "$C_OPEN" = 1 ]; then bad "the run stopped during this check (exit $rc)"; check_end "-"; fi
    if [ "$BACKUP_OURS" = 1 ]; then
        if [ "$KEEP" = 1 ]; then
            log ""
            log "--keep: the box is as the run left it; put it back with: $0 $HOST --cleanup"
        else
            cleanup
        fi
    fi
    log ""
    log "== summary"
    if [ -s "$CHECKS" ]; then sed 's/^/  /' "$CHECKS" | tee -a "$LOG"; fi
    local code=0
    if [ "$FATAL" = 1 ] || [ "$ANY_FAIL" = 1 ] || [ "$CLEAN_FAIL" = 1 ]; then code=1; fi
    [ "$rc" = 0 ] || [ "$code" = 1 ] || code="$rc"
    [ "$CLEAN_FAIL" = 1 ] && log "  the final step didn't put everything back (see compare.txt)"
    log "  artifacts in $OUT"
    rm -rf "$tmp"
    exit "$code"
}

# ── main ────────────────────────────────────────────────────────────────

if [ -n "$BUILD_REV" ]; then
    sha="$(git -C "$ROOT" rev-parse --verify "$BUILD_REV^{commit}")" || { echo "unknown commit $BUILD_REV" >&2; exit 2; }
    echo "== build the box binaries on K2 Compute (ubuntu@24.04, ${sha:0:12})" | tee -a "$LOG"
    if ! k2 compute run --sha "$sha" --distro ubuntu@24.04 --needs cmake@3 --cpus 8 --mem 28G \
        --stall-timeout off --artifact "$OUT_REL/*" \
        -- bash scripts/test/agent-kernel-checks-box.sh --build-job 2>&1 </dev/null | tee "$OUT/build.log"; then
        echo "FATAL: the build job didn't run or failed" >&2
        exit 1
    fi
    job="$(sed -n -E 's/^\[k2 compute\] job ([0-9a-f]+) on .*/\1/p' "$OUT/build.log" | head -1)"
    [ -n "$job" ] || { echo "FATAL: no job id in the build output" >&2; exit 1; }
    grep -q '^box-bins: built$' "$OUT/build.log" || { echo "FATAL: the build job $job didn't finish" >&2; exit 1; }
    mkdir -p "$OUT/fetched"
    k2 compute fetch "$job" --out "$OUT/fetched" --over-relay </dev/null || { echo "FATAL: fetching job $job failed" >&2; exit 1; }
    ART="$(dirname "$(find "$OUT/fetched" -name k2-root-helper-bad-pin -type f | head -1)")"
    [ -f "$ART/k2-daemon" ] || { echo "FATAL: the fetched artifacts lack the box binaries" >&2; exit 1; }
    echo "$sha" > "$ART/COMMIT"
fi

if [ -n "$ART" ]; then
    ART="$(cd "$ART" && pwd)" || exit 2
    [ -f "$ART/COMMIT" ] && COMMIT="$(head -1 "$ART/COMMIT" | tr -d '[:space:]')"
    [ -n "$COMMIT" ] || COMMIT=unknown
fi

{
    if [ "$CLEANUP_ONLY" = 1 ]; then
        echo "commit: (the final step only)"
    else
        echo "commit: $COMMIT$( [ "$COMMIT" = unknown ] && echo ' (no COMMIT file in the art)')"
    fi
    echo "box: $HOST · run $STAMP UTC · art: ${ART:-none} · only: ${ONLY:-all}"
} > "$LOG.head"
[ -s "$LOG" ] && cat "$LOG" >> "$LOG.head"
mv "$LOG.head" "$LOG"
cat "$LOG"

trap on_exit EXIT
trap 'exit 130' INT TERM

if [ "$CLEANUP_ONLY" = 1 ]; then
    write_box_files "$tmp/box"
    rx "sudo -n test -d $BACKUP" || { log "no backup at $BACKUP on the box: nothing to put back"; exit 1; }
    rx "sudo -n rm -rf $RUN && mkdir -p $RUN && chmod 0755 $RUN" || die "can't make $RUN on the box"
    scp -q "${SSH_OPTS[@]}" "$tmp/box/boxroot.sh" "$tmp/box/boxk2.sh" "$tmp/box/probe.py" "$tmp/box/listen.py" "$HOST:$RUN/" >> "$LOG" 2>&1 || die "copying the box files failed"
    rx "chmod 0755 $RUN/*"
    rootx notes
    ORIG_LAYOUT="$(printf '%s' "$RX_OUT" | sed -n 's/^layout=//p' | head -1)"
    BACKUP_OURS=1
    exit 0
fi

step0
for n in 1 2 3 4 5 6 7 8; do
    want "$n" && "check$n"
done
exit 0
