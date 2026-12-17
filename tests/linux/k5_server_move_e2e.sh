#!/usr/bin/env bash
# k5 daemon install --from-k2 / --back-to-k2, end to end, on Linux, with the
# REAL brand-k5 k5-cli and k2-daemon (debug builds) and a fake K2 server in a
# temp folder. Nothing outside the temp folder is written: the debug build's
# K2_TEST_MOVE_ROOT stands in for / (the unit's drop-in folder, the root
# helper, /var/backups, /proc) and K2_TEST_SERVER_ROOT for the daemon's
# server facts. No root, no real systemd, no network.
#
#   bash tests/linux/k5_server_move_e2e.sh <k5-cli> <k2-daemon> <k2-root-helper> <k2-root-helper-testsign>
#
# Build them first, brand k5 (on a compute node, never the M5):
#   K2_BRAND_DIR=$PWD/brand/k5 cargo build -p k2-daemon -p k5-cli --bins
#   K2_BRAND_DIR=$PWD/brand/k5 cargo build -p k2-root-helper --features test-keys --bins --examples
#
# Every release file is signed for real with the TEST key (testsign): the
# daemon and k5-cli as update-key signatures ("file:<asset>\tversion:<v>"),
# the root helper as a root-helper signature. Only a debug k5-cli under
# K2_TEST_MOVE_ROOT trusts that key; it checks them in-process (no minisign).
#
# Stand-ins on PATH (a debug build under the stand-in takes programs from the
# test's PATH): systemctl (show / cat / daemon-reload / restart over the temp
# unit files; restart stops the main process and starts ExecStart= with the
# unit's Environment=, recording its exit status), getent (the daemon user
# "k2" is this test's own user, home under the temp root), runuser, sqlite3
# (the node's, or python3's), cp. Failure injection, one step at a time:
# $SD/fail-daemon-reload, $SD/fail-restart, $SD/hold (the next start finds a
# K5 desktop entry: K5 holds, exit 77), $SD/slow (the next start comes 6 s
# late), $WORK/fail-cp (cp fails when its argv holds that text),
# $WORK/fail-sqlite, and a read-only root helper folder. After each, the
# printed --back-to-k2 command must bring back a working K2 with every
# root-side file as the backup has it.
#
# The fake K2 daemon is python3 behind a K2 brand mark: it writes
# ~/.k2/daemon.port and answers /boot-status (version from a file, so a
# test can play another K2). It starts as the move's floor (SERVER_FROM in
# move_k2.rs); later K2 releases (0.46.19, 0.46.20 and the
# bridge) each move and come back too. K2's provisioning layout is played
# for the commands: /usr/local/bin/k2 a copy of the CLI (the daemon user's),
# no k5, and a stale copy at ~/.local/bin/k2. After the move every k2 and k5
# on PATH runs K5's CLI. Tests fail loudly; there are no skips.
set -euo pipefail

K5CLI="$(realpath "${1:?usage: $0 <k5-cli> <k2-daemon> <k2-root-helper> <testsign>}")"
DAEMON="$(realpath "${2:?k2-daemon}")"
HELPER="$(realpath "${3:?k2-root-helper}")"
TESTSIGN="$(realpath "${4:?k2-root-helper-testsign}")"
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
# The fake K2 starts at the move's floor (SERVER_FROM in move_k2.rs), and
# BELOW is the release just under it: never a pinned number. BRIDGE is the
# desktop bridge (brand/k2-bridge-version.txt), the last K2.
MOVE_RS="$REPO/crates/k5-cli/src/families/daemon/move_k2.rs"
K2V="$(sed -n 's/^pub const SERVER_FROM: &str = "\([0-9][0-9.]*\)";$/\1/p' "$MOVE_RS")"
printf '%s\n' "$K2V" | grep -Eq '^[0-9]+\.[0-9]+\.[1-9][0-9]*$' || { echo "FAIL: move_k2.rs names no SERVER_FROM x.y.z (z > 0)" >&2; exit 1; }
BELOW="${K2V%.*}.$(( ${K2V##*.} - 1 ))"
BRIDGE="$(grep -v '^[[:space:]]*#' "$REPO/brand/k2-bridge-version.txt" | grep -v '^[[:space:]]*$' | head -n 1 | tr -d ' ')"

[ "$(uname -s)" = Linux ] || { echo "FAIL: Linux only" >&2; exit 1; }
for t in python3 curl sha256sum setsid timeout; do
    command -v "$t" >/dev/null || { echo "FAIL: $t is required" >&2; exit 1; }
done

# The node may hand the job a group-writable umask; the move refuses to make
# its backup under a folder anyone but root (here: this user) may write.
umask 022
pass=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "  ok $*"; pass=$((pass + 1)); }

WORK="$(mktemp -d -t k5-move-e2e-XXXXXX)"
ROOT="$WORK/root"
H="$ROOT/home/k2"
SD="$WORK/sd"
SHIMS="$WORK/shims"
REL="$WORK/rel"
mkdir -p "$ROOT/etc/systemd/system" "$ROOT/usr/local/libexec" "$ROOT/usr/local/bin" "$ROOT/etc/k2-root-helper" \
    "$H/.k2/apps/a1" "$H/.local/bin" "$SD" "$SHIMS" "$REL" "$WORK/callerhome" "$WORK/rt/run" "$WORK/rt/tmp" "$WORK/agentshim"
chmod 0700 "$WORK/rt/run"
cleanup() {
    local p
    p="$(cat "$SD/pid" 2>/dev/null || true)"
    [ -z "$p" ] || kill "$p" 2>/dev/null || true
    pkill -f "$WORK" 2>/dev/null || true
    sleep 1
    pkill -9 -f "$WORK" 2>/dev/null || true
    chmod -R u+w "$WORK" 2>/dev/null || true
    if [ "${KEEP_WORK:-0}" = 1 ]; then echo "work kept: $WORK"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT
UNIT=k2-daemon.service
UNITF="$ROOT/etc/systemd/system/$UNIT"
ARCH="$(uname -m)"
case "$ARCH" in x86_64|amd64) ARCH=x86_64 ;; aarch64|arm64) ARCH=aarch64 ;; *) fail "arch $ARCH" ;; esac
VER="$(sed -n 's/^version = "\([0-9][0-9]*\.[0-9][0-9]*\.[0-9][0-9]*\(-rc\.[0-9][0-9]*\)\{0,1\}\)"$/\1/p' "$REPO/crates/k2-daemon/Cargo.toml" | head -n1)"
[ -n "$VER" ] || fail "no daemon version"
REALPATH_PATH="$PATH"
REAL_CP="$(command -v cp)"
REAL_SQLITE="$(command -v sqlite3 || true)"

# ── Stand-ins ──────────────────────────────────────────────────────────
cat >"$SHIMS/getent" <<SH
#!/bin/sh
[ "\$1" = passwd ] && [ "\$2" = k2 ] && { echo "k2:x:$(id -u):$(id -g)::$H:/bin/sh"; exit 0; }
[ "\$1" = passwd ] && [ -z "\${2:-}" ] && { echo "root:x:0:0:root:/root:/bin/sh"; echo "k2:x:$(id -u):$(id -g)::$H:/bin/sh"; exit 0; }
exit 2
SH
# cut_here <what>: the line a stand-in runs to end the move right there, as
# a power cut or a kill does (the stand-in's parent is the move itself), when
# $WORK/cut-<what> holds a text its words have.
cut_here() { printf 'if [ -f "%s/cut-%s" ]; then case "$*" in *"$(cat "%s/cut-%s")"*) rm -f "%s/cut-%s"; kill -9 "$PPID"; exit 1 ;; esac; fi\n' "$WORK" "$1" "$WORK" "$1" "$WORK" "$1"; }
cat >"$SHIMS/mv" <<SH
#!/bin/sh
"$(command -v mv)" "\$@" || exit \$?
$(cut_here mv)
SH
cat >"$SHIMS/ln" <<SH
#!/bin/sh
$(cut_here ln)
[ ! -f "$WORK/fail-ln" ] || { echo "ln: injected failure" >&2; exit 1; }
exec "$(command -v ln)" "\$@"
SH
cat >"$SHIMS/runuser" <<'SH'
#!/bin/sh
[ "$1" = "-u" ] && [ "$3" = "--" ] || { echo "runuser shim: bad argv $*" >&2; exit 97; }
shift 3
exec "$@"
SH
cat >"$SHIMS/cp" <<SH
#!/bin/sh
$(cut_here cp)
[ ! -f "$WORK/hup" ] || { rm -f "$WORK/hup"; kill -HUP "\$PPID"; }
if [ -f "$WORK/fail-cp" ]; then
    case "\$*" in *"\$(cat "$WORK/fail-cp")"*) echo "cp: \$(cat "$WORK/fail-cp-says" 2>/dev/null || echo injected failure)" >&2; exit 1 ;; esac
fi
exec "$REAL_CP" "\$@"
SH
cat >"$SHIMS/sqlite3" <<SH
#!/bin/sh
[ ! -f "$WORK/fail-sqlite" ] || { echo "sqlite3: \$(cat "$WORK/fail-sqlite")" >&2; exit 1; }
[ ! -f "$WORK/int" ] || { rm -f "$WORK/int"; kill -INT "\$PPID"; }
[ ! -f "$WORK/shrink" ] || cat "$WORK/shrink" >"$ROOT/test-free-bytes"
[ "\$1" = "-init" ] && [ "\$2" = /dev/null ] || { echo "sqlite3 shim: the move must pass -init /dev/null first (got \$*)" >&2; exit 98; }
if [ -n "$REAL_SQLITE" ]; then exec "$REAL_SQLITE" "\$@"; fi
exec python3 "$WORK/sqlite3.py" "\$@"
SH
cat >"$WORK/sqlite3.py" <<'PY'
# python3's sqlite3 for a node with no sqlite3: -init, -cmd, -readonly, .backup 'x', SQL.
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
# systemctl over the temp unit files.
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
[ ! -f "\$SD/fail-\$1" ] || { echo "systemctl: injected failure of \$1" >&2; exit 1; }
case "\$1" in
    show)
        u="\$2"; shift 2
        while [ \$# -gt 0 ]; do [ "\$1" = -p ] && { echo "\$2=\$(prop "\$u" "\$2")"; shift 2; continue; }; shift; done ;;
    cat)
        [ -f "\$(unitfile "\$2")" ] || exit 1
        echo "# \$(unitfile "\$2")"; cat "\$(unitfile "\$2")"
        for d in \$(dropins "\$2"); do echo; echo "# \$d"; cat "\$d"; done ;;
    daemon-reload) : ;;
    restart)
        u="\$2"
        if alive; then
            p="\$(cat "\$SD/pid")"; kill -TERM "\$p" 2>/dev/null || true
            for _ in \$(seq 1 200); do kill -0 "\$p" 2>/dev/null || break; sleep 0.1; done
            kill -KILL "\$p" 2>/dev/null || true
            for _ in \$(seq 1 50); do kill -0 "\$p" 2>/dev/null || break; sleep 0.1; done
        fi
        rm -f "\$SD/status" "\$SD/pid"
        exe="\$(last "\$u" ExecStart)"
        envs=()
        while IFS= read -r e; do [ -n "\$e" ] && envs+=("\$e"); done < <(all "\$u" | sed -n 's/^Environment=//p')
        if [ -f "\$SD/hold" ]; then
            rm -f "\$SD/hold"
            mkdir -p "\$ROOT/usr/share/applications"; : >"\$ROOT/usr/share/applications/dev.k5.app.desktop"
        fi
        delay=0
        if [ -f "\$SD/slow" ]; then rm -f "\$SD/slow"; delay=6; fi
        # The supervisor holds none of the caller's descriptors (the move reads
        # systemctl's output to its end, as it does the real one's).
        ( sleep "\$delay"; setsid -w sh -c 'echo \$\$ >"\$0"; exec env -i "\$@"' "\$SD/pid" "\${envs[@]}" "\$exe" >>"\$SD/daemon.log" 2>&1 </dev/null; echo \$? >"\$SD/status" ) >/dev/null 2>&1 </dev/null &
        [ "\$delay" = 0 ] || exit 0
        for _ in \$(seq 1 50); do [ -s "\$SD/pid" ] && break; sleep 0.1; done
        [ ! -f "\$SD/cut-restart" ] || { rm -f "\$SD/cut-restart"; kill -9 "\$PPID"; }
        [ -s "\$SD/pid" ] ;;
    *) echo "systemctl shim: \$1 is not played here" >&2; exit 1 ;;
esac
SH
chmod +x "$SHIMS"/*
export PATH="$SHIMS:$PATH"

# ── The fake K2 (the bridge) server ─────────────────────────────────────────
echo "$K2V" >"$WORK/k2-version"
cat >"$WORK/fake_k2.py" <<PY
import http.server, json, os
home = os.environ["HOME"]
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/boot-status":
            self.send_response(404); self.end_headers(); return
        v = open("$WORK/k2-version").read().strip()
        b = json.dumps({"version": v, "phase": "ready", "productName": "K2", "cliName": "k2"}).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
    def log_message(self, *a): pass
s = http.server.HTTPServer(("127.0.0.1", 0), H)
open(os.path.join(home, ".k2", "daemon.port"), "w").write(str(s.server_address[1]))
s.serve_forever()
PY
mark() { printf 'K5_BRAND_MARK=%s' "$1"; head -c $((32 - 14 - ${#1})) /dev/zero; }
{ printf '#!/bin/sh\nexec python3 %s\n' "$WORK/fake_k2.py"; mark k2; printf '\n'; } >"$H/.local/bin/k2-daemon"
chmod 0755 "$H/.local/bin/k2-daemon"
cp "$H/.local/bin/k2-daemon" "$WORK/k2-daemon.orig"
printf 'K2 %s k5-cli (brand k2, off by default)\n' "$K2V" >"$H/.local/bin/k5-cli"
chmod 0755 "$H/.local/bin/k5-cli"
# K2's commands as provisioning leaves them: /usr/local/bin/k2 a copy of
# K2's CLI owned by the daemon user (here: the test's user), no k5; and a
# stale copy in ~/.local/bin, first on a login shell's PATH.
k2cli() { printf '#!/bin/bash\n# K2 CLI (a stand-in)\nK2_CLI_VERSION="%s"\necho "K2 CLI %s"\n' "$1" "$1"; }
k2cli "$K2V" >"$ROOT/usr/local/bin/k2"; chmod 0755 "$ROOT/usr/local/bin/k2"
k2cli "$BELOW" >"$H/.local/bin/k2"; chmod 0755 "$H/.local/bin/k2"
printf 'old root helper %s\n' "$K2V" >"$ROOT/usr/local/libexec/k2-root-helper"
chmod 0755 "$ROOT/usr/local/libexec/k2-root-helper"
# The App engine K2 installed (what runs Apps in containers): the move never
# replaces it, K5's daemon does after its first start.
printf 'the App engine of K2 %s\n' "$K2V" >"$ROOT/usr/local/libexec/k2-app-engine"
chmod 0755 "$ROOT/usr/local/libexec/k2-app-engine"
printf 'user = "k2"\nunit = "k2-daemon.service"\nscope = "system"\n' >"$ROOT/etc/k2-root-helper/daemon.toml"
printf "K2 $K2V's file\n" >"$H/.k2/k2-was-here.txt"
printf 'not a database\n' >"$H/.k2/fake.db"
# A tunnel certificate and key, as a K2 server with a name has them: the
# move's backup keeps both (tunnel/), as they were.
printf -- '-----BEGIN CERTIFICATE-----\nk2 stand-in\n-----END CERTIFICATE-----\n' >"$H/.k2/tunnel-cert.pem"
printf -- '-----BEGIN PRIVATE KEY-----\nk2 stand-in\n-----END PRIVATE KEY-----\n' >"$H/.k2/tunnel-key.pem"
chmod 0600 "$H/.k2/tunnel-key.pem"
cp "$H/.k2/tunnel-cert.pem" "$WORK/tunnel-cert.pem.orig"; cp "$H/.k2/tunnel-key.pem" "$WORK/tunnel-key.pem.orig"
python3 - "$H/.k2/notes.db" "$H/.k2/apps/a1/app.sqlite" <<'PY'
import sqlite3, sys
for p in sys.argv[1:]:
    c = sqlite3.connect(p); c.execute("PRAGMA journal_mode=WAL"); c.execute("create table t(x)")
    c.executemany("insert into t values (?)", [(i,) for i in range(500)]); c.commit(); c.close()
PY
cat >"$UNITF" <<UNIT
[Unit]
Description=K2 daemon (headless server)

[Service]
Type=simple
User=k2
Environment=HOME=$H
Environment=PATH=$REALPATH_PATH
Environment=K2_TEST_SERVER_ROOT=$ROOT
Environment=XDG_RUNTIME_DIR=$WORK/rt/run
Environment=TMPDIR=$WORK/rt/tmp
Environment=K2_RUNTIME_DIR=
Environment=RUNTIME_DIRECTORY=
Environment=K2_HEARTBEAT_NO_SELF_HEAL=1
Environment=K2SO_WATCHDOG_DISABLED=1
Environment=K2_TEST_AGENT_SHIM_DIR=$WORK/agentshim
ExecStart=$H/.local/bin/k2-daemon
Restart=always
RestartSec=2
KillMode=process

[Install]
WantedBy=multi-user.target
UNIT
cp "$UNITF" "$WORK/unit.orig"
systemctl restart "$UNIT" || fail "the fake K2 didn't start"

bs() { # bs <field>: the running daemon's /boot-status field
    local port
    [ -f "$H/.k2/daemon.port" ] || { echo ""; return; }
    port="$(cat "$H/.k2/daemon.port" 2>/dev/null || true)"
    [ -n "$port" ] || { echo ""; return; }
    curl -sS --noproxy '*' --max-time 4 "http://127.0.0.1:$port/boot-status" 2>/dev/null \
        | python3 -c "import json,sys; print(json.load(sys.stdin).get('$1',''))" 2>/dev/null || echo ""
}
for _ in $(seq 1 100); do [ "$(bs version)" = $K2V ] && break; sleep 0.1; done
[ "$(bs productName)" = K2 ] || fail "the fake K2 doesn't answer /boot-status"
ok "fake K2 $K2V running under $UNIT (pid $(cat "$SD/pid"))"

# What every failure point's printed --back-to-k2 must restore exactly.
rootside() {
    local f
    for f in "$H/.local/bin/k2-daemon" "$H/.local/bin/k5-cli" "$ROOT/usr/local/libexec/k2-root-helper" \
        "$UNITF" "$ROOT/etc/k2-root-helper/daemon.toml" "$ROOT/usr/local/bin/k2" "$ROOT/usr/local/bin/k5" "$H/.local/bin/k2"; do
        if [ -L "$f" ]; then echo "link $f -> $(readlink "$f")"
        elif [ -e "$f" ]; then echo "$(sha256sum "$f" | awk '{print $1}') $(stat -c '%a %u' "$f")"
        else echo "absent $f"; fi
    done
    ls -A "$UNITF.d" 2>/dev/null || true
}
ORIG="$(rootside)"
WANT_ROOTSIDE="$ORIG"

# ── The K5 release folder ──────────────────────────────────────────────
sig2() { # sig2 <file> <asset>: an update-key-style signature with the TEST key
    "$TESTSIGN" comment "$1" "$(printf 'file:%s\tversion:%s' "$2" "$VER")" >"$1.sig2"
}
release() { # release <dir>
    local d="$1" da="k2-daemon-linux-$ARCH" ka="k5-cli-linux-$ARCH" ra="k2-root-helper-linux-$ARCH" proto
    mkdir -p "$d"
    cp "$DAEMON" "$d/$da"; sig2 "$d/$da" "$da"
    cp "$K5CLI" "$d/$ka"; sig2 "$d/$ka" "$ka"; (cd "$d" && sha256sum "$ka" >"$ka.sha256")
    cp "$HELPER" "$d/$ra"
    # The marker's version may be a release candidate (v=0.47.5-rc.6).
    proto="$(LC_ALL=C grep -a -o 'K2_ROOT_HELPER_BUILD v=[0-9.]*\(-rc\.[0-9]*\)\{0,1\} proto=[0-9]*' "$d/$ra" | head -n1 | sed 's/.*proto=//')"
    [ -n "$proto" ] || fail "the root helper build has no marker"
    "$TESTSIGN" sig "$d/$ra" "$VER" "$proto" "$ARCH" >"$d/$ra.sig"
    (cd "$d" && sha256sum "$ra" >"$ra.sha256")
    cat >"$d/daemon-latest.json" <<JSON
{
  "version": "$VER",
  "platforms": {
    "linux-$ARCH": {
      "url": "https://dl.example.invalid/v$VER/$da",
      "sha256": "$(sha256sum "$d/$da" | awk '{print $1}')",
      "sig2": "https://dl.example.invalid/v$VER/$da.sig2"
    }
  }
}
JSON
}
# The release's App engine, with its signature (optional in the folder): an
# ELF header for this arch, the engine's build marker and the brand's mark.
engine() { # engine <dir> <version> <brand>
    local e="$1/k2-app-engine-linux-$ARCH"
    python3 - "$e" "$2" "$ARCH" "$3" <<'PY'
import struct, sys
path, version, arch, brand = sys.argv[1:]
h = bytearray(64); h[0:4] = b"\x7fELF"; h[4] = 2; h[5] = 1
h[18:20] = struct.pack("<H", {"x86_64": 62, "aarch64": 183}[arch])
mark = ("K5_BRAND_MARK=" + brand).encode().ljust(32, b"\0")
open(path, "wb").write(bytes(h) + b"\0pad\0" + ("K2_APP_ENGINE_BUILD v=%s proto=3 arch=%s;" % (version, arch)).encode() + b"\0" + mark + b"\0")
PY
    "$TESTSIGN" engine-sig "$e" "$2" 3 "$ARCH" >"$e.sig"
}
release "$REL"
ok "release folder: K5 $VER for linux-$ARCH, every file signed with the TEST key (update-key and root-helper forms)"

# ── Running the move ───────────────────────────────────────────────────
# The move is run as the guide has it: from a folder only root can enter
# (/root/k5-<version>). Here that is a folder this test closes to itself
# once it is in it, so a program of the move that needs its caller's folder
# fails, as the daemon user's would on a server.
CLOSED="$WORK/closed"
mkdir "$CLOSED"
k5() { # k5 <args...>: sets out, err, rc
    set +e
    out="$(if [ "${1:-} ${2:-}" = "daemon install" ]; then cd "${K5_CWD:-$CLOSED}" && [ -n "${K5_CWD:-}" ] || chmod 0000 "$CLOSED"; fi
        env -u K2_HOME -u K2_PORT -u K2_HOST -u K2_HOOK_SOCK -u K2_HOOK_TOKEN -u K2_TOKEN -u K2_SESSION_ID \
        HOME="$WORK/callerhome" K2_TEST_MOVE_ROOT="$ROOT" TMPDIR="$WORK/rt/tmp" timeout 600 "$K5CLI" "$@" 2>"$WORK/err")"
    rc=$?
    set -e
    chmod 0700 "$CLOSED"
    err="$(cat "$WORK/err")"
}
snapshot() { # what must not change on a refusal
    { find "$ROOT/etc" "$ROOT/usr" "$H/.local" -type f -exec sha256sum {} + | sort
      [ -d "$ROOT/var" ] && find "$ROOT/var" | sort
      ls -a "$H"; } 2>/dev/null
}
WANT_PRODUCT=K2
refused() { # refused <name> <want in stderr> <args...>
    local name="$1" want="$2"; shift 2
    local before; before="$(snapshot)"
    k5 daemon install "$@"
    [ "$rc" = 1 ] || fail "$name: exit $rc (want 1)
out: $out
err: $err"
    printf '%s' "$err" | grep -qF -- "$want" || fail "$name: stderr lacks '$want':
$err"
    [ "$(snapshot)" = "$before" ] || fail "$name: something changed"
    [ "$(bs productName)" = "$WANT_PRODUCT" ] || fail "$name: $WANT_PRODUCT stopped answering"
    ok "refused, nothing changed: $name"
}
ready_as() { # ready_as <K2|K5|any> <seconds>: wait for a ready daemon of that product
    local want="$1" n="$2" p
    for _ in $(seq 1 "$n"); do
        p="$(bs productName)"
        if [ "$(bs phase)" = ready ] && { [ "$want" = any ] && [ -n "$p" ] || [ "$p" = "$want" ]; }; then echo "$p"; return 0; fi
        sleep 1
    done
    return 1
}

echo "== help, usage, study =="
k5 daemon install --from-k2 --help
[ "$rc" = 0 ] || fail "help exit $rc: $err"
for w in "Usage: k5 daemon install --from-k2 <release folder>" "--back-to-k2 <backup folder>" "keep-k2-home.json" "study server-move"; do
    printf '%s' "$out" | grep -qF -- "$w" || fail "help lacks '$w': $out"
done
ok "k5 daemon install --from-k2 --help: the move's own page"
k5 daemon install --back-to-k2 --help
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF -- "--back-to-k2" || fail "back help: $rc $err"

# 0.47.5 held --from-k2 (FROM_K2_OPEN in move_k2.rs); 0.47.6 opens it, and
# this test runs the move itself.
grep -qx 'pub const FROM_K2_OPEN: bool = true;' "$MOVE_RS" || fail "--from-k2 is held (FROM_K2_OPEN isn't true in $MOVE_RS)"
k5 daemon install --from-k2 --help
printf '%s' "$out" | grep -qF "comes in 0.47.6" && fail "the help still names the 0.47.5 hold: $out"
ok "--from-k2 is open: its help names no hold"

k5 daemon install --from-k2 "$REL" --version 0.47.2
[ "$rc" = 2 ] && printf '%s' "$err" | grep -qF "doesn't go with --from-k2" || fail "usage: rc $rc $err"
ok "a stray install flag beside --from-k2 is a usage error (exit 2)"
k5 study server-move
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "study server-move" && printf '%s' "$out" | grep -qF "daemon install --from-k2 F" \
    || fail "study page: rc $rc out: $out err: $err"
# The line about K2's own k5-cli after going back names no command the
# brand renames (a "k2 --version" there would print as "k5 --version").
printf '%s' "$out" | grep -qF "running it with --version still answers with K2's version." || fail "study page: the going-back version line: $out"
printf '%s' "$out" | grep -qF -- "k5 --version still answers" && fail "study page: the going-back line names k5 --version: $out"
ok "k5 study server-move prints the page"
# The restore script K5's page prints is the guide's, name for name (the
# real-K2 test runs the guide's).
printf '%s\n' "$out" | sed -n '/^    # restore-k2-db.sh </,/^    echo "Done\. /p' | sed 's/^    //' >"$WORK/restore.page"
sed -n '/^# restore-k2-db.sh </,/^echo "Done\. /p' "$REPO/docs/k5-server-move.md" >"$WORK/restore.guide"
[ -s "$WORK/restore.guide" ] && cmp "$WORK/restore.page" "$WORK/restore.guide" || fail "the page's restore script isn't the guide's"
ok "the page's restore script is the guide's"
# As K5 prints it, the page still names K2's own things: the unit's user, the
# command's path.
for want in "sudo sh install-daemon.sh --user \"k2\" --version $BRIDGE --no-service" "/usr/local/bin/k2 --version as the daemon user" "UPDATE K2 (" "In the K2 app, connected" "k5 hostchat rollback --accept-data-loss"; do
    printf '%s' "$out" | grep -qF -- "$want" || fail "the page as K5 prints it lacks '$want': $out"
done
ok "the page as K5 prints it names K2's user, path and app"

echo "== refusals: each changes nothing =="
before="$(snapshot)"
k5 daemon install --from-k2 "$REL" --dry-run
[ "$rc" = 0 ] || fail "dry run exit $rc: $err"
printf '%s' "$out" | grep -qF "DRY RUN" || fail "dry run: $out"
printf '%s' "$out" | grep -qF "added as $ROOT/etc/systemd/system/$UNIT.d/k5-exit-77.conf" || fail "dry run exit 77 line: $out"
printf '%s' "$out" | grep -qF "databases:      2 under" || fail "dry run: two databases (fake.db is no database): $out"
printf '%s' "$out" | grep -qF "commands:       $ROOT/usr/local/bin/k5: K5's k5 CLI (owner k2)" || fail "dry run: the k5 command line: $out"
printf '%s' "$out" | grep -qF "$ROOT/usr/local/bin/k2 → k5" || fail "dry run: the k2 link line: $out"
printf '%s' "$out" | grep "App engine: " | grep -qF "k2-app-engine-linux-$ARCH isn't in the release folder: K5 downloads it after its first start, and Apps run on the current one until then." \
    || fail "dry run: no App engine line: $out"
printf '%s' "$out" | grep -qF "$H/.local/bin/k2 → $ROOT/usr/local/bin/k5 (as k2)" || fail "dry run: the ~/.local/bin/k2 line: $out"
[ "$(snapshot)" = "$before" ] || fail "the dry run changed something"
ok "--dry-run: the plan (exit-77 drop-in, 2 databases), nothing changed; run from a folder no program of the move can enter"
K5_CWD="$WORK" k5 daemon install --from-k2 rel --dry-run
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "linux-$ARCH from $REL" || fail "a relative release folder: rc $rc $out $err"
[ "$(snapshot)" = "$before" ] || fail "the dry run with a relative folder changed something"
ok "a relative release folder is taken from the folder the owner is in"

mkdir -p "$ROOT/usr/share/applications"; : >"$ROOT/usr/share/applications/dev.k5.app.desktop"
refused "a desktop app (K5's entry)" "isn't a server by K5's rule: a K2 or K5 desktop app is installed ($ROOT/usr/share/applications/dev.k5.app.desktop)" --from-k2 "$REL"
rm -rf "$ROOT/usr/share"
echo "$BELOW" >"$WORK/k2-version"
refused "K2 below the floor ($BELOW)" "the move starts from K2 $K2V or newer" --from-k2 "$REL"
echo "$K2V" >"$WORK/k2-version"
mkdir -p "$H/.config/systemd/user"; : >"$H/.config/systemd/user/k2-daemon.service"
# A stale user unit file (an old install's: neither enabled nor running)
# beside the running system unit doesn't block the move: it is left where
# it is, recorded and said.
before="$(snapshot)"
k5 daemon install --from-k2 "$REL" --dry-run
[ "$rc" = 0 ] || fail "a stale user unit file blocked the dry run: $rc $err"
printf '%s' "$out" | grep -qF "Ignored $H/.config/systemd/user/k2-daemon.service: a user unit file that is neither enabled nor running" || fail "no Ignored line: $out"
[ "$(snapshot)" = "$before" ] || fail "the dry run with a stale user unit changed something"
ok "a stale user unit file beside the system unit: ignored (said), the move goes on"
# Enabled, it competes: refused.
mkdir -p "$H/.config/systemd/user/default.target.wants"
ln -s ../k2-daemon.service "$H/.config/systemd/user/default.target.wants/k2-daemon.service"
refused "a competing user unit (enabled)" "A user unit for the daemon is here too" --from-k2 "$REL"
printf '%s' "$err" | grep -qF "enabled (" || fail "the refusal doesn't say the user unit is enabled: $err"
# A K2 run by a systemd user unit (install-daemon.sh's), no system unit:
# refused with the next step, not "there is no system unit".
mv "$UNITF" "$WORK/unit.away"
refused "a user unit's K2 (no system unit)" "K2 runs here from a systemd user unit ($H/.config/systemd/user/k2-daemon.service)" --from-k2 "$REL"
printf '%s' "$err" | grep -qF "Next step: none now. Keep this server on K2" || fail "the user unit's refusal has no next step: $err"
mv "$WORK/unit.away" "$UNITF"
rm -rf "$H/.config"
mkdir "$H/.k5"
refused "a ~/.k5 already there" "$H/.k5 exists" --from-k2 "$REL"
rmdir "$H/.k5"
refused "an unknown unit" "There is no system unit k2-daemon-std.service" --from-k2 "$REL" --unit k2-daemon-std
refused "another unit name" "--unit sshd.service" --from-k2 "$REL" --unit sshd
BAD="$WORK/rel-bad"; release "$BAD"; printf 'x' >>"$BAD/k2-daemon-linux-$ARCH"
refused "a daemon changed after signing" "MINISIGN VERIFICATION FAILED for k2-daemon-linux-$ARCH" --from-k2 "$BAD"
BAD2="$WORK/rel-k2cli"; release "$BAD2"; cp "$H/.local/bin/k2-daemon" "$BAD2/k5-cli-linux-$ARCH"; sig2 "$BAD2/k5-cli-linux-$ARCH" "k5-cli-linux-$ARCH"
(cd "$BAD2" && sha256sum "k5-cli-linux-$ARCH" >"k5-cli-linux-$ARCH.sha256")
refused "a signed program with K2's brand mark" "k5-cli-linux-$ARCH is another product's (brand mark: k2)" --from-k2 "$BAD2"
BAD3="$WORK/rel-helper"; release "$BAD3"; printf 'x' >>"$BAD3/k2-root-helper-linux-$ARCH"
refused "a root helper changed after signing" "ROOT HELPER NOT VERIFIED (k2-root-helper-linux-$ARCH)" --from-k2 "$BAD3"
BAD4="$WORK/rel-sha"; release "$BAD4"; echo "0000  k5-cli-linux-$ARCH" >"$BAD4/k5-cli-linux-$ARCH.sha256"
refused "a wrong k5-cli sha256" "SHA256 MISMATCH for k5-cli-linux-$ARCH" --from-k2 "$BAD4"
BAD5="$WORK/rel-k2ver"; release "$BAD5"; sed -i "s/\"version\": \"$VER\"/\"version\": \"$K2V\"/" "$BAD5/daemon-latest.json"
refused "a K2 release folder" "says version $K2V: not a K5 release that keeps a server's home" --from-k2 "$BAD5"
BAD6="$WORK/rel-missing"; release "$BAD6"; rm "$BAD6/k2-root-helper-linux-$ARCH.sig"
refused "a missing root helper signature" "has no usable k2-root-helper-linux-$ARCH.sig" --from-k2 "$BAD6"
BAD7="$WORK/rel-engine"; release "$BAD7"; engine "$BAD7" "$VER" k5; printf 'x' >>"$BAD7/k2-app-engine-linux-$ARCH"
refused "an App engine changed after signing" "APP ENGINE NOT VERIFIED (k2-app-engine-linux-$ARCH): signature not valid" --from-k2 "$BAD7"
engine "$BAD7" "$K2V" k5
refused "an App engine of another version" "it is v$K2V, but the release is v$VER" --from-k2 "$BAD7"
engine "$BAD7" "$VER" k2
refused "K2's App engine" "it is another product's (brand mark: k2)" --from-k2 "$BAD7"
engine "$BAD7" "$VER" k5; rm "$BAD7/k2-app-engine-linux-$ARCH.sig"
refused "an App engine with no signature" "has no usable k2-app-engine-linux-$ARCH.sig" --from-k2 "$BAD7"
printf '%s' "$err" | grep -qF "or delete the other: K5 then downloads the engine itself after the move." || fail "an App engine with no signature: no way on: $err"
mkdir -m 0777 "$WORK/open"
refused "a backup folder under a folder anyone may write" "it must be a folder owned by root that no one else may write" --from-k2 "$REL" --backup-dir "$WORK/open/b"
[ ! -e "$WORK/open/b" ] || fail "the refused backup folder was made"
# A FIFO at ~/.k2/daemon.port: refused at once, never a hang.
cp "$H/.k2/daemon.port" "$WORK/port.keep"; rm "$H/.k2/daemon.port"; mkfifo "$H/.k2/daemon.port"
before="$(snapshot)"
start=$(date +%s)
k5 daemon install --from-k2 "$REL"
[ "$rc" = 1 ] && printf '%s' "$err" | grep -qF "daemon.port: not a regular file" || fail "FIFO: rc $rc $err"
[ $(( $(date +%s) - start )) -lt 30 ] || fail "the FIFO held the move"
rm "$H/.k2/daemon.port"; cp "$WORK/port.keep" "$H/.k2/daemon.port"
[ "$(snapshot)" = "$before" ] || fail "FIFO: something changed"
ok "refused at once, nothing changed: a FIFO at ~/.k2/daemon.port"
[ ! -e "$ROOT/var" ] || fail "a refusal made a backup folder"
# A redb store (by its first bytes) that doesn't open: the backup fails, is
# deleted, and the lines name the store and the way on. A file that only has
# the name is no store.
printf 'not a store\n' >"$H/.k2/notes.redb"
{ printf 'redb\032\012\251\015\012'; head -c 70000 /dev/zero; } >"$H/.k2/k2-threads.redb"
refused "a redb store that doesn't open" "$H/.k2/k2-threads.redb itself is damaged" --from-k2 "$REL"
printf '%s' "$err" | grep -qF -- "--backup-done" && printf '%s' "$err" | grep -qF "was deleted." || fail "a damaged store: no way on, or no word of the backup: $err"
[ ! -e "$ROOT/var" ] || fail "a damaged store left the backup: $(find "$ROOT/var")"
rm "$H/.k2/k2-threads.redb"

echo "== free disk space =="
# The test stand-in's free space, for every disk ($ROOT/test-free-bytes).
before="$(snapshot)"
echo $((120 * 1048576)) >"$ROOT/test-free-bytes"
k5 daemon install --from-k2 "$REL" --dry-run
dry_rc="$rc"; dry_err="$err"
refused "too little free disk space" "There isn't enough free disk space for the move. Nothing was changed." --from-k2 "$REL"
[ "$dry_rc" = 1 ] && [ "$dry_err" = "$err" ] || fail "the dry run says something else about free space: rc $dry_rc
$dry_err
not:
$err"
for want in "MB needed, 120 MB free. Free at least" "What it is for:" "for the backup's copies of the databases" "for K5's first start" "must stay free for the running server" "sudo apt-get clean" "--backup-dir" "Then run the move again."; do
    printf '%s' "$err" | grep -qF -- "$want" || fail "the free-space refusal lacks '$want':
$err"
done
[ ! -e "$ROOT/var" ] || fail "the free-space refusal made a backup folder"
ok "too little free disk space: the move and the dry run refuse alike, with both numbers and what to free"
need_mb="$(printf '%s' "$err" | sed -n 's/^.*: \([0-9]*\) MB needed, 120 MB free.*$/\1/p' | head -n1)"
[ "$need_mb" -gt 400 ] || fail "the move says it needs $need_mb MB"
echo $(( (need_mb - 1) * 1048576 )) >"$ROOT/test-free-bytes"
refused "1 MB too little" "$need_mb MB needed, $((need_mb - 1)) MB free. Free at least 1 MB on it." --from-k2 "$REL"
echo $(( need_mb * 1048576 )) >"$ROOT/test-free-bytes"
k5 daemon install --from-k2 "$REL" --dry-run
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "disk space:     $need_mb MB needed, $need_mb MB free on the disk with" || fail "just enough space: rc $rc $out $err"
[ "$(snapshot)" = "$before" ] || fail "the dry run with just enough space changed something"
ok "exactly the space it says ($need_mb MB) is enough; the dry run prints both numbers"
# The space goes while the backup is being made (something else writes): the
# backup stops before the disk is full, and what this run made is deleted.
echo $((10 * 1048576)) >"$WORK/shrink"
refused "the disk fills during the backup" "10 MB are free on the disk with" --from-k2 "$REL"
rm -f "$WORK/shrink" "$ROOT/test-free-bytes"
printf '%s' "$err" | grep -qF "was deleted." && printf '%s' "$err" | grep -qF "K2 $K2V is still running and answers." || fail "the stopped backup doesn't say what is left: $err"
[ ! -e "$ROOT/var" ] || fail "the stopped backup left something: $(find "$ROOT/var")"
ok "the disk fills during the backup: stopped before it is full, its folder deleted, K2 still answers"

echo "== failure injection: every step boundary, then the printed --back-to-k2 =="
recover() { # recover <name> <can start: K2|K5|any|none|late-K5 (the late start itself)>
    local name="$1" can="$2" line prog_shown B p
    [ "$rc" = 1 ] || fail "$name: exit $rc (want 1)
$out
$err"
    printf '%s' "$err" | grep -qF "THE MOVE DID NOT FINISH" || fail "$name: no THE MOVE DID NOT FINISH line: $err"
    # The lines say what state the server is in: whose each part is, what
    # runs, and what a restart of the computer starts (the daemon in place).
    local starts=K5
    [ "$can" != K2 ] || starts=K2
    for want in "The server now:" "  running: " "  a restart of this computer starts $starts"; do
        printf '%s' "$err" | grep -qF -- "$want" || fail "$name: the lines lack '$want': $err"
    done
    if [ "$starts" = K5 ]; then
        printf '%s' "$err" | grep -qF "To finish it, run it again: sudo $K5CLI daemon install --from-k2 $REL" || fail "$name: no command that finishes the move: $err"
    fi
    line="$(printf '%s\n' "$err" | grep '^To go back to K2: sudo ' | tail -n1)"
    prog_shown="$(printf '%s' "$line" | sed -n 's/^To go back to K2: sudo \(.*\) daemon install --back-to-k2 .*$/\1/p')"
    B="$(printf '%s' "$line" | sed -n 's/^.* --back-to-k2 \(.*\)$/\1/p')"
    [ "$prog_shown" = "$K5CLI" ] || fail "$name: the printed program is '$prog_shown', not $K5CLI"
    [ -f "$B/move.json" ] || fail "$name: the printed backup $B has no move.json"
    rm -f "$SD"/fail-* "$WORK/fail-cp" "$WORK/fail-sqlite" "$WORK/fail-ln"
    chmod 0755 "$ROOT/usr/local/libexec" "$ROOT/usr/local/bin"
    if [ "$can" = late-K5 ]; then
        p="$(ready_as K5 180)" || fail "$name: the late K5 never came up: $(tail -5 "$SD/daemon.log")"
        ok "$name: the server starts as it was left ($p)"
    elif [ "$can" != none ]; then
        systemctl restart "$UNIT" || fail "$name: no restart"
        p="$(ready_as "$can" 180)" || fail "$name: neither K2 nor K5 starts (want $can): $(tail -5 "$SD/daemon.log")"
        ok "$name: the server starts as it was left ($p)"
    fi
    k5 daemon install --back-to-k2 "$B" --wait 120
    [ "$rc" = 0 ] || fail "$name: the printed --back-to-k2 failed: $rc
$out
$err"
    printf '%s' "$out" | grep -qF "Back on K2 $K2V" || fail "$name: no Back line: $out"
    [ "$(bs productName)" = K2 ] && [ "$(bs version)" = $K2V ] || fail "$name: K2 $K2V doesn't answer after going back"
    [ "$(rootside)" = "$WANT_ROOTSIDE" ] || fail "$name: a root-side file isn't as the backup has it:
$(rootside)"
    rm -rf "$ROOT/usr/share" "$ROOT/var/backups/k2-to-k5/"*
    ok "$name: the printed --back-to-k2 brought back K2 $K2V, every root-side file as the backup has it"
}

echo "injected failure" >"$WORK/fail-sqlite"
mkdir -p "$ROOT/var/backups/k2-to-k5/20200101T000000Z"
echo earlier >"$ROOT/var/backups/k2-to-k5/20200101T000000Z/file"
k5 daemon install --from-k2 "$REL"
rm -f "$WORK/fail-sqlite"
[ "$rc" = 1 ] && printf '%s' "$err" | grep -qF "Nothing on the server was changed" || fail "backup failure: $rc $err"
[ "$(rootside)" = "$ORIG" ] && [ "$(bs productName)" = K2 ] || fail "backup failure changed the server"
printf '%s' "$err" | grep -qF "was deleted." && printf '%s' "$err" | grep -qF "K2 $K2V is still running and answers." || fail "backup failure: what is left isn't said: $err"
printf '%s' "$out" | grep -qF "$ROOT/var/backups/k2-to-k5/20200101T000000Z (1 MB): an unfinished backup an earlier run left when it was cut off." || fail "an earlier run's unfinished backup isn't said: $out"
! printf '%s' "$err" | grep -qF "disk was full" || fail "backup failure: a full disk is named, but none was: $err"
[ "$(ls "$ROOT/var/backups/k2-to-k5")" = 20200101T000000Z ] && [ "$(cat "$ROOT/var/backups/k2-to-k5/20200101T000000Z/file")" = earlier ] \
    || fail "backup failure: not only this run's folder was deleted: $(find "$ROOT/var/backups")"
ok "a failed database backup (before any change): nothing on the server changed, only this run's folder deleted"
echo "Error: database or disk is full" >"$WORK/fail-sqlite"
k5 daemon install --from-k2 "$REL"
rm -f "$WORK/fail-sqlite"
[ "$rc" = 1 ] && printf '%s' "$err" | grep -qF "The disk was full for a moment while the daemon was running" && printf '%s' "$err" | grep -qF "sudo systemctl restart $UNIT" \
    || fail "a full disk during the backup: $rc $err"
[ "$(ls "$ROOT/var/backups/k2-to-k5")" = 20200101T000000Z ] || fail "a full disk during the backup left its folder: $(ls "$ROOT/var/backups/k2-to-k5")"
rm -rf "$ROOT/var/backups/k2-to-k5/"*
ok "a full disk during the backup: its folder deleted, and the lines say how to check the running daemon"

touch "$SD/fail-daemon-reload"
k5 daemon install --from-k2 "$REL"
recover "after the drop-in (reload fails)" K2

chmod 0555 "$ROOT/usr/local/libexec"
k5 daemon install --from-k2 "$REL"
recover "after the reload (the root helper can't be written)" K2

echo "k5-cli.k5-move" >"$WORK/fail-cp"
k5 daemon install --from-k2 "$REL"
saved_err="$err"; saved_rc="$rc"
rm -f "$WORK/fail-cp"
# A re-run on this half-moved server refuses and names the backup; it backs
# up nothing (never K5's root helper as K2's).
nb="$(ls -d "$ROOT/var/backups/k2-to-k5/"* | wc -l)"
k5 daemon install --from-k2 "$REL"
[ "$rc" = 1 ] && printf '%s' "$err" | grep -qF "looks half-moved" && printf '%s' "$err" | grep -qF "the root helper at $ROOT/usr/local/libexec/k2-root-helper is v$VER" \
    && printf '%s' "$err" | grep -qF -- "--back-to-k2 $(ls -d "$ROOT/var/backups/k2-to-k5/"*)" || fail "half-moved re-run: $rc $err"
[ "$(ls -d "$ROOT/var/backups/k2-to-k5/"* | wc -l)" = "$nb" ] || fail "the half-moved re-run made a backup"
ok "a re-run on a half-moved server refuses, names its backup, backs up nothing"
err="$saved_err"; rc="$saved_rc"
recover "after the root helper (the k5 program can't be written)" K2

echo "k2-daemon.k5-move" >"$WORK/fail-cp"
k5 daemon install --from-k2 "$REL"
recover "after the k5 program (the daemon can't be written)" K2


# A K2 installed before 0.46.17 has no k5 program beside its daemon. A move
# that stops after writing K5's must leave none behind: the printed
# --back-to-k2 takes it away (it was never in the backup), and a re-run of
# the move works again.
mv "$H/.local/bin/k5-cli" "$WORK/k5-cli.keep"
WANT_ROOTSIDE="$(rootside)"
echo "k2-daemon.k5-move" >"$WORK/fail-cp"
k5 daemon install --from-k2 "$REL"
[ -f "$H/.local/bin/k5-cli" ] || fail "no k5-cli: the case needs K5's written before the failure"
python3 -c "import json,glob; j=json.load(open(glob.glob('$ROOT/var/backups/k2-to-k5/*/move.json')[0])); assert all(f['what']!='k5-cli' for f in j['files']), j" \
    || fail "a k5-cli that wasn't there was recorded as saved"
recover "no k5 program before, after K5's was written (the daemon can't be written)" K2
printf '%s' "$out" | grep -qF "there was none before the move" || fail "the move back didn't say it took K5's k5 program away: $out"
[ ! -e "$H/.local/bin/k5-cli" ] || fail "K5's k5-cli was left behind"
k5 daemon install --from-k2 "$REL" --dry-run
[ "$rc" = 0 ] || fail "after going back, the move is stuck (half-moved?): $rc $err"
ok "no k5 program before the move: going back takes K5's away; the move runs again"
mv "$WORK/k5-cli.keep" "$H/.local/bin/k5-cli"
WANT_ROOTSIDE="$ORIG"

touch "$SD/hold"
k5 daemon install --from-k2 "$REL" --wait 120
printf '%s' "$err" | grep -qF "stopped for good (exit 77" || fail "hold: $err"
recover "after the restart (K5 holds, exit 77)" none
rm -rf "$ROOT/usr/share"

touch "$SD/fail-restart"
k5 daemon install --from-k2 "$REL"
recover "after the daemon (the restart fails)" K5

touch "$SD/slow"
k5 daemon install --from-k2 "$REL" --wait 2
printf '%s' "$err" | grep -qF "no ready K5 $VER after 2 s" || fail "slow: $err"
recover "after the restart (K5 not ready in time)" late-K5

# The k5 command goes in before the daemon, the k2 links after the restart.
chmod 0555 "$ROOT/usr/local/bin"
k5 daemon install --from-k2 "$REL"
recover "after the root helper (the k5 command can't be written)" K2

touch "$WORK/fail-ln"
k5 daemon install --from-k2 "$REL"
[ -L "$ROOT/usr/local/bin/k2" ] && [ -f "$ROOT/usr/local/bin/k5" ] || fail "the case needs the system commands written before the failure"
recover "after the system commands (~/.local/bin/k2 can't be linked)" K5

echo "== a move cut off between two steps (power, kill), then the move again =="
reboot() { # the computer starts again: every process gone, the unit's daemon started
    kill -9 "$(cat "$SD/pid")" 2>/dev/null || true
    for _ in $(seq 1 100); do kill -0 "$(cat "$SD/pid")" 2>/dev/null || break; sleep 0.1; done
    systemctl restart "$UNIT" || fail "the unit didn't start again"
}
cut_move() { # cut_move <name> <stand-in> <text> <args...>: the move ends right there
    local name="$1" at="$2" text="$3"; shift 3
    if [ "$at" = restart ]; then : >"$SD/cut-restart"; else echo "$text" >"$WORK/cut-$at"; fi
    k5 daemon install "$@"
    [ "$rc" = 137 ] && [ ! -f "$WORK/cut-$at" ] && [ ! -f "$SD/cut-restart" ] || fail "$name: the move wasn't cut off (rc $rc): $out $err"
    ! printf '%s' "$out" | grep -qE '^(Moved|Back on K2)' || fail "$name: it says it finished: $out"
}
k2_runs_k5() { # k2_runs_k5 <name>: k2 is K5's CLI in the unit's PATH and a login shell's
    local path v
    [ "$(readlink "$ROOT/usr/local/bin/k2")" = k5 ] && grep -qx "K2_CLI_VERSION=\"$VER\"" "$ROOT/usr/local/bin/k5" || fail "$1: the commands in /usr/local/bin aren't K5's"
    for path in "$ROOT/usr/local/bin:/usr/bin:/bin:$H/.local/bin" "$H/.local/bin:$ROOT/usr/local/bin:/usr/bin:/bin"; do
        v="$(env -i PATH="$path" HOME="$H" k2 --version 2>&1)" && printf '%s' "$v" | grep -qF "$VER" || fail "$1: k2 --version on PATH=$path: $v"
    done
    ! ls -A "$ROOT/usr/local/bin" | grep -qF ".k5-move." || fail "$1: a passing file stays in /usr/local/bin: $(ls -A "$ROOT/usr/local/bin")"
}
k2_runs_k2() { # k2_runs_k2 <name>: k2 is K2's in both PATHs
    local path v
    for path in "$ROOT/usr/local/bin:/usr/bin:/bin:$H/.local/bin" "$H/.local/bin:$ROOT/usr/local/bin:/usr/bin:/bin"; do
        v="$(env -i PATH="$path" HOME="$H" k2 --version 2>&1)" && case "$v" in "K2 CLI "*) ;; *) false ;; esac || fail "$1: k2 on PATH=$path isn't K2's: $v"
    done
}
finish_move() { # finish_move <name> <want in the lines>...: the dry run says what is unfinished, the move again finishes it, and once more there is nothing to do
    local name="$1" w before; shift
    before="$(snapshot)"
    k5 daemon install --from-k2 "$REL" --dry-run
    [ "$rc" = 0 ] && [ "$(snapshot)" = "$before" ] || fail "$name: the dry run: rc $rc, or it changed something: $out $err"
    for w in "stopped partway here" "DRY RUN" "$@"; do printf '%s' "$out" | grep -qF -- "$w" || fail "$name: the dry run lacks '$w': $out"; done
    k5 daemon install --from-k2 "$REL" --wait 240
    [ "$rc" = 0 ] || { tail -20 "$SD/daemon.log" >&2; fail "$name: the move again: rc $rc $out $err"; }
    finished="$out"
    for w in "stopped partway here" "Moved: $UNIT runs K5 $VER (was K2 $K2V); the move that stopped partway is finished." "To go back to K2: sudo $K5CLI daemon install --back-to-k2 " "$@"; do
        printf '%s' "$out" | grep -qF -- "$w" || fail "$name: the finished move lacks '$w': $out"
    done
    [ "$(bs productName)" = K5 ] && [ "$(bs version)" = "$VER" ] || fail "$name: K5 doesn't answer"
    k2_runs_k5 "$name"
    [ "$(ls "$ROOT/var/backups/k2-to-k5" | wc -l)" = 1 ] || fail "$name: more than the one backup: $(ls "$ROOT/var/backups/k2-to-k5")"
    k5 daemon install --from-k2 "$REL"
    [ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "Nothing to do" || fail "$name: once more: rc $rc $out $err"
}
undo_move() { # undo_move <name>: back to K2, everything as before the move
    local B; B="$(ls -d "$ROOT/var/backups/k2-to-k5/"*)"
    k5 daemon install --back-to-k2 "$B" --wait 120
    [ "$rc" = 0 ] && [ "$(bs productName)" = K2 ] || fail "$1: going back: rc $rc $out $err"
    [ "$(rootside)" = "$ORIG" ] || fail "$1: after going back a file isn't as it was:
$(rootside)"
    rm -rf "$ROOT/var/backups/k2-to-k5/"*
}

name="cut off before the daemon"
cut_move "$name" cp "k5-cli.k5-move" --from-k2 "$REL"
reboot; [ "$(ready_as K2 30)" = K2 ] || fail "$name: K2 doesn't start"
refused "$name: the move again" "looks half-moved" --from-k2 "$REL"
k2_runs_k2 "$name"
undo_move "$name"
ok "$name, then a restart: K2 runs; the move again says what is K5's and the command that goes back, which does"

name="cut off after the daemon, then a restart of the computer"
cut_move "$name" mv "k2-daemon.k5-move" --from-k2 "$REL"
reboot; [ "$(ready_as K5 180)" = K5 ] || fail "$name: K5 doesn't start: $(tail -5 "$SD/daemon.log")"
k2_runs_k2 "$name"
echo $((20 * 1048576)) >"$ROOT/test-free-bytes"
release "$WORK/rel-full"; engine "$WORK/rel-full" "$VER" k5
WANT_PRODUCT=K5 refused "$name, with too little free disk space" "There isn't enough free disk space to finish the move. Nothing was changed." --from-k2 "$WORK/rel-full"
rm -f "$ROOT/test-free-bytes"
for want in "20 MB free. Free at least" "  running: K5 $VER" "Then run this again: sudo $K5CLI daemon install --from-k2 $WORK/rel-full"; do
    printf '%s' "$err" | grep -qF -- "$want" || fail "$name: the free-space refusal lacks '$want': $err"
done
finish_move "$name" "$ROOT/usr/local/bin/k2 is still as before the move" "the move did not check itself at the end"
! printf '%s' "$finished" | grep -qF "Restarting" || fail "$name: K5 was restarted for nothing: $finished"
undo_move "$name"
ok "$name: the move again switches the commands, checks itself and says so; going back puts all of it back"

name="cut off after the daemon, the unit stopped, a display manager's file there"
cut_move "$name" mv "k2-daemon.k5-move" --from-k2 "$REL"
kill -9 "$(cat "$SD/pid")" 2>/dev/null || true
for _ in $(seq 1 100); do kill -0 "$(cat "$SD/pid")" 2>/dev/null || break; sleep 0.1; done
mkdir -p "$ROOT/etc/X11"; echo /usr/sbin/gdm3 >"$ROOT/etc/X11/default-display-manager"
k5 daemon install --from-k2 "$REL" --dry-run
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "stopped partway here" || fail "$name: the move again refuses: rc $rc $out $err"
rm -r "$ROOT/etc/X11"
finish_move "$name" "the server was not restarted on K5's daemon"
undo_move "$name"
ok "$name: the move again goes on and starts it"

name="cut off, and /usr/local/bin open to others since"
cut_move "$name" mv "k2-daemon.k5-move" --from-k2 "$REL"
chmod 0777 "$ROOT/usr/local/bin"
WANT_PRODUCT=K2 refused "$name" "it must be a folder owned by root that no one else may write" --from-k2 "$REL"
chmod 0755 "$ROOT/usr/local/bin"
finish_move "$name" "the move did not check itself at the end"
undo_move "$name"
ok "$name: refused before anything is written, then finished"

name="a site's gateway that isn't back after a cut-off move"
cut_move "$name" mv "k2-daemon.k5-move" --from-k2 "$REL"
python3 - "$(ls -d "$ROOT/var/backups/k2-to-k5/"*)/move.json" "$H/.local/bin/k2-daemon" <<'PY'
import json, sys
p, exe = sys.argv[1:]
j = json.load(open(p))
j["skinGateways"] = [{"app": "u-not-back", "listen": "127.0.0.1:1", "pid": 1, "argv": [exe, "--skin-gateway", "--app", "u-not-back"]}]
# As the move writes it: no space after a colon.
open(p, "w").write(json.dumps(j, separators=(",", ":")) + "\n")
PY
k5 daemon install --from-k2 "$REL" --wait 90
[ "$rc" = 1 ] && printf '%s' "$err" | grep -qF "A PUBLISHED SITE ISN'T BACK: the skin gateway for App u-not-back isn't running again" && printf '%s' "$out" | grep -qF "the move that stopped partway is finished." \
    || fail "$name: rc $rc $out $err"
! printf '%s' "$out" | grep -qF "before going back" || fail "$name: the move back's words: $out"
undo_move "$name"
ok "$name: the move is finished, and the site is named with what to look at (exit 1)"

name="cut off after the daemon, the computer still running"
cut_move "$name" mv "k2-daemon.k5-move" --from-k2 "$REL"
[ "$(bs productName)" = K2 ] || fail "$name: K2's running daemon is gone"
k2_runs_k2 "$name"
finish_move "$name" "$ROOT/usr/local/bin/k2 is still as before the move" "the server was not restarted on K5's daemon"
printf '%s' "$finished" | grep -qF "Restarting $UNIT" || fail "$name: no restart: $finished"
undo_move "$name"
ok "$name: the move again switches the commands and restarts on K5"

name="cut off among the commands, then a restart of the computer"
cut_move "$name" ln "$H/.local/bin/k2" --from-k2 "$REL"
[ -L "$ROOT/usr/local/bin/k2" ] || fail "$name: the case needs the system commands in place"
reboot; [ "$(ready_as K5 180)" = K5 ] || fail "$name: K5 doesn't start"
finish_move "$name" "the move did not check itself at the end"
undo_move "$name"
ok "$name: the move again finishes them"

name="cut off at K5's first start"
cut_move "$name" restart "" --from-k2 "$REL"
finish_move "$name" "the move did not check itself at the end"
undo_move "$name"
ok "$name: the move again waits for K5 and checks itself"

name="a move back cut off after the daemon, then a restart of the computer"
k5 daemon install --from-k2 "$REL" --wait 240
[ "$rc" = 0 ] || fail "$name: the move: $rc $err"
cut_move "$name" mv "k2-daemon.k5-move" --back-to-k2 "$(ls -d "$ROOT/var/backups/k2-to-k5/"*)"
reboot; [ "$(ready_as K2 30)" = K2 ] || fail "$name: K2 doesn't start"
k2_runs_k5 "$name"
good="$(ls -d "$ROOT/var/backups/k2-to-k5/"*)"
refused "$name: a new move" "$ROOT/usr/local/bin/k5 is K5's k5 command" --from-k2 "$REL"
printf '%s' "$err" | grep -qF -- "--back-to-k2 $good" || fail "$name: the refusal names no backup: $err"
# A newer backup whose saved commands are K5's: never used; the older one of a
# whole K2 is named.
bad="$ROOT/var/backups/k2-to-k5/29990101T000000Z"
cp -r "$good" "$bad"
python3 - "$bad" "$ROOT/usr/local/bin/k5" <<'PY'
import hashlib, json, os, sys
bad, k5 = sys.argv[1:]
p = os.path.join(bad, "move.json"); j = json.load(open(p))
for c in j["commands"]:
    if c["path"].endswith("/usr/local/bin/k2"):
        b = open(k5, "rb").read(); open(os.path.join(bad, "system", c["saved"]), "wb").write(b)
        c["sha256"] = hashlib.sha256(b).hexdigest()
open(p, "w").write(json.dumps(j))
PY
refused "$name: going back with a backup of K5's commands" "isn't a backup of a whole K2" --back-to-k2 "$bad"
printf '%s' "$err" | grep -qF -- "--back-to-k2 $good" || fail "$name: the good backup isn't named: $err"
rm "$ROOT/var/backups/k2-to-k5/.progress.json"
refused "$name: a new move, two backups and no record" "looks half-moved" --from-k2 "$REL"
printf '%s' "$err" | grep -qF -- "--back-to-k2 $good" || fail "$name: the newer, bad backup is named: $err"
rm -rf "$bad"
undo_move "$name"
ok "$name: k2 works, a new move refuses and names the good backup, going back with it finishes"

name="a move back cut off before the daemon, the unit stopped, then a move forward"
k5 daemon install --from-k2 "$REL" --wait 240
[ "$rc" = 0 ] || fail "$name: the move: $rc $err"
cut_move "$name" mv "k5-cli.k5-move" --back-to-k2 "$(ls -d "$ROOT/var/backups/k2-to-k5/"*)"
kill -9 "$(cat "$SD/pid")" 2>/dev/null || true
for _ in $(seq 1 100); do kill -0 "$(cat "$SD/pid")" 2>/dev/null || break; sleep 0.1; done
finish_move "$name" "the root helper is still K2's" "the server was not restarted on K5's daemon"
undo_move "$name"
ok "$name: it starts K5 again instead of waiting for it"

name="a move back cut off among the commands"
k5 daemon install --from-k2 "$REL" --wait 240
[ "$rc" = 0 ] || fail "$name: the move: $rc $err"
cut_move "$name" mv "$H/.local/bin/k2.k5-move." --back-to-k2 "$(ls -d "$ROOT/var/backups/k2-to-k5/"*)"
reboot; [ "$(ready_as K2 30)" = K2 ] || fail "$name: K2 doesn't start"
for path in "$ROOT/usr/local/bin:/usr/bin:/bin:$H/.local/bin" "$H/.local/bin:$ROOT/usr/local/bin:/usr/bin:/bin"; do
    env -i PATH="$path" HOME="$H" k2 --version >/dev/null 2>&1 || fail "$name: no working k2 on PATH=$path"
done
undo_move "$name"
k2_at="$(printf '%s\n' "$out" | grep -n "Restored $ROOT/usr/local/bin/k2 " | cut -d: -f1)"
k5_at="$(printf '%s\n' "$out" | grep -n "Removed $ROOT/usr/local/bin/k5 " | cut -d: -f1)"
[ -n "$k2_at" ] && [ -n "$k5_at" ] && [ "$k2_at" -lt "$k5_at" ] || fail "$name: k5 was taken away before k2 was back: $out"
ok "$name: k2 works; the move back again finishes, k2 back before k5 goes"

# A dropped connection (HUP) doesn't stop a move; Ctrl-C during the backup
# does, and nothing stays.
touch "$WORK/hup"
k5 daemon install --from-k2 "$REL" --wait 240
[ "$rc" = 0 ] && [ ! -f "$WORK/hup" ] && printf '%s' "$out" | grep -qF "Moved: $UNIT" || fail "a closed terminal stopped the move: rc $rc $out $err"
undo_move "a closed terminal"
ok "a closed terminal (HUP) while the programs are put in place: the move goes on to its end"
touch "$WORK/int"
before="$(snapshot)"
k5 daemon install --from-k2 "$REL"
[ "$rc" = 1 ] && printf '%s' "$err" | grep -qF "it was told to stop (Ctrl-C, or a kill)" && printf '%s' "$err" | grep -qF "was deleted." || fail "Ctrl-C during the backup: rc $rc $out $err"
[ "$(snapshot)" = "$before" ] && [ "$(bs productName)" = K2 ] || fail "Ctrl-C during the backup left something: $(find "$ROOT/var")"
ok "Ctrl-C during the backup: it stops, its folder is deleted, K2 still answers"

echo "== the move =="
k2_ino="$(stat -c '%d:%i' "$H/.k2")"
: >"$SD/calls.log"
k5 daemon install --from-k2 "$REL" --wait 240
printf '%s\n' "$out" | sed 's/^/    | /'
[ "$rc" = 0 ] || { tail -40 "$SD/daemon.log" >&2; fail "the move: exit $rc
$err"; }
printf '%s' "$out" | grep -qF "Moved: $UNIT runs K5 $VER (was K2 $K2V)." || fail "no Moved line: $out"
[ "$(bs productName)" = K5 ] && [ "$(bs version)" = "$VER" ] && [ "$(bs cliName)" = k5 ] || fail "boot-status after the move: $(bs productName) $(bs version)"
ok "K5 $VER answers /boot-status under the same unit"
[ -f "$H/.local/state/dev.k5.app/keep-k2-home.json" ] || fail "no keep-k2-home.json"
[ ! -e "$H/.k5" ] && [ ! -L "$H/.k5" ] || fail "~/.k5 was made"
[ -d "$H/.k2" ] && [ ! -L "$H/.k2" ] && [ "$(stat -c '%d:%i' "$H/.k2")" = "$k2_ino" ] || fail "~/.k2 isn't the same folder"
[ "$(cat "$H/.k2/k2-was-here.txt")" = "K2 $K2V's file" ] || fail "K2's file changed"
[ "$(python3 -c "import sqlite3; print(sqlite3.connect('$H/.k2/notes.db').execute('select count(*) from t').fetchone()[0])")" = 500 ] || fail "notes.db changed"
ok "home kept: keep-k2-home.json written, ~/.k2 the same folder (K2's files as they were), no ~/.k5"
cmp -s "$H/.local/bin/k2-daemon" "$DAEMON" || fail "ExecStart isn't K5's daemon"
cmp -s "$H/.local/bin/k5-cli" "$K5CLI" || fail "k5-cli isn't K5's"
cmp -s "$ROOT/usr/local/libexec/k2-root-helper" "$HELPER" || fail "the root helper isn't K5's"
grep -qx "the App engine of K2 $K2V" "$ROOT/usr/local/libexec/k2-app-engine" || fail "the move replaced the App engine"
[ ! -e "$H/.k2/update/engine" ] && printf '%s' "$out" | grep "^App engine: " | grep -qF "isn't in the release folder: K5 downloads it after its first start" || fail "the App engine, not in the folder: $out"
cmp -s "$UNITF" "$WORK/unit.orig" || fail "the unit file changed"
grep -qx "RestartPreventExitStatus=77" "$ROOT/etc/systemd/system/$UNIT.d/k5-exit-77.conf" || fail "no exit-77 drop-in"
[ ! -e "$H/.config/systemd/user" ] || fail "a user unit was written"
grep -qx "restart $UNIT" "$SD/calls.log" || fail "never restarted"
! grep -Eq '^(stop|disable|kill|enable)( |$)' "$SD/calls.log" || fail "the move stopped, disabled or killed the unit: $(cat "$SD/calls.log")"
ok "binaries swapped at ExecStart (daemon, k5-cli) and the root helper; unit file as it was; exit-77 drop-in added; restart only, no stop; no user unit"
check_commands() { # check_commands <name>: k5 and k2 run K5's CLI, in the unit's PATH and a login shell's
    local name="$1" c v
    [ -f "$ROOT/usr/local/bin/k5" ] && [ ! -L "$ROOT/usr/local/bin/k5" ] || fail "$name: no /usr/local/bin/k5"
    [ "$(stat -c '%a %u' "$ROOT/usr/local/bin/k5")" = "755 $(id -u)" ] || fail "$name: k5 isn't 0755, owned as K2's k2 was: $(stat -c '%a %u' "$ROOT/usr/local/bin/k5")"
    grep -qx "K2_CLI_VERSION=\"$VER\"" "$ROOT/usr/local/bin/k5" || fail "$name: /usr/local/bin/k5 isn't K5 $VER's CLI: $(sed -n '1,15p' "$ROOT/usr/local/bin/k5")"
    [ "$(readlink "$ROOT/usr/local/bin/k2")" = k5 ] || fail "$name: /usr/local/bin/k2 isn't a link to k5"
    [ "$(readlink "$H/.local/bin/k2")" = "$ROOT/usr/local/bin/k5" ] || fail "$name: ~/.local/bin/k2 isn't a link to /usr/local/bin/k5"
    # The unit's PATH (/usr/local/bin first) and a login shell's (~/.local/bin first).
    for path in "$ROOT/usr/local/bin:/usr/bin:/bin:$H/.local/bin" "$H/.local/bin:$ROOT/usr/local/bin:/usr/bin:/bin"; do
        for c in k2 k5; do
            # A path lookup only (this script's own k5() is a function).
            v="$(PATH="$path"; type -P "$c")" || fail "$name: no $c on PATH=$path"
            # K5's daemon here stages its own copy at the node's real
            # /usr/local/bin/k5 (not the stand-in's), so it falls back to
            # ~/.local/bin/k5: K5's CLI at the release's version (its
            # daemon's build of the script, not byte for byte the k5
            # program's). On a server /usr/local/bin/k5 is there and
            # current, and the daemon writes no second copy.
            # Or, when K5's daemon links its command to the k5 program
            # (the binary beside it), that program: the release's own.
            v="$(readlink -f "$v")"
            cmp -s "$v" "$K5CLI" || { [ "$(head -c 12 "$v")" = "#!/bin/bash" ] && grep -qx "K2_CLI_VERSION=\"$VER\"" "$v"; } \
                || fail "$name: $c on PATH=$path is $v, not K5 $VER's CLI"
        done
        # As the daemon user (its HOME, K5's connection files in ~/.k2).
        v="$(env -i PATH="$path" HOME="$H" k2 --version 2>&1)" || fail "$name: k2 --version failed on PATH=$path: $v"
        printf '%s' "$v" | grep -qF "$VER" || fail "$name: k2 --version on PATH=$path says '$v', not K5 $VER"
    done
}
check_commands "the move"
# The installed shell CLI's move page names K2 and K5 as two products
# (k2_brand::bridge::shell_words): never "from K5 to K5".
v="$(env -i PATH="$ROOT/usr/local/bin:/usr/bin:/bin" HOME="$WORK/callerhome" "$ROOT/usr/local/bin/k5" study server-move 2>&1)" || fail "/usr/local/bin/k5 study server-move: $v"
for want in "k5 study server-move — moving a headless Linux server from K2 to K5, in place" "K5 keeps K2's ~/.k2 as its home" "A K2 RUN BY A USER UNIT" "Keep the server on K2 (K2's own" "remove nothing K2 reads" "running it with --version still answers with K2's version." "Full flags: k5 daemon install --from-k2 --help"; do
    printf '%s' "$v" | grep -qF -- "$want" || fail "/usr/local/bin/k5 study server-move lacks '$want':
$v"
done
for want in "--user \"k2\" --version $BRIDGE --no-service" "/usr/local/bin/k2 --version as the daemon user"; do
    printf '%s' "$v" | grep -qF -- "$want" || fail "/usr/local/bin/k5 study server-move lacks '$want': $v"
done
printf '%s\n' "$v" | sed -n '/^    # restore-k2-db.sh </,/^    echo "Done\. /p' | sed 's/^    //' | cmp - "$WORK/restore.guide" || fail "/usr/local/bin/k5 study server-move: its restore script isn't the guide's"
printf '%s' "$v" | grep -qF -- "k5 --version still answers" && fail "/usr/local/bin/k5 study server-move names k5 --version on the going-back line: $v"
ok "/usr/local/bin/k5 study server-move (the installed shell CLI) names K2 and K5 as two products, the command as k5"
ok "commands: /usr/local/bin/k5 is K5 $VER's CLI (0755, the daemon user's, as K2's k2 was); /usr/local/bin/k2 -> k5; ~/.local/bin/k2 -> /usr/local/bin/k5; k2 and k5 resolve to it and k2 --version says $VER in the unit's PATH and a login shell's"
B="$(ls -d "$ROOT/var/backups/k2-to-k5/"*)"
[ "$(printf '%s\n' "$B" | wc -l)" = 1 ] || fail "backups: $B"
[ "$(stat -c '%a' "$B/system")" = 700 ] && [ "$(stat -c '%a' "$B/move.json")" = 600 ] || fail "backup modes"
[ "$(stat -c '%a' "$B")" = 700 ] && [ "$(stat -c '%a' "$B/db/"* | sort -u)" = 600 ] && [ "$(ls "$B" | sort | tr '\n' ' ')" = "db move.json system tunnel " ] || fail "the backup isn't root's alone: $(ls -la "$B" "$B/db")"
[ "$(stat -c '%a %u' "$B/db")" = "700 $(id -u)" ] || fail "db/ isn't handed back to root (here: the test's uid): $(stat -c '%a %u' "$B/db")"
cmp -s "$B/system/k2-daemon" "$WORK/k2-daemon.orig" || fail "the saved daemon isn't K2's"
grep -q "old root helper $K2V" "$B/system/k2-root-helper" || fail "the saved root helper"
python3 -c "
import json; j=json.load(open('$B/move.json')); c=j['commands']
got=[(x['path'],x['by'],x['was']) for x in c]
# K5's daemon, started by the recoveries above, stages its own copy at
# ~/.local/bin/k5 here (the node's /usr/local/bin isn't the stand-in's):
# the move links that copy too.
assert got[:3]==[('$ROOT/usr/local/bin/k5','root','absent'),('$ROOT/usr/local/bin/k2','root','file'),('$H/.local/bin/k2','user','file')], got
assert all(g==('$H/.local/bin/k5','user','file') for g in got[3:]) and len(got)<=4, got
" || fail "move.json's commands"
for f in "$B/system/cmd-1" "$B/system/cmd-2"; do grep -q '^K2_CLI_VERSION=' "$f" || fail "saved command $f"; done
cmp -s "$B/system/unit" "$WORK/unit.orig" || fail "the saved unit"
[ -f "$B/system/daemon.toml" ] && [ -f "$B/system/k5-cli" ] || fail "saved daemon.toml / k5-cli"
for f in tunnel-cert.pem tunnel-key.pem; do
    cmp -s "$B/tunnel/$f" "$WORK/$f.orig" || fail "the backup's tunnel/$f isn't the one from before the move"
done
[ "$(stat -c '%a %u' "$B/tunnel")" = "700 $(id -u)" ] || fail "tunnel/ isn't handed back to root (here: the test's uid)"
for f in tunnel-cert.pem tunnel-key.pem; do
    [ "$(stat -c '%a %u' "$B/tunnel/$f")" = "600 $(id -u)" ] || fail "tunnel/$f isn't root's 0600 (here: the test's uid): $(stat -c '%a %u' "$B/tunnel/$f")"
done
for db in notes.db apps%a1%app.sqlite; do
    [ "$(python3 -c "import sqlite3; c=sqlite3.connect('$B/db/$db'); print(c.execute('pragma integrity_check').fetchone()[0], c.execute('select count(*) from t').fetchone()[0])")" = "ok 500" ] \
        || fail "backup of $db"
done
[ ! -e "$B/db/fake.db" ] || fail "fake.db (no database) was backed up"
python3 -c "import json; j=json.load(open('$B/move.json')); assert j['k2Version']=='$K2V' and j['k5Version']=='$VER' and j['unit']=='$UNIT' and j['addedDropIn'].endswith('k5-exit-77.conf'), j" \
    || fail "move.json"
ok "backup $B: binaries, unit, root helper, daemon.toml (root only), move.json, 2 databases (integrity ok, 500 rows each; db/ handed back to root)"

k5 daemon install --from-k2 "$REL"
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "already runs K5 $VER" || fail "re-run: rc $rc $out $err"
ok "running it again: already moved, exit 0"
# K5 runs and no backup of the move is there: whatever isn't K5's is said.
mv "$ROOT/var/backups" "$WORK/backups.away"
k5 daemon install --from-k2 "$REL"
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "Nothing to do" || fail "a whole move with no backup left: rc $rc $out $err"
rm "$ROOT/usr/local/bin/k2"; k2cli "$K2V" >"$ROOT/usr/local/bin/k2"; chmod 0755 "$ROOT/usr/local/bin/k2"
k5 daemon install --from-k2 "$REL"
[ "$rc" = 1 ] && printf '%s' "$err" | grep -qF "its move isn't finished:" && printf '%s' "$err" | grep -qF "$ROOT/usr/local/bin/k2 is still as before the move" \
    && printf '%s' "$err" | grep -qF "No backup of that move was found" || fail "an unfinished move with no backup: rc $rc $out $err"
rm "$ROOT/usr/local/bin/k2"; ln -s k5 "$ROOT/usr/local/bin/k2"
mv "$WORK/backups.away" "$ROOT/var/backups"
ok "with no backup to compare with, 'Nothing to do' only when every part is K5's; else what isn't is said"
WANT_PRODUCT=K5
refused "--back-to-k2 on a folder others may reach" "not a backup folder this move made" --back-to-k2 "$WORK/rt"
mkdir "$ROOT/var/not-a-backup"
refused "--back-to-k2 on a root folder with no move.json" "not-a-backup/move.json" --back-to-k2 "$ROOT/var/not-a-backup"
rmdir "$ROOT/var/not-a-backup"

echo "== back to K2 =="
# An App whose skin gateway ran at the move and was stopped or removed on
# K5: move.json records it, nothing runs it now, and K2 has none to start.
# The move back waits only for the gateways running right before it.
python3 - "$B/move.json" "$H/.local/bin/k2-daemon" <<'PY'
import json, sys
p, exe = sys.argv[1], sys.argv[2]
j = json.load(open(p))
j["skinGateways"] = [{"app": "u-gone-on-k5", "listen": "127.0.0.1:1", "pid": 1, "argv": [exe, "--skin-gateway", "--app", "u-gone-on-k5"]}]
open(p, "w").write(json.dumps(j))
PY
k5 daemon install --back-to-k2 "$B" --dry-run
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "DRY RUN" || fail "back dry run: $rc $err"
# Too little free disk space: refused before anything is written, with both
# numbers, the state of the server and the command to run again.
echo $((100 * 1048576)) >"$ROOT/test-free-bytes"
refused "--back-to-k2 with too little free disk space" "There isn't enough free disk space to go back. Nothing was changed." --back-to-k2 "$B"
for want in "MB needed, 100 MB free. Free at least" "  running: K5 $VER" "  a restart of this computer starts K5" "sudo apt-get clean" "Then run this again: sudo $K5CLI daemon install --back-to-k2 $B"; do
    printf '%s' "$err" | grep -qF -- "$want" || fail "the move back's free-space refusal lacks '$want':
$err"
done
! printf '%s' "$err" | grep -qF "rm -rf $B" || fail "the refusal offers to delete the very backup it goes back with: $err"
was="$err"
k5 daemon install --back-to-k2 "$B" --dry-run
[ "$rc" = 1 ] && [ "$err" = "$was" ] || fail "the move back's dry run says something else about free space: $rc $err"
rm -f "$ROOT/test-free-bytes"
ok "--back-to-k2 with too little free disk space: the dry run says the same; the state and the next command are named"
k5 daemon install --back-to-k2 "$B" --wait 60
printf '%s\n' "$out" | sed 's/^/    | /'
[ "$rc" = 0 ] || { tail -20 "$SD/daemon.log" >&2; fail "back: exit $rc
$err"; }
# The root helper going back (K2's stand-in: no marker) doesn't know the
# kernel checks: K5's helper's badge-unload runs first (here, not root, it
# refuses, and the move back says so and goes on).
printf '%s' "$out" | grep -qF "kernel checks for agents off first" || fail "back: no kernel-checks line before the older root helper: $out"
ok "back: the kernel checks come off (or the move back says why not) before an older root helper goes in"
printf '%s' "$out" | grep -qF "The skin gateway for App u-gone-on-k5 ran before the move and wasn't running before going back" || fail "back: no line for the recorded App with no gateway now: $out"
ok "back: an App move.json recorded with no gateway now is said, not waited for"
[ "$(bs productName)" = K2 ] && [ "$(bs version)" = $K2V ] || fail "boot-status after going back: $(bs productName) $(bs version)"
[ "$(rootside)" = "$ORIG" ] || fail "a root-side file isn't as the backup has it"
[ "$(stat -c '%d:%i' "$H/.k2")" = "$k2_ino" ] && [ -f "$H/.local/state/dev.k5.app/keep-k2-home.json" ] || fail "home after going back"
ok "back on K2 $K2V: daemon, k5-cli, root helper, unit, k2 and k5 commands restored; the move's drop-in off; ~/.k2 the same folder; keep-k2-home.json stays"
v="$(env -i PATH="$H/.local/bin:$ROOT/usr/local/bin:/usr/bin:/bin" HOME="$H" k2 --version 2>&1)"
[ "$v" = "K2 CLI $BELOW" ] || fail "k2 after going back runs '$v', not the stale copy it was"
k5 daemon install --back-to-k2 "$B"
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "already runs K2 $K2V" || fail "back again: $rc $out $err"
ok "going back again: already K2, every saved file as saved, exit 0"
# A record left by a move back that was cut off at its very end goes.
printf '{"v":1,"backup":"%s","k5Version":"%s","steps":[],"done":true}\n' "$B" "$VER" >"$ROOT/var/backups/k2-to-k5/.progress.json"
k5 daemon install --back-to-k2 "$B" --dry-run
[ "$rc" = 0 ] && [ -f "$ROOT/var/backups/k2-to-k5/.progress.json" ] || fail "the dry run took the record away"
k5 daemon install --back-to-k2 "$B"
[ "$rc" = 0 ] && [ ! -e "$ROOT/var/backups/k2-to-k5/.progress.json" ] || fail "a whole K2 keeps the record of a move: $rc $out $err"
ok "going back again clears a leftover record of the move"

echo "== each later K2 release moves and comes back =="
for v in 0.46.19 0.46.20 "$BRIDGE"; do
    before_b="$(ls -d "$ROOT/var/backups/k2-to-k5/"* 2>/dev/null | sort)"
    echo "$v" >"$WORK/k2-version"
    systemctl restart "$UNIT" || fail "K2 $v didn't start"
    [ "$(ready_as K2 30)" = K2 ] && [ "$(bs version)" = "$v" ] || fail "the fake K2 doesn't answer as $v"
    k5 daemon install --from-k2 "$REL" --wait 240
    [ "$rc" = 0 ] || { tail -20 "$SD/daemon.log" >&2; fail "move from K2 $v: exit $rc
$err"; }
    printf '%s' "$out" | grep -qF "Moved: $UNIT runs K5 $VER (was K2 $v)." || fail "move from K2 $v: no Moved line: $out"
    [ "$(bs productName)" = K5 ] || fail "move from K2 $v: K5 doesn't answer"
    check_commands "move from K2 $v"
    Bv="$(comm -13 <(printf '%s\n' "$before_b") <(ls -d "$ROOT/var/backups/k2-to-k5/"* | sort))"
    [ "$(printf '%s\n' "$Bv" | wc -l)" = 1 ] && [ -f "$Bv/move.json" ] || fail "move from K2 $v: its backup: $Bv"
    python3 -c "import json; assert json.load(open('$Bv/move.json'))['k2Version']=='$v'" || fail "move from K2 $v: move.json's k2Version"
    if [ "$v" = 0.46.19 ]; then
        # A move back that stops partway: the root helper is K2's again, the
        # daemon K5's still. The lines say so and name the command that goes
        # on (run right below).
        echo "k2-daemon.k5-move" >"$WORK/fail-cp"
        echo "error writing 'k2-daemon.k5-move': No space left on device" >"$WORK/fail-cp-says"
        k5 daemon install --back-to-k2 "$Bv" --wait 120
        rm -f "$WORK/fail-cp" "$WORK/fail-cp-says"
        [ "$rc" = 1 ] || fail "a move back whose daemon can't be written: exit $rc"
        for want in "THE MOVE BACK DID NOT FINISH: cp " "The server now:" "  as before the move: " "K5's, or the move's own: $H/.local/bin/k2-daemon" "  running: K5 $VER" \
            "  a restart of this computer starts K5" "The disk is full. What you can free:" "Then run this again; it goes on from here: sudo $K5CLI daemon install --back-to-k2 $Bv"; do
            printf '%s' "$err" | grep -qF -- "$want" || fail "the stopped move back lacks '$want':
$err"
        done
        printf '%s' "$err" | grep "as before the move: " | grep -qF "$ROOT/usr/local/libexec/k2-root-helper" || fail "the stopped move back doesn't say the root helper is K2's: $err"
        ok "a move back that stops partway says whose each part is, what runs, and the command that goes on"
    fi
    k5 daemon install --back-to-k2 "$Bv" --wait 120
    [ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "Back on K2 $v" || fail "back to K2 $v: $rc $out $err"
    [ "$(bs productName)" = K2 ] && [ "$(bs version)" = "$v" ] || fail "back to K2 $v: $(bs productName) $(bs version)"
    [ "$(rootside)" = "$ORIG" ] || fail "back to K2 $v: a root-side file or command isn't as it was:
$(rootside)"
    rm -rf "$Bv"
    ok "K2 $v: moved to K5 $VER (commands to K5's CLI) and back to K2 $v, every file and command as it was"
done
echo "$K2V" >"$WORK/k2-version"
systemctl restart "$UNIT" || fail "K2 $K2V didn't start again"
[ "$(ready_as K2 30)" = K2 ] && [ "$(bs version)" = "$K2V" ] || fail "the fake K2 doesn't answer as $K2V again"

echo "== the move again (the home's decision already made), the App engine in the release folder =="
engine "$REL" "$VER" k5
k5 daemon install --from-k2 "$REL" --wait 240
[ "$rc" = 0 ] && [ "$(bs productName)" = K5 ] || { tail -20 "$SD/daemon.log" >&2; fail "second move: $rc $err"; }
[ "$(ls -d "$ROOT/var/backups/k2-to-k5/"* | wc -l)" = 2 ] || fail "the second move made no backup of its own"
ok "moved again on the kept home: K5 $VER, a second backup"
for f in "k2-app-engine-linux-$ARCH" "k2-app-engine-linux-$ARCH.sig"; do
    cmp -s "$H/.k2/update/engine/$VER/$f" "$REL/$f" || fail "the App engine's $f isn't staged for K5's first start"
done
printf '%s' "$out" | grep -qF "App engine: v$VER from the release folder: K5 installs it in the minutes after its first start" || fail "no App engine line: $out"
grep -qx "the App engine of K2 $K2V" "$ROOT/usr/local/libexec/k2-app-engine" || fail "the move itself replaced the App engine"
ok "the release folder's App engine is checked and staged where K5's first start installs it from"

echo
echo "k5 server move e2e: $pass passed"
