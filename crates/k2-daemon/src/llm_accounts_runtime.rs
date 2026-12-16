//! LLM login wallet, daemon side: login terminals, keep-warm loop, boot
//! import, idle-slot refresh and usage. Routes live in
//! `llm_accounts_routes.rs`; the wallet itself in
//! `k2_core::llm_accounts`.
//!
//! **Login terminal.** A daemon-owned PTY runs the tool's OWN login
//! command, argv directly (no shell, no history file), with no passport
//! and no hook variables (`K2_CELL=login`). Temp-home method: the tool's
//! home variable points at the new wallet slot, so the active login is
//! never touched. Live-swap fallback: the tool's normal login runs, the
//! daemon watches the live store for a change, captures it, and restores
//! the previous login. The daemon pulls the sign-in URL (a `BROWSER`
//! capture script plus a URL scan of the screen), a device code, and a
//! "paste the code" prompt out of the terminal so a phone never has to
//! read it. Ends itself after 15 minutes or when the CLI exits.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use k2_core::llm_accounts::slots::{self, Storage};
use k2_core::llm_accounts::{self as wallet_core, state, store, wallet, Entry, Tool, WalletError};
use k2_core::terminal::{AlacEvent, DaemonPtyConfig, DaemonPtySession, ScanRow, VisibleRow};
use serde::Serialize;
use serde_json::{json, Value};
use k2_core::brand::{CLI_NAME, PRODUCT_NAME};
use k2_core::product_name;

pub const LOGIN_TIMEOUT: Duration = Duration::from_secs(15 * 60);
/// Finished logins stay visible to `login/status` this long.
const LOGIN_KEEP: Duration = Duration::from_secs(10 * 60);
pub const LIVE_SWAP_BANNER: &str =
    "Signing in temporarily switches this tool for every session on this server.";
pub const SWITCH_NOTE: &str =
    "Changing the server default token affects every chat that uses Server default on this server.";
const KEEP_WARM_EVERY: Duration = Duration::from_secs(30 * 60);
const KEEP_WARM_FIRST: Duration = Duration::from_secs(120);

/// Who files the notice about a sign-in made outside K2.
pub const OUTSIDE_NOTICE_FROM: &str = "k2-llm";

/// The Owner/Admin notice text for one adopted sign-in (`None`: no notice;
/// only a NEW token is told about, so one account is told about once).
pub fn adopted_notice(a: &wallet::Adopted) -> Option<(String, String)> {
    if !a.notify {
        return None;
    }
    let tool = Tool::parse(&a.tool).map(Tool::display).unwrap_or("an LLM tool");
    let title = format!("{tool} sign-in made outside {PRODUCT_NAME}, saved as \"{}\"", a.label);
    let mut body = format!(
        "Someone signed in to {tool} as {} outside {PRODUCT_NAME}. {PRODUCT_NAME} saved it as a new token \"{}\".",
        a.account, a.label
    );
    if a.found_in == "slot" {
        body.push_str(&format!(
            " It was found in the token \"{}\", which needs signing in again.",
            a.found_under
        ));
    } else if a.found_in == "live" {
        body.push_str(&format!(" The token \"{}\" was left as it was; switching back to it needs no sign-in.", a.found_under));
    }
    if let Some(same) = &a.same_account_as {
        body.push_str(&format!(" That account already had a token ({same}) that was in use, so this is a second one."));
    }
    body.push_str(&format!(
        "\n\nKeep: nothing to do; it is in Settings → Language Models → Subs / Tokens.\n\
         Remove: Remove it there, or `{CLI_NAME} llm tokens remove {} \"{}\"` (it goes to Trash).",
        a.tool, a.label
    ));
    Some((title, body))
}

/// Tell the server's Owners and Admins (an `fyi` ticket, the usual owner
/// notice path) about each account K2 saw signed in outside K2 for the
/// first time on this server, and audit every adoption (token ids only,
/// never an email). Never a token; the email is the one the token list
/// shows.
pub fn notice_adopted(adopted: &[wallet::Adopted]) {
    for a in adopted {
        k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(
            "llm_accounts.outside_adopted",
            "k2",
            format!("{} {} ({})", a.tool, a.id, a.found_in),
            "daemon",
            "-",
            "cli",
        ));
    }
    for (title, body) in adopted.iter().filter_map(adopted_notice) {
        if let Err(e) = crate::feedback_routes::file_owner_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], OUTSIDE_NOTICE_FROM, &title, &body) {
            k2_core::log_debug!("[llm-accounts] outside sign-in notice not filed: {e}");
        }
    }
    if let Some(a) = adopted.first() {
        emit(Tool::parse(&a.tool));
    }
}

/// Where the browser for a login is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoginMode {
    /// The browser is on the daemon's own machine.
    ThisComputer,
    /// The person signs in on another device (web, phone, SSH): device
    /// code where the tool has one, otherwise the paste-code flow.
    OtherDevice,
}

impl LoginMode {
    pub fn parse(s: Option<&str>) -> LoginMode {
        match s.map(str::trim) {
            Some("this_computer") | Some("this-computer") | Some("local") => LoginMode::ThisComputer,
            _ => LoginMode::OtherDevice,
        }
    }
}

/// Who started a login (only they, or the owner token, may type into it
/// or see its URL / code / screen).
pub type StarterKey = String;

struct Login {
    login_id: String,
    account_id: String,
    tool: Tool,
    label: String,
    mode: LoginMode,
    method: wallet::LoginMethod,
    started_by: StarterKey,
    started_at: i64,
    started: Instant,
    finished: Option<Instant>,
    pty: Option<Arc<DaemonPtySession>>,
    dir: PathBuf,
    state: String,
    url: Option<String>,
    code: Option<String>,
    error: Option<String>,
    screen: Vec<String>,
    new_entry: bool,
    prev_state: String,
    ticket: Option<wallet::LiveSwapTicket>,
    cancel: bool,
    offer_make_active: bool,
}

/// What a client sees of a login.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginView {
    pub login_id: String,
    pub account_id: String,
    pub tool: String,
    pub label: String,
    pub mode: LoginMode,
    pub method: wallet::LoginMethod,
    pub state: String,
    /// The whole sign-in URL (never cut; clients open and copy this).
    pub url: Option<String>,
    /// The URL's host ("claude.ai"), for "Sign in at …".
    pub url_host: Option<String>,
    pub code: Option<String>,
    pub error: Option<String>,
    /// The visible terminal as logical lines (a long URL stays whole on
    /// one line).
    pub screen: Vec<String>,
    pub started_at: i64,
    pub done: bool,
    pub banner: Option<String>,
    pub offer_make_active: bool,
}

fn logins() -> &'static Mutex<HashMap<String, Login>> {
    static L: OnceLock<Mutex<HashMap<String, Login>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(HashMap::new()))
}

fn lock_logins() -> std::sync::MutexGuard<'static, HashMap<String, Login>> {
    logins().lock().unwrap_or_else(|p| p.into_inner())
}

const TERMINAL: &[&str] = &["signed_in", "failed", "cancelled", "timed_out"];

fn is_done(state: &str) -> bool {
    TERMINAL.contains(&state)
}

fn view_of(l: &Login, full: bool) -> LoginView {
    LoginView {
        login_id: l.login_id.clone(),
        account_id: l.account_id.clone(),
        tool: l.tool.as_str().into(),
        label: l.label.clone(),
        mode: l.mode,
        method: l.method,
        state: l.state.clone(),
        url: if full { l.url.clone() } else { None },
        url_host: if full { l.url.as_deref().and_then(url_host) } else { None },
        code: if full { l.code.clone() } else { None },
        error: l.error.clone(),
        screen: if full { l.screen.clone() } else { Vec::new() },
        started_at: l.started_at,
        done: is_done(&l.state),
        // A sign-in still under way with something to say (macOS is asking
        // to let K2 read the new login: answer the keychain dialog) shows
        // it as its banner, word for word.
        banner: match (&l.error, is_done(&l.state)) {
            (Some(e), false) => Some(e.clone()),
            _ => (l.method == wallet::LoginMethod::LiveSwap).then(|| LIVE_SWAP_BANNER.to_string()),
        },
        offer_make_active: l.offer_make_active,
    }
}

fn may_see(l: &Login, who: &StarterKey) -> bool {
    who == "owner-token" || *who == l.started_by
}

fn prune() {
    let mut map = lock_logins();
    map.retain(|_, l| l.finished.map(|f| f.elapsed() < LOGIN_KEEP).unwrap_or(true));
}

/// Every login a human may see (url/code/screen only for its starter
/// and the owner token).
pub fn views(who: &StarterKey) -> Vec<LoginView> {
    prune();
    let map = lock_logins();
    let mut v: Vec<LoginView> = map.values().map(|l| view_of(l, may_see(l, who))).collect();
    v.sort_by_key(|x| x.started_at);
    v
}

pub fn view(login_id: &str, who: &StarterKey) -> Option<LoginView> {
    let map = lock_logins();
    map.get(login_id).map(|l| view_of(l, may_see(l, who)))
}

/// Is a sign-in running for this account right now?
pub fn running_for(account_id: &str) -> Option<String> {
    let map = lock_logins();
    map.values()
        .find(|l| l.account_id == account_id && !is_done(&l.state))
        .map(|l| l.login_id.clone())
}

// ── Detection (pure; unit tested) ───────────────────────────────────

/// Columns of the login terminal. Wide enough that real sign-in URLs
/// (Claude ~460, Codex browser ~700 characters) never wrap at all.
pub const LOGIN_COLS: u16 = 1000;
/// Rows of the login terminal.
pub const LOGIN_ROWS: u16 = 40;
/// Scrollback rows read above the screen each tick, so a URL that
/// scrolled off before the watcher looked is still found.
pub const LOGIN_HISTORY: usize = 200;

/// Is this a usable sign-in URL? It must parse as https and its host
/// must not be this machine (a local OAuth callback). Only the host is
/// tested: a `redirect_uri=http://localhost…` query parameter is part
/// of a real sign-in URL and must not drop it.
pub fn sign_in_url_ok(u: &str) -> bool {
    if !u.starts_with("https://") || u.len() < 12 {
        return false;
    }
    match url::Url::parse(u) {
        Ok(p) => p.scheme() == "https" && p.host().is_some() && !is_local_host(&p),
        Err(_) => false,
    }
}

fn is_local_host(u: &url::Url) -> bool {
    match u.host() {
        Some(url::Host::Domain(d)) => {
            let d = d.trim_end_matches('.').to_ascii_lowercase();
            d == "localhost" || d.ends_with(".localhost")
        }
        Some(url::Host::Ipv4(ip)) => ip.is_loopback() || ip.is_unspecified(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback() || ip.is_unspecified(),
        None => false,
    }
}

/// Characters that may appear in a URL (RFC 3986 unreserved, reserved
/// and `%`).
fn is_url_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c)
}

/// Trim what surrounds a URL in prose, and nothing that belongs to it:
/// a trailing `.` or `,`; a `)` or `]` only when it closes nothing in
/// the URL; a `'` only when the URL was opened with one.
fn trim_url(u: &str, quoted: bool) -> &str {
    let mut s = u;
    loop {
        let before = s.len();
        s = s.trim_end_matches(['.', ',']);
        if s.ends_with(')') && s.matches(')').count() > s.matches('(').count() {
            s = &s[..s.len() - 1];
        }
        if s.ends_with(']') && s.matches(']').count() > s.matches('[').count() {
            s = &s[..s.len() - 1];
        }
        if quoted && s.ends_with('\'') {
            s = &s[..s.len() - 1];
        }
        if s.len() == before {
            return s;
        }
    }
}

/// Every sign-in URL in some text, in order: https, not a local
/// callback, never shortened except for surrounding punctuation.
pub fn url_candidates(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw in text.split(|c: char| c.is_whitespace() || c == '"' || c == '<' || c == '>' || c == '`') {
        let Some(pos) = raw.find("https://") else { continue };
        let quoted = raw[..pos].ends_with('\'');
        let tail = &raw[pos..];
        let end = tail.find(|c: char| !is_url_char(c)).unwrap_or(tail.len());
        let u = trim_url(&tail[..end], quoted);
        if sign_in_url_ok(u) {
            out.push(u.to_string());
        }
    }
    out
}

/// The first sign-in URL in some text: https, not a localhost callback.
pub fn find_url(text: &str) -> Option<String> {
    url_candidates(text).into_iter().next()
}

/// The hosts a tool's sign-in page lives on (a host or any subdomain
/// of it matches). A link on another host is only used when no
/// vendor link is on screen.
pub fn vendor_hosts(tool: Tool) -> &'static [&'static str] {
    match tool {
        Tool::Claude => &["claude.ai", "claude.com", "anthropic.com"],
        Tool::Codex => &["auth.openai.com", "chatgpt.com", "openai.com"],
        Tool::Grok => &["x.ai"],
        Tool::Gemini => &["accounts.google.com"],
    }
}

/// The host of a URL, for "Sign in at claude.ai".
pub fn url_host(u: &str) -> Option<String> {
    url::Url::parse(u).ok().and_then(|p| p.host_str().map(|h| h.to_string()))
}

fn host_is_vendor(tool: Tool, u: &url::Url) -> bool {
    let Some(h) = u.host_str() else { return false };
    let h = h.to_ascii_lowercase();
    vendor_hosts(tool).iter().any(|d| h == *d || h.ends_with(&format!(".{d}")))
}

/// Does the URL look like a sign-in page (not a docs or status link)?
fn looks_like_sign_in(u: &url::Url) -> bool {
    let path = u.path().to_ascii_lowercase();
    let path_hit = ["oauth", "authorize", "device", "login", "signin", "sign-in", "activate", "auth"]
        .iter()
        .any(|w| path.contains(w));
    let query_hit = u.query_pairs().any(|(k, _)| {
        matches!(k.as_ref(), "client_id" | "user_code" | "code_challenge" | "response_type" | "redirect_uri" | "state")
    });
    path_hit || query_hit
}

/// Does a query parameter send the browser back to this machine
/// (`redirect_uri=http://localhost:1455/…`)? Such a link only finishes
/// in a browser on the server itself.
pub fn redirects_to_local(u: &str) -> bool {
    let Ok(p) = url::Url::parse(u) else { return false };
    p.query_pairs()
        .any(|(_, v)| url::Url::parse(&v).map(|r| is_local_host(&r)).unwrap_or(false))
}

/// Where a sign-in URL was read from. Higher wins a tie.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum UrlSource {
    /// Text on the terminal (may have been cut by layout).
    Screen,
    /// The BROWSER shim: the tool's own "open this URL" call, whole.
    ShimFile,
    /// An OSC 8 hyperlink target: whole, can't be cut by layout.
    Osc8,
}

/// A candidate sign-in URL and where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlCandidate {
    pub url: String,
    pub source: UrlSource,
}

/// Pick the sign-in URL deliberately, never "the first https link":
/// 1. on another device, a link that sends the browser back to
///    localhost can't finish, so any other link beats it;
/// 2. a link on the tool's own sign-in hosts ([`vendor_hosts`]);
/// 3. a link shaped like a sign-in (oauth/device path, client_id…);
/// 4. the source: OSC 8 target > BROWSER shim > screen text;
/// 5. the latest one (a tool that issues a new link prints it last).
pub fn pick_url(tool: Tool, mode: LoginMode, cands: &[UrlCandidate]) -> Option<UrlCandidate> {
    cands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| {
            let p = url::Url::parse(&c.url).ok()?;
            let reachable = mode == LoginMode::ThisComputer || !redirects_to_local(&c.url);
            Some(((reachable, host_is_vendor(tool, &p), looks_like_sign_in(&p), c.source, i), c))
        })
        .max_by(|a, b| a.0.cmp(&b.0))
        .map(|(_, c)| c.clone())
}

/// Rebuild logical lines from the visible rows. A row the terminal
/// soft-wrapped (alacritty's WRAPLINE: the tool wrote one long line,
/// e.g. Claude's sign-in URL, and the terminal broke it at the last
/// column) continues on the next row with no newline between them.
/// Rows the tool ended with its own newline stay separate lines.
pub fn logical_lines(rows: &[VisibleRow]) -> Vec<String> {
    let mut out = Vec::with_capacity(rows.len());
    let mut cur = String::new();
    for r in rows {
        cur.push_str(&r.text);
        if !r.wrapped {
            out.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Does the text so far end inside a URL (its last token is one)?
fn ends_in_url(cur: &str) -> bool {
    let last = cur.rsplit(char::is_whitespace).next().unwrap_or("");
    last.find("https://").map(|p| last[p..].chars().all(is_url_char)).unwrap_or(false)
}

/// Is a row the rest of a URL the tool broke with its own newline at
/// the terminal edge? One token of URL characters, nothing else, and
/// not something that stands alone (a new link, a device code, a
/// "Label:" prompt).
fn is_url_continuation(row: &str) -> bool {
    let s = row.trim();
    !s.is_empty()
        && s.chars().all(is_url_char)
        && !s.starts_with("http://")
        && !s.starts_with("https://")
        && !s.ends_with(':')
        && find_device_code(&format!("code {s}")).as_deref() != Some(s)
}

/// Logical lines from scan rows (screen and scrollback). Joins a
/// terminal soft wrap (WRAPLINE) like [`logical_lines`], and also a
/// HARD wrap: a CLI that breaks a long URL itself writes a newline at
/// the last column, so alacritty sets no WRAPLINE. A row that fills
/// every column and ends inside a URL is joined to the next row when
/// that row is only the URL's continuation ([`is_url_continuation`]).
/// A URL that ends exactly at the edge followed by ordinary text is
/// not glued.
pub fn scan_lines(rows: &[ScanRow], cols: usize) -> Vec<String> {
    let mut out = Vec::with_capacity(rows.len());
    let mut cur = String::new();
    let mut continuing = false;
    for (i, r) in rows.iter().enumerate() {
        cur.push_str(if continuing { r.text.trim_start() } else { &r.text });
        continuing = false;
        if r.wrapped {
            continue;
        }
        let at_edge = cols > 0 && r.text.chars().count() >= cols;
        if at_edge && ends_in_url(&cur) {
            if let Some(next) = rows.get(i + 1) {
                if is_url_continuation(&next.text) {
                    continuing = true;
                    continue;
                }
            }
        }
        out.push(std::mem::take(&mut cur));
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// One read of the login terminal: the sign-in URL candidates from
/// every source, the text to search for a code, and what to show.
#[derive(Debug, Clone, Default)]
pub struct LoginScan {
    pub candidates: Vec<UrlCandidate>,
    /// Screen + scrollback as logical lines (for the device code).
    pub all_text: String,
    /// The visible screen as logical lines (for the paste prompt).
    pub screen_text: String,
    /// The last 30 visible logical lines, trailing blanks dropped
    /// ("Show terminal"; a long URL stays on one line).
    pub screen: Vec<String>,
}

/// Read scan rows and the BROWSER-shim file's lines into candidates.
pub fn scan_login(rows: &[ScanRow], cols: usize, shim_lines: &str) -> LoginScan {
    let mut candidates: Vec<UrlCandidate> = Vec::new();
    for r in rows {
        for l in &r.links {
            if sign_in_url_ok(l) && !candidates.iter().any(|c| c.url == *l) {
                candidates.push(UrlCandidate { url: l.clone(), source: UrlSource::Osc8 });
            }
        }
    }
    // The shim gets the URL as one argument: take each line whole.
    for line in shim_lines.lines() {
        let u = line.trim();
        if sign_in_url_ok(u) {
            candidates.push(UrlCandidate { url: u.to_string(), source: UrlSource::ShimFile });
        } else {
            for u in url_candidates(u) {
                candidates.push(UrlCandidate { url: u, source: UrlSource::ShimFile });
            }
        }
    }
    let all = scan_lines(rows, cols);
    let all_text = all.join("\n");
    for u in url_candidates(&all_text) {
        candidates.push(UrlCandidate { url: u, source: UrlSource::Screen });
    }
    let first_visible = rows.iter().position(|r| r.visible).unwrap_or(rows.len());
    let visible = scan_lines(&rows[first_visible..], cols);
    let mut screen: Vec<String> = visible.iter().map(|l| l.trim_end().to_string()).collect();
    while screen.last().map(|l| l.trim().is_empty()).unwrap_or(false) {
        screen.pop();
    }
    let start = screen.len().saturating_sub(30);
    LoginScan { candidates, all_text, screen_text: visible.join("\n"), screen: screen[start..].to_vec() }
}

/// The sign-in URL to hold after one read. A whole URL (OSC 8 target or
/// the BROWSER-shim file) wins whenever there is one. A screen read
/// never shortens what we hold: a read that is a prefix of the stored
/// URL (cut at a row edge, or partly scrolled) keeps the stored one; a
/// longer read that extends it, or a different URL (the tool issued a
/// new one), replaces it.
pub fn next_url(stored: Option<&str>, from_file: Option<String>, from_screen: Option<String>) -> Option<String> {
    if from_file.is_some() {
        return from_file;
    }
    match (stored, from_screen) {
        (Some(old), Some(new)) if old.starts_with(new.as_str()) => Some(old.to_string()),
        (_, Some(new)) => Some(new),
        (old, None) => old.map(str::to_string),
    }
}

/// [`next_url`] for a [`pick_url`] result: an OSC 8 or shim pick is
/// whole and replaces what we hold; a screen pick never shortens it.
pub fn next_url_from(stored: Option<&str>, picked: Option<UrlCandidate>) -> Option<String> {
    match picked {
        Some(c) if c.source == UrlSource::Screen => next_url(stored, None, Some(c.url)),
        Some(c) => next_url(stored, Some(c.url), None),
        None => next_url(stored, None, None),
    }
}

/// A device code shown in the terminal: `XXXX-XXXX` / `XXXX-XXXXX`
/// (letters and digits, upper case), next to the word "code".
pub fn find_device_code(text: &str) -> Option<String> {
    let lower = text.to_ascii_lowercase();
    if !lower.contains("code") {
        return None;
    }
    for raw in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-')) {
        let parts: Vec<&str> = raw.split('-').collect();
        if parts.len() == 2
            && (4..=5).contains(&parts[0].len())
            && (4..=5).contains(&parts[1].len())
            && parts.iter().all(|p| p.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit()))
            && parts.iter().any(|p| p.chars().any(|c| c.is_ascii_digit()) || p.len() >= 4)
        {
            return Some(raw.to_string());
        }
    }
    None
}

/// Is the tool waiting for a pasted authorization code?
pub fn wants_pasted_code(text: &str) -> bool {
    let l = text.to_ascii_lowercase();
    l.contains("paste code here") || l.contains("paste the code") || l.contains("enter the code") && l.contains("paste")
}

// ── The login command per tool ──────────────────────────────────────

/// argv and env for a tool's own login (never through a shell).
pub fn login_command(
    tool: Tool,
    mode: LoginMode,
    method: wallet::LoginMethod,
    slot: &Path,
) -> (String, Vec<String>, Vec<(String, String)>) {
    let temp = method == wallet::LoginMethod::TempHome;
    let mut env = Vec::new();
    if temp {
        env.push((tool.home_env_var().to_string(), slot.to_string_lossy().into_owned()));
    }
    let args: Vec<String> = match tool {
        // Never reached: start_login refuses tools without sign-in logins.
        Tool::Gemini => Vec::new(),
        Tool::Claude => vec!["auth".into(), "login".into(), "--claudeai".into()],
        Tool::Codex => {
            let mut a = vec![
                "login".into(),
                "-c".into(),
                "cli_auth_credentials_store=\"file\"".into(),
            ];
            if mode == LoginMode::OtherDevice {
                a.push("--device-auth".into());
            }
            a
        }
        Tool::Grok => {
            let mut a = vec!["login".into()];
            if mode == LoginMode::OtherDevice {
                a.push("--device-auth".into());
            }
            if temp {
                // Never share the running leader (it holds the active
                // login): an isolated leader socket inside the slot.
                a.push("--leader-socket".into());
                a.push(slot.join("leader-login.sock").to_string_lossy().into_owned());
            }
            a
        }
    };
    (tool.program().to_string(), args, env)
}

/// One read of a login terminal, for a watcher: the sign-in URL to hold
/// next, a device code, and whether the tool waits for a pasted code.
/// Person sign-ins (`person_wallet_runtime`) read the terminal through
/// this, with the same S1 capture server sign-ins use: OSC 8 targets >
/// the BROWSER shim > screen text (soft and hard wraps joined, 1,000
/// columns, 200 lines of scrollback), picked by [`pick_url`], never
/// shortened ([`next_url_from`]).
pub struct LoginTick {
    pub url: Option<String>,
    pub code: Option<String>,
    pub paste: bool,
}

pub fn read_login_tick(pty: &DaemonPtySession, dir: &Path, tool: Tool, mode: LoginMode, stored: Option<&str>) -> LoginTick {
    let shim = std::fs::read_to_string(dir.join("urls")).unwrap_or_default();
    login_tick_from(&pty.scan_rows(LOGIN_HISTORY), &shim, tool, mode, stored)
}

/// [`read_login_tick`] over captured rows and the shim file's text (pure;
/// the fixtures test this).
pub fn login_tick_from(rows: &[ScanRow], shim: &str, tool: Tool, mode: LoginMode, stored: Option<&str>) -> LoginTick {
    let scan = scan_login(rows, LOGIN_COLS as usize, shim);
    let picked = pick_url(tool, mode, &scan.candidates);
    LoginTick {
        url: next_url_from(stored, picked),
        code: find_device_code(&scan.all_text),
        paste: wants_pasted_code(&scan.screen_text),
    }
}

pub(crate) fn write_browser_script(dir: &Path, mode: LoginMode) -> std::io::Result<PathBuf> {
    let script = dir.join("browser.sh");
    let urls = dir.join("urls");
    let open_line = match mode {
        LoginMode::ThisComputer if cfg!(target_os = "macos") => "/usr/bin/open \"$1\" >/dev/null 2>&1 &\n",
        LoginMode::ThisComputer => "command -v xdg-open >/dev/null 2>&1 && xdg-open \"$1\" >/dev/null 2>&1 &\n",
        LoginMode::OtherDevice => "",
    };
    let body = format!(
        "#!/bin/sh\n# {PRODUCT_NAME} login terminal: hand the sign-in URL to the daemon.\nprintf '%s\\n' \"$1\" >> '{}'\n{}exit 0\n",
        urls.to_string_lossy().replace('\'', "'\\''"),
        open_line
    );
    std::fs::write(&script, body)?;
    store::set_mode(&script, 0o700)?;
    Ok(script)
}

// ── Start / input / cancel ─────────────────────────────────────────

fn emit(tool: Option<Tool>) {
    crate::session_events::emit_llm_accounts_changed(tool.map(|t| t.as_str()));
}

/// Server sign-in watcher threads still running (each emits its last
/// `llm_accounts_changed` before it counts down).
static WATCHERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many sign-in watchers are still running. Tests wait for 0 so a
/// previous test's sign-in can't emit into the next test's event bus.
pub fn login_watchers() -> usize {
    WATCHERS.load(std::sync::atomic::Ordering::SeqCst)
}

/// Start the login terminal for `entry`. One at a time per account: a
/// second request returns the running one.
///
/// The tool's CLI must be on the PATH the login terminal runs with
/// ([`k2_core::terminal::daemon_pty::preflight_program`], the spawn's own
/// rule). When it is not and the tool has a fixed install command, the
/// login reads `installing` while the installer ([`ensure_cli`], 180 s)
/// runs on its own thread, then the sign-in starts exactly as it would
/// have. A tool with no install command here is refused with what to
/// install, never the raw spawn error.
///
/// Only a caller with `may_install` (the owner token, an Admin or Owner
/// login: [`crate::llm_accounts_routes::may_install`]) starts an install;
/// anyone else's sign-in for a missing CLI is refused with
/// [`ADMIN_REQUIRED`] and nothing runs.
///
/// [`ensure_cli`]: k2_core::terminal::ensure_cli::ensure_cli
pub fn start_login(
    entry: &Entry,
    new_entry: bool,
    prev_state: &str,
    mode: LoginMode,
    started_by: &StarterKey,
    may_install: bool,
) -> Result<LoginView, WalletError> {
    if k2_core::airgap::enabled() {
        return Err(WalletError::AirGap);
    }
    let tool = entry.tool().ok_or_else(|| WalletError::UnknownTool(entry.tool.clone()))?;
    if !tool.subscription_supported() || entry.is_api_key() {
        return Err(WalletError::Conflict(
            "api_key_login",
            "this token is an API token; there is no sign-in to run".into(),
        ));
    }
    if let Some(id) = running_for(&entry.id) {
        return view(&id, started_by).ok_or(WalletError::NotFound(id));
    }
    let method = wallet::login_method(tool);
    let login_id = format!("login_{}", &uuid::Uuid::new_v4().simple().to_string()[..16]);
    let dir = store::wallet_root().join(".login").join(&login_id);
    store::ensure_private_dir(&dir).map_err(|e| WalletError::Io(e.to_string()))?;
    let browser = write_browser_script(&dir, mode).map_err(|e| WalletError::Io(e.to_string()))?;
    let slot = store::slot_dir(tool, &entry.id);
    store::ensure_private_dir(&slot).map_err(|e| WalletError::Io(e.to_string()))?;

    let (program, args, extra_env) = login_command(tool, mode, method, &slot);
    let mut env: HashMap<String, String> = HashMap::new();
    for (k, v) in extra_env {
        env.insert(k, v);
    }
    env.insert("BROWSER".into(), browser.to_string_lossy().into_owned());
    env.insert("K2_CELL".into(), "login".into());
    if mode == LoginMode::OtherDevice {
        env.insert("NO_OPEN_BROWSER".into(), "1".into());
    }
    let cwd = if method == wallet::LoginMethod::TempHome { slot.clone() } else { k2_core::paths::home_dir().unwrap_or_else(|| slot.clone()) };

    let need = cli_need(&program, &env);
    if need == CliNeed::NoInstaller {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(WalletError::Conflict("cli_not_installed", not_installed_hint(tool, &program)));
    }
    if need == CliNeed::Install && !may_install {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(WalletError::Conflict(ADMIN_REQUIRED, admin_installs_hint(tool)));
    }
    let installing = need == CliNeed::Install;
    let spec = LaunchSpec { program, args, env, cwd };
    let login = Login {
        login_id: login_id.clone(),
        account_id: entry.id.clone(),
        tool,
        label: entry.label.clone(),
        mode,
        method,
        started_by: started_by.clone(),
        started_at: chrono::Utc::now().timestamp(),
        started: Instant::now(),
        finished: None,
        pty: None,
        dir: dir.clone(),
        state: if installing { "installing".into() } else { "signing_in".into() },
        url: None,
        code: None,
        error: None,
        screen: Vec::new(),
        new_entry,
        prev_state: prev_state.to_string(),
        ticket: None,
        cancel: false,
        offer_make_active: false,
    };
    lock_logins().insert(login_id.clone(), login);

    if installing {
        let id = login_id.clone();
        let program = spec.program.clone();
        let spawned = install_in_background(format!("llm-install-{}", &login_id[6..12]), tool, program, move |outcome| {
            after_install(&id, tool, spec, outcome)
        });
        if let Err(e) = spawned {
            lock_logins().remove(&login_id);
            let _ = std::fs::remove_dir_all(&dir);
            return Err(WalletError::Io(e.to_string()));
        }
    } else if let Err(e) = launch(&login_id, spec, ROUTE_TOOL_WAIT) {
        lock_logins().remove(&login_id);
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e);
    }
    emit(Some(tool));
    view(&login_id, started_by).ok_or(WalletError::NotFound(login_id))
}

/// What the login terminal runs: argv, env and working folder.
struct LaunchSpec {
    program: String,
    args: Vec<String>,
    env: HashMap<String, String>,
    cwd: PathBuf,
}

/// Start the login terminal for a login already in the map (its live
/// swap begins here, so nothing is swapped while an installer runs), and
/// its watcher. On a failed start, a live swap is put back and a new
/// token's half-made row is discarded; the caller ends the login.
fn launch(login_id: &str, spec: LaunchSpec, db_wait: Duration) -> Result<(), WalletError> {
    let (tool, account_id, started_by, method, new_entry, dir) = {
        let map = lock_logins();
        let l = map.get(login_id).ok_or_else(|| WalletError::NotFound(login_id.to_string()))?;
        (l.tool, l.account_id.clone(), l.started_by.clone(), l.method, l.new_entry, l.dir.clone())
    };
    let ticket = if method == wallet::LoginMethod::LiveSwap {
        let t = with_tool_db(tool, db_wait, "starting a sign-in", |conn| wallet::begin_live_swap(conn, tool, &account_id, Some(&started_by)))?;
        notice_adopted(&t.adopted);
        Some(t)
    } else {
        None
    };
    let undo = |ticket: &Option<wallet::LiveSwapTicket>| {
        if let Some(t) = ticket {
            let _ = with_tool_db(tool, LOGIN_TOOL_WAIT, "putting the previous login back after a sign-in", |conn| wallet::live_swap_abort(conn, t));
        } else if new_entry {
            let db = k2_core::db::shared();
            let conn = db.lock();
            let _ = wallet::discard_unfinished(&conn, &account_id);
        }
    };
    let cfg = DaemonPtyConfig {
        cols: LOGIN_COLS,
        rows: LOGIN_ROWS,
        cwd: Some(spec.cwd),
        program: Some(spec.program),
        args: spec.args,
        env: spec.env,
        drain_on_exit: true,
        label: format!("{} sign-in", tool.display()),
        ..Default::default()
    };
    let pty = match DaemonPtySession::spawn(cfg) {
        Ok(p) => p,
        Err(e) => {
            undo(&ticket);
            let _ = std::fs::remove_dir_all(&dir);
            return Err(WalletError::Io(format!("could not start {} sign-in: {e}", tool.display())));
        }
    };
    let events = pty.subscribe_events();
    let mut pty = Some(pty);
    let mut ticket = ticket;
    if let Some(l) = lock_logins().get_mut(login_id).filter(|l| !is_done(&l.state)) {
        l.pty = pty.take();
        l.ticket = ticket.take();
        // The 15 minutes are the sign-in's, not the installer's.
        l.started = Instant::now();
        if l.state == "installing" {
            l.state = "signing_in".into();
        }
    }
    if let Some(p) = pty {
        // The login is gone (pruned) or ended (cancelled while it was
        // installing): stop what was just started.
        p.kill();
        undo(&ticket);
        return Err(WalletError::NotFound(login_id.to_string()));
    }
    let id = login_id.to_string();
    WATCHERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let spawned = std::thread::Builder::new()
        .name(format!("llm-login-{}", &login_id[6..12]))
        .spawn(move || {
            watch(id, events);
            // After the watcher's last event (finish emits), so a caller
            // waiting on `login_watchers() == 0` sees no late event.
            WATCHERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        });
    if let Err(e) = spawned {
        WATCHERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        return Err(WalletError::Io(e.to_string()));
    }
    Ok(())
}

/// After the installer: start the sign-in, or end the login failed (plain
/// words) or cancelled. A login cancelled while it was installing has
/// already ended ([`cancel`]): nothing is started for it.
fn after_install(login_id: &str, tool: Tool, spec: LaunchSpec, outcome: Result<(), String>) {
    let Some((cancelled, done, account_id, prev_state, new_entry)) = lock_logins()
        .get(login_id)
        .map(|l| (l.cancel, is_done(&l.state), l.account_id.clone(), l.prev_state.clone(), l.new_entry))
    else {
        return;
    };
    if done {
        return;
    }
    if cancelled {
        restore_entry_state(&account_id, tool, &prev_state, new_entry);
        finish(login_id, "cancelled", None, false);
        return;
    }
    let failed = match outcome {
        Err(words) => Some(words),
        Ok(()) => launch(login_id, spec, LOGIN_TOOL_WAIT).err().map(|e| e.to_string()),
    };
    match failed {
        // Cancelled while its terminal was starting: the cancel ended it.
        Some(_) if lock_logins().get(login_id).is_none_or(|l| is_done(&l.state)) => {}
        Some(words) => {
            restore_entry_state(&account_id, tool, &prev_state, new_entry);
            finish(login_id, "failed", Some(words), false);
        }
        None => emit(Some(tool)),
    }
}

// ── A missing CLI at sign-in ────────────────────────────────────────

/// Install `program` on a thread of its own (an installer can take
/// minutes: never on a request thread), then call `then` with `Ok`, or
/// `Err` holding the words a login shows ([`install_failed_words`]: plain
/// words only; the installer's own output goes to the daemon log, as it
/// may name the home folder, the user or a proxy host).
///
/// One installer per program at a time: a sign-in that asks while that
/// program's install runs joins it, and every sign-in waiting on it goes
/// on from its one result. At most [`MAX_INSTALLS`] installers run at
/// once; one over the cap waits for a turn (its sign-in reads
/// `installing` meanwhile), and the installer's own 180 s limit bounds
/// the wait. Counted with the sign-in watchers, so a test waiting for
/// quiet waits for it.
fn install_in_background<F>(thread_name: String, tool: Tool, program: String, then: F) -> std::io::Result<()>
where
    F: FnOnce(Result<(), String>) + Send + 'static,
{
    let mut running = lock_installs();
    if let Some(waiting) = running.get_mut(&program) {
        waiting.push(Box::new(then));
        return Ok(());
    }
    running.insert(program.clone(), vec![Box::new(then)]);
    WATCHERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let prog = program.clone();
    let spawned = std::thread::Builder::new().name(thread_name).spawn(move || {
        let outcome = {
            let _turn = InstallTurn::wait();
            install_cli(&prog).map_err(|e| {
                log_install_failure(tool, &prog, &e);
                install_failed_words(tool)
            })
        };
        let waiting = lock_installs().remove(&prog).unwrap_or_default();
        for then in waiting {
            then(outcome.clone());
        }
        WATCHERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    });
    if spawned.is_err() {
        running.remove(&program);
        WATCHERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
    spawned.map(|_| ())
}

/// How many CLI installers may run at once.
pub const MAX_INSTALLS: usize = 2;

/// What a sign-in does once the install it waits on ends.
type InstallDone = Box<dyn FnOnce(Result<(), String>) + Send>;

/// The installs running now, by program, with the sign-ins waiting on each.
fn lock_installs() -> std::sync::MutexGuard<'static, HashMap<String, Vec<InstallDone>>> {
    static RUNNING: OnceLock<Mutex<HashMap<String, Vec<InstallDone>>>> = OnceLock::new();
    RUNNING.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap_or_else(|p| p.into_inner())
}

static INSTALLS_RUNNING: Mutex<usize> = Mutex::new(0);
static INSTALL_TURN_FREE: std::sync::Condvar = std::sync::Condvar::new();

/// One of the [`MAX_INSTALLS`] turns, held while an installer runs.
struct InstallTurn;

impl InstallTurn {
    fn wait() -> InstallTurn {
        let mut n = INSTALLS_RUNNING.lock().unwrap_or_else(|p| p.into_inner());
        while *n >= MAX_INSTALLS {
            n = INSTALL_TURN_FREE.wait(n).unwrap_or_else(|p| p.into_inner());
        }
        *n += 1;
        InstallTurn
    }
}

impl Drop for InstallTurn {
    fn drop(&mut self) {
        let mut n = INSTALLS_RUNNING.lock().unwrap_or_else(|p| p.into_inner());
        *n = n.saturating_sub(1);
        INSTALL_TURN_FREE.notify_one();
    }
}

/// Is the tool's CLI ready for its login terminal?
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CliNeed {
    Ready,
    /// Missing, and the fixed install table has a command for it.
    Install,
    /// Missing, and there is nothing here to install it with.
    NoInstaller,
}

/// Resolved exactly as the login terminal's spawn resolves it (same child
/// PATH, same test guard, Windows PATHEXT).
pub(crate) fn cli_need(program: &str, env: &HashMap<String, String>) -> CliNeed {
    if k2_core::terminal::daemon_pty::preflight_program(program, env).is_ok() {
        CliNeed::Ready
    } else if k2_core::terminal::ensure_cli::fixed_install_command(program).is_some() {
        CliNeed::Install
    } else {
        CliNeed::NoInstaller
    }
}

/// Is the tool's CLI on the PATH agents and sign-ins run with? (The
/// providers list's `installed`.)
pub fn cli_installed(tool: Tool) -> bool {
    k2_core::terminal::daemon_pty::preflight_program(tool.program(), &HashMap::new()).is_ok()
}

/// Can the daemon install the tool's CLI itself? (The providers list's
/// `install`.)
pub fn cli_installable(tool: Tool) -> bool {
    k2_core::terminal::ensure_cli::fixed_install_command(tool.program()).is_some()
}

/// The longest installer message the daemon log carries for one install.
const INSTALL_LOG_MAX: usize = 600;

/// What a failed install's sign-in says. The same for everyone: the
/// installer's own words are in the daemon log ([`log_install_failure`]).
pub fn install_failed_words(tool: Tool) -> String {
    format!("{PRODUCT_NAME} could not install {}. Ask an Admin to check the server log.", tool.display())
}

/// The installer's own words, on one line and bounded, for the daemon
/// log only.
fn install_log_line(tool: Tool, program: &str, err: &str) -> String {
    let flat: String = err.split_whitespace().collect::<Vec<_>>().join(" ");
    let words = if flat.chars().count() > INSTALL_LOG_MAX {
        let cut: String = flat.chars().take(INSTALL_LOG_MAX).collect();
        format!("{cut}…")
    } else if flat.is_empty() {
        "the installer gave no reason".to_string()
    } else {
        flat
    };
    format!("[llm-accounts] installing {program} for a {} sign-in failed: {words}", tool.display())
}

fn log_install_failure(tool: Tool, program: &str, err: &str) {
    k2_core::log_debug!("{}", install_log_line(tool, program, err));
}

/// The code of a sign-in refused because it would install a CLI and the
/// caller is not an Admin (the route answers it as a 403).
pub const ADMIN_REQUIRED: &str = "admin_required";

/// Why a Member's sign-in for a missing CLI stops.
pub fn admin_installs_hint(tool: Tool) -> String {
    format!("Ask an Admin to install {}.", tool.display())
}

pub(crate) fn not_installed_hint(tool: Tool, program: &str) -> String {
    format!(
        "{} is not installed on this server, and {PRODUCT_NAME} has no installer for it here. \
         Install the {program} command on this server so it is on the PATH agents run with, then try again.",
        tool.display()
    )
}

/// What installs a missing CLI. Production: [`ensure_cli`] (the fixed
/// install command only). Tests swap in a fake through
/// [`set_cli_installer_for_tests`]; no environment variable reaches it.
///
/// [`ensure_cli`]: k2_core::terminal::ensure_cli::ensure_cli
pub type CliInstaller = Arc<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

static CLI_INSTALLER: Mutex<Option<CliInstaller>> = Mutex::new(None);

/// Tests only: run `f` instead of the real installer (`None` puts the
/// real one back). Tests pass `ensure_cli_with_shell` with a local script.
#[doc(hidden)]
pub fn set_cli_installer_for_tests(f: Option<CliInstaller>) {
    *CLI_INSTALLER.lock().unwrap_or_else(|p| p.into_inner()) = f;
}

fn install_cli(program: &str) -> Result<(), String> {
    let fake = CLI_INSTALLER.lock().unwrap_or_else(|p| p.into_inner()).clone();
    match fake {
        Some(f) => f(program),
        None => k2_core::terminal::ensure_cli::ensure_cli(program).map(|_| ()),
    }
}

/// Type into a login terminal (the pasted code + Enter). Only its
/// starter or the owner token. The text is never logged or stored.
pub fn input(login_id: &str, text: &str, who: &StarterKey) -> Result<(), (u16, &'static str, String)> {
    let map = lock_logins();
    let l = map.get(login_id).ok_or((404, "not_found", "no such login".to_string()))?;
    if !may_see(l, who) {
        return Err((403, "forbidden", "only the person who started this sign-in can type into it".into()));
    }
    if is_done(&l.state) {
        return Err((409, "login_done", "this sign-in has already finished".into()));
    }
    let clean: String = text.chars().filter(|c| !c.is_control()).collect();
    if clean.is_empty() || clean.len() > 4096 {
        return Err((400, "bad_request", "text must be 1–4096 printable characters".into()));
    }
    if let Some(pty) = &l.pty {
        let mut bytes = clean.into_bytes();
        bytes.push(b'\r');
        use k2_core::terminal::daemon_pty::WriteRefused;
        match pty.try_write(bytes) {
            Ok(()) => {}
            Err(WriteRefused::Busy) => return Err((409, "busy", "the sign-in isn't reading input right now; try again".into())),
            Err(WriteRefused::Closed) => return Err((409, "login_done", "this sign-in's terminal has ended".into())),
            Err(WriteRefused::NotAllowed) => return Err((403, "forbidden", "this login may not type into that terminal".into())),
        }
    }
    Ok(())
}

/// Said with a cancel that came while the CLI was still installing.
pub const CANCEL_INSTALL_NOTE: &str = "Cancelling stops the sign-in; an install that already started finishes on its own.";

/// Cancel a sign-in. One still `installing` ends at once (its token is put
/// back as it was); the installer itself is not stopped, and finishes on
/// its own: the second value is then [`CANCEL_INSTALL_NOTE`].
pub fn cancel(login_id: &str, who: &StarterKey) -> Result<(LoginView, Option<&'static str>), (u16, &'static str, String)> {
    let (account_id, tool, prev_state, new_entry) = {
        let mut map = lock_logins();
        let l = map.get_mut(login_id).ok_or((404, "not_found", "no such login".to_string()))?;
        if !may_see(l, who) {
            return Err((403, "forbidden", "only the person who started this sign-in can cancel it".into()));
        }
        l.cancel = true;
        if l.state != "installing" {
            return Ok((view_of(l, true), None));
        }
        (l.account_id.clone(), l.tool, l.prev_state.clone(), l.new_entry)
    };
    restore_entry_state(&account_id, tool, &prev_state, new_entry);
    finish(login_id, "cancelled", None, false);
    let v = view(login_id, who).ok_or((404, "not_found", "no such login".to_string()))?;
    Ok((v, Some(CANCEL_INSTALL_NOTE)))
}

// ── Watcher ─────────────────────────────────────────────────────────

fn update<F: FnOnce(&mut Login)>(id: &str, f: F) -> Option<(String, Tool)> {
    let mut map = lock_logins();
    let l = map.get_mut(id)?;
    let before = (l.state.clone(), l.url.clone(), l.code.clone());
    f(l);
    let after = (l.state.clone(), l.url.clone(), l.code.clone());
    (before != after).then(|| (l.state.clone(), l.tool))
}

fn finish(id: &str, state_: &str, error: Option<String>, offer: bool) {
    let dir_and_pty = {
        let mut map = lock_logins();
        map.get_mut(id).map(|l| {
            l.state = state_.to_string();
            l.error = error;
            l.offer_make_active = offer;
            l.finished = Some(Instant::now());
            l.ticket = None;
            (l.dir.clone(), l.pty.take(), l.tool)
        })
    };
    if let Some((dir, pty, tool)) = dir_and_pty {
        if let Some(p) = pty {
            p.kill();
        }
        let _ = std::fs::remove_dir_all(&dir);
        emit(Some(tool));
    }
}

fn restore_entry_state(account_id: &str, tool: Tool, prev: &str, new_entry: bool) {
    let db = k2_core::db::shared();
    let conn = db.lock();
    if new_entry {
        let _ = wallet::discard_unfinished(&conn, account_id);
        return;
    }
    let st = if slots::has_cred(tool, account_id) {
        if prev == state::SIGNING_IN { state::SIGNED_IN.to_string() } else { prev.to_string() }
    } else {
        state::NOT_SET_UP.to_string()
    };
    let _ = wallet_core::update_meta(&conn, account_id, &wallet_core::MetaUpdate { state: Some(st), ..Default::default() });
}

fn active_is(tool: Tool, id: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    wallet_core::active_id(&conn, tool).ok().flatten().as_deref() == Some(id)
}

/// The server default, or the subscription in the live store behind an
/// API-token default: the CLI owns its refresh and the shared probe its
/// usage row, so the idle-slot probe leaves it alone (LT-A16).
fn live_or_default(tool: Tool, id: &str) -> bool {
    let db = k2_core::db::shared();
    let conn = db.lock();
    wallet_core::active_id(&conn, tool).ok().flatten().as_deref() == Some(id)
        || wallet_core::live_owner(&conn, tool).ok().flatten().as_deref() == Some(id)
}

/// How long a finished sign-in waits for the person to answer a macOS
/// keychain dialog about the new login before it gives up.
pub const KEYCHAIN_DIALOG_PATIENCE: Duration = Duration::from_secs(300);

/// [`wallet::finalize_read`] for a sign-in watcher: while macOS holds the
/// read on a dialog, the sign-in says so (its `error` carries the hint,
/// state stays `verifying`) and asks again, with no lock held, until the
/// person answers, cancels, or [`KEYCHAIN_DIALOG_PATIENCE`] runs out.
fn finalize_read_waiting(login_id: &str, tool: Tool, account_id: &str) -> Result<wallet::SignInRead, WalletError> {
    let started = Instant::now();
    let mut told = false;
    loop {
        match wallet::finalize_read(tool, account_id) {
            Err(WalletError::KeychainPrompt(hint)) => {
                let cancelled = lock_logins().get(login_id).is_none_or(|l| l.cancel);
                if cancelled || started.elapsed() > KEYCHAIN_DIALOG_PATIENCE {
                    return Err(WalletError::KeychainPrompt(hint));
                }
                if !told {
                    if let Some(l) = lock_logins().get_mut(login_id) {
                        l.state = "verifying".into();
                        l.error = Some(hint.clone());
                    }
                    emit(Some(tool));
                    told = true;
                }
                std::thread::sleep(Duration::from_secs(1));
            }
            other => return other,
        }
    }
}

fn watch(id: String, mut events: tokio::sync::broadcast::Receiver<AlacEvent>) {
    loop {
        std::thread::sleep(Duration::from_millis(400));
        let snap = {
            let map = lock_logins();
            match map.get(&id) {
                None => return,
                Some(l) => (
                    l.pty.clone(),
                    l.dir.clone(),
                    l.started.elapsed(),
                    l.cancel,
                    l.method,
                    l.ticket.clone(),
                    l.tool,
                    l.account_id.clone(),
                    l.new_entry,
                    l.prev_state.clone(),
                    l.mode,
                ),
            }
        };
        let (pty, dir, elapsed, cancel_req, method, ticket, tool, account_id, new_entry, prev_state, mode) = snap;
        let Some(pty) = pty else { return };

        // Screen + detection. Every source is read each tick: OSC 8
        // link targets and scrollback from the terminal (logical lines,
        // soft and hard wraps joined), and the BROWSER-shim file (the
        // tool's own "open this URL" call). `pick_url` chooses the
        // sign-in link by vendor rules, never "the first https link".
        let rows = pty.scan_rows(LOGIN_HISTORY);
        let shim = std::fs::read_to_string(dir.join("urls")).unwrap_or_default();
        let scan = scan_login(&rows, LOGIN_COLS as usize, &shim);
        let picked = pick_url(tool, mode, &scan.candidates);
        let code = find_device_code(&scan.all_text);
        let paste = wants_pasted_code(&scan.screen_text);
        let screen = scan.screen;
        if let Some((_, t)) = update(&id, |l| {
            l.screen = screen;
            l.url = next_url_from(l.url.as_deref(), picked);
            if code.is_some() {
                l.code = code.clone();
            }
            if !is_done(&l.state) {
                l.state = if paste {
                    "waiting_for_code".into()
                } else if l.url.is_some() || l.code.is_some() {
                    "waiting_for_browser".into()
                } else {
                    "signing_in".into()
                };
            }
        }) {
            emit(Some(t));
        }

        // Live-swap: the live store changed → capture + restore.
        if let Some(t) = &ticket {
            if let Ok(Some(bytes)) = wallet::live_swap_poll(t) {
                let res = with_tool_db(tool, LOGIN_TOOL_WAIT, "saving a new sign-in", |conn| wallet::live_swap_complete(conn, t, &bytes, None));
                drop(bytes);
                match res {
                    Ok(_) => {
                        let offer = !active_is(tool, &account_id);
                        finish(&id, "signed_in", None, offer);
                    }
                    Err(e) => {
                        let _ = with_tool_db(tool, LOGIN_TOOL_WAIT, "putting the previous login back after a sign-in", |conn| wallet::live_swap_abort(conn, t));
                        finish(&id, "failed", Some(e.to_string()), false);
                    }
                }
                return;
            }
        }

        let mut exited = !pty.is_child_alive();
        loop {
            match events.try_recv() {
                Ok(AlacEvent::ChildExit(_)) => {
                    exited = true;
                    pty.mark_child_exited();
                }
                Ok(_) => continue,
                Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                Err(_) => break,
            }
        }

        let give_up = if cancel_req {
            Some(("cancelled", None))
        } else if elapsed > LOGIN_TIMEOUT {
            Some(("timed_out", Some("sign-in took longer than 15 minutes".to_string())))
        } else {
            None
        };
        if let Some((st, err)) = give_up {
            pty.kill();
            if let Some(t) = &ticket {
                let _ = with_tool_db(tool, LOGIN_TOOL_WAIT, "putting the previous login back after a sign-in", |conn| wallet::live_swap_abort(conn, t));
            } else {
                restore_entry_state(&account_id, tool, &prev_state, new_entry);
            }
            finish(&id, st, err, false);
            return;
        }

        if exited {
            // Let the last output land, then decide.
            std::thread::sleep(Duration::from_millis(300));
            update(&id, |l| {
                if !is_done(&l.state) {
                    l.state = "verifying".into();
                }
            });
            match (&ticket, method) {
                (Some(t), _) => {
                    // The CLI exited without changing the live store.
                    let res = wallet::live_swap_poll(t);
                    match res {
                        Ok(Some(bytes)) => {
                            let r = with_tool_db(tool, LOGIN_TOOL_WAIT, "saving a new sign-in", |conn| wallet::live_swap_complete(conn, t, &bytes, None));
                            match r {
                                Ok(_) => {
                                    let offer = !active_is(tool, &account_id);
                                    finish(&id, "signed_in", None, offer);
                                }
                                Err(e) => finish(&id, "failed", Some(e.to_string()), false),
                            }
                        }
                        _ => {
                            let _ = with_tool_db(tool, LOGIN_TOOL_WAIT, "putting the previous login back after a sign-in", |conn| wallet::live_swap_abort(conn, t));
                            finish(&id, "failed", Some("the sign-in did not finish".into()), false);
                        }
                    }
                }
                (None, _) => {
                    // Read what the sign-in wrote with no lock and no
                    // database held, then save it under the locks.
                    let res = finalize_read_waiting(&id, tool, &account_id).and_then(|read| {
                        with_tool_db(tool, LOGIN_TOOL_WAIT, "saving a new sign-in", |conn| {
                            wallet::finalize_login_with(conn, &account_id, None, read)
                        })
                    });
                    match res {
                        Ok(saved) => {
                            // `saved` may be the account's existing token
                            // (one row per account): offer that one.
                            let offer = !active_is(tool, &saved.id);
                            finish(&id, "signed_in", None, offer);
                        }
                        Err(WalletError::Moved(hint, adopted)) => {
                            // Signed in as another account (LT-A11): saved
                            // as that account's token; this one keeps its
                            // own state and says so.
                            notice_adopted(&adopted);
                            finish(&id, "failed", Some(hint), false);
                        }
                        Err(e) => {
                            restore_entry_state(&account_id, tool, &prev_state, new_entry);
                            finish(&id, "failed", Some(e.to_string()), false);
                        }
                    }
                }
            }
            return;
        }
    }
}

// ── Spawn doors: pins, API keys, recorded homes ─────────────────────

/// Sessions running on a pinned subscription slot: account id → child
/// pids. A slot with a live pid is CLI-owned; keep-warm skips it.
fn in_use_map() -> &'static Mutex<HashMap<String, Vec<i32>>> {
    static M: OnceLock<Mutex<HashMap<String, Vec<i32>>>> = OnceLock::new();
    M.get_or_init(|| Mutex::new(HashMap::new()))
}

fn pid_alive(pid: i32) -> bool {
    #[cfg(unix)]
    {
        pid > 0 && unsafe { libc::kill(pid as libc::pid_t, 0) } == 0
    }
    #[cfg(windows)]
    {
        u32::try_from(pid).is_ok_and(|p| p > 0 && k2_core::win_proc::pid_alive(p))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

/// Is a pinned slot in use by a running session?
pub fn slot_in_use(account_id: &str) -> bool {
    let mut m = in_use_map().lock().unwrap_or_else(|p| p.into_inner());
    match m.get_mut(account_id) {
        Some(pids) => {
            pids.retain(|p| pid_alive(*p));
            !pids.is_empty()
        }
        None => false,
    }
}

/// Holds the slot lock across a pinned spawn; [`SpawnGuard::spawned`]
/// marks the slot in use by the child.
pub struct SpawnGuard {
    pub login: k2_core::llm_accounts::pins::SpawnLogin,
    _slot: Option<store::SlotLock>,
    /// A person's wallet item running their personal agent (workspace id):
    /// the wallet sweep stops it when the person may no longer use it there.
    person_project: Option<String>,
}

impl SpawnGuard {
    /// k2-ptyd S3 (P80): what a restarted daemon needs to mark this
    /// session's slot in use again when it adopts the session — the
    /// pinned slot id and, for a person's wallet item, (item, workspace).
    /// Ids only, never a token.
    pub fn ptyd_meta(&self) -> serde_json::Value {
        let slot = self.login.pinned_slot().map(|(_, id)| id.to_string());
        let person = match (&self.person_project, &self.login.account_id) {
            (Some(project), Some(id)) => json!({"item": id, "project": project}),
            _ => Value::Null,
        };
        json!({"slot": slot, "person": person})
    }

    pub fn spawned(self, pid: Option<i32>) {
        if let (Some((_, id)), Some(pid)) = (self.login.pinned_slot(), pid) {
            in_use_map()
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .entry(id.to_string())
                .or_default()
                .push(pid);
        }
        if let (Some(project), Some(id), Some(pid)) = (&self.person_project, &self.login.account_id, pid) {
            crate::person_wallet_runtime::note_spawn(id, project, pid);
        }
    }
}

/// k2-ptyd S3 (PRD §7.9, P80): an adopted session's agent still runs on
/// its pinned slot, but `in_use_map` is memory-only and died with the old
/// daemon. B1 re-marks it (before the keep-warm loop's first pass, which
/// waits two minutes after boot) so keep-warm never refreshes a slot under
/// a running CLI. `llm` is [`SpawnGuard::ptyd_meta`] as stored in the
/// session's meta.
pub fn reseed_after_adoption(llm: &Value, pid: i32) {
    if let Some(id) = llm.get("slot").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        let mut m = in_use_map().lock().unwrap_or_else(|p| p.into_inner());
        let pids = m.entry(id.to_string()).or_default();
        if !pids.contains(&pid) {
            pids.push(pid);
        }
    }
    let person = llm.get("person");
    if let (Some(item), Some(project)) = (
        person.and_then(|p| p.get("item")).and_then(Value::as_str),
        person.and_then(|p| p.get("project")).and_then(Value::as_str),
    ) {
        crate::person_wallet_runtime::note_spawn(item, project, pid);
    }
}

pub(crate) fn is_resume_argv(tool: Tool, args: &[String]) -> bool {
    match tool {
        Tool::Codex => args.iter().any(|a| a == "resume"),
        Tool::Claude => args.iter().any(|a| a == "--resume" || a == "-r" || a == "--continue" || a == "-c"),
        _ => args.iter().any(|a| a == "--resume" || a == "-r" || a == "--continue"),
    }
}

/// Decide and apply the login for an agent spawn (both spawn doors call
/// this right before `DaemonPtySession::spawn`): resume → its chat's pin
/// (history copied into that login's home first), else the recorded
/// login; fresh → chat pin > workspace pin > pool. Adds the env (a
/// pinned slot's home variable, or an API key) to `env`, prepares a
/// pinned slot's home, records the decision, and returns a guard that
/// holds the slot lock until the child is up. `None` for non-agent
/// programs and for plain pool spawns with nothing to inject.
pub fn apply_spawn_login(
    program: Option<&str>,
    args: &[String],
    env: &mut HashMap<String, String>,
    session_key: &str,
    project_id: Option<&str>,
    cwd: Option<&Path>,
) -> Result<Option<SpawnGuard>, WalletError> {
    let Some(tool) = program.and_then(Tool::from_command) else {
        return Ok(None);
    };
    let conversation = k2_core::workspace::provider_resume::session_id_from_spawn_argv(program.unwrap_or(""), args);
    let mut resume = is_resume_argv(tool, args);
    // A person's own agent runs on their wallet item first (0.46.3):
    // chat pin > person pin > workspace pin > server default.
    let mut carry_from: Option<PathBuf> = None;
    match crate::person_wallet_runtime::spawn_step(tool, session_key, project_id, conversation.as_deref(), resume, cwd)? {
        crate::person_wallet_runtime::Step::Existing => {}
        crate::person_wallet_runtime::Step::Ready { login, slot } => {
            for (k, v) in &login.env {
                env.insert(k.clone(), v.clone());
            }
            return Ok(Some(SpawnGuard { login, _slot: slot, person_project: project_id.map(str::to_string) }));
        }
        crate::person_wallet_runtime::Step::Fallback { carry_from: from } => {
            // The company plan: the existing FRESH rules; a resumed
            // conversation brings its history from the person's slot.
            if resume {
                resume = false;
                carry_from = from;
            }
        }
    }
    let mut login = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // A chat pick made on this key follows the conversation the argv
        // names (pre-minted or resumed), so the chat reopened under
        // another key finds it.
        if let Some(cid) = conversation.as_deref() {
            k2_core::llm_accounts::pins::mirror_to_conversation(&conn, tool, session_key, cid)?;
        }
        let mut login = k2_core::llm_accounts::pins::decide_spawn(
            &conn,
            tool,
            session_key,
            project_id,
            conversation.as_deref(),
            resume,
        )?;
        if let (Some(from), Some(cid)) = (carry_from.take(), conversation.as_deref().filter(|c| k2_core::llm_accounts::pins::valid_conversation_id(c))) {
            let to = login.home.clone().unwrap_or_else(|| store::live_home(tool).0);
            if from != to {
                login.carry = Some(k2_core::llm_accounts::pins::Carry { conversation_id: cid.to_string(), from, to });
            }
        }
        // A fresh spawn, or a resume moved to its chat's token: record
        // where the conversation now runs.
        if !resume || login.source == k2_core::llm_accounts::pins::Source::SessionPin || login.carry.is_some() {
            k2_core::llm_accounts::pins::record_spawn(&conn, &login, session_key, conversation.as_deref())?;
        }
        login
    };
    // The session index finds a conversation in any account's folder; the
    // record can be missing or out of date, so a resume that would start
    // in a home without the history brings it along (outside the DB lock).
    if resume && login.carry.is_none() {
        if let Some(cid) = conversation.as_deref().filter(|c| k2_core::llm_accounts::pins::valid_conversation_id(c)) {
            let to = login.home.clone().unwrap_or_else(|| store::live_home(tool).0);
            if let Some(from) = k2_core::session_homes::conversation_home_elsewhere_from(tool, cid, &to, cwd) {
                login.carry = Some(k2_core::llm_accounts::pins::Carry { conversation_id: cid.to_string(), from, to });
            }
        }
    }
    let slot_lock = match login.pinned_slot() {
        Some((t, id)) => {
            let l = store::lock_slot(t, id, Duration::from_secs(30))?;
            // Vault storage: a login with no whole credential in its slot
            // gets the vault's copy written there for the CLI (0600).
            if slots::ensure_plaintext(t, id)? {
                k2_core::log_debug!("[llm-accounts] {}/{id}: unsealed into its slot for a session", t.as_str());
            }
            k2_core::llm_accounts::pins::prepare_slot_home(t, id, cwd)?;
            Some(l)
        }
        None => None,
    };
    if let Some(c) = &login.carry {
        k2_core::llm_accounts::pins::carry_conversation(tool, &c.from, &c.to, &c.conversation_id)
            .map_err(|e| WalletError::Io(format!("couldn't bring this chat's history to its token: {e}")))?;
    }
    for (k, v) in &login.env {
        env.insert(k.clone(), v.clone());
    }
    if login.account_id.is_none() && login.env.is_empty() {
        return Ok(None);
    }
    Ok(Some(SpawnGuard { login, _slot: slot_lock, person_project: None }))
}

// ── Refresh of idle slots ───────────────────────────────────────────

/// HTTP for the Claude refresh grant. Errors carry the status and the
/// OAuth error code only (never the body, which could echo a token).
fn post_json(url: &str, body: &Value) -> Result<Value, String> {
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(20))
        .redirect(k2_core::control_hosts::same_host_redirects())
        .build()
        .map_err(|e| format!("http client: {e}"))?;
    let resp = client
        .post(url)
        .header("Content-Type", "application/json")
        .body(serde_json::to_vec(body).map_err(|e| e.to_string())?)
        .send()
        .map_err(|_| "refresh request failed".to_string())?;
    let status = resp.status();
    let text = resp.text().unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if !status.is_success() {
        let code = v["error"]
            .as_str()
            .map(str::to_string)
            .or_else(|| v["error"]["type"].as_str().map(str::to_string))
            .unwrap_or_default();
        let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(60).collect();
        return Err(format!("{} {}", status.as_u16(), code));
    }
    Ok(v)
}

/// Run the tool's own CLI in an idle Grok slot so it refreshes its
/// token itself (`grok models`, no model tokens spent).
fn grok_warm(slot: &Path) -> Result<(), String> {
    let search = k2_core::terminal::login_path::augmented_path(&k2_core::terminal::login_path::process_path());
    let guard = k2_core::terminal::agent_spawn_guard::GuardEnv::from_process();
    let program = k2_core::terminal::agent_spawn_guard::resolve_program("grok", &search, &guard)?;
    let mut child = k2_core::bg_proc::command(program)
        .arg("models")
        .env("GROK_HOME", slot)
        .env("PATH", &search)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        match child.try_wait() {
            Ok(Some(st)) if st.success() => return Ok(()),
            Ok(Some(st)) => return Err(format!("401 grok models exited {:?}", st.code())),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(200)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("grok models timed out".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
}

/// May the daemon call a vendor about a login (identity, usage after a
/// switch)? Never under air-gap, never when usage probes are denied, and
/// never from tests (agent shim dir or a temp HOME: fake tokens never
/// leave the machine).
pub fn vendor_calls_allowed() -> bool {
    if k2_core::airgap::enabled() {
        return false;
    }
    if std::env::var_os("K2_SUBSCRIPTION_PROBE").as_deref() == Some(std::ffi::OsStr::new("deny")) {
        return false;
    }
    let g = k2_core::terminal::agent_spawn_guard::GuardEnv::from_process();
    !g.home_is_temp() && g.shim_dirs.is_none()
}

/// Claude's own account check (Claude Code 2.1.300 `hYe`): the profile
/// of the account an OAuth access token belongs to.
const CLAUDE_PROFILE_URL: &str = "https://api.anthropic.com/api/oauth/profile";
/// The whole profile check, connect included.
const PROFILE_CHECK_TIMEOUT: Duration = Duration::from_secs(5);

/// Which account a Claude credential belongs to, asked of Anthropic with
/// the credential's own access token. The token never leaves this
/// function except as the bearer header; errors are logged by status
/// only. `None` when it can't tell (expired token, offline, 4xx).
fn claude_identify(cred: &[u8]) -> Option<k2_core::llm_accounts::identity::AccountIdentity> {
    let v: Value = serde_json::from_slice(cred).ok()?;
    let o = &v["claudeAiOauth"];
    let token = o["accessToken"].as_str().filter(|s| !s.is_empty())?;
    if let Some(exp) = o["expiresAt"].as_i64() {
        let exp_s = if exp > 1_000_000_000_000 { exp / 1000 } else { exp };
        if exp_s <= chrono::Utc::now().timestamp() + 30 {
            return None;
        }
    }
    // Through the daemon's egress gate (air-gap refuses before any DNS
    // lookup; resolve once, vet, pin). Phase 1 of a switch runs this with
    // no database lock held; a slow or failed answer means "can't tell",
    // and the switch falls back to ~/.claude.json.
    let url = url::Url::parse(CLAUDE_PROFILE_URL).ok()?;
    let dest = match crate::egress::Destination::vet(&url, false) {
        Ok(d) => d,
        Err(e) => {
            k2_core::log_debug!("[llm-accounts] claude profile check: {}", e.code);
            return None;
        }
    };
    let client = match crate::egress::client(crate::egress::Purpose::LlmAccountCheck, &dest, PROFILE_CHECK_TIMEOUT) {
        Ok(c) => c,
        Err(e) => {
            k2_core::log_debug!("[llm-accounts] claude profile check: {}", e.code);
            return None;
        }
    };
    let resp = client
        .get(url)
        .bearer_auth(token)
        .header("anthropic-beta", "oauth-2025-04-20")
        .header("Accept", "application/json")
        .header("Accept-Encoding", "identity")
        .send();
    let resp = match resp {
        Ok(r) => r,
        Err(_) => {
            k2_core::log_debug!("[llm-accounts] claude profile check: request failed");
            return None;
        }
    };
    if !resp.status().is_success() {
        k2_core::log_debug!("[llm-accounts] claude profile check: status {}", resp.status().as_u16());
        return None;
    }
    let body: Value = serde_json::from_str(&resp.text().ok()?).ok()?;
    k2_core::llm_accounts::identity::AccountIdentity::from_claude_profile_response(&body)
}

/// The daemon's refresher for idle wallet slots.
pub struct DaemonRefresher;

impl wallet::Refresher for DaemonRefresher {
    fn identify(&self, tool: Tool, cred: &[u8]) -> Option<k2_core::llm_accounts::identity::AccountIdentity> {
        if tool != Tool::Claude || !vendor_calls_allowed() {
            return None;
        }
        claude_identify(cred)
    }

    fn refresh(&self, tool: Tool, id: &str) -> Result<(), String> {
        if k2_core::airgap::enabled() {
            return Err(k2_core::airgap::TEACHING.to_string());
        }
        match tool {
            Tool::Claude => wallet::claude_refresh_slot(id, &post_json),
            Tool::Codex => crate::subscription_usage::codex_refresh_slot(&store::slot_dir(tool, id)),
            Tool::Grok => grok_warm(&store::slot_dir(tool, id)),
            Tool::Gemini => Err("Gemini tokens are API tokens; nothing to refresh".into()),
        }
    }
}

// ── Usage of idle slots ─────────────────────────────────────────────

/// Is a Claude slot's access token (as the slot holds it now) expired or
/// within a minute of it? Read again under the slot lock, so a refresher
/// queued behind another doesn't refresh (and rotate) the same login twice.
fn claude_slot_expired(id: &str) -> bool {
    slots::slot_meta(Tool::Claude, id).expires_at.is_some_and(|x| x <= chrono::Utc::now().timestamp() + 60)
}

/// Probe usage for one idle login and store the snapshot. Never runs for
/// the active login (its row is the shared cache) and never under
/// air-gap. Never holds the tool lock or the database across a vendor
/// call (the 0.46.10 freeze: this held the Claude tool lock across its
/// refresh and usage GET, then asked for the database while holding it,
/// while a switch held the database and waited for that lock):
/// - Claude: an expired idle slot is refreshed under its slot lock only
///   (the write takes the tool lock briefly); the usage GET only reads,
///   with the access token, and holds no lock;
/// - Codex / Grok: their CLI runs in the slot and may renew its own token
///   there, so the check holds the slot lock (a switch to that token
///   answers `busy` meanwhile; nothing else waits);
/// - the reading is stored under the database briefly, and dropped when
///   the token went live meanwhile.
pub fn probe_idle_usage(entry: &Entry) -> Result<(), String> {
    probe_idle_usage_with(entry, &|t| crate::subscription_usage::claude_usage_get(t))
}

/// [`probe_idle_usage`] with a given Claude usage GET (tests pass a fake).
pub(crate) fn probe_idle_usage_with(entry: &Entry, claude_get: &dyn Fn(&str) -> Result<String, String>) -> Result<(), String> {
    if k2_core::airgap::enabled() {
        return Ok(());
    }
    let tool = entry.tool().ok_or("unknown tool")?;
    if live_or_default(tool, &entry.id) || !slots::has_cred(tool, &entry.id) {
        return Ok(());
    }
    let t0 = Instant::now();
    k2_core::log_debug!("[llm-accounts] usage {}/{}: start", tool.as_str(), entry.id);
    let slot = store::slot_dir(tool, &entry.id);
    // Codex / Grok: the slot lock for the whole check (see above).
    let slot_lock = if tool == Tool::Claude {
        None
    } else {
        match store::lock_slot(tool, &entry.id, Duration::from_secs(5)) {
            Ok(l) => Some(l),
            Err(e) => {
                k2_core::log_debug!("[llm-accounts] usage {}/{}: end (skipped: {})", tool.as_str(), entry.id, e.code());
                return Ok(());
            }
        }
    };
    if slot_lock.is_some() && live_or_default(tool, &entry.id) {
        return Ok(());
    }
    // Codex / Grok renew their token in the slot while they read usage:
    // never run them on a copy of the live login (by account).
    if slot_lock.is_some() && k2_core::llm_accounts::identity::is_live_login(tool, &entry.id) {
        k2_core::log_debug!("[llm-accounts] usage {}/{}: end (skipped: the live login; its CLIs refresh it)", tool.as_str(), entry.id);
        return Ok(());
    }
    let claude_token = if tool == Tool::Claude {
        let meta = slots::slot_meta(tool, &entry.id);
        let expired = meta.expires_at.map(|x| x <= chrono::Utc::now().timestamp() + 60).unwrap_or(false);
        // Never refresh a slot a running CLI owns, or the live login (by
        // account, LT-A10): either refresh would send a refresh token a CLI
        // owns or already rotated away (LT-A16). Nor a token marked "sign in
        // again": its refresh token was refused twice. The reading then
        // uses the token as it is (a 401 there marks the reading, never the
        // token).
        let may_refresh = || !slot_in_use(&entry.id) && !k2_core::llm_accounts::identity::is_live_login(tool, &entry.id);
        if expired && meta.has_refresh && entry.state != state::NEEDS_LOGIN && may_refresh() {
            match store::lock_slot(tool, &entry.id, Duration::from_secs(5)) {
                // Again under the slot lock: a switch may have made it live.
                Ok(_slot) if !live_or_default(tool, &entry.id) && may_refresh() => {
                    // Single flight: a refresher that held the lock before
                    // this one may have refreshed it already.
                    if claude_slot_expired(&entry.id) {
                        if let Err(err) = wallet::claude_refresh_slot(&entry.id, &post_json) {
                            let err = if wallet_core::looks_like_secret(&err) { "refresh failed".to_string() } else { err };
                            k2_core::log_debug!("[llm-accounts] usage claude/{}: not refreshed ({err})", entry.id);
                        }
                    }
                }
                Ok(_) => return Ok(()),
                Err(e) => k2_core::log_debug!("[llm-accounts] usage claude/{}: refresh skipped ({})", entry.id, e.code()),
            }
        }
        let meta = slots::slot_meta(tool, &entry.id);
        slots::claude_access_token(&entry.id).map(|t| (t, meta.expires_at.map(|s| s * 1000), meta.plan.unwrap_or_default()))
    } else {
        None
    };
    // The slot's own last reading (never another token's): a failed
    // check keeps it with its old time.
    let prev: Option<crate::subscription_usage::HarnessUsage> = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        wallet_core::get(&conn, &entry.id)
            .ok()
            .flatten()
            .and_then(|e| e.usage_json)
            .and_then(|s| serde_json::from_str(&s).ok())
    };
    let measured = chrono::Utc::now();
    let mut row = crate::subscription_usage::probe_wallet_slot_with(tool.as_str(), &slot, claude_token, prev.as_ref(), claude_get);
    drop(slot_lock);
    row.source = "probe".into();
    if crate::usage_store::single_record_on() {
        crate::subscription_usage::note_outcome(&format!("acct:{}", entry.id), &row, chrono::Utc::now());
        crate::subscription_usage::record_on_wallet(&entry.id, &row, measured);
        return Ok(());
    }
    crate::subscription_usage::note_outcome(&format!("acct:{}", entry.id), &row, chrono::Utc::now());
    let text = serde_json::to_string(&row).map_err(|e| e.to_string())?;
    let ok = row.error.is_none();
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        // A switch may have made it live while the check ran: then the shared
        // probe owns its row.
        if live_or_default(tool, &entry.id) {
            k2_core::log_debug!("[llm-accounts] usage {}/{}: end (went live meanwhile; reading dropped)", tool.as_str(), entry.id);
            return Ok(());
        }
        wallet_core::update_meta(
            &conn,
            &entry.id,
            &wallet_core::MetaUpdate {
                usage_json: Some(text),
                usage_checked_at: if ok { Some(chrono::Utc::now().timestamp()) } else { None },
                ..Default::default()
            },
        )
        .map_err(|e| e.to_string())?;
    }
    k2_core::log_debug!(
        "[llm-accounts] usage {}/{}: end ({}), {} ms, no tool lock held",
        tool.as_str(),
        entry.id,
        if ok { "ok" } else { "check failed" },
        t0.elapsed().as_millis()
    );
    crate::session_events::emit_subscription_usage_changed(Some(tool.as_str()), Some(&entry.id), "probe");
    Ok(())
}

/// One slot check for the single-record refresher: the same vendor path
/// as `probe_idle_usage_with`, measured at the start of this token's own
/// call, with the token decided by the caller. No lock held across the
/// vendor call except the Codex / Grok slot lock for the CLI's own run,
/// as today. `None` = the slot is busy or has no credential.
pub(crate) fn slot_usage_check(entry: &Entry, claude_get: &dyn Fn(&str) -> Result<String, String>) -> Option<crate::subscription_usage::HarnessUsage> {
    let tool = entry.tool()?;
    if !slots::has_cred(tool, &entry.id) {
        return None;
    }
    let slot = store::slot_dir(tool, &entry.id);
    let slot_lock = if tool == Tool::Claude {
        None
    } else {
        match store::lock_slot(tool, &entry.id, Duration::from_secs(5)) {
            Ok(l) => Some(l),
            Err(e) => {
                k2_core::log_debug!("[usage] {}/{}: slot busy ({})", tool.as_str(), entry.id, e.code());
                return None;
            }
        }
    };
    // Codex / Grok renew their token in the slot while they read usage:
    // never on a copy of the live login (by account).
    if slot_lock.is_some() && k2_core::llm_accounts::identity::is_live_login(tool, &entry.id) {
        k2_core::log_debug!("[usage] {}/{}: skipped (the live login; its CLIs refresh it)", tool.as_str(), entry.id);
        return None;
    }
    let claude_token = if tool == Tool::Claude {
        let meta = slots::slot_meta(tool, &entry.id);
        let expired = meta.expires_at.map(|x| x <= chrono::Utc::now().timestamp() + 60).unwrap_or(false);
        // Never refresh a slot a running CLI owns, the live login (by
        // account), or a token marked "sign in again" (LT-A16, LT-A10): the
        // reading uses the token as it is.
        let may_refresh = || !slot_in_use(&entry.id) && !k2_core::llm_accounts::identity::is_live_login(tool, &entry.id);
        if expired && meta.has_refresh && entry.state != state::NEEDS_LOGIN && may_refresh() {
            match store::lock_slot(tool, &entry.id, Duration::from_secs(5)) {
                Ok(_slot) if !live_or_default(tool, &entry.id) && may_refresh() => {
                    // Single flight (see `probe_idle_usage_with`).
                    if claude_slot_expired(&entry.id) {
                        if let Err(err) = wallet::claude_refresh_slot(&entry.id, &post_json) {
                            let err = if wallet_core::looks_like_secret(&err) { "refresh failed".to_string() } else { err };
                            k2_core::log_debug!("[usage] claude/{}: not refreshed ({err})", entry.id);
                        }
                    }
                }
                Ok(_) => {}
                Err(e) => k2_core::log_debug!("[usage] claude/{}: refresh skipped ({})", entry.id, e.code()),
            }
        }
        let meta = slots::slot_meta(tool, &entry.id);
        let plan = crate::usage_store::plan_name("claude", meta.rate_limit_tier.as_deref().unwrap_or(""), meta.plan.as_deref().unwrap_or(""));
        slots::claude_access_token(&entry.id).map(|t| (t, meta.expires_at.map(|s| s * 1000), plan))
    } else {
        None
    };
    let mut row = crate::subscription_usage::probe_wallet_slot_with(tool.as_str(), &slot, claude_token, None, claude_get);
    drop(slot_lock);
    row.source = "probe".into();
    Some(row)
}

/// Adopt a live sign-in with no wallet entry as its own token, off the
/// request and one pass at a time (§4.1, U15). Under the database alone
/// when something is already active, which is most passes; the keychain
/// read runs with no lock held and only the commit takes the locks.
pub fn spawn_adopt_live_logins() {
    if !crate::usage_store::single_record_on() {
        return;
    }
    static RUNNING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if RUNNING.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return;
    }
    let spawned = std::thread::Builder::new().name("usage-adopt".into()).spawn(|| {
        adopt_live_logins();
        RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    });
    if spawned.is_err() {
        RUNNING.store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The body of [`spawn_adopt_live_logins`] (tests call it directly).
pub(crate) fn adopt_live_logins() {
    for tool in Tool::SUBSCRIPTION {
        let has_active = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            matches!(wallet_core::active_id(&conn, tool), Ok(Some(_)))
        };
        if has_active {
            continue;
        }
        let Ok(Some(bytes)) = store::read_live(tool) else { continue };
        if store::validate_cred(tool, &bytes).is_err() {
            continue;
        }
        match with_tool_db(tool, BG_TOOL_WAIT, "saving the CLI's own sign-in", |conn| wallet::import_live_bytes(conn, tool, Some("usage"), bytes)) {
            Ok(Some(e)) => {
                k2_core::log_debug!("[llm-accounts] {}: adopted the live sign-in as {}", tool.as_str(), e.id);
                emit(Some(tool));
            }
            Ok(None) => {}
            Err(e) => k2_core::log_debug!("[llm-accounts] adopt {}: {}", tool.as_str(), e.code()),
        }
    }
}

/// Usage v2 (P9, Q5): probe idle signed-in logins whose reading is older
/// than `max_age`, skipping a login a running session reported on lately
/// (live feed) and one that is backing off after failures / a 429. Runs
/// from the 15-minute subscription loop; never under air-gap.
pub fn probe_idle_stale(max_age: Duration) {
    if k2_core::airgap::enabled() {
        return;
    }
    let now = chrono::Utc::now();
    let entries = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        wallet_core::list(&conn).unwrap_or_default()
    };
    for e in entries {
        let Some(tool) = e.tool() else { continue };
        if e.state != state::SIGNED_IN || e.is_api_key() || !tool.subscription_supported() || live_or_default(tool, &e.id) {
            continue;
        }
        let fresh = e.usage_checked_at.is_some_and(|t| now.timestamp() - t < max_age.as_secs() as i64);
        let reading: Option<crate::subscription_usage::HarnessUsage> =
            e.usage_json.as_deref().and_then(|s| serde_json::from_str(s).ok());
        if fresh || reading.as_ref().is_some_and(|r| crate::subscription_usage::live_fresh(r, now, max_age)) {
            continue;
        }
        if crate::subscription_usage::backing_off(&format!("acct:{}", e.id), now).is_some() {
            continue;
        }
        if let Err(err) = probe_idle_usage(&e) {
            k2_core::log_debug!("[llm-accounts] usage {}: {err}", e.id);
        }
    }
}

// ── Boot + loop ─────────────────────────────────────────────────────

// ── Lock order: the tool lock, then the database ───────────────────
//
// The 0.46.10 freeze: the switch and reconcile took the database, then
// waited up to 20 s for the Claude tool lock, which a usage check held
// across its vendor calls (and which then wanted the database itself).
// Every route stalled. Now the tool lock is taken first, outside the
// database ([`with_tool_db`]), and `store::lock_tool` never waits while
// the database is held. No vendor call runs under either lock.

/// How long a person's request (switch, remove, …) waits for a tool lock
/// before answering `busy` (409, try again in a moment). Outside the
/// database, so nothing else waits meanwhile.
pub const ROUTE_TOOL_WAIT: Duration = Duration::from_secs(3);
/// How long background work (reconcile, boot import) waits for it.
pub const BG_TOOL_WAIT: Duration = Duration::from_secs(5);
/// A sign-in's last step (save the new login, put the old one back)
/// waits longer: giving up would leave the live store swapped.
pub const LOGIN_TOOL_WAIT: Duration = Duration::from_secs(20);

/// The daemon's shared database for the wallet's multi-phase tasks: held
/// only for each step's closure.
pub struct SharedDb;

impl wallet::DbAccess for SharedDb {
    fn run(&self, f: &mut dyn FnMut(&rusqlite::Connection)) {
        let db = k2_core::db::shared();
        let conn = db.lock();
        f(&conn)
    }
}

/// `tool`'s lock (waited for up to `wait`, outside the database), then
/// the database for `f`. The wallet code `f` calls takes the tool lock
/// again for free (re-entrant). A hold over 2 s logs a warning. `what`
/// names the task for anyone told `busy` meanwhile ("saving a new
/// sign-in"). No keychain read, child wait or vendor call belongs in `f`:
/// read first, then call this for the write.
pub fn with_tool_db<T>(
    tool: Tool,
    wait: Duration,
    what: &str,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, WalletError>,
) -> Result<T, WalletError> {
    let _tool_lock = store::lock_tool_as(tool, wait, what)?;
    let db = k2_core::db::shared();
    let conn = db.lock();
    f(&conn)
}

/// Settle who is live for `tool` now (LT-A5): the vendor is asked with no
/// lock held, then the wallet commits under its locks. A sign-in made
/// outside K2 becomes its own token (notice + audit). `mirror`: copy a
/// matching live sign-in into its token's slot (LT-A14).
pub fn reconcile_tool(tool: Tool, mirror: bool) -> Vec<wallet::Adopted> {
    reconcile_tool_with(tool, mirror, Some(&DaemonRefresher))
}

/// Read the live sign-in (no lock held) and ask the vendor about it. A
/// read macOS holds on a dialog ends here, before any lock is taken; any
/// other read failure leaves the answer empty, as before.
fn live_answer(tool: Tool, vendor: Option<&dyn wallet::Refresher>) -> Result<Option<wallet::LiveAnswer>, WalletError> {
    match store::read_live(tool) {
        Ok(Some(live)) => Ok(wallet::LiveAnswer::ask_about(tool, &live, vendor)),
        Ok(None) => Ok(None),
        Err(e @ WalletError::KeychainPrompt(_)) => Err(e),
        Err(_) => Ok(None),
    }
}

/// [`reconcile_tool`] that says why it didn't run (`busy`: another task
/// holds the tool's lock longer than `wait`). Its notices go out here.
pub fn try_reconcile_tool(
    tool: Tool,
    mirror: bool,
    vendor: Option<&dyn wallet::Refresher>,
    wait: Duration,
) -> Result<Vec<wallet::Adopted>, WalletError> {
    if !tool.subscription_supported() {
        return Ok(Vec::new());
    }
    let answer = live_answer(tool, vendor)?;
    let a = with_tool_db(tool, wait, "checking who is signed in to the CLI", |conn| wallet::reconcile_live(conn, tool, answer.as_ref(), mirror))?;
    notice_adopted(&a);
    Ok(a)
}

/// [`reconcile_tool`] with a given vendor client (a switch passes its own).
pub fn reconcile_tool_with(tool: Tool, mirror: bool, vendor: Option<&dyn wallet::Refresher>) -> Vec<wallet::Adopted> {
    if !tool.subscription_supported() {
        return Vec::new();
    }
    let answer = match live_answer(tool, vendor) {
        Ok(a) => a,
        Err(e) => {
            k2_core::log_debug!("[llm-accounts] reconcile {}: {}", tool.as_str(), e.code());
            return Vec::new();
        }
    };
    let res = with_tool_db(tool, BG_TOOL_WAIT, "checking who is signed in to the CLI", |conn| wallet::reconcile_live(conn, tool, answer.as_ref(), mirror));
    match res {
        Ok(a) => {
            notice_adopted(&a);
            a
        }
        Err(e) => {
            k2_core::log_debug!("[llm-accounts] reconcile {}: {}", tool.as_str(), e.code());
            Vec::new()
        }
    }
}

/// Name the "checking" tokens of `tool` (LT-A8): refresh, ask, then merge
/// or rename (notice + audit).
pub fn resolve_checking(tool: Tool) {
    if !tool.subscription_supported() || !vendor_calls_allowed() {
        return;
    }
    // Refresh and vendor check under the token's slot lock only; the
    // database and the tool lock only for each write.
    let res = wallet::resolve_unverified_with(&SharedDb, tool, &DaemonRefresher, chrono::Utc::now().timestamp());
    match res {
        Ok(a) => notice_adopted(&a),
        Err(e) => k2_core::log_debug!("[llm-accounts] checking tokens {}: {}", tool.as_str(), e.code()),
    }
}

/// Import each tool's live login as the active "Default" wallet entry
/// when nothing is active yet, record each token's account (LT-A1), then
/// settle who is live (a sign-in made outside K2 while K2 was down).
pub fn boot_import() {
    wallet::set_in_use_probe(slot_in_use);
    {
        let db = k2_core::db::shared();
        let conn = db.lock();
        match k2_core::llm_accounts::identity::backfill_records(&conn) {
            Ok(0) => {}
            Ok(n) => k2_core::log_debug!("[llm-accounts] recorded the account of {n} token(s)"),
            Err(e) => k2_core::log_debug!("[llm-accounts] account records: {}", e.code()),
        }
    }
    for tool in Tool::ALL {
        // The live store is read with no lock and no database held (a
        // keychain read can wait on a macOS dialog), then saved under them.
        let has_active = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            matches!(wallet_core::active_id(&conn, tool), Ok(Some(_)))
        };
        if has_active {
            continue;
        }
        let r = match store::read_live(tool) {
            Ok(Some(bytes)) => with_tool_db(tool, BG_TOOL_WAIT, "saving the CLI's own sign-in at start", |conn| {
                wallet::import_live_bytes(conn, tool, Some("boot"), bytes)
            }),
            Ok(None) => Ok(None),
            Err(e) => Err(e),
        };
        match r {
            Ok(Some(_)) => emit(Some(tool)),
            Ok(None) => {}
            Err(e) => k2_core::log_debug!("[llm-accounts] import {}: {}", tool.as_str(), e),
        }
    }
    for tool in Tool::SUBSCRIPTION {
        if !reconcile_tool(tool, false).is_empty() {
            emit(Some(tool));
        }
    }
    note_due_warnings(chrono::Utc::now().timestamp());
    // Claude items an earlier K2 (0.45.1/0.45.2) left unreadable by
    // `/usr/bin/security`: say so once at boot, with the fix. Settings →
    // LLMs and `k2 llm tokens list` show the same.
    let repairs = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        wallet_core::keychain_repairs(&conn)
    };
    match repairs {
        Ok(list) => {
            for r in list {
                k2_core::log_debug!(
                    "[llm-accounts] WARN: keychain item \"{}\" ({}) makes macOS ask for your password on every Claude read; fix once in Terminal: {}",
                    r.service,
                    r.holds,
                    r.command
                );
            }
        }
        Err(e) => k2_core::log_debug!("[llm-accounts] keychain check: {e}"),
    }
}

/// One keep-warm pass: refresh due idle slots, then probe their usage.
pub fn keep_warm_tick() -> Vec<wallet::WarmResult> {
    if k2_core::airgap::enabled() {
        return Vec::new();
    }
    // Who is live, each pass: an outside sign-in becomes its own token,
    // and a matching live sign-in is mirrored into its token's slot so
    // switching back after a later outside `/login` needs no sign-in
    // (LT-A5, LT-A14). Then the "checking" tokens are named (LT-A8).
    for tool in Tool::SUBSCRIPTION {
        reconcile_tool(tool, true);
        resolve_checking(tool);
    }
    let res = match keep_warm_pass(&DaemonRefresher) {
        Ok(r) => r,
        Err(e) => {
            k2_core::log_debug!("[llm-accounts] keep-warm: {e}");
            return Vec::new();
        }
    };
    let moved: Vec<wallet::Adopted> = res.iter().filter_map(|r| r.adopted.clone()).collect();
    notice_adopted(&moved);
    note_due_warnings(chrono::Utc::now().timestamp());
    let entries = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        wallet_core::list(&conn).unwrap_or_default()
    };
    for e in keep_warm_usage_entries(&entries) {
        if let Err(err) = probe_idle_usage(e) {
            k2_core::log_debug!("[llm-accounts] usage {}: {err}", e.id);
        }
    }
    // With the switch on, keep-warm only refreshes credentials: the list
    // of entries no longer means usage was probed.
    let single = crate::usage_store::single_record_on();
    if !res.is_empty() || (!single && !entries.is_empty()) {
        emit(None);
    }
    res
}

/// A Claude sign-in warning became due (a step reached, or a sign-in
/// ended) since the last pass: tell the clients, which ask
/// `warnings` and show it to the server's owners. Which warnings each
/// owner put away lives in the database ([`k2_core::llm_accounts::warnings`]),
/// so a restart that tells again shows nothing already put away.
pub(crate) fn note_due_warnings(now: i64) -> bool {
    static SEEN: Mutex<Option<std::collections::HashSet<(String, String, i64)>>> = Mutex::new(None);
    let due = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        k2_core::llm_accounts::warnings::due(&conn, now).unwrap_or_default()
    };
    let keys: std::collections::HashSet<(String, String, i64)> = due.into_iter().map(|w| (w.account_id, w.step, w.epoch)).collect();
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    let fresh = keys.iter().any(|k| !seen.as_ref().is_some_and(|s| s.contains(k)));
    *seen = Some(keys);
    drop(seen);
    if fresh {
        k2_core::log_debug!("[llm-accounts] a Claude sign-in warning is due; telling the clients");
        crate::session_events::emit_llm_accounts_changed(Some("claude"));
    }
    fresh
}

/// The idle tokens keep-warm also probes for usage. None with the switch on
/// (§4.4: the tick owns usage, keep-warm only refreshes credentials).
#[cfg(test)]
pub(crate) fn keep_warm_usage_entries_for_tests(entries: &[Entry]) -> Vec<&Entry> {
    keep_warm_usage_entries(entries)
}

fn keep_warm_usage_entries(entries: &[Entry]) -> Vec<&Entry> {
    if crate::usage_store::single_record_on() {
        return Vec::new();
    }
    entries.iter().filter(|e| e.state == state::SIGNED_IN).collect()
}

/// The keep-warm refreshes of one pass (idle slots that are due). Each
/// refresh runs under its slot's lock only; the tool lock and the
/// database are held just to record it.
pub(crate) fn keep_warm_pass(refresher: &dyn wallet::Refresher) -> Result<Vec<wallet::WarmResult>, WalletError> {
    wallet::keep_warm_with(&SharedDb, refresher, chrono::Utc::now().timestamp(), &|id| slot_in_use(id))
}

/// Boot import, then the keep-warm loop (first pass after two minutes,
/// then every 30). Skips everything under air-gap. With vault storage the
/// migration pass runs right after the import, then the seal loop.
pub fn spawn() {
    if std::env::var("K2_LLM_ACCOUNTS_LOOP").map(|v| v == "0").unwrap_or(false) {
        boot_import();
        seal_pass("boot");
        return;
    }
    let _ = std::thread::Builder::new().name("llm-accounts".into()).spawn(|| {
        boot_import();
        seal_pass("boot");
        spawn_seal_loop();
        std::thread::sleep(KEEP_WARM_FIRST);
        loop {
            let _ = keep_warm_tick();
            std::thread::sleep(KEEP_WARM_EVERY);
        }
    });
}

// ── Where saved logins live (prd-llm-logins-in-vault-v1) ───────────

/// The seal pass in vault mode: catches the vault up with slot files a
/// CLI rewrote (pinned sessions refresh on their own) and with removed
/// logins. Nothing is wiped in 0.46.6.
const SEAL_EVERY: Duration = Duration::from_secs(5 * 60);

static LAST_SYNC: Mutex<Option<slots::SyncReport>> = Mutex::new(None);
static LAST_EXPORT: Mutex<Option<slots::ExportReport>> = Mutex::new(None);

/// Boot: install the vault sealer (it answers `vault_not_open` until the
/// vault opens, so a late open is picked up) and mirror the storage
/// setting. Before [`spawn`].
pub fn install_storage() {
    slots::install_sealer(Arc::new(crate::vault::sealer::VaultSealer));
    let s = k2_core::app_settings::load();
    slots::set_setting(Storage::parse(&s.llm_accounts_storage));
    k2_core::log_debug!(
        "[llm-accounts] saved logins: {} ({})",
        slots::storage().as_str(),
        slots::storage_source()
    );
}

/// One seal pass (vault storage only). Lists the logins under the
/// database briefly, then works with no database lock.
pub fn seal_pass(why: &str) -> Option<slots::SyncReport> {
    if slots::storage() != Storage::Vault {
        return None;
    }
    let (entries, removed) = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        (wallet_core::list(&conn).unwrap_or_default(), wallet_core::list_removed(&conn).unwrap_or_default())
    };
    let r = slots::sync_to_vault(&entries, &removed);
    if r.vault_closed || r.sealed > 0 || r.disabled > 0 || r.waiting > 0 || !r.broken.is_empty() {
        k2_core::log_debug!(
            "[llm-accounts] seal pass ({why}): sealed {} disabled {} unchanged {} waiting {} broken {} busy {} vault_closed {}",
            r.sealed,
            r.disabled,
            r.unchanged,
            r.waiting,
            r.broken.len(),
            r.busy,
            r.vault_closed
        );
    }
    *LAST_SYNC.lock().unwrap_or_else(|p| p.into_inner()) = Some(r.clone());
    Some(r)
}

fn spawn_seal_loop() {
    let _ = std::thread::Builder::new().name("llm-accounts-seal".into()).spawn(|| loop {
        std::thread::sleep(SEAL_EVERY);
        let _ = seal_pass("sweep");
    });
}

/// Write back any slot file the vault holds and the slot doesn't (before
/// the store goes back to files).
pub fn export_pass() -> slots::ExportReport {
    let entries = {
        let db = k2_core::db::shared();
        let conn = db.lock();
        wallet_core::list(&conn).unwrap_or_default()
    };
    let r = slots::export_to_files(&entries);
    if r.restored > 0 || !r.failed.is_empty() {
        k2_core::log_debug!(
            "[llm-accounts] back to files: restored {} already {} failed {} busy {}",
            r.restored,
            r.already,
            r.failed.len(),
            r.busy
        );
    }
    *LAST_EXPORT.lock().unwrap_or_else(|p| p.into_inner()) = Some(r.clone());
    r
}

fn storage_audit(user: &str, outcome: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new("llm_accounts.storage", user, outcome.to_string(), "daemon", "-", "cli"));
}

/// The persisted setting changed some other way (a settings reset):
/// mirror it, and run the pass for the store now in effect.
pub fn storage_setting_changed(value: &str, by: &str) {
    let before = slots::storage();
    if before == Storage::Vault && slots::env_override().is_none() && Storage::parse(value).unwrap_or(slots::DEFAULT) == Storage::Files {
        export_pass();
    }
    slots::set_setting(Storage::parse(value));
    let after = slots::storage();
    if before != after {
        storage_audit(by, &format!("{}→{} (settings reset)", before.as_str(), after.as_str()));
        if after == Storage::Vault {
            seal_pass("switch");
        }
        emit(None);
    }
}

/// Flip where saved logins live (Owner or Admin; the route checks).
/// To `vault`: save the setting, then the migration pass (nothing is
/// wiped). To `files`: write back any file only the vault holds first,
/// refuse if one couldn't be, then save. Audited either way.
pub fn set_storage(target: Storage, by: &str, ingress: &str) -> Result<Value, (u16, &'static str, String)> {
    let before = slots::storage();
    let mut export = None;
    if target == Storage::Files {
        let r = export_pass();
        if !r.failed.is_empty() {
            storage_audit(by, &format!("{}→files refused: {} not written back ({ingress})", before.as_str(), r.failed.len()));
            return Err((
                503,
                "vault_unavailable",
                format!(
                    "{} saved login(s) exist only in the {PRODUCT_NAME} vault and it couldn't be read, so {PRODUCT_NAME} kept the vault as the store. Open the vault (Settings → Vault), then try again.",
                    r.failed.len()
                ),
            ));
        }
        export = Some(r);
    }
    k2_core::app_settings::update(json!({ slots::SETTING_KEY: target.as_str() })).map_err(|e| (500, "settings_write_failed", e))?;
    slots::set_setting(Some(target));
    let after = slots::storage();
    storage_audit(by, &format!("{}→{} ({ingress}){}", before.as_str(), target.as_str(), if after != target { "; the env override keeps it" } else { "" }));
    let sync = if after == Storage::Vault { seal_pass("switch") } else { None };
    emit(None);
    let mut v = storage_status(false);
    v["export"] = json!(export);
    v["sync"] = json!(sync);
    Ok(v)
}

/// Where saved logins live now, the vault's state, the last passes, and
/// (with `items`) each login's storage facts. Never a value.
pub fn storage_status(items: bool) -> Value {
    let storage = slots::storage();
    let open = slots::vault_open();
    let recovery = slots::recovery_confirmed();
    let nudge = (storage == Storage::Vault && recovery == Some(false)).then_some(slots::RECOVERY_NUDGE);
    let banner = match (storage, &open) {
        (Storage::Vault, Err(_)) => Some(
            concat!("The ", product_name!(), " vault isn't open, so saved logins that only it holds can't be used. The server default keeps working, and new sign-ins wait to be sealed. Check Settings → Vault."),
        ),
        _ => None,
    };
    let mut v = json!({
        "storage": storage.as_str(),
        "source": slots::storage_source(),
        "setting": slots::setting().map(Storage::as_str),
        "envOverride": slots::env_override().map(Storage::as_str),
        "default": slots::DEFAULT.as_str(),
        "vaultOpen": open.is_ok(),
        "vaultError": open.err().map(|e| e.trim_start_matches("vault: ").to_string()),
        "recoveryConfirmed": recovery,
        "nudge": nudge,
        "banner": banner,
        "wipesPlainCopies": false,
        "lastSync": LAST_SYNC.lock().unwrap_or_else(|p| p.into_inner()).clone(),
        "lastExport": LAST_EXPORT.lock().unwrap_or_else(|p| p.into_inner()).clone(),
    });
    if items {
        let (mut entries, removed) = {
            let db = k2_core::db::shared();
            let conn = db.lock();
            (wallet_core::list(&conn).unwrap_or_default(), wallet_core::list_removed(&conn).unwrap_or_default())
        };
        entries.extend(removed);
        v["items"] = json!(slots::facts(&entries));
    }
    v
}

/// JSON for a login view.
pub fn login_json(v: &LoginView) -> Value {
    serde_json::to_value(v).unwrap_or_else(|_| json!({}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_detection_skips_localhost_and_trims_punctuation() {
        let screen = "Opening browser to sign in…\nIf the browser didn't open, visit: https://claude.com/cai/oauth/authorize?code=true&client_id=abc&state=xyz\nPaste code here if prompted >";
        assert_eq!(
            find_url(screen).as_deref(),
            Some("https://claude.com/cai/oauth/authorize?code=true&client_id=abc&state=xyz")
        );
        assert!(wants_pasted_code(screen));
        assert_eq!(find_url("listening on http://localhost:1455/auth/callback"), None);
        assert_eq!(find_url("go to (https://auth.example.test/device)."), Some("https://auth.example.test/device".into()));
        assert_eq!(find_url("nothing here"), None);
    }

    /// A real-shaped Claude sign-in URL (~460 chars), longer than any
    /// terminal row.
    const CLAUDE_URL: &str = "https://claude.ai/oauth/authorize?code=true&client_id=9d1c250a-e61b-44d9-88ed-5944d1962f5e&response_type=code&redirect_uri=https%3A%2F%2Fplatform.claude.com%2Foauth%2Fcode%2Fcallback&scope=org%3Acreate_api_key+user%3Aprofile+user%3Ainference+user%3Asessions%3Aclaude_code+user%3Amcp_servers+user%3Afile_upload+user%3Aplugins&code_challenge=hhX09VfGxZ4Oe_6zAToJMg0tIdpFMzGge4PW-yYvPLo&code_challenge_method=S256&state=ciSJq3Xk2mV7pL0aB9cD4eF6gH8iJ1kL2mN3oP4qR5s";

    /// The exact byte shape `claude auth login --claudeai` writes
    /// (captured from the real CLI): one line, an OSC 8 hyperlink and
    /// a color around the URL, then the paste prompt on its own line.
    fn claude_login_bytes(url: &str) -> Vec<u8> {
        format!(
            "Opening browser to sign in\u{2026}\r\nIf the browser didn't open, visit: \x1b]8;;{url}\x07\x1b[94m{url}\x1b[39m\x1b]8;;\x07\r\nPaste code here if prompted > "
        )
        .into_bytes()
    }

    fn screen_url(cols: usize, bytes: &[u8]) -> (Option<String>, Vec<VisibleRow>) {
        let rows = k2_core::terminal::daemon_pty::visible_rows_from_bytes(cols, 40, bytes);
        (find_url(&logical_lines(&rows).join("\n")), rows)
    }

    #[test]
    fn wrapped_claude_url_is_found_whole_at_80_120_and_400_columns() {
        assert!(CLAUDE_URL.len() > 400, "fixture must be longer than the login PTY row");
        for cols in [80usize, 120, 400] {
            let (url, rows) = screen_url(cols, &claude_login_bytes(CLAUDE_URL));
            assert!(rows[1].wrapped, "{cols} cols: the URL row must be soft-wrapped: {rows:?}");
            // The bug: the first row alone held only a cut URL.
            let first_row_only = find_url(&rows[1].text).expect("first row has the URL start");
            assert!(first_row_only.len() < CLAUDE_URL.len(), "{cols} cols: fixture must actually wrap");
            assert_eq!(url.as_deref(), Some(CLAUDE_URL), "{cols} cols: whole URL, rows {rows:?}");
            // The paste prompt after the URL is still its own line.
            assert!(wants_pasted_code(&logical_lines(&rows).join("\n")));
        }
    }

    #[test]
    fn url_ending_exactly_at_the_column_edge_is_not_glued_to_the_next_line() {
        let prefix = "visit: ";
        let url = "https://auth.example.test/device/abcdefghijklmnopqrstuvwxyz0123456789";
        let cols = prefix.len() + url.len();
        let bytes = format!("{prefix}{url}\r\nEnterTheCodeBelow ABCD-1234\r\n");
        let (found, rows) = screen_url(cols, bytes.as_bytes());
        assert!(!rows[0].wrapped, "exact-edge row then newline is not a soft wrap: {rows:?}");
        assert_eq!(found.as_deref(), Some(url));
    }

    #[test]
    fn localhost_callback_is_still_skipped_when_wrapped() {
        let local = format!("https://localhost:1455/auth/callback?state={}", "z".repeat(150));
        let bytes = format!("Listening on {local}\r\nwaiting\r\n");
        let (found, rows) = screen_url(80, bytes.as_bytes());
        assert!(rows[0].wrapped, "fixture must wrap: {rows:?}");
        assert_eq!(found, None);
    }

    #[test]
    fn short_device_urls_and_codes_still_found_through_logical_lines() {
        // Codex / Grok device flows: short URL + code, nothing wraps.
        let bytes = b"Open https://auth.openai.com/codex/device\r\nand enter this one-time code: ABCD-12345\r\n";
        let rows = k2_core::terminal::daemon_pty::visible_rows_from_bytes(400, 40, bytes);
        let text = logical_lines(&rows).join("\n");
        assert_eq!(find_url(&text).as_deref(), Some("https://auth.openai.com/codex/device"));
        assert_eq!(find_device_code(&text).as_deref(), Some("ABCD-12345"));
    }

    #[test]
    fn stored_url_only_upgrades_never_shortens() {
        let cut = &CLAUDE_URL[..360];
        // First read was cut: a later whole read upgrades it.
        assert_eq!(next_url(Some(cut), None, Some(CLAUDE_URL.into())).as_deref(), Some(CLAUDE_URL));
        // A later cut read never shortens the whole one.
        assert_eq!(next_url(Some(CLAUDE_URL), None, Some(cut.into())).as_deref(), Some(CLAUDE_URL));
        // Same read again: unchanged.
        assert_eq!(next_url(Some(CLAUDE_URL), None, Some(CLAUDE_URL.into())).as_deref(), Some(CLAUDE_URL));
        // Nothing on screen this tick: keep what we have.
        assert_eq!(next_url(Some(CLAUDE_URL), None, None).as_deref(), Some(CLAUDE_URL));
        assert_eq!(next_url(None, None, None), None);
        // A different URL (the tool re-issued one) replaces it.
        let other = "https://claude.ai/oauth/authorize?code=true&state=new";
        assert_eq!(next_url(Some(CLAUDE_URL), None, Some(other.into())).as_deref(), Some(other));
        // The BROWSER-shim file always wins over the screen.
        let file = "https://auth.example.test/from-file";
        assert_eq!(next_url(Some(CLAUDE_URL), Some(file.into()), Some(CLAUDE_URL.into())).as_deref(), Some(file));
        assert_eq!(next_url(None, Some(file.into()), None).as_deref(), Some(file));
    }

    // ── S1: the sign-in link is never cut (0.46.3) ─────────────────

    /// Claude's automatic sign-in URL: the redirect goes back to the
    /// CLI's localhost listener (what the BROWSER shim receives).
    const CLAUDE_AUTO_URL: &str = "https://claude.ai/oauth/authorize?code=true&client_id=9d1c250a-e61b-44d9-88ed-5944d1962f5e&response_type=code&redirect_uri=http%3A%2F%2Flocalhost%3A54545%2Fcallback&scope=org%3Acreate_api_key+user%3Aprofile+user%3Ainference+user%3Asessions%3Aclaude_code+user%3Amcp_servers+user%3Afile_upload+user%3Aplugins&code_challenge=hhX09VfGxZ4Oe_6zAToJMg0tIdpFMzGge4PW-yYvPLo&code_challenge_method=S256&state=ciSJq3Xk2mV7pL0aB9cD4eF6gH8iJ1kL2mN3oP4qR5s";

    /// Codex's browser login (~700 chars), `redirect_uri` on localhost.
    fn codex_browser_url() -> String {
        format!(
            "https://auth.openai.com/oauth/authorize?response_type=code&client_id=app_EMoamEEZ73f0CkXaXp7hrann&redirect_uri=http%3A%2F%2Flocalhost%3A1455%2Fauth%2Fcallback&scope=openid%20profile%20email%20offline_access%20api.connectors.read%20api.connectors.invoke&code_challenge={}&code_challenge_method=S256&id_token_add_organizations=true&codex_cli_simplified_flow=true&state={}&originator=codex_cli_rs&allowed_workspace_id={}",
            "Qm9zc29uLWNvZGUtY2hhbGxlbmdlLWZpeHR1cmUtMDQ2Mw".repeat(3),
            "c3RhdGUtZml4dHVyZS1mb3ItdGhlLWNvZGV4LWxvZ2lu".repeat(4),
            "ws-".to_string() + &"0123456789abcdef".repeat(6)
        )
    }

    fn scan(cols: usize, bytes: &[u8], shim: &str) -> LoginScan {
        let rows = k2_core::terminal::daemon_pty::scan_rows_from_bytes(cols, LOGIN_ROWS as usize, LOGIN_HISTORY, bytes);
        scan_login(&rows, cols, shim)
    }

    fn picked(tool: Tool, mode: LoginMode, s: &LoginScan) -> UrlCandidate {
        pick_url(tool, mode, &s.candidates).unwrap_or_else(|| panic!("no URL picked from {:?}", s.candidates))
    }

    /// The URL broken by the CLI's own newlines at the column edge (an
    /// Ink/ratatui TUI): no WRAPLINE, no OSC 8.
    fn hard_wrapped(prefix: &str, url: &str, cols: usize, after: &str) -> Vec<u8> {
        let text: Vec<char> = format!("{prefix}{url}").chars().collect();
        let rows: Vec<String> = text.chunks(cols).map(|c| c.iter().collect()).collect();
        format!("{}\r\n{after}", rows.join("\r\n")).into_bytes()
    }

    #[test]
    fn claude_osc8_target_wins_whole_at_80_120_400_and_1000_columns() {
        for cols in [80usize, 120, 400, 1000] {
            let s = scan(cols, &claude_login_bytes(CLAUDE_URL), "");
            assert!(
                s.candidates.iter().any(|c| c.source == UrlSource::Osc8 && c.url == CLAUDE_URL),
                "{cols} cols: OSC 8 target missing: {:?}",
                s.candidates
            );
            let p = picked(Tool::Claude, LoginMode::OtherDevice, &s);
            assert_eq!(p.url, CLAUDE_URL, "{cols} cols");
            assert_eq!(p.source, UrlSource::Osc8, "{cols} cols");
            assert!(wants_pasted_code(&s.screen_text), "{cols} cols: paste prompt");
            // "Show terminal" sends logical lines: the URL is whole on one line.
            assert!(s.screen.iter().any(|l| l.ends_with(CLAUDE_URL)), "{cols} cols: screen {:?}", s.screen);
        }
    }

    #[test]
    fn hard_wrapped_url_is_joined_whole_at_80_and_120_columns() {
        for cols in [80usize, 120] {
            // URL on its own rows, and URL after a prefix on the same row.
            for prefix in ["", "If the browser didn't open, visit: "] {
                let bytes = hard_wrapped(prefix, CLAUDE_URL, cols, "Paste code here if prompted > ");
                let rows = k2_core::terminal::daemon_pty::scan_rows_from_bytes(cols, 40, LOGIN_HISTORY, &bytes);
                assert!(rows.iter().all(|r| !r.wrapped), "{cols}: fixture must be hard-wrapped (no WRAPLINE): {rows:?}");
                // The bug: the old soft-wrap-only join cut it at the first row.
                let visible: Vec<VisibleRow> =
                    rows.iter().map(|r| VisibleRow { text: r.text.clone(), wrapped: r.wrapped }).collect();
                let old = find_url(&logical_lines(&visible).join("\n")).expect("old path finds a cut URL");
                assert!(old.len() < CLAUDE_URL.len(), "{cols}: fixture must cut on the old path");
                let s = scan_login(&rows, cols, "");
                let p = picked(Tool::Claude, LoginMode::OtherDevice, &s);
                assert_eq!(p.url, CLAUDE_URL, "{cols} cols, prefix {prefix:?}");
                assert_eq!(p.source, UrlSource::Screen);
                assert!(wants_pasted_code(&s.screen_text));
                assert!(s.screen.iter().any(|l| l.ends_with(CLAUDE_URL)), "{cols}: screen {:?}", s.screen);
            }
        }
    }

    #[test]
    fn exact_edge_url_is_not_glued_to_text_or_a_device_code_on_the_scan_path() {
        let prefix = "visit: ";
        let url = "https://auth.example.test/device/abcdefghijklmnopqrstuvwxyz0123456789";
        let cols = prefix.len() + url.len();
        for after in ["EnterTheCodeBelow ABCD-1234\r\n", "ABCD-1234\r\n", "Code:\r\n", "https://other.example.test/x\r\n"] {
            let s = scan(cols, format!("{prefix}{url}\r\n{after}").as_bytes(), "");
            let screen: Vec<&str> = s.candidates.iter().filter(|c| c.source == UrlSource::Screen).map(|c| c.url.as_str()).collect();
            assert_eq!(screen.first().copied(), Some(url), "after {after:?}: {screen:?}");
        }
    }

    #[test]
    fn redirect_uri_on_localhost_no_longer_drops_the_url() {
        let codex = codex_browser_url();
        assert!(codex.len() > 650, "fixture is ~700 chars: {}", codex.len());
        assert_eq!(find_url(&format!("navigate to this URL:\n{codex}\n")).as_deref(), Some(codex.as_str()));
        assert_eq!(find_url(CLAUDE_AUTO_URL).as_deref(), Some(CLAUDE_AUTO_URL));
        assert!(redirects_to_local(&codex));
        assert!(!redirects_to_local(CLAUDE_URL), "platform.claude.com callback is not local");
        // A callback HOST is still skipped, however it is spelled.
        for local in [
            "https://localhost:1455/auth/callback?code=x",
            "https://127.0.0.1:1455/auth/callback?code=x",
            "https://[::1]:1455/auth/callback?code=x",
            "https://app.localhost/cb",
        ] {
            assert_eq!(find_url(local), None, "{local}");
        }
    }

    #[test]
    fn codex_browser_login_via_shim_and_via_screen() {
        let codex = codex_browser_url();
        // Shim: the CLI's own BROWSER call, whole.
        let s = scan(LOGIN_COLS as usize, b"Starting local login server on http://localhost:1455.\r\n", &format!("{codex}\n"));
        let p = picked(Tool::Codex, LoginMode::ThisComputer, &s);
        assert_eq!((p.url.as_str(), p.source), (codex.as_str(), UrlSource::ShimFile));
        // Screen only (the browser didn't open), at the real login width
        // and at 400 columns where it soft-wraps.
        for cols in [LOGIN_COLS as usize, 400] {
            let bytes = format!(
                "Starting local login server on http://localhost:1455.\r\nIf your browser did not open, navigate to this URL to authenticate:\r\n\r\n{codex}\r\n"
            );
            let s = scan(cols, bytes.as_bytes(), "");
            let p = picked(Tool::Codex, LoginMode::ThisComputer, &s);
            assert_eq!(p.url, codex, "{cols} cols");
        }
    }

    #[test]
    fn on_another_device_a_link_back_to_localhost_loses_to_one_that_finishes_anywhere() {
        // Claude handed the shim its automatic (localhost) URL and
        // printed the manual one (platform.claude.com callback).
        let s = scan(LOGIN_COLS as usize, &claude_login_bytes(CLAUDE_URL), &format!("{CLAUDE_AUTO_URL}\n"));
        assert_eq!(picked(Tool::Claude, LoginMode::OtherDevice, &s).url, CLAUDE_URL);
        // Same, with no OSC 8: the plain screen URL still beats the shim.
        let plain = format!("If the browser didn't open, visit: {CLAUDE_URL}\r\nPaste code here if prompted > ");
        let s = scan(LOGIN_COLS as usize, plain.as_bytes(), &format!("{CLAUDE_AUTO_URL}\n"));
        assert_eq!(picked(Tool::Claude, LoginMode::OtherDevice, &s).url, CLAUDE_URL);
    }

    #[test]
    fn codex_device_flow_url_and_code() {
        let bytes = b"Welcome to Codex\r\nSee https://status.openai.com for outages.\r\n\r\nFollow these steps to sign in with ChatGPT using device code authorization:\r\n\r\n1. Open this link in your browser and sign in to your account\r\n   https://auth.openai.com/codex/device\r\n\r\n2. Enter this one-time code (expires in 15 minutes)\r\n   ABCD-12345\r\n";
        let s = scan(LOGIN_COLS as usize, bytes, "");
        assert_eq!(picked(Tool::Codex, LoginMode::OtherDevice, &s).url, "https://auth.openai.com/codex/device");
        assert_eq!(find_device_code(&s.all_text).as_deref(), Some("ABCD-12345"));
    }

    #[test]
    fn grok_device_url_with_user_code_beats_an_earlier_docs_link() {
        let url = "https://accounts.x.ai/oauth2/device?user_code=QWER-TY12&client_id=grok-cli";
        let bytes = format!(
            "Grok CLI docs: https://docs.x.ai/docs/grok-cli/getting-started\r\nTo sign in, open {url}\r\nand confirm the code QWER-TY12\r\n"
        );
        let s = scan(LOGIN_COLS as usize, bytes.as_bytes(), "");
        assert_eq!(s.candidates.first().map(|c| c.url.as_str()), Some("https://docs.x.ai/docs/grok-cli/getting-started"));
        assert_eq!(picked(Tool::Grok, LoginMode::OtherDevice, &s).url, url);
        assert_eq!(find_device_code(&s.all_text).as_deref(), Some("QWER-TY12"));
    }

    #[test]
    fn two_links_on_screen_the_sign_in_link_is_picked_not_the_first() {
        // A non-vendor link and a vendor docs link, both before the
        // sign-in link.
        let bytes = format!(
            "Note: https://github.com/anthropics/claude-code/issues/1 is fixed.\r\nDocs: https://docs.anthropic.com/en/docs/claude-code/setup\r\nIf the browser didn't open, visit: {CLAUDE_URL}\r\nPaste code here if prompted > "
        );
        let s = scan(LOGIN_COLS as usize, bytes.as_bytes(), "");
        assert!(s.candidates.len() >= 3, "{:?}", s.candidates);
        assert_ne!(s.candidates[0].url, CLAUDE_URL, "fixture: the sign-in link is not first");
        assert_eq!(picked(Tool::Claude, LoginMode::OtherDevice, &s).url, CLAUDE_URL);
        // No vendor link at all: fall back to a sign-in-shaped link.
        let s = scan(
            LOGIN_COLS as usize,
            b"Help: https://example.test/help\r\nOpen https://sso.example.test/oauth/authorize?client_id=x&state=y\r\n",
            "",
        );
        assert_eq!(
            picked(Tool::Claude, LoginMode::OtherDevice, &s).url,
            "https://sso.example.test/oauth/authorize?client_id=x&state=y"
        );
    }

    #[test]
    fn a_2000_char_url_is_found_whole() {
        let url = format!("https://claude.ai/oauth/authorize?code=true&state={}", "a1B2c3D4e5".repeat(200));
        assert!(url.len() > 2000);
        let s = scan(LOGIN_COLS as usize, format!("visit: {url}\r\n").as_bytes(), "");
        assert_eq!(picked(Tool::Claude, LoginMode::OtherDevice, &s).url, url);
        let s = scan(LOGIN_COLS as usize, &hard_wrapped("visit: ", &url, LOGIN_COLS as usize, "done\r\n"), "");
        assert_eq!(picked(Tool::Claude, LoginMode::OtherDevice, &s).url, url);
    }

    #[test]
    fn a_url_scrolled_off_the_screen_is_still_found() {
        let mut bytes = format!("If the browser didn't open, visit: {CLAUDE_URL}\r\n").into_bytes();
        for i in 0..(LOGIN_ROWS as usize + 20) {
            bytes.extend_from_slice(format!("progress line {i}\r\n").as_bytes());
        }
        // The fixture really scrolled: the visible screen has no URL.
        let visible = k2_core::terminal::daemon_pty::visible_rows_from_bytes(LOGIN_COLS as usize, LOGIN_ROWS as usize, &bytes);
        assert_eq!(find_url(&logical_lines(&visible).join("\n")), None, "fixture must scroll the URL off");
        let s = scan(LOGIN_COLS as usize, &bytes, "");
        assert_eq!(picked(Tool::Claude, LoginMode::OtherDevice, &s).url, CLAUDE_URL);
        // Shown terminal is the visible screen only.
        assert!(s.screen.iter().all(|l| !l.contains("https://")), "{:?}", s.screen);
        // And with OSC 8 (the target scrolls off with the text).
        let mut b = claude_login_bytes(CLAUDE_URL);
        b.extend_from_slice(b"\r\n");
        for i in 0..(LOGIN_ROWS as usize + 20) {
            b.extend_from_slice(format!("progress line {i}\r\n").as_bytes());
        }
        let p = picked(Tool::Claude, LoginMode::OtherDevice, &scan(LOGIN_COLS as usize, &b, ""));
        assert_eq!((p.url.as_str(), p.source), (CLAUDE_URL, UrlSource::Osc8));
    }

    #[test]
    fn punctuation_trimming_keeps_what_belongs_to_the_url() {
        assert_eq!(find_url("go to (https://auth.example.test/device).").as_deref(), Some("https://auth.example.test/device"));
        assert_eq!(find_url("see https://auth.example.test/a_(b) now").as_deref(), Some("https://auth.example.test/a_(b)"));
        assert_eq!(find_url("open https://auth.example.test/it's?x=1, then").as_deref(), Some("https://auth.example.test/it's?x=1"));
        assert_eq!(find_url("open 'https://auth.example.test/q?x=1' now").as_deref(), Some("https://auth.example.test/q?x=1"));
        assert_eq!(find_url("[https://auth.example.test/d]").as_deref(), Some("https://auth.example.test/d"));
        assert_eq!(find_url("`https://auth.example.test/d`").as_deref(), Some("https://auth.example.test/d"));
    }

    #[test]
    fn whole_sources_replace_and_screen_reads_never_shorten() {
        let cut = CLAUDE_URL[..300].to_string();
        let screen = |u: &str| Some(UrlCandidate { url: u.to_string(), source: UrlSource::Screen });
        let osc8 = |u: &str| Some(UrlCandidate { url: u.to_string(), source: UrlSource::Osc8 });
        assert_eq!(next_url_from(Some(CLAUDE_URL), screen(&cut)).as_deref(), Some(CLAUDE_URL));
        assert_eq!(next_url_from(Some(&cut), osc8(CLAUDE_URL)).as_deref(), Some(CLAUDE_URL));
        assert_eq!(next_url_from(Some(CLAUDE_URL), None).as_deref(), Some(CLAUDE_URL));
        assert_eq!(next_url_from(None, None), None);
    }

    #[test]
    fn login_view_carries_the_url_host_only_for_who_may_see() {
        assert_eq!(url_host(CLAUDE_URL).as_deref(), Some("claude.ai"));
        assert_eq!(url_host(&codex_browser_url()).as_deref(), Some("auth.openai.com"));
        let l = Login {
            login_id: "login_t".into(),
            account_id: "acc".into(),
            tool: Tool::Claude,
            label: "x".into(),
            mode: LoginMode::OtherDevice,
            method: wallet::LoginMethod::TempHome,
            started_by: "me".into(),
            started_at: 0,
            started: Instant::now(),
            finished: None,
            pty: None,
            dir: PathBuf::from("/nonexistent"),
            state: "waiting_for_browser".into(),
            url: Some(CLAUDE_URL.into()),
            code: None,
            error: None,
            screen: vec![],
            new_entry: false,
            prev_state: String::new(),
            ticket: None,
            cancel: false,
            offer_make_active: false,
        };
        let full = login_json(&view_of(&l, true));
        assert_eq!(full["url"], CLAUDE_URL);
        assert_eq!(full["urlHost"], "claude.ai");
        let hidden = login_json(&view_of(&l, false));
        assert!(hidden["url"].is_null() && hidden["urlHost"].is_null(), "{hidden}");
        assert!(full["banner"].is_null(), "{full}");

        // Waiting on a macOS keychain dialog: the sheet's banner says so,
        // word for word; once the sign-in is over it is the error instead.
        let mut waiting = l;
        waiting.state = "verifying".into();
        waiting.error = Some(store::KEYCHAIN_PROMPT_HINT.into());
        assert_eq!(login_json(&view_of(&waiting, true))["banner"], store::KEYCHAIN_PROMPT_HINT);
        waiting.state = "failed".into();
        let failed = login_json(&view_of(&waiting, true));
        assert!(failed["banner"].is_null(), "{failed}");
        assert_eq!(failed["error"], store::KEYCHAIN_PROMPT_HINT);
    }

    #[test]
    fn device_code_detection() {
        let s = "Open https://auth.example.test/codex/device and enter this one-time code: ABCD-12345";
        assert_eq!(find_device_code(s).as_deref(), Some("ABCD-12345"));
        assert_eq!(find_device_code("Enter code WXYZ-9QRT to continue").as_deref(), Some("WXYZ-9QRT"));
        assert_eq!(find_device_code("no-code here: well-known"), None);
        assert_eq!(find_device_code("ABCD-1234 but no keyword"), None);
        assert!(!wants_pasted_code("Waiting for the browser"));
    }

    #[test]
    fn login_commands_use_the_tools_own_login_and_never_a_shell() {
        let slot = Path::new("/tmp/k2-test-slot");
        let (p, a, e) = login_command(Tool::Claude, LoginMode::OtherDevice, wallet::LoginMethod::TempHome, slot);
        assert_eq!(p, "claude");
        assert_eq!(a, vec!["auth", "login", "--claudeai"]);
        assert_eq!(e, vec![("CLAUDE_CONFIG_DIR".to_string(), "/tmp/k2-test-slot".to_string())]);
        let (p, a, e) = login_command(Tool::Codex, LoginMode::OtherDevice, wallet::LoginMethod::TempHome, slot);
        assert_eq!(p, "codex");
        assert!(a.contains(&"--device-auth".to_string()));
        assert!(a.contains(&"cli_auth_credentials_store=\"file\"".to_string()));
        assert_eq!(e[0].0, "CODEX_HOME");
        let (_, a, _) = login_command(Tool::Codex, LoginMode::ThisComputer, wallet::LoginMethod::TempHome, slot);
        assert!(!a.contains(&"--device-auth".to_string()));
        let (p, a, e) = login_command(Tool::Grok, LoginMode::OtherDevice, wallet::LoginMethod::TempHome, slot);
        assert_eq!(p, "grok");
        assert!(a.contains(&"--device-auth".to_string()));
        assert!(a.iter().any(|x| x.ends_with("leader-login.sock")), "isolated leader: {a:?}");
        assert_eq!(e[0].0, "GROK_HOME");
        // Live-swap: no home variable (the tool's normal login).
        let (_, _, e) = login_command(Tool::Claude, LoginMode::OtherDevice, wallet::LoginMethod::LiveSwap, slot);
        assert!(e.is_empty());
        for (_, _, env) in [login_command(Tool::Claude, LoginMode::OtherDevice, wallet::LoginMethod::TempHome, slot)] {
            assert!(env.iter().all(|(k, _)| k != "HOME" && k != "XDG_CONFIG_HOME"));
        }
    }

    #[test]
    fn mode_parse_defaults_to_other_device() {
        assert_eq!(LoginMode::parse(None), LoginMode::OtherDevice);
        assert_eq!(LoginMode::parse(Some("this_computer")), LoginMode::ThisComputer);
        assert_eq!(LoginMode::parse(Some("bogus")), LoginMode::OtherDevice);
    }

    fn adopted(created: bool, found_in: &str) -> wallet::Adopted {
        wallet::Adopted {
            tool: "claude".into(),
            id: "acc_x".into(),
            label: "c@example.test".into(),
            account: "c@example.test".into(),
            created,
            notify: created,
            found_in: found_in.into(),
            found_under: "Default".into(),
            same_account_as: None,
        }
    }

    #[test]
    fn an_outside_sign_in_is_told_once_with_keep_and_remove() {
        let (title, body) = adopted_notice(&adopted(true, "live")).expect("a new token is told about");
        let prod = k2_core::brand::PRODUCT_NAME;
        assert_eq!(title, format!("Claude sign-in made outside {prod}, saved as \"c@example.test\""));
        assert!(
            body.starts_with(&format!("Someone signed in to Claude as c@example.test outside {prod}. {prod} saved it as a new token \"c@example.test\".")),
            "{body}"
        );
        assert!(body.contains("\"Default\" was left as it was"), "{body}");
        assert!(body.contains("Keep:") && body.contains(&format!("{} llm tokens remove claude \"c@example.test\"", k2_core::brand::CLI_NAME)) && body.contains("Trash"), "{body}");
        assert!(adopted_notice(&adopted(false, "live")).is_none(), "an existing token of that account: no second notice");
        let (_, body) = adopted_notice(&adopted(true, "slot")).unwrap();
        assert!(body.contains("found in the token \"Default\", which needs signing in again"), "{body}");
    }

    /// Puts the real installer back when a test ends (even on a panic).
    struct RealInstaller;

    impl Drop for RealInstaller {
        fn drop(&mut self) {
            set_cli_installer_for_tests(None);
        }
    }

    #[test]
    fn one_install_per_program_at_a_time_and_at_most_two_at_once() {
        use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
        use std::sync::{mpsc, Condvar};
        let runs: Arc<Mutex<HashMap<String, usize>>> = Arc::default();
        let live = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let gate: Arc<(Mutex<bool>, Condvar)> = Arc::default();
        {
            let (runs, live, peak, gate) = (runs.clone(), live.clone(), peak.clone(), gate.clone());
            set_cli_installer_for_tests(Some(Arc::new(move |program: &str| {
                *runs.lock().unwrap().entry(program.to_string()).or_default() += 1;
                let now = live.fetch_add(1, SeqCst) + 1;
                peak.fetch_max(now, SeqCst);
                let (open, cv) = &*gate;
                let g = open.lock().unwrap();
                let _g = cv.wait_timeout_while(g, Duration::from_secs(20), |o| !*o).unwrap();
                live.fetch_sub(1, SeqCst);
                if program == "codex" { Err("installer exited 6: /home/someone/.local".into()) } else { Ok(()) }
            })));
        }
        let _real = RealInstaller;
        let (tx, rx) = mpsc::channel::<(&'static str, Result<(), String>)>();
        for (tag, tool) in [("claude-1", Tool::Claude), ("claude-2", Tool::Claude), ("codex", Tool::Codex), ("grok", Tool::Grok)] {
            let tx = tx.clone();
            install_in_background(format!("t-{tag}"), tool, tool.program().to_string(), move |r| {
                let _ = tx.send((tag, r));
            })
            .unwrap();
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while live.load(SeqCst) < MAX_INSTALLS {
            assert!(Instant::now() < deadline, "the installers never started");
            std::thread::sleep(Duration::from_millis(10));
        }
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(live.load(SeqCst), MAX_INSTALLS, "the third program waits for a turn");
        assert!(rx.try_recv().is_err(), "nothing ends before the installers do");

        {
            let (open, cv) = &*gate;
            *open.lock().unwrap() = true;
            cv.notify_all();
        }
        let mut got: HashMap<&str, Result<(), String>> = HashMap::new();
        for _ in 0..4 {
            let (tag, r) = rx.recv_timeout(Duration::from_secs(20)).expect("every sign-in hears back");
            got.insert(tag, r);
        }
        assert_eq!(got["claude-1"], Ok(()));
        assert_eq!(got["claude-2"], Ok(()), "the second sign-in goes on from the first one's install");
        assert_eq!(got["grok"], Ok(()));
        assert_eq!(got["codex"], Err(install_failed_words(Tool::Codex)));
        let runs = runs.lock().unwrap().clone();
        assert_eq!(runs.get("claude"), Some(&1), "one installer for both Claude sign-ins: {runs:?}");
        assert_eq!(runs.get("codex"), Some(&1), "{runs:?}");
        assert_eq!(runs.get("grok"), Some(&1), "{runs:?}");
        assert!(peak.load(SeqCst) <= MAX_INSTALLS, "at most {MAX_INSTALLS} at once: {}", peak.load(SeqCst));
        let deadline = Instant::now() + Duration::from_secs(10);
        while login_watchers() > 0 {
            assert!(Instant::now() < deadline, "the install threads never ended");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(lock_installs().is_empty());
    }

    #[test]
    fn install_failure_words_are_plain_and_the_detail_is_for_the_log() {
        let w = install_failed_words(Tool::Codex);
        assert_eq!(w, format!("{PRODUCT_NAME} could not install Codex. Ask an Admin to check the server log."));
        let line = install_log_line(Tool::Codex, "codex", "installer exited 6:\n  curl: (6) no host\n");
        assert!(line.ends_with("installing codex for a Codex sign-in failed: installer exited 6: curl: (6) no host"), "{line}");
        let long = "x".repeat(INSTALL_LOG_MAX * 3);
        let line = install_log_line(Tool::Claude, "claude", &long);
        assert!(line.chars().count() < INSTALL_LOG_MAX + 80, "{}", line.len());
        assert!(line.ends_with('…'));
        assert!(install_log_line(Tool::Grok, "grok", "  ").ends_with("the installer gave no reason"));
        let hint = not_installed_hint(Tool::Grok, "grok");
        assert!(hint.starts_with("Grok is not installed on this server") && hint.contains("grok command"), "{hint}");
    }
}
