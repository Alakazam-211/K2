//! Pure HTTP token, header, and framing helpers shared by `k2-daemon` and
//! extracted subsystem crates.

use subtle::ConstantTimeEq;

/// Constant-time equality for the owner token compare. A plain `==` on
/// `&str` short-circuits on the first byte that differs, leaking a
/// timing side-channel. Unequal lengths short-circuit (the token is a
/// fixed-width hex string); equal lengths compare every byte in constant
/// time.
pub fn ct_eq_token(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.ct_eq(b).into()
}

/// Presented bearer for dual-auth failure classification (Authorization
/// header or query token). Empty when neither is present.
pub fn presented_bearer<'a>(query: &'a str, bearer: Option<&'a str>) -> &'a str {
    bearer
        .filter(|s| !s.is_empty())
        .or_else(|| extract_token(query))
        .unwrap_or("")
}

/// Extract the raw `token=<value>` from a URL-encoded query string. A query
/// that names `token` more than once returns `None` so every reader agrees
/// with the dispatcher's duplicate-key refusal.
pub fn extract_token(query: &str) -> Option<&str> {
    let mut found = None;
    let mut named = false;
    for pair in query.split('&') {
        if pair == "token" || pair.starts_with("token=") {
            if named {
                return None;
            }
            named = true;
            found = pair.strip_prefix("token=");
        }
    }
    found
}

/// Extract the `Authorization: Bearer <token>` credential from a raw
/// request-headers blob. Field name and `Bearer` scheme match
/// case-insensitively (RFC 9110 §5.6); the credential is case-sensitive.
pub fn extract_bearer(headers_blob: &str) -> Option<&str> {
    for line in headers_blob.lines() {
        let Some(colon) = line.find(':') else {
            continue;
        };
        let (name, rest) = line.split_at(colon);
        if !name.eq_ignore_ascii_case("authorization") {
            continue;
        }
        let value = rest[1..].trim();
        let mut parts = value.splitn(2, char::is_whitespace);
        let Some(scheme) = parts.next() else {
            continue;
        };
        if !scheme.eq_ignore_ascii_case("bearer") {
            continue;
        }
        let Some(cred) = parts.next() else {
            continue;
        };
        let cred = cred.trim();
        if cred.is_empty() {
            continue;
        }
        return Some(cred);
    }
    None
}

/// Returns `true` when any `Transfer-Encoding` header carries a `chunked`
/// token (case-insensitive, comma-separated per RFC 9110 §5.6).
pub fn request_is_chunked(headers_blob: &str) -> bool {
    for line in headers_blob.lines() {
        let Some(colon) = line.find(':') else {
            continue;
        };
        let name = &line[..colon];
        if !name.eq_ignore_ascii_case("transfer-encoding") {
            continue;
        }
        let value = line[colon + 1..].trim();
        for tok in value.split(',') {
            if tok.trim().eq_ignore_ascii_case("chunked") {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ct_eq_token_checks_bytes_and_length() {
        assert!(ct_eq_token("abc123", "abc123"));
        assert!(!ct_eq_token("abc123", "abc124"));
        assert!(!ct_eq_token("abc", "abc123"));
        assert!(!ct_eq_token("ABC123", "abc123"));
        assert!(ct_eq_token("", ""));
    }

    #[test]
    fn extract_token_rejects_duplicates() {
        assert_eq!(extract_token("a=1&token=xyz&b=2"), Some("xyz"));
        assert_eq!(extract_token("token=a&token=b"), None);
        assert_eq!(extract_token("token&token=b"), None);
        assert_eq!(extract_token("a=1"), None);
    }

    #[test]
    fn extract_bearer_is_case_insensitive_on_header_and_scheme() {
        let h = "Host: localhost\r\nauthorization: bEaReR AbC123\r\n";
        assert_eq!(extract_bearer(h), Some("AbC123"));
        assert_eq!(extract_bearer("Authorization: Basic abc\r\n"), None);
        assert_eq!(extract_bearer("Authorization: Bearer   \r\n"), None);
    }

    #[test]
    fn presented_bearer_prefers_header_over_query() {
        assert_eq!(presented_bearer("token=q", Some("h")), "h");
        assert_eq!(presented_bearer("token=q", None), "q");
        assert_eq!(presented_bearer("", None), "");
    }

    #[test]
    fn request_is_chunked_detects_token_in_list() {
        assert!(!request_is_chunked("Content-Length: 5\r\n"));
        assert!(request_is_chunked("Transfer-Encoding: chunked\r\n"));
        assert!(request_is_chunked("transfer-encoding: gzip, CHUNKED\r\n"));
        assert!(!request_is_chunked("Transfer-Encoding: gzip\r\n"));
    }
}
