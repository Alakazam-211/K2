//! Shared response shape used by every `/cli/*` route handler.
//!
//! Lives in `k2-daemon-ctx` so daemon route handlers and extracted subsystem
//! crates share the same response type without depending on `k2-daemon`.

/// Final HTTP response body + status line the dispatch caller emits.
/// Owned struct so the caller attaches the `Content-Length` boilerplate
/// once at the top of the dispatch.
#[derive(Debug, Clone)]
pub struct CliResponse {
    pub status: &'static str,
    pub content_type: &'static str,
    pub body: String,
}

impl CliResponse {
    pub fn ok_json(body: String) -> Self {
        Self {
            status: "200 OK",
            content_type: "application/json",
            body,
        }
    }
    pub fn ok_text(body: String) -> Self {
        Self {
            status: "200 OK",
            content_type: "text/plain; charset=utf-8",
            body,
        }
    }
    pub fn bad_request(err: impl std::fmt::Display) -> Self {
        Self {
            status: "400 Bad Request",
            content_type: "application/json",
            body: serde_json::json!({ "error": err.to_string() }).to_string(),
        }
    }
    pub fn internal_error(err: impl std::fmt::Display) -> Self {
        Self {
            status: "500 Internal Server Error",
            content_type: "application/json",
            body: serde_json::json!({ "error": err.to_string() }).to_string(),
        }
    }
    pub fn not_found() -> Self {
        Self {
            status: "404 Not Found",
            content_type: "application/json",
            body: r#"{"error":"route not found"}"#.to_string(),
        }
    }
    /// Mutating `/cli/*` routes are POST-only. This is the handler-level
    /// guard response for a POST-only path reached via the GET dispatch
    /// chain: the dispatcher's top-level 405 short-circuit only covers
    /// non-GET methods on non-allowlisted paths, so a stray GET would
    /// otherwise fall through to a confusing 404.
    pub fn method_not_allowed() -> Self {
        Self {
            status: "405 Method Not Allowed",
            content_type: "application/json",
            body: r#"{"error":"POST required"}"#.to_string(),
        }
    }
    pub fn forbidden() -> Self {
        Self {
            status: "403 Forbidden",
            content_type: "application/json",
            body: r#"{"error":"Invalid or missing auth token"}"#.to_string(),
        }
    }
    /// Retired routes return HTTP 410 rather than a silent 404 on the
    /// catch-all, pointing callers at the replacement.
    pub fn gone(err: impl std::fmt::Display) -> Self {
        Self {
            status: "410 Gone",
            content_type: "application/json",
            body: serde_json::json!({ "error": err.to_string() }).to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ok_json_has_200_status_and_json_content_type() {
        let r = CliResponse::ok_json(r#"{"ok":true}"#.to_string());
        assert_eq!(r.status, "200 OK");
        assert_eq!(r.content_type, "application/json");
        assert_eq!(r.body, r#"{"ok":true}"#);
    }

    #[test]
    fn ok_text_has_200_status_and_utf8_text_content_type() {
        let r = CliResponse::ok_text("plain reply".to_string());
        assert_eq!(r.status, "200 OK");
        assert_eq!(r.content_type, "text/plain; charset=utf-8");
        assert_eq!(r.body, "plain reply");
    }

    #[test]
    fn bad_request_wraps_error_in_json_body() {
        let r = CliResponse::bad_request("missing 'name'");
        assert_eq!(r.status, "400 Bad Request");
        assert_eq!(r.content_type, "application/json");
        let parsed: serde_json::Value =
            serde_json::from_str(&r.body).expect("bad_request body is valid JSON");
        assert_eq!(
            parsed.get("error").and_then(|v| v.as_str()),
            Some("missing 'name'"),
            "error field missing or wrong: {}",
            r.body,
        );
    }

    #[test]
    fn internal_error_uses_500_status() {
        let r = CliResponse::internal_error("boom");
        assert_eq!(r.status, "500 Internal Server Error");
        assert_eq!(r.content_type, "application/json");
        let parsed: serde_json::Value =
            serde_json::from_str(&r.body).expect("body is valid JSON");
        assert_eq!(
            parsed.get("error").and_then(|v| v.as_str()),
            Some("boom"),
        );
    }

    #[test]
    fn not_found_has_404_status_and_route_not_found_message() {
        let r = CliResponse::not_found();
        assert_eq!(r.status, "404 Not Found");
        assert_eq!(r.content_type, "application/json");
        let parsed: serde_json::Value =
            serde_json::from_str(&r.body).expect("body is valid JSON");
        assert_eq!(
            parsed.get("error").and_then(|v| v.as_str()),
            Some("route not found"),
        );
    }

    #[test]
    fn method_not_allowed_has_405_status() {
        let r = CliResponse::method_not_allowed();
        assert_eq!(r.status, "405 Method Not Allowed");
        assert_eq!(r.content_type, "application/json");
        let parsed: serde_json::Value =
            serde_json::from_str(&r.body).expect("body is valid JSON");
        assert_eq!(
            parsed.get("error").and_then(|v| v.as_str()),
            Some("POST required"),
        );
    }

    #[test]
    fn forbidden_has_403_status_and_auth_error_message() {
        let r = CliResponse::forbidden();
        assert_eq!(r.status, "403 Forbidden");
        assert_eq!(r.content_type, "application/json");
        assert!(
            r.body.contains("Invalid or missing auth token"),
            "403 body missing expected message: {}",
            r.body,
        );
    }

    #[test]
    fn gone_has_410_status_and_carries_error_message() {
        let r = CliResponse::gone("use `k2so workspace launch` instead");
        assert_eq!(r.status, "410 Gone");
        assert_eq!(r.content_type, "application/json");
        let parsed: serde_json::Value =
            serde_json::from_str(&r.body).expect("body is valid JSON");
        assert_eq!(
            parsed.get("error").and_then(|v| v.as_str()),
            Some("use `k2so workspace launch` instead"),
        );
    }

    #[test]
    fn bad_request_escapes_quote_in_error_message() {
        let r = CliResponse::bad_request(r#"unexpected "quote" in body"#);
        let parsed: serde_json::Value =
            serde_json::from_str(&r.body).expect("escaped JSON parses");
        assert_eq!(
            parsed.get("error").and_then(|v| v.as_str()),
            Some(r#"unexpected "quote" in body"#),
        );
    }
}
