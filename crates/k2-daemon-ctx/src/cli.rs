//! Pure `/cli/*` response and query-parameter helpers shared by daemon route
//! modules and extracted subsystem crates.

use std::collections::HashMap;

pub use crate::cli_response::CliResponse;

/// Serialize a `Result<T, String>` into either a 200 JSON body or a 400
/// `{"error": "..."}`.
pub fn respond<T: serde::Serialize>(r: Result<T, String>) -> CliResponse {
    match r {
        Ok(v) => CliResponse::ok_json(
            serde_json::to_string(&v).unwrap_or_else(|e| format!("{{\"error\":\"{}\"}}", e)),
        ),
        Err(e) => CliResponse::bad_request(e),
    }
}

/// Wrap `Ok(())` success into `{"success":true}` JSON.
pub fn respond_unit(r: Result<(), String>) -> CliResponse {
    match r {
        Ok(()) => CliResponse::ok_json(r#"{"success":true}"#.to_string()),
        Err(e) => CliResponse::bad_request(e),
    }
}

pub fn str_param(params: &HashMap<String, String>, key: &str) -> String {
    params.get(key).cloned().unwrap_or_default()
}

pub fn opt_param(params: &HashMap<String, String>, key: &str) -> Option<String> {
    params.get(key).cloned().filter(|s| !s.is_empty())
}

pub fn bool_param(params: &HashMap<String, String>, key: &str) -> bool {
    matches!(
        params.get(key).map(|v| v.as_str()),
        Some("1") | Some("true") | Some("on")
    )
}

/// Wiki seed on workspace add/open/create. Default ON; opt out with
/// `no_wiki=1` or `seed_wiki=0|false|off|no`.
pub fn seed_wiki_wanted(params: &HashMap<String, String>) -> bool {
    if bool_param(params, "no_wiki") {
        return false;
    }
    match opt_param(params, "seed_wiki").as_deref() {
        Some("0") | Some("false") | Some("off") | Some("no") => false,
        _ => true,
    }
}

/// Cwd `AGENTS.md` generate on workspace add/open/create. Default ON;
/// opt out with `no_agents_md=1` or `seed_agents_md=0|false|off|no`.
pub fn agents_md_wanted(params: &HashMap<String, String>) -> bool {
    if bool_param(params, "no_agents_md") {
        return false;
    }
    match opt_param(params, "seed_agents_md").as_deref() {
        Some("0") | Some("false") | Some("off") | Some("no") => false,
        _ => true,
    }
}

/// Leftover harness fan-out on workspace add/open/create. Default OFF;
/// opt in with `fanout=1|true|on`.
pub fn fanout_wanted(params: &HashMap<String, String>) -> bool {
    bool_param(params, "fanout")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn params(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    }

    #[test]
    fn respond_serializes_ok_and_wraps_err() {
        let ok = respond(Ok(serde_json::json!({ "count": 3 })));
        assert_eq!(ok.status, "200 OK");
        assert_eq!(ok.body, r#"{"count":3}"#);

        let err = respond::<()>(Err("bad input".into()));
        assert_eq!(err.status, "400 Bad Request");
        let parsed: serde_json::Value = serde_json::from_str(&err.body).expect("json");
        assert_eq!(parsed["error"], "bad input");
    }

    #[test]
    fn respond_unit_wraps_success_and_err() {
        let ok = respond_unit(Ok(()));
        assert_eq!(ok.status, "200 OK");
        assert_eq!(ok.body, r#"{"success":true}"#);

        let err = respond_unit(Err("denied".into()));
        assert_eq!(err.status, "400 Bad Request");
        let parsed: serde_json::Value = serde_json::from_str(&err.body).expect("json");
        assert_eq!(parsed["error"], "denied");
    }

    #[test]
    fn param_helpers_handle_missing_empty_and_bools() {
        let p = params(&[("a", "hello"), ("empty", ""), ("flag", "on"), ("no", "0")]);
        assert_eq!(str_param(&p, "a"), "hello");
        assert_eq!(str_param(&p, "missing"), "");
        assert_eq!(opt_param(&p, "a"), Some("hello".into()));
        assert_eq!(opt_param(&p, "empty"), None);
        assert_eq!(opt_param(&p, "missing"), None);
        assert!(bool_param(&p, "flag"));
        assert!(!bool_param(&p, "no"));
        assert!(!bool_param(&p, "missing"));
    }

    #[test]
    fn seed_wiki_wanted_defaults_on() {
        assert!(seed_wiki_wanted(&HashMap::new()));
        assert!(seed_wiki_wanted(&params(&[("path", "/tmp/x")])));
        assert!(seed_wiki_wanted(&params(&[("seed_wiki", "1")])));
    }

    #[test]
    fn seed_wiki_wanted_opts_out() {
        assert!(!seed_wiki_wanted(&params(&[("no_wiki", "1")])));
        assert!(!seed_wiki_wanted(&params(&[("no_wiki", "true")])));
        assert!(!seed_wiki_wanted(&params(&[("seed_wiki", "0")])));
        assert!(!seed_wiki_wanted(&params(&[("seed_wiki", "false")])));
        assert!(
            !seed_wiki_wanted(&params(&[("no_wiki", "1"), ("seed_wiki", "1")])),
            "no_wiki wins over seed_wiki=1"
        );
    }

    #[test]
    fn agents_md_wanted_defaults_on() {
        assert!(agents_md_wanted(&HashMap::new()));
        assert!(agents_md_wanted(&params(&[("path", "/tmp/x")])));
        assert!(agents_md_wanted(&params(&[("seed_agents_md", "1")])));
    }

    #[test]
    fn agents_md_wanted_opts_out() {
        assert!(!agents_md_wanted(&params(&[("no_agents_md", "1")])));
        assert!(!agents_md_wanted(&params(&[("no_agents_md", "true")])));
        assert!(!agents_md_wanted(&params(&[("seed_agents_md", "0")])));
        assert!(!agents_md_wanted(&params(&[("seed_agents_md", "false")])));
        assert!(
            !agents_md_wanted(&params(&[("no_agents_md", "1"), ("seed_agents_md", "1")])),
            "no_agents_md wins over seed_agents_md=1"
        );
    }

    #[test]
    fn fanout_wanted_defaults_off() {
        assert!(!fanout_wanted(&HashMap::new()));
        assert!(!fanout_wanted(&params(&[("path", "/tmp/x")])));
        assert!(fanout_wanted(&params(&[("fanout", "1")])));
        assert!(fanout_wanted(&params(&[("fanout", "true")])));
        assert!(fanout_wanted(&params(&[("fanout", "on")])));
        assert!(!fanout_wanted(&params(&[("fanout", "0")])));
    }
}
