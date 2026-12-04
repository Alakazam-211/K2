//! Companion phone pairing (phone-web-off, 2026-10-24; security
//! review F1–F7 the same day).
//!
//! "Web access off" (`webClientEnabled=false`) blocks browsers. The
//! Companion phone app signs in through the same public door as the web
//! app, so the daemon needs something a paired phone holds and a browser
//! does not: a **device session** (`k2_core::connect_users`), minted only
//! by redeeming a one-time pairing code (`k2_core::connect_device_pairing`).
//! A request that carries a live device session (as a Bearer or `?token=`,
//! never a cookie) passes the web wall; see
//! `routes::http::device_session_passes_web_wall`.
//!
//! Routes (the dispatcher resolves the caller, throttles and audits):
//! - `POST /cli/auth/device/pair-code {user?, password?, confirmToken?}`:
//!   mint a code.
//!   - A login: for itself only, and only with its `password` typed again
//!     (F1, argon2 behind the login limiter). Naming anyone else is 403
//!     `own_sign_in_required` for every login role (F2).
//!   - The owner token (0.46.20): only for the Owner/Admin login the owner
//!     linked to themselves (`ownerAccounts`, Settings → General → Your
//!     account; `user` may name it), else 409 `owner_login_not_linked`, and
//!     only after this computer's own user check
//!     (`connect_users_routes::owner_login_gate`, bound to
//!     `pair:<login>`: Touch ID or the Mac's password right there, or a
//!     `confirmToken`; on a Linux server an owner login's password). Naming
//!     anyone else's login is 403 `own_sign_in_required`: that person pairs
//!     their own phone from their own sign-in.
//!   - Each code says whether it was made with a person's own check (both
//!     ways above are); the phone keeps it (`paired_with_presence`).
//!   - Never for a browser-shaped request (403
//!     `device_pairing_not_from_browser`), a login that must change its
//!     password (409 `password_change_required`), or past the mint
//!     throttle (429 `rate_limited`).
//!   - The answer carries `pairUrl` (`https://<public host>/pair#<CODE>`,
//!     the code in the fragment so no server ever sees it) and its QR
//!     matrix when this server has a public host.
//! - `POST /cli/auth/device/pair {code, device: {id, name}}` (Public): the
//!   phone trades the code for its device session. Open while web access
//!   is off; refuses a browser `Origin` / `Sec-Fetch-*` (F5) but not the
//!   edge's markers; behind the login limiter's per-IP and global buckets
//!   (F3). Never sets a cookie. The person and the owner get a notice.
//! - `POST /cli/auth/device/pair/check {code}` (Public): what a code would
//!   pair as (`{user, host, expiresInSecs}`) WITHOUT using it; same browser
//!   refusal, buckets and failure accounting as a redeem; a failed check is
//!   audited (`device-pair-check`).
//! - `GET /cli/auth/devices`: live paired phones (the owner token or an
//!   Owner login: everyone's; any other login: its own) plus `pairAs`, the
//!   login a new code from this caller would pair as (with the owner
//!   token: `needsConfirm` and the `confirm` checks it can use). Each phone
//!   says `pairedWithPresence`; `pairAgain` marks a phone paired without a
//!   person's own check (Home chat, calls and remote desktop refuse it
//!   until it pairs again from the person's own sign-in).
//! - `POST /cli/auth/device/revoke {id, confirmToken?}`: end one paired
//!   phone (the owner token or an Owner login: anyone's; any other login:
//!   its own). With the owner token, a phone on the 0.46.20 review list
//!   (kept automatically, or waiting for Keep) takes this computer's own
//!   user check first (`remove:<id>`).
//! - `POST /cli/auth/device/keep {id, confirmToken?}` (0.46.20): the owner
//!   token keeps a phone paired from the owner token without the check,
//!   after this computer's own user check (`keep:<id>`); it may use Home
//!   chat, calls and remote desktop again. Nobody else may. Audited
//!   (`device-keep`).
//! - `POST /cli/auth/device/password-ticket {username, password}` (Public,
//!   K2 Companion 2026-11-17): a login that must change its password (no
//!   code is made for it, and with web access off its password sign-in
//!   meets the wall) trades its temporary password for a ticket good only
//!   for `POST /cli/auth/change-password` (Bearer), for 10 minutes, once,
//!   and only while the change is pending
//!   (`k2_core::connect_password_ticket`). Same browser refusal and
//!   limiter buckets as a pair; every attempt counts toward the login's
//!   lockout; any other name is answered like a wrong password.
//! - `GET /cli/auth/device/pair-code/status?id=<codeId>` (0.46.6): one
//!   code's state (`pending` / `paired` / `expired` / `void`) for the actor
//!   that minted it; anyone else, and an unknown id, get 404
//!   `no_such_code`. The fallback for the `pair_code_changed` frame.
//!
//! 0.46.6 pair success: a mint answers `codeId` too. When a code is
//! redeemed, expires, or stops being usable, the daemon puts a
//! `pair_code_changed` frame on the session events bus, person-scoped to
//! the minter ([`code_event`]), so Pair a phone shows its success state and
//! the phones list grows live. The `/pair` answer adds `serverName` (the
//! server's friendly name, else its host) for the phone's Paired screen.
//! Every redeem logs one timing line (outcome and milliseconds only).
//!
//! A device session ends after 30 days unused or 180 days after pairing
//! (F1), on revoke, on the phone's own `POST /cli/auth/logout`, on a
//! password change, disable, kick or removal of its login, or when the
//! same install pairs again. A desktop logout does NOT end it (that ends
//! only the desktop's own session). Once ended, every route answers the
//! token with 403 `device_session_ended`.

use k2_core::connect_device_pairing as pairing;
use k2_core::{cli_name, connect_users};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use k2_core::brand::CLI_NAME;

pub const PAIR_CODE: &str = "/cli/auth/device/pair-code";
pub const PAIR: &str = "/cli/auth/device/pair";
/// Companion's pair screen: what a code would pair as, without using it.
pub const PAIR_CHECK: &str = "/cli/auth/device/pair/check";
pub const DEVICES: &str = "/cli/auth/devices";
pub const REVOKE: &str = "/cli/auth/device/revoke";
/// 0.46.20: the owner keeps a phone paired from the owner token without
/// the check (POST `{id, confirmToken?}`).
pub const KEEP: &str = "/cli/auth/device/keep";
/// One code's state, for its minter (GET, `?id=<codeId>`).
pub const CODE_STATUS: &str = "/cli/auth/device/pair-code/status";
/// A login that must change its password trades its temporary password for
/// a change-password ticket (Public; see [`handle_password_ticket`]).
pub const PASSWORD_TICKET: &str = "/cli/auth/device/password-ticket";

/// The session-events frame for a finished code (0.46.6): person-scoped to
/// whoever minted it. Never the code or a token.
pub fn code_event(s: &pairing::CodeStatus) -> crate::session_events::SessionEvent {
    let (device_name, session_id) = match &s.state {
        pairing::CodeState::Paired { device_name, session_id } => (Some(device_name.clone()), Some(session_id.clone())),
        _ => (None, None),
    };
    crate::session_events::SessionEvent::PairCodeChanged {
        person: person_for_actor(&s.minted_by),
        code_id: s.code_id.clone(),
        state: s.state.as_wire().to_string(),
        user: s.username.clone(),
        device_name,
        session_id,
    }
}

/// The person key an actor's sockets carry (`session_events_ws`): the
/// owner token is `owner`; a login is the owner when the owner linked it,
/// else itself.
pub fn person_for_actor(actor: &str) -> String {
    match actor.strip_prefix("user:") {
        None => "owner".to_string(),
        Some(login) => match k2_core::notify_prefs::People::load() {
            Ok(people) => people.person_key(login),
            Err(_) => login.to_ascii_lowercase(),
        },
    }
}

/// Put every finished code on the events bus (once per process; called
/// before the first mint, which is the only way a code exists).
pub fn install_event_listener() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        pairing::set_listener(|s| {
            let _ = crate::session_events::emit(code_event(s));
        });
    });
}

/// After a code's ten minutes, report it expired if nobody used it (the
/// sweep is a no-op for a code already finished).
pub fn schedule_expiry_sweep() {
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(pairing::CODE_TTL_SECS as u64 + 1)).await;
            let _ = tokio::task::spawn_blocking(pairing::sweep_expired).await;
        });
    }
}

/// The server's friendly name for the phone's Paired screen: the
/// computer's name (macOS Sharing name; Linux `PRETTY_HOSTNAME`), else
/// the public host, else the system host name. Read once per process.
pub fn server_display_name(public_host: Option<&str>) -> String {
    static FRIENDLY: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let friendly = FRIENDLY.get_or_init(friendly_computer_name);
    if let Some(n) = friendly {
        return n.clone();
    }
    if let Some(h) = public_host.filter(|h| !h.is_empty()) {
        return h.to_string();
    }
    system_host_name().unwrap_or_else(|| "K2".to_string())
}

fn clean_server_name(raw: &str) -> Option<String> {
    let n = pairing::clean_name(raw, pairing::MAX_NAME_CHARS, "");
    (!n.is_empty()).then_some(n)
}

#[cfg(target_os = "macos")]
fn friendly_computer_name() -> Option<String> {
    let out = k2_core::bg_proc::command("/usr/sbin/scutil").args(["--get", "ComputerName"]).output().ok()?;
    if !out.status.success() {
        return None;
    }
    clean_server_name(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(not(target_os = "macos"))]
fn friendly_computer_name() -> Option<String> {
    let text = std::fs::read_to_string("/etc/machine-info").ok()?;
    let line = text.lines().find_map(|l| l.trim().strip_prefix("PRETTY_HOSTNAME="))?;
    clean_server_name(line.trim().trim_matches('"').trim_matches('\''))
}

#[cfg(not(unix))]
fn system_host_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok().and_then(|n| clean_server_name(&n))
}

#[cfg(unix)]
fn system_host_name() -> Option<String> {
    let mut buf = [0u8; 256];
    // SAFETY: buf is valid for buf.len() bytes; gethostname NUL-terminates
    // on success (the last byte is kept 0 in any case).
    let rc = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len() - 1) };
    if rc != 0 {
        return None;
    }
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    clean_server_name(&String::from_utf8_lossy(&buf[..end]))
}

/// Mint throttle: codes per target login per [`crate::login_throttle::WINDOW_SECS`] (F4).
pub const MINT_LIMIT: usize = 10;
/// Redeem throttle per client key per window (F3); the shared tunnel key
/// gets [`crate::login_throttle::TUNNEL_SHARED_LIMIT`].
pub const PAIR_LIMIT: usize = 10;

/// Who is calling, resolved by the dispatcher from the token (never the
/// body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Caller {
    /// The owner daemon token (the desktop app and the CLI on the server).
    OwnerToken,
    /// A live Connect login. `owner_role`: an Owner-role login (sees and
    /// ends everyone's phones, but mints only for itself, F2).
    Login { username: String, owner_role: bool },
}

impl Caller {
    /// The audit actor (`owner-token` / `user:<name>`). Never a secret.
    pub fn actor(&self) -> String {
        match self {
            Caller::OwnerToken => "owner-token".to_string(),
            Caller::Login { username, .. } => format!("user:{username}"),
        }
    }

    fn sees_everyone(&self) -> bool {
        matches!(self, Caller::OwnerToken | Caller::Login { owner_role: true, .. })
    }

    fn login(&self) -> Option<&str> {
        match self {
            Caller::OwnerToken => None,
            Caller::Login { username, .. } => Some(username),
        }
    }
}

pub fn refusal(status: &'static str, code: &str, hint: &str) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": code, "hint": hint } }).to_string(),
    }
}

fn usage(hint: &str) -> CliResponse {
    refusal("400 Bad Request", "usage", hint)
}

fn json_body(body: &[u8]) -> Result<Value, CliResponse> {
    if body.iter().all(|b| b.is_ascii_whitespace()) {
        return Ok(json!({}));
    }
    serde_json::from_slice(body).map_err(|_| usage("the body must be JSON"))
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// No usable credential on a route that needs one.
pub fn login_required() -> CliResponse {
    refusal("401 Unauthorized", "login_required", "sign in first: send the owner token or a login's session token")
}

/// A login's password re-check failed (or the login is locked; same answer).
pub fn password_invalid() -> CliResponse {
    refusal(
        "401 Unauthorized",
        "password_invalid",
        "that password is wrong (or the login is locked for a while): type your password again to make a pairing code",
    )
}

/// Too many attempts from this client or for this login.
pub fn rate_limited() -> CliResponse {
    refusal("429 Too Many Requests", "rate_limited", "too many attempts: wait a few minutes and try again")
}

/// The answer for a browser-shaped request on the mint route.
pub fn browser_refused() -> CliResponse {
    refusal(
        "403 Forbidden",
        "device_pairing_not_from_browser",
        concat!("pairing codes can't be made from a browser or through <label>.app.k2.dev. From the Companion, call https://<label>.k2.dev directly; or ask the server's owner for a code (Settings → Network → Companion → Pair a phone, or ", cli_name!(), " users pair-phone)."),
    )
}

/// The answer for a browser-shaped request on the redeem route (F5).
pub fn pair_browser_refused() -> CliResponse {
    refusal(
        "403 Forbidden",
        "device_pairing_not_from_browser",
        "a pairing code is redeemed by the K2 Companion app, not a web page: open the link or scan the QR with the app",
    )
}

/// 0.46.20: the refusal code for a phone paired from the owner token
/// without this computer's own user check (Home chat, calls, remote
/// desktop).
///
/// Phone compatibility: the code every Companion already handles as "pair
/// again" (`device_session_ended`), with `error.details.reason`
/// [`PAIR_AGAIN_REASON`] so a newer phone can say "ask the owner to keep
/// this phone, or pair again". The phone's sign-in stays live for
/// everything else.
pub const PAIR_AGAIN: &str = "device_session_ended";
/// `error.details.reason` on a [`PAIR_AGAIN`] refusal for a phone paired
/// without the check (a real ended session carries no reason).
pub const PAIR_AGAIN_REASON: &str = "owner_keep_required";

/// [`PAIR_AGAIN`]'s `error.details`.
pub fn pair_again_details() -> Value {
    json!({ "reason": PAIR_AGAIN_REASON })
}

/// [`PAIR_AGAIN`]'s words: what the person does next. Agents can't do it
/// for them.
pub const PAIR_AGAIN_HINT: &str = concat!(
    "This phone needs one step before it can use chat, calls or remote desktop: ask the server's owner to keep it (Settings → Network → Companion → Paired phones), or pair it again. Pair it again from your own sign-in: sign in as yourself on the desktop app (or a browser), open Settings → Network → Companion → Pair a phone, and scan the new code (or run ",
    cli_name!(),
    " users pair-phone signed in as yourself). It can't be requested."
);

/// [`PAIR_AGAIN`] as a route answer.
pub fn pair_again() -> CliResponse {
    CliResponse {
        status: "403 Forbidden",
        content_type: "application/json",
        // The code and reason at the top too, as the desktop stream's
        // refusal has them (a phone may read either).
        body: json!({
            "ok": false,
            "code": PAIR_AGAIN,
            "reason": PAIR_AGAIN_REASON,
            "error": { "code": PAIR_AGAIN, "hint": PAIR_AGAIN_HINT, "details": pair_again_details() },
        })
        .to_string(),
    }
}

/// Every route's answer for a token whose device session ended.
pub fn device_session_ended() -> CliResponse {
    refusal(
        "403 Forbidden",
        "device_session_ended",
        "this phone's pairing ended (revoked, signed out, unused for 30 days, 180 days old, or its login's password changed): pair it again with a new code",
    )
}

/// The parsed `pair-code` body.
#[derive(Debug, Clone, Default)]
pub struct PairCodeBody {
    pub user: Option<String>,
    pub password: Option<String>,
    /// The owner token: a token from this computer's own user check for
    /// `pair:<login>` (else the check runs on the request, where this
    /// computer has its own prompt).
    pub confirm_token: Option<String>,
}

pub fn parse_pair_code_body(body: &[u8]) -> Result<PairCodeBody, CliResponse> {
    let v = json_body(body)?;
    // The password is taken as sent (no trim): it is checked, never stored.
    let password = v.get("password").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let user = text(&v, "user").or_else(|| text(&v, "username")).map(str::to_string);
    let confirm_token = text(&v, "confirmToken").map(str::to_string);
    Ok(PairCodeBody { user, password, confirm_token })
}

/// Every Owner or Admin login the owner linked to themselves
/// (`ownerAccounts`) that exists and is enabled: the logins whose phones
/// paired from the owner token before 0.46.20 stay working.
pub fn owner_linked_admin_logins() -> Vec<String> {
    let mut out: Vec<String> = k2_core::app_settings::load()
        .owner_accounts
        .iter()
        .filter_map(|l| connect_users::normalize_username(l).ok())
        .filter(|n| connect_users::live_user_epoch(n).is_some())
        .filter(|n| matches!(connect_users::role_for_user(n), Some(connect_users::Role::Owner | connect_users::Role::Admin)))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// One phone on the owner's review list, for the notice: name, login,
/// when paired, about when last used, and what it needs.
fn review_line(d: &connect_users::DeviceSessionView) -> String {
    let day = |t: &str| t.get(..10).unwrap_or(t).to_string();
    let what = if d.grandfathered {
        "kept automatically after this update"
    } else {
        "needs Keep (or a new pairing from the person's own sign-in) for chat, calls and remote desktop"
    };
    format!(
        "- \"{}\" for **{}**: paired {}, last used about {}; {} (id `{}`)",
        notice_safe(&d.name),
        d.username,
        day(&d.created_at),
        day(&d.last_used_at),
        what,
        d.id
    )
}

/// What the 0.46.20 review lists beside the phones: Member desktop grants
/// made from the owner key or a terminal tab (they keep working), and the
/// logins linked to the owner (each acts as the owner).
#[derive(Debug, Clone, Default)]
pub struct ReviewExtras {
    pub grants: Vec<k2_core::desktop::grants::Grant>,
    /// `(login, role)`, each an Owner or Admin login on `ownerAccounts`.
    pub links: Vec<(String, connect_users::Role)>,
}

/// The grants the review lists: made by the owner token or a terminal tab
/// (`granted_by` `owner` / `shell`), never by a person's own sign-in.
pub fn owner_key_grants(all: Vec<k2_core::desktop::grants::Grant>) -> Vec<k2_core::desktop::grants::Grant> {
    all.into_iter().filter(|g| matches!(g.granted_by.as_str(), "owner" | "shell")).collect()
}

fn grant_line(g: &k2_core::desktop::grants::Grant) -> String {
    let day = chrono::DateTime::from_timestamp(g.granted_at, 0).map(|t| t.format("%Y-%m-%d").to_string()).unwrap_or_else(|| "-".into());
    let by = if g.granted_by == "shell" { "a terminal tab on this computer" } else { "the owner key" };
    let console = g.desktop == k2_core::desktop::CONSOLE;
    let on = if console { "this computer's screen".to_string() } else { format!("the virtual desktop `{}`", g.desktop) };
    let revoke = if console {
        format!("`{CLI_NAME} desktop revoke {}`", g.user)
    } else {
        format!("`{CLI_NAME} desktop revoke {} --desktop {}`", g.user, g.desktop)
    };
    format!("- **{}** may watch {} ({}): granted {} from {}; revoke with {}", g.user, on, g.mode.as_str(), day, by, revoke)
}

fn link_line((login, role): &(String, connect_users::Role)) -> String {
    format!("- **{login}** ({} login) counts as you, the owner, in chat, calls and notifications", role.label())
}

/// The owner's notice for the 0.46.20 review: every phone kept
/// automatically and every phone waiting for Keep, the desktop grants made
/// from the owner key, and the logins linked to the owner. `None` when
/// there is nothing to list.
pub fn review_notice(
    review: &connect_users::OwnerPhoneReview,
    phones: &[connect_users::DeviceSessionView],
    extras: &ReviewExtras,
) -> Option<(String, String)> {
    let pick = |ids: &[String]| -> Vec<String> {
        phones.iter().filter(|d| ids.contains(&d.id)).map(review_line).collect()
    };
    let kept = pick(&review.grandfathered);
    let waiting = pick(&review.unchecked);
    let grants: Vec<String> = extras.grants.iter().map(grant_line).collect();
    let links: Vec<String> = extras.links.iter().map(link_line).collect();
    let n = kept.len() + waiting.len() + grants.len() + links.len();
    if n == 0 {
        return None;
    }
    let title = format!("Owner-key access to review ({n})");
    let mut body = String::from("After this update, what was set up from this server's owner key is listed here once.\n\n");
    if !kept.is_empty() {
        body.push_str("**Kept automatically** (your own login):\n");
        body.push_str(&kept.join("\n"));
        body.push_str("\n\n");
    }
    if !waiting.is_empty() {
        body.push_str("**Waiting for you** (chat, calls and remote desktop are off on them until you keep them or the person pairs again from their own sign-in):\n");
        body.push_str(&waiting.join("\n"));
        body.push_str("\n\n");
    }
    if !kept.is_empty() || !waiting.is_empty() {
        body.push_str(&format!(
            "Keep or remove each phone in Settings → Network → Companion → Paired phones, or with `{CLI_NAME} users phones keep <id>` / `{CLI_NAME} users unpair-phone <id>`. Both ask for this computer's own check (Touch ID or the Mac's password; on a Linux server an owner login's password).\n\n"
        ));
    }
    if !grants.is_empty() {
        body.push_str("**Remote desktop grants made from the owner key** (they keep working; revoke any you didn't mean):\n");
        body.push_str(&grants.join("\n"));
        body.push_str("\n\n");
    }
    if !links.is_empty() {
        body.push_str("**Logins linked to you** (if one isn't yours, pick another or None in Settings → General → You → Your account):\n");
        body.push_str(&links.join("\n"));
        body.push_str("\n\n");
    }
    Some((title, body.trim_end().to_string()))
}

/// The grants and links for the review (read once, at the first start).
fn review_extras() -> ReviewExtras {
    let grants = match k2_core::desktop::grants::list_all() {
        Ok(all) => owner_key_grants(all),
        Err(e) => {
            k2_core::log_debug!("[pairing] review: desktop grants: {e}");
            Vec::new()
        }
    };
    let links = owner_linked_admin_logins()
        .into_iter()
        .filter_map(|l| connect_users::role_for_user(&l).map(|r| (l, r)))
        .collect();
    ReviewExtras { grants, links }
}

/// 0.46.20, at the daemon's start: the one-time review of phones paired
/// from the owner token. Since 0.47.0 no phone waits for the owner's Keep,
/// so nothing is reviewed and no notice is filed.
pub fn review_at_boot() {}

/// The 0.46.20 review and its notice, kept for a later look (not run).
pub fn review_at_boot_0_46_20() {
    let review = match connect_users::review_owner_token_phones(&owner_linked_admin_logins()) {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err(e) => {
            k2_core::log_debug!("[pairing] phone review: {e}");
            return;
        }
    };
    let extras = review_extras();
    k2_core::log_debug!(
        "[pairing] phone review: {} kept automatically, {} waiting for Keep; {} desktop grants from the owner key, {} linked logins",
        review.grandfathered.len(),
        review.unchecked.len(),
        extras.grants.len(),
        extras.links.len()
    );
    let phones = connect_users::device_sessions(None).unwrap_or_default();
    if let Some((title, body)) = review_notice(&review, &phones, &extras) {
        if let Err(e) = crate::feedback_routes::file_owners_only_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], crate::feedback_routes::SECURITY_NOTICE_FROM, &title, &body) {
            k2_core::log_debug!("[pairing] phone review notice: {e}");
        }
    }
}

/// 0.46.20: refused, for anyone but the owner token (an agent passport, an
/// App pass, a login): keeping a phone is the owner's step at this computer.
pub fn keep_owner_only() -> CliResponse {
    refusal(
        "403 Forbidden",
        "owner_check_required",
        concat!(
            "keeping a phone is the server owner's step at this computer: Settings → Network → Companion → Paired phones → Keep this phone, or ",
            cli_name!(),
            " users phones keep <id>, with Touch ID or the Mac's password (on a Linux server an owner login's password). It can't be requested."
        ),
    )
}

/// `{id, confirmToken}` from a keep or revoke body (`None`: no usable id;
/// the handler answers it).
pub fn id_and_token(body: &[u8]) -> Option<(String, Option<String>)> {
    let v = json_body(body).ok()?;
    let id = text(&v, "id")?.to_string();
    Some((id, text(&v, "confirmToken").map(str::to_string)))
}

/// `POST /cli/auth/device/keep {id}` after the owner's check: mark the
/// phone kept. 404 `no_such_device` for an id with no paired phone.
pub fn handle_keep(body: &[u8]) -> (CliResponse, Option<String>) {
    let Some((id, _)) = id_and_token(body) else {
        return (usage("send {id} (from GET /cli/auth/devices)"), None);
    };
    match connect_users::keep_device_session(&id) {
        Ok(Some(user)) => (CliResponse::ok_json(json!({ "ok": true, "kept": id, "username": user }).to_string()), Some(user)),
        Ok(None) => (refusal("404 Not Found", "no_such_device", "no paired phone with that id"), None),
        Err(e) => (CliResponse::internal_error(e), None),
    }
}

/// The owner-token mint's binding for this computer's own user check.
pub fn pair_binding(target: &str) -> String {
    format!("pair:{target}")
}

/// 403 `own_sign_in_required`: a code for someone else's login. That person
/// pairs their own phone from their own sign-in (their password typed
/// again). Agents meet this too: it can't be requested.
pub fn own_sign_in_required() -> CliResponse {
    refusal(
        "403 Forbidden",
        "own_sign_in_required",
        concat!(
            "a phone pairs as a login only from that person's own sign-in: they sign in (the desktop app or a browser on this server) and pair from Settings → Network → Companion, or run ",
            cli_name!(),
            " users pair-phone signed in as themselves. The owner token pairs only the owner's own linked login, after this computer's own user check. It can't be requested."
        ),
    )
}

/// The login the owner linked to themselves (`ownerAccounts`): the first
/// listed that exists and is enabled, preferring an Owner, then an Admin
/// role. `None` when none is linked.
pub fn owner_linked_login() -> Result<String, LinkedMiss> {
    let linked = k2_core::app_settings::load().owner_accounts;
    let mut best: Option<(u8, String)> = None;
    let mut member_only = false;
    for name in linked {
        let Ok(n) = connect_users::normalize_username(&name) else { continue };
        if connect_users::live_user_epoch(&n).is_none() {
            continue;
        }
        // Review M1 ("the admin account"): only an Owner- or
        // Admin-role linked login counts; a Member link is not the owner's
        // admin account.
        let rank = match connect_users::role_for_user(&n) {
            Some(connect_users::Role::Owner) => 0,
            Some(connect_users::Role::Admin) => 1,
            _ => {
                member_only = true;
                continue;
            }
        };
        if best.as_ref().is_none_or(|(r, _)| rank < *r) {
            best = Some((rank, n));
        }
    }
    match best {
        Some((_, n)) => Ok(n),
        None if member_only => Err(LinkedMiss::MemberOnly),
        None => Err(LinkedMiss::None),
    }
}

/// Why the owner token has no linked login to pair as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkedMiss {
    /// Nothing linked (or nothing enabled).
    None,
    /// Only Member-role logins are linked.
    MemberOnly,
}

fn not_linked(miss: LinkedMiss) -> CliResponse {
    let hint = match miss {
        LinkedMiss::None => "the owner token has no login of its own to pair a phone as. Link your admin Connect login (an Owner or Admin role; Settings → General → Your account). Anyone else pairs their own phone from their own sign-in.",
        LinkedMiss::MemberOnly => "the login linked to the owner is a Member; a phone paired from the owner token needs an admin login (an Owner or Admin role). Link your admin Connect login (Settings → General → Your account). Anyone else pairs their own phone from their own sign-in.",
    };
    refusal("409 Conflict", "owner_login_not_linked", hint)
}

/// 409 `password_change_required`, naming the login (`error.user`): the
/// caller's own login, the login the owner token named, or the login a
/// pairing code was made for (the code holder may learn it). Never anyone
/// else's. `error.ticketPath` is the phone's next step; `error.hint` says
/// it for a person (0.46.18).
fn password_change_required(user: &str) -> CliResponse {
    CliResponse {
        status: "409 Conflict",
        content_type: "application/json",
        body: json!({ "ok": false, "error": {
            "code": "password_change_required",
            "hint": crate::connect_users_routes::TEMPORARY_PASSWORD_HINT,
            "user": user,
            "ticketPath": PASSWORD_TICKET,
        } })
        .to_string(),
    }
}

/// What a new code from `caller` pairs as. `Err` is the refusal.
///
/// The owner token pairs `asked`, any login (0.47.0, as in 0.46.19), or
/// with none the owner's own linked login. A login pairs only itself
/// ([`own_sign_in_required`] for anyone else's).
pub fn pair_target(caller: &Caller, asked: Option<&str>) -> Result<String, CliResponse> {
    match (caller, asked) {
        (Caller::OwnerToken, None) => owner_linked_login().map_err(not_linked),
        // 0.47.0, as in 0.46.19: the owner token pairs a
        // phone for any login, with no extra check.
        (Caller::OwnerToken, Some(u)) => connect_users::normalize_username(u).map_err(|e| refusal("400 Bad Request", "no_such_login", &e)),
        (Caller::Login { username, .. }, None) => Ok(username.clone()),
        (Caller::Login { username, .. }, Some(u)) => match connect_users::normalize_username(u) {
            Ok(n) if n == *username => Ok(username.clone()),
            _ => Err(own_sign_in_required()),
        },
    }
}

/// The checks before a login's password re-check: the target rule, a
/// caller login that must change its password, a missing password.
pub fn pre_password_checks(caller: &Caller, req: &PairCodeBody) -> Result<String, CliResponse> {
    let target = pair_target(caller, req.user.as_deref())?;
    if let Some(me) = caller.login() {
        if connect_users::must_change_password(me) {
            return Err(password_change_required(me));
        }
        if req.password.is_none() {
            return Err(usage("type your password again to make a pairing code: send {password}"));
        }
    }
    Ok(target)
}

/// The pairing link for `code` on `host` (`https://<host>/pair#<CODE>`).
pub fn pair_url(host: &str, code: &str) -> String {
    format!("https://{host}/pair#{code}")
}

/// Mint for `target` (all checks done, a person's own check among them:
/// the login's password, or this computer's own user check for the owner
/// token) and answer.
pub fn mint_response(target: &str, actor: &str, host: Option<&str>) -> CliResponse {
    mint_response_for(target, actor, host, None)
}

/// [`mint_response`] for a caller whose session another brand's app opened
/// (`other_app`, cross-brand sign-in): the phone is marked the same.
pub fn mint_response_for(target: &str, actor: &str, host: Option<&str>, other_app: Option<&str>) -> CliResponse {
    install_event_listener();
    // A route's code is made after the person's own check (see above);
    // `other_app` marks a code another brand's app's session made.
    match pairing::mint_from(target, actor, connect_users::PairedFrom { with_presence: true, other_app: other_app.map(str::to_string) }) {
        Ok(code) => {
            let mut body = json!({
                "ok": true,
                "code": code.code,
                "codeId": code.code_id,
                "user": code.username,
                "expiresAt": code.expires_at.to_rfc3339(),
                "expiresInSecs": pairing::CODE_TTL_SECS,
                "host": host,
                "pairUrl": Value::Null,
                "qr": Value::Null,
            });
            if let Some(h) = host {
                let url = pair_url(h, &code.code);
                if let Some(rows) = k2_core::qr::encode(&url) {
                    body["qr"] = json!({ "size": rows.len(), "rows": rows });
                }
                body["pairUrl"] = Value::String(url);
            }
            CliResponse::ok_json(body.to_string())
        }
        Err(pairing::MintError::PasswordChangeRequired) => password_change_required(target),
        Err(pairing::MintError::NoSuchLogin(e)) => refusal("400 Bad Request", "no_such_login", &e),
    }
}

/// What the dispatcher audits and notifies about a pair attempt.
pub struct PairReply {
    pub response: CliResponse,
    pub user: String,
    pub outcome: &'static str,
    /// Set on success: (device name, minted by, device session id).
    pub paired: Option<(String, String, String)>,
    /// How long the redeem itself took (`None` when it never ran: a bad
    /// body, or a check).
    pub redeem_ms: Option<f64>,
}

fn pair_invalid() -> CliResponse {
    refusal(
        "401 Unauthorized",
        "pair_code_invalid",
        "that pairing code is unknown, already used or expired: make a new one",
    )
}

/// `POST /cli/auth/device/pair {code, device: {id, name}}` (Public).
/// `public_host` feeds `serverName`'s fallback.
pub fn handle_pair(body: &[u8], public_host: Option<&str>) -> PairReply {
    let reply = |response: CliResponse, user: &str, outcome: &'static str| PairReply {
        response,
        user: user.to_string(),
        outcome,
        paired: None,
        redeem_ms: None,
    };
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return reply(r, "", "rejected"),
    };
    let Some(code) = text(&v, "code") else {
        return reply(usage("send {code, device: {id, name}}"), "", "rejected");
    };
    let device = match k2_core::skin::app_login::parse_device(v.get("device")) {
        Ok(Some(d)) => d,
        Ok(None) => return reply(usage("send {code, device: {id, name}}: device is required"), "", "rejected"),
        Err(e) => return reply(usage(&e), "", "rejected"),
    };
    let started = std::time::Instant::now();
    let redeemed = pairing::redeem(code, &device.id, &device.name);
    let redeem_ms = Some(started.elapsed().as_secs_f64() * 1000.0);
    let timed = |mut r: PairReply| {
        r.redeem_ms = redeem_ms;
        r
    };
    match redeemed {
        Ok(Ok(paired)) => {
            let role = connect_users::role_for_user(&paired.username).map(|r| r.as_wire()).unwrap_or("member");
            let expires_at = (chrono::Utc::now() + chrono::Duration::days(connect_users::DEVICE_SESSION_TTL_DAYS)).to_rfc3339();
            let max_expires_at =
                (chrono::Utc::now() + chrono::Duration::days(connect_users::DEVICE_SESSION_MAX_DAYS)).to_rfc3339();
            let body = json!({
                "ok": true,
                "token": paired.token,
                "username": paired.username,
                "role": role,
                "expiresAt": expires_at,
                "maxExpiresAt": max_expires_at,
                "slidingDays": connect_users::DEVICE_SESSION_TTL_DAYS,
                "maxDays": connect_users::DEVICE_SESSION_MAX_DAYS,
                // Kept for compatibility: always false (a login that must
                // change its password can't get or redeem a code).
                "mustChangePassword": false,
                "device": { "sessionId": paired.session_id, "id": device.id, "name": paired.device_name },
                // 0.46.6 (additive): the server's friendly name for the
                // phone's Paired screen, else its host.
                "serverName": server_display_name(public_host),
            });
            PairReply {
                response: CliResponse::ok_json(body.to_string()),
                user: paired.username.clone(),
                outcome: "ok",
                paired: Some((paired.device_name, paired.minted_by, paired.session_id)),
                redeem_ms,
            }
        }
        Ok(Err(pairing::Refused::PasswordChangeRequired { username })) => {
            timed(reply(password_change_required(&username), &username, "password_change_required"))
        }
        Ok(Err(why)) => timed(reply(pair_invalid(), "", why.as_str())),
        Err(e) => timed(reply(CliResponse::internal_error(e), "", "error")),
    }
}

/// The one timing line for a `POST /cli/auth/device/pair` (0.46.6): the
/// outcome and milliseconds only, never the code, token or device.
pub fn pair_timing_line(outcome: &str, redeem_ms: Option<f64>, total_ms: f64) -> String {
    let redeem = redeem_ms.map(|m| format!("{m:.3}")).unwrap_or_else(|| "-".to_string());
    format!("[pairing] side=daemon PAIR_SUMMARY route=/cli/auth/device/pair outcome={outcome} redeem_ms={redeem} total_ms={total_ms:.3}")
}

/// `GET /cli/auth/device/pair-code/status?id=<codeId>`: one code's state
/// for the actor that minted it (0.46.6). Never the code or a token.
pub fn handle_code_status(caller: &Caller, code_id: Option<&str>) -> CliResponse {
    let Some(id) = code_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return usage("send ?id=<codeId> (from POST /cli/auth/device/pair-code)");
    };
    let Some(s) = pairing::status(id, &caller.actor()) else {
        return refusal("404 Not Found", "no_such_code", "no pairing code with that id is yours to watch");
    };
    let mut body = json!({
        "ok": true,
        "codeId": s.code_id,
        "state": s.state.as_wire(),
        "user": s.username,
        "expiresAt": s.expires_at.to_rfc3339(),
        "deviceName": Value::Null,
        "sessionId": Value::Null,
    });
    if let pairing::CodeState::Paired { device_name, session_id } = &s.state {
        body["deviceName"] = json!(device_name);
        body["sessionId"] = json!(session_id);
    }
    CliResponse::ok_json(body.to_string())
}

/// `POST /cli/auth/device/pair/check {code}` (Public): what a still-valid
/// code would pair as, WITHOUT using it. Same refusals as a redeem; the
/// dispatcher throttles and audits failures exactly like a failed pair.
pub fn handle_pair_check(body: &[u8], host: Option<&str>) -> PairReply {
    let reply = |response: CliResponse, user: &str, outcome: &'static str| PairReply {
        response,
        user: user.to_string(),
        outcome,
        paired: None,
        redeem_ms: None,
    };
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return reply(r, "", "rejected"),
    };
    let Some(code) = text(&v, "code") else {
        return reply(usage("send {code}"), "", "rejected");
    };
    match pairing::check(code) {
        Ok(c) => {
            let body = json!({ "ok": true, "user": c.username, "host": host, "expiresInSecs": c.expires_in_secs });
            reply(CliResponse::ok_json(body.to_string()), &c.username, "ok")
        }
        Err(pairing::Refused::PasswordChangeRequired { username }) => {
            reply(password_change_required(&username), &username, "password_change_required")
        }
        Err(why) => reply(pair_invalid(), "", why.as_str()),
    }
}

/// What the dispatcher audits about a ticket attempt.
pub struct TicketReply {
    pub response: CliResponse,
    /// The username as sent (for the audit row only).
    pub user: String,
    pub outcome: &'static str,
}

/// `POST /cli/auth/device/password-ticket {username, password}` (Public).
/// `lock_ip` keys a Voice & Chat only login's lockout, as at sign-in.
///
/// - 200 `{ok, ticket, user, expiresAt, expiresInSecs, changePath}`;
/// - 401 `password_invalid`: a wrong password, or a name that can't have a
///   ticket (no such login, disabled, nothing to change). One answer;
/// - 423 `locked` with `retryAfterSecs` (and `Retry-After`): the name is
///   locked, which a name with no login gets the same way;
/// - 400 `usage`: no username or password.
pub fn handle_password_ticket(body: &[u8], lock_ip: Option<&str>) -> TicketReply {
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return TicketReply { response: r, user: String::new(), outcome: "rejected" },
    };
    let user = text(&v, "username").or_else(|| text(&v, "user")).unwrap_or("").to_string();
    // The password is taken as sent (no trim): it is checked, never stored.
    let password = v.get("password").and_then(Value::as_str).filter(|s| !s.is_empty() && !user.is_empty());
    let Some(password) = password else {
        return TicketReply {
            response: usage("send {username, password}: the temporary password the login was given"),
            user,
            outcome: "rejected",
        };
    };
    match k2_core::connect_password_ticket::issue(&user, password, lock_ip) {
        k2_core::connect_password_ticket::Issue::Ticket(t) => {
            let body = json!({
                "ok": true,
                "ticket": t.ticket,
                "user": t.username,
                "expiresAt": t.expires_at.to_rfc3339(),
                "expiresInSecs": k2_core::connect_password_ticket::TICKET_TTL_SECS,
                "changePath": "/cli/auth/change-password",
            });
            TicketReply { response: CliResponse::ok_json(body.to_string()), user, outcome: "ok" }
        }
        k2_core::connect_password_ticket::Issue::Locked { retry_after_secs } => TicketReply {
            response: CliResponse {
                status: "423 Locked",
                content_type: "application/json",
                body: json!({ "ok": false, "error": {
                    "code": "locked",
                    "hint": "too many wrong passwords for this login: try again later",
                    "retryAfterSecs": retry_after_secs,
                } })
                .to_string(),
            },
            user,
            outcome: "locked",
        },
        k2_core::connect_password_ticket::Issue::Refused => TicketReply {
            response: refusal(
                "401 Unauthorized",
                "password_invalid",
                "that username and temporary password don't match a login waiting for a new password. Check them; if the password was already changed, sign in or pair the phone as usual",
            ),
            user,
            outcome: "bad_creds",
        },
    }
}

/// The answer for a browser-shaped request on the ticket route.
pub fn ticket_browser_refused() -> CliResponse {
    refusal(
        "403 Forbidden",
        "device_pairing_not_from_browser",
        &format!("this step is for the {} Companion app, not a web page", k2_core::brand::PRODUCT_NAME),
    )
}

/// A device name as plain, single-line Markdown-safe text for a notice
/// (F7): Markdown/HTML punctuation escaped with a backslash.
pub fn notice_safe(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        if "\\`*_{}[]()<>#+-.!|~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// F1: tell the person and the owner a phone was paired.
pub fn notify_paired(username: &str, device_name: &str, minted_by: &str) {
    // The title is plain text (already free of control/bidi characters);
    // only the Markdown body escapes the name.
    let title = format!("Phone \"{device_name}\" paired for {username}");
    let name = notice_safe(device_name);
    let body = format!(
        "A phone named \"{name}\" was paired to the login **{username}** (code made by {minted_by}).\n\n\
         Not you? Revoke it: Settings → Network → Companion → Paired phones, or `{CLI_NAME} users phones` then `{CLI_NAME} users unpair-phone <id>`. \
         Changing the login's password also ends every phone paired to it."
    );
    if let Err(e) = crate::feedback_routes::file_people_notice(
        k2_core::db::AUDIT_SENTINEL_IDS[0],
        crate::feedback_routes::SECURITY_NOTICE_FROM,
        &title,
        &body,
        &[username.to_string()],
    ) {
        k2_core::log_debug!("[pairing] paired notice for {username}: {e}");
    }
}

/// 0.47.1 (login-as-device-v1): tell the person and the owner a phone
/// signed in with the login's password, as [`notify_paired`] does for a
/// pairing: the phone's name and when (UTC).
pub fn notify_signed_in_as_phone(username: &str, device_name: &str, at: chrono::DateTime<chrono::Utc>) {
    let (title, body) = signed_in_as_phone_notice(username, device_name, at);
    if let Err(e) = crate::feedback_routes::file_people_notice(
        k2_core::db::AUDIT_SENTINEL_IDS[0],
        "k2-security",
        &title,
        &body,
        &[username.to_string()],
    ) {
        k2_core::log_debug!("[pairing] phone sign-in notice for {username}: {e}");
    }
}

/// The title and Markdown body of [`notify_signed_in_as_phone`]'s notice.
pub fn signed_in_as_phone_notice(username: &str, device_name: &str, at: chrono::DateTime<chrono::Utc>) -> (String, String) {
    let when = at.format("%Y-%m-%d %H:%M UTC");
    // The title is plain text (the name is already free of control/bidi
    // characters); only the Markdown body escapes the name.
    let title = format!("Phone \"{device_name}\" signed in to {username}");
    let name = notice_safe(device_name);
    let body = format!(
        "A phone named \"{name}\" signed in to the login **{username}** with its password at {when}.\n\n\
         Not you? Revoke it: Settings → Network → Companion → Paired phones, or `{CLI_NAME} users phones` then `{CLI_NAME} users unpair-phone <id>`, \
         and change the login's password (that also ends every phone signed in or paired to it)."
    );
    (title, body)
}

/// The person and phone name a successful device login's answer carries
/// (`username`, `device.name`), for [`notify_signed_in_as_phone`]. `None`
/// for anything else.
pub fn device_login_notice_target(status: &str, body: &str) -> Option<(String, String)> {
    if !status.starts_with("200") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let user = v.get("username")?.as_str()?.to_string();
    let name = v.get("device")?.get("name")?.as_str()?.to_string();
    Some((user, name))
}

/// `GET /cli/auth/devices`. `current` = the caller's own session id (to
/// mark "this phone").
pub fn handle_devices(caller: &Caller, current: Option<&str>, mine: bool) -> CliResponse {
    let target = pair_target(caller, None);
    let mut pair_as = match &target {
        Ok(user) => json!({
            "user": user,
            "source": if caller.login().is_some() { "self" } else { "owner-linked" },
            "needsPassword": caller.login().is_some(),
        }),
        Err(r) => {
            let err: Value = serde_json::from_str(&r.body).unwrap_or(Value::Null);
            json!({ "user": Value::Null, "needsPassword": caller.login().is_some(), "error": err["error"].clone() })
        }
    };
    // 0.47.0, as in 0.46.19: the owner token pairs a phone
    // for any login with no extra check (`needsConfirm` false for a client
    // that still reads it).
    pair_as["needsConfirm"] = json!(false);
    // `mine=1` (the profile modal): only the phones of the login a new code
    // from this caller pairs as (a login: itself; the owner token: its
    // linked login, or none).
    let listed = if mine {
        match &target {
            Ok(user) => connect_users::device_sessions(Some(user)),
            Err(_) => Ok(Vec::new()),
        }
    } else {
        connect_users::device_sessions(if caller.sees_everyone() { None } else { caller.login() })
    };
    match listed {
        Ok(list) => {
            let devices: Vec<Value> = list
                .iter()
                .map(|d| {
                    json!({
                        "id": d.id,
                        "username": d.username,
                        "deviceId": d.device_id,
                        "name": d.name,
                        "createdAt": d.created_at,
                        "expiresAt": d.expires_at,
                        "maxExpiresAt": d.max_expires_at,
                        "pairedBy": d.paired_by,
                        "pairedWithPresence": d.paired_with_presence,
                        // Home chat, calls and remote desktop refuse it
                        // until it pairs again from the person's own sign-in.
                        "pairAgain": !d.paired_with_presence,
                        // 0.46.20: kept automatically at the update.
                        "grandfathered": d.grandfathered,
                        "lastUsedAt": d.last_used_at,
                        "current": current == Some(d.id.as_str()),
                    })
                })
                .collect();
            CliResponse::ok_json(json!({ "ok": true, "devices": devices, "pairAs": pair_as }).to_string())
        }
        Err(e) => CliResponse::internal_error(e),
    }
}

/// `POST /cli/auth/device/revoke {id}`. Returns the response and the
/// person whose phone ended (for the audit line).
pub fn handle_revoke(caller: &Caller, body: &[u8]) -> (CliResponse, Option<String>) {
    let v = match json_body(body) {
        Ok(v) => v,
        Err(r) => return (r, None),
    };
    let Some(id) = text(&v, "id") else {
        return (usage("send {id} (from GET /cli/auth/devices)"), None);
    };
    let only = if caller.sees_everyone() { None } else { caller.login() };
    match connect_users::revoke_device_session(id, only) {
        Ok(Some(user)) => (
            CliResponse::ok_json(json!({ "ok": true, "revoked": id, "username": user }).to_string()),
            Some(user),
        ),
        Ok(None) => (
            refusal("404 Not Found", "no_such_device", "no paired phone with that id is yours to end"),
            None,
        ),
        Err(e) => (CliResponse::internal_error(e), None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timing_line_holds_the_outcome_and_milliseconds_only() {
        let line = pair_timing_line("ok", Some(0.4567), 3.21);
        assert_eq!(
            line,
            "[pairing] side=daemon PAIR_SUMMARY route=/cli/auth/device/pair outcome=ok redeem_ms=0.457 total_ms=3.210"
        );
        assert!(pair_timing_line("rejected", None, 1.0).contains("redeem_ms=-"));
    }

    #[test]
    fn a_finished_code_becomes_a_frame_for_its_minter() {
        let at = chrono::Utc::now();
        let paired = pairing::CodeStatus {
            code_id: "pc_1".into(),
            username: "ada".into(),
            minted_by: "owner-token".into(),
            expires_at: at,
            state: pairing::CodeState::Paired { device_name: "iPad".into(), session_id: "s-1".into() },
        };
        let ev = code_event(&paired);
        assert_eq!(ev.person(), Some("owner"), "the owner token's frames go to the owner person");
        let v: Value = serde_json::to_value(&ev).expect("ser");
        assert_eq!(
            v,
            json!({ "kind": "pair_code_changed", "codeId": "pc_1", "state": "paired", "user": "ada", "deviceName": "iPad", "sessionId": "s-1" })
        );
        let expired = pairing::CodeStatus { state: pairing::CodeState::Expired, ..paired };
        let v: Value = serde_json::to_value(code_event(&expired)).expect("ser");
        assert_eq!((v["state"].clone(), v["deviceName"].clone(), v["sessionId"].clone()), (json!("expired"), Value::Null, Value::Null));
    }

    /// 0.47.0, as in 0.46.19: the owner token pairs a phone
    /// for any login it names, with no check; with none named, its own
    /// linked login. A paired phone never waits to be kept. Bite: put back
    /// 0.46.20's `own_sign_in_required` for a named login → this fails.
    #[test]
    fn the_owner_token_pairs_a_phone_for_any_login_with_no_check() {
        crate::test_support::with_temp_home(|| {
            connect_users::add_user("own_admin", "password123").expect("add");
            connect_users::set_role("own_admin", connect_users::Role::Admin).expect("admin");
            connect_users::add_user("own_other", "password123").expect("add");
            connect_users::set_role("own_other", connect_users::Role::Owner).expect("owner");
            connect_users::add_user("own_member", "password123").expect("add");
            // Nothing linked and nothing named: no login to pair as.
            assert!(pair_target(&Caller::OwnerToken, None).expect_err("none linked").body.contains("owner_login_not_linked"));
            for other in ["own_admin", "own_other", "own_member"] {
                assert_eq!(pair_target(&Caller::OwnerToken, Some(other)).unwrap_or_else(|r| panic!("{other}: {}", r.body)), other);
            }
            k2_core::app_settings::update(json!({ "ownerAccounts": ["own_admin"] })).expect("link");
            assert_eq!(pair_target(&Caller::OwnerToken, None).unwrap_or_else(|r| panic!("linked: {}", r.body)), "own_admin");
            // The pairing answer asks for no confirm.
            let v: Value = serde_json::from_str(&handle_devices(&Caller::OwnerToken, None, false).body).expect("json");
            assert_eq!(v["pairAs"]["needsConfirm"], json!(false), "{v}");
            // A phone paired from the owner token (no person's check) works:
            // nothing waits for the owner's Keep.
            let epoch = connect_users::live_user_epoch("own_member").expect("live");
            let tok = connect_users::create_device_session("own_member", epoch, "dev-x", "Phone", "owner-token", false).expect("phone");
            assert!(!connect_users::device_session_needs_own_pairing(&tok));
        });
    }

    #[test]
    fn notice_names_are_escaped() {
        assert_eq!(notice_safe("[x](http://e)"), "\\[x\\]\\(http://e\\)");
        assert_eq!(notice_safe("Rosita's iPhone"), "Rosita's iPhone");
        assert_eq!(notice_safe("<img>"), "\\<img\\>");
    }

    /// 0.47.1: a phone's password sign-in notice names the phone, the login
    /// and the time, and the body escapes the name.
    #[test]
    fn a_phone_sign_in_notice_names_the_phone_and_the_time() {
        let at = chrono::DateTime::parse_from_rfc3339("2026-12-04T09:07:30Z").expect("time").with_timezone(&chrono::Utc);
        let (title, body) = signed_in_as_phone_notice("oona", "Oona's [Pixel]", at);
        assert_eq!(title, "Phone \"Oona's [Pixel]\" signed in to oona");
        assert!(body.starts_with("A phone named \"Oona's \\[Pixel\\]\" signed in to the login **oona** with its password at 2026-12-04 09:07 UTC.\n\n"), "{body}");
        assert!(body.contains("unpair-phone"), "{body}");
        // Only a successful device login's answer names someone to tell.
        let ok = r#"{"ok":true,"username":"oona","device":{"sessionId":"s","id":"i","name":"Oona's Pixel"}}"#;
        assert_eq!(device_login_notice_target("200 OK", ok), Some(("oona".to_string(), "Oona's Pixel".to_string())));
        assert_eq!(device_login_notice_target("401 Unauthorized", ok), None);
        assert_eq!(device_login_notice_target("200 OK", r#"{"username":"oona","token":"t"}"#), None, "a password login");
    }

    #[test]
    fn a_login_of_any_role_mints_only_for_itself() {
        for owner_role in [false, true] {
            let me = Caller::Login { username: "ada".into(), owner_role };
            match pair_target(&me, Some("bob")) {
                Err(r) => assert!(r.body.contains("own_sign_in_required"), "{}", r.body),
                Ok(t) => panic!("a login minted for {t}"),
            }
            for asked in [Some("ADA"), None] {
                match pair_target(&me, asked) {
                    Ok(t) => assert_eq!(t, "ada"),
                    Err(r) => panic!("self refused: {}", r.body),
                }
            }
        }
    }

    /// The one mint path (`mint_response_for` → `pairing::mint_from`): a
    /// route's code is made after the person's own check, so the phone it
    /// pairs keeps `with_presence`; one minted from another brand's app's
    /// session is marked with that brand too (cross-brand sign-in), and both
    /// facts ride the same code.
    #[test]
    fn a_route_code_pairs_with_the_persons_check_and_keeps_the_other_brand_mark() {
        crate::test_support::with_temp_home(|| {
            connect_users::add_user("rpair", "password1").expect("add");
            for (other, device) in [(None, "dev-rp-1"), (Some("xy"), "dev-rp-2")] {
                let r = mint_response_for("rpair", "user:rpair", None, other);
                assert_eq!(r.status, "200 OK", "{}", r.body);
                let v: Value = serde_json::from_str(&r.body).expect("json");
                let code = v["code"].as_str().expect("code").to_string();
                let paired = pairing::redeem(&code, device, "Phone").expect("store").expect("paired");
                assert!(paired.with_presence, "{other:?}: a route's code is made with the person's own check");
                assert_eq!(connect_users::session_other_app(&paired.token).as_deref(), other, "{other:?}");
            }
        });
    }
}
