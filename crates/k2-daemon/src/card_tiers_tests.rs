//! The move-over (prd-permission-card-tiers-v1 §3.2, §11.1 T-MIG-1…4, 6)
//! and the `/boot-status` keys (T-GATE-6's key half). T-MIG-5 (the column
//! default on existing rows) is in k2-core's db tests.

use super::*;
use k2_core::app_settings::PermissionCardsDefault;
use k2_core::permission::gate;
use serde_json::json;

fn settings_file() -> std::path::PathBuf {
    k2_core::paths::k2_home_opt().expect("temp home").join("settings.json")
}

fn write_settings(v: serde_json::Value) {
    let file = settings_file();
    std::fs::create_dir_all(file.parent().expect("settings dir")).expect("mkdir");
    std::fs::write(&file, serde_json::to_string_pretty(&v).expect("json")).expect("write settings");
}

fn clean_env() -> (k2_core::test_env::EnvVar, k2_core::test_env::EnvVar) {
    (
        k2_core::test_env::EnvVar::remove(k2_core::permission::ENV_FORCE_ON),
        k2_core::test_env::EnvVar::remove(k2_core::permission::ENV_TIERS_FORCE_ON),
    )
}

/// T-MIG-1: admin cards on (pass applied) → admin on, general on.
#[test]
fn t_mig_1_admin_on_gives_both_on() {
    let _home = k2_core::test_env::TempHome::new();
    let _env = clean_env();
    write_settings(json!({ "permissionCards": true, "permissionCardsDefaultApplied": true }));
    let (admin, tiers) = boot_sequence();
    assert_eq!(admin, PermissionCardsDefault::AlreadyApplied);
    assert!(gate::server_on(), "admin stays on");
    assert!(gate::general_server_on(), "general is on");
    assert!(tiers.general);
}

/// T-MIG-2: admin cards off (the owner's off on record) → admin off,
/// general on.
#[test]
fn t_mig_2_admin_off_gives_general_on() {
    let _home = k2_core::test_env::TempHome::new();
    let _env = clean_env();
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
        k2_core::permission::audit_event::SWITCH,
        "owner",
        "server off",
        "-",
        "-",
        "cli",
    ));
    write_settings(json!({ "permissionCards": false, "permissionCardsDefaultApplied": true }));
    boot_sequence();
    assert!(!gate::server_on(), "admin stays off");
    assert!(gate::general_server_on(), "general is on with admin off");
}

/// T-MIG-3: a 0.46.3–0.46.10 file (off, not applied, no off on record):
/// the 0.46.11 pass turns admin on first, then general is read (bite:
/// "read `generalCards` before the 0.46.11 pass").
#[test]
fn t_mig_3_the_0_46_11_pass_runs_before_general_is_read() {
    let _home = k2_core::test_env::TempHome::new();
    let _env = clean_env();
    gate::set_server_switch(false);
    write_settings(json!({ "permissionCards": false }));
    let (admin, tiers) = boot_sequence();
    assert_eq!(admin, PermissionCardsDefault::TurnedOn);
    assert!(tiers.admin_at_read, "generalCards was read before the admin pass and sync");
    assert!(gate::server_on(), "admin on");
    assert!(gate::general_server_on(), "general on");
}

/// T-MIG-4: no settings file → admin on, general on, tiers on (0.46.20).
#[test]
fn t_mig_4_no_settings_file_gives_both_on() {
    let _home = k2_core::test_env::TempHome::new();
    let _env = clean_env();
    assert!(!settings_file().exists());
    let (admin, tiers) = boot_sequence();
    assert_eq!(admin, PermissionCardsDefault::NoFile);
    assert!(gate::server_on());
    assert!(gate::general_server_on());
    assert!(tiers.tiers, "the tiers default on from 0.46.20");
    assert_eq!(tiers.default_pass, k2_core::app_settings::CardTiersDefault::NoFile);
    assert!(!settings_file().exists(), "the move-over writes nothing");
}

/// T-MIG-6: a person's `generalCards: false` survives two reboots.
#[test]
fn t_mig_6_a_persons_general_off_sticks() {
    let _home = k2_core::test_env::TempHome::new();
    let _env = clean_env();
    k2_core::app_settings::update(json!({ "generalCards": false })).expect("owner sets general off");
    for boot in 0..2 {
        boot_sequence();
        assert!(!gate::general_server_on(), "boot {boot}: a person's off stays off");
    }
    let raw: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(settings_file()).expect("read")).expect("json");
    assert_eq!(raw["generalCards"], false, "{raw}");
}

/// T-PAY-1: no catalog action and no general kind names a billing,
/// purchase or payment route; and the catalog is admin tier only (every
/// floor Owner, Admin or GardenOwner: no Member floor), so nothing general
/// hides in it.
#[test]
fn t_pay_1_no_card_moves_money_and_the_catalog_is_admin_only() {
    let money = ["billing", "purchase", "payment", "stripe", "checkout", "invoice"];
    for r in crate::permission::actions::all() {
        let spec = r.spec;
        for word in money {
            assert!(!spec.id.contains(word), "{} names money", spec.id);
            for w in spec.walls {
                assert!(!w.route_prefix.contains(word), "{}: wall {} names money", spec.id, w.route_prefix);
            }
        }
        assert!(
            matches!(spec.floor, k2_core::permission::catalog::Floor::Owner | k2_core::permission::catalog::Floor::Admin | k2_core::permission::catalog::Floor::GardenOwner),
            "{}: a catalog action is admin tier",
            spec.id
        );
    }
    for (kind, ..) in crate::card_sample::KINDS {
        assert!(money.iter().all(|w| !kind.contains(w)), "{kind}");
    }
}

/// A vault of the test's own (a temp dir and a fake key store, as the
/// shared test vault is made), never installed as the daemon's vault.
fn own_vault() -> (k2_vault::fsutil::TestDir, std::sync::Arc<k2_vault::LocalVault>) {
    let dir = k2_vault::fsutil::TestDir::new("card-tiers-own-vault");
    let ks: std::sync::Arc<dyn k2_vault::KeyStore> = std::sync::Arc::new(k2_vault::keystore::fake::FakeKeyStore::new());
    let v = k2_vault::LocalVault::open(dir.path().join("vault"), ks, k2_vault::OpenOptions { kdf: k2_vault::confirm::KdfCost::Floor })
        .expect("open the test's own vault");
    (dir, std::sync::Arc::new(v))
}

/// The daemon's anchors carry no vault of their own: they always use the
/// daemon's vault. Only a test can bind one (`with_vault` is test-only).
#[test]
fn the_daemon_anchors_bind_no_vault() {
    assert!(VaultAnchors::daemon().vault.is_none());
}

/// The header check, end to end on a real vault: anchors go into
/// the vault's MAC'd audit log; a row cut from that log's end with plain
/// SQL (outside the vault) makes the record's check FAIL
/// (`anchors_broken`), not `unavailable` and not `ok` (bite: read the
/// anchors through `verify_audit_chain`, which walks only what is there).
/// On a vault of its own, set as the sink through the sink guard: the cut
/// never reaches the shared test vault, and no other test's sink is
/// swapped while this one is set.
#[test]
fn a_cut_vault_audit_tail_fails_the_record_check() {
    let _home = k2_core::test_env::TempHome::new();
    let _ = k2_core::db::init_for_tests();
    let (_dir, vault) = own_vault();
    let anchors = VaultAnchors::with_vault(std::sync::Arc::clone(&vault));
    let _sink = k2_core::card_answers::AnchorSinkGuard::set(Some(std::sync::Arc::new(anchors)));
    let row = |i: i64| k2_core::card_answers::NewRow {
        event: "answered".into(),
        at: 1_790_000_000 + i,
        tier: "general".into(),
        kind: "choose".into(),
        asked_by_kind: "agent".into(),
        on_behalf_of_source: "owner_default".into(),
        approver_kind: "owner_token".into(),
        approver_id: "owner".into(),
        auth_method: "owner_token".into(),
        proof: "click".into(),
        surface: "desktop".into(),
        surface_source: "claimed".into(),
        place: "thread".into(),
        decision: "approved".into(),
        shown_sha256: k2_core::card_answers::sha256_hex(b"x"),
        scope_kind: "workspace".into(),
        grant: "once".into(),
        outcome: "applied".into(),
        ..Default::default()
    };
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        for i in 1..=2 {
            k2_core::card_answers::append(&conn, &row(i)).expect("append");
        }
        let ok = k2_core::card_answers::verify(&conn, 0, Default::default());
        assert_eq!((ok.kind.as_str(), ok.anchors.as_str()), ("ok", "checked"), "{ok:?}");
    }
    let c = rusqlite::Connection::open(vault.dir().join("vault.db")).expect("open the vault's database");
    let cut = c.execute("DELETE FROM audit WHERE seq = (SELECT MAX(seq) FROM audit)", []).expect("cut the tail");
    assert_eq!(cut, 1, "one row cut");
    drop(c);
    let db = k2_core::db::shared();
    let conn = db.lock();
    let v = k2_core::card_answers::verify(&conn, 0, Default::default());
    assert_eq!((v.kind.as_str(), v.anchors.as_str()), ("anchors_broken", "broken"), "{v:?}");
}

/// The Steward's F1: each anchor moves the vault's generation, so a
/// `vault.db` restored from before the newest anchor opens in rollback and
/// the record's anchor read is `Broken`, never anchors that look fine
/// (bite: anchor with `audit_note`, which leaves the generation).
#[test]
fn a_restored_older_vault_breaks_the_record_anchors() {
    use k2_core::card_answers::{AnchorRead, AnchorSink};
    let dir = k2_vault::fsutil::TestDir::new("card-tiers-rollback");
    let ks: std::sync::Arc<dyn k2_vault::KeyStore> = std::sync::Arc::new(k2_vault::keystore::fake::FakeKeyStore::new());
    let path = dir.path().join("vault");
    let open = || {
        std::sync::Arc::new(
            k2_vault::LocalVault::open(path.clone(), std::sync::Arc::clone(&ks), k2_vault::OpenOptions { kdf: k2_vault::confirm::KdfCost::Floor })
                .expect("open the test's own vault"),
        )
    };
    let db = path.join("vault.db");
    let side = |suffix: &str| path.join(format!("vault.db{suffix}"));
    {
        let v = open();
        VaultAnchors::with_vault(std::sync::Arc::clone(&v)).write(1, "h1").expect("first anchor");
    }
    let saved = dir.path().join("vault.db.saved");
    std::fs::copy(&db, &saved).expect("keep the older vault file");
    {
        let v = open();
        assert!(!v.in_rollback());
        VaultAnchors::with_vault(std::sync::Arc::clone(&v)).write(2, "h2").expect("second anchor");
        assert!(matches!(VaultAnchors::with_vault(v).read(), AnchorRead::Anchors(ref a) if a.len() == 2), "both anchors read back");
    }
    std::fs::copy(&saved, &db).expect("restore the older vault file");
    for s in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(side(s));
    }
    let v = open();
    assert!(v.in_rollback(), "a vault file from before the newest anchor opens in rollback");
    assert!(matches!(VaultAnchors::with_vault(v).read(), AnchorRead::Broken), "the record can't trust its anchors");
}

/// T-GATE-6 (keys): nothing while the tiers are off; with them on
/// `card-tiers-v1`, `cards-general-v1` while general is on, and
/// `card-answers-v1`. A flip publishes (sync reports it).
#[test]
fn boot_status_keys_follow_the_switches() {
    let _home = k2_core::test_env::TempHome::new();
    let _env = clean_env();
    k2_core::app_settings::update(json!({ "cardTiers": false })).expect("owner turns the tiers off");
    boot_sequence();
    assert!(feature_keys().is_empty(), "off = as before the tiers: no tier keys");
    assert!(sync(true, true, "owner"), "turning the tiers on is a flip");
    assert_eq!(
        feature_keys(),
        vec![
            k2_core::permission::TIERS_FEATURE_KEY,
            k2_core::permission::GENERAL_FEATURE_KEY,
            k2_core::permission::ANSWERS_FEATURE_KEY
        ]
    );
    assert!(sync(true, false, "owner"), "general off is a flip");
    assert_eq!(feature_keys(), vec![k2_core::permission::TIERS_FEATURE_KEY, k2_core::permission::ANSWERS_FEATURE_KEY]);
    assert!(!sync(true, false, "owner"), "no change, no flip");
    let lines: Vec<String> = k2_core::auth_audit::read_all()
        .expect("audit")
        .into_iter()
        .filter(|l| l["event"] == AUDIT_SWITCH)
        .map(|l| l["outcome"].as_str().expect("outcome").to_string())
        .collect();
    assert_eq!(lines, vec!["cardTiers on".to_string(), "generalCards off".to_string()]);
}

/// The tie-breaker unreadable (the Access Audit's file can't be read):
/// the pass writes nothing and leaves the stored value; the next boot with
/// a readable audit runs it. Bite: run the pass with an unreadable audit.
#[test]
fn t_mig_8_an_unreadable_access_audit_defers_the_pass() {
    use k2_core::app_settings::CardTiersDefault;
    let _home = k2_core::test_env::TempHome::new();
    let _env = clean_env();
    write_settings(json!({ "cardTiers": false, "permissionCardsDefaultApplied": true }));
    let audit = k2_core::auth_audit::path();
    std::fs::create_dir_all(&audit).expect("a folder where the audit file goes: unreadable as a file");
    let (_, b) = boot_sequence();
    assert_eq!(b.default_pass, CardTiersDefault::Deferred);
    assert!(!gate::tiers_on(), "the stored value stands");
    let raw: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(settings_file()).expect("read")).expect("json");
    assert!(raw.get("cardTiersDefaultApplied").is_none(), "nothing written: {raw}");
    std::fs::remove_dir(&audit).expect("the audit readable again");
    let (_, b) = boot_sequence();
    assert_eq!(b.default_pass, CardTiersDefault::TurnedOn, "the next boot runs it");
    assert!(gate::tiers_on());
}

/// S10 (0.46.20): a preview server's stored `cardTiers: false` turns on
/// once, unless the Access Audit's last `cardTiers` line says a person
/// turned it off (bite: drop `audit_says_turned_off` from the pass).
#[test]
fn t_mig_7_the_default_pass_respects_a_persons_recorded_off() {
    use k2_core::app_settings::CardTiersDefault;
    let _home = k2_core::test_env::TempHome::new();
    let _env = clean_env();
    write_settings(json!({ "cardTiers": false, "permissionCardsDefaultApplied": true }));
    let (_, b) = boot_sequence();
    assert_eq!(b.default_pass, CardTiersDefault::TurnedOn);
    assert!(gate::tiers_on());
    // A later off from a person, then an older-style file without the mark.
    assert!(sync(false, true, "owner"), "the person's off is a flip, recorded");
    assert!(audit_says_turned_off());
    write_settings(json!({ "cardTiers": false, "permissionCardsDefaultApplied": true }));
    let (_, kept) = boot_sequence();
    assert_eq!(kept.default_pass, CardTiersDefault::KeptOffByOwner);
    assert!(!gate::tiers_on(), "a person's recorded off stays off");
    // The person turns them on again: the last line decides.
    assert!(sync(true, true, "owner"));
    assert!(!audit_says_turned_off(), "the last cardTiers line is on");
}
