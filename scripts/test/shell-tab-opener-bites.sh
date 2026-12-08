#!/usr/bin/env bash
# 0.47.2 a K2 shell tab acts with its opener's role: the bites. Each one
# puts back one of the old answers, runs the test that pins it, and expects
# it to FAIL; then the file is put back. Run on a compute node from a clean
# checkout of the branch:
#   bash scripts/test/shell-tab-opener-bites.sh
# BITES=<word> runs only the bites whose name holds it; BITE_DRY=1 only
# checks that each change applies (no build).
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0

# bite <name> <file> <old> <new> <nextest filter>
bite() {
    local name="$1" file="$2" old="$3" new="$4" filter="$5"
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
    cp "$file" "/tmp/bite.bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if s.count(old) != 1:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to change wasn't found once (stale bite)"; fail=$((fail + 1)); cp /tmp/bite.bak "$file"; return
    fi
    if [ -n "${BITE_DRY:-}" ]; then
        echo "BITE $name: applies"; pass=$((pass + 1)); cp /tmp/bite.bak "$file"; return
    fi
    if cargo nextest --version >/dev/null 2>&1; then
        cargo nextest run -p k2-daemon --lib --profile ci -E "test(/$filter/)" >/tmp/bite.log 2>&1
    else
        cargo test -p k2-daemon --lib -- "$filter" >/tmp/bite.log 2>&1
    fi
    if [ $? -eq 0 ]; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif grep -q "error\[E" /tmp/bite.log; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" /tmp/bite.log | head -20; fail=$((fail + 1))
    elif ! grep -qE "FAIL .*$filter|$filter \.\.\. FAILED" /tmp/bite.log; then
        echo "BITE $name: failed, but not in $filter"; tail -20 /tmp/bite.log; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; pass=$((pass + 1))
    fi
    cp /tmp/bite.bak "$file"
}

S=crates/k2-daemon/src
D=$S/desktop/routes.rs

# ── A: remote desktop, the Owner verbs ───────────────────────────────
bite "A: a login's tab is the owner at this computer" "$D" \
    'TabActsAs::Login { username, role } => Ok(Principal::Login { username, role }),' \
    'TabActsAs::Login { .. } => Ok(Principal::Shell),' \
    "a_shell_tab_acts_with_its_openers_role_on_the_owner_verbs"
bite "A: an unknown opener's tab is the owner at this computer" "$D" \
    'TabActsAs::Unknown => Err(refuse(403, "owner_only", crate::session_origin::SHELL_OPENER_UNKNOWN)),' \
    'TabActsAs::Unknown => Ok(Principal::Shell),' \
    "a_shell_tab_acts_with_its_openers_role_on_the_owner_verbs"
bite "A: a gone login's tab is the owner at this computer" "$D" \
    'TabActsAs::LoginGone => Err(refuse(403, "owner_only", crate::session_origin::SHELL_OPENER_GONE)),' \
    'TabActsAs::LoginGone => Ok(Principal::Shell),' \
    "a_shell_tab_acts_with_its_openers_role_on_the_owner_verbs"
bite "A: an Owner login's tab grants" "$D" \
    'if via_tab || matches!(p, Principal::Shell) {' \
    'if matches!(p, Principal::Shell) {' \
    "a_shell_tab_acts_with_its_openers_role_on_the_owner_verbs"

# ── B: remote desktop, the packages (root helper) ────────────────────
bite "B: a login's tab installs as the owner at this computer" "$D" \
    'TabActsAs::Login { username, role } => Ok(Principal::Login { username, role }),' \
    'TabActsAs::Login { .. } => Ok(Principal::Shell),' \
    "desktop_setup_from_a_shell_tab_is_its_openers"
bite "B: an unknown opener's tab installs" "$D" \
    'TabActsAs::Unknown => Err(refuse(403, "owner_only", crate::session_origin::SHELL_OPENER_UNKNOWN)),' \
    'TabActsAs::Unknown => Ok(Principal::Shell),' \
    "desktop_setup_from_a_shell_tab_is_its_openers"

# ── C: a pinned-chat move's stamp (swap-canonical, agent harness) ────
bite "C: a shell tab's move is stamped as the owner" "$S/pinned_chat.rs" \
    'Caller::Shell { .. } => crate::session_origin::tab_stamp(tab, || caller.display()),' \
    'Caller::Shell { .. } => k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken),' \
    "a_shell_tabs_pinned_chat_move_is_stamped_with_its_opener"
bite "C: a login's tab is stamped as the owner" "$S/session_origin.rs" \
    'Some(TabActsAs::Login { username, .. }) => username.clone(),' \
    'Some(TabActsAs::Login { .. }) => k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken),' \
    "a_shell_tabs_pinned_chat_move_is_stamped_with_its_opener"

# ── D: agent harness builds its handoff stamp with swap-canonical's ──
H=$S/agent_harness.rs
bite "D: handle_as stamps from another way" "$H" \
    'let from = handoff_from(caller, tab);' \
    'let from = crate::pinned_chat::owner_or_tab_stamp(&Caller::Owner, None);' \
    "the_switch_hands_run_swap_the_stamp_handoff_from_made"
bite "D: run_swap gets another stamp" "$H" \
    'run_swap(&target.path, harness, mode, &req.notes, &from, model)' \
    'run_swap(&target.path, harness, mode, &req.notes, &crate::pinned_chat::owner_or_tab_stamp(&Caller::Owner, None), model)' \
    "the_switch_hands_run_swap_the_stamp_handoff_from_made"
bite "D: handoff_from makes its own stamp" "$H" \
    '_ => crate::pinned_chat::owner_or_tab_stamp(caller, tab),' \
    '_ => k2_core::person_name::sender_identity_now(k2_core::person_name::Sender::OwnerToken),' \
    "the_handoff_is_stamped_as_swap_canonical_stamps_it"

echo "bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
