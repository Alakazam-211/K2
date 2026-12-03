//! The time claims of a JWT (`exp`, `nbf`, `iat`) are NumericDate values
//! (RFC 7519 §2): JSON numbers. A token that carries one as anything else
//! (a string, a bool, null, an object) is refused by every K2 verifier,
//! never read as if the claim were absent.

use serde_json::{Map, Value};

/// The time claims every verifier checks the type of.
pub const TIME_CLAIMS: [&str; 3] = ["exp", "nbf", "iat"];

/// The first of `exp`, `nbf`, `iat` that `claims` carries as something
/// other than a JSON number; `None` when each is a number or absent.
pub fn mistyped(claims: &Map<String, Value>) -> Option<&'static str> {
    TIME_CLAIMS.into_iter().find(|c| claims.get(*c).is_some_and(|v| !v.is_number()))
}

/// [`mistyped`] on the unverified payload of `token`: only to word a
/// refusal the library already made (it reads a required claim of the
/// wrong type as a missing one), never to accept anything.
pub fn mistyped_in(token: &str) -> Option<&'static str> {
    use base64::Engine as _;
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    let claims: Map<String, Value> = serde_json::from_slice(&bytes).ok()?;
    mistyped(&claims)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn obj(v: Value) -> Map<String, Value> {
        v.as_object().expect("an object").clone()
    }

    #[test]
    fn numbers_and_absent_claims_pass() {
        assert_eq!(mistyped(&obj(json!({}))), None);
        assert_eq!(mistyped(&obj(json!({"exp": 1, "nbf": 0, "iat": 1.5}))), None);
    }

    #[test]
    fn the_unverified_payload_is_read_for_the_wording_only() {
        use base64::Engine as _;
        let b64 = |v: Value| base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string());
        assert_eq!(mistyped_in(&format!("h.{}.s", b64(json!({"exp": "1"})))), Some("exp"));
        assert_eq!(mistyped_in(&format!("h.{}.s", b64(json!({"exp": 1})))), None);
        assert_eq!(mistyped_in("not-a-token"), None);
        assert_eq!(mistyped_in("h.%%%.s"), None);
    }

    #[test]
    fn each_time_claim_of_another_type_is_named() {
        for c in TIME_CLAIMS {
            for bad in [json!("1800000000"), json!(true), Value::Null, json!({"n": 1}), json!([1])] {
                let mut m = obj(json!({"exp": 1, "nbf": 1, "iat": 1}));
                m.insert(c.to_string(), bad.clone());
                assert_eq!(mistyped(&m), Some(c), "{c} = {bad}");
            }
        }
    }
}
