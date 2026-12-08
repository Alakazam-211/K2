//! The one-time duplicate close (0.47.2). Each test runs on its own scoped
//! DB and temp home, so ids and counts are exact.

use super::*;
use crate::feedback_routes::{file_owner_notice, file_owners_only_notice, SECURITY_NOTICE_FROM};

const SENTINEL: &str = k2_core::db::AUDIT_SENTINEL_IDS[0];

fn status(id: &str) -> String {
    k2_core::feedback::get_item(id).unwrap_or_else(|| panic!("{id} gone")).status
}

fn audit_ids() -> Vec<(String, String)> {
    k2_core::auth_audit::tail(1000)
        .expect("audit tail")
        .into_iter()
        .filter(|l| l["event"] == AUDIT_EVENT)
        .map(|l| (l["detail"]["id"].as_str().expect("id").to_string(), l["detail"]["keptId"].as_str().expect("kept").to_string()))
        .collect()
}

/// Exact duplicates only (same sender, title and body), the newest kept,
/// one audit row per closed notice, a note in each closed one; a lone
/// security notice, a same-title notice with another body, one from another
/// sender, a closed pair and workspace tickets are left alone. It runs
/// once: the marker stops a second run. Bites: keep the oldest (ORDER BY
/// ... ASC), drop the marker check, or match on title only → this fails.
#[test]
fn closes_exact_duplicates_once_keeping_the_newest() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let engine = |n: usize| -> Vec<String> {
        (0..n)
            .map(|_| file_owner_notice(SENTINEL, "k2-apps", "The App engine couldn't update", "install failed: v0.46.2").expect("filed").id)
            .collect()
    };
    let eng = engine(3);
    let other_body = file_owner_notice(SENTINEL, "k2-apps", "The App engine couldn't update", "install failed: v0.46.3").expect("filed").id;
    let other_sender = file_owner_notice(SENTINEL, "k2-disk", "The App engine couldn't update", "install failed: v0.46.2").expect("filed").id;
    let lone_security = file_owners_only_notice(SENTINEL, SECURITY_NOTICE_FROM, "olga enrolled a phone", "body").expect("filed").id;
    let sec_a = file_owners_only_notice(SENTINEL, SECURITY_NOTICE_FROM, "a phone was paired", "same").expect("filed").id;
    let sec_b = file_owners_only_notice(SENTINEL, SECURITY_NOTICE_FROM, "a phone was paired", "same").expect("filed").id;
    // A closed pair stays as it is (and its open twin rule never applies).
    let done = engine(2);
    for id in &done {
        k2_core::feedback::set_status(id, "resolved").expect("resolve");
    }

    let out = boot().expect("first run");
    let mut closed = out.closed.clone();
    closed.sort();
    let mut want = vec![eng[0].clone(), eng[1].clone(), sec_a.clone()];
    want.sort();
    assert_eq!(closed, want, "only the older exact duplicates");
    assert!(out.skipped.is_empty() && out.failed == 0, "{out:?}");
    for id in [&eng[2], &other_body, &other_sender, &lone_security, &sec_b] {
        assert_eq!(status(id), "waiting", "{id} stays open");
    }
    for id in [&eng[0], &eng[1], &sec_a] {
        assert_eq!(status(id), "resolved", "{id}");
        let (_, comments) = k2_core::feedback::get_with_comments(id).expect("thread");
        let note = comments.last().expect("a note");
        assert_eq!(note.author, CLOSED_BY);
        assert!(note.body.starts_with("Closed as a duplicate"), "{}", note.body);
    }
    let mut rows = audit_ids();
    rows.sort();
    let mut want_rows = vec![(eng[0].clone(), eng[2].clone()), (eng[1].clone(), eng[2].clone()), (sec_a.clone(), sec_b.clone())];
    want_rows.sort();
    assert_eq!(rows, want_rows, "one audit row per closed notice, naming the one kept");
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        assert!(SchedulerMeta::get(&conn, MARK_KEY).is_some(), "the done marker");
    }

    // Never again: new duplicates after the run stay open.
    let later = engine(2);
    assert_eq!(boot(), None, "the marker stops a second run");
    for id in later.iter().chain([&eng[2]]) {
        assert_eq!(status(id), "waiting");
    }
    assert_eq!(audit_ids().len(), 3);
}

/// No notice is closed without an open twin: when the one kept was closed
/// meanwhile, its duplicate (a security notice here) stays open. Bite:
/// drop the twin check in `apply` → this fails.
#[test]
fn never_closes_a_notice_whose_twin_is_not_open() {
    let _home = crate::test_support::TempHome::new();
    let _db = k2_core::db::scoped_for_test();
    let old = file_owners_only_notice(SENTINEL, SECURITY_NOTICE_FROM, "a phone turned a switch on", "body").expect("filed").id;
    let new = file_owners_only_notice(SENTINEL, SECURITY_NOTICE_FROM, "a phone turned a switch on", "body").expect("filed").id;
    let planned = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        plan(&conn).expect("plan")
    };
    assert_eq!(planned.iter().map(|c| (c.close.as_str(), c.keep.as_str())).collect::<Vec<_>>(), vec![(old.as_str(), new.as_str())]);
    // The owner dismissed the newest before the close ran.
    k2_core::feedback::set_status(&new, "dismissed").expect("dismiss");
    let out = apply(&planned);
    assert_eq!(out.closed, Vec::<String>::new());
    assert_eq!(out.skipped, vec![old.clone()]);
    assert_eq!(status(&old), "waiting", "the security notice stays open: no open twin");
    assert!(audit_ids().is_empty());
}
