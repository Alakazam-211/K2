//! thread-reasons-v1 (0.47.5): why a Thread read (`GET /cli/thread`) or a
//! person's post (`POST /cli/thread/post`) failed, as one key from a fixed
//! list beside the refusal's own code and hint: `error.reason`.
//!
//! The app words each key itself, so a person never sees a raw error, a
//! path or anything private, and the words stay the app's (the hint stays
//! for the CLI and the logs). An answer that already says `reason` keeps it.

use super::CliResponse;

/// The Thread or its agent isn't on this server (or not at this address).
pub(crate) const NOT_FOUND: &str = "not_found";
/// This person or credential may not read it, or post there.
pub(crate) const NOT_ALLOWED: &str = "not_allowed";
/// It can be read but takes no messages (an imported Thread).
pub(crate) const READ_ONLY: &str = "read_only";
/// The server is busy or limited for a moment: trying again may work.
pub(crate) const BUSY: &str = "busy";
/// The server failed to read or write its Thread store.
pub(crate) const SERVER_PROBLEM: &str = "server_problem";
/// A file that rode the message was refused.
pub(crate) const FILES: &str = "files";
/// The message itself was refused as sent.
pub(crate) const NOT_ACCEPTED: &str = "not_accepted";
/// The workspace's Primary chat is starting and its AI tool hasn't named
/// its conversation yet: the app waits and reads again. Answered as the
/// not-found it was before (404, `not_found`), so an older app is unchanged.
pub(crate) const STARTING: &str = "starting";

/// Every key, in the order the app words them (the tests hold the list to it).
#[cfg(test)]
pub(crate) const REASONS: &[&str] = &[NOT_FOUND, NOT_ALLOWED, READ_ONLY, BUSY, SERVER_PROBLEM, FILES, NOT_ACCEPTED, STARTING];

/// The 404 of a workspace whose Primary chat is starting ([`STARTING`]).
/// The lead agent's says so too (`lead`, `helloPending`): the app shows his
/// intro while it waits.
pub(crate) fn starting(hint: String, project_id: &str) -> CliResponse {
    let mut error = serde_json::json!({ "code": "not_found", "hint": hint, "reason": STARTING });
    super::lead_fields::add_lead_fields(&mut error, project_id);
    CliResponse {
        status: "404 Not Found",
        content_type: "application/json",
        body: serde_json::json!({ "ok": false, "error": error }).to_string(),
    }
}

/// The key for a refusal's HTTP `status` line and its `code`.
pub(crate) fn reason_for(status: &str, code: &str) -> &'static str {
    let n: u16 = status.split_whitespace().next().and_then(|s| s.parse().ok()).unwrap_or(500);
    match code {
        "imported_read_only" | "source_deleted" => return READ_ONLY,
        c if c.starts_with("attachment") => return FILES,
        _ => {}
    }
    match n {
        404 | 410 => NOT_FOUND,
        401 | 403 => NOT_ALLOWED,
        429 | 503 => BUSY,
        413 => FILES,
        500..=599 => SERVER_PROBLEM,
        _ => NOT_ACCEPTED,
    }
}

/// `r` with `error.reason` when it is a JSON refusal whose `error` is an
/// object; anything else as it was.
pub(crate) fn with_reason(mut r: CliResponse) -> CliResponse {
    if r.status.starts_with('2') {
        return r;
    }
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&r.body) else { return r };
    let Some(err) = v.get_mut("error").and_then(serde_json::Value::as_object_mut) else { return r };
    if err.contains_key("reason") {
        return r;
    }
    let code = err.get("code").and_then(serde_json::Value::as_str).unwrap_or_default();
    let reason = reason_for(r.status, code);
    err.insert("reason".into(), serde_json::Value::from(reason));
    r.body = v.to_string();
    r
}
