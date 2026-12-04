#!/usr/bin/env bash
# x11-tmpfiles.sh: /tmp/.X11-unix's tmpfiles entry (packaging/linux/k2-x11.conf)
# is one `x` line, and every installer ships those exact bytes:
#   - the k2-daemon .deb (scripts/package-daemon-deb.sh) installs it to
#     /usr/lib/tmpfiles.d;
#   - the Arch package (packaging/arch/PKGBUILD) installs it there;
#   - scripts/install-root-helper.sh carries the same bytes inline (it is
#     fetched alone) and writes them there.
# On Linux it then proves the line with the real systemd-tmpfiles in temp
# roots, as the runner (no root; `root` in each temp root's passwd is the
# runner, so tmpfiles' chowns are no-ops). Each root has Ubuntu 24.04's
# x11.conf (D! … 10d) and, where said, its tmp.conf age on /tmp (2 s here
# for 30 days), and /tmp/.X11-unix holds a bound UNIX socket (an X server's)
# aged 40 days:
#   1. --clean, no K2 file: the folder is removed (the fleet's bug, 12-03);
#   2. --clean, K2 file: the folder and the socket stay; other old folders go;
#   3. --remove at runtime, K2 file: the socket stays (with x11.conf alone;
#      a plain `D` line here would empty the folder). With Ubuntu's tmp.conf
#      (`D /tmp`) a runtime --remove empties /tmp whatever K2 ships on
#      systemd 255; the K2 file never removes anything stock keeps (3b);
#   4. boot (--create --remove --boot, as systemd-tmpfiles-setup): x11.conf
#      still decides (the folder kept, the stale socket emptied), exactly
#      as with no K2 file, and no "Duplicate line" note; a missing folder is
#      made 1777 (4b);
#   5. K2 Web's hand-made /etc/tmpfiles.d/k2-x11.conf (`d … -`) replaces ours
#      by name and also keeps the folder through the clean.
# Fails loudly: on Linux without systemd-tmpfiles or python3 it fails, never
# skips.
#
# Run with: bash tests/packaging/x11-tmpfiles.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
CONF="$ROOT/packaging/linux/k2-x11.conf"
LINE='x /tmp/.X11-unix'

fails=0
fail() { echo "FAIL: $*" >&2; fails=$((fails + 1)); }
ok() { echo "ok: $*"; }

# ── the file: exactly one `x` line ─────────────────────────────────────
entries="$(grep -v '^[[:space:]]*#' "$CONF" | grep -v '^[[:space:]]*$' || true)"
if [ "$entries" = "$LINE" ]; then
	ok "k2-x11.conf has the one line: $LINE"
else
	fail "k2-x11.conf entries are not exactly '$LINE': $entries"
fi
if printf '%s\n' "$entries" | grep -Eq '^[^xX#[:space:]][^[:space:]]*[[:space:]]+/tmp/\.X11-unix([[:space:]]|$)'; then
	fail "k2-x11.conf has a create/remove line for /tmp/.X11-unix: it would replace x11.conf's own line (first file wins) and empty the folder on any --remove"
fi

# ── the installer carries the same bytes ───────────────────────────────
inline="$(awk "/<<'K2_X11_CONF'\$/{on=1; next} /^K2_X11_CONF\$/{on=0} on" "$ROOT/scripts/install-root-helper.sh")"
if [ "$inline" = "$(cat "$CONF")" ]; then
	ok "install-root-helper.sh's inline k2-x11.conf is the packaging file"
else
	fail "install-root-helper.sh's inline k2-x11.conf differs from packaging/linux/k2-x11.conf"
fi
grep -q 'X11_TMPFILES="/usr/lib/tmpfiles.d/k2-x11.conf"' "$ROOT/scripts/install-root-helper.sh" \
	|| fail "install-root-helper.sh doesn't write /usr/lib/tmpfiles.d/k2-x11.conf"

# ── the .deb and the Arch package install it ───────────────────────────
grep -q 'packaging/linux/k2-x11.conf" "\$PKGROOT/usr/lib/tmpfiles.d/k2-x11.conf"' "$ROOT/scripts/package-daemon-deb.sh" \
	|| fail "the .deb doesn't install packaging/linux/k2-x11.conf to /usr/lib/tmpfiles.d"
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
command -v python3 >/dev/null 2>&1 || { fail "python3 (to bind a UNIX socket) is not installed on this Linux box"; exit 1; }
systemd-tmpfiles --version | head -1

WORK="$(mktemp -d "${TMPDIR:-/tmp}/k2-x11-tmpfiles.XXXXXX")"
trap 'rm -rf "$WORK"' EXIT

# box <k2: none|ours|D> <tmp.conf: 1|0>: a temp root; prints its path.
box() {
	local r; r="$(mktemp -d "$WORK/r.XXXXXX")"
	mkdir -p "$r/usr/lib/tmpfiles.d" "$r/etc/tmpfiles.d" "$r/tmp/.X11-unix" "$r/tmp/other-old-folder"
	chmod 1777 "$r/tmp" "$r/tmp/.X11-unix"
	printf 'root:x:%s:%s:root:/root:/bin/sh\n' "$(id -u)" "$(id -g)" >"$r/etc/passwd"
	printf 'root:x:%s:\n' "$(id -g)" >"$r/etc/group"
	[ "$2" = 1 ] && printf 'D /tmp 1777 root root 2s\n' >"$r/usr/lib/tmpfiles.d/tmp.conf"
	# Ubuntu 24.04's /usr/lib/tmpfiles.d/x11.conf (systemd 255), its lines.
	printf '%s\n' 'D! /tmp/.X11-unix 1777 root root 10d' 'D! /tmp/.ICE-unix 1777 root root 10d' \
		'D! /tmp/.XIM-unix 1777 root root 10d' 'D! /tmp/.font-unix 1777 root root 10d' \
		'r! /tmp/.X[0-9]*-lock' >"$r/usr/lib/tmpfiles.d/x11.conf"
	case "$1" in
		ours) cp "$CONF" "$r/usr/lib/tmpfiles.d/k2-x11.conf" ;;
		D) printf 'D /tmp/.X11-unix 1777 root root -\n' >"$r/usr/lib/tmpfiles.d/k2-x11.conf" ;;
		none) ;;
	esac
	# Bound by its short name from inside the folder (a job's temp path can
	# pass the 108-byte limit of a socket path).
	python3 -c 'import os,socket,sys; os.chdir(sys.argv[1]); socket.socket(socket.AF_UNIX).bind("X100")' "$r/tmp/.X11-unix" \
		&& [ -S "$r/tmp/.X11-unix/X100" ] || { echo "FATAL: couldn't bind a socket in $r/tmp/.X11-unix" >&2; exit 1; }
	touch -h -d '40 days ago' "$r/tmp/.X11-unix/X100" "$r/tmp/.X11-unix" "$r/tmp/other-old-folder"
	echo "$r"
}
run() { # run <root> <tmpfiles args…>: output kept in $WORK/out
	local r="$1"; shift
	systemd-tmpfiles --root="$r" "$@" >"$WORK/out" 2>&1 || true
}
dir() { [ -d "$1/tmp/.X11-unix" ] && echo y || echo n; }
sock() { [ -S "$1/tmp/.X11-unix/X100" ] && echo y || echo n; }

# 1. --clean, no K2 file: the folder is removed (the reproduction).
r="$(box none 1)"; sleep 3; run "$r" --clean
if [ "$(dir "$r")" = n ]; then ok "case 1 (--clean, no K2 file): the daily clean removes /tmp/.X11-unix (the fleet's bug)"
else fail "case 1 (--clean, no K2 file): the reproduction failed: /tmp/.X11-unix survived (is this systemd's behaviour still?)"; fi
[ ! -e "$r/tmp/other-old-folder" ] || fail "case 1: the clean didn't run (another old folder is still there)"

# 2. --clean, K2 file: the folder and its socket stay.
r="$(box ours 1)"; sleep 3; run "$r" --clean
if [ "$(dir "$r")$(sock "$r")" = yy ]; then ok "case 2 (--clean, K2 file): /tmp/.X11-unix and its socket stay"
else fail "case 2 (--clean, K2 file): the clean removed /tmp/.X11-unix or its socket (dir=$(dir "$r") socket=$(sock "$r"))"; fi
[ ! -e "$r/tmp/other-old-folder" ] || fail "case 2: the clean didn't run (another old folder is still there)"

# 3. --remove at runtime (no --boot), K2 file, x11.conf alone: the socket stays.
r="$(box ours 0)"; run "$r" --remove
if [ "$(dir "$r")$(sock "$r")" = yy ]; then ok "case 3 (--remove, K2 file): a live X socket stays"
else fail "case 3 (--remove, K2 file): --remove emptied /tmp/.X11-unix (dir=$(dir "$r") socket=$(sock "$r")): a create line in k2-x11.conf deletes live X sockets"; fi
# 3b. With Ubuntu's tmp.conf a runtime --remove empties /tmp whatever K2 ships.
r1="$(box none 1)"; run "$r1" --remove
r2="$(box ours 1)"; run "$r2" --remove
lost=""
if [ "$(dir "$r1")" = y ] && [ "$(dir "$r2")" = n ]; then lost="the folder"; fi
if [ "$(sock "$r1")" = y ] && [ "$(sock "$r2")" = n ]; then lost="$lost the socket"; fi
if [ -z "$lost" ]; then
	ok "case 3b (--remove with Ubuntu's tmp.conf): the K2 file removes nothing stock keeps (stock dir=$(dir "$r1") socket=$(sock "$r1"); with it dir=$(dir "$r2") socket=$(sock "$r2"))"
else fail "case 3b (--remove with Ubuntu's tmp.conf): with the K2 file --remove lost $lost, which stock keeps"; fi

# 4. Boot: x11.conf still decides, as with no K2 file, and no duplicate note.
boot_case() { # boot_case <k2>: prints "<dir><socket> <mode> <duplicate-note y/n>"
	local r; r="$(box "$1" 0)"
	chmod 0755 "$r/tmp/.X11-unix"
	run "$r" --create --remove --boot
	printf '%s%s %s %s\n' "$(dir "$r")" "$(sock "$r")" "$(stat -c %a "$r/tmp/.X11-unix" 2>/dev/null || echo -)" \
		"$(grep -qi 'duplicate line' "$WORK/out" && echo y || echo n)"
}
stock="$(boot_case none)"; ours="$(boot_case ours)"
case "$stock" in "yn "*" n") ;; *) fail "case 4 (boot): stock x11.conf didn't keep the folder and empty it ('$stock')" ;; esac
if [ "$ours" = "$stock" ]; then
	ok "case 4 (boot): x11.conf still decides: with the K2 file the same as stock ('$stock' = folder, socket, mode, duplicate note)"
else fail "case 4 (boot): stock gives '$stock', with the K2 file '$ours'"; fi
r="$(box ours 0)"; rm -rf "$r/tmp/.X11-unix"; run "$r" --create --boot
[ "$(dir "$r")" = y ] && [ "$(stat -c %a "$r/tmp/.X11-unix")" = 1777 ] \
	&& ok "case 4b (boot, folder missing): x11.conf makes it 1777" \
	|| fail "case 4b (boot, folder missing): x11.conf didn't make /tmp/.X11-unix 1777"

# 5. K2 Web's /etc copy with the same name (`d … -`) replaces ours and keeps it too.
r="$(box ours 1)"
printf 'd /tmp/.X11-unix 1777 root root -\n' >"$r/etc/tmpfiles.d/k2-x11.conf"
sleep 3; run "$r" --clean
[ "$(dir "$r")" = y ] && ok "case 5: an /etc/tmpfiles.d/k2-x11.conf override (K2 Web's) keeps it too" \
	|| fail "case 5: with K2 Web's /etc override the clean removed /tmp/.X11-unix"

[ "$fails" -eq 0 ] || { echo "$fails failure(s)" >&2; exit 1; }
echo "x11-tmpfiles: all passed"
