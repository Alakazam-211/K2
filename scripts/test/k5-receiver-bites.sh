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
    "    if let Err(e) = verify_exact(items, service, account, data, &trusted) {" "    if let Err(e) = Ok::<(), ExactError>(()) {" \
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
# T42: no retire while the re-key is pending.
bite "after commit: retires before the re-key" "$A" \
    "                // K2's copies stay until the vault no longer opens with them.
                return Ok(Some(rec));" "                // (bitten)" \
    k2-client --lib -- k5_bridge::after_commit::tests::t42
# The labels are display only: an entry at another address names nothing.
bite "labels: any entry with the id" "$L" \
    "        if entry_origin(e).as_deref() != Some(want.as_str()) {" "        if false && entry_origin(e).as_deref() != Some(want.as_str()) {" \
    k2-client --lib -- k5_bridge::k2_labels
# T35: the re-key's switch keeps one live key (the old wrap stays until
# the switch commits).
bite "re-key: the store makes the new key current before the switch" crates/k2-vault/src/vault.rs \
    "        match self.switch_box_key(&next, stamp, action, at) {" "        self.ks.commit_next()?;
        match self.switch_box_key(&next, stamp, action, at) {" \
    k2-vault --test handover_rekey_steps

echo "k5-receiver-bites: $pass caught, $fail not"
[ "$fail" -eq 0 ]
