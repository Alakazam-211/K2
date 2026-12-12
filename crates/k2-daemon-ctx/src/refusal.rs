//! Structured route refusal type and HTTP status mapping shared across
//! daemon routes and extracted subsystem crates.

use crate::cli_response::CliResponse;

/// A structured error returned by route handlers: wire JSON is
/// `{"error": {"code": ..., "hint": ..., ...extra}}`.
#[derive(Debug)]
pub struct Refusal {
    pub code: &'static str,
    pub status: u16,
    pub hint: String,
    /// More fields of the `error` object (after `code` and `hint`), for a
    /// refusal whose callers read values from it (for example,
    /// `node_not_allowed`'s `nodes`).
    pub extra: Option<serde_json::Map<String, serde_json::Value>>,
}

impl Refusal {
    /// Add one field to the `error` object.
    pub fn with(mut self, key: &str, value: impl Into<serde_json::Value>) -> Self {
        self.extra
            .get_or_insert_with(serde_json::Map::new)
            .insert(key.to_string(), value.into());
        self
    }
}

pub type R<T> = Result<T, Refusal>;

pub fn no(code: &'static str, status: u16, hint: impl Into<String>) -> Refusal {
    Refusal {
        code,
        status,
        hint: hint.into(),
        extra: None,
    }
}

pub fn status_line(code: u16) -> &'static str {
    match code {
        200 => "200 OK",
        400 => "400 Bad Request",
        403 => "403 Forbidden",
        404 => "404 Not Found",
        409 => "409 Conflict",
        410 => "410 Gone",
        413 => "413 Payload Too Large",
        429 => "429 Too Many Requests",
        502 => "502 Bad Gateway",
        503 => "503 Service Unavailable",
        _ => "500 Internal Server Error",
    }
}

pub fn refusal_response(r: &Refusal) -> CliResponse {
    let mut error = serde_json::json!({ "code": r.code, "hint": r.hint });
    if let (Some(extra), Some(e)) = (r.extra.as_ref(), error.as_object_mut()) {
        for (k, v) in extra {
            e.insert(k.clone(), v.clone());
        }
    }
    CliResponse {
        status: status_line(r.status),
        content_type: "application/json",
        body: serde_json::json!({ "error": error }).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A refusal's status goes out as itself: a 429 (too many offers,
    /// a rate limit) is never reported as a 500.
    #[test]
    fn a_429_is_a_429() {
        assert_eq!(status_line(429), "429 Too Many Requests");
        assert_eq!(status_line(409), "409 Conflict");
        assert_eq!(status_line(599), "500 Internal Server Error");
    }

    #[test]
    fn refusal_response_includes_extra_fields() {
        let r = no("node_not_allowed", 403, "not allowed")
            .with("nodes", serde_json::json!(["n1", "n2"]));
        let resp = refusal_response(&r);
        assert_eq!(resp.status, "403 Forbidden");
        assert_eq!(resp.content_type, "application/json");
        let v: serde_json::Value = serde_json::from_str(&resp.body).expect("json");
        assert_eq!(v["error"]["code"], "node_not_allowed");
        assert_eq!(v["error"]["hint"], "not allowed");
        assert_eq!(v["error"]["nodes"], serde_json::json!(["n1", "n2"]));
    }
}
