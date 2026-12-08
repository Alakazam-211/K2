#!/usr/bin/env bash
# 0.47.1 N6 owner cards (agent.isolation-kernel, agent.principal,
# workspace.api-key): the bites. Each one breaks one rule in the source,
# runs the test that pins it, and expects it to FAIL; then the file is put
# back from a copy. Run on a compute node from a clean checkout of the
# branch: bash scripts/test/owner-cards-n6-bites.sh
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
if old not in s:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found (stale bite)"; fail=$((fail + 1)); cp /tmp/bite.bak "$file"; return
    fi
    if cargo nextest run -p k2-daemon --lib -E "test(/$filter/)" >/tmp/bite.log 2>&1; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif grep -q "error\[E" /tmp/bite.log; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" /tmp/bite.log | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; pass=$((pass + 1))
    fi
    cp /tmp/bite.bak "$file"
}

P=crates/k2-daemon/src/permission
bite "the key route echoes the key" crates/k2-daemon/src/misc_routes.rs \
    'serde_json::json!({ "success": true, "keySet": !key.trim().is_empty() })' \
    'serde_json::json!({ "success": true, "keySet": !key.trim().is_empty(), "key": key })' \
    "api_key_goes_through_the_form_and_is_never_echoed"
bite "Allow on the key card skips the form" "$P/answer.rs" \
    "        super::actions::owner_cards::gate_answer(req)?;" "        let _ = req;" \
    "api_key_goes_through_the_form_and_is_never_echoed"
bite "the kernel card's Allow runs nothing" "$P/actions/owner_cards.rs" \
    "let r = crate::agent_isolation_kernel::card_entry(who, confirm);" \
    "let _ = (who, confirm); let r = crate::cli_response::CliResponse::ok_json(\"{}\".to_string());" \
    "kernel_allow_turns_them_on_once_and_deny_changes_nothing"
bite "a kernel off teaches the on card" "$P/walls.rs" \
    'Row { body_eq: ISOLATION_LAYOUT_ON, ..row(ask("agent.isolation-kernel"' \
    'Row { ..row(ask("agent.isolation-kernel"' \
    "kernel_on_teaches_the_card_and_off_does_not"
bite "an admin names someone else" "$P/actions/owner_cards.rs" \
    "Some(k2_core::connect_users::Role::Admin) if me == username => {}" \
    "Some(k2_core::connect_users::Role::Admin) if !me.is_empty() => {}" \
    "principal_allow_binds_the_person_to_the_approver"
bite "the principal card reaches another workspace" "$P/walls.rs" \
    'Row { own_ws: Some("/workspace"), params: PRINCIPAL_PARAMS, ..row(ask("agent.principal", Floor::Admin), code(403, "wrong_credential")' \
    'Row { params: PRINCIPAL_PARAMS, ..row(ask("agent.principal", Floor::Admin), code(403, "wrong_credential")' \
    "principal_teaches_the_card_for_its_own_workspace_only"

echo "bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
