//! `POST /cli/users/claim-first-owner`: a server's first owner login, made
//! by the person whose k2.dev account the server is linked to (0.46.18).
//!
//! Since 0.46.15 the owner token can't make an owner login without this
//! computer's own user check (`presence::OWNER_LOGIN`), and a Linux server
//! with no owner login has no password to check. A hosted server is linked
//! to the buyer's k2.dev account, so its first owner comes from there: the
//! k2.dev dashboard's backend sends the first owner login (the username and
//! initial password it keeps for the buyer's "reveal") here over the
//! server's K2 Connect tunnel, signed with the dashboard's edge key, right
//! after provisioning. K2 Web signs a claim only for a server row its own
//! records link to that buyer's account (its side of the contract, which
//! K2 Web holds: when to call, retries, the answer, no password logged). A
//! retry after a lost answer gets 409 `already_claimed`; the dashboard
//! confirms the login is its own by signing in with it.
//!
//! Hosted servers only, once. Every one of these must hold, or nothing is
//! made:
//!
//! 0. **Our own brand and the hosted-claim marker.** A build of another
//!    brand never takes this door: it has its own (below). The marker is a
//!    file the provisioner writes as root, [`MARKER_PATH`], root-owned,
//!    mode 0600, in a root-owned folder no group or other may write: the
//!    daemon only looks at it (it can't read, change or remove it), and a
//!    box without it (a self-hosted server) answers a plain 404. Once a
//!    claim is made, the daemon asks the root helper to remove it
//!    (`helper hosted-claim-remove`, protocol 20), so the door is shut by
//!    the marker's absence as well as by 3 and 4. A helper that can't (older
//!    than 20, or an error) leaves the claim standing (its logins exist): the
//!    daemon logs one WARN line naming the protocol it needs, files an owner
//!    notice, and keeps a durable "marker kept" note beside the burn record.
//!    The removal is tried again at every daemon start and after every root
//!    helper update until it works ([`retry_kept_marker`]); the note clears
//!    then. A retry runs only on a claimed server (the burn record), so it
//!    never touches the marker of a server still waiting for its claim, and
//!    it never opens the claim again (3 and 4 refuse whatever it finds).
//!    A daemon update on a box with a marker brings the root helper to the
//!    target version first (`root_helper::heal::before_daemon_update`), and
//!    `GET /cli/root-helper/status` shows Admins and the owner
//!    `hostedClaim` ([`status_value`]) for the fleet check.
//! 1. **The tunnel only.** Loopback, LAN and App ingress get a plain 404.
//!    The tunnel listener itself is on 127.0.0.1, so a process on this box
//!    can reach it; what it can't do is use it, because of 2.
//! 2. **The dashboard's signature** (`X-K2-Edge-Sig`, a `k2-edge-dash-…`
//!    kid, [`k2_core::edge_attest::verify_dashboard`]): over this path, the
//!    exact body, and this daemon's own subdomain, fresh and never replayed.
//!    Only the BAKED dashboard keys count: `~/.k2/edge-keys.json` (in the
//!    daemon user's home, writable from this box) never adds one in a
//!    release build, and the `*.app.k2.dev` Worker's keys (which proxy any
//!    browser) never count. Unsigned or badly signed → the same plain 404.
//! 3. **Never claimed before.** The first claim that makes its logins
//!    burns the door: a record in the login store
//!    ([`connect_users::record_first_owner_claimed`]) that removing,
//!    demoting or disabling logins never clears. After it, a signed claim
//!    gets 409 `already_claimed`, for good, even with no owner left.
//! 4. **No owner login at all** (enabled or disabled), as a second check:
//!    409 `owner_exists`; the owner adds others in person.
//! 5. A new username (an existing login is never promoted or re-keyed) and
//!    a password that meets the server's policy.
//!
//! With `opsUsername` (k2.dev's website-management login, `k2cloud`) the
//! same claim also makes that login an owner, with a password this server
//! makes and returns once (`opsPassword`) — the portal then works as a
//! k2cloud session, as before. Both names must be new; if the second
//! can't be made, the first is taken back (the server stays claimable).
//!
//! The burn record names the buyer's login and is fsynced (file and folder)
//! before the answer goes out.
//!
//! One claim at a time (a process lock around the check and the write).
//! Every attempt is audited (`first-owner-claim`, with the k2.dev account
//! the dashboard names); the password never is.
//!
//! **A brand that isn't ours** has its own door ([`admit_partner`]): the
//! claim comes from the shared control plane, never from our dashboard.
//! Every one of these must hold, in this order, or the answer is the same
//! plain 404 (audited with its reason):
//!
//! 1. The tunnel only. 2. POST only. 3. The same hosted-claim marker.
//! 4. The brand has claim keys (`control.claim_keys`,
//!    [`k2_core::edge_attest::claim_keys`]): none, no door
//!    (`no_claim_keys`).
//! 5. The box's own name from the control plane: an active names list
//!    whose primary zone is the brand's box zone (`wrong_zone`), whose
//!    primary name is one label under it, and that label is the tunnel's
//!    subdomain (`wrong_label`), and that label is not reserved
//!    (`reserved_label`: the control plane's list and rules and the
//!    brand's own `zones.reserved`). No list: no claim (`no_names`), never a
//!    fallback to the subdomain alone.
//! 6. The signature by one of the brand's claim keys only: never our
//!    dashboard's or app keys, never the brand's own sign-in edge key,
//!    never `~/.k2/edge-keys.json` (`bad_attest:<reason>`).
//! 7. The zone, signed: the v1 message binds the label only, so the body
//!    (under the signature's body hash) names the box in full: `box`, a
//!    JSON string equal byte for byte to the held primary name. Missing,
//!    not a string, different, or any key given twice: `wrong_box`. A v2
//!    header that signs the full name replaces this field, and v1 claims
//!    stop then ([`ZONE_BINDING`]).
//! 8. No ops login: `opsUsername` is refused (`ops_not_offered`).
//! 9. Then the claim itself, as for ours ([`handle`]): one at a time,
//!    never claimed before (the burn record), no owner login at all, a new
//!    username, the password policy, and the marker removed.

use std::sync::Mutex;

use k2_core::connect_users::{self, Role};

use crate::cli_response::CliResponse;
use crate::routes::dispatcher::Ingress;

pub const PATH: &str = "/cli/users/claim-first-owner";
pub const AUDIT_EVENT: &str = "first-owner-claim";

/// Serializes the zero-owner check and the write.
static CLAIM_LOCK: Mutex<()> = Mutex::new(());

#[derive(serde::Deserialize)]
struct ClaimReq {
    username: String,
    password: String,
    /// The k2.dev account the dashboard signed this for (audit only; the
    /// signature is what vouches for it).
    #[serde(default, rename = "k2Account")]
    k2_account: Option<String>,
    /// The website-management login (k2.dev's `k2cloud`), made an owner in
    /// the same claim with a password this server makes and returns.
    #[serde(default, rename = "opsUsername")]
    ops_username: Option<String>,
    #[serde(default, rename = "firstName")]
    first_name: Option<String>,
    #[serde(default, rename = "lastName")]
    last_name: Option<String>,
}

/// The username a claim body names (for refusal audit lines), else `-`.
pub fn body_username(body: &[u8]) -> String {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("username").and_then(|u| u.as_str()).map(str::to_string))
        .unwrap_or_else(|| "-".to_string())
}

fn audit(user: &str, outcome: &str, ingress: &str) {
    k2_core::auth_audit::record(&k2_core::auth_audit::AuditEvent::new(AUDIT_EVENT, user, outcome, ingress, "-", "api"));
}

/// A refusal before the claim is even read (off the tunnel, or no valid
/// dashboard signature): audited with its reason; the wire answer is the
/// caller's plain 404.
pub fn audit_refused(body: &[u8], reason: &str, ingress: &str) {
    audit(&body_username(body), &format!("deny {reason}"), ingress);
}

/// The hosted-claim marker: written by the provisioner as root (0600, in
/// the root helper's root-owned config folder) on a hosted server only.
pub const MARKER_PATH: &str = k2_root_proto::paths::HOSTED_CLAIM_MARKER;

/// Where the marker is looked for, and the owner it must have. A release
/// build: [`MARKER_PATH`], root. A test build (`test-util`): the same name
/// under `~/.k2/test-root-etc/`, owned by the test's own user, so tests
/// can make, break and remove it.
pub fn marker_location() -> (std::path::PathBuf, u32) {
    if k2_core::TEST_BUILD {
        (k2_core::paths::k2_home().join("test-root-etc").join("hosted-claim"), current_uid())
    } else {
        (std::path::PathBuf::from(MARKER_PATH), 0)
    }
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn current_uid() -> u32 {
    0
}

/// Is `path` a marker this server can trust: a regular file (not a link)
/// owned by `owner_uid` with mode exactly 0600, in a folder owned by
/// `owner_uid` that no group or other can write? Only its metadata is read
/// (the daemon can't read a root-owned 0600 file, and needn't). `Err` is
/// the audit reason.
#[cfg(unix)]
pub fn marker_ok(path: &std::path::Path, owner_uid: u32) -> Result<(), &'static str> {
    use std::os::unix::fs::MetadataExt;
    let m = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("no_marker"),
        Err(_) => return Err("marker_unreadable"),
    };
    if !m.file_type().is_file() {
        return Err("marker_not_file");
    }
    if m.uid() != owner_uid {
        return Err("marker_owner");
    }
    if m.mode() & 0o7777 != 0o600 {
        return Err("marker_mode");
    }
    let dir = path.parent().ok_or("marker_dir")?;
    match std::fs::symlink_metadata(dir) {
        Ok(d) if d.file_type().is_dir() && d.uid() == owner_uid && d.mode() & 0o022 == 0 => Ok(()),
        _ => Err("marker_dir"),
    }
}

/// No hosted claim off Unix (hosted servers are Linux).
#[cfg(not(unix))]
pub fn marker_ok(_path: &std::path::Path, _owner_uid: u32) -> Result<(), &'static str> {
    Err("no_marker")
}

/// What opens the door at all, before any signature is looked at: our own
/// brand, and a trusted marker.
pub struct Opener {
    pub ours: bool,
    pub marker: Result<(), &'static str>,
}

impl Opener {
    /// This build and this box, now.
    pub fn here() -> Self {
        let (path, uid) = marker_location();
        Opener { ours: k2_core::brand::IS_OURS, marker: marker_ok(&path, uid) }
    }
}

/// What a partner's door reads on this box: the brand's claim keys, the
/// held names list and the tunnel's subdomain.
pub struct PartnerDoor {
    pub keys: std::collections::HashMap<String, [u8; 32]>,
    pub names: Option<k2_core::tunnel::names::Names>,
    pub subdomain: String,
}

impl PartnerDoor {
    /// This build and this box, now: the stored names list is loaded for
    /// the tunnel's token first.
    pub fn here() -> Self {
        let cfg = k2_core::tunnel::config::load().unwrap_or_default();
        k2_core::tunnel::zone_certs::sync_names(&cfg);
        PartnerDoor {
            keys: k2_core::edge_attest::claim_keys(),
            names: k2_core::tunnel::names::current(),
            subdomain: cfg.subdomain.trim().to_ascii_lowercase(),
        }
    }
}

/// How a partner's claim binds the box's zone: the signed body's `box`
/// field, while edge signatures are v1 (they bind the label only). When a
/// v2 header that signs the full name lands, it replaces this, and v1
/// claims stop (its test fails until then is decided).
pub const ZONE_BINDING: &str = "v1 header + signed body box";

/// The field of a partner's claim body that names the box in full.
pub const BOX_FIELD: &str = "box";

/// The claim body's top-level object, every key once. `None`: not a JSON
/// object, or a key given twice (a body that says `box` twice says
/// nothing for sure).
pub fn object_once(body: &[u8]) -> Option<serde_json::Map<String, serde_json::Value>> {
    struct Once(Option<serde_json::Map<String, serde_json::Value>>);
    impl<'de> serde::Deserialize<'de> for Once {
        fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
            struct V;
            impl<'de> serde::de::Visitor<'de> for V {
                type Value = Once;
                fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                    f.write_str("a JSON object")
                }
                fn visit_map<A: serde::de::MapAccess<'de>>(self, mut m: A) -> Result<Once, A::Error> {
                    let mut out = serde_json::Map::new();
                    while let Some((k, v)) = m.next_entry::<String, serde_json::Value>()? {
                        if out.contains_key(&k) {
                            return Ok(Once(None));
                        }
                        out.insert(k, v);
                    }
                    Ok(Once(Some(out)))
                }
            }
            d.deserialize_map(V)
        }
    }
    serde_json::from_slice::<Once>(body).ok().and_then(|o| o.0)
}

/// A single DNS label in lower case: 1 to 63 of a-z, 0-9 and `-`, not
/// starting or ending with `-`.
fn one_label(l: &str) -> bool {
    (1..=63).contains(&l.len())
        && !l.starts_with('-')
        && !l.ends_with('-')
        && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The partner door's own check (steps 1 to 8 in the module comment) with
/// the marker, the claim keys, the names, the subdomain and the brand's box
/// zone given. `Err` carries the audit reason; the wire answer is always
/// the same plain 404.
#[allow(clippy::too_many_arguments)]
pub fn admit_partner(
    ingress: Ingress,
    is_post: bool,
    marker: Result<(), &'static str>,
    door: &PartnerDoor,
    box_zone: &str,
    header: Option<&str>,
    path: &str,
    body: &[u8],
    now: i64,
) -> Result<k2_core::edge_attest::Attestation, String> {
    match ingress {
        Ingress::Tunnel { .. } => {}
        Ingress::Loopback | Ingress::Lan | Ingress::App => return Err("off_tunnel".to_string()),
    }
    if !is_post {
        return Err("not_post".to_string());
    }
    marker.map_err(str::to_string)?;
    if door.keys.is_empty() {
        return Err("no_claim_keys".to_string());
    }
    let names = door.names.as_ref().ok_or("no_names")?;
    if names.primary_zone != box_zone {
        return Err("wrong_zone".to_string());
    }
    let fqdn = names.primary().fqdn.as_str();
    let label = fqdn
        .strip_suffix(box_zone)
        .and_then(|l| l.strip_suffix('.'))
        .filter(|l| one_label(l) && *l == door.subdomain)
        .ok_or("wrong_label")?;
    if k2_core::brand::label_is_reserved(label) {
        return Err("reserved_label".to_string());
    }
    let att = k2_core::edge_attest::verify_with_keys(header, "POST", path, body, label, now, &door.keys)
        .map_err(|e| format!("bad_attest:{}", e.reason()))?;
    let obj = object_once(body).ok_or("wrong_box")?;
    match obj.get(BOX_FIELD) {
        Some(serde_json::Value::String(b)) if b.as_bytes() == fqdn.as_bytes() => {}
        _ => return Err("wrong_box".to_string()),
    }
    if obj.contains_key("opsUsername") {
        return Err("ops_not_offered".to_string());
    }
    Ok(att)
}

/// The door's own check, before the claim is read: the tunnel, a POST, our
/// brand, the marker, and the dashboard's signature over (`path`, `body`,
/// `expected_sub`). A brand that isn't ours goes through its own door
/// ([`admit_partner`], with this box's [`PartnerDoor`]). `Err` carries the
/// audit reason; the wire answer is always the same plain 404.
#[allow(clippy::too_many_arguments)]
pub fn admit(
    ingress: Ingress,
    is_post: bool,
    opener: &Opener,
    header: Option<&str>,
    path: &str,
    body: &[u8],
    expected_sub: &str,
    now: i64,
) -> Result<k2_core::edge_attest::Attestation, String> {
    match ingress {
        Ingress::Tunnel { .. } => {}
        Ingress::Loopback | Ingress::Lan | Ingress::App => return Err("off_tunnel".to_string()),
    }
    if !is_post {
        return Err("not_post".to_string());
    }
    if !opener.ours {
        return admit_partner(
            ingress,
            is_post,
            opener.marker,
            &PartnerDoor::here(),
            k2_core::hosts::PRIMARY_ZONE,
            header,
            path,
            body,
            now,
        );
    }
    opener.marker.map_err(str::to_string)?;
    k2_core::edge_attest::verify_dashboard(header, "POST", path, body, expected_sub, now).map_err(|e| format!("bad_attest:{}", e.reason()))
}

/// The root helper serves `helper hosted-claim-remove` (protocol 20 AND
/// `namespaces.hostedclaim`).
pub fn helper_removes_marker(st: &crate::root_helper::RootHelperState) -> bool {
    st.usable(k2_root_proto::version::HOSTED_CLAIM_MIN_PROTOCOL)
        && st.version_json.as_ref().and_then(|v| v.pointer("/namespaces/hostedclaim")).and_then(serde_json::Value::as_bool) == Some(true)
}

/// The helper's argv: the verb alone (no path: the helper knows the one
/// file).
pub const REMOVE_ARGV: [&str; 2] = ["helper", "hosted-claim-remove"];

/// Ask the root helper `st` (through `call`) to remove the marker. `Ok` is
/// its answer, `removed` or `absent`; `Err` says why it wasn't removed (a
/// helper too old for it is never called).
pub fn remove_marker_with(
    st: &crate::root_helper::RootHelperState,
    call: impl FnOnce(&[String]) -> Result<Vec<u8>, String>,
) -> Result<String, String> {
    if !helper_removes_marker(st) {
        return Err(format!(
            "the root helper can't remove it (protocol {}; it needs protocol {})",
            st.protocol,
            k2_root_proto::version::HOSTED_CLAIM_MIN_PROTOCOL
        ));
    }
    let argv = REMOVE_ARGV.map(str::to_string);
    let out = call(&argv)?;
    let v: serde_json::Value = serde_json::from_slice(&out).map_err(|e| format!("the root helper's answer: {e}"))?;
    match v.get("result").and_then(serde_json::Value::as_str) {
        Some(r @ ("removed" | "absent")) => Ok(r.to_string()),
        _ => Err(format!("the root helper's answer: {v}")),
    }
}

/// A test build's stand-in for the root helper: the same rules on the
/// test-build marker ([`marker_location`]): absent is done; a link, a
/// folder or another owner's file is refused and left alone; else removed
/// and its folder fsynced.
#[cfg(unix)]
pub fn remove_marker_at(path: &std::path::Path, owner_uid: u32) -> Result<String, String> {
    use std::os::unix::fs::MetadataExt;
    let m = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok("absent".to_string()),
        Err(e) => return Err(format!("stat marker: {e}")),
    };
    if m.file_type().is_symlink() {
        return Err("refused: marker is a symlink".to_string());
    }
    if !m.file_type().is_file() {
        return Err("refused: marker is not a regular file".to_string());
    }
    if m.uid() != owner_uid {
        return Err("refused: marker is not owned by root".to_string());
    }
    std::fs::remove_file(path).map_err(|e| format!("remove marker: {e}"))?;
    if let Some(dir) = path.parent() {
        std::fs::File::open(dir).and_then(|d| d.sync_all()).map_err(|e| format!("fsync marker folder: {e}"))?;
    }
    Ok("removed".to_string())
}

#[cfg(not(unix))]
pub fn remove_marker_at(_path: &std::path::Path, _owner_uid: u32) -> Result<String, String> {
    Ok("absent".to_string())
}

/// This daemon's removal: the root helper in a release build; in a test
/// build, [`remove_marker_at`] on the test marker (no root, no sudo).
pub fn remove_marker() -> Result<String, String> {
    if k2_core::TEST_BUILD {
        let (path, uid) = marker_location();
        return remove_marker_at(&path, uid);
    }
    remove_marker_with(&crate::root_helper::state(), |argv| crate::root_helper::call(argv, None))
}

/// The owner notice when the marker stays (title, body).
pub fn marker_notice(why: &str) -> (String, String) {
    let why: String = why.chars().take(300).collect();
    (
        "The hosted-claim marker is still on this server".to_string(),
        {
            use k2_core::brand::CLI_NAME;
            format!(
                "This server's first owner was claimed from the hosting dashboard, but the root helper didn't remove the hosted-claim marker {MARKER_PATH} ({why}). The claim can't be used again (it is recorded as used), but the marker should go: update the root helper ({CLI_NAME} root-helper update), or remove that file as root."
            )
        },
    )
}

/// The real owner notice ([`crate::feedback_routes::file_owner_notice`]).
fn file_marker_notice(title: &str, body: &str) {
    if let Err(e) = crate::feedback_routes::file_owner_notice(k2_core::db::AUDIT_SENTINEL_IDS[0], k2_core::brand::CLI_NAME, title, body) {
        k2_core::log_debug!("[first-owner-claim] WARN owner notice '{title}': {e}");
    }
}

/// What a made claim does next: remove the marker, and tell the owners
/// when it can't be.
pub struct AfterClaim<'a> {
    pub remove_marker: &'a dyn Fn() -> Result<String, String>,
    pub owner_notice: &'a dyn Fn(&str, &str),
}

/// The one WARN line when the marker stays after a claim (at the claim, or
/// at a retry): `why` names the protocol the helper has and needs.
fn warn_kept(why: &str) {
    k2_core::log_debug!(
        "[first-owner-claim] WARN the hosted-claim marker {MARKER_PATH} is still on this claimed server: {why}. The removal is retried at every daemon start and after every root helper update ({} root-helper update)",
        k2_core::brand::CLI_NAME
    );
}

/// The kept-marker note: when, and why (no names, no password).
fn kept_note(why: &str) -> String {
    let why: String = why.chars().take(300).collect();
    format!("at={} why={why}", k2_core::edge_attest::now_unix())
}

/// Is there anything at the marker's place (a file, a link, anything)? A
/// retry asks the helper whenever something is there; the helper's own
/// rules decide what it removes.
pub fn marker_present() -> bool {
    let (path, _) = marker_location();
    std::fs::symlink_metadata(path).is_ok()
}

/// What a retry of a kept marker did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkerRetry {
    /// No claim was made here: the marker is the server's open door and is
    /// left alone.
    NotClaimed,
    /// Claimed, and no marker and no note: nothing to do.
    Clean,
    /// Removed now (the helper's answer, `removed` or `absent`); the note
    /// is cleared.
    Removed(String),
    /// Still there: why (the WARN line says it too).
    Kept(String),
}

/// Retry a claimed server's kept marker: when the burn record is there and
/// a marker is (`marker_present`), ask `remove`; on success drop the note,
/// else keep (or write) it. A note with no marker left is dropped without
/// asking. `Err`: the login store can't be read, and nothing is tried.
pub fn retry_kept_marker_with(marker_present: bool, remove: &dyn Fn() -> Result<String, String>) -> Result<MarkerRetry, String> {
    if connect_users::first_owner_claimed()?.is_none() {
        return Ok(MarkerRetry::NotClaimed);
    }
    let noted = connect_users::first_owner_marker_kept()?.is_some();
    if !marker_present {
        // Gone already (removed by hand as root): only the note is left.
        return Ok(if noted && connect_users::clear_first_owner_marker_kept()? {
            MarkerRetry::Removed("absent".to_string())
        } else {
            MarkerRetry::Clean
        });
    }
    match remove() {
        Ok(r) => {
            connect_users::clear_first_owner_marker_kept()?;
            Ok(MarkerRetry::Removed(r))
        }
        Err(e) => {
            if !noted {
                connect_users::record_first_owner_marker_kept(&kept_note(&e))?;
            }
            Ok(MarkerRetry::Kept(e))
        }
    }
}

/// This server's retry (`when`: `start`, `root helper updated`, …): logs
/// and audits what it did.
pub fn retry_kept_marker(when: &str) -> MarkerRetry {
    let out = match retry_kept_marker_with(marker_present(), &remove_marker) {
        Ok(o) => o,
        Err(e) => {
            k2_core::log_debug!("[first-owner-claim] WARN kept-marker retry ({when}): the login store: {e}");
            return MarkerRetry::Kept(format!("the login store: {e}"));
        }
    };
    match &out {
        MarkerRetry::Removed(r) => {
            k2_core::log_debug!("[first-owner-claim] the hosted-claim marker {MARKER_PATH} is removed now ({when}: {r})");
            audit("-", &format!("marker_retry ok marker={r} when={when}"), "daemon");
        }
        MarkerRetry::Kept(e) => {
            warn_kept(e);
            audit("-", &format!("marker_retry kept when={when}"), "daemon");
        }
        MarkerRetry::NotClaimed | MarkerRetry::Clean => {}
    }
    out
}

/// Boot: one detached retry (Unix). Anything but a claimed server with a
/// marker or a note is two file reads; only that one asks the helper.
pub fn spawn_kept_marker_retry() {
    if cfg!(test) || !cfg!(unix) {
        return;
    }
    let _ = std::thread::Builder::new().name("k2-claim-marker-retry".into()).spawn(|| {
        let _ = retry_kept_marker("start");
    });
}

/// The fleet check's read (`hostedClaim` in `GET /cli/root-helper/status`,
/// Admin floor): was the claim made, is a marker still there, the kept
/// note, and whether the helper `st` can remove it. No login names and no
/// account: booleans, the note's time and reason, and protocols.
pub fn status_value(st: &crate::root_helper::RootHelperState) -> serde_json::Value {
    let claimed = connect_users::first_owner_claimed().map(|c| c.is_some());
    let kept = connect_users::first_owner_marker_kept();
    let present = marker_present();
    let claimed_ok = claimed.as_ref().ok().copied();
    let noted = kept.as_ref().ok().map(Option::is_some);
    serde_json::json!({
        "claimed": claimed_ok,
        "markerPresent": present,
        // The fleet's alarm: claimed, and a marker (or a kept note) still here.
        "markerKept": claimed_ok.zip(noted).map(|(c, n)| c && (present || n)),
        "keptNote": kept.as_ref().ok().cloned().flatten(),
        "helperCanRemove": helper_removes_marker(st),
        "needsProtocol": k2_root_proto::version::HOSTED_CLAIM_MIN_PROTOCOL,
        "error": claimed.err().or(kept.err()),
    })
}

fn json_err(status: &'static str, code: &str, message: &str) -> CliResponse {
    CliResponse {
        status,
        content_type: "application/json",
        body: serde_json::json!({ "error": { "code": code, "message": message } }).to_string(),
    }
}

/// Logins with the owner role, enabled or not.
fn owner_login_count() -> Result<usize, String> {
    Ok(connect_users::list_users()?.into_iter().filter(|u| u.role == Role::Owner).count())
}

/// The claim itself, after the dispatcher checked the tunnel and the
/// dashboard signature (`ingress` = `edge:<kid>`, for the audit).
pub fn handle(body: &[u8], ingress: &str) -> CliResponse {
    handle_with(body, ingress, &AfterClaim { remove_marker: &remove_marker, owner_notice: &file_marker_notice })
}

/// [`handle`] with what follows a made claim given (tests).
pub fn handle_with(body: &[u8], ingress: &str, after: &AfterClaim<'_>) -> CliResponse {
    handle_claim(body, ingress, after, None)
}

/// The claim for a brand that isn't ours, after [`admit_partner`]: the
/// same as [`handle`], except that the account the audit names is the
/// body's `account` (the shared control plane's field), read from the
/// body's one-key-each object. Ours read only `k2Account`.
pub fn handle_partner(body: &[u8], ingress: &str) -> CliResponse {
    let account = object_once(body)
        .and_then(|o| o.get("account").and_then(serde_json::Value::as_str).map(str::to_string));
    handle_claim(body, ingress, &AfterClaim { remove_marker: &remove_marker, owner_notice: &file_marker_notice }, account)
}

/// The claim itself; `account`: the partner path's audit account, else
/// the body's `k2Account`.
fn handle_claim(body: &[u8], ingress: &str, after: &AfterClaim<'_>, account: Option<String>) -> CliResponse {
    let req: ClaimReq = match serde_json::from_slice(body) {
        Ok(r) => r,
        Err(e) => {
            audit(&body_username(body), "deny bad_request", ingress);
            return CliResponse::bad_request(format!("invalid JSON body: {e}"));
        }
    };
    let account = account.as_deref().or(req.k2_account.as_deref()).map(str::trim).filter(|a| !a.is_empty()).unwrap_or("-").to_string();
    let _g = CLAIM_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    match connect_users::first_owner_claimed() {
        Ok(None) => {}
        Ok(Some(_)) => {
            audit(&req.username, &format!("deny already_claimed account={account}"), ingress);
            return json_err("409 Conflict", "already_claimed", "this server's first owner was already claimed; it can't be claimed again.");
        }
        Err(e) => {
            audit(&req.username, "deny store_error", ingress);
            return CliResponse::internal_error(e);
        }
    }
    match owner_login_count() {
        Ok(0) => {}
        Ok(_) => {
            audit(&req.username, &format!("deny owner_exists account={account}"), ingress);
            return json_err(
                "409 Conflict",
                "owner_exists",
                &format!(
                    "this server already has an owner login, so it can't be claimed. Its owner adds other owners in person ({} users set-role).",
                    k2_core::brand::CLI_NAME
                ),
            );
        }
        Err(e) => {
            audit(&req.username, "deny store_error", ingress);
            return CliResponse::internal_error(e);
        }
    }
    let user = match connect_users::normalize_username(&req.username) {
        Ok(u) => u,
        Err(e) => {
            audit(&req.username, &format!("deny invalid account={account}"), ingress);
            return CliResponse::bad_request(e);
        }
    };
    let ops = match req.ops_username.as_deref().map(str::trim).filter(|o| !o.is_empty()) {
        None => None,
        Some(o) => match connect_users::normalize_username(o) {
            Ok(o) if o == user => {
                audit(&user, &format!("deny invalid account={account}"), ingress);
                return CliResponse::bad_request("opsUsername must differ from username");
            }
            Ok(o) => Some(o),
            Err(e) => {
                audit(&user, &format!("deny invalid account={account}"), ingress);
                return CliResponse::bad_request(format!("opsUsername: {e}"));
            }
        },
    };
    for name in std::iter::once(&user).chain(ops.iter()) {
        if connect_users::role_for_user(name).is_some() {
            audit(&user, &format!("deny exists:{name} account={account}"), ingress);
            return json_err("409 Conflict", "username_taken", &format!("a login named {name} already exists on this server: nothing was made"));
        }
    }
    let new = connect_users::NewLogin { role: Some(Role::Owner), must_change_password: false, shares: Default::default(), fixed_password: false };
    if let Err(e) = connect_users::add_user_with_role(&user, &req.password, req.first_name.as_deref(), req.last_name.as_deref(), &new) {
        audit(&user, &format!("deny invalid account={account}"), ingress);
        return CliResponse::bad_request(e);
    }
    // The website-management login: an owner too, with a password this
    // server makes (returned once, in this answer only). If it can't be
    // made, the first owner is taken back so the server stays claimable.
    let ops_password = match &ops {
        None => None,
        Some(o) => {
            let pw = k2_core::skin::generate_password();
            if let Err(e) = connect_users::add_user_with_role(o, &pw, None, None, &new) {
                let undo = connect_users::remove_user(&user);
                audit(&user, &format!("deny ops_failed undo={} account={account}", if undo.is_ok() { "ok" } else { "FAILED" }), ingress);
                return match undo {
                    Ok(()) => CliResponse::internal_error(format!("the website-management login could not be made ({e}); nothing was kept")),
                    Err(u) => CliResponse::internal_error(format!("the website-management login could not be made ({e}), and taking back {user} failed ({u})")),
                };
            }
            Some(pw)
        }
    };
    let ops_line = ops.as_deref().map(|o| format!(" ops={o}")).unwrap_or_default();
    // Burn the door. If the record can't be written, the logins are taken
    // back: a claim either makes its logins AND closes for good, or makes
    // nothing.
    let note = format!("at={} user={user}{ops_line} account={account}", k2_core::edge_attest::now_unix());
    if let Err(e) = connect_users::record_first_owner_claimed(&note) {
        let undo: Vec<String> = std::iter::once(user.clone())
            .chain(ops.iter().cloned())
            .filter_map(|n| connect_users::remove_user(&n).err().map(|err| format!("{n}: {err}")))
            .collect();
        audit(&user, &format!("deny burn_failed undo={} account={account}", if undo.is_empty() { "ok" } else { "FAILED" }), ingress);
        return CliResponse::internal_error(if undo.is_empty() {
            format!("the claim could not be recorded ({e}); nothing was kept")
        } else {
            format!("the claim could not be recorded ({e}), and taking the logins back failed ({})", undo.join("; "))
        });
    }
    // The marker goes now (the door is then shut by its absence too). If it
    // can't, the claim still stands: its logins exist and the burn record
    // is written. The owners are told, so the marker gets removed by hand.
    let marker_line = match (after.remove_marker)() {
        Ok(r) => format!(" marker={r}"),
        Err(e) => {
            warn_kept(&e);
            if let Err(n) = connect_users::record_first_owner_marker_kept(&kept_note(&e)) {
                k2_core::log_debug!(
                    "[first-owner-claim] WARN could not note the kept marker ({n}); the next start still retries (the claim is recorded and the marker is there)"
                );
            }
            let (title, body) = marker_notice(&e);
            (after.owner_notice)(&title, &body);
            " marker=kept".to_string()
        }
    };
    audit(&user, &format!("ok account={account}{ops_line}{marker_line}"), ingress);
    let mut out = serde_json::json!({ "success": true, "username": user, "role": "owner" });
    if let (Some(o), Some(pw)) = (ops, ops_password) {
        out["opsUsername"] = serde_json::Value::String(o);
        out["opsPassword"] = serde_json::Value::String(pw);
    }
    CliResponse::ok_json(out.to_string())
}

#[cfg(test)]
#[path = "first_owner_claim_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "first_owner_claim_partner_tests.rs"]
mod partner_tests;
