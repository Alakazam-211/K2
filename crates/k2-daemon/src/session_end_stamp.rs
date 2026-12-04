//! 0.47.1 (session-end-reason-v1): a refusal to a request whose credential is a
//! Connect session that ended says why.
//!
//! An ended session's token keeps today's answer on every route (the
//! status and the error text, byte for byte: `403 {"error":"invalid or
//! missing token"}`, `403 device_session_ended`, …). A 401 or 403 JSON-object
//! answer gains `details: {reason, endedAt}` at the top level, and in
//! `error.details` when `error` is an object without one. The reason comes
//! from the session's tombstone (`k2_core::connect_users::session_end`); a
//! token never issued, or one whose tombstone was pruned after 30 days,
//! gets nothing added.
//!
//! The dispatcher answers through hundreds of direct `send_response` calls,
//! so the stamp sits in `routes::http::send_response*` and reads the
//! request's session-shaped token from this task-local, noted once per
//! request right after the effective auth query is built (Bearer,
//! `?token=` and cookie folded in). The tombstone file is read only when a
//! 401/403 answer goes out with a noted token.

use std::borrow::Cow;
use std::cell::RefCell;
use std::future::Future;

use serde_json::{json, Value};

tokio::task_local! {
    static TOKEN: RefCell<Option<String>>;
}

/// Run one TCP connection with its per-request noted token.
pub fn scope<F: Future>(f: F) -> impl Future<Output = F::Output> {
    TOKEN.scope(RefCell::new(None), f)
}

/// Note the current request's credential (the effective auth query): kept
/// only when it has a Connect session token's shape. A no-op outside a
/// scope.
pub fn note(query: &str) {
    let tok = crate::routes::http::extract_token(query)
        .filter(|t| k2_core::connect_users::looks_like_session_token(t))
        .map(str::to_string);
    let _ = TOKEN.try_with(|c| *c.borrow_mut() = tok);
}

/// Forget the last request's token (the keep-alive loop, before the next).
pub fn reset() {
    let _ = TOKEN.try_with(|c| *c.borrow_mut() = None);
}

/// `{reason, endedAt}` for an ended session.
pub fn details_json(end: &k2_core::connect_users::SessionEnd) -> Value {
    json!({ "reason": end.reason, "endedAt": end.ended_at.to_rfc3339() })
}

/// `body` with `details` added (pure): `None` when it is not a JSON object,
/// or already says `details` at the top level.
pub fn add_details(body: &str, end: &k2_core::connect_users::SessionEnd) -> Option<String> {
    let mut v: Value = serde_json::from_str(body).ok()?;
    let obj = v.as_object_mut()?;
    if obj.contains_key("details") {
        return None;
    }
    let details = details_json(end);
    if let Some(err) = obj.get_mut("error").and_then(Value::as_object_mut) {
        err.entry("details").or_insert_with(|| details.clone());
    }
    obj.insert("details".to_string(), details);
    Some(v.to_string())
}

/// The answer about to go out, for the request's noted token: a 401/403
/// JSON object gains the ended session's `details`; anything else goes out
/// unchanged.
pub fn stamp_tcp<'a>(status: &str, body: &'a str) -> Cow<'a, str> {
    if !(status.starts_with("401") || status.starts_with("403")) {
        return Cow::Borrowed(body);
    }
    let Some(tok) = TOKEN.try_with(|c| c.borrow().clone()).ok().flatten() else {
        return Cow::Borrowed(body);
    };
    match k2_core::connect_users::session_end(&tok).and_then(|end| add_details(body, &end)) {
        Some(s) => Cow::Owned(s),
        None => Cow::Borrowed(body),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn end() -> k2_core::connect_users::SessionEnd {
        k2_core::connect_users::SessionEnd {
            reason: "password_changed".to_string(),
            ended_at: chrono::DateTime::parse_from_rfc3339("2026-12-01T10:00:00Z").expect("time").with_timezone(&chrono::Utc),
            kind: "password".to_string(),
        }
    }

    #[test]
    fn a_flat_error_keeps_its_text_and_gains_top_level_details() {
        let out = add_details(r#"{"error":"invalid or missing token"}"#, &end()).expect("stamped");
        let v: Value = serde_json::from_str(&out).expect("json");
        assert_eq!(v["error"], "invalid or missing token");
        assert_eq!(v["details"]["reason"], "password_changed");
        assert_eq!(v["details"]["endedAt"], "2026-12-01T10:00:00+00:00");
    }

    #[test]
    fn an_error_object_gains_details_in_both_places() {
        let out = add_details(r#"{"ok":false,"error":{"code":"device_session_ended","hint":"h"}}"#, &end()).expect("stamped");
        let v: Value = serde_json::from_str(&out).expect("json");
        assert_eq!(v["error"]["code"], "device_session_ended");
        assert_eq!(v["error"]["hint"], "h");
        assert_eq!(v["error"]["details"]["reason"], "password_changed");
        assert_eq!(v["details"]["reason"], "password_changed");
    }

    #[test]
    fn non_objects_and_bodies_with_details_are_left_alone() {
        assert_eq!(add_details("not json", &end()), None);
        assert_eq!(add_details(r#"["a"]"#, &end()), None);
        assert_eq!(add_details(r#"{"error":"x","details":{"reason":"owner_keep_required"}}"#, &end()), None);
    }

    #[test]
    fn outside_a_scope_or_off_401_403_nothing_changes() {
        let body = r#"{"error":"invalid or missing token"}"#;
        assert!(matches!(stamp_tcp("403 Forbidden", body), Cow::Borrowed(_)));
        assert!(matches!(stamp_tcp("200 OK", body), Cow::Borrowed(_)));
    }
}
