#!/usr/bin/env bash
# K5 on a server keeps K2's home (Rosson's go, 12-06): the bites. Each one
# takes away one rule, runs the tests that pin it, and expects them to
# FAIL; then the file is put back from its copy and checked by hash. Run on
# a Linux compute node from a clean checkout of the branch, brand k5:
#   K2_BRAND_DIR=$PWD/brand/k5 bash scripts/test/k5-server-home-bites.sh
#   (BITES='<words>|<words>': only the bites whose names hold one of them)
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
bak="$(mktemp)"; log="$(mktemp)"

# bite <name> <file> <old> <new> <crate> <cargo test args...>
bite() {
    local name="$1" file="$2" old="$3" new="$4" crate="$5"; shift 5
    local want=0 pat sum
    IFS='|' read -ra pats <<< "${BITES:-}"
    [ "${#pats[@]}" -eq 0 ] && want=1
    for pat in "${pats[@]}"; do case "$name" in *"$pat"*) want=1 ;; esac; done
    [ "$want" = 1 ] || return
    cp "$file" "$bak"
    sum="$(sha256sum "$file" | cut -d' ' -f1)"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found once (stale bite)"; fail=$((fail + 1)); cp "$bak" "$file"; return
    fi
    if cargo test -p "$crate" "$@" >"$log" 2>&1; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif grep -q "error\[E" "$log"; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" "$log" | head -20; fail=$((fail + 1))
    elif ! grep -q "test result: FAILED" "$log"; then
        echo "BITE $name: no test failed (filter?)"; tail -15 "$log"; fail=$((fail + 1))
    else
        echo "BITE $name: caught ($(grep -c ' FAILED$' "$log") failing)"; pass=$((pass + 1))
    fi
    cp "$bak" "$file"
    if [ "$(sha256sum "$file" | cut -d' ' -f1)" != "$sum" ]; then
        echo "BITE $name: $file did NOT come back to its hash"; fail=$((fail + 1))
    fi
}

D=crates/k2-daemon/src/daemon_main.rs
S=crates/k2-client/src/k5_bridge/server_home.rs
C=crates/k2-client/src/k5_bridge/home_choice.rs
IT="--test k5_server_keeps_home_integration"

# The server check taken out of the boot: a server holds again (exit 77).
bite "server: the boot never asks whether it is a server" "$D" \
    "== k2_core::k5_bridge::home_choice::HomeChoice::Undecided && !server_keeps_home(&home) {" \
    "== k2_core::k5_bridge::home_choice::HomeChoice::Undecided {" \
    k2-daemon $IT -- a_server_boots_on_k2s_home_in_place
# A desktop taking the server path: the rule says server whatever holds.
bite "desktop: an app, a display or a display manager is a server" "$S" \
    "        self.linux && self.desktop_app.is_none() && self.display.is_none() && (self.system_unit.is_some() || self.display_manager.is_none())" \
    "        self.linux" \
    k2-daemon $IT -- a_desktop_still_holds
bite "desktop: the rule's unit tests" "$S" \
    "        self.linux && self.desktop_app.is_none() && self.display.is_none() && (self.system_unit.is_some() || self.display_manager.is_none())" \
    "        self.linux && self.display.is_none()" \
    k2-client --lib -- server_home::
# The decision not read back: a restart (and the first boot) holds again.
bite "restart: the kept decision isn't read" "$C" \
    "    if keep_recorded(user_home) {
        return HomeChoice::Kept;
    }" "" \
    k2-daemon $IT -- a_server_boots_on_k2s_home_in_place
# A kept home reaches the move: the gate reads the user record's home, not
# this daemon's, so the move would run on the kept ~/.k2.
bite "move: a kept home goes on to the move gate" "$D" \
    "    if kept_home_here() {" "    if false && kept_home_here() {" \
    k2-daemon $IT -- a_server_boots_on_k2s_home_in_place
# The shell's copy of the rule forgets the kept home (brand k5's stand-in,
# in cli/src/prelude.sh: the tests build brand k5's copy from cli/src with
# scripts/build-cli.sh --brand).
bite "shell: the stand-in forgets the kept home" "cli/src/prelude.sh" \
    'elif _k5_fresh "$u"; then K2_HOME="$k5"; elif _k5_kept "$u"; then K2_HOME="$k2"; else' \
    'elif _k5_fresh "$u"; then K2_HOME="$k5"; else' \
    k5-cli --test shell_home_parity -- the_script_rule_is_the_binary_s a_servers_kept_home_is_k2_from_both_sides

rm -f "$bak" "$log"
echo "bites: $pass caught, $fail not"
[ "$fail" = 0 ]
