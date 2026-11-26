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

/// T-MIG-4: no settings file → admin on, general on, tiers off.
#[test]
fn t_mig_4_no_settings_file_gives_both_on() {
    let _home = k2_core::test_env::TempHome::new();
    let _env = clean_env();
    assert!(!settings_file().exists());
    let (admin, tiers) = boot_sequence();
    assert_eq!(admin, PermissionCardsDefault::NoFile);
    assert!(gate::server_on());
    assert!(gate::general_server_on());
    assert!(!tiers.tiers, "the build switch defaults off");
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

/// T-GATE-6 (keys): nothing while the tiers are off; with them on
/// `card-tiers-v1`, `cards-general-v1` while general is on, and
/// `card-answers-v1`. A flip publishes (sync reports it).
#[test]
fn boot_status_keys_follow_the_switches() {
    let _home = k2_core::test_env::TempHome::new();
    let _env = clean_env();
    boot_sequence();
    assert!(feature_keys().is_empty(), "off = today: no tier keys");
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
