//! The K2 Connect account database ("account server": k2.dev sign-in,
//! purchased subdomains, the lease RPC): which base URLs a client may be
//! told to use, and the check a base must pass before any password or
//! token is sent to it (0.46.19, `/boot-status` feature
//! [`FEATURE`]).
//!
//! Why: the account database is moving off Supabase to a server of ours.
//! A wrong base URL must fail loudly, never send a password to whatever
//! answers there (the wildcard `*.k2.dev` answers every name through the
//! relay). So before a password grant to any base that is not the
//! Supabase project, a client asks `GET <base>/auth/v1/health` and
//! accepts the base only when ALL of these hold ([`verdict`]):
//!
//! * the answer is HTTP 200, from the host asked: redirects are never
//!   followed, and a 3xx is a failure that names where it pointed;
//! * it carries the header `X-K2-DB: 1` (set by our server's Caddy);
//! * its body is a GoTrue health answer: a JSON object with a non-empty
//!   string `version` and a non-empty string `name` (`description`, when
//!   present, a string).
//!
//! What the check is for, and what it is not: it catches a base that is
//! not our account server (a typo, an expired domain, a parked page, the
//! wildcard's 404). It is NOT proof against a hostile server: anyone can
//! send that header and that body. Authenticity rests on TLS plus the exact
//! allow-list for a served base, and on the owner for an override.
//!
//! A failed check is an error naming the host and what failed
//! ([`refusal`]); nothing falls back to another host. A client checks
//! again when the database answers 401 or 403 ([`recheck_refusal`]).
//!
//! Which bases are checked ([`guard_applies`]): every `https://` base that
//! is not [`SUPABASE_URL`]. A plain `http://` base is only ever this
//! computer (the base URL rules refuse plain http elsewhere), set by the
//! owner for a local stand-in; it is not checked.
//!
//! The daemon may be told the base by the relay list's answer
//! ([`SERVED_HEADER`]); it takes only a base on [`ALLOWED_SERVED`]
//! ([`served_allowed`]), and only after the check passes. The owner's
//! own setting always wins over a served base.
//!
//! Which bases a build may use come from its brand file
//! (`control.account_db`): the first is the default ([`DEFAULT`]), and the
//! relay list may serve only those. Our brands list the Supabase project,
//! `https://db.k5.dev` and `https://db.k2.dev`. A brand that isn't ours
//! lists its own or none; with none there is no default and nothing a
//! relay list serves is taken, so a client its owner has not told a base
//! has no account server ([`none_set_up`]) and sends nothing.
//!
//! The daemon (`k2_core::connect_db`) and the k5 CLI use this module, so
//! both refuse with the same words; the bash CLI copies them
//! (`cli/src/connect-account.sh`), and `tests/cli/connect_db_guard.sh`
//! runs the same table against it and the binary.

/// The Supabase project that has always backed k2.dev accounts: the one
/// base the check skips ([`guard_applies`]).
pub const SUPABASE_URL: &str = "https://ttgcalfrzzgkxnfepkiu.supabase.co";

/// The only bases the relay list may serve, from the brand file's
/// `control.account_db`: exact origins, no trailing slash. Empty in a
/// brand that lists none.
pub const ALLOWED_SERVED: &[&str] = crate::hosts::ACCOUNT_DB;

/// The account server's public anon key, from the brand file's
/// `control.account_db_anon_key`: every client sends it as `apikey`, and
/// only it. `None` (a brand that names none): no apikey is sent at all,
/// never ours.
pub const ANON_KEY: Option<&str> = crate::hosts::ACCOUNT_DB_ANON_KEY;

/// The default account server: the first of [`ALLOWED_SERVED`]. `None`:
/// this build has no account server unless its owner sets one.
pub const DEFAULT: Option<&str> = match ALLOWED_SERVED {
    [first, ..] => Some(*first),
    [] => None,
};

/// The route the check asks.
pub const HEALTH_PATH: &str = "/auth/v1/health";

/// The header our account server marks its answers with, and its value.
pub const MARK_HEADER: &str = "X-K2-DB";
pub const MARK_VALUE: &str = "1";

/// The relay list's header that names the account database base.
pub const SERVED_HEADER: &str = "X-K2-DB-Base";

/// `/boot-status` feature key: this K2 checks the account server before
/// signing in to it and follows a served base.
pub const FEATURE: &str = "connect-db-guard-v1";

/// How long one check may take, in seconds.
pub const CHECK_TIMEOUT_SECS: u64 = 10;

/// The most of the health answer's body a client reads.
pub const MAX_HEALTH_BODY: usize = 16 * 1024;

/// Whether `base` (already normalized: no trailing slash) must pass the
/// check before a password or token is sent to it.
pub fn guard_applies(base: &str) -> bool {
    base != SUPABASE_URL && base.starts_with("https://")
}

/// A served base, when it is on [`ALLOWED_SERVED`] (see
/// [`served_allowed_in`]) and, if it is under k2.dev, k2.dev is still
/// trusted ([`crate::hosts::k2_dev_trusted_now`]): from 2027-04-15 a relay
/// list may no longer point this build at db.k2.dev, whoever then holds
/// the name.
pub fn served_allowed(raw: &str) -> Option<&'static str> {
    served_allowed_in(ALLOWED_SERVED, raw)
}

/// [`served_allowed`] with k2.dev's trust given.
pub fn served_allowed_at(raw: &str, k2_dev_trusted: bool) -> Option<&'static str> {
    served_allowed_in_at(ALLOWED_SERVED, raw, k2_dev_trusted)
}

/// A served base, when it is on `list`: surrounding white space and ONE
/// trailing `/` are dropped, everything else must match exactly (case
/// included). An empty list takes none. A base under k2.dev is taken only
/// while k2.dev is trusted ([`crate::hosts::k2_dev_trusted_now`]): every
/// caller (the daemon's resolution and its relay-list offer) comes through
/// here, so none adopts db.k2.dev after the cutoff.
pub fn served_allowed_in<'a>(list: &[&'a str], raw: &str) -> Option<&'a str> {
    served_allowed_in_at(list, raw, crate::hosts::k2_dev_trusted_now())
}

/// [`served_allowed_in`] with k2.dev's trust given.
pub fn served_allowed_in_at<'a>(list: &[&'a str], raw: &str, k2_dev_trusted: bool) -> Option<&'a str> {
    let t = raw.trim();
    let t = t.strip_suffix('/').unwrap_or(t);
    list.iter().copied().find(|a| *a == t).filter(|b| k2_dev_trusted || !crate::hosts::names_k2_dev(b))
}

/// The line a client prints (after `Error: `) when this build has no
/// account server ([`DEFAULT`] is `None`) and its owner set none.
pub fn none_set_up() -> String {
    format!(
        "{} has no account server set up, so there is nothing to sign in to. Nothing was sent anywhere.",
        k2_brand::PRODUCT_NAME
    )
}

/// The base's `host[:port]` as written (what every line names).
pub fn netloc(base: &str) -> &str {
    let rest = base
        .split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(base);
    rest.split(['/', '?', '#']).next().unwrap_or(rest)
}

/// The `host[:port]` a `Location` names, or `None` for a relative one
/// (same host).
fn location_netloc(location: &str) -> Option<&str> {
    let l = location.trim();
    let rest = if let Some((scheme, rest)) = l.split_once("://") {
        if scheme.is_empty() || !scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'-' || b == b'.') {
            return None;
        }
        rest
    } else {
        l.strip_prefix("//")?
    };
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    (!host.is_empty()).then_some(host)
}

/// Why a base failed the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failed {
    /// No answer at all (DNS, connect, TLS, timeout): the client's words.
    Unreachable(String),
    /// A 3xx. `to`: the other host its `Location` named (`None`: the same
    /// host, a relative `Location`, or none).
    Redirect { status: u16, to: Option<String> },
    /// Any other status than 200.
    Status(u16),
    /// No `X-K2-DB: 1` header.
    NoMark,
    /// The body is not a GoTrue health answer.
    NotHealth,
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failed::Unreachable(e) => write!(f, "could not reach it: {e}"),
            Failed::Redirect { to: Some(h), .. } => write!(f, "it redirects to another host ({h})"),
            Failed::Redirect { status, to: None } => {
                write!(f, "it answered a redirect (HTTP {status}), not 200")
            }
            Failed::Status(s) => write!(f, "it answered HTTP {s}, not 200"),
            Failed::NoMark => write!(f, "its answer has no {MARK_HEADER}: {MARK_VALUE} header"),
            Failed::NotHealth => write!(f, "its answer is not an account server health check"),
        }
    }
}

/// The check's verdict on one answer to `GET <base>/auth/v1/health`:
/// its status, its `X-K2-DB` and `Location` headers (`None`: absent), and
/// its body (read only for a 200). Pure.
pub fn verdict(
    base: &str,
    status: u16,
    mark: Option<&str>,
    location: Option<&str>,
    body: &[u8],
) -> Result<(), Failed> {
    if (300..400).contains(&status) {
        let asked = netloc(base);
        let to = location
            .and_then(location_netloc)
            .filter(|h| !h.eq_ignore_ascii_case(asked))
            .map(str::to_string);
        return Err(Failed::Redirect { status, to });
    }
    if status != 200 {
        return Err(Failed::Status(status));
    }
    if mark.map(str::trim) != Some(MARK_VALUE) {
        return Err(Failed::NoMark);
    }
    if is_health(body) {
        Ok(())
    } else {
        Err(Failed::NotHealth)
    }
}

/// A GoTrue health answer: `{"version": "...", "name": "...",
/// "description": "..."}`, `version` and `name` non-empty strings.
pub fn is_health(body: &[u8]) -> bool {
    let Ok(serde_json::Value::Object(o)) = serde_json::from_slice::<serde_json::Value>(body) else {
        return false;
    };
    let text = |k: &str| matches!(o.get(k), Some(serde_json::Value::String(s)) if !s.trim().is_empty());
    let description_ok = matches!(o.get("description"), None | Some(serde_json::Value::String(_)));
    text("version") && text("name") && description_ok
}

/// The line a client prints (after `Error: `) when the check fails before
/// anything was sent.
pub fn refusal(base: &str, why: &Failed) -> String {
    format!(
        "the account server {} failed its check: {why}. Nothing was sent to it.",
        netloc(base)
    )
}

/// The line when the database refused a sign-in or a token (401/403) and
/// the check run again then fails.
pub fn recheck_refusal(base: &str, why: &Failed) -> String {
    format!(
        "the account server {} refused the request and now fails its check: {why}.",
        netloc(base)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const OK: &[u8] = br#"{"version":"v2.170.0","name":"GoTrue","description":"GoTrue is a user registration and authentication API"}"#;
    const BASE: &str = "https://db.example.test";

    /// Our three, in order: the Supabase project is the default.
    const OURS: [&str; 3] = ["https://ttgcalfrzzgkxnfepkiu.supabase.co", "https://db.k5.dev", "https://db.k2.dev"];

    /// The allow-list and the default are the brand file's: today's three
    /// in ours, the brand's own (or none) in another.
    #[test]
    fn the_allow_list_and_the_default_are_the_brand_s() {
        assert_eq!(ALLOWED_SERVED, k2_brand::control::ACCOUNT_DB);
        assert_eq!(DEFAULT, ALLOWED_SERVED.first().copied());
        if k2_brand::IS_OURS {
            assert_eq!(ALLOWED_SERVED, OURS);
            assert_eq!(DEFAULT, Some(SUPABASE_URL));
        }
        assert_eq!(ANON_KEY, k2_brand::control::ACCOUNT_DB_ANON_KEY);
        if k2_brand::IS_OURS {
            assert_eq!(ANON_KEY, Some(OUR_ANON_KEY));
        } else {
            assert_ne!(ANON_KEY, Some(OUR_ANON_KEY), "a brand that isn't ours never carries our key");
        }
    }

    /// Our anon key (brand/k2's `control.account_db_anon_key`).
    const OUR_ANON_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6InR0Z2NhbGZyenpna3huZmVwa2l1Iiwicm9sZSI6ImFub24iLCJpYXQiOjE3ODA1MDIyMzksImV4cCI6MjA5NjA3ODIzOX0.L28xgtYkPEj5eCNDGO5Zf5xxhdKQLxKD8c1CJRHNqI8";

    /// After k2.dev's trust ends a relay list may no longer serve a k2.dev
    /// base, even one the brand lists; the others are untouched.
    #[test]
    fn a_served_k2_dev_base_is_refused_after_k2_dev_s_trust_ends() {
        for b in ALLOWED_SERVED {
            let k2 = crate::hosts::names_k2_dev(b);
            assert_eq!(served_allowed_at(b, true), Some(*b), "{b}");
            assert_eq!(served_allowed_at(b, false).is_some(), !k2, "{b}");
        }
        if k2_brand::IS_OURS {
            assert_eq!(served_allowed_at("https://db.k2.dev", true), Some("https://db.k2.dev"));
            assert_eq!(served_allowed_at("https://db.k2.dev/", false), None);
            assert_eq!(served_allowed_at("https://db.k5.dev", false), Some("https://db.k5.dev"));
        }
    }

    /// A brand that isn't ours never takes one of our bases from a relay
    /// list unless its brand file lists it: with none listed (brand/xy)
    /// there is no default and every served base is refused.
    #[test]
    fn a_brand_that_isn_t_ours_takes_no_base_of_ours_it_does_not_list() {
        for ours in OURS {
            assert_eq!(served_allowed_in(&[], ours), None, "{ours}");
            assert_eq!(served_allowed_in(&["https://db.partner.example"], ours), None, "{ours}");
            if !k2_brand::IS_OURS {
                assert_eq!(served_allowed(ours).is_some(), ALLOWED_SERVED.contains(&ours), "{ours}");
            }
        }
        assert_eq!(
            served_allowed_in(&["https://db.partner.example"], "https://db.partner.example/"),
            Some("https://db.partner.example")
        );
        assert_eq!(
            served_allowed_in(&["https://db.partner.example", "https://db.k5.dev"], "https://db.k5.dev"),
            Some("https://db.k5.dev")
        );
        if ALLOWED_SERVED.is_empty() {
            assert_eq!(DEFAULT, None);
            assert_eq!(served_allowed("https://db.k2.dev"), None);
        }
        let line = none_set_up();
        assert!(line.starts_with(&format!("{} has no account server set up", k2_brand::PRODUCT_NAME)), "{line}");
        assert!(line.ends_with("Nothing was sent anywhere."), "{line}");
    }

    #[test]
    fn the_allow_list_is_the_three_exact_origins() {
        for ok in ["https://db.k2.dev", " https://db.k2.dev/ ", "https://db.k5.dev", SUPABASE_URL] {
            assert!(served_allowed_in(&OURS, ok).is_some(), "{ok:?}");
        }
        for bad in [
            "",
            "http://db.k2.dev",
            "https://DB.k2.dev",
            "https://db.k2.dev//",
            "https://db.k2.dev:443",
            "https://db.k2.dev/x",
            "https://evil.db.k2.dev",
            "https://db.k2.dev.evil.test",
            "https://u@db.k2.dev",
            "https://acme.k2.dev",
            "https://db.k3.dev",
        ] {
            assert_eq!(served_allowed_in(&OURS, bad), None, "{bad:?} must not be served");
        }
    }

    #[test]
    fn which_bases_are_checked() {
        assert!(!guard_applies(SUPABASE_URL));
        assert!(guard_applies("https://db.k2.dev"));
        assert!(guard_applies("https://db.k5.dev"));
        assert!(guard_applies("https://127.0.0.1:8443"));
        assert!(!guard_applies("http://127.0.0.1:5999"));
    }

    #[test]
    fn the_real_shape_passes() {
        assert_eq!(verdict(BASE, 200, Some("1"), None, OK), Ok(()));
        assert_eq!(verdict(BASE, 200, Some(" 1 "), None, OK), Ok(()));
        // Without a description is still GoTrue-shaped.
        assert_eq!(verdict(BASE, 200, Some("1"), None, br#"{"version":"v2","name":"GoTrue"}"#), Ok(()));
    }

    #[test]
    fn a_404_fails() {
        assert_eq!(verdict(BASE, 404, Some("1"), None, OK), Err(Failed::Status(404)));
        assert_eq!(verdict(BASE, 401, None, None, b""), Err(Failed::Status(401)));
    }

    #[test]
    fn a_200_without_the_mark_fails() {
        assert_eq!(verdict(BASE, 200, None, None, OK), Err(Failed::NoMark));
        assert_eq!(verdict(BASE, 200, Some("0"), None, OK), Err(Failed::NoMark));
        assert_eq!(verdict(BASE, 200, Some("true"), None, OK), Err(Failed::NoMark));
    }

    #[test]
    fn a_body_that_is_not_gotrue_fails() {
        for body in [
            &b""[..],
            b"<html>404</html>",
            b"[]",
            b"{}",
            br#"{"ok":true}"#,
            br#"{"version":"v2"}"#,
            br#"{"name":"GoTrue"}"#,
            br#"{"version":"","name":"GoTrue"}"#,
            br#"{"version":2,"name":"GoTrue"}"#,
            br#"{"version":"v2","name":"GoTrue","description":7}"#,
        ] {
            assert_eq!(
                verdict(BASE, 200, Some("1"), None, body),
                Err(Failed::NotHealth),
                "{}",
                String::from_utf8_lossy(body)
            );
        }
    }

    #[test]
    fn a_redirect_fails_and_names_another_host() {
        assert_eq!(
            verdict(BASE, 302, Some("1"), Some("https://evil.example/auth/v1/health"), OK),
            Err(Failed::Redirect { status: 302, to: Some("evil.example".into()) })
        );
        assert_eq!(
            verdict(BASE, 301, None, Some("//evil.example:8443/x"), b""),
            Err(Failed::Redirect { status: 301, to: Some("evil.example:8443".into()) })
        );
        // The same host, or a relative Location: still not a 200.
        assert_eq!(
            verdict(BASE, 307, Some("1"), Some("https://DB.example.test/other"), OK),
            Err(Failed::Redirect { status: 307, to: None })
        );
        assert_eq!(
            verdict(BASE, 308, None, Some("/elsewhere"), b""),
            Err(Failed::Redirect { status: 308, to: None })
        );
        assert_eq!(verdict(BASE, 302, None, None, b""), Err(Failed::Redirect { status: 302, to: None }));
    }

    #[test]
    fn the_lines_name_the_host_and_what_failed() {
        let base = "https://db.example.test:8443/base";
        assert_eq!(netloc(base), "db.example.test:8443");
        assert_eq!(
            refusal(base, &Failed::NoMark),
            "the account server db.example.test:8443 failed its check: its answer has no X-K2-DB: 1 header. Nothing was sent to it."
        );
        assert_eq!(
            refusal(base, &Failed::Redirect { status: 302, to: Some("evil.example".into()) }),
            "the account server db.example.test:8443 failed its check: it redirects to another host (evil.example). Nothing was sent to it."
        );
        assert_eq!(
            refusal(base, &Failed::Status(404)),
            "the account server db.example.test:8443 failed its check: it answered HTTP 404, not 200. Nothing was sent to it."
        );
        assert_eq!(
            refusal(base, &Failed::NotHealth),
            "the account server db.example.test:8443 failed its check: its answer is not an account server health check. Nothing was sent to it."
        );
        assert_eq!(
            refusal(base, &Failed::Unreachable("timed out".into())),
            "the account server db.example.test:8443 failed its check: could not reach it: timed out. Nothing was sent to it."
        );
        assert_eq!(
            recheck_refusal(base, &Failed::Status(404)),
            "the account server db.example.test:8443 refused the request and now fails its check: it answered HTTP 404, not 200."
        );
    }
}
