#!/usr/bin/env bash
# 0.47.2 unpair, block and unblock a paired server: the bites. Each one
# takes away one refusal (the owner/admin gate, the block itself, a re-pair
# of a blocked server, the queued messages refused, the drain's and a
# send's in-flight cut, the inbound re-check, the clear send error, the
# ingress code, the card's floor, the agent's card line), runs the test that
# pins it, and expects it to FAIL; then the file is put back from a copy.
# Run on a compute node from a clean checkout of the branch:
#   bash scripts/test/fed-peer-revoke-bites.sh   (BITES=<regex>: only the
# bites whose name holds them.)
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
bak="$(mktemp)"; log="$(mktemp)"

# bite <name> <file> <old> <new> <package:target: daemon:lib | core:lib | daemon:test:NAME> <nextest filter>
bite() {
    local name="$1" file="$2" old="$3" new="$4" target="$5" filter="$6"
    if [ -n "${BITES:-}" ] && ! [[ "$name" =~ $BITES ]]; then return; fi
    cp "$file" "$bak"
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
    local pkg=k2-daemon sel=(--lib)
    case "$target" in core:*) pkg=k2-core ;; esac
    case "$target" in *:test:*) sel=(--test "${target##*:test:}") ;; esac
    if cargo nextest run --locked --profile ci -p "$pkg" "${sel[@]}" -E "test(/$filter/)" >"$log" 2>&1; then
        echo "BITE $name: NOT caught (the test still passes)"; fail=$((fail + 1))
    elif grep -q "error\[E" "$log"; then
        echo "BITE $name: didn't compile"; grep -E -A6 "error\[E" "$log" | head -20; fail=$((fail + 1))
    elif ! grep -qE "FAIL \[" "$log"; then
        echo "BITE $name: no test ran or failed (filter?)"; tail -15 "$log"; fail=$((fail + 1))
    else
        echo "BITE $name: caught ($(grep -cE 'FAIL \[' "$log") failing)"; pass=$((pass + 1))
    fi
    cp "$bak" "$file"
}

D=crates/k2-daemon/src
R=$D/federation_peer_revoke.rs

bite "gate: anyone may unpair or block" "$R" \
    "    let Some(actor) = actor else {
        return owner_only(verb).response();
    };" \
    "    let actor = actor.unwrap_or(\"owner-token\");" \
    daemon:lib "only_the_owner_or_an_admin_changes_it"

bite "block: the row stays trusted" crates/k2-core/src/federation/revoke.rs \
    "    peer.trust = PeerTrust::Blocked;
" "" \
    core:lib "block_refuses_the_gate_and_records_who_and_when"

bite "re-pair: pairing v2 pins over a blocked row" crates/k2-core/src/federation/pairing_v2.rs \
    "        Some(p) if p.trust == PeerTrust::Blocked => Err(PairV2Error::Blocked),
" "" \
    daemon:lib "a_block_survives_a_re_pair_attempt_and_unblock_restores"

bite "queued: nothing is refused at the change" "$R" \
    "let n = if drain_running { 0 } else { refuse_queued(&fp, &why) };" \
    "let n = if drain_running || !why.is_empty() { 0 } else { refuse_queued(&fp, &why) };" \
    daemon:lib "queued_messages_to_the_server_are_refused_at_once"

bite "drain: a blocked server's queue is kept" "$R" \
    "    let code = cut_reason(fp)?;
    if outbox::list_for_peer_ordered(fp).is_empty() {" \
    "    let code = cut_reason(fp).filter(|_| false)?;
    if outbox::list_for_peer_ordered(fp).is_empty() {" \
    daemon:lib "the_drain_refuses_a_blocked_or_unpaired_servers_queue"

bite "in flight: the drain keeps dialing" "$R" \
    "    if let Some(code) = cut_reason(fp) {
        return Err(format!(\"refused here: {code}\"));
    }
    post(base, bytes)" \
    "    post(base, bytes)" \
    daemon:lib "a_drain_in_flight_stops_dialing_when_the_server_is_blocked"

bite "in flight: a send keeps trying" "$R" \
    "cut_reason(fp).map(|code| format!(\"refused here: {code} (the server" \
    "cut_reason(fp).filter(|_| false).map(|code| format!(\"refused here: {code} (the server" \
    daemon:lib "a_send_in_flight_makes_no_further_try_once_blocked"

bite "in flight: inbound past the gate is delivered" "$R" \
    "pub(crate) fn inbound_cut(fp: &str) -> Option<CliResponse> {
    let code = cut_reason(fp)?;" \
    "pub(crate) fn inbound_cut(fp: &str) -> Option<CliResponse> {
    let code = cut_reason(fp).filter(|_| false)?;" \
    daemon:lib "inbound_cut_refuses_after_the_gate"

bite "send: a blocked server reads as untrusted" "$D/federation_routes.rs" \
    "    if peer.trust == k2_core::federation::PeerTrust::Blocked {
        return crate::federation_peer_revoke::blocked_send_refusal(&peer);
    }
" "" \
    daemon:lib "a_send_to_a_blocked_server_says_it_is_blocked"

bite "ingress: the refusal has no code" "$D/federation_routes.rs" \
    "    if matches!(e, ingress::IngressError::UnknownPeer | ingress::IngressError::NotTrusted) {" \
    "    if false && matches!(e, ingress::IngressError::UnknownPeer | ingress::IngressError::NotTrusted) {" \
    daemon:lib "unpair_removes_the_server_and_its_next_request_is_refused"

bite "card: a Member's Allow runs it" "$D/permission/actions/federation_peer.rs" \
    "            Some(r) if r >= k2_core::connect_users::Role::Admin => Ok(format!(\"user:{user}\")),
            _ => Err(" \
    "            Some(_) => Ok(format!(\"user:{user}\")),
            None => Err(" \
    daemon:lib "a_member_login_cannot_allow_it"

bite "card: block's refusal teaches no card" "$D/permission/walls.rs" \
    "    Row { params: PEER_PARAMS, ..row(ask(\"federation.peer-block\", Floor::Admin), code(403, \"owner_only\"), crate::federation_peer_revoke::BLOCK_ROUTE, POST) },
" "" \
    daemon:lib "the_captured_walls_teach_their_actions|rows_agree_with_the_registry"

# ── secret handoffs (Steward, 0.47.2) ──
bite "handoff: block leaves the server's pending handoffs" "$R" \
    "let h = crate::federation_vault::cancel_for_peer(&fp, reason, &by);" \
    "let h = if reason.is_empty() { crate::federation_vault::cancel_for_peer(&fp, reason, &by) } else { 0 };" \
    daemon:lib "a_block_cancels_the_servers_pending_handoffs_and_refuses_new_ones|an_unpair_cancels_the_servers_pending_copy"

bite "handoff: a copy from a blocked server is accepted" "$D/vault_handoff_routes.rs" \
    "    if b.action == \"accept\" {
        if let Some(code) = before.peer_fp.as_deref().and_then(crate::federation_peer_revoke::cut_reason) {" \
    "    if b.action == \"accept\" && b.action.is_empty() {
        if let Some(code) = before.peer_fp.as_deref().and_then(crate::federation_peer_revoke::cut_reason) {" \
    daemon:lib "a_copy_from_a_blocked_server_is_never_accepted_even_if_it_is_still_pending"

rm -f "$bak" "$log"
echo "bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
