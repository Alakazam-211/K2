//! `POST /cli/k5-handover/arm` and `GET /cli/k5-handover/status` (PRD
//! 6.2, M1; 6.3; 6.8).
//!
//! Arm is a person's step. The owner token gets a caller this far (agent
//! passports and Connect logins are refused before the handler), but the
//! token alone is not enough: any same-user program can read it on a Mac.
//! So inside the handler, before anything is read, the daemon asks the
//! person at this computer:
//! - a Mac: LocalAuthentication (Touch ID or the login password, on a sheet
//!   macOS draws for K2's daemon), with [`ARM_REASON`];
//! - Windows: Windows Hello or the Windows credential prompt. Nothing is
//!   served on Windows; this only records that the person confirmed.
//!
//! There is no token-only path, no phone answer, no setting to skip it. A
//! cancel, a wrong answer or no answer: nothing is armed or read
//! (`local-auth-cancelled` / `local-auth-unavailable`, audited).
//!
//! On a Mac a confirmed arm opens `<home>/.k2/run/k5-handover.sock` for 15
//! minutes (`k5_bridge::serve`), with core dumps off until it closes.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;

use crate::cli_response::CliResponse;
use k2_core::k5_bridge::records::{read_serve_record, write_serve_record, ServeRecord};
use k2_core::k5_bridge::AUDIT_REFUSED;

/// The person check's words (K2 Design: macOS shows "<app> is trying to
/// <reason>", so it starts with a verb).
pub const ARM_REASON: &str = "hand your server list, sign-ins, K2 Connect sign-in and vault key to K5, once. K5 then gives your vault a new key";

/// The routes.
pub const ARM_ROUTE: &str = "/cli/k5-handover/arm";
pub const STATUS_ROUTE: &str = "/cli/k5-handover/status";

/// Whether `path` is one of these routes.
pub fn is_route(path: &str) -> bool {
    path == ARM_ROUTE || path == STATUS_ROUTE
}

/// The person's answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Person {
    Confirmed,
    /// Cancel, a wrong password, Deny.
    Declined(String),
    /// No one can answer at this computer now.
    Unavailable(String),
}

/// Asks the person at this computer.
pub trait PersonCheck {
    fn ask(&self, reason: &str) -> Person;
}

/// What arming needs (the real one in [`route`]; fakes in tests).
pub struct Env<'a> {
    pub person: &'a dyn PersonCheck,
    /// The daemon's K2 home.
    pub k2_home: PathBuf,
    /// The user record's K2 home (`<home>/.k2`).
    pub real_k2_home: Option<PathBuf>,
    /// Whether this system serves (a Mac).
    pub serves: bool,
    /// Open the socket and start serving for `k5_app`; `expiresAt`.
    pub start: &'a dyn Fn(&Path) -> Result<u64, String>,
    /// Audit a refusal: (reason, detail).
    pub audit: &'a dyn Fn(&str, &str),
    /// Now, unix seconds.
    pub now: u64,
}

fn json_error(status: &'static str, code: &str, message: &str) -> CliResponse {
    CliResponse { status, content_type: "application/json", body: json!({"error": code, "message": message}).to_string() }
}

fn same_place(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

/// The arm, over [`Env`].
pub fn arm(env: &Env, body: &[u8]) -> CliResponse {
    if armed_now(env.now).is_some() {
        return json_error("409 Conflict", "already-armed", "a handover is already waiting");
    }
    let rec = match read_serve_record(&env.k2_home) {
        Ok(r) => r,
        Err(e) => return json_error("409 Conflict", "serve-record-unreadable", &e),
    };
    if rec.as_ref().is_some_and(ServeRecord::stored) {
        return json_error("409 Conflict", "already-handed-over", "this computer already handed over to K5");
    }
    let k5_app = if env.serves {
        let v: serde_json::Value = match serde_json::from_slice(body) {
            Ok(v) => v,
            Err(_) => return CliResponse::bad_request("the body must be JSON: {\"k5App\": \"/Applications/K5.app\"}"),
        };
        let Some(p) = v.get("k5App").and_then(|p| p.as_str()).map(PathBuf::from) else {
            return CliResponse::bad_request("k5App is required");
        };
        if !p.is_absolute() || p.extension().and_then(|e| e.to_str()) != Some("app") || !p.is_dir() {
            return CliResponse::bad_request("k5App must be the absolute path of K5.app");
        }
        // The socket lives in the user record's home; this daemon must be
        // the one on that home.
        match &env.real_k2_home {
            Some(real) if same_place(real, &env.k2_home) => {}
            _ => return json_error("409 Conflict", "not-the-home", "this daemon doesn't run on this user's own home"),
        }
        Some(p)
    } else {
        None
    };
    // One arm at a time, the person's step included (a second request
    // while the first sheet is up is refused, not a second sheet).
    let Some(_one) = OneArm::take() else {
        return json_error("409 Conflict", "already-armed", "a handover confirm is already waiting");
    };
    // The person's step, before anything is read.
    let answer = env.person.ask(ARM_REASON);
    let mut rec = rec.unwrap_or(ServeRecord { v: 1, ..Default::default() });
    let refused = match answer {
        Person::Confirmed => None,
        Person::Declined(why) => Some(("local-auth-cancelled", why)),
        Person::Unavailable(why) => Some(("local-auth-unavailable", why)),
    };
    if let Some((code, why)) = refused {
        (env.audit)(code, &why);
        rec.local_auth = Some(format!("not confirmed: {why}"));
        let _ = write_serve_record(&env.k2_home, &rec);
        return json_error("403 Forbidden", code, "Not confirmed, so nothing was handed over.");
    }
    rec.armed_at = Some(env.now);
    rec.local_auth = Some("approved".into());
    let _ = write_serve_record(&env.k2_home, &rec);
    let Some(k5_app) = k5_app else {
        // Windows: the person confirmed; nothing is served here.
        return CliResponse::ok_json(json!({"armed": false, "confirmed": true}).to_string());
    };
    match (env.start)(&k5_app) {
        Ok(expires_at) => CliResponse::ok_json(json!({"armed": true, "expiresAt": expires_at}).to_string()),
        Err(e) => {
            (env.audit)("arm-failed", &e);
            json_error("500 Internal Server Error", "arm-failed", &e)
        }
    }
}

/// Held while an arm request runs (from the person's step to the socket
/// being open), so two requests never arm twice.
struct OneArm;

static ARMING: AtomicBool = AtomicBool::new(false);

impl OneArm {
    fn take() -> Option<OneArm> {
        ARMING.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).ok().map(|_| OneArm)
    }
}

impl Drop for OneArm {
    fn drop(&mut self) {
        ARMING.store(false, Ordering::SeqCst);
    }
}

/// A live arm.
struct Live {
    expires_at: u64,
    stop: Arc<AtomicBool>,
}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);

fn armed_now(now: u64) -> Option<u64> {
    let g = LIVE.lock().unwrap_or_else(|p| p.into_inner());
    g.as_ref().filter(|l| l.expires_at > now && !l.stop.load(Ordering::SeqCst)).map(|l| l.expires_at)
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The status, for the app's 4b screen.
pub fn status(k2_home: &Path) -> CliResponse {
    let expires = armed_now(now_secs());
    let rec = read_serve_record(k2_home).ok().flatten();
    let served = rec.as_ref().is_some_and(|r| r.served_at.is_some());
    let ack = rec.as_ref().and_then(|r| r.ack.clone());
    CliResponse::ok_json(json!({"armed": expires.is_some(), "expiresAt": expires, "served": served, "ack": ack}).to_string())
}

/// Audit a refusal into the vault's own chain (names only).
pub fn audit_refused(code: &str, detail: &str) {
    let action = format!("{AUDIT_REFUSED}:{code}");
    let detail: String = detail.chars().filter(|c| !c.is_control()).take(200).collect();
    match crate::vault::get() {
        Ok(v) => {
            if let Err(e) = v.audit_note(&action, &k2_vault::policy::Actor::System("k5-handover".into()), &detail) {
                eprintln!("[k5-handover] couldn't write {action} to the vault audit: {}", e.hint);
            }
        }
        Err(_) => eprintln!("[k5-handover] {action} ({detail}); the vault is closed, so it isn't in its audit"),
    }
}

/// The real person check.
struct RealPerson;

impl PersonCheck for RealPerson {
    #[allow(unreachable_code)]
    fn ask(&self, reason: &str) -> Person {
        #[cfg(target_os = "macos")]
        {
            return match crate::vault::local_auth::ask(reason) {
                crate::vault::local_auth::Answer::Approved => Person::Confirmed,
                crate::vault::local_auth::Answer::Declined(h) => Person::Declined(h),
                crate::vault::local_auth::Answer::Unavailable(h) => Person::Unavailable(h),
            };
        }
        #[cfg(windows)]
        {
            return match crate::vault::windows_presence::confirm(reason) {
                crate::vault::windows_presence::Answer::Approved => Person::Confirmed,
                crate::vault::windows_presence::Answer::Declined(h) => Person::Declined(h),
                crate::vault::windows_presence::Answer::Unavailable(h) => Person::Unavailable(h),
            };
        }
        let _ = reason;
        Person::Unavailable("no person check on this system".into())
    }
}

/// The dispatcher's arm: the owner token (agent passports and Connect
/// logins get 403), the body, then [`route`] on a worker thread (the person
/// check blocks up to two minutes).
pub async fn serve_http(stream: &mut tokio::net::TcpStream, buf: &mut [u8], query: &str, owner_token: &str, is_post: bool, path: &str) {
    use tokio::io::AsyncReadExt;
    if !crate::routes::http::require_owner(stream, buf, query, owner_token).await {
        return;
    }
    let body = if is_post {
        crate::routes::http::read_post_body(stream, buf).await
    } else {
        let _ = stream.read(buf).await;
        Vec::new()
    };
    let p = path.to_string();
    let resp = tokio::task::spawn_blocking(move || route(&p, is_post, &body))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, resp.status, resp.content_type, &resp.body).await;
}

/// The route (the owner token already checked).
pub fn route(path: &str, is_post: bool, body: &[u8]) -> CliResponse {
    let k2_home = k2_core::paths::k2_home();
    if path == STATUS_ROUTE {
        if is_post {
            return CliResponse::method_not_allowed();
        }
        return status(&k2_home);
    }
    if !is_post {
        return CliResponse::method_not_allowed();
    }
    if !cfg!(any(target_os = "macos", windows)) {
        return json_error("404 Not Found", "no-handover-here", "this system has no handover to K5 (K5 takes over from its own app)");
    }
    let start = |k5_app: &Path| start_serving(k5_app);
    let env = Env {
        person: &RealPerson,
        k2_home,
        real_k2_home: k2_core::k5_bridge::real_home::real_k2_home(),
        serves: cfg!(target_os = "macos"),
        start: &start,
        audit: &audit_refused,
        now: now_secs(),
    };
    arm(&env, body)
}

#[cfg(target_os = "macos")]
fn start_serving(k5_app: &Path) -> Result<u64, String> {
    use k2_core::k5_bridge::serve::{serve_until, Arm, Deps, Event};
    use k2_core::k5_bridge::{run_dir, RUN_DIR, SOCKET_NAME};

    let floor = super::floor::current()?;
    // SAFETY: getuid has no preconditions.
    let uid = unsafe { libc::getuid() };
    let k2_home = k2_core::paths::k2_home();
    let (listener, sock_path) = run_dir::bind_socket(&k2_home.join(RUN_DIR), SOCKET_NAME, uid)?;
    let old_core = core_dumps_off();
    let expires_at = now_secs() + k2_core::k5_bridge::ARM_SECONDS;
    let stop = Arc::new(AtomicBool::new(false));
    *LIVE.lock().unwrap_or_else(|p| p.into_inner()) = Some(Live { expires_at, stop: stop.clone() });
    let k5_app = k5_app.to_path_buf();
    std::thread::Builder::new()
        .name("k5-handover".into())
        .spawn(move || {
            let read_connect = |buf: &mut k2_core::k5_bridge::secret_buf::SecretBuf| -> Result<Option<std::ops::Range<usize>>, String> {
                use k2_core::tunnel::lease::{item_write_options, ACCOUNT_KEYCHAIN_SERVICE, ACCOUNT_SESSION_BLOB_KEY};
                match k2_core::macos_keychain::read_k2_owned(ACCOUNT_KEYCHAIN_SERVICE, ACCOUNT_SESSION_BLOB_KEY, &item_write_options()) {
                    Ok(k2_core::macos_keychain::K2Read::Missing) => Ok(None),
                    Ok(k2_core::macos_keychain::K2Read::Value(mut b)) | Ok(k2_core::macos_keychain::K2Read::Repaired(mut b)) => {
                        let r = buf.push(&b).map_err(|e| e.to_string());
                        zeroize::Zeroize::zeroize(&mut b);
                        r.map(Some)
                    }
                    Err(e) => Err(format!("the K2 Connect sign-in can't be read without a prompt ({e})")),
                }
            };
            let random32 = |b: &mut [u8; 32]| getrandom::getrandom(b).map_err(|e| e.to_string());
            let record = |e: Event| record_event(&k2_core::paths::k2_home(), e);
            let deps = Deps {
                inspector: &k2_core::k5_bridge::mac::code::MacInspector,
                keychain: &k2_core::k5_bridge::mac::keychain::MacKeychain,
                own_uid: uid,
                floor,
                k5_app,
                from_version: env!("CARGO_PKG_VERSION").to_string(),
                vault_service: k2_core::brand::ids::KEYCHAIN_VAULT.to_string(),
                connect_service: k2_core::tunnel::lease::ACCOUNT_KEYCHAIN_SERVICE.to_string(),
                read_connect: &read_connect,
                random32: &random32,
                audit_refused: &audit_refused,
                record: &record,
            };
            let mut arm = Arm::new();
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(k2_core::k5_bridge::ARM_SECONDS);
            let end = serve_until(&listener, &deps, &mut arm, deadline, &stop);
            eprintln!("[k5-handover] the arm ended: {end:?}");
            drop(listener);
            let _ = std::fs::remove_file(&sock_path);
            stop.store(true, Ordering::SeqCst);
            *LIVE.lock().unwrap_or_else(|p| p.into_inner()) = None;
            core_dumps_restore(old_core);
        })
        .map_err(|e| format!("can't start the handover thread ({e})"))?;
    Ok(expires_at)
}

#[cfg(not(target_os = "macos"))]
fn start_serving(_k5_app: &Path) -> Result<u64, String> {
    Err("only a Mac serves the handover".into())
}

/// Write a serve event into the serve record (the serve is macOS-only).
#[cfg(target_os = "macos")]
pub fn record_event(k2_home: &Path, e: k2_core::k5_bridge::serve::Event) {
    use k2_core::k5_bridge::serve::Event;
    let mut rec = read_serve_record(k2_home).ok().flatten().unwrap_or(ServeRecord { v: 1, ..Default::default() });
    match e {
        Event::Serving { peer_identifier, peer_version, peer_cdhash, items, counts, frozen_session_sha256 } => {
            rec.peer_identifier = Some(peer_identifier);
            rec.peer_version = Some(peer_version);
            rec.peer_cdhash = Some(peer_cdhash);
            rec.items = items;
            rec.counts = counts.as_object().cloned().unwrap_or_default();
            rec.served_at = Some(now_secs());
            rec.frozen_session_sha256 = frozen_session_sha256;
            rec.ack = None;
            rec.ack_reason = None;
        }
        Event::Ack { result, reason } => {
            rec.ack = Some(result);
            rec.ack_reason = reason;
        }
    }
    if let Err(err) = write_serve_record(k2_home, &rec) {
        eprintln!("[k5-handover] couldn't write the serve record: {err}");
    }
}

#[cfg(target_os = "macos")]
fn core_dumps_off() -> Option<libc::rlimit> {
    let mut old = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: valid out pointer; then a valid limit.
    unsafe {
        if libc::getrlimit(libc::RLIMIT_CORE, &mut old) != 0 {
            return None;
        }
        let zero = libc::rlimit { rlim_cur: 0, rlim_max: old.rlim_max };
        libc::setrlimit(libc::RLIMIT_CORE, &zero);
    }
    Some(old)
}

#[cfg(target_os = "macos")]
fn core_dumps_restore(old: Option<libc::rlimit>) {
    if let Some(old) = old {
        // SAFETY: a limit read from this process.
        unsafe {
            libc::setrlimit(libc::RLIMIT_CORE, &old);
        }
    }
}

#[cfg(test)]
#[path = "arm_tests.rs"]
mod tests;
