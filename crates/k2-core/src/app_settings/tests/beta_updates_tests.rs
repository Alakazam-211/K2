//! "Get beta updates" (`betaUpdates`, [`super::super::beta_updates`]): the
//! field, its write check, the rc build's one-time pass, and the view the
//! desktop app's updater reads (moved here with this file: the parity test
//! of every viewed field).

use super::*;

/// The thin client reads three fields through
/// `k2_client::app_settings_view` instead of linking this module. Pin
/// that view to `load()` for every file shape the view claims to match
/// (missing, empty, garbage, set values, partial wake block, a wrong
/// type on a viewed field).
#[test]
fn client_settings_view_matches_load() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    let file = settings_file();
    std::fs::create_dir_all(file.parent().expect("settings dir")).expect("mkdir ~/.k2");
    let cases: [Option<&str>; 11] = [
        None,
        Some("{}"),
        Some("not json"),
        Some(r#"{"keepDaemonOnQuit": false, "airgap": true, "wakeScheduler": {"mode": "heartbeat", "intervalMinutes": 15, "wakeSystem": true}}"#),
        Some(r#"{"wakeScheduler": {"intervalMinutes": 7}}"#),
        Some(r#"{"keepDaemonOnQuit": "no", "airgap": true}"#),
        Some(r#"{"keepDaemonOnQuit": null}"#),
        Some(r#"{"k5CliBeta": true}"#),
        Some(r#"{"k5CliBeta": "yes"}"#),
        Some(r#"{"betaUpdates": true}"#),
        Some(r#"{"betaUpdates": false}"#),
    ];
    for raw in cases {
        match raw {
            Some(r) => std::fs::write(&file, r).expect("write settings.json"),
            None => {
                if file.exists() {
                    std::fs::remove_file(&file).expect("remove settings.json");
                }
            }
        }
        assert_eq!(k2_client::app_settings_view::settings_file(), file, "same file");
        let full = load();
        let view = k2_client::app_settings_view::load();
        assert_eq!(view.keep_daemon_on_quit, full.keep_daemon_on_quit, "keepDaemonOnQuit for {raw:?}");
        assert_eq!(view.airgap, full.airgap, "airgap for {raw:?}");
        assert_eq!(view.wake_scheduler.mode, full.wake_scheduler.mode, "wake mode for {raw:?}");
        assert_eq!(
            view.wake_scheduler.interval_minutes, full.wake_scheduler.interval_minutes,
            "wake interval for {raw:?}"
        );
        assert_eq!(view.wake_scheduler.wake_system, full.wake_scheduler.wake_system, "wakeSystem for {raw:?}");
        assert_eq!(view.k5_cli_beta, full.k5_cli_beta, "k5CliBeta for {raw:?}");
        assert_eq!(view.beta_updates, full.beta_updates, "betaUpdates for {raw:?}");
    }
}

/// The rc build's one-time pass: writes true only on an rc build, only
/// into an existing file without the key; never over a person's off.
#[test]
fn an_rc_build_keeps_its_tester_on_beta_once() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    let file = settings_file();
    if file.exists() {
        std::fs::remove_file(&file).expect("remove settings.json");
    }
    assert_eq!(apply_beta_updates_rc_default("0.47.6-rc.1").expect("pass"), BetaUpdatesRcDefault::NoFile);
    assert!(!file.exists(), "no file is made");
    std::fs::create_dir_all(file.parent().expect("dir")).expect("mkdir");
    std::fs::write(&file, r#"{"defaultAgent": "codex"}"#).expect("write");
    assert_eq!(apply_beta_updates_rc_default("0.47.6").expect("pass"), BetaUpdatesRcDefault::NotRc);
    assert_eq!(load().beta_updates, None, "a release build writes nothing");
    assert_eq!(apply_beta_updates_rc_default("0.47.6-rc.1").expect("pass"), BetaUpdatesRcDefault::TurnedOn);
    let after = load();
    assert_eq!(after.beta_updates, Some(true));
    assert_eq!(after.default_agent, "codex", "every other key is kept");
    assert_eq!(apply_beta_updates_rc_default("0.47.6-rc.2").expect("pass"), BetaUpdatesRcDefault::AlreadySet);
    update(serde_json::json!({"betaUpdates": false})).expect("off");
    assert_eq!(apply_beta_updates_rc_default("0.47.6-rc.2").expect("pass"), BetaUpdatesRcDefault::AlreadySet);
    assert_eq!(load().beta_updates, Some(false), "a person's off is kept");
}

/// "Get beta updates": unset until a person sets it (a full save never
/// writes the build's default), true/false only, and a reset forgets
/// the choice.
#[test]
fn beta_updates_is_unset_until_set_and_takes_booleans_only() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    assert_eq!(load().beta_updates, None);
    save(&load()).expect("full save");
    let raw = std::fs::read_to_string(settings_file()).expect("read settings.json");
    assert!(!raw.contains("betaUpdates"), "a full save writes no betaUpdates: {raw}");
    for bad in [serde_json::json!({"betaUpdates": "yes"}), serde_json::json!({"betaUpdates": null}), serde_json::json!({"betaUpdates": 1})] {
        let e = update(bad.clone()).expect_err("refused");
        assert!(e.contains("betaUpdates must be true or false"), "{bad}: {e}");
    }
    assert_eq!(load().beta_updates, None, "nothing was written");
    assert_eq!(update(serde_json::json!({"betaUpdates": true})).expect("on").beta_updates, Some(true));
    assert_eq!(load().beta_updates, Some(true));
    assert_eq!(update(serde_json::json!({"betaUpdates": false})).expect("off").beta_updates, Some(false));
    assert_eq!(load().beta_updates, Some(false), "an off is kept, not dropped as the default");
    assert_eq!(reset().expect("reset").beta_updates, None);
    assert_eq!(load().beta_updates, None);
}
