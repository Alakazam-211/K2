//! The 0.47.5 one-usage-record default pass ([`super::super::apply_usage_single_record_default`]).

use super::*;
/// 0.47.5: one usage record per token is the default. A fresh server
/// reads on with nothing written; a new server's file is marked (bite:
/// the serde default or `Default` back to off).
#[test]
fn usage_single_record_default_on_for_a_fresh_server() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    assert!(AppSettings::default().usage_single_record, "the default is on");
    assert!(load().usage_single_record, "no settings file: on");
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::NoFile);
    assert!(!settings_file().exists(), "the pass writes nothing for a fresh server");
    assert_eq!(apply_new_server_defaults(&not_in_use).unwrap(), NewServerDefaults::TurnedOn);
    assert_eq!(stored_json()[USAGE_SINGLE_RECORD_DEFAULT_KEY], true, "a new server's file is already marked");
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);
    assert!(load().usage_single_record);
    // A file from before the key existed reads on.
    fs::write(settings_file(), r#"{"defaultAgent": "codex"}"#).unwrap();
    assert!(load().usage_single_record, "a file without the key reads the new default");
}

/// An existing install that never chose: every save wrote the old
/// default (`false`), so the pass turns it on once and keeps every
/// other key (bite: skip the pass's write).
#[test]
fn usage_single_record_turns_on_once_on_an_existing_server() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    ensure_dir();
    fs::write(settings_file(), r#"{"defaultAgent": "codex", "usageSingleRecord": false}"#).unwrap();
    assert!(!load().usage_single_record, "the stored off reads as off before the pass");
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::TurnedOn);
    let v = stored_json();
    assert_eq!(v["usageSingleRecord"], true, "{v}");
    assert_eq!(v[USAGE_SINGLE_RECORD_DEFAULT_KEY], true, "{v}");
    assert_eq!(v["defaultAgent"], "codex", "{v}");
    assert_eq!(v.as_object().unwrap().len(), 3, "nothing else is added: {v}");
    assert!(load().usage_single_record);
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);

    // A person turned the preview on: kept.
    fs::write(settings_file(), r#"{"usageSingleRecord": true}"#).unwrap();
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::KeptOn);
    assert!(load().usage_single_record);
}

/// Off still works: a person's off after the pass, or before any pass
/// ran, survives every later boot (bite: don't mark a person's write).
#[test]
fn usage_single_record_a_persons_off_sticks() {
    let _g = TEST_LOCK.lock();
    let _home = HomeGuard::new();
    ensure_dir();
    fs::write(settings_file(), r#"{}"#).unwrap();
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::TurnedOn);
    update(serde_json::json!({"usageSingleRecord": false})).unwrap();
    for _ in 0..3 {
        assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);
        assert!(!load().usage_single_record, "off sticks across boots");
    }

    fs::remove_file(settings_file()).unwrap();
    update(serde_json::json!({"usageSingleRecord": false})).unwrap();
    assert_eq!(stored_json()[USAGE_SINGLE_RECORD_DEFAULT_KEY], true, "the write itself marks the choice");
    assert_eq!(apply_usage_single_record_default().unwrap(), UsageSingleRecordDefault::AlreadyApplied);
    assert!(!load().usage_single_record);
}
