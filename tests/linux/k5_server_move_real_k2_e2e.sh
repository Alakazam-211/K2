#!/usr/bin/env bash
# k5 daemon install --from-k2 / --back-to-k2 with REAL K2 releases: for each
# K2 version given (default 0.46.18 0.46.19 0.46.21), K2's own
# install-daemon.sh from that tag installs that release's signed daemon and
# k5 program (it checks them with minisign, as on a server), the tag's CLI
# goes in at /usr/local/bin/k2 as provisioning puts it, and the real K2
# daemon runs under a stand-in systemd unit in a temp folder. Real data is
# made with the real K2 CLI (a workspace, a heartbeat, a reminder, a live
# terminal), the server moves to K5 (this checkout's debug k5-cli and
# k2-daemon, brand k5), K5 must serve that data and the commands, a write
# is made on K5, then --back-to-k2 must bring back the REAL old K2 daemon:
# /boot-status with its version, its CLI, every row written before and
# after the move, a write after going back, sound databases, and every
# root-side file and command as it was (bytes, owner, mode, link target).
#
#   bash tests/linux/k5_server_move_real_k2_e2e.sh <k5-cli> <k2-daemon> <k2-root-helper> <k2-root-helper-testsign> [<K2 version>...]
#
# Build them first, brand k5 (on a compute node, never the M5), as for
# tests/linux/k5_server_move_e2e.sh. Needs: Linux, a non-root user, python3,
# curl, sha256sum, setsid, timeout, minisign (K2's installer refuses
# without it: --needs sys:minisign), and the network to github.com and
# raw.githubusercontent.com (the releases; nothing else: the daemons run
# with K2_AIRGAP=1). Nothing outside the temp folder is written; no root,
# no real systemd. Live terminals are checked across both moves and
# reported; every failure fails the run (the terminal ones at the end, so
# the data checks always run). Tests fail loudly; there are no skips.
set -Eeuo pipefail
# A command that stops the run without a FAIL line of its own says which.
trap 'echo "FAIL: line $LINENO: $BASH_COMMAND (exit $?)" >&2' ERR

K5CLI="$(realpath "${1:?usage: $0 <k5-cli> <k2-daemon> <k2-root-helper> <testsign> [<K2 version>...]}")"
DAEMON="$(realpath "${2:?k2-daemon}")"
HELPER="$(realpath "${3:?k2-root-helper}")"
TESTSIGN="$(realpath "${4:?k2-root-helper-testsign}")"
shift 4
VERSIONS=("$@")
[ "${#VERSIONS[@]}" -gt 0 ] || VERSIONS=(0.46.18 0.46.19 0.46.21)
REPO="$(cd "$(dirname "$0")/../.." && pwd)"

fail() { echo "FAIL: $*" >&2; exit 1; }
[ "$(uname -s)" = Linux ] || fail "Linux only"
[ "$(id -u)" != 0 ] || fail "run as a normal user (the move's test stand-in plays root)"
for t in python3 curl sha256sum setsid timeout minisign; do
    command -v "$t" >/dev/null || fail "$t is required"
done
umask 022
pass=0
ok() { echo "  ok $*"; pass=$((pass + 1)); }
LATE=()
late() { echo "  LATE FAIL (reported at the end): $*"; LATE+=("$*"); }
NOTES=()
note() { echo "  NOTE: $*"; NOTES+=("$*"); }

VER="$(sed -n 's/^version = "\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\(-rc\.[0-9][0-9]*\)\{0,1\}\)"$/\1/p' "$REPO/crates/k2-daemon/Cargo.toml" | head -n1)"
[ -n "$VER" ] || fail "no daemon version"
ARCH="$(uname -m)"
case "$ARCH" in x86_64|amd64) ARCH=x86_64 ;; aarch64|arm64) ARCH=aarch64 ;; *) fail "arch $ARCH" ;; esac
REAL_PATH="$PATH"
REAL_SQLITE="$(command -v sqlite3 || true)"

WORK="$(mktemp -d -t k5-move-real-XXXXXX)"
cleanup() {
    local p d
    for d in "$WORK"/srv-*/sd; do
        p="$(cat "$d/pid" 2>/dev/null || true)"
        [ -z "$p" ] || kill "$p" 2>/dev/null || true
    done
    pkill -f "$WORK" 2>/dev/null || true
    sleep 1
    pkill -9 -f "$WORK" 2>/dev/null || true
    chmod -R u+w "$WORK" 2>/dev/null || true
    if [ "${KEEP_WORK:-0}" = 1 ]; then echo "work kept: $WORK"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT

# ── The real K2 releases, as K2's own installer installs them ─────────
fetch_k2() { # fetch_k2 <version>: $WORK/dl/<v>/{bin/k2-daemon,bin/k5-cli,k2}
    local v="$1" d="$WORK/dl/$1" raw="https://raw.githubusercontent.com/Alakazam-211/K2/v$1"
    mkdir -p "$d/home" "$d/tmp" "$d/bin"
    curl -fsSL --retry 3 -o "$d/install-daemon.sh" "$raw/scripts/install-daemon.sh" || fail "K2 $v: fetch install-daemon.sh"
    curl -fsSL --retry 3 -o "$d/k2" "$raw/cli/k2" || fail "K2 $v: fetch cli/k2"
    # A clean environment; PATH keeps the folder minisign is in (a job may
    # bring it in a toolchain folder).
    env -i PATH="$(dirname "$(command -v minisign)"):/usr/local/bin:/usr/bin:/bin" HOME="$d/home" TMPDIR="$d/tmp" \
        sh "$d/install-daemon.sh" --version "$v" --bin-dir "$d/bin" --no-service --no-root-helper >"$d/install.log" 2>&1 \
        || { cat "$d/install.log" >&2; fail "K2 $v: install-daemon.sh failed"; }
    grep -qF "minisign-verified" "$d/install.log" || { cat "$d/install.log" >&2; fail "K2 $v: the installer didn't say it verified"; }
    [ -x "$d/bin/k2-daemon" ] && [ -x "$d/bin/k5-cli" ] || fail "K2 $v: no daemon or k5 program in $d/bin"
    "$d/bin/k2-daemon" --version 2>&1 | grep -qF "$v" || fail "K2 $v: k2-daemon --version says $("$d/bin/k2-daemon" --version 2>&1 | head -1)"
    grep -qx "K2_CLI_VERSION=\"$v\"" "$d/k2" || fail "K2 $v: cli/k2 at the tag isn't $v"
    chmod 0755 "$d/k2"
    ok "K2 $v: daemon and k5 program installed by its own install-daemon.sh (minisign-verified), its CLI from the v$v tag"
}

# ── K5's release folder (the TEST key, as tests/linux/k5_server_move_e2e.sh)
REL="$WORK/rel"
sig2() { "$TESTSIGN" comment "$1" "$(printf 'file:%s\tversion:%s' "$2" "$VER")" >"$1.sig2"; }
make_release() {
    local d="$REL" da="k2-daemon-linux-$ARCH" ka="k5-cli-linux-$ARCH" ra="k2-root-helper-linux-$ARCH" proto
    mkdir -p "$d"
    cp "$DAEMON" "$d/$da"; sig2 "$d/$da" "$da"
    cp "$K5CLI" "$d/$ka"; sig2 "$d/$ka" "$ka"; (cd "$d" && sha256sum "$ka" >"$ka.sha256")
    cp "$HELPER" "$d/$ra"
    proto="$(LC_ALL=C grep -a -o 'K2_ROOT_HELPER_BUILD v=[0-9.]*\(-rc\.[0-9]*\)\{0,1\} proto=[0-9]*' "$d/$ra" | head -n1 | sed 's/.*proto=//')"
    [ -n "$proto" ] || fail "the root helper build has no marker"
    "$TESTSIGN" sig "$d/$ra" "$VER" "$proto" "$ARCH" >"$d/$ra.sig"
    (cd "$d" && sha256sum "$ra" >"$ra.sha256")
    cat >"$d/daemon-latest.json" <<JSON
{"version": "$VER", "platforms": {"linux-$ARCH": {"url": "https://dl.example.invalid/v$VER/$da", "sha256": "$(sha256sum "$d/$da" | awk '{print $1}')", "sig2": "https://dl.example.invalid/v$VER/$da.sig2"}}}
JSON
}

# ── "Update K2", as the guide says ────────────────────────────────────
# The guide's installer (its own URL, K2's feed) over a K2 at the move's
# floor brings the last K2. Its --user, root and restart parts need a real
# server; the file it fetches, what it installs and its signature check are
# the real ones.
update_k2_as_the_guide_says() {
    local url last ver d="$WORK/guide-update"
    url="$(sed -n 's/^ *curl -fsSLO \(https:.*install-daemon\.sh\)$/\1/p' "$REPO/docs/k5-server-move.md")"
    ver="$(sed -n 's/^ *sudo sh install-daemon\.sh --user "k2" --version \([0-9.]*\) --no-service$/\1/p' "$REPO/docs/k5-server-move.md")"
    [ -n "$url" ] && [ -n "$ver" ] || fail "the guide names no install-daemon.sh to fetch, or no version"
    last="$(grep -v '^[[:space:]]*#' "$REPO/brand/k2-bridge-version.txt" | grep -v '^[[:space:]]*$' | head -n 1 | tr -d ' ')"
    mkdir -p "$d/home" "$d/tmp" "$d/bin"
    cp "$WORK/dl/${VERSIONS[0]}/bin/"* "$d/bin/"
    (cd "$d" && curl -fsSLO "$url") || fail "the guide's curl line: $url"
    env -i PATH="$(dirname "$(command -v minisign)"):/usr/local/bin:/usr/bin:/bin" HOME="$d/home" TMPDIR="$d/tmp" \
        sh "$d/install-daemon.sh" --version "$ver" --bin-dir "$d/bin" --no-service --no-root-helper >"$d/install.log" 2>&1 || { cat "$d/install.log" >&2; fail "the guide's installer failed"; }
    "$d/bin/k2-daemon" --version 2>&1 | grep -qF "$last" || fail "the guide's installer brought $("$d/bin/k2-daemon" --version 2>&1 | head -1), not the last K2 ($last)"
    ok "the guide's way to update K2 brings K2 $last over ${VERSIONS[0]}"
}

# ── One server per K2 version ──────────────────────────────────────────
make_shims() { # make_shims: the stand-ins for $S (ROOT, SD baked in)
    cat >"$SHIMS/getent" <<SH
#!/bin/sh
[ "\$1" = passwd ] && [ "\$2" = k2 ] && { echo "k2:x:$(id -u):$(id -g)::$H:/bin/sh"; exit 0; }
[ "\$1" = passwd ] && [ -z "\${2:-}" ] && { echo "root:x:0:0:root:/root:/bin/sh"; echo "k2:x:$(id -u):$(id -g)::$H:/bin/sh"; exit 0; }
exit 2
SH
    cat >"$SHIMS/runuser" <<'SH'
#!/bin/sh
[ "$1" = "-u" ] && [ "$3" = "--" ] || { echo "runuser shim: bad argv $*" >&2; exit 97; }
shift 3
exec "$@"
SH
    cat >"$SHIMS/sqlite3" <<SH
#!/bin/sh
run() { if [ -n "$REAL_SQLITE" ]; then "$REAL_SQLITE" "\$@"; else python3 "$WORK/sqlite3.py" "\$@"; fi; }
# Threads posted while the move copies the databases: two right before
# k2.db's copy is made and two right after it.
case "\$*" in
    *"/.k2/k2.db .backup "*) [ ! -f "$S/post.sh" ] || sh "$S/post.sh" before; run "\$@"; rc=\$?; [ ! -f "$S/post.sh" ] || sh "$S/post.sh" after; exit \$rc ;;
esac
run "\$@"
SH
    cat >"$SHIMS/systemctl" <<SH
#!/usr/bin/env bash
set -u
ROOT="$ROOT"; SD="$SD"
echo "\$*" >>"\$SD/calls.log"
unitfile() { echo "\$ROOT/etc/systemd/system/\$1"; }
dropins() { ls "\$ROOT/etc/systemd/system/\$1.d/"*.conf 2>/dev/null | sort || true; }
all() { cat "\$(unitfile "\$1")"; for d in \$(dropins "\$1"); do cat "\$d"; done; }
last() { all "\$1" | sed -n "s/^\$2=//p" | tail -n1; }
alive() { local p; p="\$(cat "\$SD/pid" 2>/dev/null || true)"; [ -n "\$p" ] && kill -0 "\$p" 2>/dev/null; }
prop() {
    local u="\$1" k="\$2"
    case "\$k" in
        LoadState) [ -f "\$(unitfile "\$u")" ] && echo loaded || echo not-found ;;
        FragmentPath) [ -f "\$(unitfile "\$u")" ] && unitfile "\$u" || echo "" ;;
        DropInPaths) dropins "\$u" | tr '\n' ' ' | sed 's/ \$//' ;;
        User) last "\$u" User ;;
        MainPID) if alive; then cat "\$SD/pid"; else echo 0; fi ;;
        ActiveState) if alive; then echo active; elif [ -f "\$SD/status" ]; then echo failed; else echo inactive; fi ;;
        ExecMainStatus) cat "\$SD/status" 2>/dev/null || echo 0 ;;
        RestartPreventExitStatus) all "\$u" | sed -n 's/^RestartPreventExitStatus=//p' | tr '\n' ' ' | sed 's/ \$//' ;;
        Environment) all "\$u" | sed -n 's/^Environment=//p' | tr '\n' ' ' | sed 's/ \$//' ;;
        *) echo "" ;;
    esac
}
case "\$1" in
    show)
        u="\$2"; shift 2
        case "\$*" in "-p User --value") [ -f "\$(unitfile "\$u")" ] && prop "\$u" User || echo; exit 0 ;; esac
        while [ \$# -gt 0 ]; do [ "\$1" = -p ] && { echo "\$2=\$(prop "\$u" "\$2")"; shift 2; continue; }; shift; done ;;
    cat)
        [ -f "\$(unitfile "\$2")" ] || exit 1
        echo "# \$(unitfile "\$2")"; cat "\$(unitfile "\$2")"
        for d in \$(dropins "\$2"); do echo; echo "# \$d"; cat "\$d"; done ;;
    daemon-reload) : ;;
    stop)
        if alive; then
            p="\$(cat "\$SD/pid")"; kill -TERM "\$p" 2>/dev/null || true
            for _ in \$(seq 1 300); do kill -0 "\$p" 2>/dev/null || break; sleep 0.1; done
            ! kill -0 "\$p" 2>/dev/null || exit 1
        fi ;;
    restart|start)
        u="\$2"
        if alive; then
            p="\$(cat "\$SD/pid")"; kill -TERM "\$p" 2>/dev/null || true
            for _ in \$(seq 1 300); do kill -0 "\$p" 2>/dev/null || break; sleep 0.1; done
            kill -KILL "\$p" 2>/dev/null || true
            for _ in \$(seq 1 50); do kill -0 "\$p" 2>/dev/null || break; sleep 0.1; done
        fi
        rm -f "\$SD/status" "\$SD/pid"
        exe="\$(last "\$u" ExecStart)"
        envs=()
        while IFS= read -r e; do [ -n "\$e" ] && envs+=("\$e"); done < <(all "\$u" | sed -n 's/^Environment=//p')
        ( setsid -w sh -c 'echo \$\$ >"\$0"; exec env -i "\$@"' "\$SD/pid" "\${envs[@]}" "\$exe" >>"\$SD/daemon.log" 2>&1 </dev/null; echo \$? >"\$SD/status" ) >/dev/null 2>&1 </dev/null &
        for _ in \$(seq 1 50); do [ -s "\$SD/pid" ] && break; sleep 0.1; done
        [ -s "\$SD/pid" ] ;;
    *) echo "systemctl shim: \$1 is not played here" >&2; exit 1 ;;
esac
SH
    chmod +x "$SHIMS"/*
}
cat >"$WORK/sqlite3.py" <<'PY'
import sqlite3, sys
a = sys.argv[1:]; ro = False
while a and a[0].startswith("-"):
    f = a.pop(0)
    if f == "--": break
    if f in ("-cmd", "-init"): a.pop(0)
    elif f == "-readonly": ro = True
db, cmd = a[0], a[1]
con = sqlite3.connect(("file:%s?mode=ro" % db) if ro else db, uri=ro, timeout=15)
if cmd.startswith(".backup "):
    dst = sqlite3.connect(cmd.split(" ", 1)[1].strip().strip("'")); con.backup(dst); dst.close()
else:
    for row in con.execute(cmd): print("|".join(str(c) for c in row))
PY

sc() { PATH="$SHIMS:$REAL_PATH" systemctl "$@"; }
bs() { # bs <field>: the running daemon's /boot-status field
    local port
    port="$(cat "$H/.k2/daemon.port" 2>/dev/null || true)"
    [ -n "$port" ] || { echo ""; return; }
    curl -sS --noproxy '*' --max-time 4 "http://127.0.0.1:$port/boot-status" 2>/dev/null \
        | python3 -c "import json,sys; print(json.load(sys.stdin).get('$1',''))" 2>/dev/null || echo ""
}
ready_as() { # ready_as <product> <version> <seconds>
    for _ in $(seq 1 "$3"); do
        [ "$(bs phase)" = ready ] && [ "$(bs productName)" = "$1" ] && [ "$(bs version)" = "$2" ] && return 0
        sleep 1
    done
    return 1
}
# The commands as the daemon user types them in a login shell (~/.local/bin
# first), from folder $CWD: k2 is whatever that PATH finds.
cli() { ( cd "${CWD:-$H}" && env -i PATH="$H/.local/bin:$ROOT/usr/local/bin:/usr/bin:/bin" HOME="$H" LANG=C.UTF-8 TERM=dumb "$@" ); }
k5move() { # k5move <args...>: the move, as root plays it here; sets out, err, rc
    # Run as the guide has it: from a folder only root can enter. Here: one
    # this test closes to itself once it is in it.
    # A failing move is a result the caller checks (no ERR trap line).
    rc=0
    mkdir -p "$S/closed"
    out="$(cd "$S/closed" && chmod 0000 "$S/closed" && env -u K2_HOME -u K2_PORT -u K2_HOST -u K2_HOOK_SOCK -u K2_HOOK_TOKEN -u K2_TOKEN -u K2_SESSION_ID \
        PATH="$SHIMS:$REAL_PATH" HOME="$S/callerhome" K2_TEST_MOVE_ROOT="$ROOT" TMPDIR="$S/rt/tmp" timeout 900 "$K5CLI" daemon install "$@" 2>"$S/err")" || rc=$?
    chmod 0700 "$S/closed"
    err="$(cat "$S/err")"
}
has() { # has <what> <text> <want>...
    local what="$1" text="$2" w; shift 2
    for w in "$@"; do printf '%s' "$text" | grep -qF -- "$w" || fail "$what lacks '$w':
$text"; done
}
rootside() { # every root-side file and command: bytes, owner, mode, or link target
    local f
    for f in "$H/.local/bin/k2-daemon" "$H/.local/bin/k5-cli" "$ROOT/etc/systemd/system/k2-daemon.service" \
        "$ROOT/usr/local/bin/k2" "$ROOT/usr/local/bin/k5" "$H/.local/bin/k2"; do
        if [ -L "$f" ]; then echo "link $f -> $(readlink "$f")"
        elif [ -e "$f" ]; then echo "$(sha256sum "$f" | awk '{print $1}') $(stat -c '%a %u %g' "$f") $f"
        else echo "absent $f"; fi
    done
    ls -A "$ROOT/etc/systemd/system/k2-daemon.service.d" 2>/dev/null || true
}
term_read() { # term_read <id> <marker> <seconds>: the terminal's screen shows the marker
    local i
    for i in $(seq 1 "$3"); do
        cli k2 terminal read "$1" --lines 80 2>/dev/null | grep -qF -- "$2" && return 0
        sleep 1
    done
    return 1
}
gw_pid() { # the skin gateway's pid for App $gw_id (empty when none)
    local p
    for p in /proc/[0-9]*; do
        tr '\0' ' ' <"$p/cmdline" 2>/dev/null | grep -qF -- "--skin-gateway" || continue
        tr '\0' ' ' <"$p/cmdline" 2>/dev/null | grep -qF -- "--app $gw_id" || continue
        echo "${p#/proc/}"; return 0
    done
    echo ""
}
gw_check() { # gw_check <who> <binary it must run> <a pid it must not be>: late on failure
    local who="$1" bin="$2" old="$3" p="" i code
    for i in $(seq 1 120); do
        p="$(gw_pid)"
        if [ -n "$p" ] && [ "$p" != "$old" ] && cmp -s "/proc/$p/exe" "$bin" && [ "$(readlink "/proc/$p/exe")" = "$H/.local/bin/k2-daemon" ]; then
            code="$(curl -s --noproxy '*' --max-time 4 -o /dev/null -w '%{http_code}' "http://127.0.0.1:$gw_port/" || true)"
            case "$code" in 2*|3*) return 0 ;; esac
        fi
        sleep 1
    done
    late "$who: the skin gateway for App $gw_id isn't running from $bin and answering on 127.0.0.1:$gw_port (pid ${p:-none}, old ${old:-none}, exe $( [ -n "$p" ] && readlink "/proc/$p/exe"), http ${code:-none})"
    return 1
}
dbs_by_bytes() { # every sqlite and redb file under ~/.k2, by its first bytes
    python3 - "$H/.k2" <<'PY'
import os, sys
home = sys.argv[1]
for d, _, fs in os.walk(home):
    for f in fs:
        p = os.path.join(d, f)
        if os.path.islink(p) or not os.path.isfile(p):
            continue
        with open(p, "rb") as h:
            head = h.read(16)
        if head == b"SQLite format 3\0" or head.startswith(b"redb\x1a\x0a\xa9\x0d\x0a"):
            print(os.path.relpath(p, home))
PY
}
dbs_sound() { # every database under ~/.k2 passes integrity_check
    python3 - "$H/.k2" <<'PY'
import os, sqlite3, sys
bad, n = [], 0
for d, _, fs in os.walk(sys.argv[1]):
    for f in fs:
        p = os.path.join(d, f)
        if not f.endswith((".db", ".sqlite", ".sqlite3")):
            continue
        with open(p, "rb") as h:
            if h.read(16) != b"SQLite format 3\0":
                continue
        n += 1
        r = sqlite3.connect("file:%s?mode=ro" % p, uri=True, timeout=15).execute("pragma integrity_check").fetchone()[0]
        if r != "ok":
            bad.append("%s: %s" % (p, r))
print(n)
sys.exit(1 if bad or n == 0 else 0)
PY
}

run_version() {
    local v="$1" d="$WORK/dl/$1" tid ws1 ws2 before B wl hl rl
    S="$WORK/srv-$v"; ROOT="$S/root"; H="$ROOT/home/k2"; SD="$S/sd"; SHIMS="$S/shims"
    mkdir -p "$ROOT/etc/systemd/system" "$ROOT/usr/local/bin" "$ROOT/usr/local/libexec" "$H/.local/bin" \
        "$SD" "$SHIMS" "$S/rt/run" "$S/rt/tmp" "$S/callerhome" "$S/agentshim"
    chmod 0700 "$S/rt/run"
    # The daemons here refuse to find an agent's program on PATH (the test
    # safeguard, K2_TEST_AGENT_SHIM_DIR): the terminal's bash is named.
    ln -s "$(command -v bash)" "$S/agentshim/bash"
    make_shims
    echo "== K2 $v: a provisioned server running the real K2 $v =="
    cp "$d/bin/k2-daemon" "$d/bin/k5-cli" "$H/.local/bin/"
    install -m 0755 "$d/k2" "$ROOT/usr/local/bin/k2"
    cat >"$ROOT/etc/systemd/system/k2-daemon.service" <<UNIT
[Unit]
Description=K2 daemon (headless server)

[Service]
Type=simple
User=k2
Environment=HOME=$H
Environment=PATH=$ROOT/usr/local/bin:/usr/bin:/bin:$H/.local/bin
Environment=K2_API=1
Environment=K2_HOOK_SCOPED=1
Environment=K2_AIRGAP=1
Environment=K2_HEARTBEAT_NO_SELF_HEAL=1
Environment=K2_WATCHDOG_DISABLED=1
Environment=K2SO_WATCHDOG_DISABLED=1
Environment=K2_SEW_DEFAULT=off
Environment=K2_APP_ENGINE_HEAL=off
Environment=K2_TEST_SERVER_ROOT=$ROOT
Environment=XDG_RUNTIME_DIR=$S/rt/run
Environment=TMPDIR=$S/rt/tmp
Environment=K2_RUNTIME_DIR=
Environment=RUNTIME_DIRECTORY=
Environment=K2_TEST_AGENT_SHIM_DIR=$S/agentshim
ExecStart=$H/.local/bin/k2-daemon
Restart=always
RestartSec=2
KillMode=process

[Install]
WantedBy=multi-user.target
UNIT
    # As on some existing servers: an old user unit file from an earlier
    # install, neither enabled nor running, beside the system unit.
    mkdir -p "$H/.config/systemd/user"
    printf '[Unit]\nDescription=K2 standalone daemon\n\n[Service]\nExecStart=%s\n' "$H/.local/bin/k2-daemon" >"$H/.config/systemd/user/k2-daemon.service"
    sc restart k2-daemon.service || fail "K2 $v didn't start"
    ready_as K2 "$v" 120 || { tail -30 "$SD/daemon.log" >&2; fail "K2 $v: /boot-status isn't ready K2 $v ($(bs productName) $(bs version) $(bs phase))"; }
    ok "real K2 $v ready on /boot-status (pid $(cat "$SD/pid"))"
    has "K2 $v: k2 --version" "$(cli k2 --version 2>&1)" "k2 $v"

    # Real data, made with the real K2 CLI.
    ws1="$H/ws-one"
    local created
    created="$(cli k2 workspace create "$ws1" 2>&1)"
    has "K2 $v: workspace create" "$created" '"success":true'
    CWD="$ws1" cli k2 heartbeat schedule add --name nightly --daily --time 03:00 --instructions "made on K2 $v" >"$S/hb.out" 2>&1 \
        || { cat "$S/hb.out" >&2; fail "K2 $v: heartbeat schedule add"; }
    CWD="$ws1" cli k2 heartbeat schedule disable nightly >/dev/null 2>&1 || fail "K2 $v: heartbeat schedule disable"
    CWD="$ws1" cli k2 remind "made on K2 before the move" --on 2030-01-01 --at 09:00 --json >"$S/r.out" 2>&1 || { cat "$S/r.out" >&2; fail "K2 $v: remind"; }
    # A live terminal (its failures are reported at the end, so the data
    # checks below always run).
    local spawn
    spawn="$(CWD="$ws1" cli k2 terminal spawn --command bash --agent e2e 2>&1)" || true
    tid="$(printf '%s' "$spawn" | python3 -c '
import json, sys
t = sys.stdin.read(); i = t.find("{")
try:
    print(json.JSONDecoder().raw_decode(t[i:])[0].get("terminalId", "") if i >= 0 else "")
except ValueError:
    print("")')"
    if [ -z "$tid" ]; then
        late "K2 $v: terminal spawn gave no terminalId: $spawn"
    elif ! CWD="$ws1" cli k2 terminal write "$tid" "echo made-on-k2-$v" >"$S/tw.out" 2>&1; then
        late "K2 $v: terminal write: $(cat "$S/tw.out")"; tid=""
    elif ! term_read "$tid" "made-on-k2-$v" 20; then
        late "K2 $v: the terminal never showed what was written: $(cli k2 terminal read "$tid" --lines 20 2>&1 | tail -5)"; tid=""
    fi
    # Threads live in a store of their own (k2-threads.redb), which the
    # running daemon holds open. A workspace has a Thread once its agent's
    # chat is pinned: the row K2 writes then, since no agent runs here.
    python3 - "$H/.k2/k2.db" "$created" <<'PY6'
import json, sqlite3, sys, uuid
db, created = sys.argv[1:]
pid = json.JSONDecoder().raw_decode(created[created.find("{"):])[0]["projectId"]
c = sqlite3.connect(db, timeout=15)
c.execute("INSERT INTO workspace_sessions (id, project_id, session_id) VALUES (?, ?, ?) ON CONFLICT(project_id) DO UPDATE SET session_id = excluded.session_id", (str(uuid.uuid4()), pid, str(uuid.uuid4())))
c.commit()
PY6
    CWD="$ws1" cli k2 thread ws-one "thread made on K2 $v" >"$S/th.out" 2>&1 || { cat "$S/th.out" >&2; fail "K2 $v: thread"; }
    has "K2 $v: thread" "$(CWD="$ws1" cli k2 thread ws-one 2>&1)" "thread made on K2 $v"
    check_data() { # check_data <who> <want reminder>...
        local who="$1"; shift
        wl="$(cli k2 workspace list --json 2>&1)"; has "$who: workspace list" "$wl" "$ws1"
        hl="$(CWD="$ws1" cli k2 heartbeat schedule list --json 2>&1)"; has "$who: heartbeat list" "$hl" "nightly"
        rl="$(CWD="$ws1" cli k2 reminders --json 2>&1)"; has "$who: reminders" "$rl" "$@"
    }
    check_data "K2 $v" "made on K2 before the move"
    ok "K2 $v: real data made with its CLI: a workspace, a heartbeat (disabled), a reminder, a live terminal"

    # A published --skin site, as existing servers still run from before
    # --skin was retired: its row, then K2 starts its gateway at boot.
    gw_id="$(python3 -c 'import uuid; print(uuid.uuid4())')"
    gw_port=$(( ${K2_JOB_PORT_BASE:-38700} + 88 ))
    mkdir -p "$ws1/web"; printf '<html><body>site made on K2 %s</body></html>\n' "$v" >"$ws1/web/index.html"
    python3 - "$H/.k2/k2.db" "$created" "$gw_id" "$ws1" "$gw_port" <<'PY2'
import json, sqlite3, sys
db, created, gid, cwd, port = sys.argv[1:]
t = created[created.find("{"):]
pid = json.JSONDecoder().raw_decode(t)[0]["projectId"]
c = sqlite3.connect(db, timeout=15)
c.execute("INSERT INTO published_services (id, project_id, name, cmd, cwd, port, expose, desired, kind, skin_root) VALUES (?, ?, 'site-e2e', '(skin)', ?, ?, 'local', 'running', 'skin', 'web')", (gid, pid, cwd, int(port)))
c.commit()
PY2
    sc restart k2-daemon.service || fail "K2 $v didn't restart"
    ready_as K2 "$v" 120 || fail "K2 $v: not ready after the restart"
    gw_check "K2 $v" "$d/bin/k2-daemon" "" && ok "K2 $v: its skin gateway (App $gw_id, 127.0.0.1:$gw_port) runs from K2's binary and answers"
    gw_before="$(gw_pid)"
    before="$(rootside)"
    dbs_by_bytes >"$S/dbs.before"
    grep -qx k2.db "$S/dbs.before" && grep -qx k2-threads.redb "$S/dbs.before" || fail "K2 $v: its databases: $(cat "$S/dbs.before")"

    # The move, with Threads posted while it copies the databases.
    printf 'cd "%s" || exit 1\nfor i in 1 2; do env -i PATH="%s" HOME="%s" LANG=C.UTF-8 TERM=dumb k2 thread ws-one "posted $1 the copy, $i" >>"%s" 2>&1 || echo "POST FAILED" >>"%s"; done\n' \
        "$ws1" "$H/.local/bin:$ROOT/usr/local/bin:/usr/bin:/bin" "$H" "$S/posts.out" "$S/posts.out" >"$S/post.sh"
    k5move --from-k2 "$REL" --wait 300
    rm -f "$S/post.sh"
    [ -f "$S/posts.out" ] && ! grep -qF "POST FAILED" "$S/posts.out" || fail "K2 $v: no Threads were posted during the copies: $(cat "$S/posts.out" 2>&1)"
    has "K5 (from $v): thread" "$(CWD="$ws1" cli k2 thread ws-one 2>&1)" "posted before the copy, 2" "posted after the copy, 2"
    [ "$rc" = 0 ] || { tail -40 "$SD/daemon.log" >&2; fail "K2 $v: the move: exit $rc
$out
$err"; }
    has "K2 $v: the move" "$out" "Moved: k2-daemon.service runs K5 $VER (was K2 $v)." "Ignored $H/.config/systemd/user/k2-daemon.service: a user unit file that is neither enabled nor running"
    python3 -c "import json,glob,sys; j=json.load(open(glob.glob('$ROOT/var/backups/k2-to-k5/*/move.json')[0])); sys.exit(0 if j.get('ignoredUserUnits')==['$H/.config/systemd/user/k2-daemon.service'] else 1)" \
        || fail "K2 $v: move.json doesn't record the stale user unit"
    [ -f "$H/.config/systemd/user/k2-daemon.service" ] || fail "K2 $v: the stale user unit file was touched"
    ok "K2 $v: the stale user unit file beside the system unit was left where it is, said, and recorded in move.json"
    [ "$(bs productName)" = K5 ] && [ "$(bs version)" = "$VER" ] || fail "K2 $v: K5 doesn't answer after the move"
    ok "K2 $v -> K5 $VER: moved, K5 answers /boot-status"
    has "K5 (from $v): k2 --version as the daemon user" "$(cli k2 --version 2>&1)" "$VER"
    [ "$(readlink "$ROOT/usr/local/bin/k2")" = k5 ] || fail "K5 (from $v): /usr/local/bin/k2 isn't a link to k5"
    ok "K5 (from $v): k2 and k5 run K5's CLI"
    check_data "K5 (from $v)" "made on K2 before the move"
    ok "K5 (from $v): serves K2 $v's workspace, heartbeat and reminder"
    # Live terminals across a restart: here the stand-in restart is a TERM
    # outside systemd, which the daemon may take for a stop (it reads the
    # systemd job to tell; there is none), so a terminal that doesn't come
    # through is noted, not failed: only a real systemd restart says.
    if [ -z "$tid" ]; then
        note "K5 (from $v): no live terminal from K2 to check (see above)"
    elif term_read "$tid" "made-on-k2-$v" 20; then
        CWD="$ws1" cli k2 terminal write "$tid" "echo written-on-k5-$v" >/dev/null 2>&1 || true
        if term_read "$tid" "written-on-k5-$v" 20; then ok "K5 (from $v): K2's live terminal survived the move and takes input"; else note "K5 (from $v): K2's terminal shows its past but takes no input"; fi
    else
        note "K5 (from $v): K2's live terminal ($tid) isn't readable after the stand-in restart: $(cli k2 terminal read "$tid" --lines 20 2>&1 | tail -3 | tr '\n' ' ')"
    fi
    # Writes on K5.
    CWD="$ws1" cli k2 remind "made on K5 after the move" --on 2030-01-02 --at 09:00 --json >"$S/r.out" 2>&1 || { cat "$S/r.out" >&2; fail "K5 (from $v): remind"; }
    # Between K5's first answer and the k2 links, and after a cut there, k2 is
    # still K2's: that very CLI, reading and writing on K5's daemon.
    has "K2 $v's k2 on K5: --version" "$(cli "$d/k2" --version 2>&1)" "$v"
    has "K2 $v's k2 on K5: workspace list" "$(cli "$d/k2" workspace list --json 2>&1)" "$ws1"
    CWD="$ws1" cli "$d/k2" remind "made with K2's k2 on K5" --on 2030-01-04 --at 09:00 --json >"$S/r.out" 2>&1 || { cat "$S/r.out" >&2; fail "K2 $v's k2 on K5: remind"; }
    has "K2 $v's k2 on K5: reminders" "$(CWD="$ws1" cli "$d/k2" reminders --json 2>&1)" "made on K2 before the move" "made with K2's k2 on K5"
    CWD="$ws1" cli "$d/k2" thread ws-one "thread by K2's k2 on K5" >"$S/th.out" 2>&1 || { cat "$S/th.out" >&2; fail "K2 $v's k2 on K5: thread"; }
    has "K2 $v's k2 on K5: thread" "$(CWD="$ws1" cli "$d/k2" thread ws-one 2>&1)" "thread by K2's k2 on K5"
    ok "K2 $v's own k2 reads and writes on K5's daemon (what k2 is until the links switch)"
    ws2="$H/ws-two"
    cli k2 workspace create "$ws2" >"$S/w.out" 2>&1 || { cat "$S/w.out" >&2; fail "K5 (from $v): workspace create"; }
    has "K5 (from $v): reminders" "$(CWD="$ws1" cli k2 reminders --json 2>&1)" "made on K5 after the move"
    has "K5 (from $v): workspace list" "$(cli k2 workspace list --json 2>&1)" "$ws2"
    ok "K5 (from $v): new rows written (a reminder, a workspace)"
    if [ -n "${gw_before:-}" ]; then
        for want in "Stopped the skin gateway for App $gw_id" "The skin gateway for App $gw_id runs again from $H/.local/bin/k2-daemon"; do
            printf '%s' "$out" | grep -qF -- "$want" || late "K5 (from $v): the move didn't say '$want'"
        done
        gw_check "K5 (from $v)" "$DAEMON" "$gw_before" && ok "K5 (from $v): the skin gateway was stopped and runs again from K5's binary (not K2's deleted one), and answers"
        python3 -c "import json,glob,sys; j=json.load(open(glob.glob('$ROOT/var/backups/k2-to-k5/*/move.json')[0])); sys.exit(0 if [g['app'] for g in j.get('skinGateways',[])]==['$gw_id'] and '--skin-gateway' in j['skinGateways'][0]['argv'] else 1)" \
            || late "K5 (from $v): move.json doesn't record the skin gateway's argv"
        gw_before="$(gw_pid)"
    fi

    # Back to the real K2.
    B="$(ls -d "$ROOT/var/backups/k2-to-k5/"* | head -n1)"
    [ -f "$B/move.json" ] || fail "K2 $v: no backup with a move.json"
    # Every database K2 had is in the backup: the sqlite ones and the redb
    # ones, whatever their names, found by their first bytes.
    python3 - "$S/dbs.before" "$B" <<'PY3' || fail "K2 $v: the backup misses a database"
import json, os, sys
want = set(open(sys.argv[1]).read().split("\n")) - {""}
backup = sys.argv[2]
saved = set(json.load(open(os.path.join(backup, "move.json")))["databases"])
files = {f.replace("%", "/") for f in os.listdir(os.path.join(backup, "db"))}
print("  databases in the backup:", ", ".join(sorted(saved)))
if want - saved or saved != files or "k2-threads.redb" not in saved:
    print("missing:", sorted(want - saved), "recorded but no file:", sorted(saved - files), "a file but not recorded:", sorted(files - saved))
    sys.exit(1)
PY3
    ok "K2 $v: the backup holds every database K2 had, Threads' store too"
    CWD="$ws1" cli k2 thread ws-one "thread made on K5 after the move" >"$S/th.out" 2>&1 || { cat "$S/th.out" >&2; fail "K5 (from $v): thread"; }
    has "K5 (from $v): thread" "$(CWD="$ws1" cli k2 thread ws-one 2>&1)" "thread made on K2 $v" "thread made on K5 after the move"
    k5move --back-to-k2 "$B" --wait 300
    [ "$rc" = 0 ] || { tail -40 "$SD/daemon.log" >&2; fail "K2 $v: back: exit $rc
$out
$err"; }
    has "K2 $v: back" "$out" "Back on K2 $v"
    ready_as K2 "$v" 60 || fail "K2 $v: the real K2 doesn't answer after going back ($(bs productName) $(bs version))"
    ok "back on the REAL K2 $v: /boot-status says K2 $v"
    has "K2 $v (back): k2 --version" "$(cli k2 --version 2>&1)" "k2 $v"
    # K5's default turns the new k5 command switch on (k5CliBeta, in the
    # home both share); after going back K2 reads it and links its own k2 at
    # its own k5 program beside its daemon. Said, not hidden: the one
    # difference this allows, and only that exact link.
    local now; now="$(rootside)"
    if [ "$now" != "$before" ] && [ "$(readlink "$H/.local/bin/k2" 2>/dev/null)" = "$H/.local/bin/k5-cli" ]; then
        note "K2 $v (back): ~/.local/bin/k2 is K2's own link to its k5 program (the k5 command switch K5 turned on in the shared settings), not the copy it was"
        now="$(printf '%s\n' "$now" | grep -v "^link $H/.local/bin/k2 -> ")"
        before="$(printf '%s\n' "$before" | grep -v " $H/.local/bin/k2\$")"
    fi
    [ "$now" = "$before" ] || fail "K2 $v (back): a root-side file or command isn't as it was:
before:
$before
now:
$now"
    ok "K2 $v (back): daemon, k5 program, unit, /usr/local/bin/k2, ~/.local/bin/k2 as they were (bytes, owner, mode, links); no /usr/local/bin/k5"
    # A server that went back may move again (its own k2 link, above, is no
    # half-done move).
    k5move --from-k2 "$REL" --dry-run
    [ "$rc" = 0 ] || fail "K2 $v (back): a new move's dry run: exit $rc
$err"
    ok "K2 $v (back): a new move's dry run passes every check"
    check_data "K2 $v (back)" "made on K2 before the move" "made on K5 after the move"
    has "K2 $v (back): workspace list" "$(cli k2 workspace list --json 2>&1)" "$ws2"
    ok "K2 $v (back): K2 reads its own rows and K5's (both workspaces, the heartbeat, both reminders)"
    CWD="$ws1" cli k2 remind "made on K2 after going back" --on 2030-01-03 --at 09:00 --json >"$S/r.out" 2>&1 || { cat "$S/r.out" >&2; fail "K2 $v (back): remind"; }
    check_data "K2 $v (back, after a write)" "made on K2 before the move" "made on K5 after the move" "made on K2 after going back"
    ok "K2 $v (back): K2 writes and reads back on the database K5 migrated"
    has "K2 $v (back): thread" "$(CWD="$ws1" cli k2 thread ws-one 2>&1)" "thread made on K2 $v" "thread made on K5 after the move"
    n="$(dbs_sound)" || fail "K2 $v (back): a database under ~/.k2 fails integrity_check"
    ok "K2 $v (back): $n databases under ~/.k2 pass integrity_check"
    if [ -n "$tid" ] && term_read "$tid" "made-on-k2-$v" 20; then ok "K2 $v (back): the live terminal is still readable"; else note "K2 $v (back): the live terminal (${tid:-none}) isn't readable after going back (the stand-in restart, as above)"; fi
    if [ -n "${gw_before:-}" ]; then
        gw_check "K2 $v (back)" "$d/bin/k2-daemon" "$gw_before" && ok "K2 $v (back): the skin gateway runs again from K2's binary and answers"
    fi

    # The guide's own script puts the database copies back: the real K2 runs
    # on them, with what was there at the move and nothing from after it, in
    # every store; what was there is kept.
    sed -n '/^# restore-k2-db.sh </,/^```$/p' "$REPO/docs/k5-server-move.md" | grep -v '^```$' >"$S/restore-k2-db.sh"
    grep -q '^systemctl start' "$S/restore-k2-db.sh" || fail "the guide has no restore script"
    # As root plays it here.
    mkdir -p "$S/rootid"; printf '#!/bin/sh\n[ "$*" = -u ] && { echo 0; exit 0; }\nexec %s "$@"\n' "$(command -v id)" >"$S/rootid/id"; chmod +x "$S/rootid/id"
    restore() { PATH="$S/rootid:$SHIMS:$REAL_PATH" sh "$S/restore-k2-db.sh" "$@" >"$S/restore.out" 2>&1; }
    no_restore() { # no_restore <what> <want>: the last run refused before it stopped anything
        grep -qF -- "$2" "$S/restore.out" && grep -qF "nothing was changed" "$S/restore.out" && [ "$(cat "$SD/pid")" = "$was_pid" ] && kill -0 "$was_pid" && ! ls -d "$H"/k2-before-restore-* >/dev/null 2>&1 \
            || fail "K2 $v: the restore script, $1: $(cat "$S/restore.out")"
    }
    local was_pid; was_pid="$(cat "$SD/pid")"
    ! PATH="$SHIMS:$REAL_PATH" sh "$S/restore-k2-db.sh" "$B" >"$S/restore.out" 2>&1 || fail "K2 $v: the restore script runs without root"
    no_restore "not root" "Run this as root"
    ! restore "$B" no-such.service || fail "K2 $v: the restore script takes another unit"
    no_restore "another unit" "no-such.service"
    sed -i 's/"user":"k2"/"user":"someone"/' "$B/move.json"
    ! restore "$B" || fail "K2 $v: the restore script takes another user's backup"
    no_restore "another user's backup" "isn't a backup of k2-daemon.service run by k2"
    sed -i 's/"user":"someone"/"user":"k2"/; s/"databaseOrder":"redb-before-sqlite"/"databaseOrder":"unknown"/' "$B/move.json"
    ! restore "$B" || fail "K2 $v: the restore script takes Threads that may be newer than k2.db"
    no_restore "no note of the order" "doesn't say in which order its copies were made"
    sed -i 's/"databaseOrder":"unknown"/"databaseOrder":"redb-before-sqlite"/' "$B/move.json"
    ln -s /etc/hostname "$B/db/leak.db"
    ! restore "$B" || fail "K2 $v: the restore script follows a link"
    no_restore "a link in db/" "leak.db isn't a plain file"
    rm "$B/db/leak.db"
    # A copy that would be written outside ~/.k2: the script takes every name
    # in db/ that isn't hidden, so this one starts with a folder's.
    cp "$B/db/skin.db" "$B/db/vault%..%..%x.db"
    ! restore "$B" || fail "K2 $v: the restore script takes a name with .. in it"
    no_restore "a name with .. in it" "has .. in its name"
    rm "$B/db/vault%..%..%x.db"
    # A daemon it can't read isn't taken for K2's.
    chmod 0111 "$H/.local/bin/k2-daemon"
    ! restore "$B" || fail "K2 $v: the restore script takes a daemon it can't read"
    no_restore "a daemon it can't read" "can read"
    chmod 0755 "$H/.local/bin/k2-daemon"
    ! restore || fail "K2 $v: the restore script runs with no folder"
    no_restore "no folder" "Give the backup folder"
    # A copy that doesn't pass integrity_check: the daemon stays stopped.
    cp "$B/db/skin.db" "$S/skin.keep"; python3 - "$B/db/skin.db" <<'PY5'
import sys
p=sys.argv[1]; b=bytearray(open(p,"rb").read())
for i in range(4096, len(b)): b[i] ^= 0x5a
open(p,"wb").write(b)
PY5
    ! restore "$B" || fail "K2 $v: the restore script takes a damaged copy"
    grep -qF "Stopped partway. k2-daemon.service is left stopped" "$S/restore.out" && ! kill -0 "$was_pid" 2>/dev/null || fail "K2 $v: a damaged copy doesn't leave the daemon stopped: $(cat "$S/restore.out")"
    cp "$S/skin.keep" "$B/db/skin.db"
    # A subfolder that is gone is made again.
    rm -rf "$H/.k2/usage"; sleep 1
    restore "$B" || { cat "$S/restore.out" >&2; fail "K2 $v: the guide's restore script"; }
    grep -qx "k2.db: ok" "$S/restore.out" && ! grep -v '^Done\. ' "$S/restore.out" | grep -qv ': ok$' || fail "K2 $v: the restore script's checks: $(cat "$S/restore.out")"
    ready_as K2 "$v" 120 || { tail -30 "$SD/daemon.log" >&2; fail "K2 $v: not ready on the restored databases"; }
    check_data "K2 $v (restored)" "made on K2 before the move"
    ! printf '%s' "$rl" | grep -qF "made on K5 after the move" || fail "K2 $v: the restored databases have what K5 wrote: $rl"
    ! printf '%s' "$(cli k2 workspace list --json 2>&1)" | grep -qF "$ws2" || fail "K2 $v: the restored databases have K5's workspace"
    local th; th="$(CWD="$ws1" cli k2 thread ws-one 2>&1)"
    has "K2 $v (restored): thread" "$th" "thread made on K2 $v"
    ! printf '%s' "$th" | grep -qF "thread made on K5 after the move" || fail "K2 $v: the restored Threads have what K5 wrote: $th"
    # The next post's number is above every line's, whatever was posted while
    # the copies were made, and no line goes.
    CWD="$ws1" cli k2 thread ws-one "thread after the restore" >"$S/th.out" 2>&1 || { cat "$S/th.out" >&2; fail "K2 $v (restored): thread"; }
    CWD="$ws1" cli k2 thread ws-one >"$S/th.after" 2>&1 || fail "K2 $v (restored): reading the Threads: $(cat "$S/th.after")"
    printf '%s\n' "$th" >"$S/th.before"
    python3 - "$S/th.before" "$S/th.after" <<'PY4' || fail "K2 $v: after the restore a new post doesn't come after every line"
import re, sys
def lines(p):
    return {int(m[1]): m[2] for m in re.finditer(r"^\[(\d+)\] (.*)$", open(p).read(), re.M)}
before, after = lines(sys.argv[1]), lines(sys.argv[2])
new = [n for n, t in after.items() if "thread after the restore" in t]
print("  Threads restored:", before, "then", new)
lost = {n: t for n, t in before.items() if after.get(n) != t}
sys.exit(0 if before and len(new) == 1 and new[0] > max(before) and not lost else 1)
PY4
    ls "$H"/k2-before-restore-*/k2.db "$H"/k2-before-restore-*/k2-threads.redb >/dev/null || fail "K2 $v: the replaced databases weren't kept"
    n="$(dbs_sound)" || fail "K2 $v (restored): a database fails integrity_check"
    [ ! -e "$H/x.db" ] && [ ! -e "$H/.k2/x.db" ] || fail "K2 $v: the restore script wrote outside its folders"
    ok "K2 $v: the guide's restore script puts every copy back; the real K2 has what was there at the move, nothing since, and a new Thread post keeps the old lines"

    # Stop this server before the next.
    kill "$(cat "$SD/pid")" 2>/dev/null || true
    pkill -f "$S/" 2>/dev/null || true
    sleep 2
    pkill -9 -f "$S/" 2>/dev/null || true
}

make_release
ok "K5 $VER release folder (the TEST key; the debug k5-cli trusts it under its test stand-in)"
for v in "${VERSIONS[@]}"; do fetch_k2 "$v"; done
update_k2_as_the_guide_says
for v in "${VERSIONS[@]}"; do run_version "$v"; done

echo
[ "${#NOTES[@]}" -eq 0 ] || printf 'NOTE: %s\n' "${NOTES[@]}"
if [ "${#LATE[@]}" -gt 0 ]; then
    printf 'FAIL (late): %s\n' "${LATE[@]}" >&2
    echo "k5 server move with real K2: $pass passed, ${#LATE[@]} failed" >&2
    exit 1
fi
echo "k5 server move with real K2 (${VERSIONS[*]}): $pass passed"
