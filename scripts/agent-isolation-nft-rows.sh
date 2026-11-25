#!/usr/bin/env bash
# Agent Isolation M2, the agents table's stage 1 (log-only): the box rows.
# Design rev 3.1 (design-agent-isolation-m2-b4-nftables, "nftables"), root
# helper protocol 20 (`agents nft apply|remove|status`), the daemon's hook
# (k2-daemon agent_isolation_nft).
#
# Isolation test boxes only (written for Ubuntu 24.04, nft 1.0.9, kernel
# 6.8). Run as the test daemon's user (the one with sudo), from a checkout:
#   scripts/agent-isolation-nft-rows.sh <artifact-dir> <helper-dir>
# <artifact-dir>: k2-daemon, k2-ptyd, k2 (the test build); <helper-dir>:
# k2-root-helper and install-root-helper.sh from the same tree (protocol 20).
# env:
#   K2_ISO_UNIT     the test daemon's unit (k2iso-daemon.service)
#   K2_ISO_PERSIST  its persist dir (~/iso-persist: bin/, home/)
#   K2_NFT_ROWS_HELPER19  optional: a protocol-19 k2-root-helper (agentscope,
#                   no agentnft) for row 7b; without it row 7b uses the
#                   box's own helper as it was before this script
#   K2_NFT_ROWS_INVENTORY_SECS  how long row 8 records (300)
#
# What it touches, and puts back at exit (trap):
#   - the root helper, daemon.toml and sudoers: recorded first (sha256 and a
#     copy under /root/pre-nft-rows-<stamp>), the test build installed for
#     the test unit, the recorded files put back byte for byte;
#   - the test user's `inet k2agents_<uid>` table and the helper's record
#     of it (/var/lib/k2-root-helper/agents-nft-<uid>.json): removed (one
#     table and record per daemon user: the box's own K2's, if any, is
#     never touched);
#   - the test unit's drop-in zz-k2-nft-rows.conf (row 7a): removed;
#   - its own listeners (TCP and UDP on free ports) and probe units: ended.
# It never stops, restarts or reconfigures the box's own K2
# (k2-daemon.service, user k2); its main pid is printed before and after.
# Row 6 stops and starts k2agents-open.slice: on a box where another K2
# places open agent scopes, those sessions would end. The table matches the
# test daemon's uid only, so the box's own K2 traffic never meets it.
#
# Prerequisite: agent scopes on for the test daemon. The script asks
# `k2 agent isolation layout on` once (as helper-rows R2 does) and stops at
# row 0 if scopes still aren't placed.
#
# Each row prints one line: `row <n>: PASS — …` or `row <n>: FAIL — …`; the
# last line counts them. Exit 0 only when every row passed. What a row
# checks is in its comment.
set -uo pipefail
dir="$(cd "${1:?usage: $0 <artifact-dir> <helper-dir>}" && pwd)"
hdir="$(cd "${2:?usage: $0 <artifact-dir> <helper-dir>}" && pwd)"
unit="${K2_ISO_UNIT:-k2iso-daemon.service}"
persist="${K2_ISO_PERSIST:-$HOME/iso-persist}"
inv_secs="${K2_NFT_ROWS_INVENTORY_SECS:-300}"
user="$(id -un)"
uid="$(id -u)"
gid="$(id -g)"
helper=/usr/local/libexec/k2-root-helper
toml=/etc/k2-root-helper/daemon.toml
sudoers=/etc/sudoers.d/k2-root-helper
table="k2agents_$uid"
record="/var/lib/k2-root-helper/agents-nft-$uid.json"
dropin_dir="/etc/systemd/system/$unit.d"
dropin="$dropin_dir/zz-k2-nft-rows.conf"
stamp="$(date -u +%Y%m%dT%H%M%SZ)"
backup="/root/pre-nft-rows-$stamp"
work="$(mktemp -d -t k2-nft-rows-XXXXXX)"
passed=0
failed=0
first_line() { tr '\n' ' ' | cut -c1-400; }
row() {
    local n="$1" ok="$2"
    shift 2
    if [ "$ok" = 0 ]; then
        passed=$((passed + 1))
        echo "row $n: PASS — $*"
    else
        failed=$((failed + 1))
        echo "row $n: FAIL — $*"
    fi
}
k2c() { HOME="$persist/home" XDG_RUNTIME_DIR="$persist/home/xdg" "$persist/bin/k2" "$@"; }
sums() { sudo sha256sum "$helper" "$toml" "$sudoers" 2>&1 | awk '{print $1}' | tr '\n' ' '; }
box_k2_pid() { systemctl show -p MainPID --value k2-daemon.service 2>/dev/null; }
port() { cat "$persist/home/.k2/daemon.port" 2>/dev/null; }
boot_status() { curl -s "http://127.0.0.1:$(port)/boot-status"; }
jq_py() { python3 -c "import json,sys; v=json.load(sys.stdin); $1"; }

for t in nft python3 curl journalctl systemd-run setpriv ss; do
    command -v "$t" >/dev/null || { echo "missing tool: $t" >&2; exit 2; }
done

# ── record, install, and put back at exit ───────────────────────────────
box_pid_before="$(box_k2_pid)"
before="$(sums)"
echo "box: $(uname -r) · $(nft --version 2>&1 | head -1) · the box's own k2-daemon.service pid $box_pid_before"
echo "helper before: $(sudo "$helper" helper version 2>/dev/null | jq_py 'print(v.get("build"), "agentnft:", v["namespaces"].get("agentnft"))') · sha256 $before"
sudo mkdir -p "$backup" && sudo cp -p "$helper" "$backup/helper.bin" && sudo cp -p "$toml" "$backup/daemon.toml" && sudo cp -p "$sudoers" "$backup/sudoers" || { echo "backup failed" >&2; exit 1; }
listener_pid=""
restore() {
    [ -n "$listener_pid" ] && sudo kill "$listener_pid" 2>/dev/null
    for u in $(systemctl list-units --plain --no-legend 'k2-agent-nftrows*' 'k2-nft-rows-*' 2>/dev/null | awk '{print $1}'); do
        sudo systemctl stop "$u" 2>/dev/null
    done
    sudo systemctl --machine="$user@" --user stop 'k2-nft-rows-*' 2>/dev/null
    sudo rm -f "$dropin"
    sudo systemctl daemon-reload
    sudo systemctl stop "$unit" 2>/dev/null
    sudo systemctl kill --signal=KILL "$unit" 2>/dev/null
    sudo nft delete table inet "$table" 2>/dev/null
    sudo rm -f "$record"
    sudo cp -p "$backup/helper.bin" "$helper"
    sudo cp -p "$backup/daemon.toml" "$toml"
    sudo cp -p "$backup/sudoers" "$sudoers"
    after="$(sums)"
    echo "restored: sha256 $after · $([ "$after" = "$before" ] && echo identical || echo DIFFERENT) · table $(sudo nft list table inet "$table" >/dev/null 2>&1 && echo STILL-THERE || echo gone) · the box's own k2-daemon.service pid $(box_k2_pid) (before: $box_pid_before) $(systemctl is-active k2-daemon.service)"
    rm -rf "$work"
}
trap restore EXIT

out="$(sudo bash "$hdir/install-root-helper.sh" --file "$hdir/k2-root-helper" --user "$user" --unit "$unit" --scope system --allow-downgrade 2>&1 | tail -3 | first_line)"
echo "test helper installed for $user/$unit: $out · $(sudo "$helper" helper version 2>/dev/null | jq_py 'print(v.get("build"), "protocol", v.get("protocol"), "agentnft:", v["namespaces"].get("agentnft"))')"
for f in k2-daemon k2-ptyd k2; do
    install -m 0755 "$dir/$f" "$persist/bin/$f.new" && mv -f "$persist/bin/$f.new" "$persist/bin/$f"
done

# start_daemon [start|restart]: the unit (re)started, then wait until it is
# ready and has reported its agents table.
start_daemon() {
    rm -f "$persist/home/.k2/daemon.port" "$persist/home/.k2/daemon.ready"
    sudo systemctl "${1:-start}" "$unit"
    for _ in $(seq 1 120); do
        [ -n "$(port)" ] && boot_status | grep -q '"ready"' && break
        sleep 1
    done
    # The table is applied on its own thread once the port is known.
    for _ in $(seq 1 30); do
        boot_status | jq_py 'n=v.get("agentIsolation",{}).get("nft",{}); sys.exit(0 if n.get("applied") or n.get("state")=="off" else 1)' 2>/dev/null && return 0
        sleep 1
    done
    echo "the test daemon did not get ready (or never reported its agents table)" >&2
    return 1
}
restart_daemon() { start_daemon restart; }
full_restart() { sudo systemctl kill --signal=KILL "$unit" 2>/dev/null; sudo systemctl stop "$unit" 2>/dev/null; start_daemon; }
nft_boot() { boot_status | jq_py 'print(json.dumps(v["agentIsolation"]["nft"]))'; }
nft_layout() { k2c agent isolation layout status --json 2>/dev/null | jq_py 'print(json.dumps(v.get("nft")))'; }
state_of() { jq_py 'print(v.get("state"))'; }
listing() { sudo nft list table inet "$table" 2>&1; }
counter() { sudo nft list counter inet "$table" "$1" 2>/dev/null | sed -n 's/.*packets \([0-9]*\).*/\1/p' | head -1; }

full_restart || exit 1

# ── row 0: scopes placed (the table applies only then) ──────────────────
placing() { k2c agent isolation layout status --json 2>/dev/null | jq_py 'sys.exit(0 if v.get("placing") else 1)'; }
if ! placing; then
    echo "scopes are off: layout on → $(k2c agent isolation layout on --json < /dev/null 2>&1 | first_line)"
    full_restart || exit 1
fi
placing
r=$?
row 0 "$r" "agent scopes placed for $unit: $(k2c agent isolation layout status 2>&1 | first_line)"
[ "$r" = 0 ] || exit 1

# ── probes and listeners ────────────────────────────────────────────────
# probe.py <tcp|udp> <host> <port>: prints "<source port> <outcome>":
# ok/sent, refused, timeout, eperm (the kernel's answer to a drop in
# OUTPUT), or error:<errno>.
cat >"$work/probe.py" <<'PY'
import errno, socket, sys
proto, host, port = sys.argv[1], sys.argv[2], int(sys.argv[3])
fam = socket.AF_INET6 if ":" in host else socket.AF_INET
any_addr = "::" if fam == socket.AF_INET6 else "0.0.0.0"
s = socket.socket(fam, socket.SOCK_STREAM if proto == "tcp" else socket.SOCK_DGRAM)
s.settimeout(3)
if proto == "udp":
    s.setsockopt(socket.SOL_SOCKET, socket.SO_BROADCAST, 1)
s.bind((any_addr, 0))
sport = s.getsockname()[1]
dns = b"\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x07example\x03com\x00\x00\x01\x00\x01"
try:
    if proto == "tcp":
        s.connect((host, port))
        r = "ok"
    else:
        s.sendto(dns if port == 53 else b"k2agents-nft-row", (host, port))
        r = "sent"
except socket.timeout:
    r = "timeout"
except ConnectionRefusedError:
    r = "refused"
except PermissionError:
    r = "eperm"
except OSError as e:
    r = "error:%s" % errno.errorcode.get(e.errno, e.errno)
print(sport, r)
PY
cat >"$work/listen.py" <<'PY'
import socket, sys, threading
def tcp(p):
    s = socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1); s.bind(("0.0.0.0", p)); s.listen(64)
    while True:
        c, _ = s.accept(); c.close()
def udp(p):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM); s.bind(("0.0.0.0", p))
    while True:
        s.recvfrom(2048)
for p in map(int, sys.argv[1:]):
    threading.Thread(target=tcp, args=(p,), daemon=True).start()
    threading.Thread(target=udp, args=(p,), daemon=True).start()
threading.Event().wait()
PY
chmod 0755 "$work" && chmod 0644 "$work/probe.py" "$work/listen.py"
free_port() { # <lo> <hi>: the first port with no TCP or UDP listener
    local p
    for p in $(seq "$1" "$2"); do
        ss -Htuln "sport = :$p" | grep -q . || { echo "$p"; return; }
    done
}
app_port="$(free_port 38880 38899)"     # in the App gateway range: one of K2's ports
app_port2="$(free_port $((app_port + 1)) 38899)"
dev_port="$(free_port 47100 47199)"     # another agent's dev server: not one of K2's
sudo python3 -I "$work/listen.py" "$app_port" "$app_port2" "$dev_port" &
listener_pid=$!
sleep 1
dport="$(port)"
lan="$(ip -4 route show default | awk '{print $3; exit}')"
case "$lan" in 10.*|192.168.*|172.1[6-9].*|172.2[0-9].*|172.3[01].*|100.6[4-9].*|100.[7-9][0-9].*|100.1[01][0-9].*|100.12[0-7].*) ;; *) lan=10.255.255.1 ;; esac
echo "listeners (root, TCP+UDP): App-range $app_port and $app_port2, dev $dev_port · daemon port $dport · LAN target $lan · internet 1.1.1.1"

hex() { od -An -N8 -tx1 /dev/urandom | tr -d ' \n'; }
# in_slice <open|fenced> <probe args…>: the test user's process in a fresh
# scope in that agent slice, as a session would be.
in_slice() {
    local kind="$1"
    shift
    sudo systemd-run --quiet --scope --slice="k2agents-$kind.slice" --unit="k2-agent-nftrows:$(hex).scope" -- \
        setpriv --reuid="$uid" --regid="$gid" --init-groups -- python3 -I "$work/probe.py" "$@" 2>&1
}
# in_cgroup <cgroup path> <probe args…>: the test user's process moved by
# root into an existing leaf cgroup (the daemon's own, a unit's).
in_cgroup() {
    local cg="$1"
    shift
    sudo sh -c 'echo $$ > "/sys/fs/cgroup$1/cgroup.procs" && shift && exec setpriv --reuid="$1" --regid="$2" --init-groups -- python3 -I "$3" "$4" "$5" "$6"' \
        sh "$cg" "$uid" "$gid" "$work/probe.py" "$@" 2>&1
}
# as_uid <uid> <probe args…>: another user's process (never matched).
as_uid() {
    local u="$1"
    shift
    sudo setpriv --reuid="$u" --regid="$u" --clear-groups -- python3 -I "$work/probe.py" "$@" 2>&1
}
klog_since() { sudo journalctl -k -o cat --no-pager --since "@$1" 2>/dev/null; }
# logged <t0> <prefix words> <proto> <sport> <dport>: a k2agents line for it.
logged() { sleep 1; klog_since "$1" | grep -F "k2agents: $2 " | grep -E "PROTO=$3 .*SPT=$4 DPT=$5( |$)" | head -1; }
any_log() { sleep 1; klog_since "$1" | grep -F "k2agents: " | grep -E "SPT=$2 DPT=$3( |$)" | head -1; }

# ── row 1a: apply → the loaded table is the intended text ───────────────
# The record holds the exact file the helper fed to nft -f; every rule line
# of it, folded, must be in `nft list table inet k2agents_<uid>`, and every port
# of the sets. No drop or reject anywhere in the listing.
sudo cat "$record" >"$work/record.json" 2>/dev/null
listing >"$work/list1.txt"
cmp_out="$(python3 -I - "$work/record.json" "$work/list1.txt" "$table" <<'PY'
import json, re, sys
rec = json.load(open(sys.argv[1]))
listed = open(sys.argv[2]).read()
fold = lambda s: " ".join(s.split())
rules = rec["text"].split("flush set inet %s fenced_ports\n" % sys.argv[3], 1)[1]
have = {fold(l) for l in listed.splitlines()}
missing = []
for l in rules.splitlines():
    f = fold(l)
    if not f or f.endswith("{") or f == "}" or f.startswith(("type ", "flags ", "elements ")):
        continue
    if f not in have:
        missing.append(f)
els = re.findall(r"elements = \{ ([^}]*) \}", rules)
words = set(fold(listed.replace(",", " ").replace("{", " ").replace("}", " ")).split())
for e in els:
    for p in [x.strip() for x in e.split(",")]:
        if p not in words:
            missing.append("set element " + p)
bad = [w for w in ("drop", "reject") if re.search(r"\b%s\b" % w, listed)]
print("missing:%d bad:%s" % (len(missing), ",".join(bad) or "none"))
for m in missing[:10]:
    print("  not in the listing: " + m)
sys.exit(0 if not missing and not bad else 1)
PY
)"
r=$?
row 1a "$r" "the loaded table is the helper's file ($(wc -l <"$work/list1.txt") listed lines): $(printf '%s' "$cmp_out" | first_line) · /boot-status nft $(nft_boot | first_line)"

# ── row 1b: apply twice gives the same table ────────────────────────────
restart_daemon
listing >"$work/list2.txt"
shape() { sed -E 's/packets [0-9]+ bytes [0-9]+//g' "$1" | tr -s ' \t' ' ' | sed 's/^ //;s/ $//' | grep -v '^$'; }
if diff <(shape "$work/list1.txt") <(shape "$work/list2.txt") >"$work/diff12.txt"; then r=0; else r=1; fi
row 1b "$r" "a second apply (daemon restart) lists the same table, counts aside: $( [ "$r" = 0 ] && echo identical || head -6 "$work/diff12.txt" | first_line)"

# ── row 2: a fenced scope's connects log the designed line and still connect
# Daemon port (fenced daemon-port), an App-range port (fenced k2-port), a
# dev port (fenced local), a LAN address (fenced lan), the internet (fenced
# internet); TCP and UDP. Pass: the line names this probe's source and
# destination port, and the kernel never said EPERM (what a drop gives).
r2=0
d2=""
check2() { # <what> <prefix words> <want outcome regex> <proto> <host> <port>
    local t0 res sport outcome line
    t0="$(date +%s)"
    res="$(in_slice fenced "$(tr 'A-Z' 'a-z' <<<"$4")" "$5" "$6" | tail -1)"
    sport="${res%% *}"
    outcome="${res#* }"
    line="$(logged "$t0" "$2" "$4" "$sport" "$6")"
    if [ -n "$line" ] && [ "$outcome" != eperm ] && grep -Eq "^($3)$" <<<"$outcome"; then
        d2="$d2 · $1 $4 $outcome logged"
    else
        r2=1
        d2="$d2 · $1 $4 $outcome ${line:+logged}${line:-NOT LOGGED}"
    fi
}
check2 daemon "fenced daemon-port" "ok" TCP 127.0.0.1 "$dport"
check2 app "fenced k2-port" "ok" TCP 127.0.0.1 "$app_port"
check2 app "fenced k2-port" "sent" UDP 127.0.0.1 "$app_port"
check2 dev "fenced local" "ok" TCP 127.0.0.1 "$dev_port"
check2 dev "fenced local" "sent" UDP 127.0.0.1 "$dev_port"
check2 lan "fenced lan" "ok|refused|timeout" TCP "$lan" 9
check2 lan "fenced lan" "sent" UDP "$lan" 9
# The internet is counted, never logged (review F2): its own check below.
for proto in tcp udp; do
    ci0="$(counter fenced_internet)"
    t0="$(date +%s)"
    if [ "$proto" = tcp ]; then res="$(in_slice fenced tcp 1.1.1.1 443 | tail -1)"; else res="$(in_slice fenced udp 1.1.1.1 53 | tail -1)"; fi
    line="$(any_log "$t0" "${res%% *}" "$([ "$proto" = tcp ] && echo 443 || echo 53)")"
    ci1="$(counter fenced_internet)"
    if [ -z "$line" ] && [ "${res#* }" != eperm ] && [ "${ci1:-0}" -gt "${ci0:-0}" ]; then
        d2="$d2 · internet $proto ${res#* } counted ($ci0 → $ci1), not logged"
    else
        r2=1
        d2="$d2 · internet $proto ${res#* } counter $ci0 → $ci1 ${line:+LOGGED: $line}"
    fi
done
# Broadcast is the LAN's (review F3).
check2 broadcast "fenced lan" "sent" UDP 255.255.255.255 9
row 2 "$r2" "fenced scope:${d2}"

# ── row 3: the daemon's own cgroup and other users log nothing ──────────
# The test user's process in the daemon's own cgroup, root, and nobody,
# each to an App-range port (one of K2's): no k2agents line for its source
# port; the daemon's counter counts the first.
main="$(systemctl show -p MainPID --value "$unit")"
dcg="$(sed -n 's/^0:://p' "/proc/$main/cgroup")"
c0="$(counter daemon)"
r3=0
d3=""
for who in daemon root nobody; do
    t0="$(date +%s)"
    case "$who" in
        daemon) res="$(in_cgroup "$dcg" tcp 127.0.0.1 "$app_port" | tail -1)" ;;
        root) res="$(sudo python3 -I "$work/probe.py" tcp 127.0.0.1 "$app_port" | tail -1)" ;;
        nobody) res="$(as_uid 65534 tcp 127.0.0.1 "$app_port" | tail -1)" ;;
    esac
    line="$(any_log "$t0" "${res%% *}" "$app_port")"
    [ -z "$line" ] && [ "${res#* }" = ok ] || r3=1
    d3="$d3 · $who ${res#* } ${line:+LOGGED: $line}${line:-no line}"
done
c1="$(counter daemon)"
[ "${c1:-0}" -gt "${c0:-0}" ] || r3=1
row 3 "$r3" "daemon cgroup $dcg${d3} · counter daemon $c0 → $c1"

# ── row 4: k2apps.slice, an App's own ports vs another App's ────────────
# 4b (always): a process in the system k2apps.slice reaching an App-range
# port logs "app other-port". 4a (needs an App in apps-nft.json): the test
# user's process in that App's cgroup (the K2 user's manager's
# k2apps-<id>.slice, made by a long-running user service before the table
# loads) reaching the App's own gateway port logs nothing; reaching another
# App's port logs "app other-port".
# Getting an App recorded (4a): Apps on for the test daemon and the box
# prepared for them (`k2 app doctor` as the test user says ready; box prep
# is `apps nft apply` and the rest through the test daemon's own helper);
# then deploy any walled App on it (`k2 app deploy`, `k2 study
# app-deploys`). At the App's start the daemon sends `apps nft app <id>
# <gateway port>`, which records it in apps-nft.json. There is no honest
# shortcut: apps-nft.json is the helper's box-wide state, shared with the
# box's own K2 (its k2app table is rendered from it), so this script never
# writes it by hand. Any one App is enough; 4a reads the first id.
t0="$(date +%s)"
res="$(sudo systemd-run --quiet --scope --slice=k2apps.slice --unit="k2-nft-rows-app-$(hex).scope" -- \
    setpriv --reuid="$uid" --regid="$gid" --init-groups -- python3 -I "$work/probe.py" tcp 127.0.0.1 "$app_port2" 2>&1 | tail -1)"
# The system k2apps.slice gets its line only when it existed at the load.
line="$(logged "$t0" "app other-port" TCP "${res%% *}" "$app_port2")"
if [ -z "$line" ]; then
    # It didn't exist at the last load: a long-running unit keeps it, reload, probe again.
    sudo systemd-run --quiet --slice=k2apps.slice --unit="k2-nft-rows-keep-$(hex)" -- sleep 900
    restart_daemon
    t0="$(date +%s)"
    res="$(sudo systemd-run --quiet --scope --slice=k2apps.slice --unit="k2-nft-rows-app-$(hex).scope" -- \
        setpriv --reuid="$uid" --regid="$gid" --init-groups -- python3 -I "$work/probe.py" tcp 127.0.0.1 "$app_port2" 2>&1 | tail -1)"
    line="$(logged "$t0" "app other-port" TCP "${res%% *}" "$app_port2")"
fi
[ -n "$line" ] && [ "${res#* }" = ok ]
row 4b $? "k2apps.slice → App-range port $app_port2: ${res#* }, ${line:-NOT LOGGED}"
app="$(sudo python3 -I -c 'import json,sys; a=json.load(open("/var/lib/k2-root-helper/apps-nft.json")).get("apps",{}); k=sorted(a)[0] if a else ""; print(k, a.get(k,""))' 2>/dev/null)"
app_id="${app%% *}"
app_gw="${app#* }"
if [ -z "$app_id" ] || [ -z "$app_gw" ]; then
    row 4a 1 "needs an App recorded in /var/lib/k2-root-helper/apps-nft.json (none on this box): deploy one App on the test daemon and run again (see the note above row 4)"
else
    slice="k2apps-$(tr '-' '_' <<<"$app_id").slice"
    ux() { sudo systemd-run --machine="$user@" --user --quiet "$@"; }
    ux --slice="$slice" --unit="k2-nft-rows-keep-$(hex)" -- sleep 900
    restart_daemon
    acg="user.slice/user-$uid.slice/user@$uid.service/k2apps.slice/$slice"
    grep -qF "\"$acg\"" <(listing) || echo "note: the table has no line for $acg"
    other=$((app_gw == app_port ? app_port2 : app_port))
    d4=""
    r4=0
    for target in "$app_gw:own" "$other:other"; do
        p="${target%%:*}"
        t0="$(date +%s)"
        res="$(ux --slice="$slice" --unit="k2-nft-rows-probe-$(hex)" --wait --pipe -- python3 -I "$work/probe.py" tcp 127.0.0.1 "$p" 2>&1 | tail -1)"
        line="$(any_log "$t0" "${res%% *}" "$p")"
        case "${target#*:}" in
            own) [ -z "$line" ] || r4=1 ;;
            other) grep -qF "k2agents: app other-port " <<<"$line" || r4=1 ;;
        esac
        d4="$d4 · ${target#*:} port $p: ${res#* } ${line:-no line}"
    done
    row 4a "$r4" "App $app_id (gateway $app_gw) in $acg${d4}"
fi

# ── row 5: a daemon restart re-applies, and status says current ─────────
# Plain restart, then a full stop and start (the unit's cgroup is made
# again: a new inode): both times /boot-status says applied, and layout
# status says logging.
restart_daemon
a1="$(nft_boot)"
s1="$(nft_layout | state_of)"
ino1="$(sudo python3 -I -c 'import json, sys; r=json.load(open("/var/lib/k2-root-helper/agents-nft-%s.json" % sys.argv[1])); print([c["ino"] for c in r["cgroups"] if c["line"]=="daemon"][0])' "$uid")"
full_restart
a2="$(nft_boot)"
s2="$(nft_layout | state_of)"
ino2="$(sudo python3 -I -c 'import json, sys; r=json.load(open("/var/lib/k2-root-helper/agents-nft-%s.json" % sys.argv[1])); print([c["ino"] for c in r["cgroups"] if c["line"]=="daemon"][0])' "$uid")"
[ "$s1" = logging ] && [ "$s2" = logging ] && grep -q '"applied": true' <<<"$a1" && grep -q '"applied": true' <<<"$a2"
row 5 $? "restart: $s1 · full stop and start: $s2 (the daemon unit's recorded inode $ino1 → $ino2) · /boot-status $(first_line <<<"$a2")"

# ── row 6: a slice made again shows stale, and the daemon mends it ──────
# Stop k2agents-open.slice (its anchor and any open scope end) and start its
# anchor: a new cgroup. layout status says stale and names the slice (asked
# at once, before the daemon's minute check); within about 75 s the daemon
# applies again by itself, with no restart (review F1): logging.
sudo systemctl stop k2agents-open.slice
sudo systemctl start k2agents-open-anchor.service
sleep 1
st="$(nft_layout)"
s6="$(state_of <<<"$st")"
grep -q 'k2agents.slice/k2agents-open.slice was re-made' <<<"$st"
r=$?
[ "$s6" = stale ] || r=1
wait_logging() { # up to $1 s for layout status to say logging; prints the seconds
    local i
    for i in $(seq 1 "$1"); do
        [ "$(nft_layout | state_of)" = logging ] && { echo "$i"; return 0; }
        sleep 1
    done
    echo "never"
    return 1
}
mended="$(wait_logging 75)" || r=1
row 6 "$r" "after the open slice was made again: $s6 ($(first_line <<<"$st")) · logging again without a restart after ${mended}s"

# ── row 7: nft missing, or the namespace off: the reason, nothing else fails
# 7a: the test unit sees /dev/null at /usr/sbin/nft (its own mount
# namespace; the helper runs in it through sudo). 7b: a helper without
# namespaces.agentnft. Each: /boot-status agentIsolation.nft is off with the
# reason, the daemon is ready, and layout status still answers (scopes on).
sudo mkdir -p "$dropin_dir"
printf '[Service]\nBindReadOnlyPaths=/dev/null:/usr/sbin/nft\n' | sudo tee "$dropin" >/dev/null
sudo systemctl daemon-reload
full_restart
b7="$(nft_boot)"
ready7="$(boot_status | grep -c '"ready"')"
grep -q '"state": "off"' <<<"$b7" && grep -q 'nft is not installed' <<<"$b7" && [ "$ready7" -ge 1 ] && placing
row 7a $? "nft hidden from the test unit: /boot-status nft $(first_line <<<"$b7") · ready $ready7 · scopes placed: $(placing && echo yes || echo no)"
sudo rm -f "$dropin"
sudo systemctl daemon-reload
h19="${K2_NFT_ROWS_HELPER19:-$backup/helper.bin}"
sudo cp "$h19" "$helper" && sudo chmod 0755 "$helper"
full_restart
b7b="$(nft_boot)"
ready7b="$(boot_status | grep -c '"ready"')"
# A protocol-19 helper: "namespaces.agentnft is off" or helper_needed. An
# older one (18) has no scopes either: "only while agent scopes are placed".
grep -q '"state": "off"' <<<"$b7b" && grep -Eq 'helper_needed|namespaces.agentnft|only while agent scopes are placed' <<<"$b7b" && [ "$ready7b" -ge 1 ] && k2c agent isolation layout status >/dev/null 2>&1
row 7b $? "helper $(sudo "$helper" helper version 2>/dev/null | jq_py 'print("protocol", v.get("protocol"), "agentscope", v["namespaces"].get("agentscope"), "agentnft", v["namespaces"].get("agentnft"))') ($h19): /boot-status nft $(first_line <<<"$b7b") · ready $ready7b"
sudo bash "$hdir/install-root-helper.sh" --file "$hdir/k2-root-helper" --user "$user" --unit "$unit" --scope system --allow-downgrade >/dev/null 2>&1
full_restart

# ── row 8: inventory under log-only ─────────────────────────────────────
# For the window, every k2agents line, grouped by line, protocol and
# destination port, the counters after, and where the front door (Caddy),
# the tunnel client (frpc), Sew's units and the mail helpers run (uid,
# cgroup), with whether the table can match them (only the test user's uid
# is matched). Pass: the table stayed loaded through the window.
t0="$(date +%s)"
echo "row 8: recording for ${inv_secs}s …"
sleep "$inv_secs"
klog_since "$t0" | grep -F "k2agents: " >"$work/inv.log"
echo "row 8 lines, by line · proto · destination port (count):"
sed -E 's/.*(k2agents: [a-z0-9 -]+ )IN=.*PROTO=([A-Z]+).*DPT=([0-9]+).*/\1· \2 · \3/' "$work/inv.log" | sort | uniq -c | sort -rn | head -40 | sed 's/^/    /'
echo "row 8 counters:"
for c in daemon app_own app_other manager user open fenced_daemon fenced_k2 unlisted fenced_dns fenced_local fenced_lan fenced_internet; do
    printf '    %-16s %s\n' "$c" "$(counter "$c")"
done
echo "row 8 the box's services:"
for name in caddy frpc sew sew-media sew-recorder stalwart stalwart-mail k2-mail-helper k2-node; do
    for p in $(pgrep -x "$name" 2>/dev/null); do
        pu="$(stat -c %u "/proc/$p" 2>/dev/null)"
        printf '    %-14s pid %-7s uid %-6s %s · %s\n' "$name" "$p" "$pu" "$(sed -n 's/^0:://p' "/proc/$p/cgroup" 2>/dev/null)" "$([ "$pu" = "$uid" ] && echo "matched by the table (the test user)" || echo "not matched (another uid)")"
    done
done
listing >/dev/null 2>&1
row 8 $? "$(wc -l <"$work/inv.log") k2agents lines in ${inv_secs}s; the table $(listing >/dev/null 2>&1 && echo stayed loaded || echo WAS GONE)"

# ── row 9: a login after the apply is counted on "user", not logged ─────
# Review F1. A login's session scope in user-<uid>.slice (made by root here,
# as logind would) that keeps running; if user.slice didn't exist when the
# table loaded, the daemon applies again within about 75 s. Then a second
# process in that slice reaches the daemon's port: counted on "user", no
# k2agents line for its source port.
sudo systemd-run --quiet --scope --slice="user-$uid.slice" --unit="k2-nft-rows-login-$(hex).scope" -- \
    setpriv --reuid="$uid" --regid="$gid" --init-groups -- sleep 300 &
sleep 2
# Rows 5-7 restarted the daemon, and its port can move with a restart: read
# it again here (the box run of 2026-11-25 had 35883 -> 43595).
dport="$(port)"
w9="$(wait_logging 75)"
r9=$?
cu0="$(counter user)"
t0="$(date +%s)"
res="$(sudo systemd-run --quiet --scope --slice="user-$uid.slice" --unit="k2-nft-rows-login-$(hex).scope" -- \
    setpriv --reuid="$uid" --regid="$gid" --init-groups -- python3 -I "$work/probe.py" tcp 127.0.0.1 "$dport" 2>&1 | tail -1)"
line="$(any_log "$t0" "${res%% *}" "$dport")"
cu1="$(counter user)"
[ "$r9" = 0 ] && [ -z "$line" ] && [ "${res#* }" = ok ] && [ "${cu1:-0}" -gt "${cu0:-0}" ]
row 9 $? "table current after ${w9}s · login-slice connect to the daemon port: ${res#* }, ${line:-no line} · counter user $cu0 → $cu1"

# ── row 1c: remove leaves nothing ───────────────────────────────────────
# `layout off` with no scope live: agents teardown and agents nft remove.
# After it: no inet k2agents_<uid> table, no record, and /boot-status after a
# restart says off.
for u in $(systemctl list-units --plain --no-legend 'k2-agent-nftrows*' 'k2-nft-rows-*' 2>/dev/null | awk '{print $1}'); do
    sudo systemctl stop "$u" 2>/dev/null
done
off="$(k2c agent isolation layout off --json < /dev/null 2>&1 | first_line)"
gone_table="$(listing >/dev/null 2>&1 && echo STILL-THERE || echo gone)"
gone_record="$(sudo test -e "$record" && echo STILL-THERE || echo gone)"
[ "$gone_table" = gone ] && [ "$gone_record" = gone ]
row 1c $? "layout off: table $gone_table, record $gone_record · $off"

echo "rows: $passed passed, $failed failed"
[ "$failed" = 0 ]
