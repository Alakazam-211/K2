//! The K2 Connect account server (k2.dev accounts: sign-in, purchased
//! subdomains, the `claim_subdomain` lease): ONE place that says which
//! base URL every K2 client talks to.
//!
//! 0.46.6: the base URL can be set; the default is unchanged.
//!
//! * `K2_CONNECT_DB_URL` in the process environment wins;
//! * else the `connectDbUrl` setting (`~/.k2/settings.json`, Owner-only to
//!   write through `/cli/settings/update`);
//! * else (0.46.19) the base the relay list served ([`served`]: the
//!   `X-K2-DB-Base` header on `GET /api/tunnel/relays`, taken only when it
//!   is on [`k2_client::account_db::ALLOWED_SERVED`] and the base passed
//!   the check, at boot and at each relay refresh; [`offer_served`]);
//! * else [`DEFAULT_URL`], the first base the brand file lists
//!   (`control.account_db`): for ours, the Supabase project that has always
//!   backed k2.dev accounts;
//! * else, in a build whose brand lists none, no account server at all
//!   ([`Source::NoServer`]: an empty base, and every token call refuses
//!   with [`k2_client::account_db::none_set_up`] before anything is sent).
//!
//! The owner's override (the env var or the setting) always wins over a
//! served base. There is NO automatic fallback between hosts: whatever this
//! resolves to is the one host every account call goes to.
//!
//! The check catches a base that is not our account server (a typo, an
//! expired domain, a parked page); it is NOT proof against a hostile
//! server, which can send the same header and body. Authenticity rests on
//! TLS plus the exact allow-list (served bases), and on the owner for an
//! override. The served base lives in memory: after a restart the daemon
//! uses the default until its first relay-list fetch.
//!
//! 0.46.19, the check (`connect-db-guard-v1`): before any token is sent to
//! a base that is not the Supabase project, the daemon asks `GET
//! <base>/auth/v1/health` and needs a 200 from that very host (redirects
//! are not followed), the `X-K2-DB: 1` header and a GoTrue health body
//! ([`k2_client::account_db::verdict`]; [`ensure`]). A failed check is an
//! error naming the host and what failed; it never moves the daemon to
//! another host. A 401 or 403 from the database runs it again
//! ([`recheck`]).
//!
//! Who reads it: the daemon's lease loop (`tunnel::lease`) calls [`base`];
//! the desktop client reads the daemon's answer from `GET
//! /cli/tunnel/config` (`accountDbUrl`, `accountDbSource`) and has the
//! daemon run the check (`GET /cli/tunnel/account-db?check=1`); `k2
//! connect login` (bash and k5) asks the daemon first (`GET
//! /cli/tunnel/account-db`) and reads the same env var and settings.json
//! key itself only when no daemon answers, because it signs in before a
//! daemon has to be running.
//!
//! The anon key does not change with the base URL (the new server imports
//! the same JWT secret) and is never logged.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub use k2_client::account_db::{
    guard_applies, none_set_up, served_allowed, served_allowed_in, Failed, ALLOWED_SERVED, FEATURE,
    HEALTH_PATH, MARK_HEADER, SERVED_HEADER,
};

/// The Supabase project behind k2.dev accounts: our brands' default base
/// URL, and the one base the check skips.
pub const SUPABASE_URL: &str = k2_client::account_db::SUPABASE_URL;

/// The base URL used when neither the env var, the setting nor a served
/// base names one: the brand file's first account database. `None`: this
/// build has no account server unless its owner sets one.
pub const DEFAULT_URL: Option<&str> = k2_client::account_db::DEFAULT;

/// Env override (wins over the setting).
pub const ENV_VAR: &str = "K2_CONNECT_DB_URL";

/// The settings.json key (camelCase wire name of
/// `AppSettings::connect_db_url`).
pub const SETTING_KEY: &str = "connectDbUrl";

/// Public `anon` key for the account project, from the brand file
/// (`control.account_db_anon_key`). Safe to embed in a client (it only
/// authorizes the unauthenticated role; rows are RLS-scoped to the signed-in
/// caller via the bearer access token). Ours is the value in the renderer
/// and `cli/k2`. `None` (a brand that names none): no apikey is sent, and
/// never ours. NEVER log it.
pub const ANON_KEY: Option<&str> = k2_client::account_db::ANON_KEY;

/// `rb` with the `apikey` header when there is a `key`, and without it
/// when there is none: every account call the daemon makes goes through
/// this, with [`ANON_KEY`].
pub fn with_anon_key(
    rb: reqwest::blocking::RequestBuilder,
    key: Option<&str>,
) -> reqwest::blocking::RequestBuilder {
    match key {
        Some(k) => rb.header("apikey", k),
        None => rb,
    }
}

/// `User-Agent` for the daemon's account-server calls, so the server's
/// logs can tell K2 traffic apart (reqwest sends none by default).
pub const USER_AGENT: &str = concat!("k2-daemon/", env!("CARGO_PKG_VERSION"));

/// Where the resolved base came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Default,
    /// 0.46.19: the relay list served it (and it passed the check).
    Served,
    Setting,
    Env,
    /// Nothing named one and the brand file lists none: no account server
    /// (the base is empty).
    NoServer,
}

impl Source {
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Default => "default",
            Source::Served => "served",
            Source::Setting => "setting",
            Source::Env => "env",
            Source::NoServer => "none",
        }
    }

    /// `override` (the env var or the setting: the owner's), `served`,
    /// `default` or `none`.
    pub fn kind(self) -> &'static str {
        match self {
            Source::Env | Source::Setting => "override",
            Source::Served => "served",
            Source::Default => "default",
            Source::NoServer => "none",
        }
    }
}

/// The resolved account-server base URL (no trailing slash).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Base {
    pub url: String,
    pub source: Source,
    /// A configured value that was refused (bad scheme, userinfo, ...): why,
    /// so the one log line can say why the next source was used.
    pub ignored: Option<String>,
}

/// Validate and normalize a configured base URL. `https://` only, except
/// plain `http://` to a loopback host (local fakes and dev servers). No
/// `user:pass@`, no query or fragment, no whitespace; trailing `/` trimmed.
pub fn normalize(raw: &str) -> Result<String, String> {
    let t = raw.trim();
    if t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("{SETTING_KEY} must not contain spaces"));
    }
    let rest = if let Some(r) = t.strip_prefix("https://") {
        r
    } else if let Some(r) = t.strip_prefix("http://") {
        let authority = r.split(['/', '?', '#']).next().unwrap_or("");
        let host = match authority.strip_prefix('[') {
            Some(v6) => v6.split(']').next().unwrap_or(""),
            None => authority.split(':').next().unwrap_or(""),
        };
        if !matches!(host, "127.0.0.1" | "localhost" | "::1") {
            return Err(format!(
                "{SETTING_KEY} must be an https:// URL (plain http:// only to localhost)"
            ));
        }
        r
    } else {
        return Err(format!("{SETTING_KEY} must be an https:// URL"));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err(format!("{SETTING_KEY} has no host"));
    }
    if authority.contains('@') {
        return Err(format!("{SETTING_KEY} must not carry a user name or password"));
    }
    if rest.contains('?') || rest.contains('#') {
        return Err(format!("{SETTING_KEY} must not carry a query or fragment"));
    }
    Ok(t.trim_end_matches('/').to_string())
}

/// Pure resolution: env value, then setting value, then the served base,
/// then [`DEFAULT_URL`]. An empty value counts as unset; an invalid one is
/// skipped (and noted in `ignored`). The order is fixed; nothing here ever
/// picks a host because another one failed.
pub fn resolve(env: Option<&str>, setting: &str, served: Option<&str>) -> Base {
    resolve_in(DEFAULT_URL, ALLOWED_SERVED, env, setting, served)
}

/// [`resolve`] for a brand whose default is `default` and whose bases a
/// relay list may serve are `allowed`. With no default and nothing else
/// named, the base is empty ([`Source::NoServer`]).
pub fn resolve_in(
    default: Option<&str>,
    allowed: &[&str],
    env: Option<&str>,
    setting: &str,
    served: Option<&str>,
) -> Base {
    let mut ignored = None;
    if let Some(v) = env.map(str::trim).filter(|v| !v.is_empty()) {
        match normalize(v) {
            Ok(url) => return Base { url, source: Source::Env, ignored: None },
            Err(e) => ignored = Some(format!("{ENV_VAR} ignored: {e}")),
        }
    }
    let s = setting.trim();
    if !s.is_empty() {
        match normalize(s) {
            Ok(url) => return Base { url, source: Source::Setting, ignored },
            Err(e) => ignored = Some(format!("setting {SETTING_KEY} ignored: {e}")),
        }
    }
    if let Some(url) = served.and_then(|s| served_allowed_in(allowed, s)) {
        return Base { url: url.to_string(), source: Source::Served, ignored };
    }
    match default {
        Some(url) => Base { url: url.to_string(), source: Source::Default, ignored },
        None => Base { url: String::new(), source: Source::NoServer, ignored },
    }
}

/// The one log line for a resolved base: the URL and its source, never
/// the key.
pub fn log_line(b: &Base) -> String {
    let mut line = match b.source {
        Source::NoServer => {
            "[connect-db] account server: none (the brand file lists none and no override names one)".to_string()
        }
        _ => format!("[connect-db] account server: {} (from {})", b.url, b.source.as_str()),
    };
    if let Some(why) = &b.ignored {
        line.push_str("; ");
        line.push_str(why);
    }
    line
}

/// Process-facing resolution: the env var, then the settings file. Logs
/// [`log_line`] once per distinct answer (the first call, then only when
/// the env or the setting changes what it resolves to).
pub fn base() -> Base {
    let env = std::env::var(ENV_VAR).ok();
    let setting = crate::app_settings::load().connect_db_url;
    let b = resolve(env.as_deref(), &setting, served().as_deref());
    static LOGGED: Mutex<Option<(String, &'static str)>> = Mutex::new(None);
    let mut last = LOGGED.lock().unwrap_or_else(|p| p.into_inner());
    let key = (b.url.clone(), b.source.as_str());
    if last.as_ref() != Some(&key) {
        crate::log_debug!("{}", log_line(&b));
        *last = Some(key);
    }
    b
}

/// The base URL only (see [`base`]).
pub fn base_url() -> String {
    base().url
}

// ── The served base (0.46.19) ─────────────────────────────────────────

static SERVED: Mutex<Option<String>> = Mutex::new(None);

/// The base the relay list served and the daemon took (memory only; the
/// first relay fetch after a start offers it again).
pub fn served() -> Option<String> {
    SERVED.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// What [`offer_served`] did with one relay-list answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Offer {
    /// The answer had no `X-K2-DB-Base` (or a blank one): nothing changes.
    Absent,
    /// The base is not on the allow-list: ignored, nothing changes.
    NotAllowed(String),
    /// The same base as the one already taken.
    Unchanged(String),
    /// Taken: account calls go there now (unless the owner overrides).
    Adopted(String),
    /// On the list, but it failed the check: not taken, nothing changes.
    Refused { url: String, why: Failed },
}

/// Offer the relay list's `X-K2-DB-Base` value (see the module docs). Runs
/// the check on the caller's thread (the relay refresher's), never on an
/// async worker.
pub fn offer_served(header: Option<&str>) -> Offer {
    let out = offer_served_with(header, check);
    static LOGGED: Mutex<Option<Offer>> = Mutex::new(None);
    let mut last = LOGGED.lock().unwrap_or_else(|p| p.into_inner());
    if !matches!(out, Offer::Absent | Offer::Unchanged(_)) && last.as_ref() != Some(&out) {
        match &out {
            Offer::NotAllowed(v) => crate::log_debug!(
                "[connect-db] the relay list served account server {v:?}, which is not on the allow-list: ignored"
            ),
            Offer::Adopted(u) => crate::log_debug!(
                "[connect-db] account server served by the relay list: {u} (an owner override still wins)"
            ),
            Offer::Refused { url, why } => crate::log_debug!(
                "[connect-db] WARN: the relay list served account server {url}, which failed its check ({why}); not taken"
            ),
            Offer::Absent | Offer::Unchanged(_) => {}
        }
        *last = Some(out.clone());
    }
    out
}

/// [`offer_served`] with the check given (tests).
pub fn offer_served_with(
    header: Option<&str>,
    check: impl Fn(&str) -> Result<(), Failed>,
) -> Offer {
    offer_served_in(ALLOWED_SERVED, header, check)
}

/// [`offer_served_with`] for a brand whose bases a relay list may serve are
/// `allowed`: a base not on it is never checked or taken (none is, when
/// the list is empty).
pub fn offer_served_in(
    allowed: &[&str],
    header: Option<&str>,
    check: impl Fn(&str) -> Result<(), Failed>,
) -> Offer {
    let Some(raw) = header.map(str::trim).filter(|v| !v.is_empty()) else {
        return Offer::Absent;
    };
    let Some(url) = served_allowed_in(allowed, raw) else {
        return Offer::NotAllowed(raw.chars().take(200).collect());
    };
    if served().as_deref() == Some(url) {
        return Offer::Unchanged(url.to_string());
    }
    if guard_applies(url) {
        if let Err(why) = check(url) {
            return Offer::Refused { url: url.to_string(), why };
        }
        passed().insert(url.to_string(), Instant::now());
    }
    *SERVED.lock().unwrap_or_else(|p| p.into_inner()) = Some(url.to_string());
    Offer::Adopted(url.to_string())
}

/// Set or forget the served base (tests put back what they changed).
pub fn set_served_for_test(v: Option<&str>) {
    *SERVED.lock().unwrap_or_else(|p| p.into_inner()) = v.map(str::to_string);
}

// ── The check (0.46.19) ───────────────────────────────────────────────

/// How long a passed check counts before a token-only call (the lease's
/// claim) asks again. A refresh-token grant always asks first.
pub const GUARD_TTL: Duration = Duration::from_secs(10 * 60);

/// The bases that passed, and when.
fn passed() -> std::sync::MutexGuard<'static, HashMap<String, Instant>> {
    static M: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// `host` of a `host[:port]`, lower case, brackets off.
fn host_only(netloc: &str) -> String {
    let h = match netloc.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(v6),
        None => netloc.rsplit_once(':').map_or(netloc, |(h, _)| h),
    };
    h.to_ascii_lowercase()
}

/// One check of `base` over the network: `GET <base>/auth/v1/health`, no
/// redirect followed, [`k2_client::account_db::verdict`] on the answer.
/// Always the network (tests point it at a loopback stand-in); [`check`]
/// is what the daemon calls. Blocking: call it off the async workers.
pub fn check_http(base: &str) -> Result<(), Failed> {
    check_http_with_key(base, ANON_KEY)
}

/// [`check_http`] sending `key` as `apikey` (none: no apikey).
pub fn check_http_with_key(base: &str, key: Option<&str>) -> Result<(), Failed> {
    let timeout = Duration::from_secs(k2_client::account_db::CHECK_TIMEOUT_SECS);
    let client = reqwest::blocking::Client::builder()
        .timeout(timeout)
        .connect_timeout(Duration::from_secs(5))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(USER_AGENT)
        .build()
        .map_err(|e| Failed::Unreachable(format!("http client: {e}")))?;
    let resp = with_anon_key(client.get(format!("{base}{HEALTH_PATH}")), key)
        .header("Accept", "application/json")
        .send()
        .map_err(|e| Failed::Unreachable(e.to_string()))?;
    let status = resp.status().as_u16();
    // The answer is from the host asked (redirects are off, so this is
    // belt and braces).
    let asked = host_only(k2_client::account_db::netloc(base));
    let answered = resp.url().host_str().map(|h| h.trim_matches(['[', ']']).to_ascii_lowercase());
    if answered.as_deref() != Some(asked.as_str()) {
        return Err(Failed::Redirect { status, to: answered });
    }
    let header = |name: &str| {
        resp.headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let mark = header(MARK_HEADER);
    let location = header("location");
    let body = if status == 200 {
        use std::io::Read;
        let mut buf = Vec::new();
        resp.take(k2_client::account_db::MAX_HEALTH_BODY as u64)
            .read_to_end(&mut buf)
            .map_err(|e| Failed::Unreachable(format!("read: {e}")))?;
        buf
    } else {
        Vec::new()
    };
    k2_client::account_db::verdict(base, status, mark.as_deref(), location.as_deref(), &body)
}

/// The check the daemon runs: [`check_http`]. In k2-core's own unit tests
/// there is no network: a test installs a fake ([`set_check_for_test`]),
/// and with none every check fails, so no test reaches a real server.
#[cfg(not(test))]
pub fn check(base: &str) -> Result<(), Failed> {
    check_http(base)
}

/// See the non-test [`check`]: the installed fake, else a failure.
#[cfg(test)]
pub fn check(base: &str) -> Result<(), Failed> {
    let fake = *TEST_CHECK.lock().unwrap_or_else(|p| p.into_inner());
    match fake {
        Some(f) => f(base),
        None => Err(Failed::Unreachable("no network in k2-core unit tests".into())),
    }
}

#[cfg(test)]
static TEST_CHECK: Mutex<Option<fn(&str) -> Result<(), Failed>>> = Mutex::new(None);

/// Install the check k2-core's unit tests use (`None`: every check fails).
#[cfg(test)]
pub(crate) fn set_check_for_test(f: Option<fn(&str) -> Result<(), Failed>>) {
    *TEST_CHECK.lock().unwrap_or_else(|p| p.into_inner()) = f;
}

/// Before a token is sent to `base`: `Ok` when the base needs no check
/// ([`guard_applies`]) or passed one within [`GUARD_TTL`] (`fresh`: ask
/// again whatever the last answer), else the check now. `Err` is the
/// refusal line, naming the host and what failed.
pub fn ensure(base: &str, fresh: bool) -> Result<(), String> {
    ensure_with(base, fresh, check)
}

/// [`ensure`] with the check given (tests).
pub fn ensure_with(
    base: &str,
    fresh: bool,
    check: impl Fn(&str) -> Result<(), Failed>,
) -> Result<(), String> {
    if base.is_empty() {
        return Err(none_set_up());
    }
    if !guard_applies(base) {
        return Ok(());
    }
    if !fresh {
        if let Some(at) = passed().get(base) {
            if at.elapsed() < GUARD_TTL {
                return Ok(());
            }
        }
    }
    match check(base) {
        Ok(()) => {
            passed().insert(base.to_string(), Instant::now());
            Ok(())
        }
        Err(why) => {
            passed().remove(base);
            Err(k2_client::account_db::refusal(base, &why))
        }
    }
}

/// After the database answered 401 or 403: forget the last pass and check
/// again. `Err` is the line that says the server now fails its check.
pub fn recheck(base: &str) -> Result<(), String> {
    recheck_with(base, check)
}

/// [`recheck`] with the check given (tests).
pub fn recheck_with(base: &str, check: impl Fn(&str) -> Result<(), Failed>) -> Result<(), String> {
    passed().remove(base);
    if base.is_empty() {
        return Err(none_set_up());
    }
    if !guard_applies(base) {
        return Ok(());
    }
    match check(base) {
        Ok(()) => {
            passed().insert(base.to_string(), Instant::now());
            Ok(())
        }
        Err(why) => Err(k2_client::account_db::recheck_refusal(base, &why)),
    }
}

/// What `GET /cli/tunnel/account-db` and `/boot-status` say about the
/// account server: the base, where it came from, whether it is checked,
/// and the served base (even when an override hides it).
pub fn status_json() -> serde_json::Value {
    let b = base();
    serde_json::json!({
        "url": b.url,
        "source": b.source.as_str(),
        "kind": b.source.kind(),
        "guardRequired": guard_applies(&b.url),
        "served": served(),
        "ignored": b.ignored,
    })
}

/// How long one route check's verdict answers every `?check=1` caller for
/// that base (Steward, 0.46.19): any login may ask, so the daemon makes at
/// most one outbound check per base per this long, shared by all callers.
pub const ROUTE_CHECK_EVERY: Duration = Duration::from_secs(60);

/// The route's last verdict per base: when, and the refusal line (`None`:
/// it passed). Held while a check runs, so callers that arrive meanwhile
/// wait for that one check instead of starting their own.
fn route_verdicts() -> std::sync::MutexGuard<'static, HashMap<String, (Instant, Option<String>)>> {
    static M: OnceLock<Mutex<HashMap<String, (Instant, Option<String>)>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// `GET /cli/tunnel/account-db`: [`status_json`], and with `run_check`
/// the check of that base: `check: {ok, needed, error}`. `needed: false`
/// for a base that is not checked (the Supabase project, a plain-http
/// stand-in on this computer). A verdict younger than
/// [`ROUTE_CHECK_EVERY`] is answered again without a request; otherwise a
/// fresh check (never the lease's cached pass). Blocking: the route runs
/// it off the async workers.
pub fn view(run_check: bool) -> serde_json::Value {
    view_with(run_check, check)
}

/// [`view`] with the check given (tests).
pub fn view_with(run_check: bool, check: impl Fn(&str) -> Result<(), Failed>) -> serde_json::Value {
    let mut v = status_json();
    if run_check {
        let url = v["url"].as_str().unwrap_or_default().to_string();
        v["check"] = check_view(&url, check);
    }
    v
}

/// The `check` part of [`view_with`] for `url`. No account server (an
/// empty base): not ok, with [`none_set_up`] as the error, and no request.
fn check_view(url: &str, check: impl Fn(&str) -> Result<(), Failed>) -> serde_json::Value {
    if url.is_empty() {
        return serde_json::json!({ "ok": false, "needed": true, "error": none_set_up() });
    }
    if !guard_applies(url) {
        return serde_json::json!({ "ok": true, "needed": false, "error": null });
    }
    let mut verdicts = route_verdicts();
    let error = match verdicts.get(url) {
        Some((at, error)) if at.elapsed() < ROUTE_CHECK_EVERY => error.clone(),
        _ => {
            let error = ensure_with(url, true, check).err();
            verdicts.insert(url.to_string(), (Instant::now(), error.clone()));
            error
        }
    };
    serde_json::json!({ "ok": error.is_none(), "needed": true, "error": error })
}

/// Forget the route's verdicts (tests).
pub fn forget_route_verdicts_for_test() {
    route_verdicts().clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_the_supabase_project() {
        let b = resolve(None, "", None);
        assert_eq!(b.url, "https://ttgcalfrzzgkxnfepkiu.supabase.co");
        assert_eq!(b.source, Source::Default);
        assert_eq!(b.ignored, None);
        assert_eq!(DEFAULT_URL, Some(SUPABASE_URL));
        // Blank env and blank setting are "unset", not an override.
        assert_eq!(resolve(Some("  "), "  ", None).source, Source::Default);
    }

    #[test]
    fn setting_overrides_the_default() {
        let b = resolve(None, "https://db.example.test/", None);
        assert_eq!(b.url, "https://db.example.test");
        assert_eq!(b.source, Source::Setting);
    }

    #[test]
    fn env_overrides_the_setting() {
        let b = resolve(Some("https://env.example.test"), "https://db.example.test", None);
        assert_eq!(b.url, "https://env.example.test");
        assert_eq!(b.source, Source::Env);
    }

    #[test]
    fn invalid_values_skip_to_the_next_source_in_order() {
        let b = resolve(Some("ftp://nope"), "https://db.example.test", None);
        assert_eq!((b.url.as_str(), b.source), ("https://db.example.test", Source::Setting));
        assert!(b.ignored.as_deref().is_some_and(|w| w.contains(ENV_VAR)), "{b:?}");
        let b = resolve(None, "http://db.example.test", None);
        assert_eq!((b.url.as_str(), b.source), (SUPABASE_URL, Source::Default));
        assert!(b.ignored.as_deref().is_some_and(|w| w.contains("https://")), "{b:?}");
    }

    #[test]
    fn normalize_rules() {
        assert_eq!(normalize(" https://db.k2.dev/ ").as_deref(), Ok("https://db.k2.dev"));
        assert_eq!(normalize("https://h.test:8443/base").as_deref(), Ok("https://h.test:8443/base"));
        assert_eq!(normalize("http://127.0.0.1:5999").as_deref(), Ok("http://127.0.0.1:5999"));
        assert_eq!(normalize("http://localhost:5999/").as_deref(), Ok("http://localhost:5999"));
        assert_eq!(normalize("http://[::1]:5999").as_deref(), Ok("http://[::1]:5999"));
        for bad in [
            "",
            "db.k2.dev",
            "http://db.k2.dev",
            "http://127.0.0.1.evil.test",
            "http://localhost@evil.test",
            "https://",
            "https://u:p@db.k2.dev",
            "https://db.k2.dev/?x=1",
            "https://db.k2.dev/#f",
            "https://db.k2 .dev",
            "javascript:alert(1)",
        ] {
            assert!(normalize(bad).is_err(), "{bad:?} must be refused");
        }
    }

    #[test]
    fn log_line_names_url_and_source_and_never_the_key() {
        for b in [
            resolve(None, "", None),
            resolve(None, "https://db.example.test", None),
            resolve(Some("https://env.example.test"), "", None),
            resolve(Some("nope"), "also-nope", None),
        ] {
            let line = log_line(&b);
            assert!(line.contains(&b.url), "{line}");
            assert!(line.contains(b.source.as_str()), "{line}");
            if let Some(key) = ANON_KEY {
                assert!(!line.contains(key), "the anon key leaked into the log line");
            }
            assert!(!line.contains("eyJ"), "a JWT-looking value leaked into the log line");
        }
    }

    #[test]
    fn process_resolution_reads_env_then_setting() {
        let _home = crate::test_env::TempHome::new();
        let _env = crate::test_env::EnvVar::remove(ENV_VAR);
        assert_eq!(base().source, Source::Default);
        assert_eq!(base_url(), SUPABASE_URL);
        crate::app_settings::update(serde_json::json!({ SETTING_KEY: "https://db.example.test/" }))
            .expect("setting write");
        let b = base();
        assert_eq!((b.url.as_str(), b.source), ("https://db.example.test", Source::Setting));
        let _env2 = crate::test_env::EnvVar::set(ENV_VAR, "http://127.0.0.1:5999");
        let b = base();
        assert_eq!((b.url.as_str(), b.source), ("http://127.0.0.1:5999", Source::Env));
    }

    // ── 0.46.19: the served base and the check ──────────────────────────

    const K2DB: &str = "https://db.k2.dev";
    const K5DB: &str = "https://db.k5.dev";

    /// Holds the env lock (through a temp home) and puts the served base,
    /// the passes and the fake check back when the test ends.
    struct Served {
        _home: crate::test_env::TempHome,
        _env: crate::test_env::EnvVar,
        /// A fixed day before k2.dev's trust ends (db.k2.dev is taken), never
        /// today's clock; a dated test sets its own after this.
        _clock: crate::test_env::EnvVar,
    }

    impl Served {
        fn new() -> Served {
            let home = crate::test_env::TempHome::new();
            let env = crate::test_env::EnvVar::remove(ENV_VAR);
            let clock = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, (crate::hosts::K2_DEV_TRUST_ENDS_UNIX - 1).to_string());
            set_served_for_test(None);
            passed().clear();
            forget_route_verdicts_for_test();
            set_check_for_test(None);
            Served { _home: home, _env: env, _clock: clock }
        }
    }

    impl Drop for Served {
        fn drop(&mut self) {
            set_served_for_test(None);
            passed().clear();
            set_check_for_test(None);
        }
    }

    fn passes(_: &str) -> Result<(), Failed> {
        Ok(())
    }

    fn fails(_: &str) -> Result<(), Failed> {
        Err(Failed::NoMark)
    }

    fn never(base: &str) -> Result<(), Failed> {
        panic!("no check may run for {base}")
    }

    #[test]
    fn the_served_base_sits_between_the_owner_override_and_the_default() {
        // A fixed day before k2.dev's trust ends (db.k2.dev is still taken):
        // never today's clock, so the test means the same after the cutoff.
        let _clock = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, (crate::hosts::K2_DEV_TRUST_ENDS_UNIX - 1).to_string());
        let b = resolve(None, "", Some(K2DB));
        assert_eq!((b.url.as_str(), b.source, b.source.kind()), (K2DB, Source::Served, "served"));
        let b = resolve(None, "https://own.example.test", Some(K2DB));
        assert_eq!((b.url.as_str(), b.source.kind()), ("https://own.example.test", "override"));
        let b = resolve(Some("https://env.example.test"), "", Some(K2DB));
        assert_eq!((b.url.as_str(), b.source), ("https://env.example.test", Source::Env));
        // A value that is not on the allow-list never resolves.
        let b = resolve(None, "", Some("https://evil.example"));
        assert_eq!((b.url.as_str(), b.source), (SUPABASE_URL, Source::Default));
        assert_eq!(Source::Default.kind(), "default");
    }

    #[test]
    fn a_served_base_not_on_the_allow_list_is_ignored() {
        let _s = Served::new();
        for bad in ["https://evil.example", "http://db.k2.dev", "https://db.k2.dev.evil.test", "https://acme.k2.dev"] {
            assert_eq!(offer_served_with(Some(bad), never), Offer::NotAllowed(bad.to_string()));
            assert_eq!(served(), None, "{bad}");
            assert_eq!(base().source, Source::Default, "{bad}");
        }
        assert_eq!(offer_served_with(None, never), Offer::Absent);
        assert_eq!(offer_served_with(Some("  "), never), Offer::Absent);
    }

    /// From k2.dev's trust end (2027-04-15) a relay list naming db.k2.dev
    /// is ignored, by the offer and by the resolution of a base taken
    /// before; db.k5.dev is still taken. The clock is set through the
    /// debug-only K2_TEST_NOW_UNIX.
    #[test]
    fn db_k2_dev_is_never_taken_after_k2_dev_s_trust_ends() {
        if !ALLOWED_SERVED.contains(&K2DB) {
            return; // a brand that lists no db.k2.dev never takes it at all
        }
        let _s = Served::new();
        let end = crate::hosts::K2_DEV_TRUST_ENDS_UNIX;
        {
            let _now = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, (end - 1).to_string());
            assert_eq!(resolve(None, "", Some(K2DB)).source, Source::Served, "before the end, as today");
        }
        let _now = crate::test_env::EnvVar::set(crate::hosts::NOW_ENV, end.to_string());
        assert_eq!(offer_served_with(Some(K2DB), passes), Offer::NotAllowed(K2DB.into()));
        assert_eq!(served(), None);
        let b = resolve(None, "", Some(K2DB));
        assert_eq!((b.url.as_str(), b.source), (DEFAULT_URL.unwrap_or_default(), Source::Default), "a base taken before is dropped");
        if ALLOWED_SERVED.contains(&K5DB) {
            assert_eq!(offer_served_with(Some(K5DB), passes), Offer::Adopted(K5DB.into()));
        }
    }

    #[test]
    fn a_served_base_is_taken_only_after_its_check_passes() {
        let _s = Served::new();
        assert_eq!(
            offer_served_with(Some(K2DB), fails),
            Offer::Refused { url: K2DB.into(), why: Failed::NoMark }
        );
        assert_eq!(served(), None, "a base that failed its check is not taken");
        assert_eq!(base().url, SUPABASE_URL);

        assert_eq!(offer_served_with(Some(" https://db.k2.dev/ "), passes), Offer::Adopted(K2DB.into()));
        let b = base();
        assert_eq!((b.url.as_str(), b.source), (K2DB, Source::Served));
        assert_eq!(offer_served_with(Some(K2DB), never), Offer::Unchanged(K2DB.into()));

        // A later base that fails keeps the one taken: never a move to the
        // default.
        assert_eq!(
            offer_served_with(Some(K5DB), fails),
            Offer::Refused { url: K5DB.into(), why: Failed::NoMark }
        );
        assert_eq!(base().url, K2DB);
        // The Supabase project needs no check (the way back).
        assert_eq!(offer_served_with(Some(SUPABASE_URL), never), Offer::Adopted(SUPABASE_URL.into()));
        assert_eq!(base().source, Source::Served);
    }

    #[test]
    fn the_owner_override_beats_the_served_base() {
        let _s = Served::new();
        assert_eq!(offer_served_with(Some(K5DB), passes), Offer::Adopted(K5DB.into()));
        crate::app_settings::update(serde_json::json!({ SETTING_KEY: "https://own.example.test" }))
            .expect("setting write");
        let b = base();
        assert_eq!((b.url.as_str(), b.source), ("https://own.example.test", Source::Setting));
        let _env = crate::test_env::EnvVar::set(ENV_VAR, "https://env.example.test");
        assert_eq!(base().source, Source::Env);
        let st = status_json();
        assert_eq!(st["url"], "https://env.example.test");
        assert_eq!(st["source"], "env");
        assert_eq!(st["kind"], "override");
        assert_eq!(st["guardRequired"], true);
        assert_eq!(st["served"], K5DB, "the served base still shows while an override hides it");
    }

    #[test]
    fn a_failed_check_is_an_error_naming_the_host_never_a_move_to_supabase() {
        let _s = Served::new();
        let _env = crate::test_env::EnvVar::set(ENV_VAR, "https://db.example.test");
        let b = base();
        let err = ensure_with(&b.url, false, fails).expect_err("a failed check refuses");
        assert_eq!(
            err,
            "the account server db.example.test failed its check: its answer has no X-K2-DB: 1 header. Nothing was sent to it."
        );
        // Still the same host: nothing switched to the default.
        assert_eq!(base().url, "https://db.example.test");
        // The default check in unit tests is a refusal too (no network).
        assert!(ensure(&base().url, true).is_err());
        assert_eq!(base().url, "https://db.example.test");
    }

    #[test]
    fn a_pass_is_kept_for_a_while_and_a_401_checks_again() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        fn counted(_: &str) -> Result<(), Failed> {
            CALLS.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        let _s = Served::new();
        CALLS.store(0, Ordering::SeqCst);
        let base = "https://db.example.test";
        ensure_with(base, false, counted).expect("pass");
        ensure_with(base, false, counted).expect("pass kept");
        assert_eq!(CALLS.load(Ordering::SeqCst), 1, "a pass within the TTL is not asked again");
        ensure_with(base, true, counted).expect("fresh");
        assert_eq!(CALLS.load(Ordering::SeqCst), 2, "fresh always asks");
        // A 401 from the database: the check runs again, and its failure
        // is the error.
        let err = recheck_with(base, |_| Err(Failed::Status(404))).expect_err("recheck fails");
        assert!(err.starts_with("the account server db.example.test refused the request and now fails its check: it answered HTTP 404"), "{err}");
        assert!(!passed().contains_key(base), "a failed recheck forgets the pass");
        // Neither runs for a base that needs no check.
        ensure_with(SUPABASE_URL, true, never).expect("supabase");
        recheck_with("http://127.0.0.1:9", never).expect("loopback");
    }

    #[test]
    fn the_route_view_names_the_base_its_source_and_the_check() {
        let _s = Served::new();
        let v = view_with(true, never);
        assert_eq!(v["url"], SUPABASE_URL);
        assert_eq!(v["source"], "default");
        assert_eq!(v["kind"], "default");
        assert_eq!(v["guardRequired"], false);
        assert_eq!(v["check"], serde_json::json!({ "ok": true, "needed": false, "error": null }));
        assert!(view_with(false, never).get("check").is_none());

        assert_eq!(offer_served_with(Some(K2DB), passes), Offer::Adopted(K2DB.into()));
        forget_route_verdicts_for_test();
        let v = view_with(true, fails);
        assert_eq!((v["url"].as_str(), v["source"].as_str(), v["kind"].as_str()), (Some(K2DB), Some("served"), Some("served")));
        assert_eq!(v["guardRequired"], true);
        assert_eq!(v["check"]["ok"], false);
        assert_eq!(
            v["check"]["error"],
            "the account server db.k2.dev failed its check: its answer has no X-K2-DB: 1 header. Nothing was sent to it."
        );
        // Within a minute the verdict is answered again, whatever the check
        // would say now.
        assert_eq!(view_with(true, passes)["check"]["ok"], false);
        forget_route_verdicts_for_test();
        assert_eq!(view_with(true, passes)["check"]["ok"], true);
    }

    /// Steward (0.46.19): `?check=1` makes at most one outbound check per
    /// base per minute, shared by every caller; the others get that
    /// verdict.
    #[test]
    fn route_checks_are_one_per_base_per_minute_for_every_caller() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static OUT: AtomicUsize = AtomicUsize::new(0);
        fn outbound(_: &str) -> Result<(), Failed> {
            OUT.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        let _s = Served::new();
        OUT.store(0, Ordering::SeqCst);
        assert_eq!(offer_served_with(Some(K2DB), passes), Offer::Adopted(K2DB.into()));
        // Two callers at once (two Member calls), then a third later.
        let a = std::thread::spawn(|| view_with(true, outbound));
        let b = std::thread::spawn(|| view_with(true, outbound));
        for v in [a.join().expect("caller a"), b.join().expect("caller b")] {
            assert_eq!(v["check"], serde_json::json!({ "ok": true, "needed": true, "error": null }), "{v}");
        }
        assert_eq!(view_with(true, outbound)["check"]["ok"], true);
        assert_eq!(OUT.load(Ordering::SeqCst), 1, "one outbound check for three callers within a minute");
        // Another base has its own minute.
        let _env = crate::test_env::EnvVar::set(ENV_VAR, "https://db.example.test");
        assert_eq!(view_with(true, outbound)["url"], "https://db.example.test");
        assert_eq!(OUT.load(Ordering::SeqCst), 2);
        // A minute on, the next caller checks again.
        route_verdicts().get_mut("https://db.example.test").expect("verdict kept").0 -= ROUTE_CHECK_EVERY;
        view_with(true, outbound);
        assert_eq!(OUT.load(Ordering::SeqCst), 3);
    }

    /// A loopback stand-in for the account server: answers each connection
    /// with the next canned answer and records each request's head.
    struct StandIn {
        base: String,
        heads: std::sync::mpsc::Receiver<String>,
    }

    impl StandIn {
        fn start(answers: Vec<String>) -> StandIn {
            use std::io::{Read, Write};
            let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
            let base = format!("http://{}", l.local_addr().expect("addr"));
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                for answer in answers {
                    let Ok((mut s, _)) = l.accept() else { return };
                    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut buf = Vec::new();
                    let mut chunk = [0u8; 2048];
                    while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                        match s.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => buf.extend_from_slice(&chunk[..n]),
                        }
                    }
                    let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
                    let _ = s.write_all(answer.as_bytes());
                }
            });
            StandIn { base, heads: rx }
        }

        fn head(&self) -> String {
            self.heads.recv_timeout(Duration::from_secs(10)).expect("a request reached the stand-in")
        }

        fn nothing_more(&self) {
            assert!(self.heads.recv_timeout(Duration::from_millis(300)).is_err(), "a second request reached the stand-in");
        }
    }

    fn answer(status: &str, headers: &[&str], body: &str) -> String {
        let mut h = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
        for x in headers {
            h.push_str(x);
            h.push_str("\r\n");
        }
        format!("{h}\r\n{body}")
    }

    const HEALTH: &str = r#"{"version":"v2.170.0","name":"GoTrue","description":"GoTrue is a user registration and authentication API"}"#;

    #[test]
    fn the_check_over_the_wire_accepts_only_the_real_shape() {
        // The real shape.
        let s = StandIn::start(vec![answer("200 OK", &["X-K2-DB: 1", "Content-Type: application/json"], HEALTH)]);
        assert_eq!(check_http(&s.base), Ok(()));
        let head = s.head().to_ascii_lowercase();
        assert!(head.starts_with("get /auth/v1/health http/1.1\r\n"), "{head}");
        assert_eq!(head.contains("\r\napikey: "), ANON_KEY.is_some(), "{head}");
        assert!(head.contains("user-agent: k2-daemon/"), "{head}");
        assert!(!head.contains("authorization"), "the check carries no credential: {head}");

        // A 404 (what the *.k2.dev wildcard answers through the relay).
        let s = StandIn::start(vec![answer("404 Not Found", &["X-K2-DB: 1"], "not found")]);
        assert_eq!(check_http(&s.base), Err(Failed::Status(404)));

        // A 200 without the mark.
        let s = StandIn::start(vec![answer("200 OK", &[], HEALTH)]);
        assert_eq!(check_http(&s.base), Err(Failed::NoMark));

        // The mark, but not GoTrue's health answer.
        let s = StandIn::start(vec![answer("200 OK", &["X-K2-DB: 1"], "<html>hello</html>")]);
        assert_eq!(check_http(&s.base), Err(Failed::NotHealth));

        // A redirect to another host: refused, and never followed.
        let s = StandIn::start(vec![
            answer("302 Found", &["Location: https://evil.example/auth/v1/health"], ""),
            answer("200 OK", &["X-K2-DB: 1"], HEALTH),
        ]);
        assert_eq!(
            check_http(&s.base),
            Err(Failed::Redirect { status: 302, to: Some("evil.example".into()) })
        );
        s.head();
        s.nothing_more();

        // Nothing listening: a reserved port, refused while the guard
        // lives (docs/testing.md rule 8), held past the check.
        let dead = crate::test_env::ClosedPort::new();
        let dead_base = format!("http://127.0.0.1:{}", dead.port());
        assert!(matches!(check_http(&dead_base), Err(Failed::Unreachable(_))));
        drop(dead);
    }

    // ── The brand's account databases (hold in every brand) ─────────────

    /// Our anon key (brand/k2's `control.account_db_anon_key`).
    const OUR_ANON_KEY: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6InR0Z2NhbGZyenpna3huZmVwa2l1Iiwicm9sZSI6ImFub24iLCJpYXQiOjE3ODA1MDIyMzksImV4cCI6MjA5NjA3ODIzOX0.L28xgtYkPEj5eCNDGO5Zf5xxhdKQLxKD8c1CJRHNqI8";

    /// The anon key is the brand's or none, and ours never goes elsewhere:
    /// with none (a brand that names none) the check sends no apikey and no
    /// Authorization at all; with a brand's own key, that key alone. This
    /// build's own check sends its brand's key, or none; a brand that isn't
    /// ours never carries ours.
    #[test]
    fn brand_rule_the_anon_key_is_the_brand_s_or_none() {
        let own = "eyJhbGciOiJIUzI1NiJ9.eyJyb2xlIjoiYW5vbiJ9.cGFydG5lci1rZXk";
        let ok = || answer("200 OK", &["X-K2-DB: 1", "Content-Type: application/json"], HEALTH);
        let s = StandIn::start(vec![ok()]);
        assert_eq!(check_http_with_key(&s.base, None), Ok(()));
        let head = s.head();
        let low = head.to_ascii_lowercase();
        assert!(!low.contains("apikey"), "no key: no apikey: {head}");
        assert!(!low.contains("authorization"), "{head}");
        assert!(!head.contains(OUR_ANON_KEY), "{head}");
        let s = StandIn::start(vec![ok()]);
        assert_eq!(check_http_with_key(&s.base, Some(own)), Ok(()));
        let head = s.head();
        assert!(head.contains(&format!("\r\napikey: {own}\r\n")), "its own key: {head}");
        assert!(!head.contains(OUR_ANON_KEY), "{head}");
        let s = StandIn::start(vec![ok()]);
        assert_eq!(check_http(&s.base), Ok(()));
        let head = s.head();
        match ANON_KEY {
            Some(k) => assert!(head.contains(&format!("\r\napikey: {k}\r\n")), "{head}"),
            None => assert!(!head.to_ascii_lowercase().contains("apikey"), "{head}"),
        }
        if !k2_client::brand::IS_OURS {
            assert_ne!(ANON_KEY, Some(OUR_ANON_KEY), "a brand that isn't ours carries no key of ours");
        }
    }

    /// Our three account database bases.
    const OURS: [&str; 3] = [SUPABASE_URL, K5DB, K2DB];

    /// A brand that lists no account database has no account server:
    /// nothing resolves to one of ours, a relay list that offers one of ours
    /// is refused before any request, and a token call refuses with the
    /// line that says none is set up. The owner's own setting still names
    /// one. In a build of such a brand (brand/xy) the process resolution
    /// says the same.
    #[test]
    fn brand_rule_no_account_db_listed_means_no_account_server() {
        let _s = Served::new();
        for served in [None, Some(SUPABASE_URL), Some(K5DB), Some(K2DB)] {
            let b = resolve_in(None, &[], None, "", served);
            assert_eq!((b.url.as_str(), b.source, b.source.kind()), ("", Source::NoServer, "none"), "{served:?}");
            assert_eq!(b.source.as_str(), "none");
            assert_eq!(
                log_line(&b),
                "[connect-db] account server: none (the brand file lists none and no override names one)"
            );
        }
        for ours in OURS {
            assert_eq!(offer_served_in(&[], Some(ours), never), Offer::NotAllowed(ours.to_string()));
            assert_eq!(served(), None, "{ours}");
        }
        assert_eq!(ensure_with("", true, never), Err(none_set_up()));
        assert_eq!(ensure_with("", false, never), Err(none_set_up()));
        assert_eq!(recheck_with("", never), Err(none_set_up()));
        assert_eq!(
            check_view("", never),
            serde_json::json!({ "ok": false, "needed": true, "error": none_set_up() })
        );
        let b = resolve_in(None, &[], None, "https://db.partner.example", None);
        assert_eq!((b.url.as_str(), b.source), ("https://db.partner.example", Source::Setting));
        if ALLOWED_SERVED.is_empty() {
            assert_eq!(DEFAULT_URL, None);
            let b = base();
            assert_eq!((b.url.as_str(), b.source), ("", Source::NoServer));
            for ours in OURS {
                assert_eq!(offer_served_with(Some(ours), never), Offer::NotAllowed(ours.to_string()));
            }
            assert_eq!(base().source, Source::NoServer);
            let v = view_with(true, never);
            assert_eq!((v["url"].as_str(), v["source"].as_str()), (Some(""), Some("none")));
            assert_eq!(v["check"]["ok"], false);
            assert_eq!(v["check"]["error"], none_set_up());
        }
    }

    /// A brand that lists its own account database uses it by default and
    /// takes from a relay list only what it lists: one of ours it does not
    /// list is refused unchecked, and its own is taken after the check. Our
    /// brands keep the Supabase default.
    #[test]
    fn brand_rule_a_brand_s_own_account_db_is_used() {
        let _s = Served::new();
        let own = "https://db.partner.example";
        let b = resolve_in(Some(own), &[own], None, "", None);
        assert_eq!((b.url.as_str(), b.source), (own, Source::Default));
        assert_eq!(log_line(&b), "[connect-db] account server: https://db.partner.example (from default)");
        let b = resolve_in(Some(own), &[own], None, "", Some(K2DB));
        assert_eq!((b.url.as_str(), b.source), (own, Source::Default), "a served base it does not list");
        for ours in OURS {
            assert_eq!(offer_served_in(&[own], Some(ours), never), Offer::NotAllowed(ours.to_string()));
        }
        assert_eq!(served(), None);
        assert_eq!(offer_served_in(&[own, K5DB], Some(K5DB), passes), Offer::Adopted(K5DB.to_string()));
        assert_eq!(served().as_deref(), Some(K5DB), "our shared one, listed on purpose");
        if k2_client::brand::IS_OURS {
            assert_eq!(DEFAULT_URL, Some(SUPABASE_URL));
            assert_eq!(ALLOWED_SERVED, OURS);
        }
    }
}
