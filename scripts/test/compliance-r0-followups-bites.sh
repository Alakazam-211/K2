#!/usr/bin/env bash
# Report card follow-ups for 0.46.20: the bites. Each bite breaks one rule,
# runs the tests that pin it, and expects them to FAIL; then the file is put
# back. Run on a compute node from a clean checkout:
#   bash scripts/test/compliance-r0-followups-bites.sh
# BITES=<word> runs only the bites whose name holds it
# (pathlist stuckrun stuckread marker fresh seen norecord logins ownertoken
# allgone unreadable folder notafile emptydb corruptread corruptsplit recordnote oldstore
# nofollow runhold splitonce racefail cardsplit nonote unknownpass).
set -uo pipefail
cd "$(dirname "$0")/../.."
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-4}"
pass=0; fail=0
TMP="$(mktemp -d "${TMPDIR:-/tmp}/compliance-followup-bites.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# BITES="<word> <word>": only the bites whose name holds one of the words.
wanted() {
    [ -z "${BITES:-}" ] && return 0
    for w in $BITES; do case "$1" in *"$w"*) return 0 ;; esac; done
    return 1
}

# bite <name> <file> <python replace: old> <new> <nextest filter regex> [package]
bite() {
    local name="$1" file="$2" old="$3" new="$4" filter="$5" pkg="${6:-k2-core}"
    wanted "$name" || return 0
    cp "$file" "$TMP/bite.bak"
    if ! python3 - "$file" "$old" "$new" <<'PY'
import sys
p, old, new = sys.argv[1:4]
s = open(p).read()
if old not in s:
    sys.exit(1)
open(p, "w").write(s.replace(old, new, 1))
PY
    then
        echo "BITE $name: the line to break wasn't found (stale bite)"; fail=$((fail + 1)); cp "$TMP/bite.bak" "$file"; return
    fi
    if cargo nextest run -p "$pkg" --lib --no-fail-fast -E "test(/$filter/)" >"$TMP/bite.log" 2>&1; then
        echo "BITE $name: NOT caught (the tests still pass)"; fail=$((fail + 1))
    elif ! grep -qE "^[[:space:]]+FAIL \[" "$TMP/bite.log"; then
        # Caught only by a named test that ran and failed: a build that
        # didn't compile (any error, not only error[E...]) or a filter that
        # ran nothing never counts.
        echo "BITE $name: NOT caught (no test failed: it didn't compile, or the filter ran nothing)"
        grep -E -A6 "^error" "$TMP/bite.log" | head -20; fail=$((fail + 1))
    else
        echo "BITE $name: caught"; grep -E "^\s+FAIL " "$TMP/bite.log" | sed 's/^/    /'
        pass=$((pass + 1))
    fi
    cp "$TMP/bite.bak" "$file"
}

# (a) The shard listed by its path again after the open.
bite "pathlist: the shard is listed by its path, not the folder it opened" crates/k2-core/src/compliance/store.rs \
    "    for name in names_in(&dir) {" \
    "    for name in std::fs::read_dir(shard).into_iter().flatten().flatten().map(|f| f.file_name()) {" \
    "compliance::tests::blob_sweep::the_sweep_lists_the_shard_it_opened"

# (b) A run left running stays the current run until a restart's run.
bite "stuckrun: the next run leaves a stuck row running" crates/k2-core/src/compliance/runner.rs \
    "            s.mark_interrupted(started)?;" \
    "            let _ = started;" \
    "compliance::tests::blob_sweep::a_run_left_running_by_a_failed_final_write"
bite "stuckread: a read after a restart leaves a stuck row running" crates/k2-core/src/compliance/runner.rs \
    "        if let Some(s) = &store {
            if !self.swept.swap(true, Ordering::SeqCst) {
                s.mark_interrupted_before((self.env.now)(), self.born_ms)?;
            }
        }" \
    "" \
    "compliance::tests::blob_sweep::a_run_left_running_by_a_failed_final_write"

# (c) The owner split (the Steward's rule): one bite per case, and the
# record each run keeps, and the hold that keeps an unknown split from
# showing a pass.
D=crates/k2-daemon/src/compliance_routes.rs
bite "marker: the hosted marker no longer reads hosted" "$D" \
    "    if f.marker || f.claim == ClaimRead::Claimed {" \
    "    if f.claim == ClaimRead::Claimed {" \
    "compliance_owner_split_rule_cases" k2-daemon
bite "fresh: a fresh box reads hosted, not no logins yet" "$D" \
    "        ClaimRead::StoreMissing => split(OwnerMode::SelfHosted, false, Some(NO_LOGINS_YET))," \
    "        ClaimRead::StoreMissing => split(OwnerMode::Hosted, false, Some(CLAIM_STORE_MISSING))," \
    "compliance_split_a_fresh_box" k2-daemon
bite "seen: a run that saw the store is ignored" "$D" \
    "        ClaimRead::StoreMissing if f.seen_before =>" \
    "        ClaimRead::StoreMissing if false && f.seen_before =>" \
    "compliance_split_a_store_deleted_after_a_run" k2-daemon
bite "norecord: runs stop recording what they saw" crates/k2-core/src/compliance/runner.rs \
    "            s.record_run_seen(run_id, split.store_seen, split.claim_seen)?;" \
    "            let _ = &split;" \
    "compliance_split_a_store_deleted_after_a_run" k2-daemon
bite "logins: logins in the sign-in log are ignored" "$D" \
    "        ClaimRead::StoreMissing if f.logins_used =>" \
    "        ClaimRead::StoreMissing if false && f.logins_used =>" \
    "compliance_split_store_and_compliance_db_gone_with_logins" k2-daemon
bite "ownertoken: the owner token's own lines count as a login" crates/k2-core/src/auth_audit.rs \
    '&& user != "owner-token"' \
    '&& !user.is_empty()' \
    "compliance_split_failed_signins_and_the_owner_token" k2-daemon
bite "allgone: the card stops naming the gap" "$D" \
    "        \"notCovered\": [OWNER_SPLIT_NOT_COVERED, OWNER_SPLIT_NOT_COVERED_OLD_STORE]," \
    "        \"notCovered\": [OWNER_SPLIT_NOT_COVERED_OLD_STORE]," \
    "compliance_split_store_db_and_log_all_gone" k2-daemon
bite "unreadable: an unreadable store reads self-hosted" "$D" \
    "        ClaimRead::StoreUnreadable => split(OwnerMode::Hosted, false, Some(CLAIM_STORE_UNREADABLE))," \
    "        ClaimRead::StoreUnreadable => split(OwnerMode::SelfHosted, false, None)," \
    "compliance_split_an_unreadable_store" k2-daemon
bite "folder: a folder in the store's place reads as a missing store" crates/k2-core/src/connect_users.rs \
    "    !matches!(std::fs::symlink_metadata(store_path()), Err(e) if e.kind() == std::io::ErrorKind::NotFound)" \
    "    std::fs::symlink_metadata(store_path()).is_ok_and(|m| m.is_file())" \
    "compliance_split_a_folder_in_the_stores_place" k2-daemon
bite "notafile: anything but a file at compliance.db's path reads as never seen" crates/k2-core/src/compliance/store.rs \
    "        _ => return Some(RunsSaw::Unreadable),
    }" \
    "        _ => return None,
    }" \
    "a_compliance_db_that_cant_be_read_counts_as_having_seen"
bite "emptydb: an emptied compliance.db reads as never seen" crates/k2-core/src/compliance/store.rs \
    "        if v == 0 {
            return Ok(RunsSaw::Unreadable);
        }" \
    "" \
    "a_compliance_db_that_cant_be_read_counts_as_having_seen"
bite "corruptread: a compliance.db that fails to read reads as never seen" crates/k2-core/src/compliance/store.rs \
    "    Some(read().unwrap_or(RunsSaw::Unreadable))" \
    "    Some(read().unwrap_or(RunsSaw::NotSeen))" \
    "a_compliance_db_that_cant_be_read_counts_as_having_seen|a_compliance_db_without_read_permission"
bite "corruptsplit: the split reads a corrupt compliance.db as never seen" crates/k2-core/src/compliance/store.rs \
    "    Some(read().unwrap_or(RunsSaw::Unreadable))" \
    "    Some(read().unwrap_or(RunsSaw::NotSeen))" \
    "compliance_split_store_missing_and_an_unreadable_compliance_db" k2-daemon
bite "recordnote: an unreadable record of earlier checks says an earlier check saw it" "$D" \
    "        ClaimRead::StoreMissing if f.record_unreadable => split(OwnerMode::Hosted, false, Some(CLAIM_RECORD_UNREADABLE))," \
    "        ClaimRead::StoreMissing if f.record_unreadable => split(OwnerMode::Hosted, false, Some(CLAIM_STORE_MISSING))," \
    "compliance_split_store_missing_and_an_unreadable_compliance_db|compliance_owner_split_rule_cases" k2-daemon
bite "oldstore: the card stops naming the pre-0.46.20 store gap" "$D" \
    "        \"notCovered\": [OWNER_SPLIT_NOT_COVERED, OWNER_SPLIT_NOT_COVERED_OLD_STORE]," \
    "        \"notCovered\": [OWNER_SPLIT_NOT_COVERED]," \
    "compliance_split_store_db_and_log_all_gone" k2-daemon
bite "nofollow: the store opens compliance.db through a link" crates/k2-core/src/compliance/store.rs \
    "        let conn = Connection::open_with_flags(&db, rusqlite::OpenFlags::default() | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW)?;" \
    "        let conn = Connection::open(&db)?;" \
    "compliance_db_is_never_opened_through_a_link"
bite "runhold: a run's own card shows a pass while the split is unknown" crates/k2-core/src/compliance/runner.rs \
    "        let mut card = build_card(collectors, &self.results, now_ms, self.split.mode);
        if self.split.unknown {
            super::view::hold_split_passes(&mut card, collectors);
        }
        card" \
    "        build_card(collectors, &self.results, now_ms, self.split.mode)" \
    "a_run_reads_the_owner_split_once"
bite "splitonce: a run reads the owner split again for its collectors" crates/k2-core/src/compliance/runner.rs \
    "        let slots = self.collect_all(selected, settings, &fence, started, req.follow_up, mode);" \
    "        let slots = self.collect_all(selected, settings, &fence, started, req.follow_up, self.env.owner_split().mode);" \
    "a_run_reads_the_owner_split_once"
bite "racefail: the first read after a start fails a live run" crates/k2-core/src/compliance/runner.rs \
    "                s.mark_interrupted_before((self.env.now)(), self.born_ms)?;" \
    "                s.mark_interrupted((self.env.now)())?;" \
    "the_first_read_after_a_start_never_fails_a_run_of_this_process"
bite "cardsplit: the card reads the owner split again for its labels" "$D" \
    "    let (checks, split) = engine.read_card_and_split().map_err(|e| engine_error(&e))?;" \
    "    let (checks, _) = engine.read_card_and_split().map_err(|e| engine_error(&e))?;
    let split = engine.env().owner_split();" \
    "compliance_the_card_reads_the_owner_split_once" k2-daemon
bite "nonote: the card stops saying why" "$D" \
    "        \"ownerSplitNote\": split.note," \
    "        \"ownerSplitNote\": Option::<&str>::None," \
    "compliance_split_a_fresh_box" k2-daemon
bite "unknownpass: an unknown split shows a pass" crates/k2-core/src/compliance/runner.rs \
    "        if split.unknown {
            super::view::hold_split_passes(&mut card, &self.collectors);
        }" \
    "        let _ = split.unknown;" \
    "compliance::tests::an_unknown_owner_split_never_shows_a_pass"

echo "bites: $pass caught, $fail not"
[ "$fail" = 0 ]
