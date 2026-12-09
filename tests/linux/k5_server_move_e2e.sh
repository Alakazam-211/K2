#!/usr/bin/env bash
# k5 daemon install --from-k2 / --back-to-k2, end to end, on Linux, with the
# REAL brand-k5 k5-cli and k2-daemon (debug builds) and a fake K2 server in a
# temp folder. Nothing outside the temp folder is read or written: the debug
# build's K2_TEST_MOVE_ROOT stands in for / (the unit's drop-in folder, the
# root helper, /var/backups, /proc) and K2_TEST_SERVER_ROOT for the daemon's
# server facts. No root, no real systemd, no network.
#
#   bash tests/linux/k5_server_move_e2e.sh <k5-cli> <k2-daemon> <k2-root-helper> <k2-root-helper-testsign>
#
# Build them first, brand k5 (on a compute node, never the M5):
#   K2_BRAND_DIR=$PWD/brand/k5 cargo build -p k2-daemon -p k5-cli --bins
#   K2_BRAND_DIR=$PWD/brand/k5 cargo build -p k2-root-helper --features test-keys --bins --examples
#
# Stand-ins on PATH: systemctl (show / cat / daemon-reload / restart over the
# temp unit files; restart kills the main process and starts ExecStart= with
# the unit's Environment=, recording its exit status), getent (the daemon
# user "k2" is this test's own user, home under the temp root), runuser
# (runs the command), minisign (a .sig2 carrying GOOD-DAEMON-SIG SHA:<hex>
# verifies the file with that sha256, as tests/packaging/install-daemon-root-helper.sh),
# and sqlite3 when the node has none (python3's sqlite3: .backup, PRAGMA).
# The root helper is signed for real with the root-helper TEST key, which
# only a debug k5-cli under K2_TEST_MOVE_ROOT trusts.
#
# The fake K2 0.46.20 daemon is python3 behind a K2 brand mark: it writes
# ~/.k2/daemon.port and answers /boot-status (version from a file, so a
# test can play an older K2). Tests fail loudly; there are no skips.
set -euo pipefail

K5CLI="$(realpath "${1:?usage: $0 <k5-cli> <k2-daemon> <k2-root-helper> <testsign>}")"
DAEMON="$(realpath "${2:?k2-daemon}")"
HELPER="$(realpath "${3:?k2-root-helper}")"
TESTSIGN="$(realpath "${4:?k2-root-helper-testsign}")"
REPO="$(cd "$(dirname "$0")/../.." && pwd)"

[ "$(uname -s)" = Linux ] || { echo "FAIL: Linux only" >&2; exit 1; }
for t in python3 curl sha256sum setsid; do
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
mkdir -p "$ROOT/etc/systemd/system" "$ROOT/usr/local/libexec" "$ROOT/etc/k2-root-helper" \
    "$H/.k2/apps/a1" "$H/.local/bin" "$SD" "$SHIMS" "$REL" "$WORK/callerhome" "$WORK/rt/run" "$WORK/rt/tmp" "$WORK/agentshim"
chmod 0700 "$WORK/rt/run"
cleanup() {
    local p
    p="$(cat "$SD/pid" 2>/dev/null || true)"
    [ -z "$p" ] || kill "$p" 2>/dev/null || true
    pkill -f "$WORK" 2>/dev/null || true
    sleep 1
    pkill -9 -f "$WORK" 2>/dev/null || true
    if [ "${KEEP_WORK:-0}" = 1 ]; then echo "work kept: $WORK"; else rm -rf "$WORK"; fi
}
trap cleanup EXIT
UNIT=k2-daemon.service
UNITF="$ROOT/etc/systemd/system/$UNIT"
ARCH="$(uname -m)"
case "$ARCH" in x86_64|amd64) ARCH=x86_64 ;; aarch64|arm64) ARCH=aarch64 ;; *) fail "arch $ARCH" ;; esac
VER="$(sed -n 's/^version = "\([0-9.]*\)"$/\1/p' "$REPO/crates/k2-daemon/Cargo.toml" | head -n1)"
[ -n "$VER" ] || fail "no daemon version"
REALPATH_PATH="$PATH"

# ── Stand-ins ──────────────────────────────────────────────────────────
cat >"$SHIMS/getent" <<SH
#!/bin/sh
[ "\$1" = passwd ] && [ "\$2" = k2 ] && { echo "k2:x:$(id -u):$(id -g)::$H:/bin/sh"; exit 0; }
exit 2
SH
cat >"$SHIMS/runuser" <<'SH'
#!/bin/sh
[ "$1" = "-u" ] && [ "$3" = "--" ] || { echo "runuser shim: bad argv $*" >&2; exit 97; }
shift 3
exec "$@"
SH
cat >"$SHIMS/minisign" <<'SH'
#!/bin/sh
sig=""; msg=""; inline=""
while [ $# -gt 0 ]; do
    case "$1" in -x) sig="$2"; shift 2 ;; -P) inline="$2"; shift 2 ;; -m) msg="$2"; shift 2 ;; *) shift ;; esac
done
[ -n "$inline" ] || exit 1
grep -q GOOD-DAEMON-SIG "$sig" || exit 1
want="$(sed -n 's/.*GOOD-DAEMON-SIG SHA:\([0-9a-f]*\).*/\1/p' "$sig")"
got="$(sha256sum "$msg" | awk '{print $1}')"
[ -n "$want" ] && [ "$got" = "$want" ] || exit 1
sed -n 's/^trusted comment: //p' "$sig"
SH
if ! command -v sqlite3 >/dev/null 2>&1; then
    cat >"$SHIMS/sqlite3" <<'SH'
#!/usr/bin/env python3
# A sqlite3 stand-in for the node: -cmd/.timeout, -readonly, .backup 'x', SQL.
import sqlite3, sys
a = sys.argv[1:]; ro = False
while a and a[0].startswith("-"):
    f = a.pop(0)
    if f == "--": break
    if f == "-cmd": a.pop(0)
    elif f == "-readonly": ro = True
db, cmd = a[0], a[1]
con = sqlite3.connect(("file:%s?mode=ro" % db) if ro else db, uri=ro, timeout=15)
if cmd.startswith(".backup "):
    dst = sqlite3.connect(cmd.split(" ", 1)[1].strip().strip("'")); con.backup(dst); dst.close()
else:
    for row in con.execute(cmd): print("|".join(str(c) for c in row))
SH
fi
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
        # The supervisor holds none of the caller's descriptors (the move reads
        # systemctl's output to its end, as it does the real one's).
        ( setsid sh -c 'echo \$\$ >"\$0"; exec env -i "\$@"' "\$SD/pid" "\${envs[@]}" "\$exe" >>"\$SD/daemon.log" 2>&1 </dev/null; echo \$? >"\$SD/status" ) >/dev/null 2>&1 </dev/null &
        for _ in \$(seq 1 50); do [ -s "\$SD/pid" ] && break; sleep 0.1; done
        [ -s "\$SD/pid" ] ;;
    *) echo "systemctl shim: \$1 is not played here" >&2; exit 1 ;;
esac
SH
chmod +x "$SHIMS"/*
export PATH="$SHIMS:$PATH"

# ── The fake K2 0.46.20 server ─────────────────────────────────────────
echo 0.46.20 >"$WORK/k2-version"
cat >"$WORK/fake_k2.py" <<PY
import http.server, json, os
home = os.environ["HOME"]
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/boot-status":
            self.send_response(404); self.end_headers(); return
        v = open("$WORK/k2-version").read().strip()
        b = json.dumps({"version": v, "phase": "ready", "productName": "K2", "cliName": "k2"}).encode()
        self.send_response(200); self.send_header("Content-Type", "application/json"); self.end_headers(); self.wfile.write(b)
    def log_message(self, *a): pass
s = http.server.HTTPServer(("127.0.0.1", 0), H)
open(os.path.join(home, ".k2", "daemon.port"), "w").write(str(s.server_address[1]))
s.serve_forever()
PY
mark() { printf 'K5_BRAND_MARK=%s' "$1"; head -c $((32 - 14 - ${#1})) /dev/zero; }
{ printf '#!/bin/sh\nexec python3 %s\n' "$WORK/fake_k2.py"; mark k2; printf '\n'; } >"$H/.local/bin/k2-daemon"
chmod 0755 "$H/.local/bin/k2-daemon"
cp "$H/.local/bin/k2-daemon" "$WORK/k2-daemon.orig"
printf 'K2 0.46.20 k5-cli (brand k2, off by default)\n' >"$H/.local/bin/k5-cli"
chmod 0755 "$H/.local/bin/k5-cli"
printf 'old root helper 0.46.20\n' >"$ROOT/usr/local/libexec/k2-root-helper"
chmod 0755 "$ROOT/usr/local/libexec/k2-root-helper"
printf 'user = "k2"\nunit = "k2-daemon.service"\nscope = "system"\n' >"$ROOT/etc/k2-root-helper/daemon.toml"
printf "K2 0.46.20's file\n" >"$H/.k2/k2-was-here.txt"
printf 'not a database\n' >"$H/.k2/fake.db"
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
    port="$(cat "$H/.k2/daemon.port" 2>/dev/null || true)"
    [ -n "$port" ] || { echo ""; return; }
    curl -sS --noproxy '*' --max-time 4 "http://127.0.0.1:$port/boot-status" 2>/dev/null \
        | python3 -c "import json,sys; print(json.load(sys.stdin).get('$1',''))" 2>/dev/null || echo ""
}
for _ in $(seq 1 100); do [ "$(bs version)" = 0.46.20 ] && break; sleep 0.1; done
[ "$(bs productName)" = K2 ] || fail "the fake K2 doesn't answer /boot-status"
ok "fake K2 0.46.20 running under $UNIT (pid $(cat "$SD/pid"))"

# ── The K5 release folder ──────────────────────────────────────────────
sig2() { # sig2 <file> <asset>
    printf 'untrusted comment: test\nRUQGOOD-DAEMON-SIG SHA:%s\ntrusted comment: timestamp:1\tfile:%s\tversion:%s\nGLOBAL\n' \
        "$(sha256sum "$1" | awk '{print $1}')" "$2" "$VER" >"$1.sig2"
}
release() { # release <dir>
    local d="$1" da="k2-daemon-linux-$ARCH" ka="k5-cli-linux-$ARCH" ra="k2-root-helper-linux-$ARCH" proto
    mkdir -p "$d"
    cp "$DAEMON" "$d/$da"; sig2 "$d/$da" "$da"
    cp "$K5CLI" "$d/$ka"; sig2 "$d/$ka" "$ka"; (cd "$d" && sha256sum "$ka" >"$ka.sha256")
    cp "$HELPER" "$d/$ra"
    proto="$(LC_ALL=C grep -a -o 'K2_ROOT_HELPER_BUILD v=[0-9.]* proto=[0-9]*' "$d/$ra" | head -n1 | sed 's/.*proto=//')"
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
release "$REL"
ok "release folder: K5 $VER for linux-$ARCH (daemon + k5-cli .sig2/.sha256, root helper signed with the TEST key)"

# ── Running the move ───────────────────────────────────────────────────
k5() { # k5 <args...>: sets out, err, rc
    set +e
    out="$(env -u K2_HOME -u K2_PORT -u K2_HOST -u K2_HOOK_SOCK -u K2_HOOK_TOKEN -u K2_TOKEN -u K2_SESSION_ID \
        HOME="$WORK/callerhome" K2_TEST_MOVE_ROOT="$ROOT" TMPDIR="$WORK/rt/tmp" "$K5CLI" "$@" 2>"$WORK/err")"
    rc=$?
    set -e
    err="$(cat "$WORK/err")"
}
snapshot() { # what must not change on a refusal
    { find "$ROOT/etc" "$ROOT/usr" "$H/.local" -type f -exec sha256sum {} + | sort
      [ -d "$ROOT/var" ] && find "$ROOT/var" | sort
      ls -a "$H"; } 2>/dev/null
}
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

WANT_PRODUCT=K2
echo "== help, usage, study =="
k5 daemon install --from-k2 --help
[ "$rc" = 0 ] || fail "help exit $rc: $err"
for w in "Usage: k5 daemon install --from-k2 <release folder>" "--back-to-k2 <backup folder>" "keep-k2-home.json" "study server-move"; do
    printf '%s' "$out" | grep -qF -- "$w" || fail "help lacks '$w': $out"
done
ok "k5 daemon install --from-k2 --help: the move's own page"
k5 daemon install --back-to-k2 --help
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF -- "--back-to-k2" || fail "back help: $rc $err"
k5 daemon install --from-k2 "$REL" --version 0.47.2
[ "$rc" = 2 ] && printf '%s' "$err" | grep -qF "doesn't go with --from-k2" || fail "usage: rc $rc $err"
ok "a stray install flag beside --from-k2 is a usage error (exit 2)"
k5 study server-move
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "study server-move" && printf '%s' "$out" | grep -qF "daemon install --from-k2 <folder>" \
    || fail "study page: rc $rc out: $out err: $err"
ok "k5 study server-move prints the page"

echo "== refusals: each changes nothing =="
before="$(snapshot)"
k5 daemon install --from-k2 "$REL" --dry-run
[ "$rc" = 0 ] || fail "dry run exit $rc: $err"
printf '%s' "$out" | grep -qF "DRY RUN" || fail "dry run: $out"
printf '%s' "$out" | grep -qF "added as $ROOT/etc/systemd/system/$UNIT.d/k5-exit-77.conf" || fail "dry run exit 77 line: $out"
printf '%s' "$out" | grep -qF "databases:      2 under" || fail "dry run: two databases (fake.db is no database): $out"
[ "$(snapshot)" = "$before" ] || fail "the dry run changed something"
ok "--dry-run: the plan (exit-77 drop-in, 2 databases), nothing changed"

mkdir -p "$ROOT/usr/share/applications"; : >"$ROOT/usr/share/applications/dev.k5.app.desktop"
refused "a desktop app (K5's entry)" "isn't a server by K5's rule: a K2 or K5 desktop app is installed ($ROOT/usr/share/applications/dev.k5.app.desktop)" --from-k2 "$REL"
rm -rf "$ROOT/usr/share"
echo 0.46.19 >"$WORK/k2-version"
refused "K2 below the bridge" "the move starts from K2 0.46.20 (the bridge, the successor note's minFrom)" --from-k2 "$REL"
echo 0.46.20 >"$WORK/k2-version"
mkdir -p "$H/.config/systemd/user"; : >"$H/.config/systemd/user/k2-daemon.service"
refused "a competing user unit" "A user unit for the daemon is here too" --from-k2 "$REL"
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
BAD5="$WORK/rel-k2ver"; release "$BAD5"; sed -i "s/\"version\": \"$VER\"/\"version\": \"0.46.20\"/" "$BAD5/daemon-latest.json"
refused "a K2 release folder" "says version 0.46.20: not a K5 release that keeps a server's home" --from-k2 "$BAD5"
BAD6="$WORK/rel-missing"; release "$BAD6"; rm "$BAD6/k2-root-helper-linux-$ARCH.sig"
refused "a missing root helper signature" "has no usable k2-root-helper-linux-$ARCH.sig" --from-k2 "$BAD6"
mkdir -m 0777 "$WORK/open"
refused "a backup folder under a folder anyone may write" "must be a folder owned by root that no one else may write" --from-k2 "$REL" --backup-dir "$WORK/open/b"
[ ! -e "$WORK/open/b" ] || fail "the refused backup folder was made"
[ ! -e "$ROOT/var" ] || fail "a refusal made a backup folder"

echo "== the move =="
k2_ino="$(stat -c '%d:%i' "$H/.k2")"
: >"$SD/calls.log"
k5 daemon install --from-k2 "$REL" --wait 240
printf '%s\n' "$out" | sed 's/^/    | /'
[ "$rc" = 0 ] || { tail -40 "$SD/daemon.log" >&2; fail "the move: exit $rc
$err"; }
printf '%s' "$out" | grep -qF "Moved: $UNIT runs K5 $VER (was K2 0.46.20)." || fail "no Moved line: $out"
[ "$(bs productName)" = K5 ] && [ "$(bs version)" = "$VER" ] && [ "$(bs cliName)" = k5 ] || fail "boot-status after the move: $(bs productName) $(bs version)"
ok "K5 $VER answers /boot-status under the same unit"
[ -f "$H/.local/state/dev.k5.app/keep-k2-home.json" ] || fail "no keep-k2-home.json"
[ ! -e "$H/.k5" ] && [ ! -L "$H/.k5" ] || fail "~/.k5 was made"
[ -d "$H/.k2" ] && [ ! -L "$H/.k2" ] && [ "$(stat -c '%d:%i' "$H/.k2")" = "$k2_ino" ] || fail "~/.k2 isn't the same folder"
[ "$(cat "$H/.k2/k2-was-here.txt")" = "K2 0.46.20's file" ] || fail "K2's file changed"
[ "$(python3 -c "import sqlite3; print(sqlite3.connect('$H/.k2/notes.db').execute('select count(*) from t').fetchone()[0])")" = 500 ] || fail "notes.db changed"
ok "home kept: keep-k2-home.json written, ~/.k2 the same folder (K2's files as they were), no ~/.k5"
cmp -s "$H/.local/bin/k2-daemon" "$DAEMON" || fail "ExecStart isn't K5's daemon"
cmp -s "$H/.local/bin/k5-cli" "$K5CLI" || fail "k5-cli isn't K5's"
cmp -s "$ROOT/usr/local/libexec/k2-root-helper" "$HELPER" || fail "the root helper isn't K5's"
cmp -s "$UNITF" "$WORK/unit.orig" || fail "the unit file changed"
grep -qx "RestartPreventExitStatus=77" "$ROOT/etc/systemd/system/$UNIT.d/k5-exit-77.conf" || fail "no exit-77 drop-in"
[ ! -e "$H/.config/systemd/user" ] || fail "a user unit was written"
grep -qx "restart $UNIT" "$SD/calls.log" || fail "never restarted"
! grep -Eq '^(stop|disable|kill|enable)( |$)' "$SD/calls.log" || fail "the move stopped, disabled or killed the unit: $(cat "$SD/calls.log")"
ok "binaries swapped at ExecStart (daemon, k5-cli) and the root helper; unit file as it was; exit-77 drop-in added; restart only, no stop; no user unit"
B="$(ls -d "$ROOT/var/backups/k2-to-k5/"*)"
[ "$(printf '%s\n' "$B" | wc -l)" = 1 ] || fail "backups: $B"
[ "$(stat -c '%a' "$B/system")" = 700 ] && [ "$(stat -c '%a' "$B/move.json")" = 600 ] || fail "backup modes"
cmp -s "$B/system/k2-daemon" "$WORK/k2-daemon.orig" || fail "the saved daemon isn't K2's"
grep -q "old root helper 0.46.20" "$B/system/k2-root-helper" || fail "the saved root helper"
cmp -s "$B/system/unit" "$WORK/unit.orig" || fail "the saved unit"
[ -f "$B/system/daemon.toml" ] && [ -f "$B/system/k5-cli" ] || fail "saved daemon.toml / k5-cli"
for db in notes.db apps%a1%app.sqlite; do
    [ "$(python3 -c "import sqlite3; c=sqlite3.connect('$B/db/$db'); print(c.execute('pragma integrity_check').fetchone()[0], c.execute('select count(*) from t').fetchone()[0])")" = "ok 500" ] \
        || fail "backup of $db"
done
[ ! -e "$B/db/fake.db" ] || fail "fake.db (no database) was backed up"
python3 -c "import json; j=json.load(open('$B/move.json')); assert j['k2Version']=='0.46.20' and j['k5Version']=='$VER' and j['unit']=='$UNIT' and j['addedDropIn'].endswith('k5-exit-77.conf'), j" \
    || fail "move.json"
ok "backup $B: binaries, unit, root helper, daemon.toml (root only), move.json, 2 databases (integrity ok, 500 rows each)"

k5 daemon install --from-k2 "$REL"
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "already runs K5 $VER" || fail "re-run: rc $rc $out $err"
ok "running it again: already moved, exit 0"
WANT_PRODUCT=K5
refused "--back-to-k2 on a folder that is no backup" "move.json" --back-to-k2 "$WORK/rt"

echo "== back to K2 =="
k5 daemon install --back-to-k2 "$B" --dry-run
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "DRY RUN" || fail "back dry run: $rc $err"
k5 daemon install --back-to-k2 "$B" --wait 60
printf '%s\n' "$out" | sed 's/^/    | /'
[ "$rc" = 0 ] || { tail -20 "$SD/daemon.log" >&2; fail "back: exit $rc
$err"; }
[ "$(bs productName)" = K2 ] && [ "$(bs version)" = 0.46.20 ] || fail "boot-status after going back: $(bs productName) $(bs version)"
cmp -s "$H/.local/bin/k2-daemon" "$WORK/k2-daemon.orig" || fail "K2's daemon not back"
cmp -s "$H/.local/bin/k5-cli" "$B/system/k5-cli" || fail "K2's k5-cli not back"
cmp -s "$ROOT/usr/local/libexec/k2-root-helper" "$B/system/k2-root-helper" || fail "K2's root helper not back"
[ ! -e "$ROOT/etc/systemd/system/$UNIT.d/k5-exit-77.conf" ] || fail "the exit-77 drop-in stayed"
cmp -s "$UNITF" "$WORK/unit.orig" || fail "the unit file changed"
[ "$(stat -c '%d:%i' "$H/.k2")" = "$k2_ino" ] && [ -f "$H/.local/state/dev.k5.app/keep-k2-home.json" ] || fail "home after going back"
ok "back on K2 0.46.20: daemon, k5-cli, root helper restored; the move's drop-in off; ~/.k2 the same folder; keep-k2-home.json stays"
k5 daemon install --back-to-k2 "$B"
[ "$rc" = 0 ] && printf '%s' "$out" | grep -qF "already runs K2 0.46.20" || fail "back again: $rc $out $err"
ok "going back again: already K2, exit 0"

echo "== the move again (the home's decision already made) =="
k5 daemon install --from-k2 "$REL" --wait 240
[ "$rc" = 0 ] && [ "$(bs productName)" = K5 ] || { tail -20 "$SD/daemon.log" >&2; fail "second move: $rc $err"; }
[ "$(ls -d "$ROOT/var/backups/k2-to-k5/"* | wc -l)" = 2 ] || fail "the second move made no backup of its own"
ok "moved again on the kept home: K5 $VER, a second backup"

echo
echo "k5 server move e2e: $pass passed"
