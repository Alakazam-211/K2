//! `k5 connect logout`, as the shell CLI's `cmd_connect` and
//! `cmd_connect_logout` answer it (`cli/src/connect-account.sh`):
//!
//! 1. `_connect_db_resolve` ([`resolve`]): the account server's base URL
//!    (`K2_CONNECT_DB_URL`, then, when there is a saved access token to
//!    send, this computer's daemon's answer (0.46.19,
//!    [`super::guard::ask_daemon`]), then the `connectDbUrl` setting, then
//!    the built-in one), and a line on stderr when it is not the built-in
//!    one.
//! 2. A word after `logout`: `Usage: k2 connect logout`, exit 2.
//! 3. The saved access token (`_connect_account_read`'s first field).
//!    When there is one: a best-effort `POST <base>/auth/v1/logout` with
//!    the token as `Authorization: Bearer`, the anon key as `apikey`, an
//!    empty body and 10 s; whatever comes back (or doesn't) is ignored.
//!    0.46.19: first the account server check for a base that needs it
//!    ([`super::guard::check`]); a failure sends nothing and says nothing.
//! 4. `connect-account.json` goes, and two lines on stdout; exit 0.
//!
//! The token goes in that one header only: no child runs, so it is in no
//! argv, environment or log line.
//!
//! HTTPS to another computer goes through the person's proxy as the
//! shell's Python urllib reads it ([`python_proxy`]); a setting that
//! Python reads and the binary doesn't (another scheme: Python sends a
//! plain CONNECT to that host) sends nothing, and the lines and exit are
//! the same (the request is best-effort, its answer never read).
//!
//! Handed to the shell ([`run`] returns `None`), before anything is
//! printed or sent: a base URL the binary doesn't send itself (an IPv6
//! address, a port it can't read), and a settings or account file the
//! shell's Python reads otherwise (not UTF-8, nested too deep).
//!
//! Where it differs: the request's head is the binary's own (curl's
//! shape) where the shell's Python sends urllib's; the account server's
//! answer is never read by either.

use super::{field_text, load};
use crate::exit::Exit;
use crate::out::json::Value;
use crate::out::{self, py};
use crate::transport::proxy::{Proxy, Route};
use crate::transport::wire::{self, Body, Method, Request, Target};
use k2_client::cli_name;
use k2_client::hosts::ZONE_SUFFIX;
use std::path::Path;
use std::time::{Duration, Instant};

/// The built-in account server (`_K2_SUPABASE_URL` in ours): the brand
/// file's first account database. `None`: this build has none, and
/// [`resolve`] gives an empty base when nothing else names one.
pub const DEFAULT_URL: Option<&str> = k2_client::account_db::DEFAULT;
/// Its public anon key (`_K2_SUPABASE_ANON_KEY` in ours): not a secret,
/// the desktop client ships it too. The brand's own (`control.
/// account_db_anon_key`); `None`: no Apikey is sent, never ours.
pub const ANON_KEY: Option<&str> = k2_client::account_db::ANON_KEY;

/// `req` with the `Apikey` header when there is a `key`, without it when
/// there is none.
pub fn with_anon_key(req: crate::transport::urllib::Request, key: Option<&str>) -> crate::transport::urllib::Request {
    match key {
        Some(k) => req.header("Apikey", k),
        None => req,
    }
}
/// The setting that names the account server.
pub const ENV_URL: &str = "K2_CONNECT_DB_URL";
/// The route.
pub const LOGOUT: &str = "/auth/v1/logout";
/// `urlopen(..., timeout=10)`.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// The Python's `normalize`: the URL less trailing `/`s, or why not.
pub fn normalize(raw: &str) -> Result<String, &'static str> {
    let t = raw.trim_matches(super::super::py_space);
    if t.chars()
        .any(|c| super::super::py_space(c) || (c as u32) < 32)
    {
        return Err("must not contain spaces");
    }
    let rest = if let Some(r) = t.strip_prefix("https://") {
        r
    } else if let Some(r) = t.strip_prefix("http://") {
        let auth = authority(r);
        let host = if let Some(h) = auth.strip_prefix('[') {
            h.split(']').next().unwrap_or("")
        } else {
            auth.split(':').next().unwrap_or("")
        };
        if !matches!(host, "127.0.0.1" | "localhost" | "::1") {
            return Err("must be an https:// URL (plain http:// only to localhost)");
        }
        r
    } else {
        return Err("must be an https:// URL");
    };
    let auth = authority(rest);
    if auth.is_empty() {
        return Err("has no host");
    }
    if auth.contains('@') {
        return Err("must not carry a user name or password");
    }
    if rest.contains('?') || rest.contains('#') {
        return Err("must not carry a query or fragment");
    }
    Ok(t.trim_end_matches('/').to_string())
}

/// `rest.split("/")[0].split("?")[0].split("#")[0]`.
fn authority(rest: &str) -> &str {
    let a = rest.split('/').next().unwrap_or("");
    let a = a.split('?').next().unwrap_or("");
    a.split('#').next().unwrap_or("")
}

/// `_connect_db_resolve`: the base URL and its lines on stderr. Any
/// failure to read the settings file is no setting (the Python's
/// `except Exception`). `ask` is the daemon's answer, asked only when
/// `K2_CONNECT_DB_URL` gives no base (0.46.19; [`super::guard::ask_daemon`],
/// or `|| None` where the shell doesn't ask).
pub fn resolve(
    env: Option<String>,
    settings: &Path,
    ask: impl FnOnce() -> Option<(String, String)>,
) -> (String, Vec<String>) {
    resolve_in(DEFAULT_URL, env, settings, ask)
}

/// [`resolve`] for a brand whose default account server is `default`. With
/// none, and nothing else naming one, the base is empty: no account server.
pub fn resolve_in(
    default: Option<&str>,
    env: Option<String>,
    settings: &Path,
    ask: impl FnOnce() -> Option<(String, String)>,
) -> (String, Vec<String>) {
    let c = cli_name!();
    let mut lines = Vec::new();
    let env = env.unwrap_or_default();
    let env = env.trim_matches(super::super::py_space);
    if !env.is_empty() {
        match normalize(env) {
            Ok(url) => {
                lines.push(format!(
                    "{c} connect: account server {url} (from {ENV_URL})"
                ));
                return (url, lines);
            }
            Err(why) => lines.push(format!("{c} connect: {ENV_URL} ignored: {why}")),
        }
    }
    // The daemon's answer: its default is ours; any other source with a
    // base the rules take, and the line that says where it came from.
    if let Some((d_url, d_src)) = ask() {
        if d_src == "default" && !d_url.is_empty() {
            return (default.unwrap_or_default().to_string(), lines);
        }
        if let (Some(words), false) = (super::guard::source_words(&d_src), d_url.is_empty()) {
            if let Ok(url) = normalize(&d_url) {
                lines.push(format!("{c} connect: account server {url} ({words})"));
                return (url, lines);
            }
        }
    }
    // `json.load(f).get("connectDbUrl") or ""`, any exception "".
    let setting = match load(settings) {
        Some(Some(Value::Object(pairs))) => match super::super::get(&pairs, "connectDbUrl") {
            Some(v @ Value::Str(_)) if py::truthy(v) => py::str_of(v),
            _ => String::new(),
        },
        _ => String::new(),
    };
    if !setting.trim_matches(super::super::py_space).is_empty() {
        match normalize(&setting) {
            Ok(url) => {
                lines.push(format!(
                    "{c} connect: account server {url} (from the connectDbUrl setting)"
                ));
                return (url, lines);
            }
            Err(why) => lines.push(format!("{c} connect: setting connectDbUrl ignored: {why}")),
        }
    }
    (default.unwrap_or_default().to_string(), lines)
}

/// Where the logout goes: the target, the `Host` header and the path.
pub fn target(base: &str) -> Option<(Target, String, String)> {
    let (tls, rest) = if let Some(r) = base.strip_prefix("https://") {
        (true, r)
    } else {
        (false, base.strip_prefix("http://")?)
    };
    let (auth, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let default = if tls { 443 } else { 80 };
    let (host, port) = match auth.rsplit_once(':') {
        Some((h, p)) => {
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            (h, Some(p.parse::<u16>().ok().filter(|p| *p != 0)?))
        }
        None => (auth, None),
    };
    let plain = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_');
    if host.is_empty() || !host.bytes().all(plain) {
        return None;
    }
    if !path
        .bytes()
        .all(|b| b.is_ascii_graphic() && !matches!(b, b'?' | b'#'))
    {
        return None;
    }
    let port_n = port.unwrap_or(default);
    let host_header = match port {
        Some(p) => format!("{host}:{p}"),
        None => host.to_string(),
    };
    let t = if tls {
        // The proxy rides beside the target ([`python_proxy`]): this is
        // the shell's Python, not curl.
        Target::Tls {
            host: host.to_string(),
            port: port_n,
            via: None,
        }
    } else {
        Target::Tcp {
            host: host.to_string(),
            port: port_n,
        }
    };
    Some((t, host_header, format!("{path}{LOGOUT}")))
}

/// The saved access token: `_connect_account_read`'s first field (empty
/// where its Python's `except` or a raise leaves nothing).
pub fn access_token(path: &Path) -> String {
    match load(path) {
        Some(Some(d)) => field_text(&d, "access_token").unwrap_or_default(),
        _ => String::new(),
    }
}

/// The two lines on stdout.
pub fn done_lines() -> String {
    let c = cli_name!();
    let zone = ZONE_SUFFIX.trim_start_matches('.');
    format!(
        "Logged out of {zone} account (cleared ~/{}/connect-account.json).\nTunnel pairing is unchanged. To unpair this device: {c} tunnel release --confirm\n",
        k2_client::paths::HOME_DIR_NAME
    )
}

/// `cmd_connect logout ...` after the router's checks; `words` are the
/// words after `logout`. `None`: the shell answers.
pub fn run(words: &[&str], home: &Path) -> Option<Exit> {
    let env = match std::env::var_os(ENV_URL) {
        Some(v) => Some(v.into_string().ok()?),
        None => None,
    };
    let account = home.join(super::ACCOUNT_FILE);
    let token = access_token(&account);
    let (base, notes) = resolve(env, &home.join("settings.json"), || {
        if token.is_empty() {
            return None;
        }
        crate::daemon::current().ok().and_then(|s| super::guard::ask_daemon(&s))
    });
    // No account server (an empty base): nothing to tell, the saved account
    // is only cleared.
    let to = if words.is_empty() && !token.is_empty() && !base.is_empty() {
        let (t, host, path) = target(&base)?;
        let direct = k2_client::proxy_rule::direct(&format!("{base}{LOGOUT}"));
        let via = match &t {
            Target::Tls { host: h, .. } if !direct => python_proxy(h, &host, true),
            _ => Ok(None),
        };
        Some((t, via, host, path))
    } else {
        None
    };
    for n in &notes {
        out::stderr_line(n);
    }
    if !words.is_empty() {
        out::stderr_line(&format!("Usage: {} connect logout", cli_name!()));
        return Some(Exit::Usage);
    }
    if let Some((t, Ok(via), host, path)) = to {
        if passes_check(&base, via.clone()) {
            send(&t, via.as_ref(), host, path, &token);
        }
    }
    if account.is_file() {
        let _ = std::fs::remove_file(&account);
    }
    Some(match out::stdout(&done_lines()) {
        Ok(()) => Exit::Ok,
        Err(e) => out::after_stdout_error(&e),
    })
}

/// The person's proxy for an `https://` account server that is not this
/// computer, as the shell's Python urllib reads it
/// ([`crate::transport::remote::python_route`]; `netloc` is the URL's
/// `host[:port]`). `Err`: a setting the binary doesn't read as Python
/// does, and the line that says so (only the scheme: the URL may hold
/// the proxy's password).
pub fn python_proxy(host: &str, netloc: &str, tls: bool) -> Result<Option<Proxy>, String> {
    use crate::transport::{proxy::python, remote};
    match remote::python_route(host, netloc, tls) {
        Route::Direct => Ok(None),
        Route::Via(p) => Ok(Some(p)),
        Route::Shell => Err(
            python::unsupported_line(&remote::python_proxy_env()).unwrap_or_else(|| {
                "Error: a proxy setting that is not UTF-8 is not supported".to_string()
            }),
        ),
    }
}

/// 0.46.19: whether the token may go to `base`: a base that needs no check,
/// or one that passes it now (through `via`, as the logout would go).
fn passes_check(base: &str, via: Option<Proxy>) -> bool {
    if !k2_client::account_db::guard_applies(base) {
        return true;
    }
    let Some((mut place, prefix)) = super::login::place(base) else {
        return false;
    };
    place.via = via;
    let ua = format!("k2-cli/{}", crate::embedded::version());
    super::guard::check(&place, &prefix, base, &ua).is_ok()
}

/// The best-effort POST: nothing it meets is shown. Through `via` (the
/// shell's Python's CONNECT, then TLS inside it) when there is one.
fn send(t: &Target, via: Option<&Proxy>, host: String, path: String, token: &str) {
    let deadline = Instant::now() + TIMEOUT;
    let conn = match (t, via) {
        (Target::Tls { host: h, port, .. }, Some(p)) => {
            let Ok(tcp) = crate::transport::urllib::tunnel(p, h, *port, TIMEOUT) else {
                return;
            };
            match crate::transport::tls::connect(tcp, h, deadline) {
                Ok(s) => wire::Conn::Tls(Box::new(s)),
                Err(_) => return,
            }
        }
        _ => match wire::connect(t, TIMEOUT, deadline) {
            Ok(c) => c,
            Err(_) => return,
        },
    };
    let mut conn = conn;
    let req = Request {
        method: Method::Post,
        target: path,
        host,
        user_agent: format!("k2-cli/{}", crate::embedded::version()),
        headers: ANON_KEY
            .map(|k| ("apikey".to_string(), k.to_string()))
            .into_iter()
            .chain([("Authorization".to_string(), format!("Bearer {token}"))])
            .collect(),
        body: Some(Body {
            bytes: Vec::new(),
            curl_form_type: true,
        }),
    };
    let _ = wire::exchange(&mut conn, &req, deadline);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Our default account server (brand k2's first account database).
    const SUPA: &str = k2_client::account_db::SUPABASE_URL;

    #[test]
    fn the_default_is_the_brand_s() {
        assert_eq!(DEFAULT_URL, k2_client::account_db::DEFAULT);
        if k2_client::brand::IS_OURS {
            assert_eq!(DEFAULT_URL, Some(SUPA));
        }
    }

    /// A brand that lists no account database: with nothing else naming
    /// one the base is empty (login then refuses, logout only clears the
    /// saved account), whatever the daemon calls its default; an owner's
    /// own setting still names one.
    #[test]
    fn no_default_means_no_account_server() {
        let dir = std::env::temp_dir().join(format!("k5-connect-none-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = dir.join("settings.json");
        std::fs::write(&s, "{}").unwrap();
        assert_eq!(resolve_in(None, None, &s, || None), (String::new(), vec![]));
        assert_eq!(resolve_in(None, None, &s, || Some((SUPA.to_string(), "default".to_string()))), (String::new(), vec![]));
        assert_eq!(resolve_in(None, None, &s, || Some((String::new(), "none".to_string()))), (String::new(), vec![]));
        std::fs::write(&s, r#"{"connectDbUrl":"https://db.partner.example/"}"#).unwrap();
        assert_eq!(resolve_in(None, None, &s, || None).0, "https://db.partner.example");
        let own = "https://db.partner.example";
        std::fs::write(&s, "{}").unwrap();
        assert_eq!(resolve_in(Some(own), None, &s, || None), (own.to_string(), vec![]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_account_server_url() {
        assert_eq!(
            normalize(" https://a.example/ "),
            Ok("https://a.example".into())
        );
        assert_eq!(
            normalize("http://127.0.0.1:9/"),
            Ok("http://127.0.0.1:9".into())
        );
        assert_eq!(normalize("http://[::1]:9"), Ok("http://[::1]:9".into()));
        assert!(normalize("http://a.example").is_err());
        assert_eq!(normalize("ftp://a"), Err("must be an https:// URL"));
        assert_eq!(normalize("https://"), Err("has no host"));
        assert_eq!(
            normalize("https://u@a"),
            Err("must not carry a user name or password")
        );
        assert_eq!(
            normalize("https://a/?x"),
            Err("must not carry a query or fragment")
        );
        assert_eq!(normalize("https://a b"), Err("must not contain spaces"));
    }

    #[test]
    fn where_the_logout_goes() {
        let (t, host, path) = target("http://127.0.0.1:9/base").unwrap();
        assert!(matches!(t, Target::Tcp { ref host, port: 9 } if host == "127.0.0.1"));
        assert_eq!(
            (host.as_str(), path.as_str()),
            ("127.0.0.1:9", "/base/auth/v1/logout")
        );
        let (t, host, path) = target(SUPA).unwrap();
        assert!(matches!(t, Target::Tls { port: 443, .. }));
        assert_eq!(host, "ttgcalfrzzgkxnfepkiu.supabase.co");
        assert_eq!(path, LOGOUT);
        assert!(target("http://[::1]:9").is_none());
    }

    #[test]
    fn the_settings_line_and_the_default() {
        let dir = std::env::temp_dir().join(format!("k5-connect-resolve-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = dir.join("settings.json");
        std::fs::write(&s, r#"{"connectDbUrl":"https://db.example/"}"#).unwrap();
        let (url, lines) = resolve(Some("nope".into()), &s, || None);
        assert_eq!(url, "https://db.example");
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("K2_CONNECT_DB_URL ignored: must be an https:// URL"));
        std::fs::write(&s, "[1]").unwrap();
        assert_eq!(resolve(None, &s, || None), (SUPA.to_string(), vec![]));
        // 0.46.19: the daemon's answer comes before the setting, and only
        // when the environment names no base.
        std::fs::write(&s, r#"{"connectDbUrl":"https://db.example/"}"#).unwrap();
        let served = || Some(("https://db.k2.dev".to_string(), "served".to_string()));
        let (url, lines) = resolve(None, &s, served);
        assert_eq!(url, "https://db.k2.dev");
        assert_eq!(lines.len(), 1);
        assert!(lines[0].ends_with("connect: account server https://db.k2.dev (served to the daemon by the relay list)"), "{lines:?}");
        let (url, _) = resolve(Some("https://env.example".into()), &s, || panic!("asked the daemon"));
        assert_eq!(url, "https://env.example");
        let (url, lines) = resolve(None, &s, || Some((SUPA.to_string(), "default".to_string())));
        assert_eq!((url.as_str(), lines.len()), (SUPA, 0));
        // An answer the rules don't take: the setting, as with no daemon.
        let (url, _) = resolve(None, &s, || Some(("ftp://x".to_string(), "served".to_string())));
        assert_eq!(url, "https://db.example");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
