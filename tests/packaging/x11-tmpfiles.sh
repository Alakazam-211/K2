#!/usr/bin/env bash
# x11-tmpfiles.sh: /tmp/.X11-unix's tmpfiles entry (packaging/linux/k2-x11.conf)
# is one line, and every installer ships those exact bytes:
#   - the k2-daemon .deb (scripts/package-daemon-deb.sh) installs it to
#     /usr/lib/tmpfiles.d and its postinst runs systemd-tmpfiles --create;
#   - the Arch package (packaging/arch/PKGBUILD) installs it there (pacman's
#     tmpfiles hook makes the folder);
#   - scripts/install-root-helper.sh carries the same bytes inline (it is
#     fetched alone) and runs systemd-tmpfiles --create.
# On Linux it then proves the line with the real systemd-tmpfiles in a temp
# root, as the runner (no root): systemd's own `D! /tmp/.X11-unix` line plus
# an age on /tmp (Ubuntu 24.04's 30 days) lets the daily clean remove an
# empty, old /tmp/.X11-unix (what happened on the fleet, 12-03); with
# k2-x11.conf beside them the clean keeps it and what is inside it. Fails
# loudly: on Linux without systemd-tmpfiles it fails, never skips.
#
# Run with: bash tests/packaging/x11-tmpfiles.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CONF="$ROOT/packaging/linux/k2-x11.conf"
LINE='D /tmp/.X11-unix 1777 root root -'

fails=0
fail() { echo "FAIL: $*" >&2; fails=$((fails + 1)); }
ok() { echo "ok: $*"; }

# ── the file: exactly one entry ────────────────────────────────────────
entries="$(grep -v '^[[:space:]]*#' "$CONF" | grep -v '^[[:space:]]*$' || true)"
if [ "$entries" = "$LINE" ]; then
	ok "k2-x11.conf has the one line: $LINE"
else
	fail "k2-x11.conf entries are not exactly '$LINE': $entries"
fi
case "$entries" in *'!'*) fail "a '!' line counts only at boot: the daily clean would remove the folder again" ;; esac

# ── the installer carries the same bytes ───────────────────────────────
inline="$(awk "/<<'K2_X11_CONF'\$/{on=1; next} /^K2_X11_CONF\$/{on=0} on" "$ROOT/scripts/install-root-helper.sh")"
if [ "$inline" = "$(cat "$CONF")" ]; then
	ok "install-root-helper.sh's inline k2-x11.conf is the packaging file"
else
	fail "install-root-helper.sh's inline k2-x11.conf differs from packaging/linux/k2-x11.conf"
fi
grep -q 'X11_TMPFILES="/usr/lib/tmpfiles.d/k2-x11.conf"' "$ROOT/scripts/install-root-helper.sh" \
	|| fail "install-root-helper.sh doesn't write /usr/lib/tmpfiles.d/k2-x11.conf"
grep -q 'systemd-tmpfiles --create "\$X11_TMPFILES"' "$ROOT/scripts/install-root-helper.sh" \
	|| fail "install-root-helper.sh doesn't run systemd-tmpfiles --create on it"

# ── the .deb and the Arch package install it ───────────────────────────
grep -q 'packaging/linux/k2-x11.conf" "\$PKGROOT/usr/lib/tmpfiles.d/k2-x11.conf"' "$ROOT/scripts/package-daemon-deb.sh" \
	|| fail "the .deb doesn't install packaging/linux/k2-x11.conf to /usr/lib/tmpfiles.d"
grep -q 'systemd-tmpfiles --create /usr/lib/tmpfiles.d/k2-x11.conf' "$ROOT/scripts/package-daemon-deb.sh" \
	|| fail "the .deb's postinst doesn't run systemd-tmpfiles --create on it"
grep -q 'cat > "\$PKGROOT/DEBIAN/postinst"' "$ROOT/scripts/package-daemon-deb.sh" \
	|| fail "the .deb has no postinst"
grep -q 'packaging/linux/k2-x11.conf" \\' "$ROOT/packaging/arch/PKGBUILD" \
	&& grep -q '"${pkgdir}/usr/lib/tmpfiles.d/k2-x11.conf"' "$ROOT/packaging/arch/PKGBUILD" \
	|| fail "the Arch package doesn't install packaging/linux/k2-x11.conf to /usr/lib/tmpfiles.d"
[ "$fails" -eq 0 ] && ok "the .deb, the Arch package and the root helper installer ship it"

# ── the real systemd-tmpfiles (Linux) ──────────────────────────────────
if [ "$(uname -s)" != "Linux" ]; then
	echo "note: the systemd-tmpfiles part runs on Linux (CI runs it there)"
	[ "$fails" -eq 0 ] || exit 1
	exit 0
fi
command -v systemd-tmpfiles >/dev/null 2>&1 || { fail "systemd-tmpfiles is not installed on this Linux box"; exit 1; }

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-x11-tmpfiles.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

# A root with Ubuntu 24.04's shape: tmp.conf ages /tmp (2 s here, for
# the test, instead of 30 days), and systemd's x11.conf.
box() {
	local r="$1"
	mkdir -p "$r/usr/lib/tmpfiles.d" "$r/etc/tmpfiles.d" "$r/tmp/.X11-unix" "$r/tmp/other-old-folder"
	chmod 1777 "$r/tmp" "$r/tmp/.X11-unix"
	# `root` resolved inside the temp root, never through this box's NSS.
	printf 'root:x:0:0:root:/root:/bin/sh\n' >"$r/etc/passwd"
	printf 'root:x:0:\n' >"$r/etc/group"
	printf 'D /tmp 1777 root root 2s\n' >"$r/usr/lib/tmpfiles.d/tmp.conf"
	printf 'D! /tmp/.X11-unix 1777 root root 10d\n' >"$r/usr/lib/tmpfiles.d/x11.conf"
}

clean() {
	# Past the age, then the daily clean (systemd-tmpfiles-clean.service).
	sleep 4
	systemd-tmpfiles --root="$1" --clean >"$WORK/clean.log" 2>&1 || {
		cat "$WORK/clean.log" >&2
		fail "systemd-tmpfiles --clean exited non-zero"
	}
}

# 1. Without k2-x11.conf: the clean removes the empty, old folder.
A="$WORK/without"
box "$A"
clean "$A"
if [ -e "$A/tmp/.X11-unix" ]; then
	fail "the reproduction failed: /tmp/.X11-unix survived the clean without k2-x11.conf (is this systemd's behaviour still?)"
else
	ok "without k2-x11.conf the daily clean removes /tmp/.X11-unix (the fleet's bug)"
fi
[ ! -e "$A/tmp/other-old-folder" ] || fail "the clean didn't run (another old folder is still there)"

# 2. With k2-x11.conf: the folder and an old socket file in it stay.
B="$WORK/with"
box "$B"
cp "$CONF" "$B/usr/lib/tmpfiles.d/k2-x11.conf"
: >"$B/tmp/.X11-unix/X100"
touch -d '40 days ago' "$B/tmp/.X11-unix/X100" "$B/tmp/.X11-unix"
clean "$B"
if [ -d "$B/tmp/.X11-unix" ] && [ -e "$B/tmp/.X11-unix/X100" ]; then
	ok "with k2-x11.conf the daily clean keeps /tmp/.X11-unix and what is in it"
else
	fail "with k2-x11.conf the clean still removed /tmp/.X11-unix (or its contents)"
fi
[ ! -e "$B/tmp/other-old-folder" ] || fail "the clean didn't run (another old folder is still there)"

# 3. An administrator's /etc copy with the same name (K2 Web's hand fix,
# `d … -`) overrides ours and also keeps it.
C="$WORK/etc-copy"
box "$C"
cp "$CONF" "$C/usr/lib/tmpfiles.d/k2-x11.conf"
printf 'd /tmp/.X11-unix 1777 root root -\n' >"$C/etc/tmpfiles.d/k2-x11.conf"
clean "$C"
[ -d "$C/tmp/.X11-unix" ] && ok "an /etc/tmpfiles.d/k2-x11.conf override keeps it too" \
	|| fail "with K2 Web's /etc override the clean removed /tmp/.X11-unix"

[ "$fails" -eq 0 ] || { echo "$fails failure(s)" >&2; exit 1; }
echo "x11-tmpfiles: all passed"
