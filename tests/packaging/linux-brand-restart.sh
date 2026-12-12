#!/usr/bin/env bash
# The k5 packages' restart on install and upgrade (K2's ruling, 11-24):
# only a user whose k2-daemon.service is ACTIVE is touched (a stopped one is
# never started); a unit that can reload (the hand-off drop-in) is reloaded,
# so a new binary that can't start leaves K2's daemon serving; without it
# nothing is restarted (K2's daemon keeps serving from memory, K5's starts
# at the next login or reboot) and a line gives the command to switch now;
# every step is logged (install output and the journal).
#
# The real functions from packaging/linux-brand.py's output (the Arch
# install file, sourced; the deb postinst carries the same text), against a
# systemctl stand-in that plays six users. No systemd, no root, any OS.
#   bash tests/packaging/linux-brand-restart.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "  ok $*"; pass=$((pass + 1)); }

WORK="$(mktemp -d -t k2-linux-brand-restart-XXXXXX)"
OUT="$ROOT/dist/arch-test-restart"
trap 'rm -rf "$WORK" "$OUT"' EXIT
K2_BRAND_DIR=brand/k5 python3 -I "$ROOT/packaging/linux-brand.py" arch --out "$OUT" >/dev/null
INSTALL="$OUT/k5.install"
[ -f "$INSTALL" ] || fail "no k5.install"

# The deb postinst carries the same function: rebrand a minimal staged root.
P="$WORK/pkgroot"
mkdir -p "$P/DEBIAN" "$P/usr/lib/systemd/user"
cp "$ROOT/packaging/arch/k2-daemon.service" "$ROOT/packaging/arch/k2-daemon-home.service" "$P/usr/lib/systemd/user/"
awk '/^cat > "\$PKGROOT\/DEBIAN\/control" <<CONTROL$/ {p=1; next} /^CONTROL$/ {p=0} p' "$ROOT/scripts/package-daemon-deb.sh" \
    | sed -e 's/\$VERSION/0.47.0/' -e 's/\$ARCH/amd64/' -e 's/\$INSTALLED_SIZE/1/' > "$P/DEBIAN/control"
K2_BRAND_DIR=brand/k5 python3 -I "$ROOT/packaging/linux-brand.py" deb "$P" >/dev/null
fn() { sed -n '/^_k5_restart_one() {$/,/^}$/p' "$1"; }
[ -n "$(fn "$INSTALL")" ] || fail "k5.install has no _k5_restart_one"
[ "$(fn "$INSTALL")" = "$(fn "$P/DEBIAN/postinst")" ] || fail "the deb postinst's _k5_restart_one differs from the Arch one"
ok "the Arch install file and the deb postinst carry the same restart"
grep -q 'try-restart' "$INSTALL" "$P/DEBIAN/postinst" && fail "a try-restart is left"

# systemctl --user -M <user>@ <verb> [args] k2-daemon.service, per user:
# $S/<user>/{active,canreload,fail-restart,fail-start,fail-reload}.
S="$WORK/state"
STUB="$WORK/stub"
mkdir -p "$STUB"
cat > "$STUB/systemctl" <<EOF
#!/bin/sh
echo "systemctl \$*" >> "$WORK/calls"
[ "\$1" = "--user" ] && [ "\$2" = "-M" ] || exit 9
u="\${3%@}"; verb="\$4"; d="$S/\$u"
case "\$verb" in
    daemon-reload) exit 0 ;;
    is-active) [ -e "\$d/active" ] ;;
    show) [ -e "\$d/canreload" ] && echo yes || echo no ;;
    reload) [ -e "\$d/fail-reload" ] && exit 1; exit 0 ;;
    restart) rm -f "\$d/active"; [ -e "\$d/fail-restart" ] && exit 1; touch "\$d/active" ;;
    start) [ -e "\$d/fail-start" ] && exit 1; touch "\$d/active" ;;
    *) exit 8 ;;
esac
EOF
cat > "$STUB/logger" <<EOF
#!/bin/sh
echo "logger \$*" >> "$WORK/journal"
EOF
# alice has a home; runuser runs the command as this user.
mkdir -p "$WORK/home/alice"
printf '#!/bin/sh\n[ "$2" = alice ] && echo "alice:x:1000:1000::%s/home/alice:/bin/sh"\n' "$WORK" > "$STUB/getent"
printf '#!/bin/sh\necho "$2" >> "%s/runuser"\nshift 3\nexec "$@"\n' "$WORK" > "$STUB/runuser"
chmod 0755 "$STUB/systemctl" "$STUB/logger" "$STUB/getent" "$STUB/runuser"
mk() { _u_last="$1"; mkdir -p "$S/$1"; shift; for f in "$@"; do touch "$S/$_u_last/$f"; done; }
mk alice active
mk bob
mk carol active canreload
mk dave active fail-restart
mk erin active fail-restart fail-start
mk frank active canreload fail-reload
: > "$WORK/calls"; : > "$WORK/journal"

out="$(PATH="$STUB:$PATH" bash -c '
    . "$1"
    _k5_running_users() { printf "%s\n" alice bob carol dave erin frank; }
    _k5_restart_running
' _ "$INSTALL")"
calls() { grep -- "-M $1@ " "$WORK/calls" | awk '{print $5}' | tr '\n' ' '; }
says() { printf '%s\n' "$out" | grep -qF "K5: $1" || fail "the output doesn't say: $1
$out"; grep -qF -- "$1" "$WORK/journal" || fail "the journal doesn't have: $1"; }

[ "$(calls alice)" = "daemon-reload is-active show " ] || fail "alice (no hand-off): $(calls alice)"
[ -e "$S/alice/active" ] || fail "alice's daemon went down"
says "the daemon of alice keeps running the old program (its unit can't hand over); the new one starts at their next login or reboot, or now with: systemctl --user restart k2-daemon"
ok "an active daemon without the hand-off is never restarted: it keeps serving, and the line gives the command to switch now"

logs="$WORK/home/alice/.local/state/dev.k5.app/logs"
[ -d "$logs" ] && [ ! -e "$WORK/home/alice/.k2" ] && [ ! -e "$WORK/home/alice/.k5" ] || fail "alice's log folder: $(find "$WORK/home/alice")"
[ "$(cat "$WORK/runuser")" = alice ] || fail "runuser ran for: $(cat "$WORK/runuser")"
grep -qx "StandardOutput=append:%h/${logs#"$WORK/home/alice/"}/daemon.stdout.log" "$OUT/k2-daemon.service" || fail "the unit logs elsewhere"
ok "the log folder the new unit needs is made as the user, and no home is"

[ "$(calls bob)" = "daemon-reload is-active " ] || fail "bob (stopped): $(calls bob)"
[ ! -e "$S/bob/active" ] || fail "bob's stopped daemon was started"
says "the daemon of bob is not running; left as it is"
ok "a stopped daemon is never started"

[ "$(calls carol)" = "daemon-reload is-active show reload " ] || fail "carol: $(calls carol)"
says "handed the daemon of carol over to the new binary (systemctl reload)"
ok "a unit that can reload is handed over (no restart)"

[ "$(calls frank)" = "daemon-reload is-active show reload " ] || fail "frank: $(calls frank)"
[ -e "$S/frank/active" ] || fail "frank's daemon went down"
says "could not hand the daemon of frank over; it keeps running the old one"
ok "a failed hand-off leaves K2's daemon serving, with a line saying so"

for u in dave erin; do
    [ "$(calls $u)" = "daemon-reload is-active show " ] || fail "$u (a restart would fail): $(calls $u)"
    [ -e "$S/$u/active" ] || fail "$u's daemon went down"
done
! grep -qE " (restart|start|stop) " "$WORK/calls" || fail "something was restarted, started or stopped: $(grep -E ' (restart|start|stop) ' "$WORK/calls")"
ok "where a restart would fail, nothing is restarted: no daemon goes down (no restart, start or stop anywhere)"

[ "$(grep -c . "$WORK/journal")" = 6 ] || fail "one journal line per user: $(cat "$WORK/journal")"
grep -q "^logger -t k5-package -- " "$WORK/journal" || fail "journal tag: $(head -1 "$WORK/journal")"
ok "every step is in the journal (tag k5-package)"

# The postinst runs under /bin/sh (dash on Debian and Ubuntu): run its
# function under this machine's sh.
: > "$WORK/calls"; : > "$WORK/journal"; mk alice active
PATH="$STUB:$PATH" sh -c "$(fn "$P/DEBIAN/postinst"); _k5_log() { echo \"\$*\"; }; _k5_restart_one alice" >/dev/null
[ "$(calls alice)" = "daemon-reload is-active show " ] || fail "sh: alice: $(calls alice)"
ok "the deb postinst's function runs under sh ($(readlink -f /bin/sh 2>/dev/null || echo /bin/sh))"

echo "== the K2 floor names the bridge from its one place =="
BRIDGE="$(grep -v '^#' "$ROOT/brand/k2-bridge-version.txt" | grep .)"
grep -qF "at or below $BRIDGE (the last K2)" "$OUT/k2-floor-guard" || fail "the guard doesn't name $BRIDGE: $(cat "$OUT/k2-floor-guard")"
grep -qF "($BRIDGE)" "$OUT/k5-k2-floor.hook" || fail "the hook doesn't name $BRIDGE"
grep -qx 'echo "To go back on purpose, remove K5 first: pacman -R k5" >&2' "$OUT/k2-floor-guard" || fail "the guard's way back isn't pacman -R k5"
ok "the hook and guard name $BRIDGE (brand/k2-bridge-version.txt) and the way back, pacman -R k5"
mkdir -p "$WORK/tree/src-tauri"
cp -R "$ROOT/packaging" "$ROOT/brand" "$WORK/tree/"
cp "$ROOT/src-tauri/tauri.conf.json" "$WORK/tree/src-tauri/"
printf '# moved\n9.9.9\n' > "$WORK/tree/brand/k2-bridge-version.txt"
mkdir -p "$WORK/tree/dist"
K2_BRAND_DIR=brand/k5 python3 -I "$WORK/tree/packaging/linux-brand.py" arch --out "$WORK/tree/dist/arch-k5" >/dev/null
grep -qF "at or below 9.9.9 (the last K2)" "$WORK/tree/dist/arch-k5/k2-floor-guard" || fail "a moved bridge version didn't reach the guard"
printf '0.46.20\n0.46.21\n' > "$WORK/tree/brand/k2-bridge-version.txt"
if K2_BRAND_DIR=brand/k5 python3 -I "$WORK/tree/packaging/linux-brand.py" arch --out "$WORK/tree/dist/arch-k5" 2>"$WORK/err"; then
    fail "two bridge versions were accepted"
fi
grep -q "want one x.y.z line" "$WORK/err" || fail "the refusal: $(cat "$WORK/err")"
ok "moving the file moves the floor; a file with two versions is refused"

echo ""
echo "linux-brand-restart: $pass passed"
