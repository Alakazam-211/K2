//! thread-reasons-v1 (0.47.5): a failed Thread read or post carries
//! `error.reason`, one key from a fixed list, beside its code and hint.

use super::*;
use crate::overlay_routes::thread_reason::{reason_for, with_reason, REASONS};

fn reason_of(r: &CliResponse) -> Option<String> {
    json_body(r)["error"]["reason"].as_str().map(str::to_string)
}

/// A read of a Thread that isn't here, and two refused posts, each say why.
#[test]
fn a_failed_read_or_post_says_why() {
    let _home = crate::test_support::TempHome::new();
    let missing = format!("nobody{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let r = dispatch("/cli/thread", &params_of(&[("addr", &missing)])).expect("GET /cli/thread");
    assert!(r.status.starts_with("404"), "{} {}", r.status, r.body);
    assert_eq!(reason_of(&r).as_deref(), Some("not_found"), "{}", r.body);

    let body = serde_json::json!({ "addr": missing, "text": "hello", "via": "compose" }).to_string();
    let r = dispatch_post_as("/cli/thread/post", &HashMap::new(), body.as_bytes(), "owner");
    assert!(r.status.starts_with("404"), "{} {}", r.status, r.body);
    assert_eq!(reason_of(&r).as_deref(), Some("not_found"), "{}", r.body);

    let handle = format!("ovlwhy{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    pin(&project_id, &uuid::Uuid::new_v4().to_string());
    let body = serde_json::json!({ "addr": handle, "text": "", "via": "compose" }).to_string();
    let r = dispatch_post_as("/cli/thread/post", &HashMap::new(), body.as_bytes(), "owner");
    assert!(r.status.starts_with("400"), "{} {}", r.status, r.body);
    assert_eq!(reason_of(&r).as_deref(), Some("not_accepted"), "{}", r.body);
    // The code and the hint stay as they were.
    assert_eq!(json_body(&r)["error"]["code"], "usage");

    // A read that works carries no reason.
    let r = dispatch("/cli/thread", &params_of(&[("addr", &handle)])).expect("GET /cli/thread");
    assert_eq!(r.status, "200 OK", "{}", r.body);
    assert!(json_body(&r).get("error").is_none());
}

/// Every status and code lands on one key of the list.
#[test]
fn each_refusal_has_one_key_from_the_list() {
    let cases = [
        ("404 Not Found", "not_found", "not_found"),
        ("403 Forbidden", "skin_room", "not_allowed"),
        ("401 Unauthorized", "unauthorized", "not_allowed"),
        ("409 Conflict", "imported_read_only", "read_only"),
        ("409 Conflict", "source_deleted", "read_only"),
        ("409 Conflict", "not_resendable", "not_accepted"),
        ("429 Too Many Requests", "rate_limited", "busy"),
        ("503 Service Unavailable", "not_ready", "busy"),
        ("500 Internal Server Error", "store", "server_problem"),
        ("400 Bad Request", "attachment_secret", "files"),
        ("413 Payload Too Large", "too_large", "files"),
        ("400 Bad Request", "usage", "not_accepted"),
        ("garbled", "", "server_problem"),
    ];
    for (status, code, want) in cases {
        let got = reason_for(status, code);
        assert_eq!(got, want, "{status} {code}");
        assert!(REASONS.contains(&got), "{got} is on the list");
    }
}

/// A success, a body that isn't JSON and a reason already given are left
/// as they are.
#[test]
fn with_reason_only_adds_a_missing_key() {
    let ok = CliResponse::ok_json(r#"{"ok":true}"#.to_string());
    assert_eq!(with_reason(ok).body, r#"{"ok":true}"#);
    let plain = CliResponse { status: "500 Internal Server Error", content_type: "text/plain", body: "boom".into() };
    assert_eq!(with_reason(plain).body, "boom");
    let given = error_json("403 Forbidden", "forbidden", "no");
    let mut v: serde_json::Value = serde_json::from_str(&given.body).unwrap();
    v["error"]["reason"] = "busy".into();
    let given = CliResponse { body: v.to_string(), ..given };
    assert_eq!(reason_of(&with_reason(given)).as_deref(), Some("busy"));
}

/// A workspace whose Primary chat runs but has no conversation id yet (its
/// AI tool names it a few seconds after the start) answers `starting`; one
/// with no chat running stays `not_found`. Both keep the 404 and its code.
#[test]
fn a_starting_chat_says_starting_and_a_missing_one_not_found() {
    let _home = crate::test_support::TempHome::new();
    let handle = format!("ovlstart{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let (project_id, _) = seed(&handle);
    let read = || dispatch("/cli/thread", &params_of(&[("addr", &handle)])).expect("GET /cli/thread");
    let post = || {
        let body = serde_json::json!({ "addr": handle, "text": "hi", "via": "compose" }).to_string();
        dispatch_post_as("/cli/thread/post", &HashMap::new(), body.as_bytes(), "owner")
    };
    // No chat at all: not found.
    for r in [read(), post()] {
        assert!(r.status.starts_with("404"), "{} {}", r.status, r.body);
        assert_eq!((json_body(&r)["error"]["code"].as_str(), reason_of(&r).as_deref()), (Some("not_found"), Some("not_found")), "{}", r.body);
    }
    // Its chat runs, with no conversation id yet: starting.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        WorkspaceSession::upsert(&conn, &format!("ws-{project_id}"), &project_id, None, None, "codex", "system", "running").expect("row");
        conn.execute("UPDATE workspace_sessions SET active_terminal_id = ?1 WHERE project_id = ?2", rusqlite::params![uuid::Uuid::new_v4().to_string(), project_id]).expect("live terminal");
    }
    for r in [read(), post()] {
        assert!(r.status.starts_with("404"), "{} {}", r.status, r.body);
        assert_eq!((json_body(&r)["error"]["code"].as_str(), reason_of(&r).as_deref()), (Some("not_found"), Some("starting")), "{}", r.body);
    }
    // The chat ended (its terminal cleared): not found again.
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        conn.execute("UPDATE workspace_sessions SET active_terminal_id = NULL WHERE project_id = ?1", rusqlite::params![project_id]).expect("ended");
    }
    assert_eq!(reason_of(&read()).as_deref(), Some("not_found"));
}
