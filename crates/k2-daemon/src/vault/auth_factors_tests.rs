//! The vault adapter for second-step factors: round trips, the entries'
//! shape (system, delivery none), a vault that isn't open, and the factor
//! logic end to end over a real (temp) vault. Each test opens its own temp
//! vault with the fake key store: no real key store, no `~/.k2`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use k2_core::auth_factors::{self as af, secrets, totp, FactorError, FactorSecrets, Subject};
use k2_vault::keystore::fake::FakeKeyStore;
use k2_vault::{KeyStore, LocalVault, VaultError};

use super::*;

struct Env {
    _dir: k2_vault::fsutil::TestDir,
    vault: Arc<LocalVault>,
    open: Arc<AtomicBool>,
    secrets: VaultFactorSecrets,
}

fn env(tag: &str) -> Env {
    let dir = k2_vault::fsutil::TestDir::new(tag);
    let ks = Arc::new(FakeKeyStore::new());
    let vault = Arc::new(
        LocalVault::open(
            dir.path().join("vault"),
            ks as Arc<dyn KeyStore>,
            k2_vault::OpenOptions { kdf: k2_vault::confirm::KdfCost::Floor },
        )
        .expect("open temp vault"),
    );
    let open = Arc::new(AtomicBool::new(true));
    let (v, o) = (vault.clone(), open.clone());
    let source: VaultSource = Arc::new(move || {
        if o.load(Ordering::SeqCst) {
            Ok(v.clone())
        } else {
            Err(VaultError::new("vault_locked", 423, "the vault is locked"))
        }
    });
    Env { _dir: dir, vault, open, secrets: VaultFactorSecrets::new(source) }
}

#[test]
fn put_get_destroy_round_trip() {
    let e = env("afv-round");
    assert_eq!(e.secrets.get("totp.abc"), Ok(None), "nothing there yet");
    e.secrets.put_new("totp.abc", &[7u8; 20]).expect("put");
    assert_eq!(e.secrets.get("totp.abc").expect("get").expect("present").as_slice(), &[7u8; 20]);
    assert!(matches!(e.secrets.put_new("totp.abc", &[8u8; 20]), Err(FactorError::Store(_))), "a name is written once");
    assert_eq!(e.secrets.get("totp.abc").expect("get").expect("present").as_slice(), &[7u8; 20], "the first value stands");
    e.secrets.destroy("totp.abc").expect("destroy");
    assert_eq!(e.secrets.get("totp.abc"), Ok(None), "destroyed reads as none");
    e.secrets.destroy("totp.abc").expect("destroying again is fine");
    e.secrets.destroy("totp.never").expect("destroying a missing name is fine");
}

#[test]
fn entries_are_system_secrets_no_one_can_be_given() {
    let e = env("afv-meta");
    for name in ["totp.f1", secrets::RECOVERY_KEY] {
        e.secrets.put_new(name, &[1u8; 32]).expect("put");
        let m = k2_vault::SecretStore::meta(
            &*e.vault,
            &k2_vault::Selector::system(k2_vault::Scope::engine(secrets::ENGINE), name),
            &k2_vault::Actor::System(secrets::ENGINE.into()),
        )
        .expect("meta");
        assert_eq!(m.namespace, k2_vault::Namespace::System, "{name}");
        assert_eq!(m.default_delivery, k2_vault::Delivery::None, "{name}");
        assert_eq!(m.delivery_ceiling, k2_vault::Delivery::None, "{name}");
    }
}

#[test]
fn a_vault_that_isnt_open_answers_locked() {
    let e = env("afv-locked");
    e.secrets.put_new("totp.x", &[1u8; 20]).expect("put");
    e.open.store(false, Ordering::SeqCst);
    assert_eq!(e.secrets.get("totp.x"), Err(FactorError::VaultLocked));
    assert_eq!(e.secrets.put_new("totp.y", &[1u8; 20]), Err(FactorError::VaultLocked));
    assert_eq!(e.secrets.destroy("totp.x"), Err(FactorError::VaultLocked));
    e.open.store(true, Ordering::SeqCst);
    assert!(e.secrets.get("totp.x").expect("get").is_some(), "nothing changed while locked");
}

/// The factor logic over the real vault: enrol, confirm, verify, replay,
/// recovery codes, and the seed never in k2.db.
#[test]
fn the_factor_logic_runs_over_the_vault() {
    let e = env("afv-e2e");
    let db = k2_core::db::init_for_tests();
    let conn = db.lock();
    let login = format!("login-afv-{}", uuid::Uuid::new_v4().simple());
    let who = Subject::Connect { login_id: login.clone() };
    let t0: i64 = (1_790_000_000 / 30) * 30 + 5;
    let label = af::OtpLabel { issuer: "Test (box.example)", account: "alice" };
    let en = af::begin_totp(&conn, &e.secrets, &who, &label, t0).expect("begin");
    let seed = e.secrets.get(&format!("{}{}", secrets::TOTP_PREFIX, en.factor_id)).expect("read").expect("seed");
    let step0 = totp::step_at(t0 as u64);
    assert_eq!(af::confirm_totp(&conn, &e.secrets, &who, &totp::code_for_step(&seed, step0), t0), Ok(step0));
    let t1 = t0 + 30;
    let code1 = totp::code_for_step(&seed, step0 + 1);
    assert_eq!(af::verify_totp(&conn, &e.secrets, &who, &code1, t1), Ok(step0 + 1));
    assert_eq!(af::verify_totp(&conn, &e.secrets, &who, &code1, t1), Err(FactorError::Replayed));
    let b32 = totp::base32(&seed);
    let refs: String = conn
        .query_row(
            "SELECT group_concat(secret_ref) FROM auth_factors WHERE subject_id = ?1",
            [&login],
            |r| r.get(0),
        )
        .expect("row");
    assert!(refs.starts_with(secrets::TOTP_PREFIX) && !refs.contains(&b32), "k2.db holds the entry's name only");
    let codes = af::issue_recovery_codes(&conn, &e.secrets, &who, t1).expect("codes");
    assert_eq!(af::use_recovery_code(&conn, &e.secrets, &who, &codes.0[0], t1), Ok(9));
    assert_eq!(af::use_recovery_code(&conn, &e.secrets, &who, &codes.0[0], t1), Err(FactorError::WrongCode));
    e.open.store(false, Ordering::SeqCst);
    let code2 = totp::code_for_step(&seed, step0 + 2);
    assert_eq!(af::verify_totp(&conn, &e.secrets, &who, &code2, t0 + 60), Err(FactorError::VaultLocked));
    e.open.store(true, Ordering::SeqCst);
    af::remove_all(&conn, &e.secrets, &who).expect("remove");
    assert_eq!(e.secrets.get(&format!("{}{}", secrets::TOTP_PREFIX, en.factor_id)), Ok(None), "the seed is destroyed");
}
