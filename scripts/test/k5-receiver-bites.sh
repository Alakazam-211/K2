#!/usr/bin/env bash
# K5's handover receiver, re-key and import (checklist C6-C8): the bites.
# Each one takes away one security rule, runs the test that pins it, and
# expects it to FAIL; then the file is put back. Run on a compute node from
# a clean checkout of the branch (brand k2, the default: the tests run the
# receiver against K2's own serve code):
#   bash scripts/test/k5-receiver-bites.sh      (BITES=<words>: only those)
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
bak="$(mktemp)"; log="$(mktemp)"

# bite <name> <file> <old> <new> <crate> <cargo test args...>
bite() {
    local name="$1" file="$2" old="$3" new="$4" crate="$5"; shift 5
    case "$name" in *"${BITES:-}"*) ;; *) return ;; esac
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
}

R=crates/k2-client/src/k5_bridge/receive.rs
C=crates/k2-client/src/k5_bridge/receive/control.rs
A=crates/k2-client/src/k5_bridge/after_commit.rs
L=crates/k2-client/src/k5_bridge/k2_labels.rs
P=crates/k2-client/src/k5_bridge/peer.rs

# M2 / T4b: the listener is held to K2's bridge daemon before anything is asked.
bite "listener: no check of K2's daemon" "$R" \
    "        check(&who, &facts, self.env.uid())?;" "        let _ = check(&who, &facts, self.env.uid());" \
    k2-client --lib -- k5_bridge::receive::tests::t4b
bite "listener: K2 below the bridge passes" "$P" \
    "            if !meets_floor(version, floor) {
                return refuse(\"k2-too-old\"" "            if false && !meets_floor(version, floor) {
                return refuse(\"k2-too-old\"" \
    k2-client --lib -- k5_bridge::receive::tests::t4b
# M4: a sign-in is bound to its host's exact saved origin.
bite "bundle: a sign-in bound to any origin" "$R" \
    "                if e.origin.as_deref() != Some(host.origin.as_str()) {" "                if false {" \
    k2-client --lib -- k5_bridge::receive::tests::the_bundle_is_held
# M3 / T33: delete, add, check; a failure takes back what this run wrote.
bite "squat: what was written stays after a refusal" "$R" \
    "                let why = write_error(&p.service, &p.account, &e);
                self.undo_written();" "                let why = write_error(&p.service, &p.account, &e);" \
    k2-client --lib -- k5_bridge::receive::tests::t33
bite "squat: the add never reads the list back" crates/k2-client/src/keychain_exact.rs \
    "    if let Err(e) = verify_exact(items, service, account, data, trusted, read_back) {" "    if let Err(e) = Ok::<(), ExactError>(()) {" \
    k2-client --lib -- k5_bridge::receive::tests::t33
# T49: the vault key only once K2's daemon is gone.
bite "write-vault: while K2's daemon runs" "$R" \
    "            Ok(true) => return Err(refused(\"k2-still-running\"" "            Ok(true) => {} Ok(_) if false => return Err(refused(\"k2-still-running\"" \
    k2-client --lib -- k5_bridge::receive::tests::the_whole_handover
bite "write-vault: after a commit" "$R" \
    "        if self.env.committed() {
            return Err(refused(\"already-committed\", \"K5 already took over on this computer\"));
        }
        // Only once" "        // Only once" \
    k2-client --lib -- k5_bridge::receive::tests::t49
# 12.3.7 item 3: the undo deletes the vault items first.
bite "abort: vault items last" "$R" \
    "        order.sort_by_key(|(s, _)| *s != vault);" "        order.sort_by_key(|(s, _)| *s == vault);" \
    k2-client --lib -- k5_bridge::receive::tests::abort_undoes
# T8d: three verbs, no payload.
bite "pipe: write-vault takes a payload" "$C" \
    "    if map.len() != 1 {" "    if map.len() > 2 {" \
    k2-client --lib -- k5_bridge::receive::tests::t8d
# T42: no retire while the re-key is pending (a failed re-key stops the run).
bite "after commit: a failed re-key goes on to the retires" "$A" \
    "            if let Err(e) = sys.rekey() {
                if let Some(mut r) = rec {
                    r.rekey = rekey::PENDING.into();
                    r.rekey_error = Some(e.chars().take(200).collect());
                    save(&r)?;
                    return Ok(Some(r));
                }
                return Err(format!(\"the re-key: {e}\"));
            }
            if !sys.chain(&id)?.ok_or(\"the vault went away\")?.rekeyed() {
                return Err(\"the re-key finished but the audit chain doesn't show it\".into());
            }" "            let _ = sys.rekey();" \
    k2-client --lib -- k5_bridge::after_commit::tests::t42
# M2 (receiver review): the re-key is decided by the vault's audit chain,
# never by the import record.
bite "after commit: the record can skip the re-key" "$A" \
    "        if !chain.rekeyed() {" "        if !chain.rekeyed() && rec.as_ref().is_none_or(|r| r.rekey != rekey::DONE && r.result != \"failed\") {" \
    k2-client --lib -- k5_bridge::after_commit::tests::m2
# The labels are display only: an entry at another address names nothing.
bite "labels: any entry with the id" "$L" \
    "        if entry_origin(e).as_deref() != Some(want.as_str()) {" "        if false && entry_origin(e).as_deref() != Some(want.as_str()) {" \
    k2-client --lib -- k5_bridge::k2_labels
# T35: the re-key's switch keeps one live key (the old wrap stays until
# the switch commits).
bite "re-key: the store makes the new key current before the switch" crates/k2-vault/src/vault.rs \
    "        match self.switch_box_key(&next, stamp, action, at) {" "        self.ks.commit_next(&next)?;
        match self.switch_box_key(&next, stamp, action, at) {" \
    k2-vault --test handover_rekey_steps

# M1 (receiver review): K5's readers are pinned to our Developer ID
# requirement; a sibling that isn't our signed K5 is refused.
bite "readers: any signed program beside the helper" crates/k2-client/src/keychain_exact.rs \
    "        if t.requirement != want {" "        if false && t.requirement != want {" \
    k2-client --lib -- k5_bridge::receive::tests::m1
# PRD 6.7: kek is the last vault item written.
bite "write-vault: kek first" "$R" \
    "pub const VAULT_WRITE_ORDER: [&str; 4] = [K5_RETIRE_ACCOUNT, \"anchor\", \"kek.next\", \"kek\"];" "pub const VAULT_WRITE_ORDER: [&str; 4] = [\"kek\", K5_RETIRE_ACCOUNT, \"anchor\", \"kek.next\"];" \
    k2-client --lib -- k5_bridge::receive::tests::the_whole_handover
# A start once K5 has committed is refused before K2 is asked.
bite "start: after a commit" "$R" \
    "        if self.env.committed() {
            return Err(refused(\"already-committed\", \"K5 already took over on this computer\"));
        }
        // K5's app and daemon" "        // K5's app and daemon" \
    k2-client --lib -- k5_bridge::receive::tests::t49
# PRD 6.5: no core file may hold the bundle.
bite "helper: core dumps left on" "$C" \
    "    let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };" "    let none = libc::rlimit { rlim_cur: 0, rlim_max: libc::RLIM_INFINITY };" \
    k2-client --lib -- k5_bridge::receive::tests::no_core_dumps
# SHOULD 1: a host's sign-in carries its origin inside the item.
bite "sign-ins: written without their origin" "$R" \
    "bind_origin: Some(host.origin.clone()) });" "bind_origin: None });" \
    k2-client --lib -- k5_bridge::receive::tests::the_whole_handover
# SHOULD 4: the undo removes the Connect session and the hosts' sign-ins too.
bite "undo: only the vault items" "$R" \
    "    for service in [&names.vault, &names.connect, &names.host_token, &names.host_password, &names.voice] {" "    for service in [&names.vault] {" \
    k2-client --lib -- k5_bridge::receive::tests::the_undo
# SHOULD 3: K2's storage file is hostile; only a real table is read.
bite "labels: a planted view is read" "$L" \
    "    if kind.as_deref() != Some(\"table\") {" "    if false && kind.as_deref() != Some(\"table\") {" \
    k2-client --lib -- k5_bridge::k2_labels
# The control pipe: an endless line ends the run.
bite "pipe: an endless line is skipped forever" "$C" \
    "            if !rest.ends_with(b\"\\n\") {" "            if false && !rest.ends_with(b\"\\n\") {" \
    k2-client --lib -- k5_bridge::receive::tests::the_control_pipe
# M1 (vault review): one box key change at a time.
bite "vault: two key changes at once" crates/k2-vault/src/vault.rs \
    "        let _one = self.rotate_lock.lock();" "        let _one = ();" \
    k2-vault --test kek_rotate_steps two_rotations_at_once
# M1 (vault review): a store commits only the key that change staged.
bite "vault: a store commits whatever is staged" crates/k2-vault/src/keystore/mod.rs \
    "        Some(_) => Err(next_changed())," "        Some(_) => Ok(())," \
    k2-vault --lib keystore::file::tests::rotation_and_remove

# Round 3, MUST-2: a narrowing rewrite that fails puts the bytes it holds
# back (the box key is never lost).
bite "narrow: no put-back after a failed add" crates/k2-client/src/keychain_exact.rs \
    "        // it is: nothing of ours went into it.
        return Err(put_back(items, e));" "        // it is: nothing of ours went into it.
        return Err(e);" \
    k2-client --lib -- keychain_exact::tests::a_failed_rewrite_puts_back
bite "narrow: no put-back after a failed check" crates/k2-client/src/keychain_exact.rs \
    "        let _ = items.delete(service, account);
        return Err(put_back(items, e));" "        let _ = items.delete(service, account);
        return Err(e);" \
    k2-client --lib -- keychain_exact::tests::a_failed_rewrite_puts_back
# Round 3, MUST-1: the re-key is read from a checked chain only.
bite "audit read: a planted row counts" crates/k2-vault/src/vault.rs \
    "        verify_chain(&conn, &keys.audit)?;
        let head: Option<Vec<u8>>" "        let head: Option<Vec<u8>>" \
    k2-vault --test handover_rekey_steps a_rewritten_row
bite "audit read: rows past the header count" crates/k2-vault/src/vault.rs \
    "        verify_chain(&conn, &keys.audit)?;
        let head: Option<Vec<u8>> = conn.query_row(\"SELECT row_mac FROM audit WHERE seq = ?1\", [h.audit_seq as i64], |r| r.get(0)).optional()?;
        let past: i64 = conn.query_row(\"SELECT COUNT(*) FROM audit WHERE seq > ?1\", [h.audit_seq as i64], |r| r.get(0))?;
        if head.as_deref() != Some(h.audit_mac.as_slice()) || past != 0 {" "        {" \
    k2-vault --test handover_rekey_steps a_planted_rekey_row
bite "audit read: an earlier switch's commit line counts" crates/k2-vault/src/vault.rs \
    "WHERE action = ?1 AND consumer = ?2 AND outcome" "WHERE action = ?1 AND (consumer = ?2 OR 1) AND outcome" \
    k2-vault --test handover_rekey_steps the_commit_line_is_this_commits
# SHOULD A: the pinned readers' signatures are checked, not only their text.
bite "readers: the declared text is enough" crates/k2-client/src/keychain_exact.rs \
    "        items.check_signature(&r.path, &r.requirement)?;" "" \
    k2-client --lib -- k5_bridge::receive::tests::m1
# NIT: an origin with a control character is never bound.
bite "origin: control characters pass" "$R" \
    "        && !s.chars().any(char::is_control)" "" \
    k2-client --lib -- k5_bridge::receive::tests::an_origin_with_a_control
# Keeper: a commit with nothing staged by this process is refused.
bite "keeper: commits a key it didn't stage" crates/k2-vault/src/keystore/keeper.rs \
    "        if *g != Some(sha(expected)) {" "        if g.is_some_and(|h| h != sha(expected)) {" \
    k2-vault --lib keystore::keeper::tests::keeper_round_trip

# Round 4 (crash window): the narrowing writes a backup item first; the
# open restores a missing key from it only if vault.db's header verifies.
bite "backup: dropped before the rewrite" crates/k2-client/src/keychain_exact.rs \
    "    if let Err(e) = write_exact_restoring(items, service, account, label, &old, paths, &old) {" "    let _ = items.delete(service, &backup);
    if let Err(e) = write_exact_restoring(items, service, account, label, &old, paths, &old) {" \
    k2-client --lib -- keychain_exact::tests::a_stop_mid_rewrite
bite "put-back: tried once" crates/k2-client/src/keychain_exact.rs \
    "const PUT_BACK_TRIES: usize = 3;" "const PUT_BACK_TRIES: usize = 1;" \
    k2-client --lib -- keychain_exact::tests::a_failed_rewrite_puts_back
bite "open: the backup never tried" crates/k2-vault/src/vault.rs \
    "                        Some(b) if header_opens_with(&b, &vid, &h, &mac) => {" "                        Some(b) if false && header_opens_with(&b, &vid, &h, &mac) => {" \
    k2-daemon --lib vault::keychain::tests::a_stop_between
bite "open: a backup used without the header check" crates/k2-vault/src/vault.rs \
    "                        Some(b) if header_opens_with(&b, &vid, &h, &mac) => {" "                        Some(b) => {" \
    k2-daemon --lib vault::keychain::tests::a_planted_backup
bite "open: a lost put-back said as 'the next start tries again'" crates/k2-vault/src/vault.rs \
    "            Err(e) if e.code == crate::keystore::KEY_HELD_IN_BACKUP => v.tamper_once(" "            Err(e) if false && e.code == crate::keystore::KEY_HELD_IN_BACKUP => v.tamper_once(" \
    k2-daemon --lib vault::keychain::tests::a_lost_put_back
bite "open: the verify pass drops the box-key notes" crates/k2-vault/src/vault.rs \
    " || x.starts_with(BOX_KEY_NOTE));" ");" \
    k2-daemon --lib vault::keychain::tests::a_lost_put_back
bite "retire: the backup item not checked" crates/k2-client/src/k5_bridge/retire.rs \
    "    for account in [\"kek\", \"kek.next\", \"kek.backup\"] {" "    for account in [\"kek\", \"kek.next\"] {" \
    k2-client --lib -- k5_bridge::retire::tests::the_narrowings_backup
bite "origin: non-ASCII hosts pass" "$R" \
    "        && host.is_ascii()
" "" \
    k2-client --lib -- k5_bridge::receive::tests::an_origin_with_a_control

echo "k5-receiver-bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
