#!/usr/bin/env bash
# /tmp/.X11-unix for the virtual desktop (root helper protocol 25,
# `desktop x11-dir`; packaging/linux/k2-x11.conf): the bites. Each one
# breaks one guard, runs the tests that pin it, and expects them to FAIL;
# then the file is put back. Run on a Linux compute node from a clean
# checkout, as a normal user (never root):
#   bash scripts/test/desktop-x11-dir-bites.sh
# BITES=<word> runs only the bites whose name holds it (root, daemon, pkg).
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
TMP="$(mktemp -d "${TMPDIR:-/tmp}/x11-dir-bites.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# break <file> <old> <new>: replace exactly one occurrence (else stale).
break_line() {
    python3 - "$1" "$2" "$3" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
}

# bite <name> <file> <old> <new> <test filter regex> <package>
bite() {
    local name="$1" file="$2" old="$3" new="$4" filter="$5" pkg="$6"
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    cp "$file" "$TMP/bite.bak"
    if ! break_line "$file" "$old" "$new"; then
        echo "BITE $name: the line to break wasn't found once (stale bite)"; fail=$((fail + 1)); cp "$TMP/bite.bak" "$file"; return
    fi
    if cargo nextest run -p "$pkg" --lib --no-fail-fast -E "test(/$filter/)" >"$TMP/bite.log" 2>&1; then
        echo "BITE $name: NOT caught (the tests still pass)"; fail=$((fail + 1))
    elif grep -q "error\[E" "$TMP/bite.log"; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" "$TMP/bite.log" | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; grep -E "^\s+FAIL " "$TMP/bite.log" | sed 's/^/    /'; pass=$((pass + 1))
    fi
    cp "$TMP/bite.bak" "$file"
}

# shbite <name> <file> <old> <new> <script> [must-say]: the same for a shell
# test; with must-say, it is caught only if the failing run prints that.
shbite() {
    local name="$1" file="$2" old="$3" new="$4" script="$5" must="${6:-}"
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    cp "$file" "$TMP/bite.bak"
    if ! break_line "$file" "$old" "$new"; then
        echo "BITE $name: the line to break wasn't found once (stale bite)"; fail=$((fail + 1)); cp "$TMP/bite.bak" "$file"; return
    fi
    if bash "$script" >"$TMP/bite.log" 2>&1; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif [ -n "$must" ] && ! grep -qF -- "$must" "$TMP/bite.log"; then
        echo "BITE $name: NOT caught by '$must' (it failed elsewhere)"; grep -E "FAIL" "$TMP/bite.log" | head -3 | sed 's/^/    /'; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; grep -E "FAIL|fail" "$TMP/bite.log" | head -3 | sed 's/^/    /'; pass=$((pass + 1))
    fi
    cp "$TMP/bite.bak" "$file"
}

# ── the root helper (crates/k2-root-helper/src/desktop.rs) ─────────────
H=crates/k2-root-helper/src/desktop.rs
bite "root: a link at /tmp/.X11-unix is followed (stat, not lstat)" "$H" \
    "        if let Some(found) = tmp.lstat(name).map_err(|e| Fail::io_err(\"stat /tmp/.X11-unix\", e))? {" \
    "        if let Some(found) = std::fs::metadata(ctx.p(X11_SOCKET_DIR)).ok().map(|m| { use std::os::unix::fs::MetadataExt; let mut st: libc::stat = unsafe { std::mem::zeroed() }; st.st_mode = m.mode() as _; st.st_uid = m.uid(); st }) {" \
    "a_link_at_the_path_is_refused" k2-root-helper
bite "root: a link is taken as a folder" "$H" \
    "        Kind::Dir => {}
        Kind::Symlink =>" \
    "        Kind::Dir | Kind::Symlink => {}
        Kind::Missing =>" \
    "a_link_at_the_path_is_refused|the_checks_take_only_a_root_folder" k2-root-helper
bite "root: a file at the path is taken" "$H" \
    "        _ => return Err(Fail::state(\"refused: /tmp/.X11-unix is not a folder (left alone)\"))," \
    "        _ => {}" \
    "a_file_or_a_root_folder_with_another_mode|the_checks_take_only_a_root_folder" k2-root-helper
bite "root: another account's folder is taken" "$H" \
    "    if uid != root_uid {
        return Err(Fail::state(format!(\"refused: /tmp/.X11-unix belongs to uid {uid}, not root (left alone)\")));" \
    "    if false {
        return Err(Fail::state(format!(\"refused: /tmp/.X11-unix belongs to uid {uid}, not root (left alone)\")));" \
    "the_checks_take_only_a_root_folder" k2-root-helper
bite "root: a root folder with another mode is taken" "$H" \
    "    if m != X11_SOCKET_DIR_MODE {" "    if false && m != X11_SOCKET_DIR_MODE {" \
    "a_file_or_a_root_folder_with_another_mode|the_checks_take_only_a_root_folder" k2-root-helper
bite "root: /tmp not root's is used" "$H" \
    "        return Err(Fail::state(\"refused: /tmp is not root-owned (nothing changed)\"));" "" \
    "tmp_must_be_roots_and_sticky|the_checks_take_only_a_root_folder" k2-root-helper
bite "root: /tmp without the sticky bit is used" "$H" \
    "    if mode & 0o1000 == 0 {" "    if false {" \
    "tmp_must_be_roots_and_sticky|the_checks_take_only_a_root_folder" k2-root-helper
bite "root: the new folder is left 0700 (no chmod 1777)" "$H" \
    "    d.fchmod(X11_SOCKET_DIR_MODE).map_err(|e| Fail::io_err(\"chmod /tmp/.X11-unix\", e))?;" "" \
    "a_missing_folder_is_made_roots_1777" k2-root-helper
bite "root: a folder already right is refused (not 'present')" "$H" \
    "            return Ok(json!({ \"result\": \"present\" }));" "            return Err(Fail::state(\"refused: there\"));" \
    "a_folder_an_administrator_made_is_already_done|a_missing_folder_is_made_roots_1777" k2-root-helper
bite "root: anyone may call it (not daemon class)" crates/k2-root-proto/src/verbs.rs \
    "            Verb::DesktopX11Dir => Daemon," "            Verb::DesktopX11Dir => Open," \
    "x11_dir::it_is_the_daemons_call" k2-root-helper
bite "root: it takes a path from argv" crates/k2-root-proto/src/verbs.rs \
    "            [\"desktop\", \"x11-dir\"] => Verb::DesktopX11Dir," "            [\"desktop\", \"x11-dir\", ..] => Verb::DesktopX11Dir," \
    "x11_dir::it_is_the_daemons_call" k2-root-helper
bite "root: helper version without namespaces.x11dir" crates/k2-root-helper/src/core.rs \
    "\"agentttys\": true, \"x11dir\": true, " "\"agentttys\": true, " \
    "x11_dir::it_is_the_daemons_call" k2-root-helper
bite "root: the helper still answers 24" crates/k2-root-proto/src/version.rs \
    "pub const PROTOCOL: u32 = 25;" "pub const PROTOCOL: u32 = 24;" \
    "x11_dir::it_is_the_daemons_call|helper_version_says_it_speaks_the_desktop_namespace" k2-root-helper
bite "root: the audit line doesn't say what it did" crates/k2-root-helper/src/lib.rs \
    "            line[\"x11Dir\"] = r.clone();" "" \
    "a_missing_folder_is_made_roots_1777" k2-root-helper

# ── the daemon (crates/k2-daemon/src/desktop/virtual_desktop.rs) ───────
D=crates/k2-daemon/src/desktop/virtual_desktop.rs
bite "daemon: a missing folder is refused without asking the helper (0.46.20)" "$D" \
    "        match self.host.make_x11_socket_dir() {" "        match Err::<(), X11DirHelp>(X11DirHelp::NoHelper(String::new())) {" \
    "a_missing_x11_folder_is_made_by_the_root_helper" k2-daemon
bite "daemon: the helper is asked even when the folder is right" "$D" \
    "        let Err(why) = self.host.x11_socket_dir() else {
            return Ok(());
        };" \
    "        let why = self.host.x11_socket_dir().err().unwrap_or_default();" \
    "a_folder_already_right_never_asks_the_root_helper" k2-daemon
bite "daemon: the helper's yes is taken on trust" "$D" \
    "            Ok(()) => self.host.x11_socket_dir().map_err(" "            Ok(()) => Ok::<(), String>(()).map_err(" \
    "a_helper_yes_that_changes_nothing" k2-daemon
bite "daemon: a link at /tmp/.X11-unix is followed" "$D" \
    "    let m = std::fs::symlink_metadata(p).map_err(" "    let m = std::fs::metadata(p).map_err(" \
    "a_link_at_the_x11_folder_is_never_taken" k2-daemon
bite "daemon: another account's folder is taken" "$D" \
    "    if uid != 0 && uid != me {" "    if false && uid != me {" \
    "the_x11_folder_must_be_roots_or_this_accounts" k2-daemon
bite "daemon: the number alone opens the door (no x11dir flag)" "$D" \
    "    if st.usable(k2_root_proto::version::X11_DIR_MIN_PROTOCOL) && flag {" "    if st.usable(k2_root_proto::version::X11_DIR_MIN_PROTOCOL) {" \
    "the_x11_folder_is_asked_for_only_from_a_25_helper" k2-daemon
bite "daemon: a 24 helper is asked" "$D" \
    "    if st.usable(k2_root_proto::version::X11_DIR_MIN_PROTOCOL) && flag {" "    if st.usable(24) && flag {" \
    "the_x11_folder_is_asked_for_only_from_a_25_helper" k2-daemon

# ── packaging (packaging/linux/k2-x11.conf and its installers) ─────────
shbite "pkg: the old D line (empties live X sockets on --remove)" packaging/linux/k2-x11.conf \
    "x /tmp/.X11-unix" "D /tmp/.X11-unix 1777 root root -" tests/packaging/x11-tmpfiles.sh "FAIL: case 3 (--remove, K2 file)"
shbite "pkg: no exclusion line (the clean removes the folder)" packaging/linux/k2-x11.conf \
    "x /tmp/.X11-unix" "# x /tmp/.X11-unix" tests/packaging/x11-tmpfiles.sh "FAIL: case 2 (--clean, K2 file)"
shbite "pkg: the .deb doesn't ship it" scripts/package-daemon-deb.sh \
    "install -D -m 0644 \"\$PROJECT_DIR/packaging/linux/k2-x11.conf\" \"\$PKGROOT/usr/lib/tmpfiles.d/k2-x11.conf\"" "" tests/packaging/x11-tmpfiles.sh
shbite "pkg: the Arch package doesn't ship it" packaging/arch/PKGBUILD \
    "        \"\${pkgdir}/usr/lib/tmpfiles.d/k2-x11.conf\"" "        \"\${pkgdir}/usr/lib/k2/k2-x11.conf\"" tests/packaging/x11-tmpfiles.sh
shbite "pkg: the installer's copy drifts" scripts/install-root-helper.sh \
    "x /tmp/.X11-unix
K2_X11_CONF" "D /tmp/.X11-unix 1777 root root -
K2_X11_CONF" tests/packaging/x11-tmpfiles.sh "differs from packaging/linux/k2-x11.conf"
shbite "pkg: the installer doesn't write it" scripts/install-root-helper.sh \
    "	mv -f \"\$STAGE\" \"\$X11_TMPFILES_DEST\"" "	rm -f \"\$STAGE\"" tests/cli/install_root_helper.sh

echo
echo "bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
