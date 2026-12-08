//! The daemon's own notices on the Tickets badge (0.47.1, Kessel Steward
//! 12-07). Notices are filed on the `_orphan` audit sentinel; the badge
//! counted only workspace tickets, so an owner-only security notice was
//! pushed but never counted, and the board showed it under "Workspace
//! removed". A notice that failed to file was a debug line at most.
//!
//! Each test runs on its own scoped DB and temp home, so the counts are
//! exact.

use super::*;
use k2_core::connect_users::{self, Role};

fn count(me: Option<Vec<String>>, sees_notices: bool) -> (i64, i64) {
    let r = handle_waiting_count(me, sees_notices);
    assert_eq!(r.status, "200 OK", "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).expect("json");
    (v["count"].as_i64().expect("count"), v["notices"].as_i64().expect("notices"))
}

fn names(owner: bool, login: Option<&str>) -> Option<Vec<String>> {
    Some(my_assignee_names_now(owner, login))
}

fn people() {
    connect_users::add_user("olga", "password123").expect("add");
    connect_users::set_role("olga", Role::Owner).expect("owner");
    connect_users::add_user("ana", "password123").expect("add");
    connect_users::set_role("ana", Role::Admin).expect("admin");
    connect_users::add_user("mo", "password123").expect("add");
    connect_users::set_role("mo", Role::Member).expect("member");
}

/// Criterion 1: an owner-only security notice (the phone-approval one,
/// `agent_access::answer::notify_owner`'s exact call) is counted in the
/// Tickets badge for the Owner (the Owner login and the owner token), host
/// and "Waiting on me", and never for a Member. It leaves the count when
/// it's resolved. Bite: drop the notices term in `handle_waiting_count` →
/// every count here is 0.
#[test]
fn an_owner_only_security_notice_counts_in_the_owners_badge() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    people();
    assert_eq!(count(None, true), (0, 0));

    let notice = file_owners_only_notice(
        k2_core::db::AUDIT_SENTINEL_IDS[0],
        SECURITY_NOTICE_FROM,
        "olga turned on \"Send mail\" for scout from a phone",
        "**olga** turned on **Send mail** for the agent **scout**.",
    )
    .expect("filed");
    assert_eq!(notice.assignees, vec!["olga".to_string()], "the Owner login only");
    assert_eq!(notice.agent_name, "Security");

    // Host-wide: everyone who sees notices; a Member's count never has it.
    assert_eq!(count(None, true), (1, 1));
    assert_eq!(count(None, false), (0, 0));
    // Waiting on me: the Owner login it's assigned to, and the owner token
    // (the owner person: every notice is theirs).
    assert_eq!(count(names(false, Some("olga")), true), (1, 1));
    assert_eq!(count(names(true, None), true), (1, 1));
    // An Admin sees it in the list, but it isn't assigned to them.
    assert_eq!(count(names(false, Some("ana")), true), (0, 0));
    assert_eq!(count(names(false, Some("mo")), false), (0, 0));

    feedback::set_status(&notice.id, "resolved").expect("resolve");
    assert_eq!(count(None, true), (0, 0));
    assert_eq!(count(names(true, None), true), (0, 0));
}

/// Criterion 1, the other half: the notice is shown where the Owner looks.
/// `list-all` marks it `notice` (so the board puts it with the tickets
/// waiting on them, not under "Workspace removed"); a Member's list never
/// has it. Bite: drop `notice` from `HostFeedbackItem` → this fails.
#[test]
fn an_owner_only_security_notice_is_listed_as_a_notice_for_the_owner() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    people();
    let notice = file_owners_only_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], SECURITY_NOTICE_FROM, "olga enrolled phone \"Pixel\"", "body")
        .expect("filed");
    let listed = |sees: bool| -> Vec<serde_json::Value> {
        let r = handle_list_all_as(&HashMap::new(), sees);
        assert_eq!(r.status, "200 OK", "{}", r.body);
        serde_json::from_str::<serde_json::Value>(&r.body).expect("json")["items"].as_array().expect("items").clone()
    };
    let owner = listed(true);
    let row = owner.iter().find(|i| i["id"] == notice.id.as_str()).unwrap_or_else(|| panic!("not listed: {owner:?}"));
    assert_eq!(row["notice"], true, "{row}");
    assert_eq!(row["linked"], false, "older clients keep reading it as unlinked: {row}");
    assert_eq!(row["status"], "waiting");
    assert_eq!(row["assignees"], serde_json::json!(["olga"]));
    assert!(!listed(false).iter().any(|i| i["id"] == notice.id.as_str()), "a Member's list");
}

/// Criterion 3: on any brand, a notice reaches only this server's own
/// people: with no Owner login it is filed unassigned (never to an outside
/// name) and still counts for whoever sees notices. Its sender names
/// no brand.
#[test]
fn a_notice_has_no_fallback_recipient_outside_the_server() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    // No logins at all (a fresh partner box, owner token only).
    let notice = file_owners_only_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], SECURITY_NOTICE_FROM, "A phone was paired", "body")
        .expect("filed");
    assert!(notice.assignees.is_empty(), "no fallback recipient: {:?}", notice.assignees);
    assert_eq!(count(names(true, None), true), (1, 1), "the owner token");
    assert_eq!(count(None, true), (1, 1));
    // An Admin added later: an unassigned notice is for everyone who sees
    // notices.
    connect_users::add_user("ana", "password123").expect("add");
    connect_users::set_role("ana", Role::Admin).expect("admin");
    assert_eq!(count(names(false, Some("ana")), true), (1, 1));
    // Logins on the box are the only recipients there are.
    connect_users::add_user("olga", "password123").expect("add");
    connect_users::set_role("olga", Role::Owner).expect("owner");
    let next = file_owner_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], "k2-disk", "Disk / 90% full", "body").expect("filed");
    let mut want = vec!["ana".to_string(), "olga".to_string()];
    want.sort();
    assert_eq!(next.assignees, want);
    // The sender names no brand.
    for brand in ["k2", "k5", k2_core::brand::CLI_NAME] {
        assert!(!SECURITY_NOTICE_FROM.to_lowercase().contains(brand), "{SECURITY_NOTICE_FROM}");
    }
}

/// Criterion 2: a notice that can't be filed is one WARN line, whoever
/// called. Bite: drop `warn_notice_not_filed` from `file_notice_for` →
/// this fails.
#[test]
fn a_notice_that_cannot_be_filed_is_a_warn_line() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let project = format!("notice-warn-{}", uuid::Uuid::new_v4().simple());
    // An empty title is refused by feedback::create.
    let err = file_owners_only_notice(&project, SECURITY_NOTICE_FROM, "  ", "body").expect_err("refused");
    let warned: Vec<String> =
        notice_warnings().lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|l| l.contains(&project)).cloned().collect();
    assert_eq!(warned, vec![notice_not_filed_line(&project, "  ", &err)]);
    assert!(warned[0].starts_with("[notices] WARN "), "{}", warned[0]);
    assert_eq!(notice_not_filed_line("_orphan", "a\nb", "x\ry"), "[notices] WARN couldn't file the owner notice \"a b\" on _orphan: x y");
}
