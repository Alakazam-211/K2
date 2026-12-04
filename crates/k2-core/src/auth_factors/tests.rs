//! F0 tests: RFC vectors, the step window and its edges, the replay guard
//! (in the check and in the store), recovery codes and their key's life,
//! and a locked store. Every test has its own in-memory secret store (with
//! a lock switch) and its own in-memory database. The vault adapter itself
//! is tested in the daemon (`vault::auth_factors`).

use std::cell::RefCell;

use rusqlite::Connection;

use super::secrets::MemSecrets;
use super::totp::{self, Reject};
use super::*;

const RFC_SEED: &[u8] = b"12345678901234567890";
/// A time at the start of a step plus 5 s.
const T0: i64 = (1_790_000_000 / 30) * 30 + 5;

thread_local! {
    /// Lines `log_event` wrote on this test's thread.
    pub(super) static EVENTS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn events() -> Vec<String> {
    EVENTS.with(|v| v.borrow().clone())
}

struct Env {
    secrets: MemSecrets,
    conn: Connection,
}

fn env(_tag: &str) -> Env {
    // One thread can run several tests (--test-threads=1): start clean.
    EVENTS.with(|v| v.borrow_mut().clear());
    Env { secrets: MemSecrets::default(), conn: crate::db::isolated_test_connection() }
}

fn alice() -> Subject {
    Subject::Connect { login_id: "login-alice".into() }
}

fn label() -> OtpLabel<'static> {
    OtpLabel { issuer: "Test (box.example)", account: "alice" }
}

fn seed_of(e: &Env, factor_id: &str) -> Vec<u8> {
    e.secrets.get(&format!("totp.{factor_id}")).expect("vault read").expect("seed present").to_vec()
}

/// Enrol alice and confirm with the code of T0's step; returns the seed.
fn enrolled(e: &Env) -> Vec<u8> {
    let en = begin_totp(&e.conn, &e.secrets, &alice(), &label(), T0).expect("begin");
    let seed = seed_of(e, &en.factor_id);
    let step = confirm_totp(&e.conn, &e.secrets, &alice(), &totp::code_for_step(&seed, totp::step_at(T0 as u64)), T0)
        .expect("confirm");
    assert_eq!(step, totp::step_at(T0 as u64));
    seed
}

// ── RFC vectors ──────────────────────────────────────────────────────

#[test]
fn rfc4226_hotp_vectors() {
    let want = [755224, 287082, 359152, 969429, 338314, 254676, 287922, 162583, 399871, 520489];
    for (counter, w) in want.iter().enumerate() {
        assert_eq!(totp::hotp(RFC_SEED, counter as u64), *w, "HOTP counter {counter}");
    }
}

#[test]
fn rfc6238_sha1_vectors() {
    // RFC 6238 Appendix B, SHA-1, 8 digits; our 6-digit code is the last six.
    let vectors: [(u64, u32); 6] = [
        (59, 94287082),
        (1111111109, 7081804),
        (1111111111, 14050471),
        (1234567890, 89005924),
        (2000000000, 69279037),
        (20000000000, 65353130),
    ];
    for (t, want8) in vectors {
        let step = totp::step_at(t);
        assert_eq!(totp::truncated(RFC_SEED, step) % 100_000_000, want8, "T={t}");
        assert_eq!(totp::code_for_step(RFC_SEED, step), format!("{:06}", want8 % 1_000_000), "T={t}");
        assert_eq!(totp::check(RFC_SEED, &format!("{:06}", want8 % 1_000_000), t), Ok(step), "T={t}");
    }
}

#[test]
fn base32_matches_rfc4648_without_padding() {
    for (input, want) in
        [("", ""), ("f", "MY"), ("fo", "MZXQ"), ("foo", "MZXW6"), ("foob", "MZXW6YQ"), ("fooba", "MZXW6YTB"), ("foobar", "MZXW6YTBOI")]
    {
        assert_eq!(totp::base32(input.as_bytes()), want, "{input:?}");
    }
}

#[test]
fn otpauth_uri_carries_the_seed_issuer_and_parameters() {
    let uri = totp::otpauth_uri("Prod (a.example)", "alice b", RFC_SEED);
    assert_eq!(
        uri,
        "otpauth://totp/Prod%20%28a.example%29:alice%20b?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Prod%20%28a.example%29&algorithm=SHA1&digits=6&period=30"
    );
    assert!(otp_issuer("box.example").ends_with(" (box.example)"));
    assert!(otp_issuer("box.example").starts_with(crate::brand::PRODUCT_NAME));
}

// ── the window and its edges ─────────────────────────────────────────

#[test]
fn window_is_one_step_either_side_and_no_more() {
    let now = T0 as u64;
    let s = totp::step_at(now);
    for (offset, ok) in [(-2i64, false), (-1, true), (0, true), (1, true), (2, false)] {
        let step = (s as i64 + offset) as u64;
        let got = totp::check(RFC_SEED, &totp::code_for_step(RFC_SEED, step), now);
        if ok {
            assert_eq!(got, Ok(step), "offset {offset}");
        } else {
            assert_eq!(got, Err(Reject::Wrong), "offset {offset}");
        }
    }
}

#[test]
fn window_edges_at_the_step_boundary() {
    let boundary = (T0 as u64 / 30 + 10) * 30; // the first second of a step
    let s = totp::step_at(boundary);
    // At the boundary the step before is still in the window, two before isn't.
    assert_eq!(totp::check(RFC_SEED, &totp::code_for_step(RFC_SEED, s - 1), boundary), Ok(s - 1));
    assert_eq!(totp::check(RFC_SEED, &totp::code_for_step(RFC_SEED, s - 2), boundary), Err(Reject::Wrong));
    // One second earlier, s + 1 is two steps ahead.
    assert_eq!(totp::check(RFC_SEED, &totp::code_for_step(RFC_SEED, s + 1), boundary - 1), Err(Reject::Wrong));
    assert_eq!(totp::check(RFC_SEED, &totp::code_for_step(RFC_SEED, s), boundary - 1), Ok(s));
    // Step 0: no step before it to underflow into.
    assert_eq!(totp::check(RFC_SEED, &totp::code_for_step(RFC_SEED, 0), 1), Ok(0));
}

#[test]
fn malformed_codes_are_refused_and_spaces_are_allowed() {
    let now = T0 as u64;
    let good = totp::code_for_step(RFC_SEED, totp::step_at(now));
    for bad in ["", "12345", "1234567", "12a456", "１２３４５６", "-12345"] {
        assert_eq!(totp::check(RFC_SEED, bad, now), Err(Reject::Malformed), "{bad:?}");
    }
    let spaced = format!("{} {}", &good[..3], &good[3..]);
    assert!(totp::check(RFC_SEED, &spaced, now).is_ok());
    // A right-shaped wrong code.
    let wrong = if good == "000000" { "000001" } else { "000000" };
    let wrong_ok = (0..3).any(|d| totp::code_for_step(RFC_SEED, totp::step_at(now) + d - 1) == wrong);
    if !wrong_ok {
        assert_eq!(totp::check(RFC_SEED, wrong, now), Err(Reject::Wrong));
    }
}

#[test]
fn replay_guard_needs_a_later_step() {
    let now = T0 as u64;
    let s = totp::step_at(now);
    let code = totp::code_for_step(RFC_SEED, s);
    assert_eq!(totp::accept(RFC_SEED, &code, now, None), Ok(s));
    assert_eq!(totp::accept(RFC_SEED, &code, now, Some(s - 1)), Ok(s));
    assert_eq!(totp::accept(RFC_SEED, &code, now, Some(s)), Err(Reject::Replayed), "the same step again");
    let older = totp::code_for_step(RFC_SEED, s - 1);
    assert_eq!(totp::accept(RFC_SEED, &older, now, Some(s)), Err(Reject::Replayed), "an older step after a newer one");
}

// ── enrolment and verify, through the vault and k2.db ────────────────

#[test]
fn enrol_confirm_verify_and_replay_through_the_store() {
    let e = env("af-flow");
    let seed = enrolled(&e);
    let s0 = totp::step_at(T0 as u64);
    // The confirming code can't be used again.
    let again = verify_totp(&e.conn, &e.secrets, &alice(), &totp::code_for_step(&seed, s0), T0 + 1);
    assert_eq!(again, Err(FactorError::Replayed));
    // The next step's code passes once.
    let t1 = T0 + 30;
    let c1 = totp::code_for_step(&seed, s0 + 1);
    assert_eq!(verify_totp(&e.conn, &e.secrets, &alice(), &c1, t1), Ok(s0 + 1));
    assert_eq!(verify_totp(&e.conn, &e.secrets, &alice(), &c1, t1 + 5), Err(FactorError::Replayed));
    // A wrong code is a failed attempt; so are replays and junk.
    let wrong = (0..1_000_000u32).map(|n| format!("{n:06}")).find(|c| {
        (0..3).all(|d| totp::code_for_step(&seed, s0 + 1 + d - 1) != *c)
    });
    let wrong = wrong.expect("some code is wrong");
    let err = verify_totp(&e.conn, &e.secrets, &alice(), &wrong, t1).expect_err("wrong code");
    assert_eq!(err, FactorError::WrongCode);
    for f in [FactorError::WrongCode, FactorError::Replayed, FactorError::Malformed] {
        assert!(f.is_failed_attempt(), "{f:?}");
    }
    for f in [FactorError::VaultLocked, FactorError::NotEnrolled, FactorError::Corrupt("x".into())] {
        assert!(!f.is_failed_attempt(), "{f:?}");
    }
    let sum = summary(&e.conn, &alice()).expect("summary");
    assert_eq!(sum.totp_enrolled_at, Some(T0));
    assert_eq!(sum.totp_last_used_at, Some(t1));
    assert!(!sum.totp_pending);
}

/// The store's own guard: a step write that isn't later than the stored
/// one changes nothing (two sign-ins racing with one code).
#[test]
fn the_stored_step_only_moves_forward() {
    let e = env("af-race");
    let _ = enrolled(&e);
    let s0 = totp::step_at(T0 as u64);
    let id: String = e
        .conn
        .query_row("SELECT id FROM auth_factors WHERE status = 'active'", [], |r| r.get(0))
        .expect("active row");
    assert_eq!(record_step(&e.conn, &id, s0, T0), Err(FactorError::Replayed), "the confirming step again");
    assert_eq!(record_step(&e.conn, &id, s0 - 1, T0), Err(FactorError::Replayed), "an older step");
    assert_eq!(record_step(&e.conn, &id, s0 + 1, T0 + 30), Ok(()));
    assert_eq!(record_step(&e.conn, &id, s0 + 1, T0 + 31), Err(FactorError::Replayed), "the racing twin");
}

#[test]
fn seeds_never_reach_the_database() {
    let e = env("af-nodb");
    let en = begin_totp(&e.conn, &e.secrets, &alice(), &label(), T0).expect("begin");
    let seed = seed_of(&e, &en.factor_id);
    assert_eq!(seed.len(), totp::SEED_BYTES);
    let b32 = totp::base32(&seed);
    assert_eq!(&*en.secret_base32, &b32);
    assert!(en.otpauth_uri.contains(&b32));
    let hex: String = seed.iter().map(|b| format!("{b:02x}")).collect();
    let dump: String = {
        let mut st = e.conn.prepare("SELECT * FROM auth_factors").expect("prepare");
        let n = st.column_count();
        let rows = st
            .query_map([], |r| {
                let mut out = String::new();
                for i in 0..n {
                    let v: rusqlite::types::Value = r.get(i)?;
                    out.push_str(&format!("{v:?}|"));
                }
                Ok(out)
            })
            .expect("query");
        rows.collect::<Result<Vec<_>, _>>().expect("rows").join("\n")
    };
    assert!(dump.contains(&format!("totp.{}", en.factor_id)), "the row names its vault entry: {dump}");
    assert!(!dump.contains(&b32) && !dump.to_lowercase().contains(&hex), "the seed is in k2.db: {dump}");
    assert!(!format!("{en:?}").contains(&b32), "Debug shows the seed");
    // The recovery-code table holds digests and key ids, never a code or
    // the key.
    let codes = issue_recovery_codes(&e.conn, &e.secrets, &alice(), T0).expect("codes");
    let key = e.secrets.get(secrets::RECOVERY_KEY).expect("read").expect("key");
    let key_hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let rows: Vec<(String, String)> = {
        let mut st = e.conn.prepare("SELECT digest, key_id FROM auth_recovery_codes").expect("prepare");
        let r = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).expect("query");
        r.collect::<Result<_, _>>().expect("rows")
    };
    assert_eq!(rows.len(), recovery::CODES_PER_SET);
    for (d, k) in &rows {
        assert_eq!(k, &recovery::key_id(&key), "each digest names its key");
        assert!(!d.contains(&key_hex) && !k.contains(&key_hex), "the key is in k2.db");
        for c in &codes.0 {
            let n = recovery::normalize(c).expect("normalize");
            assert!(!d.contains(n.as_str()) && !k.contains(n.as_str()), "a code is in k2.db");
        }
    }
}

#[test]
fn confirm_needs_the_right_code_in_time_and_replaces_the_old_factor() {
    let e = env("af-confirm");
    let old_seed = enrolled(&e);
    let en = begin_totp(&e.conn, &e.secrets, &alice(), &label(), T0 + 100).expect("begin again");
    let new_seed = seed_of(&e, &en.factor_id);
    let s = totp::step_at((T0 + 100) as u64);
    // The old factor still works while the new one is pending.
    assert_eq!(verify_totp(&e.conn, &e.secrets, &alice(), &totp::code_for_step(&old_seed, s), T0 + 100), Ok(s));
    // A code from the old seed doesn't confirm the new one.
    let old_code = totp::code_for_step(&old_seed, s + 1);
    if (0..3).all(|d| totp::code_for_step(&new_seed, s + d) != old_code) {
        assert_eq!(confirm_totp(&e.conn, &e.secrets, &alice(), &old_code, T0 + 130), Err(FactorError::WrongCode));
    }
    // Too late.
    let late = T0 + 100 + PENDING_TTL_SECS + 1;
    let late_code = totp::code_for_step(&new_seed, totp::step_at(late as u64));
    assert_eq!(confirm_totp(&e.conn, &e.secrets, &alice(), &late_code, late), Err(FactorError::EnrolmentExpired));
    // In time: the new factor replaces the old, whose seed is destroyed.
    let old_id: String =
        e.conn.query_row("SELECT id FROM auth_factors WHERE status = 'active'", [], |r| r.get(0)).expect("old");
    let t = T0 + 160;
    confirm_totp(&e.conn, &e.secrets, &alice(), &totp::code_for_step(&new_seed, totp::step_at(t as u64)), t)
        .expect("confirm");
    assert_eq!(e.secrets.get(&format!("totp.{old_id}")).expect("read"), None, "old seed destroyed");
    let n: i64 = e.conn.query_row("SELECT COUNT(*) FROM auth_factors", [], |r| r.get(0)).expect("count");
    assert_eq!(n, 1);
    let t2 = t + 30;
    let new_code = totp::code_for_step(&new_seed, totp::step_at(t2 as u64));
    assert_eq!(verify_totp(&e.conn, &e.secrets, &alice(), &new_code, t2), Ok(totp::step_at(t2 as u64)));
}

#[test]
fn nothing_enrolled_and_bad_subjects() {
    let e = env("af-none");
    assert_eq!(verify_totp(&e.conn, &e.secrets, &alice(), "123456", T0), Err(FactorError::NotEnrolled));
    assert_eq!(confirm_totp(&e.conn, &e.secrets, &alice(), "123456", T0), Err(FactorError::NotEnrolled));
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), "abcde-fghjk", T0), Err(FactorError::NotEnrolled));
    for bad in [
        Subject::Connect { login_id: "".into() },
        Subject::Connect { login_id: "a\0b".into() },
        Subject::Connect { login_id: "x".repeat(257) },
        Subject::AppUser { service_id: "".into(), principal_id: "p".into() },
    ] {
        assert_eq!(verify_totp(&e.conn, &e.secrets, &bad, "123456", T0), Err(FactorError::BadSubject), "{bad:?}");
        assert_eq!(
            begin_totp(&e.conn, &e.secrets, &bad, &label(), T0).map(|_| ()),
            Err(FactorError::BadSubject),
            "{bad:?}"
        );
    }
}

#[test]
fn connect_and_app_user_with_one_id_are_different_subjects() {
    let e = env("af-subjects");
    let _ = enrolled(&e);
    let app = Subject::AppUser { service_id: "gw:38601".into(), principal_id: "login-alice".into() };
    assert_eq!(verify_totp(&e.conn, &e.secrets, &app, "123456", T0), Err(FactorError::NotEnrolled));
    let codes = issue_recovery_codes(&e.conn, &e.secrets, &alice(), T0).expect("codes");
    assert_eq!(
        use_recovery_code(&e.conn, &e.secrets, &app, &codes.0[0], T0),
        Err(FactorError::NotEnrolled),
        "the App user has no codes"
    );
    let _ = issue_recovery_codes(&e.conn, &e.secrets, &app, T0).expect("app codes");
    assert_eq!(
        use_recovery_code(&e.conn, &e.secrets, &app, &codes.0[0], T0),
        Err(FactorError::WrongCode),
        "alice's code is not the App user's"
    );
}

// ── a locked vault fails closed ──────────────────────────────────────

#[test]
fn a_locked_vault_fails_every_check_closed() {
    let e = env("af-locked");
    let seed = enrolled(&e);
    let codes = issue_recovery_codes(&e.conn, &e.secrets, &alice(), T0).expect("codes");
    e.secrets.set_locked(true);
    let t = T0 + 30;
    let right = totp::code_for_step(&seed, totp::step_at(t as u64));
    assert_eq!(verify_totp(&e.conn, &e.secrets, &alice(), &right, t), Err(FactorError::VaultLocked));
    assert_eq!(
        verify_second_step(&e.conn, &e.secrets, &alice(), &right, t),
        Err(FactorError::VaultLocked),
        "the one entry point too"
    );
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), &codes.0[0], t), Err(FactorError::VaultLocked));
    assert_eq!(begin_totp(&e.conn, &e.secrets, &alice(), &label(), t).map(|_| ()), Err(FactorError::VaultLocked));
    assert_eq!(issue_recovery_codes(&e.conn, &e.secrets, &alice(), t).map(|_| ()), Err(FactorError::VaultLocked));
    assert_eq!(remove_all(&e.conn, &e.secrets, &alice()), Err(FactorError::VaultLocked));
    // Nothing was spent or removed while locked.
    let sum = summary(&e.conn, &alice()).expect("summary needs no vault");
    assert_eq!(sum.recovery_codes_left, 10);
    assert!(sum.totp_enrolled_at.is_some());
    // Unlocked again, the same code passes (its step was never recorded).
    e.secrets.set_locked(false);
    assert_eq!(verify_totp(&e.conn, &e.secrets, &alice(), &right, t), Ok(totp::step_at(t as u64)));
}

#[test]
fn a_missing_seed_is_corrupt_not_a_pass() {
    let e = env("af-corrupt");
    let seed = enrolled(&e);
    let r: String = e.conn.query_row("SELECT secret_ref FROM auth_factors", [], |r| r.get(0)).expect("ref");
    e.secrets.destroy(&r).expect("destroy");
    let t = T0 + 30;
    let right = totp::code_for_step(&seed, totp::step_at(t as u64));
    assert!(matches!(verify_totp(&e.conn, &e.secrets, &alice(), &right, t), Err(FactorError::Corrupt(_))));
    // A row that names an entry outside its engine prefix is refused too.
    e.conn.execute("UPDATE auth_factors SET secret_ref = 'recovery-key'", []).expect("update");
    assert!(matches!(verify_totp(&e.conn, &e.secrets, &alice(), &right, t), Err(FactorError::Corrupt(_))));
}

// ── recovery codes ───────────────────────────────────────────────────

#[test]
fn recovery_codes_are_single_use_and_hashed_at_rest() {
    let e = env("af-recovery");
    let codes = issue_recovery_codes(&e.conn, &e.secrets, &alice(), T0).expect("codes");
    assert_eq!(codes.0.len(), recovery::CODES_PER_SET);
    let mut seen = std::collections::HashSet::new();
    for c in &codes.0 {
        assert_eq!(c.len(), 11, "{}", c.as_str());
        assert_eq!(c.as_bytes()[5], b'-');
        assert!(seen.insert(c.to_string()), "codes repeat");
    }
    assert!(!format!("{codes:?}").contains(codes.0[0].as_str()), "Debug shows a code");
    // At rest: digests only, none of them a plain SHA-256 of a code.
    let digests: Vec<String> = {
        let mut st = e.conn.prepare("SELECT digest FROM auth_recovery_codes").expect("prepare");
        let rows = st.query_map([], |r| r.get(0)).expect("query");
        rows.collect::<Result<_, _>>().expect("rows")
    };
    assert_eq!(digests.len(), 10);
    for c in &codes.0 {
        let norm = recovery::normalize(c).expect("normal");
        let plain: String = {
            use sha2::Digest as _;
            sha2::Sha256::digest(norm.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
        };
        assert!(!digests.iter().any(|d| d.contains(norm.as_str()) || *d == plain), "a code is readable at rest");
    }
    // One use each.
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), &codes.0[3], T0), Ok(9));
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), &codes.0[3], T0 + 1), Err(FactorError::WrongCode));
    // Typed loosely: upper case, no dash, spaces.
    let loose = codes.0[4].replace('-', " ").to_uppercase();
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), &loose, T0), Ok(8));
    // A made-up code of the right shape, and junk.
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), "zzzzz-zzzzz", T0), Err(FactorError::WrongCode));
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), "zzzzz", T0), Err(FactorError::Malformed));
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), "uuuuu-uuuuu", T0), Err(FactorError::Malformed));
    // A new set replaces the old: an unused old code stops working.
    let fresh = issue_recovery_codes(&e.conn, &e.secrets, &alice(), T0 + 2).expect("again");
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), &codes.0[5], T0 + 3), Err(FactorError::WrongCode));
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), &fresh.0[5], T0 + 3), Ok(9));
}

/// A digest depends on the key and on the subject, not only the code.
#[test]
fn recovery_digest_binds_the_key_and_the_subject() {
    let app = Subject::AppUser { service_id: "gw:38601".into(), principal_id: "login-alice".into() };
    let k1 = [1u8; recovery::KEY_BYTES];
    let k2 = [2u8; recovery::KEY_BYTES];
    let d = recovery::digest(&k1, &alice(), "abcdefghj1");
    assert_eq!(d.len(), 64);
    assert_eq!(d, recovery::digest(&k1, &alice(), "abcdefghj1"), "stable");
    assert_ne!(d, recovery::digest(&k2, &alice(), "abcdefghj1"), "another key");
    assert_ne!(d, recovery::digest(&k1, &app, "abcdefghj1"), "another subject");
    assert_ne!(d, recovery::digest(&k1, &alice(), "abcdefghj2"), "another code");
}

#[test]
fn a_key_id_is_a_stable_fingerprint() {
    let k1 = [1u8; recovery::KEY_BYTES];
    let id = recovery::key_id(&k1);
    assert_eq!(id.len(), 16);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(id, recovery::key_id(&k1));
    assert_ne!(id, recovery::key_id(&[2u8; recovery::KEY_BYTES]));
}

/// The key's life: the first key is made quietly; a key made while codes
/// from another key exist is logged; those codes answer `Corrupt` (not a
/// failed attempt) and their owner needs a new set; a new set works.
#[test]
fn codes_from_another_key_are_corrupt_and_need_a_new_set() {
    let e = env("af-rotate");
    let bob = Subject::Connect { login_id: "login-bob".into() };
    let old_alice = issue_recovery_codes(&e.conn, &e.secrets, &alice(), T0).expect("alice");
    issue_recovery_codes(&e.conn, &e.secrets, &bob, T0).expect("bob");
    assert!(events().is_empty(), "the first key is made quietly: {:?}", events());
    assert_eq!(recovery_codes_need_reissue(&e.conn, &e.secrets, &alice()), Ok(false));
    // The key goes (rotation, or a vault restored without it).
    e.secrets.destroy(secrets::RECOVERY_KEY).expect("destroy");
    assert!(
        matches!(use_recovery_code(&e.conn, &e.secrets, &alice(), &old_alice.0[0], T0 + 1), Err(FactorError::Corrupt(_))),
        "codes with no key"
    );
    assert_eq!(recovery_codes_need_reissue(&e.conn, &e.secrets, &alice()), Ok(true), "no key: a new set is needed");
    // Bob gets a new set: a new key, logged, naming what still carries the old one.
    let bob_new = issue_recovery_codes(&e.conn, &e.secrets, &bob, T0 + 2).expect("bob again");
    let ev = events();
    assert_eq!(ev.len(), 1, "{ev:?}");
    assert!(ev[0].contains("20 code(s) of 2 sign-in(s)"), "{}", ev[0]);
    let new_id = recovery::key_id(&e.secrets.get(secrets::RECOVERY_KEY).expect("read").expect("key"));
    assert!(ev[0].contains(&new_id), "the event names the new key");
    // Alice's old code: Corrupt under the new key, never counted.
    let r = use_recovery_code(&e.conn, &e.secrets, &alice(), &old_alice.0[1], T0 + 3);
    assert!(matches!(&r, Err(FactorError::Corrupt(_))), "{r:?}");
    assert!(!r.as_ref().err().is_some_and(FactorError::is_failed_attempt), "a key mismatch is not a failed attempt");
    // A made-up code for her is the same answer: the codes can't be checked.
    assert!(matches!(use_recovery_code(&e.conn, &e.secrets, &alice(), "zzzzz-zzzzz", T0 + 3), Err(FactorError::Corrupt(_))));
    assert_eq!(recovery_codes_need_reissue(&e.conn, &e.secrets, &alice()), Ok(true));
    assert_eq!(recovery_codes_need_reissue(&e.conn, &e.secrets, &bob), Ok(false));
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &bob, &bob_new.0[0], T0 + 3), Ok(9));
    // Her new set works and clears the flag; one key event only.
    let fresh = issue_recovery_codes(&e.conn, &e.secrets, &alice(), T0 + 4).expect("alice again");
    assert_eq!(use_recovery_code(&e.conn, &e.secrets, &alice(), &fresh.0[0], T0 + 5), Ok(9));
    assert_eq!(recovery_codes_need_reissue(&e.conn, &e.secrets, &alice()), Ok(false));
    assert_eq!(events().len(), 1);
    // Locked: the check can't be made.
    e.secrets.set_locked(true);
    assert_eq!(recovery_codes_need_reissue(&e.conn, &e.secrets, &alice()), Err(FactorError::VaultLocked));
}

#[test]
fn recovery_normalize_reads_lookalikes() {
    assert_eq!(recovery::normalize("ABCDE-FGHJ1").map(|s| s.to_string()), Some("abcdefghj1".into()));
    assert_eq!(recovery::normalize("abcde fghjI").map(|s| s.to_string()), Some("abcdefghj1".into()));
    assert_eq!(recovery::normalize("abcde-fghjO").map(|s| s.to_string()), Some("abcdefghj0".into()));
    assert_eq!(recovery::normalize("abcde-fghjk-x").map(|s| s.to_string()), None);
    assert_eq!(recovery::normalize("abcde-fghé1").map(|s| s.to_string()), None);
}

#[test]
fn the_one_entry_point_routes_by_shape() {
    let e = env("af-entry");
    let seed = enrolled(&e);
    let codes = issue_recovery_codes(&e.conn, &e.secrets, &alice(), T0).expect("codes");
    let t = T0 + 30;
    let s = totp::step_at(t as u64);
    assert_eq!(
        verify_second_step(&e.conn, &e.secrets, &alice(), &totp::code_for_step(&seed, s), t),
        Ok(Passed::Totp { step: s })
    );
    assert_eq!(verify_second_step(&e.conn, &e.secrets, &alice(), &codes.0[0], t), Ok(Passed::Recovery { left: 9 }));
    assert_eq!(verify_second_step(&e.conn, &e.secrets, &alice(), "hello", t), Err(FactorError::Malformed));
    assert_eq!(verify_second_step(&e.conn, &e.secrets, &alice(), &codes.0[0], t), Err(FactorError::WrongCode));
}

#[test]
fn remove_all_destroys_seeds_and_rows() {
    let e = env("af-remove");
    let seed = enrolled(&e);
    let _ = issue_recovery_codes(&e.conn, &e.secrets, &alice(), T0).expect("codes");
    let r: String = e.conn.query_row("SELECT secret_ref FROM auth_factors", [], |r| r.get(0)).expect("ref");
    remove_all(&e.conn, &e.secrets, &alice()).expect("remove");
    assert_eq!(e.secrets.get(&r).expect("read"), None, "seed destroyed");
    let sum = summary(&e.conn, &alice()).expect("summary");
    assert_eq!(sum, Summary { totp_enrolled_at: None, totp_last_used_at: None, totp_pending: false, recovery_codes_left: 0 });
    let t = T0 + 30;
    assert_eq!(
        verify_totp(&e.conn, &e.secrets, &alice(), &totp::code_for_step(&seed, totp::step_at(t as u64)), t),
        Err(FactorError::NotEnrolled)
    );
}

#[test]
fn error_words_carry_no_code() {
    for f in [FactorError::WrongCode, FactorError::Replayed, FactorError::VaultLocked, FactorError::Malformed] {
        let s = f.to_string();
        assert!(!s.chars().any(|c| c.is_ascii_digit()), "{s}");
    }
}
