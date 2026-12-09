use super::*;

const T0: i64 = 1_800_000_000;
const A: &str = "198.51.100.7";
const B: &str = "203.0.113.9";

fn fail_n(l: &mut DoorLedger, account: &str, client: &str, n: usize, at: i64) -> Failure {
    let mut last = Failure::default();
    for i in 0..n {
        last = l.record_failure(account, client, false, at + i as i64);
    }
    last
}

#[test]
fn four_failures_do_not_lock_and_the_fifth_does() {
    let mut l = DoorLedger::default();
    let f = fail_n(&mut l, "ada", A, PAIR_LIMIT - 1, T0);
    assert!(f.locks.is_empty(), "{f:?}");
    assert_eq!(f.refused_now, None);
    assert_eq!(l.check("ada", A, false, T0 + 10), None, "4 wrong tries never lock");
    let f = l.record_failure("ada", A, false, T0 + 10);
    assert_eq!(f.locks, vec![Lock { counter: Counter::Pair, lock_secs: LOCK_SECS, count: PAIR_LIMIT }]);
    let r = f.refused_now.expect("the 5th try is answered with the lock");
    assert_eq!(r.counter, Counter::Pair);
    assert_eq!(r.retry_after_secs, LOCK_SECS);
    assert_eq!(l.check("ada", A, false, T0 + 70).map(|r| r.retry_after_secs), Some(LOCK_SECS - 60));
}

#[test]
fn a_pair_lock_does_not_lock_the_same_login_from_another_address() {
    let mut l = DoorLedger::default();
    fail_n(&mut l, "ada", A, PAIR_LIMIT, T0);
    assert!(l.check("ada", A, false, T0 + 30).is_some());
    assert_eq!(l.check("ada", B, false, T0 + 30), None, "another address isn't locked");
    assert_eq!(l.check("bob", A, false, T0 + 30), None, "another login from the same address isn't");
}

#[test]
fn failures_older_than_the_window_are_forgotten() {
    let mut l = DoorLedger::default();
    fail_n(&mut l, "ada", A, PAIR_LIMIT - 1, T0);
    let later = T0 + WINDOW_SECS + 5;
    let f = l.record_failure("ada", A, false, later);
    assert!(f.locks.is_empty(), "4 old + 1 new is 1 in the window: {f:?}");
    assert_eq!(l.pair_count("ada", A, later), 1);
}

/// 12-09 field finding (a server on 0.46.19 or older, where 3 wrong
/// tries locked and the count only reset on a success): misses with a
/// quiet quarter hour between them never add up to a lock.
#[test]
fn three_misses_then_a_quiet_sixteen_minutes_then_three_more_do_not_lock() {
    let mut l = DoorLedger::default();
    let f = fail_n(&mut l, "ada", A, 3, T0);
    assert!(f.locks.is_empty() && f.refused_now.is_none(), "3 misses never lock: {f:?}");
    let later = T0 + 2 + 16 * 60;
    assert_eq!(l.pair_count("ada", A, later), 0, "the first 3 decayed after 15 quiet minutes");
    let f = fail_n(&mut l, "ada", A, 3, later);
    assert!(f.locks.is_empty() && f.refused_now.is_none(), "3 old + 3 new is 3 in the window: {f:?}");
    assert_eq!(l.check("ada", A, false, later + 3), None);
    assert_eq!(l.pair_count("ada", A, later + 3), 3);
}

/// The same finding: misses from days ago (13 in the field) never count
/// toward today's lock, on any counter.
#[test]
fn misses_from_days_ago_never_count_toward_a_lock_today() {
    let mut l = DoorLedger::default();
    fail_n(&mut l, "ada", A, PAIR_LIMIT - 1, T0);
    let today = T0 + 13 * 24 * 60 * 60;
    assert_eq!(l.pair_count("ada", A, today), 0);
    assert_eq!(l.account_count("ada", today), 0);
    assert_eq!(l.address_count(A, today), 0);
    let f = fail_n(&mut l, "ada", A, PAIR_LIMIT - 1, today);
    assert!(f.locks.is_empty() && f.refused_now.is_none(), "4 today never lock: {f:?}");
    let f = l.record_failure("ada", A, false, today + 10);
    assert_eq!(
        f.refused_now.map(|r| (r.counter, r.retry_after_secs)),
        Some((Counter::Pair, LOCK_SECS)),
        "the 5th today locks, for a first lock's 15 minutes"
    );
}

#[test]
fn the_all_address_cap_locks_the_account_for_everyone() {
    let mut l = DoorLedger::default();
    // 20 failures from 20 addresses: no pair reaches 5.
    let mut last = Failure::default();
    for i in 0..ACCOUNT_LIMIT {
        last = l.record_failure("ada", &format!("192.0.2.{i}"), false, T0 + i as i64);
    }
    assert_eq!(last.locks, vec![Lock { counter: Counter::Account, lock_secs: LOCK_SECS, count: ACCOUNT_LIMIT }]);
    let r = l.check("ada", B, false, T0 + 30).expect("a fresh address is locked out too");
    assert_eq!(r.counter, Counter::Account);
    assert_eq!(l.check("bob", B, false, T0 + 30), None, "other logins are not");
    // 19 spread failures don't.
    let mut l = DoorLedger::default();
    for i in 0..ACCOUNT_LIMIT - 1 {
        l.record_failure("ada", &format!("192.0.2.{i}"), false, T0 + i as i64);
    }
    assert_eq!(l.check("ada", B, false, T0 + 30), None);
}

#[test]
fn a_known_device_may_try_during_the_all_address_lock_under_its_own_pair_limit() {
    let mut l = DoorLedger::default();
    for i in 0..ACCOUNT_LIMIT {
        l.record_failure("ada", &format!("192.0.2.{i}"), false, T0 + i as i64);
    }
    assert!(l.check("ada", B, false, T0 + 30).is_some(), "a stranger is locked");
    assert_eq!(l.check("ada", B, true, T0 + 30), None, "the owner's known device is not");
    // Its own pair limit still holds.
    for i in 0..PAIR_LIMIT - 1 {
        let f = l.record_failure("ada", B, true, T0 + 40 + i as i64);
        assert_eq!(f.refused_now, None, "a known device's try {i} isn't refused by the account lock");
    }
    let f = l.record_failure("ada", B, true, T0 + 50);
    assert_eq!(f.refused_now.map(|r| r.counter), Some(Counter::Pair));
}

#[test]
fn spraying_from_one_address_blocks_that_address_for_an_hour() {
    let mut l = DoorLedger::default();
    let mut last = Failure::default();
    // 30 different logins, one failure each: no pair or account lock.
    for i in 0..ADDRESS_LIMIT {
        last = l.record_failure(&format!("user{i}"), A, false, T0 + i as i64);
    }
    assert_eq!(last.locks, vec![Lock { counter: Counter::Address, lock_secs: ADDRESS_LOCK_SECS, count: ADDRESS_LIMIT }]);
    let r = l.check("someone-else", A, false, T0 + 60).expect("the address is blocked for every login");
    assert_eq!(r.counter, Counter::Address);
    assert_eq!(r.retry_after_secs, ADDRESS_LOCK_SECS - 60 + (ADDRESS_LIMIT as i64 - 1));
    assert_eq!(l.check("someone-else", B, false, T0 + 60), None, "another address isn't");
    assert_eq!(l.check("someone-else", A, true, T0 + 60).map(|r| r.counter), Some(Counter::Address), "a known device doesn't pass an address block");
    // 29 don't.
    let mut l = DoorLedger::default();
    for i in 0..ADDRESS_LIMIT - 1 {
        l.record_failure(&format!("user{i}"), A, false, T0 + i as i64);
    }
    assert_eq!(l.check("x", A, false, T0 + 60), None);
}

#[test]
fn no_address_is_never_address_blocked() {
    let mut l = DoorLedger::default();
    for i in 0..ADDRESS_LIMIT * 2 {
        l.record_failure(&format!("user{i}"), NO_ADDRESS, false, T0 + i as i64);
    }
    assert_eq!(l.check("fresh", NO_ADDRESS, false, T0 + 100), None);
}

#[test]
fn a_success_resets_only_its_own_pair() {
    let mut l = DoorLedger::default();
    fail_n(&mut l, "ada", A, PAIR_LIMIT - 1, T0);
    fail_n(&mut l, "ada", B, PAIR_LIMIT - 1, T0);
    l.record_success("ada", A);
    assert_eq!(l.pair_count("ada", A, T0 + 10), 0, "its own pair is cleared");
    assert_eq!(l.pair_count("ada", B, T0 + 10), PAIR_LIMIT - 1, "the other address's count stands");
    assert_eq!(l.account_count("ada", T0 + 10), 2 * (PAIR_LIMIT - 1), "the all-address count stands");
    // A after the reset takes 5 fresh failures again.
    let f = fail_n(&mut l, "ada", A, PAIR_LIMIT - 1, T0 + 20);
    assert!(f.refused_now.is_none());
    // B's fifth locks B.
    let f = l.record_failure("ada", B, false, T0 + 30);
    assert_eq!(f.refused_now.map(|r| r.counter), Some(Counter::Pair));
}

#[test]
fn unlock_clears_every_pair_and_the_account_count() {
    let mut l = DoorLedger::default();
    fail_n(&mut l, "ada", A, PAIR_LIMIT, T0);
    for i in 0..ACCOUNT_LIMIT {
        l.record_failure("ada", &format!("192.0.2.{i}"), false, T0 + i as i64);
    }
    assert!(l.account_lock_secs("ada", T0 + 30).is_some());
    assert!(l.clear_account("ada"));
    assert_eq!(l.account_lock_secs("ada", T0 + 30), None);
    assert_eq!(l.check("ada", A, false, T0 + 30), None);
    assert_eq!(l.account_count("ada", T0 + 30), 0);
    assert!(!l.clear_account("ada"), "nothing left");
}

/// S5: an unlock or a revoke moves the account's known-device epoch on;
/// other accounts keep theirs; a failure or a success never moves it.
#[test]
fn unlock_and_revoke_move_the_known_device_epoch_on() {
    let mut l = DoorLedger::default();
    assert_eq!(l.device_epoch("ada"), 0);
    fail_n(&mut l, "ada", A, PAIR_LIMIT, T0);
    l.record_success("ada", B);
    assert_eq!(l.device_epoch("ada"), 0, "sign-in tries never move it");
    l.clear_account("ada");
    assert_eq!(l.device_epoch("ada"), 1, "an unlock moves it");
    l.revoke_devices("ada");
    assert_eq!(l.device_epoch("ada"), 2, "a password change or removal moves it");
    assert_eq!(l.device_epoch("bob"), 0, "another account keeps its own");
    // The trim never forgets an epoch (an old cookie must not come back).
    for i in 0..50 {
        l.record_failure(&format!("junk{i}"), NO_ADDRESS, false, T0 + WINDOW_SECS * 200);
    }
    assert_eq!(l.device_epoch("ada"), 2);
}

#[test]
fn a_repeat_lock_within_a_day_doubles_up_to_four_hours() {
    let mut l = DoorLedger::default();
    let mut at = T0;
    let mut seen = Vec::new();
    for _ in 0..7 {
        let f = fail_n(&mut l, "ada", A, PAIR_LIMIT, at);
        let lock = f.locks.iter().find(|k| k.counter == Counter::Pair).copied().expect("a pair lock");
        seen.push(lock.lock_secs);
        at += lock.lock_secs + 10;
    }
    assert_eq!(seen, vec![LOCK_SECS, 2 * LOCK_SECS, 4 * LOCK_SECS, 8 * LOCK_SECS, MAX_LOCK_SECS, MAX_LOCK_SECS, MAX_LOCK_SECS]);
    assert_eq!(MAX_LOCK_SECS, 16 * LOCK_SECS);
    // A day after the last lock, it starts again at 15 minutes.
    let f = fail_n(&mut l, "ada", A, PAIR_LIMIT, at + REPEAT_SECS);
    assert_eq!(f.locks.iter().find(|k| k.counter == Counter::Pair).map(|k| k.lock_secs), Some(LOCK_SECS));
}

#[test]
fn a_locked_attempt_does_not_extend_the_lock() {
    let mut l = DoorLedger::default();
    fail_n(&mut l, "ada", A, PAIR_LIMIT, T0);
    let before = l.check("ada", A, false, T0 + 100).expect("locked").retry_after_secs;
    for i in 0..10 {
        l.record_failure("ada", A, false, T0 + 100 + i);
    }
    let after = l.check("ada", A, false, T0 + 100).expect("locked").retry_after_secs;
    assert_eq!(before, after);
}

#[test]
fn an_unknown_name_counts_and_locks_exactly_like_a_real_one() {
    // The ledger has no idea which names are real: the same calls give
    // the same answers, waits and locks.
    let mut real = DoorLedger::default();
    let mut ghost = DoorLedger::default();
    for i in 0..PAIR_LIMIT {
        let r = real.record_failure("ada", A, false, T0 + i as i64);
        let g = ghost.record_failure("nobody-here", A, false, T0 + i as i64);
        assert_eq!(r, g, "try {i}");
    }
    assert_eq!(real.check("ada", A, false, T0 + 9), ghost.check("nobody-here", A, false, T0 + 9));
}

#[test]
fn ipv6_counts_per_64_and_mapped_ipv4_as_ipv4() {
    assert_eq!(client_key(Some("2001:db8:1:2:aaaa::1")), "2001:db8:1:2::/64");
    assert_eq!(client_key(Some("2001:db8:1:2:bbbb:cccc:dddd:eeee")), "2001:db8:1:2::/64");
    assert_ne!(client_key(Some("2001:db8:1:3::1")), "2001:db8:1:2::/64");
    assert_eq!(client_key(Some("::ffff:198.51.100.7")), A);
    assert_eq!(client_key(Some(" 198.51.100.7 ")), A);
    assert_eq!(client_key(None), NO_ADDRESS);
    assert_eq!(client_key(Some("")), NO_ADDRESS);
    assert_eq!(client_key(Some("-")), NO_ADDRESS);
    // Rotating the low 64 bits gets no fresh pairs.
    let mut l = DoorLedger::default();
    for i in 0..PAIR_LIMIT {
        l.record_failure("ada", &client_key(Some(&format!("2001:db8:1:2::{:x}", i + 1))), false, T0 + i as i64);
    }
    assert!(l.check("ada", &client_key(Some("2001:db8:1:2::ffff")), false, T0 + 9).is_some());
}

#[test]
fn ip_classes_name_the_kind_of_client() {
    assert_eq!(ip_class(NO_ADDRESS), "none");
    assert_eq!(ip_class(A), "ipv4");
    assert_eq!(ip_class(&client_key(Some("2001:db8::1"))), "ipv6-64");
    assert_eq!(ip_class("app:svc-a/198.51.100.7"), "app-visitor");
}

#[test]
fn the_wait_message_rounds_up_to_whole_minutes() {
    assert_eq!(wait_message(1), "Too many tries. Try again in 1 minute.");
    assert_eq!(wait_message(60), "Too many tries. Try again in 1 minute.");
    assert_eq!(wait_message(61), "Too many tries. Try again in 2 minutes.");
    assert_eq!(wait_message(LOCK_SECS), "Too many tries. Try again in 15 minutes.");
    assert_eq!(wait_message(0), "Too many tries. Try again in 1 minute.");
}

#[test]
fn the_policy_line_states_the_numbers() {
    let line = policy_line();
    for needle in ["5 wrong passwords in 15 minutes", "15 minutes", "20 from anywhere", "30 days", "30 from one address", "60 minutes", "4 hours"] {
        assert!(line.contains(needle), "{needle:?} missing from {line}");
    }
}

#[test]
fn tables_stay_bounded_and_never_drop_a_live_lock() {
    let mut l = DoorLedger::default();
    fail_n(&mut l, "victim", A, PAIR_LIMIT, T0);
    for i in 0..TABLE_CAP + 50 {
        l.record_failure(&format!("junk{i}"), NO_ADDRESS, false, T0 + 10);
    }
    assert!(l.accounts.len() <= TABLE_CAP, "{}", l.accounts.len());
    assert!(l.pairs.len() <= TABLE_CAP, "{}", l.pairs.len());
    assert!(l.check("victim", A, false, T0 + 20).is_some(), "the live lock survived the flood");
}

// ── the stored ledger, the audit rows ────────────────────────────────

fn audit_rows() -> Vec<serde_json::Value> {
    crate::auth_audit::read_all().expect("read the audit log")
}

#[test]
fn the_stored_ledger_locks_audits_and_unlocks() {
    let _home = crate::test_env::TempHome::new();
    let a = Attempt { door: Door::Connect, account: "ada", known_account: true, client: A, known_device: false };
    for _ in 0..PAIR_LIMIT - 1 {
        assert!(gate(&a).is_ok());
        let f = record(&a, false).expect("counted");
        assert!(f.locks.is_empty());
    }
    let f = record(&a, false).expect("counted");
    assert_eq!(f.refused_now.map(|r| r.counter), Some(Counter::Pair));
    let r = gate(&a).expect_err("refused after the lock");
    assert!(r.retry_after_secs > 0 && r.retry_after_secs <= LOCK_SECS, "{r:?}");
    assert!(account_lock_secs(Door::Connect, "ada").is_some());
    assert!(account_lock_secs(Door::App, "ada").is_none(), "doors keep their own ledgers");
    let rows = audit_rows();
    let lock = rows.iter().find(|r| r["event"] == "signin-lock").expect("a lock row");
    assert_eq!(lock["user"], "ada");
    assert_eq!(lock["ip"], A);
    assert_eq!(lock["detail"]["counter"], "pair");
    assert_eq!(lock["detail"]["lockSecs"], LOCK_SECS);
    assert_eq!(lock["detail"]["count"], PAIR_LIMIT);
    assert_eq!(lock["detail"]["ipClass"], "ipv4");
    let refused = rows.iter().find(|r| r["event"] == "signin-refused").expect("a refusal row");
    assert_eq!(refused["detail"]["counter"], "pair");
    assert!(clear_account(Door::Connect, "ada").expect("unlock"));
    assert!(gate(&a).is_ok(), "unlocked");
    // The file is owner-only.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(store_path()).expect("ledger file").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
}

#[test]
fn audit_rows_never_name_an_unknown_login_and_never_hold_a_password() {
    let _home = crate::test_env::TempHome::new();
    let secret = "correct-horse-battery-staple-9";
    let a = Attempt { door: Door::App, account: "typed-ghost-name", known_account: false, client: B, known_device: false };
    for _ in 0..PAIR_LIMIT + 1 {
        let _ = gate(&a);
        let _ = record(&a, false);
    }
    let text = std::fs::read_to_string(crate::auth_audit::path()).expect("audit file");
    assert!(text.contains("signin-lock"), "{text}");
    assert!(text.contains("signin-refused"), "{text}");
    assert!(!text.contains("typed-ghost-name"), "an unknown name is written as unknown: {text}");
    assert!(!text.contains(secret), "{text}");
    for row in audit_rows().iter().filter(|r| r["event"] == "signin-lock" || r["event"] == "signin-refused") {
        assert_eq!(row["user"], crate::auth_audit::UNKNOWN_USERNAME, "{row}");
        assert!(row.get("password").is_none(), "{row}");
    }
}

#[test]
fn an_unreadable_ledger_lets_the_password_check_decide() {
    let _home = crate::test_env::TempHome::new();
    std::fs::create_dir_all(store_path().parent().expect("dir")).expect("mkdir");
    std::fs::write(store_path(), b"{not json").expect("write junk");
    let a = Attempt { door: Door::Connect, account: "ada", known_account: true, client: A, known_device: false };
    assert!(gate(&a).is_ok());
    assert!(record(&a, false).is_none(), "the failure couldn't be stored, and says so");
}
