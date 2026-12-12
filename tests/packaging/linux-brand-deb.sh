#!/usr/bin/env bash
# The daemon .deb under brand k2 and brand k5 (k5 debut readiness C7):
# scripts/package-daemon-deb.sh's real packing step, with stand-in programs,
# then dpkg itself in a scratch root: install, the move from k2-daemon to
# k5-daemon, the K2 floor, and remove.
#
#   bash tests/packaging/linux-brand-deb.sh
#
# Brand k2 (no K2_BRAND_DIR): Package k2-daemon, the control text exactly
# the script's own heredoc, no package relations, no maintainer scripts,
# the unit text packaging/arch's: today's package.
# Brand k5: Package k5-daemon, which provides, replaces and conflicts
# k2-daemon; dpkg -i over an installed k2-daemon removes it and takes its
# files (the same paths, the unit k2-daemon.service kept by name, its
# ExecStart unchanged); the postinst enables the unit for every user; dpkg
# then refuses k2-daemon while k5-daemon is installed; removing k5-daemon
# removes its files and the global enable and leaves ~/.k2 alone.
#
# Needs Linux with dpkg, dpkg-deb, fakeroot and python3 3.11+ (an Ubuntu
# compute node). dpkg runs as the job user: fakeroot, --force-not-root,
# --root on a scratch folder, --force-script-chrootless (the maintainer
# scripts run with DPKG_ROOT set; systemctl is a logging stand-in). No
# root, nothing outside the scratch folder. No skips.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
pass=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "  ok $*"; pass=$((pass + 1)); }

[ "$(uname -s)" = "Linux" ] || fail "this test runs on Linux (dpkg)"
for t in dpkg dpkg-deb dpkg-query fakeroot python3; do
    command -v "$t" >/dev/null || fail "missing $t"
done
unset K2_BRAND_DIR

WORK="$(mktemp -d -t k2-linux-brand-deb-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT

# Stand-in programs (the packing step never runs them).
B="$WORK/bin"
mkdir -p "$B"
for p in k2-daemon k2-node k5-cli; do
    printf '#!/bin/sh\necho %s\n' "$p" > "$B/$p"
    chmod 0755 "$B/$p"
done

# shellcheck source=scripts/package-daemon-deb.sh
. "$ROOT/scripts/package-daemon-deb.sh"
pack() { # <brand dir or ""> <version> <out>
    ( if [ -n "$1" ]; then export K2_BRAND_DIR="$1"; fi
      k2_daemon_deb_pack "$B/k2-daemon" "$B/k2-node" "$B/k5-cli" "$2" amd64 "$3" ) >"$WORK/pack.log" 2>&1 \
        || { cat "$WORK/pack.log" >&2; fail "pack $1 $2"; }
}
pack "" 0.46.18 "$WORK/out"
K2DEB="$WORK/out/k2-daemon_0.46.18_amd64.deb"
pack brand/k5 0.47.0 "$WORK/out"
K5DEB="$WORK/out/k5-daemon_0.47.0_amd64.deb"
[ -f "$K2DEB" ] || fail "no $K2DEB: $(ls "$WORK/out")"
[ -f "$K5DEB" ] || fail "no $K5DEB: $(ls "$WORK/out")"

echo "== brand k2: today's package =="
ctl="$(dpkg-deb -f "$K2DEB")"
want="$(awk '/^cat > "\$PKGROOT\/DEBIAN\/control" <<CONTROL$/ {p=1; next} /^CONTROL$/ {p=0} p' "$ROOT/scripts/package-daemon-deb.sh" \
    | sed -e 's/\$VERSION/0.46.18/' -e 's/\$ARCH/amd64/' -e "s/\$INSTALLED_SIZE/$(dpkg-deb -f "$K2DEB" Installed-Size)/")"
[ -n "$want" ] || fail "no CONTROL heredoc in scripts/package-daemon-deb.sh"
[ "$ctl" = "$want" ] || fail "k2's control is not the script's heredoc: $(diff <(echo "$want") <(echo "$ctl"))"
ok "the control is the script's own text (Package: k2-daemon, no relations)"
dpkg-deb --ctrl-tarfile "$K2DEB" | tar -t | sort > "$WORK/k2.ctrl"
[ "$(cat "$WORK/k2.ctrl")" = "$(printf './\n./control')" ] || fail "k2's control files: $(cat "$WORK/k2.ctrl")"
ok "no maintainer scripts"
dpkg-deb -c "$K2DEB" | awk '{print $6}' | sort > "$WORK/k2.files"
want_files="./
./usr/
./usr/bin/
./usr/bin/k2-daemon
./usr/bin/k2-node
./usr/bin/k5-cli
./usr/lib/
./usr/lib/systemd/
./usr/lib/systemd/user/
./usr/lib/systemd/user/k2-daemon-home.service
./usr/lib/systemd/user/k2-daemon.service
./usr/share/
./usr/share/doc/
./usr/share/doc/k2-daemon/
./usr/share/doc/k2-daemon/LICENSE.md
./usr/share/doc/k2-daemon/THIRD-PARTY-NOTICES.md"
[ "$(cat "$WORK/k2.files")" = "$want_files" ] || fail "k2's files: $(cat "$WORK/k2.files")"
dpkg-deb --fsys-tarfile "$K2DEB" | tar -xO ./usr/lib/systemd/user/k2-daemon.service > "$WORK/k2.unit"
cmp -s "$WORK/k2.unit" "$ROOT/packaging/arch/k2-daemon.service" || fail "k2's unit is not packaging/arch's"
ok "the same files as before, the unit packaging/arch's"

echo "== brand k5: the package that takes k2-daemon's place =="
f() { dpkg-deb -f "$K5DEB" "$1"; }
[ "$(f Package)" = "k5-daemon" ] || fail "Package: $(f Package)"
[ "$(f Provides)" = "k2-daemon (= 0.47.0)" ] || fail "Provides: $(f Provides)"
[ "$(f Replaces)" = "k2-daemon" ] || fail "Replaces: $(f Replaces)"
[ "$(f Conflicts)" = "k2-daemon" ] || fail "Conflicts: $(f Conflicts)"
f Description | head -1 | grep -qx "K5 daemon - AI workspace orchestration backend" || fail "Description: $(f Description)"
ok "k5-daemon provides, replaces and conflicts k2-daemon; its text says K5"
dpkg-deb -c "$K5DEB" | awk '{print $6}' | sort > "$WORK/k5.files"
[ "$(cat "$WORK/k5.files")" = "$want_files" ] || fail "k5's files are not k2's paths: $(diff "$WORK/k2.files" "$WORK/k5.files")"
dpkg-deb --fsys-tarfile "$K5DEB" | tar -xO ./usr/lib/systemd/user/k2-daemon.service > "$WORK/k5.unit"
grep -qx "Description=K5 daemon — AI workspace orchestration backend" "$WORK/k5.unit" || fail "k5 unit Description"
grep -qx "ExecStart=/usr/bin/k2-daemon" "$WORK/k5.unit" || fail "k5 unit ExecStart changed"
grep -v '^Description=\|^Documentation=\|^StandardOutput=\|^StandardError=' "$WORK/k2.unit" > "$WORK/k2.same"
grep -v '^Description=\|^Documentation=\|^StandardOutput=\|^StandardError=' "$WORK/k5.unit" > "$WORK/k5.same"
cmp -s "$WORK/k2.same" "$WORK/k5.same" \
    || fail "the k5 unit differs beyond its Description, Documentation and log files: $(diff "$WORK/k2.unit" "$WORK/k5.unit")"
! grep -v '^#' "$WORK/k5.unit" | grep -q '/\.k[25]' || fail "the k5 unit names a home: $(grep -n '/\.k[25]' "$WORK/k5.unit")"
ok "the same paths and unit name; only the unit's Description, Documentation and log files change, and it names no home"
dpkg-deb --ctrl-tarfile "$K5DEB" | tar -t | sort | tr '\n' ' ' | grep -qx '\./ \./control \./postinst \./postrm ' || fail "k5's control files: $(dpkg-deb --ctrl-tarfile "$K5DEB" | tar -t)"
ok "postinst and postrm"

echo "== dpkg in a scratch root: install k2-daemon, move to k5-daemon, the floor, remove =="
R="$WORK/root"
mkdir -p "$R/var/lib/dpkg/info" "$R/var/lib/dpkg/updates" "$R/var/lib/dpkg/triggers" "$R/home/u/.k2"
: > "$R/var/lib/dpkg/status"
: > "$R/var/lib/dpkg/available"
echo "agents and workspaces" > "$R/home/u/.k2/data"
STUB="$WORK/stub"
mkdir -p "$STUB"
cat > "$STUB/systemctl" <<EOF
#!/bin/sh
echo "systemctl \$*" >> "$WORK/systemctl.log"
exit 0
EOF
chmod 0755 "$STUB/systemctl"
: > "$WORK/systemctl.log"
dp() {
    PATH="$STUB:/usr/sbin:/usr/bin:/sbin:/bin" fakeroot dpkg --force-not-root --force-script-chrootless \
        --root="$R" --admindir="$R/var/lib/dpkg" --log="$WORK/dpkg.log" "$@" >"$WORK/dpkg.out" 2>&1
}
state() { dpkg-query --admindir="$R/var/lib/dpkg" -W -f '${Package} ${db:Status-Abbrev}\n' 2>/dev/null | sort; }

dp -i "$K2DEB" || { cat "$WORK/dpkg.out" >&2; fail "dpkg -i k2-daemon"; }
state | grep -qx "k2-daemon ii " || fail "k2-daemon not installed: $(state)"
[ -x "$R/usr/bin/k2-daemon" ] && [ -f "$R/usr/lib/systemd/user/k2-daemon.service" ] || fail "k2's files missing"
[ ! -s "$WORK/systemctl.log" ] || fail "k2-daemon ran systemctl: $(cat "$WORK/systemctl.log")"
ok "k2-daemon 0.46.18 installs, as today (nothing enabled)"

dp -i "$K5DEB" || { cat "$WORK/dpkg.out" >&2; fail "dpkg -i k5-daemon over k2-daemon"; }
state | grep -qx "k5-daemon ii " || fail "k5-daemon not installed: $(state)"
! state | grep -q "^k2-daemon ii" || fail "k2-daemon is still installed: $(state)"
grep -qF "Description=K5 daemon" "$R/usr/lib/systemd/user/k2-daemon.service" || fail "the unit file is not k5's"
dpkg-query --admindir="$R/var/lib/dpkg" -S /usr/bin/k2-daemon | grep -qx "k5-daemon: /usr/bin/k2-daemon" || fail "/usr/bin/k2-daemon owner: $(dpkg-query --admindir="$R/var/lib/dpkg" -S /usr/bin/k2-daemon)"
grep -qx "systemctl --root=$R --global enable k2-daemon.service" "$WORK/systemctl.log" || fail "no global enable: $(cat "$WORK/systemctl.log")"
! grep -q -- "-M " "$WORK/systemctl.log" || fail "a restart ran under DPKG_ROOT: $(cat "$WORK/systemctl.log")"
[ "$(cat "$R/home/u/.k2/data")" = "agents and workspaces" ] || fail "~/.k2 changed"
ok "dpkg -i k5-daemon over k2-daemon: k2-daemon removed, its files now k5-daemon's, the unit enabled for every user, ~/.k2 untouched"

if dp -i "$K2DEB"; then fail "dpkg put k2-daemon back over k5-daemon: $(cat "$WORK/dpkg.out")"; fi
grep -q "conflict" "$WORK/dpkg.out" || fail "the refusal doesn't name the conflict: $(cat "$WORK/dpkg.out")"
state | grep -qx "k5-daemon ii " || fail "k5-daemon was disturbed: $(state)"
ok "the K2 floor: dpkg refuses k2-daemon while k5-daemon is installed"

: > "$WORK/systemctl.log"
dp -r k5-daemon || { cat "$WORK/dpkg.out" >&2; fail "dpkg -r k5-daemon"; }
[ ! -e "$R/usr/bin/k2-daemon" ] && [ ! -e "$R/usr/lib/systemd/user/k2-daemon.service" ] || fail "k5's files left after remove"
grep -qx "systemctl --root=$R --global disable k2-daemon.service" "$WORK/systemctl.log" || fail "no global disable: $(cat "$WORK/systemctl.log")"
[ "$(cat "$R/home/u/.k2/data")" = "agents and workspaces" ] || fail "~/.k2 changed on remove"
ok "dpkg -r k5-daemon: files and the global enable gone, ~/.k2 kept"

echo "== bite: without Replaces, the same dpkg -i can't take k2-daemon's place =="
dpkg-deb -R "$K5DEB" "$WORK/k5-norepl"
sed -i '/^Replaces: /d' "$WORK/k5-norepl/DEBIAN/control"
fakeroot dpkg-deb --build "$WORK/k5-norepl" "$WORK/k5-norepl.deb" >/dev/null
dp -i "$K2DEB" || { cat "$WORK/dpkg.out" >&2; fail "bite: dpkg -i k2-daemon"; }
if dp -i "$WORK/k5-norepl.deb"; then fail "bite: k5-daemon without Replaces still went in over k2-daemon: $(cat "$WORK/dpkg.out")"; fi
state | grep -qx "k2-daemon ii " || fail "bite: k2-daemon was disturbed: $(state)"
ok "bite: k5-daemon without Replaces is refused over k2-daemon (so Replaces is what moves it)"

echo ""
echo "linux-brand-deb: $pass passed"
