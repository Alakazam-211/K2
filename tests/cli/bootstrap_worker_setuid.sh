#!/usr/bin/env bash
# Hermetic test for step 6 of scripts/bootstrap-k2-dedicated.sh: placing the
# setuid-root k2-vmm-worker next to the daemon, in the daemon user's own
# (writable) bin dir. Root must never chown or setuid a file that is already
# there; it extracts the verified artifact into a root-only staging dir on the
# same filesystem, sets the bits there and renames into place.
#
# The worker is root:<the daemon user's group> 4750, so the step refuses a
# group that isn't the daemon user's alone.
#
# The step is cut out of the script and run alone with PATH shims (stat,
# find, chown, chmod, zstd, mv, id, getent) against a temp tree. No root, no
# network. It also runs step 0's link protection check with a cat shim for
# /proc/sys/fs. The chmod shim logs the mode the step asks for and applies it
# without the setuid bit, so the test also runs where setting one is refused
# (a compute job's sandbox); the logged mode is what is checked.
# Run with: bash tests/cli/bootstrap_worker_setuid.sh
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
BOOT="$ROOT/scripts/bootstrap-k2-dedicated.sh"
[ -f "$BOOT" ] || { echo "FAIL: missing $BOOT" >&2; exit 1; }

pass=0
fail() { echo "FAIL: $*" >&2; exit 1; }
ok() { echo "  ok $*"; pass=$((pass + 1)); }

echo "== static shape =="
bash -n "$BOOT" || fail "bash -n"
BLOCK="$(sed -n '/^# ── 6\. k2-vmm-worker/,/^# ── 7\./p' "$BOOT")"
[ -n "$BLOCK" ] || fail "step 6 block not found"
CODE="$(printf '%s\n' "$BLOCK" | grep -Ev '^[[:space:]]*#')"
CODE_ALL="$(grep -Ev '^[[:space:]]*#' "$BOOT")"
if <<<"$(<<<"$CODE" grep -E '^[[:space:]]*(chown|chmod)')" grep -q 'WORKER_DST'; then
	fail "step 6 chowns/chmods the file already in the daemon user's dir"
fi
ok "never chown/chmod the in-place worker"
if <<<"$CODE" grep -q 'WORKER_STAMP'; then
	fail "step 6 still trusts a stamp in the daemon user's dir"
fi
ok "no stamp shortcut"
if grep -Ev '^[[:space:]]*#' "$BOOT" | grep -q '/tmp/k2-provision'; then
	fail "bootstrap runs the provisioner from a fixed /tmp name"
fi
ok "no fixed /tmp provisioner path"
if <<<"$CODE" grep -q '4755'; then
	fail "step 6 still makes the worker runnable by everyone (4755)"
fi
<<<"$CODE" grep -q 'chmod 4750 ' || fail "step 6 must set 4750"
ok "the worker is 4750, never 4755"

WORK="$(mktemp -d -t k2-bootstrap-worker-XXXXXX)"
trap 'rm -rf "$WORK"' EXIT
SHIMS="$WORK/shims"
mkdir -p "$SHIMS"
REAL_STAT="$(command -v stat)"
REAL_MV="$(command -v mv)"
REAL_CHMOD="$(command -v chmod)"
mode_of() { "$REAL_STAT" -c '%a' "$1" 2>/dev/null || "$REAL_STAT" -f '%Mp%Lp' "$1"; }

cat >"$SHIMS/stat" <<SH
#!/bin/sh
# GNU stat -c '%u' / '%d' <path>. Owner of the staging parent from
# SHIM_PARENT_UID (default 0 = root); device 2 for SHIM_OTHER_DEV, else 1;
# '%u %a' of SHIM_SETUID_PATH is a root setuid file.
if [ "\$1" = "-c" ]; then
	case "\$2" in
		%u) echo "\${SHIM_PARENT_UID:-0}"; exit 0 ;;
		%d) if [ "\$3" = "\${SHIM_OTHER_DEV:-}" ]; then echo 2; else echo 1; fi; exit 0 ;;
		"%u %a") if [ -n "\${SHIM_SETUID_PATH:-}" ] && [ "\$4" = "\${SHIM_SETUID_PATH:-}" ]; then echo "0 4755"; exit 0; fi ;;
	esac
fi
exec "$REAL_STAT" "\$@"
SH
cat >"$SHIMS/find" <<'SH'
#!/bin/sh
# find <dir> -maxdepth 0 -perm /022 -> prints <dir> when SHIM_GROUP_WRITABLE=1.
[ "${SHIM_GROUP_WRITABLE:-0}" = "1" ] && echo "$1"
exit 0
SH
cat >"$SHIMS/chown" <<SH
#!/bin/sh
echo "\$*" >>"$WORK/chown.log"
SH
cat >"$SHIMS/chmod" <<SH
#!/bin/sh
# chmod <4-digit mode> <path>: log it, apply the low three digits.
case "\$1" in
	[0-7][0-7][0-7][0-7]) echo "\$1 \$2" >>"$WORK/chmod.log"; exec "$REAL_CHMOD" "\$(printf '%s' "\$1" | cut -c2-)" "\$2" ;;
esac
exec "$REAL_CHMOD" "\$@"
SH
cat >"$SHIMS/zstd" <<'SH'
#!/bin/sh
# zstd -dcq <file>: the test artifact is a plain tar.
for a in "$@"; do f="$a"; done
cat "$f"
SH
cat >"$SHIMS/mv" <<SH
#!/bin/sh
# GNU mv -fT src dst (BSD mv has no -T): refuse a directory destination.
if [ "\$1" = "-fT" ]; then
	[ -d "\$3" ] && [ ! -L "\$3" ] && { echo "mv: cannot overwrite directory '\$3'" >&2; exit 1; }
	exec "$REAL_MV" -f "\$2" "\$3"
fi
exec "$REAL_MV" "\$@"
SH
cat >"$SHIMS/id" <<'SH'
#!/bin/sh
# id -gn <user>: the user's primary group.
[ "$1" = "-gn" ] && { echo "${SHIM_GROUP:-k2}"; exit 0; }
exit 1
SH
cat >"$SHIMS/getent" <<'SH'
#!/bin/sh
# getent group <g> / getent passwd, from SHIM_GROUP_LINE / SHIM_PASSWD.
case "$1" in
	group) printf '%s\n' "${SHIM_GROUP_LINE:-k2:x:1001:}" ;;
	passwd) printf '%b' "${SHIM_PASSWD:-root:x:0:0::/root:/bin/sh\nk2:x:1001:1001::/home/k2:/bin/sh\n}" ;;
	*) exit 2 ;;
esac
SH
chmod +x "$SHIMS"/*

# Verified artifact (sha checks are fetch_asset's job, stubbed here).
ART="$WORK/art"
mkdir -p "$ART/src"
printf '\177ELF-genuine-k2-vmm-worker' >"$ART/src/k2-vmm-worker"
(cd "$ART/src" && tar -cf "$ART/k2-vmm-worker-v1-amd64.tar.zst" k2-vmm-worker)

STEP="$WORK/step.sh"
{
	echo 'set -euo pipefail'
	echo 'log() { printf "[dedicated] %s\n" "$*"; }'
	echo 'die() { printf "[dedicated] ERROR: %s\n" "$*" >&2; exit 1; }'
	echo 'fetch_asset() { echo "$1" >>"$WORK/fetch.log"; }'
	printf '%s\n' "$BLOCK"
	echo 'echo "PLACED=$WORKER_DST"'
} >"$STEP"

new_box() {
	# new_box <name>: a fresh home tree with the daemon's bin dir.
	BOX="$WORK/$1"
	K2_HOME_T="$BOX/home/k2"
	BIN="$K2_HOME_T/.local/bin"
	mkdir -p "$BIN"
}

run_step() {
	set +e
	out="$(PATH="$SHIMS:$PATH" WORK="$WORK" K2_HOME="$K2_HOME_T" BIN_DIR="$BIN" K2_RUN_USER=k2 K2_OLD_WORKER_COPIES="${SHIM_OLD_COPIES:-}" \
		DL="$ART" WORKER_TAR="k2-vmm-worker-v1-amd64.tar.zst" bash "$STEP" 2>&1)"
	rc=$?
	set -e
}

echo "== a planted file + matching stamp is replaced, never chowned in place =="
new_box box1
printf 'attacker-binary' >"$BIN/k2-vmm-worker"
printf 'whatever' >"$BIN/.k2-vmm-worker.sha"
rm -f "$WORK/chown.log" "$WORK/chmod.log"
run_step
[ "$rc" -eq 0 ] || fail "step exit $rc: $out"
cmp -s "$ART/src/k2-vmm-worker" "$BIN/k2-vmm-worker" || fail "worker bytes are not the artifact's"
ok "worker is the verified artifact, not the planted file"
grep -q "^4750 $BOX/home/.k2-vmm-worker\..*/k2-vmm-worker\$" "$WORK/chmod.log" || fail "chmod 4750 on the staged worker never ran: $(cat "$WORK/chmod.log")"
if grep -q '^4755 ' "$WORK/chmod.log"; then fail "the worker was made 4755: $(cat "$WORK/chmod.log")"; fi
[ "$(mode_of "$BIN/k2-vmm-worker")" = "750" ] || fail "mode $(mode_of "$BIN/k2-vmm-worker")"
ok "worker mode 4750 (asked for on the staged file; 750 applied by the shim)"
grep -q 'root:k2 ' "$WORK/chown.log" || fail "chown root:k2 never ran: $(cat "$WORK/chown.log")"
if grep -q "$BIN/k2-vmm-worker" "$WORK/chown.log"; then fail "chowned the in-place path: $(cat "$WORK/chown.log")"; fi
grep -q "$BOX/home/.k2-vmm-worker." "$WORK/chown.log" || fail "chown must target the staging dir: $(cat "$WORK/chown.log")"
ok "root:k2 is set in the root-only staging dir, not in the daemon user's dir"
[ ! -e "$BIN/.k2-vmm-worker.sha" ] || fail "stamp left behind"
[ -z "$(ls -A "$BOX/home" | grep -v '^k2$' || true)" ] || fail "staging dir left behind: $(ls -A "$BOX/home")"
ok "stamp removed, no staging dir left"

echo "== unsafe staging or placement: refuse before touching anything =="
new_box box2
printf 'attacker-binary' >"$BIN/k2-vmm-worker"
SHIM_PARENT_UID=1000 run_step
[ "$rc" -ne 0 ] || fail "non-root staging parent must fail: $out"
<<<"$out" grep -q 'must be root-owned' || fail "message: $out"
SHIM_GROUP_WRITABLE=1 run_step
[ "$rc" -ne 0 ] || fail "group-writable staging parent must fail: $out"
<<<"$out" grep -q 'must be root-owned' || fail "message: $out"
SHIM_OTHER_DEV="$BIN" run_step
[ "$rc" -ne 0 ] || fail "cross-filesystem must fail: $out"
<<<"$out" grep -q 'same filesystem' || fail "message: $out"
[ "$(cat "$BIN/k2-vmm-worker")" = "attacker-binary" ] || fail "refusals must not touch the bin dir"
ok "non-root, writable or cross-filesystem staging is refused"

new_box box3
mkdir -p "$BOX/elsewhere"
rm -rf "$BIN"
ln -s "$BOX/elsewhere" "$BIN"
run_step
[ "$rc" -ne 0 ] || fail "symlinked bin dir must fail: $out"
<<<"$out" grep -q 'missing or a symlink' || fail "message: $out"
[ -z "$(ls -A "$BOX/elsewhere")" ] || fail "nothing may land through the symlink"
ok "a symlinked bin dir is refused"

new_box box4
mkdir -p "$BIN/k2-vmm-worker"
run_step
[ "$rc" -ne 0 ] || fail "directory at the worker path must fail: $out"
[ -z "$(ls -A "$BIN/k2-vmm-worker")" ] || fail "worker moved into the planted directory"
ok "a directory planted at the worker path is not followed"

echo "== the daemon's group must be the daemon user's alone =="
new_box box5
printf 'old-binary' >"$BIN/k2-vmm-worker"
SHIM_GROUP_LINE="k2:x:1001:k2" run_step
[ "$rc" -eq 0 ] || fail "the daemon user listed in its own group is fine: $out"
ok "the daemon user itself in the member list is accepted"
printf 'old-binary' >"$BIN/k2-vmm-worker"
SHIM_GROUP_LINE="k2:x:1001:k2,zoe" run_step
[ "$rc" -ne 0 ] || fail "another member must be refused: $out"
<<<"$out" grep -q "not k2's alone (also: zoe)" || fail "message: $out"
[ "$(cat "$BIN/k2-vmm-worker")" = "old-binary" ] || fail "a refusal must not touch the bin dir"
ok "another member of the group is refused, naming them"
SHIM_PASSWD='k2:x:1001:1001::/home/k2:/bin/sh\nacme:x:1002:1001::/home/acme:/bin/sh\n' run_step
[ "$rc" -ne 0 ] || fail "another user with the group as primary must be refused: $out"
<<<"$out" grep -q "not k2's alone (also: acme)" || fail "message: $out"
ok "another user whose primary group it is, is refused"
SHIM_GROUP=root SHIM_GROUP_LINE="root:x:0:" run_step
[ "$rc" -ne 0 ] || fail "gid 0 must be refused: $out"
<<<"$out" grep -q "must exist and not be gid 0" || fail "message: $out"
ok "a gid 0 group is refused"

echo "== another copy of the setuid worker is refused, never touched =="
new_box box6
printf 'old-setuid-worker' >"$BIN/k2-vmm-worker"
mkdir -p "$BOX/stash"
ln "$BIN/k2-vmm-worker" "$BOX/stash/kept"
run_step
[ "$rc" -ne 0 ] || fail "a worker with 2 links must be refused: $out"
<<<"$out" grep -q "k2-vmm-worker has 2 links: another copy of the setuid worker is left" || fail "message: $out"
[ "$(cat "$BIN/k2-vmm-worker")" = "old-setuid-worker" ] || fail "a refusal must not touch the bin dir"
ok "a worker with more than one link is refused"
rm -f "$BOX/stash/kept"
mkdir -p "$BOX/old"
printf 'old' >"$BOX/old/k2-vmm-worker"
SHIM_OLD_COPIES="$BOX/old/k2-vmm-worker" SHIM_SETUID_PATH="$BOX/old/k2-vmm-worker" run_step
[ "$rc" -ne 0 ] || fail "a setuid copy at an old place must be refused: $out"
<<<"$out" grep -q "a setuid copy of the worker is at $BOX/old/k2-vmm-worker" || fail "message: $out"
ok "a setuid copy at a known old place is refused"
SHIM_OLD_COPIES="$BOX/old/k2-vmm-worker $BOX/old/missing" run_step
[ "$rc" -eq 0 ] || fail "a plain old copy or a missing one is fine: $out"
ok "a plain or missing old copy is not refused"

echo "== the shared checks: kernel and root-closed folders =="
HELPERS="$(sed -n '/^# ── shared checks/,/^# ── end of the shared checks/p' "$BOOT")"
[ -n "$HELPERS" ] || fail "the shared checks block is missing"
eval "$HELPERS"
for v in 6.5.0 6.5.0-1-generic 6.8.0-149-generic 6.10 7.0.1; do
	kernel_at_least 6 5 "$v" || fail "kernel $v must pass"
done
for v in 6.4.16 6.1.0-18-amd64 5.15.0-91-generic 4.19 x "" 6; do
	if kernel_at_least 6 5 "$v"; then fail "kernel '$v' must be refused"; fi
done
ok "kernel_at_least: 6.5 and later pass, older or odd releases are refused"
<<<"$CODE_ALL" grep -q 'kernel_at_least 6 5 "$(uname -r)"' || fail "step 0 must check the kernel"
ok "step 0 checks the kernel"
link_protections_on 1 1 || fail "hardlinks=1 symlinks=1 must pass"
for v in "0 1" "1 0" "0 0" "2 1" "1 2" "unreadable 1" "1 unreadable"; do
	if link_protections_on "${v%% *}" "${v#* }"; then fail "link protections '$v' must be refused"; fi
done
if link_protections_on "" 1; then fail "an empty hardlinks value must be refused"; fi
if link_protections_on 1 ""; then fail "an empty symlinks value must be refused"; fi
ok "link_protections_on: only both 1 passes"

echo "== step 0: the kernel's link protections =="
# The step 0 lines are cut out and run with a cat shim that answers for
# /proc/sys/fs/protected_hardlinks and protected_symlinks from SHIM_HARDLINKS
# and SHIM_SYMLINKS (unset = unreadable), so the box's own values never matter.
LINKS_STEP="$(sed -n "/^log \"checking the kernel's link protections/,/^	|| die \"dedicated sandbox boxes need fs.protected_hardlinks/p" "$BOOT")"
[ "$(printf '%s\n' "$LINKS_STEP" | wc -l)" -eq 5 ] || fail "the step 0 link protection lines are not where the test expects: $LINKS_STEP"
<<<"$LINKS_STEP" grep -q 'cat /proc/sys/fs/protected_hardlinks' || fail "step 0 must read /proc/sys/fs/protected_hardlinks"
<<<"$LINKS_STEP" grep -q 'cat /proc/sys/fs/protected_symlinks' || fail "step 0 must read /proc/sys/fs/protected_symlinks"
LSHIMS="$WORK/link-shims"
mkdir -p "$LSHIMS"
REAL_CAT="$(command -v cat)"
cat >"$LSHIMS/cat" <<SH
#!/bin/sh
case "\$1" in
	/proc/sys/fs/protected_hardlinks) [ -n "\${SHIM_HARDLINKS+x}" ] || exit 1; echo "\$SHIM_HARDLINKS"; exit 0 ;;
	/proc/sys/fs/protected_symlinks) [ -n "\${SHIM_SYMLINKS+x}" ] || exit 1; echo "\$SHIM_SYMLINKS"; exit 0 ;;
esac
exec "$REAL_CAT" "\$@"
SH
chmod +x "$LSHIMS/cat"
LINKS_SH="$WORK/links.sh"
{
	echo 'set -euo pipefail'
	echo 'log() { printf "[dedicated] %s\n" "$*"; }'
	echo 'die() { printf "[dedicated] ERROR: %s\n" "$*" >&2; exit 1; }'
	printf '%s\n' "$HELPERS"
	printf '%s\n' "$LINKS_STEP"
	echo 'echo "LINKS-OK"'
} >"$LINKS_SH"
run_links() {
	set +e
	out="$(PATH="$LSHIMS:$PATH" bash "$LINKS_SH" 2>&1)"
	rc=$?
	set -e
}
SHIM_HARDLINKS=1 SHIM_SYMLINKS=1 run_links
[ "$rc" -eq 0 ] || fail "hardlinks=1 symlinks=1 must pass step 0: $out"
<<<"$out" grep -q '^LINKS-OK$' || fail "step 0 did not run to its end: $out"
ok "both protections 1: step 0 goes on"
SHIM_HARDLINKS=0 SHIM_SYMLINKS=1 run_links
[ "$rc" -ne 0 ] || fail "hardlinks=0 must stop step 0: $out"
<<<"$out" grep -q 'this box: 0 and 1' || fail "message must give the values: $out"
<<<"$out" grep -q '/etc/sysctl.d/' || fail "message must say how to set them: $out"
if <<<"$out" grep -q '^LINKS-OK$'; then fail "step 0 went on after the stop: $out"; fi
ok "fs.protected_hardlinks=0 stops it, saying how to set it"
SHIM_HARDLINKS=1 SHIM_SYMLINKS=0 run_links
[ "$rc" -ne 0 ] || fail "symlinks=0 must stop step 0: $out"
<<<"$out" grep -q 'this box: 1 and 0' || fail "message must give the values: $out"
if <<<"$out" grep -q '^LINKS-OK$'; then fail "step 0 went on after the stop: $out"; fi
ok "fs.protected_symlinks=0 stops it"
SHIM_SYMLINKS=1 run_links
[ "$rc" -ne 0 ] || fail "an unreadable fs.protected_hardlinks must stop step 0: $out"
<<<"$out" grep -q 'this box: unreadable and 1' || fail "message: $out"
ok "an unreadable value stops it"
root_closed_path /usr || fail "/usr is root's and closed on every Linux node"
if root_closed_path "$WORK"; then fail "a folder of the test's own must be refused"; fi
if root_closed_path relative/path; then fail "a relative path must be refused"; fi
ok "root_closed_path: root's closed folders pass, others are refused"
mkdir -p "$WORK/krun"
printf 'x' >"$WORK/krun/libkrun.so.1"
printf 'x' >"$WORK/krun/libkrunfw.so.5"
if libkrun_entries_closed "$WORK/krun"; then fail "libkrun files not owned by root must be refused"; fi
ok "libkrun_entries_closed: files not root's are refused"
<<<"$CODE_ALL" grep -q 'root_closed_path "$LIB_DIR"' || fail "step 4 must check the libkrun folder"
<<<"$CODE_ALL" grep -q 'libkrun_entries_closed "$LIB_DIR"' || fail "step 4 must check the libkrun files"
ok "step 4 checks the libkrun folder and files"

echo ""
echo "PASS: bootstrap worker setuid ($pass checks)"
