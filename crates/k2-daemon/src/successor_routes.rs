//! `/cli/successor`: the successor signal (Rosson 2026-11-17). K5 ships as
//! a NEW app (a new bundle id, a separate download), not an in-place update
//! of K2. A K2 release may say so with a signed `successor` block in its
//! update manifests; the format and every check are in
//! `k2_release_keys::successor` (crates/k2-release-keys/src/successor.rs).
//! The shape and this route are K2 Onboarding's, who builds the UI on it.
//!
//! | Method | Path | Answer |
//! |---|---|---|
//! | GET  | `/cli/successor`      | the status below; never fetches |
//! | POST | `/cli/successor/hide` | the status (this person's `hidden` set) |
//! | POST | `/cli/successor/show` | the status (this person's `hidden` cleared) |
//!
//! Status: `{offered, name, version, whyUrl, ready: {keychainShared,
//! carryExported}, k5Installed, takenOver, hidden, reason, headless,
//! installKind, target}`. `name`, `version` and `whyUrl` are null when no
//! verified block is known.
//!
//! **Where the block comes from.** Every real fetch of `daemon-latest.json`
//! (`update/check`, `update/start`, the daily background refresh) hands the
//! manifest to [`record_from_manifest`]. A block signed by a trusted update
//! key is kept in `~/.k2/update/successor.json` (and re-verified each time
//! it is read, so an edit to that file shows nothing); a refused block is
//! logged and dropped, as is a manifest without one. A change emits
//! `successor_changed` to every socket.
//!
//! **Offered.** A verified block, on the app's bundled daemon
//! (`installKind: "bundled-app"`), with a `platforms` entry for this build's
//! target, past `notBefore`, and this build at or above `minFrom`.
//! Headless daemons (standalone, package) are never offered it: a server
//! has no app identity and stays an in-place update to 0.47; `headless:
//! true` tells `k2 update` to print one line saying where the new product
//! is. `reason` says why not (`none`, `headless`, `no_platform`, `not_yet`,
//! `below_min_from`), or `offered`.
//!
//! **Hide / show.** Per person, like the setup checklist: the owner token
//! and the logins the owner linked are one person. Persisted in
//! `~/.k2/update/successor-hidden.json`; each emits `successor_changed` to
//! that person's sockets. A caller that is no person (none reach the GET
//! today: agents aren't on the allowlist) reads `hidden: false`.

use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;

use k2_release_keys::{Successor, SuccessorCheck, TrustedKey};
use serde_json::{json, Value};

use crate::cli_response::CliResponse;
use crate::homes_routes::PersonRefusal;
use crate::notify_routes::Actor;
use crate::session_events::SessionEvent;

pub const STATUS_PATH: &str = "/cli/successor";
pub const HIDE_PATH: &str = "/cli/successor/hide";
pub const SHOW_PATH: &str = "/cli/successor/show";

pub fn is_route(path: &str) -> bool {
    matches!(path, STATUS_PATH | HIDE_PATH | SHOW_PATH)
}

pub fn is_post_only(path: &str) -> bool {
    matches!(path, HIDE_PATH | SHOW_PATH)
}

/// One lock for both files (read-modify-write of the hidden list, and the
/// record's compare-and-store).
fn lock() -> std::sync::MutexGuard<'static, ()> {
    static L: StdMutex<()> = StdMutex::new(());
    L.lock().unwrap_or_else(|p| p.into_inner())
}

fn record_path() -> PathBuf {
    k2_core::paths::k2_home().join("update").join("successor.json")
}

fn hidden_path() -> PathBuf {
    k2_core::paths::k2_home().join("update").join("successor-hidden.json")
}

fn write_atomic(path: &Path, body: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

// ─────────────────────────────────────────────────────────────────────
// The record: the last manifest's verified block
// ─────────────────────────────────────────────────────────────────────

/// Every real `daemon-latest.json` fetch: keep a verified block, drop a
/// refused or missing one, and tell every socket when that changed. A
/// verified block's `minReceiver` goes to the handover floor (raised, never
/// lowered; handover v2.1 V5).
pub fn record_from_manifest(raw: &Value) {
    let _g = lock();
    if record_with_floor(k2_release_keys::UPDATER_KEYS, raw, &record_path(), &mut accept_min_receiver) {
        let _ = crate::session_events::emit(SessionEvent::SuccessorChanged { person: None });
    }
}

/// [`record_from_manifest`] for a fetched manifest's bytes (not JSON:
/// nothing to record).
pub fn record_from_manifest_bytes(bytes: &[u8]) {
    if let Ok(raw) = serde_json::from_slice::<Value>(bytes) {
        record_from_manifest(&raw);
    }
}

/// The floor K2 holds K5's handover helper to: only the brand that serves
/// the handover keeps one (`cfg(k2_bridge_serve)`).
#[cfg(k2_bridge_serve)]
fn accept_min_receiver(min_receiver: &str) -> Result<(), String> {
    let floor = crate::k5_handover::floor::accept(min_receiver)?;
    k2_core::log_debug!("[daemon/successor] the handover floor is {floor} (the block names {min_receiver})");
    Ok(())
}

#[cfg(not(k2_bridge_serve))]
fn accept_min_receiver(_min_receiver: &str) -> Result<(), String> {
    Ok(())
}

/// [`record_from_manifest`] with explicit keys and file (tests), and no
/// floor. Returns true when what the file holds changed.
pub fn record_with(keys: &[TrustedKey], raw: &Value, path: &Path) -> bool {
    record_with_floor(keys, raw, path, &mut |_| Ok(()))
}

/// [`record_with`], handing a verified block's `minReceiver` to `floor`
/// on every fetch (the same block again is a no-op there). Only a block
/// that verified reaches it: a refused, tampered or edited one never does,
/// and a floor that fails to store is logged and changes nothing else.
pub fn record_with_floor(
    keys: &[TrustedKey],
    raw: &Value,
    path: &Path,
    floor: &mut dyn FnMut(&str) -> Result<(), String>,
) -> bool {
    let before = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
    let after = match k2_release_keys::check_successor_with(keys, raw, k2_release_keys::SUCCESSOR_URL_ALLOW) {
        SuccessorCheck::Absent => None,
        SuccessorCheck::Refused(why) => {
            k2_core::log_debug!("[daemon/successor] REFUSED the manifest's successor block (nothing is shown): {why}");
            None
        }
        SuccessorCheck::Verified(s) => {
            k2_core::log_debug!(
                "[daemon/successor] verified successor {} {} (signed by {})",
                s.name,
                s.version,
                s.key_id
            );
            if let Some(m) = s.min_receiver.as_deref() {
                if let Err(e) = floor(m) {
                    k2_core::log_debug!("[daemon/successor] the handover floor didn't take minReceiver {m}: {e}");
                }
            }
            Some(json!({
                "manifestVersion": raw.get("version").and_then(Value::as_str).unwrap_or_default(),
                "block": raw.get("successor").cloned().unwrap_or(Value::Null),
            }))
        }
    };
    let same = match (&before, &after) {
        (Some(b), Some(a)) => b.get("manifestVersion") == a.get("manifestVersion") && b.get("block") == a.get("block"),
        (None, None) => true,
        _ => false,
    };
    if same {
        return false;
    }
    match &after {
        Some(a) => {
            if let Err(e) = write_atomic(path, a.to_string().as_bytes()) {
                k2_core::log_debug!("[daemon/successor] write {}: {e}", path.display());
            }
        }
        None => {
            let _ = std::fs::remove_file(path);
        }
    }
    true
}

/// The kept block, verified again (an edited file shows nothing).
pub fn load_with(keys: &[TrustedKey], path: &Path) -> Option<Successor> {
    let raw = std::fs::read(path).ok()?;
    let v: Value = serde_json::from_slice(&raw).ok()?;
    let version = v.get("manifestVersion").and_then(Value::as_str)?;
    let block = v.get("block")?;
    match k2_release_keys::verify_successor_block_with(keys, block, version, k2_release_keys::SUCCESSOR_URL_ALLOW) {
        Ok(s) => Some(s),
        Err(e) => {
            k2_core::log_debug!("[daemon/successor] REFUSED the kept successor block in {}: {e}", path.display());
            None
        }
    }
}

/// The verified successor this daemon knows of, if any. No network.
pub fn known() -> Option<Successor> {
    let _g = lock();
    load_with(k2_release_keys::UPDATER_KEYS, &record_path())
}

// ─────────────────────────────────────────────────────────────────────
// Hidden, per person
// ─────────────────────────────────────────────────────────────────────

fn hidden_people(path: &Path) -> Vec<String> {
    std::fs::read(path)
        .ok()
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        .and_then(|v| {
            v.get("people")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect())
        })
        .unwrap_or_default()
}

/// Set or clear `person`'s hide. Returns true when it changed.
pub fn set_hidden_at(path: &Path, person: &str, hidden: bool) -> std::io::Result<bool> {
    let mut people = hidden_people(path);
    let had = people.iter().any(|p| p == person);
    if had == hidden {
        return Ok(false);
    }
    if hidden {
        people.push(person.to_string());
        people.sort();
    } else {
        people.retain(|p| p != person);
    }
    write_atomic(path, json!({ "people": people }).to_string().as_bytes())?;
    Ok(true)
}

pub fn is_hidden_at(path: &Path, person: &str) -> bool {
    hidden_people(path).iter().any(|p| p == person)
}

// ─────────────────────────────────────────────────────────────────────
// Status
// ─────────────────────────────────────────────────────────────────────

/// Facts about this host the status needs (tests pass their own).
pub struct Host<'a> {
    pub install_kind: &'a str,
    pub running: &'a str,
    pub target: &'a str,
    pub now: i64,
}

/// The status body (pure).
pub fn status_json(s: Option<&Successor>, host: &Host<'_>, hidden: bool, k5_installed: bool) -> Value {
    let headless = host.install_kind != "bundled-app";
    let (offered, reason) = match s {
        None => (false, "none"),
        Some(_) if headless => (false, "headless"),
        Some(s) => {
            let o = s.offer(host.target, host.running, host.now);
            (o.offered(), o.code())
        }
    };
    json!({
        "offered": offered,
        "name": s.map(|s| s.name.clone()),
        "version": s.map(|s| s.version.clone()),
        "whyUrl": s.map(|s| s.why_url.clone()),
        // TODO(K2 Onboarding, the K2 → K5 bridge): the keychain share and
        // the carry export don't exist yet; both stay false until the bridge
        // reports them.
        "ready": { "keychainShared": false, "carryExported": false },
        "k5Installed": k5_installed,
        // TODO(K2 Onboarding, the bridge): set once K5 has taken over this
        // computer's daemon and data. Nothing can take over yet.
        "takenOver": false,
        "hidden": hidden,
        "reason": reason,
        "headless": headless,
        "installKind": host.install_kind,
        "target": host.target,
    })
}

/// Is the new app installed on this computer? macOS: `<name>.app` in
/// /Applications or ~/Applications whose Info.plist names the bundle id
/// (an XML or binary plist holds the id's ASCII bytes either way). Other
/// systems: false for now (TODO: Windows registry / Linux desktop entry,
/// when the new app ships there).
pub fn k5_installed(s: &Successor) -> bool {
    if !cfg!(target_os = "macos") {
        return false;
    }
    if s.name.is_empty() || s.name.contains('/') || s.name.contains("..") {
        return false;
    }
    let mut dirs = vec![PathBuf::from("/Applications")];
    if let Some(home) = std::env::var_os("HOME") {
        dirs.push(PathBuf::from(home).join("Applications"));
    }
    let id = s.bundle_id.as_bytes();
    dirs.iter().any(|d| {
        std::fs::read(d.join(format!("{}.app", s.name)).join("Contents").join("Info.plist"))
            .is_ok_and(|plist| plist.windows(id.len()).any(|w| w == id))
    })
}

fn status_for(person: Option<&str>) -> Value {
    let s = known();
    let target = k2_release_keys::this_target();
    let host = Host {
        install_kind: crate::boot_status::install_kind(),
        running: crate::update_routes::current_version(),
        target: &target,
        now: chrono::Utc::now().timestamp(),
    };
    let hidden = person.is_some_and(|p| {
        let _g = lock();
        is_hidden_at(&hidden_path(), p)
    });
    let installed = s.as_ref().is_some_and(k5_installed);
    status_json(s.as_ref(), &host, hidden, installed)
}

/// The summary `update/check` and `update/latest` carry: the status
/// without a person (`hidden` is a person's), or null with no block.
pub fn summary_json() -> Value {
    if known().is_none() {
        return Value::Null;
    }
    let mut v = status_for(None);
    if let Some(o) = v.as_object_mut() {
        o.remove("hidden");
    }
    v
}

fn error(status: &'static str, code: &str, hint: &str) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: json!({ "ok": false, "error": { "code": code, "hint": hint } }).to_string(),
    }
}

pub fn not_a_person() -> CliResponse {
    error(
        "403 Forbidden",
        "successor_person_only",
        "hiding the new-app notice is a person's choice: sign in with your own login",
    )
}

/// Handle one `/cli/successor*` request. `actor` is the resolved person
/// credential (the owner token or a Connect login), or `None`.
pub fn handle(is_post: bool, path: &str, actor: Option<&Actor>) -> CliResponse {
    if !is_route(path) {
        return CliResponse::not_found();
    }
    if is_post_only(path) != is_post {
        return CliResponse::method_not_allowed();
    }
    let person = match actor.map(crate::homes_routes::resolve_person) {
        None => None,
        Some(Ok(p)) => Some(p),
        Some(Err(PersonRefusal::Store(e))) => return error("500 Internal Server Error", "store", &e),
        Some(Err(_)) if is_post => return not_a_person(),
        Some(Err(_)) => None,
    };
    if is_post {
        let Some(p) = person.as_deref() else { return not_a_person() };
        let changed = {
            let _g = lock();
            set_hidden_at(&hidden_path(), p, path == HIDE_PATH)
        };
        match changed {
            Ok(true) => {
                let _ = crate::session_events::emit(SessionEvent::SuccessorChanged { person: Some(p.to_string()) });
            }
            Ok(false) => {}
            Err(e) => return error("500 Internal Server Error", "store", &e.to_string()),
        }
    }
    CliResponse::ok_json(status_for(person.as_deref()).to_string())
}

/// The dispatcher's arm for `/cli/successor*`. The person (for `hidden`)
/// comes from the credential like the setup checklist's: the owner token
/// or a Connect login; hide and show refuse anything else. The GET never
/// fetches. A GET to a POST route is 405 in the handler.
pub async fn serve(
    stream: &mut tokio::net::TcpStream,
    buf: &mut [u8],
    query: &str,
    owner_token: &str,
    is_post: bool,
    path: &str,
) {
    use tokio::io::AsyncReadExt as _;
    let actor = if crate::routes::http::token_is_owner(query, owner_token) {
        Some(Actor::owner_token())
    } else {
        crate::routes::http::extract_token(query)
            .filter(|t| !t.is_empty())
            .and_then(k2_core::connect_users::validate_session)
            .map(|u| Actor::login(&u))
    };
    if is_post {
        let _ = crate::routes::http::read_post_body_capped(&mut *stream, buf, 1024).await;
    } else {
        let _ = stream.read(buf).await;
    }
    let p_owned = path.to_string();
    let result = tokio::task::spawn_blocking(move || handle(is_post, &p_owned, actor.as_ref()))
        .await
        .unwrap_or_else(|e| CliResponse::internal_error(format!("worker join: {e}")));
    crate::routes::http::send_response(stream, result.status, result.content_type, &result.body).await;
}

#[cfg(test)]
#[path = "successor_routes_tests.rs"]
mod tests;
