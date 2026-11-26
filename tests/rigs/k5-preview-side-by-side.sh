#!/usr/bin/env bash
# Side-by-side rig (K5 preview, k5-debut-readiness section 5): a K2 daemon
# and a K5 Preview daemon up on ONE Mac under one user home, sharing no
# path, port, launchd label or keychain service. Written for a Mac mini
# compute node, run through K2 Compute as the slot's user:
#
#   k2 compute run --sha <sha> --os macos --cpus 7 --mem 12G -- \
#     env K5_PREVIEW_RIG_GO=1 K5_PREVIEW_RIG_HOSTS="<mini> ..." \
#       bash tests/rigs/k5-preview-side-by-side.sh <K2.app> <"K5 Preview.app">
#
# K5_PREVIEW_RIG_HOSTS: the LocalHostNames of the test minis, space apart
# (machine names are kept out of the repo). Any other host is refused, so
# the rig never runs on the owner's own Mac or the release Mac.
# It never touches the real ~/.k2 or the login keychain's K2 items: both
# daemons run with HOME set to a throwaway folder and a clean environment
# (no K2_* or K5_* from the job). The apps are signed builds (the preview
# from scripts/brand/k5-preview-build.sh); the rig installs neither.
#
# Fails loudly: every check prints what it found, and the first broken one
# stops the run with exit 1. No skips: a tool the rig needs (lsof, curl,
# launchctl, security) missing is a failure.
set -euo pipefail

say() { echo "k5-preview-rig: $*"; }
die() { echo "k5-preview-rig: FAIL: $*" >&2; exit 1; }

[ "${K5_PREVIEW_RIG_GO:-}" = 1 ] || die "set K5_PREVIEW_RIG_GO=1 (a mini through K2 Compute only)"
[ "$(uname -s)" = Darwin ] || die "a macOS rig"
host="$(scutil --get LocalHostName 2>/dev/null || hostname -s)"
[ -n "${K5_PREVIEW_RIG_HOSTS:-}" ] || die "set K5_PREVIEW_RIG_HOSTS to the test minis' LocalHostNames"
on_rig_host=0
for h in $K5_PREVIEW_RIG_HOSTS; do
    [ "$host" = "$h" ] && on_rig_host=1
done
[ "$on_rig_host" = 1 ] || die "unknown host $host: run it on a test mini named in K5_PREVIEW_RIG_HOSTS"
for t in lsof curl launchctl security plutil; do
    command -v "$t" >/dev/null || die "needs $t"
done

K2_APP="${1:-}"; PREVIEW_APP="${2:-}"
[ -d "$K2_APP" ] && [ -d "$PREVIEW_APP" ] || die "usage: $0 <K2.app> <K5 Preview.app>"
plist_id() { /usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$1/Contents/Info.plist"; }
[ "$(plist_id "$K2_APP")" = dev.k2.app ] || die "$K2_APP is not dev.k2.app"
[ "$(plist_id "$PREVIEW_APP")" = dev.k5.preview.app ] || die "$PREVIEW_APP is not dev.k5.preview.app"
daemon_of() { # the helper app is "<product> Daemon.app"
    local d; for d in "$1"/Contents/Helpers/*" Daemon.app"; do printf '%s/Contents/MacOS/k2-daemon' "$d"; return; done
}
K2_DAEMON="$(daemon_of "$K2_APP")"; PV_DAEMON="$(daemon_of "$PREVIEW_APP")"
[ -x "$K2_DAEMON" ] && [ -x "$PV_DAEMON" ] || die "no daemon in one of the apps"

RIG="$(mktemp -d "${TMPDIR:-/tmp}/k5-preview-rig.XXXXXX")"
H="$RIG/home"; mkdir -p "$H/Library/LaunchAgents"
UID_N="$(id -u)"
K2_HOME="$H/.k2"; PV_HOME="$H/.k5-preview"
K2_LABELS="dev.k2.daemon dev.k2.menubar dev.k2.heartbeat dev.k2.deskd dev.k2.claude-auth"
PV_LABELS="dev.k5.preview.daemon dev.k5.preview.menubar dev.k5.preview.heartbeat dev.k5.preview.deskd dev.k5.preview.claude-auth"
K2_SERVICES="dev.k2.vault dev.k2.connect.account dev.k2.connect.host-token dev.k2.connect.host-password dev.k2.voice.device"
PV_SERVICES="dev.k5.preview.vault dev.k5.preview.connect.account dev.k5.preview.connect.host-token dev.k5.preview.connect.host-password dev.k5.preview.voice.device"
K2_FIXED="38471 38472 38473 38474"; PV_FIXED="38571 38572 38573 38574"
pids=()
cleanup() {
    for p in "${pids[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null || true; done
    # Labels the daemons may have bootstrapped into this user's gui domain:
    # only the rig's own (both brands'), never anything else.
    for l in $K2_LABELS $PV_LABELS; do
        [ -f "$H/Library/LaunchAgents/$l.plist" ] && launchctl bootout "gui/$UID_N/$l" 2>/dev/null || true
    done
}
trap cleanup EXIT

# Keychain items of each service as they are before the run: the rig only
# reads them (find-generic-password, no -w), and checks after that the
# preview created none under K2's names and K2 none under the preview's.
kc_state() { for s in "$@"; do security find-generic-password -s "$s" >/dev/null 2>&1 && echo "$s yes" || echo "$s no"; done; }
kc_before_k2="$(kc_state $K2_SERVICES)"; kc_before_pv="$(kc_state $PV_SERVICES)"

start() { # <daemon> <log>: clean env, the rig's HOME, in the background; sets LAST_PID
    env -i HOME="$H" USER="$(id -un)" LOGNAME="$(id -un)" PATH=/usr/bin:/bin:/usr/sbin:/sbin TMPDIR="$RIG/tmp" \
        K2_HOOK_INSTALL=0 "$1" >"$2" 2>&1 &
    LAST_PID="$!"; pids+=("$LAST_PID")
}
wait_ready() { # <home> <pid> <name>
    local i port
    for i in $(seq 1 120); do
        kill -0 "$2" 2>/dev/null || die "$3 exited during boot: $(tail -20 "$RIG/$3.log")"
        if [ -f "$1/daemon.port" ]; then
            port="$(cat "$1/daemon.port")"
            curl -fsS -m 2 "http://127.0.0.1:$port/boot-status" >/dev/null 2>&1 && { echo "$port"; return 0; }
        fi
        sleep 1
    done
    die "$3 not ready in 120 s"
}
listening() { lsof -nP -a -p "$1" -iTCP -sTCP:LISTEN -Fn 2>/dev/null | sed -n 's/^n.*:\([0-9]*\)$/\1/p' | sort -un; }
tree() { (cd "$H" && find . -mindepth 1 -not -path './.k2/*' -not -path './.k5-preview/*' -not -path './Library/Caches/*' -not -path './Library/Logs/*' | sort); }
mkdir -p "$RIG/tmp"

# ── 1. The preview alone: it writes only its own home ──────────────────
say "starting the preview daemon alone (HOME=$H)"
start "$PV_DAEMON" "$RIG/preview.log"; pv_pid="$LAST_PID"
pv_port="$(wait_ready "$PV_HOME" "$pv_pid" preview)"
[ ! -e "$K2_HOME" ] || die "the preview created $K2_HOME"
[ ! -e "$H/.k5" ] || die "the preview created ~/.k5 (the debut's takeover refuses an existing one)"
outside="$(tree | grep -vE '^\./(\.k5-preview|Library|Library/LaunchAgents|Library/Caches|Library/Logs)$' | grep -vE '^\./Library/LaunchAgents/dev\.k5\.preview\.[a-z-]+\.plist$' || true)"
[ -z "$outside" ] || die "the preview wrote outside its home: $outside"
[ ! -e "$H/.claude/settings.json" ] || die "the preview installed agent hooks (~/.claude/settings.json)"
say "preview up on $pv_port, writing only ~/.k5-preview"

# ── 2. K2 beside it ─────────────────────────────────────────────────────
say "starting the K2 daemon beside it"
start "$K2_DAEMON" "$RIG/k2.log"; k2_pid="$LAST_PID"
k2_port="$(wait_ready "$K2_HOME" "$k2_pid" k2)"
[ "$k2_port" != "$pv_port" ] || die "both daemons on port $k2_port"
curl -fsS -m 2 "http://127.0.0.1:$pv_port/boot-status" >/dev/null || die "the preview stopped answering once K2 started"

# Ports: none shared, and neither on the other's fixed ports.
k2_ports="$(listening "$k2_pid")"; pv_ports="$(listening "$pv_pid")"
say "K2 listens on: $(echo $k2_ports)"; say "preview listens on: $(echo $pv_ports)"
shared="$(comm -12 <(echo "$k2_ports") <(echo "$pv_ports") | tr '\n' ' ')"
[ -z "${shared// /}" ] || die "shared ports: $shared"
for p in $K2_FIXED; do grep -qx "$p" <<<"$pv_ports" && die "the preview holds K2's fixed port $p"; done
for p in $PV_FIXED; do grep -qx "$p" <<<"$k2_ports" && die "K2 holds the preview's fixed port $p"; done

# Paths: each home is its own; no LaunchAgent of one brand's in the other's name.
[ "$(cd "$K2_HOME" && pwd -P)" != "$(cd "$PV_HOME" && pwd -P)" ] || die "one home for both"
for f in "$H"/Library/LaunchAgents/*.plist; do
    [ -e "$f" ] || continue
    l="$(basename "$f" .plist)"
    case " $K2_LABELS $PV_LABELS " in *" $l "*) ;; *) die "a LaunchAgent of neither brand: $l" ;; esac
    label_in="$(plutil -extract Label raw "$f")"
    [ "$label_in" = "$l" ] || die "$f holds label $label_in"
    prog="$(plutil -extract ProgramArguments.0 raw "$f" 2>/dev/null || plutil -extract Program raw "$f")"
    case "$l" in
        dev.k5.preview.*) case "$prog" in "$PREVIEW_APP"*|"$PV_HOME"*) ;; *) die "$l runs $prog, not the preview's" ;; esac ;;
        dev.k2.*) case "$prog" in "$K2_APP"*|"$K2_HOME"*) ;; *) die "$l runs $prog, not K2's" ;; esac ;;
    esac
done
# launchd: the gui domain lists no preview label running K2's program, and
# the reverse (checked through the plists above); print what is loaded.
launchctl print "gui/$UID_N" 2>/dev/null | grep -oE '(dev\.k2|dev\.k5\.preview)\.[a-z-]+' | sort -u | sed 's/^/k5-preview-rig: loaded: /' || true

# ── 3. Stopping one leaves the other ────────────────────────────────────
say "stopping the preview through its own command"
env -i HOME="$H" PATH=/usr/bin:/bin "$PREVIEW_APP/Contents/MacOS/k5-cli" daemon stop >"$RIG/pv-stop.log" 2>&1 || true
for i in $(seq 1 30); do kill -0 "$pv_pid" 2>/dev/null || break; sleep 1; done
curl -fsS -m 2 "http://127.0.0.1:$k2_port/boot-status" >/dev/null || die "stopping the preview stopped K2: $(cat "$RIG/pv-stop.log")"
kill -0 "$k2_pid" 2>/dev/null || die "K2's daemon is gone after the preview's stop"
kill "$pv_pid" 2>/dev/null || true

# ── 4. Keychain: neither touched the other's services ───────────────────
[ "$(kc_state $K2_SERVICES)" = "$kc_before_k2" ] || die "K2's keychain items changed while the preview ran: $(kc_state $K2_SERVICES)"
kc_after_pv="$(kc_state $PV_SERVICES)"
say "preview keychain services before: $(echo $kc_before_pv); after: $(echo $kc_after_pv)"
for s in $K2_SERVICES; do
    grep -q "$s" "$RIG/preview.log" && die "the preview's log names K2's keychain service $s"
done
for l in $K2_LABELS; do
    grep -qE "(^|[^a-z0-9.-])$l([^a-z0-9.-]|$)" "$RIG/preview.log" && die "the preview's log names K2's launchd label $l"
done

say "ok: K2 ($k2_port) and K5 Preview ($pv_port) side by side, no shared path, port, label or keychain service"
