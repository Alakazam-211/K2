//! The serve (PRD 6.3, 6.5, 6.6, 6.8): what K2's daemon does on the
//! handover socket while it is armed.
//!
//! One connection at a time. The peer is captured when it connects (its
//! audit token), then its one request frame is read and the verb decides
//! who it must be:
//! - `app-set` only from K2's app: the app's own items (server sign-ins,
//!   remembered passwords, voice device keys), each sign-in bound to the
//!   exact origin it was saved for. Accepted once per arm. K2's daemon then
//!   makes the one-time retire secret, keeps only its SHA-256 in an item it
//!   creates (delete, add, check) and answers that hash to the app;
//! - `receive` only from K5's handover helper (Developer ID, the runtime
//!   flags, the version floor with the cdhash match, brand mark, inside the
//!   checked K5.app): only after the app set came. K2's daemon reads its own
//!   items (the vault key, the K2 Connect sign-in) now, into one locked
//!   buffer, records the serve and the refresh freeze, checks the peer's
//!   code again, writes the bundle, and reads the ack.
//!
//! Any other verb, or a verb from the wrong peer, is refused and audited
//! (`k5-handover-refused:<reason>`). Nothing secret is ever sent to anyone
//! but the checked helper, and nothing is sent back to the app but counts
//! and the retire secret's hash.

use std::io::Write;
use std::ops::Range;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::frame::{self, read_frame, tag, write_frame, write_header, Frame, SecretEntry};
use super::keychain::Keychain;
use super::peer::{check, CapturedPeer, Identity, PeerInspector, Refusal};
use super::records::{session_sha256, ACK_REFUSED, ACK_ROLLED_BACK, ACK_STORED};
use super::retire::{digest, VAULT_HASH_ACCOUNT};
use super::secret_buf::SecretBuf;
use super::{PROTOCOL_V, VERB_APP_SET, VERB_RECEIVE};

/// How long one request or reply may take on the socket.
pub const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// How long the helper has to write K5's items and answer.
pub const ACK_TIMEOUT: Duration = Duration::from_secs(180);

/// The K2 Connect sign-in's item (K2's name).
pub const CONNECT_ACCOUNT: &str = "session";

/// What K2's daemon records about a serve (the daemon writes the serve
/// record from these).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// About to write the bundle: who to, what, and the freeze.
    Serving { peer_identifier: String, peer_version: String, peer_cdhash: String, items: Vec<String>, counts: Value, frozen_session_sha256: Option<String> },
    /// The helper's answer (`stored`, `refused`, `rolled-back`), or `none`.
    Ack { result: String, reason: Option<String> },
}

/// Reads the K2 Connect sign-in into the buffer (`Ok(None)`: none).
pub type ReadConnect = dyn Fn(&mut SecretBuf) -> Result<Option<Range<usize>>, String> + Sync;

/// What the serve needs from the daemon.
pub struct Deps<'a> {
    pub inspector: &'a dyn PeerInspector,
    pub keychain: &'a dyn Keychain,
    pub own_uid: u32,
    /// The receiver's version floor now.
    pub floor: super::version::Version,
    /// The K5.app the app checked (its helper must be inside it).
    pub k5_app: PathBuf,
    /// This K2's version.
    pub from_version: String,
    /// K2's vault service (`dev.k2.vault`).
    pub vault_service: String,
    /// K2's Connect account service (`dev.k2.connect.account`).
    pub connect_service: String,
    /// Read the K2 Connect sign-in into the buffer (`Ok(None)`: none).
    pub read_connect: &'a ReadConnect,
    /// 32 random bytes.
    pub random32: &'a (dyn Fn(&mut [u8; 32]) -> Result<(), String> + Sync),
    /// Audit a refusal: (reason code, detail).
    pub audit_refused: &'a (dyn Fn(&str, &str) + Sync),
    /// Record a serve event.
    pub record: &'a (dyn Fn(Event) + Sync),
}

/// The state of one arm.
#[derive(Default)]
pub struct Arm {
    app_set: Option<Frame>,
    hosts: Value,
    retire: Option<SecretBuf>,
    served: bool,
}

impl Arm {
    pub fn new() -> Arm {
        Arm { hosts: Value::Array(vec![]), ..Default::default() }
    }
    /// The bundle went out (to a checked helper); this arm is done.
    pub fn served(&self) -> bool {
        self.served
    }
    /// Wipe what it holds.
    pub fn wipe(&mut self) {
        self.app_set = None;
        self.retire = None;
    }
}

/// How a connection ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// The app set was taken.
    AppSet { items: usize },
    /// Refused (and audited).
    Refused(Refusal),
    /// The bundle went out; the ack (or `none`).
    Served { ack: String },
    /// A broken connection or a frame that isn't one.
    Broken(String),
}

fn refusal(code: &'static str, detail: impl Into<String>) -> Refusal {
    Refusal { code, detail: detail.into() }
}

fn refuse(stream: &mut UnixStream, deps: &Deps, r: Refusal) -> End {
    (deps.audit_refused)(r.code, &r.detail);
    let _ = write_header(stream, json!({"v": PROTOCOL_V, "result": "refused", "reason": r.code}));
    End::Refused(r)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Check the peer as `who`, refusing (and auditing) on any failure.
fn hold_to(peer: &mut Box<dyn CapturedPeer>, who: &Identity, deps: &Deps) -> Result<super::peer::PeerFacts, Refusal> {
    let facts = peer.facts(who).map_err(|e| refusal("peer-check:read", e))?;
    check(who, &facts, deps.own_uid)?;
    Ok(facts)
}

/// The origin a host entry names, if it is one we can bind to: `https://`
/// or `http://`, a host, an explicit port, nothing after.
fn plain_origin(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://")) else { return false };
    let Some((host, port)) = rest.rsplit_once(':') else { return false };
    !host.is_empty()
        && !s.chars().any(char::is_control)
        && host.is_ascii()
        && !host.contains(['/', '?', '#', '@', ' '])
        && !port.is_empty()
        && port.len() <= 5
        && port.bytes().all(|b| b.is_ascii_digit())
        && port.parse::<u32>().is_ok_and(|p| (1..=65535).contains(&p))
}

/// Check an app set: only the app's own kinds; each sign-in bound to its
/// host's exact saved origin. Returns the host list to pass on.
fn check_app_set(f: &Frame) -> Result<(Value, Value), Refusal> {
    let hosts = f.header.get("hosts").cloned().unwrap_or(Value::Array(vec![]));
    let list = hosts.as_array().ok_or_else(|| refusal("bad-app-set", "hosts isn't a list"))?;
    let mut origin_of = std::collections::BTreeMap::new();
    for h in list {
        let id = h.get("hostId").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or_else(|| refusal("bad-app-set", "a host without an id"))?;
        let origin = h.get("origin").and_then(Value::as_str).ok_or_else(|| refusal("bad-app-set", "a host without an origin"))?;
        if !plain_origin(origin) {
            return Err(refusal("bad-app-set", format!("{origin:?} isn't an origin")));
        }
        if origin_of.insert(id.to_string(), origin.to_string()).is_some() {
            return Err(refusal("bad-app-set", format!("host {id} twice")));
        }
    }
    let (mut tokens, mut passwords, mut voice) = (0u64, 0u64, 0u64);
    for (e, _) in &f.entries {
        match e.tag {
            tag::HOST_TOKEN | tag::HOST_PASSWORD => {
                let want = origin_of.get(&e.account).ok_or_else(|| refusal("bad-app-set", format!("a sign-in for unknown host {}", e.account)))?;
                if e.origin.as_deref() != Some(want.as_str()) {
                    return Err(refusal("bad-app-set", format!("host {}'s sign-in isn't bound to its saved origin", e.account)));
                }
                if e.tag == tag::HOST_TOKEN {
                    tokens += 1;
                } else {
                    passwords += 1;
                }
            }
            tag::VOICE_DEVICE => {
                if e.origin.is_some() {
                    return Err(refusal("bad-app-set", "a voice key with an origin"));
                }
                voice += 1;
            }
            other => return Err(refusal("bad-app-set", format!("the app may not send item kind {other}"))),
        }
    }
    Ok((hosts, json!({"hostTokens": tokens, "hostPasswords": passwords, "voiceDevices": voice})))
}

fn take_app_set(stream: &mut UnixStream, deps: &Deps, arm: &mut Arm, f: Frame) -> End {
    if arm.app_set.is_some() || arm.served {
        return refuse(stream, deps, refusal("app-set-again", "the app set was already taken for this arm"));
    }
    let (hosts, counts) = match check_app_set(&f) {
        Ok(x) => x,
        Err(r) => return refuse(stream, deps, r),
    };
    let mut secret = match SecretBuf::with_capacity(32) {
        Ok(b) => b,
        Err(e) => return refuse(stream, deps, refusal("memory", e.to_string())),
    };
    let mut raw = zeroize::Zeroizing::new([0u8; 32]);
    if let Err(e) = (deps.random32)(&mut raw) {
        return refuse(stream, deps, refusal("random", e));
    }
    if secret.push(&raw[..]).is_err() {
        return refuse(stream, deps, refusal("memory", "no room for the retire secret"));
    }
    let hash = digest(&raw[..]);
    if let Err(e) = deps.keychain.put_checked(&deps.vault_service, VAULT_HASH_ACCOUNT, &hash) {
        return refuse(stream, deps, refusal(if e.code == "keychain-item-squatted" { "keychain-item-squatted" } else { "keychain-error" }, e.detail));
    }
    let items = f.entries.len();
    let reply = json!({"v": PROTOCOL_V, "result": "ok", "items": items, "counts": counts, "retireHash": hex(&hash)});
    if let Err(e) = write_header(stream, reply) {
        return End::Broken(e.to_string());
    }
    arm.hosts = hosts;
    arm.app_set = Some(f);
    arm.retire = Some(secret);
    End::AppSet { items }
}

fn serve_bundle(stream: &mut UnixStream, deps: &Deps, arm: &mut Arm, peer: Box<dyn CapturedPeer>, who: &Identity, facts: super::peer::PeerFacts) -> End {
    if arm.served {
        return refuse(stream, deps, refusal("already-served", "this arm already served"));
    }
    if arm.app_set.is_none() || arm.retire.is_none() {
        return refuse(stream, deps, refusal("no-app-set", "the app hasn't sent its items for this arm"));
    }
    // From here this arm is spent whatever happens: its items are taken
    // out (and wiped when they drop).
    let (Some(app), Some(retire)) = (arm.app_set.take(), arm.retire.take()) else {
        return End::Broken("the app set vanished".into());
    };
    let hosts = std::mem::replace(&mut arm.hosts, Value::Array(vec![]));
    // Read the daemon's own items now, after the peer passed.
    let mut own = match SecretBuf::with_capacity(64 * 1024) {
        Ok(b) => b,
        Err(e) => return refuse(stream, deps, refusal("memory", e.to_string())),
    };
    let mut lines: Vec<(SecretEntry, Range<usize>)> = Vec::new();
    for (account, t) in [("anchor", tag::VAULT_ANCHOR), ("kek.next", tag::VAULT_KEK_NEXT), ("kek", tag::VAULT_KEK)] {
        let start = own.len();
        match deps.keychain.read_into(&deps.vault_service, account, &mut own) {
            Ok(true) => lines.push((frame::entry(t, &deps.vault_service, account, None), start..own.len())),
            Ok(false) => {}
            Err(e) => return refuse(stream, deps, refusal(if e.code == "keychain-would-prompt" { "keychain-would-prompt" } else { "keychain-error" }, format!("{account}: {}", e.detail))),
        }
    }
    let connect = match (deps.read_connect)(&mut own) {
        Ok(r) => r,
        Err(e) => return refuse(stream, deps, refusal("connect-read", e)),
    };
    if let Some(r) = &connect {
        lines.push((frame::entry(tag::CONNECT_ACCOUNT, &deps.connect_service, CONNECT_ACCOUNT, None), r.clone()));
    }
    let vault_n = lines.iter().filter(|(e, _)| matches!(e.tag, tag::VAULT_KEK | tag::VAULT_KEK_NEXT | tag::VAULT_ANCHOR)).count();
    let mut items: Vec<(SecretEntry, &[u8])> = lines.iter().map(|(e, r)| (e.clone(), own.get(r.clone()))).collect();
    for (i, (e, _)) in app.entries.iter().enumerate() {
        items.push((e.clone(), app.secret(i)));
    }
    items.push((frame::entry(tag::RETIRE_SECRET, "k5-handover", "retire", None), retire.get(0..retire.len())));
    let names: Vec<String> = items.iter().map(|(e, _)| format!("{}/{}", e.service, e.account)).collect();
    let counts = json!({
        "vaultItems": vault_n,
        "connectAccount": connect.is_some(),
        "appItems": app.entries.len(),
        "hosts": hosts.as_array().map(Vec::len).unwrap_or(0),
    });
    // Right before writing: the same code, checked again.
    if let Err(e) = peer.recheck(who) {
        return refuse(stream, deps, refusal("peer-check:recheck", e));
    }
    // Recorded after the re-check and before the write: the freeze holds
    // from the moment anything secret can go out, and only then.
    (deps.record)(Event::Serving {
        peer_identifier: facts.identifier.clone().unwrap_or_default(),
        peer_version: facts.signed_version.clone().unwrap_or_default(),
        peer_cdhash: facts.running_cdhash.as_deref().map(hex).unwrap_or_default(),
        items: names,
        counts: counts.clone(),
        frozen_session_sha256: connect.as_ref().map(|r| session_sha256(own.get(r.clone()))),
    });
    arm.served = true;
    let header = json!({"v": PROTOCOL_V, "handover": 1, "fromVersion": deps.from_version, "hosts": hosts, "counts": counts});
    let wrote = write_frame(stream, header, &items);
    drop(items);
    own.wipe();
    drop(app);
    drop(retire);
    if let Err(e) = wrote {
        (deps.record)(Event::Ack { result: "none".into(), reason: Some(format!("the bundle didn't go out: {e}")) });
        return End::Broken(e.to_string());
    }
    let _ = stream.set_read_timeout(Some(ACK_TIMEOUT));
    let (result, reason) = match read_frame(stream) {
        Ok(ack) => {
            let r = ack.str_field("result").unwrap_or("");
            let reason = ack.str_field("reason").map(str::to_string);
            if [ACK_STORED, ACK_REFUSED, ACK_ROLLED_BACK].contains(&r) && ack.entries.is_empty() {
                (r.to_string(), reason)
            } else {
                ("none".to_string(), Some("an ack that isn't one".into()))
            }
        }
        Err(e) => ("none".to_string(), Some(format!("no ack: {e}"))),
    };
    (deps.record)(Event::Ack { result: result.clone(), reason });
    End::Served { ack: result }
}

/// Handle one connection.
pub fn handle(mut stream: UnixStream, deps: &Deps, arm: &mut Arm) -> End {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
    // The peer as it connected (its audit token).
    let mut peer = match deps.inspector.capture(&stream) {
        Ok(p) => p,
        Err(e) => return refuse(&mut stream, deps, refusal("peer-check:capture", e)),
    };
    let f = match read_frame(&mut stream) {
        Ok(f) => f,
        Err(e) => {
            (deps.audit_refused)("bad-frame", &e.to_string());
            return End::Broken(e.to_string());
        }
    };
    if f.header.get("v").and_then(Value::as_u64) != Some(PROTOCOL_V) {
        return refuse(&mut stream, deps, refusal("bad-version", "not handover v1"));
    }
    match f.str_field("verb") {
        Some(VERB_APP_SET) => {
            let who = Identity::K2App;
            if let Err(r) = hold_to(&mut peer, &who, deps) {
                return refuse(&mut stream, deps, r);
            }
            take_app_set(&mut stream, deps, arm, f)
        }
        Some(VERB_RECEIVE) => {
            if !f.entries.is_empty() {
                return refuse(&mut stream, deps, refusal("bad-frame", "a receive carries nothing"));
            }
            drop(f);
            let who = Identity::Receiver { floor: deps.floor.clone(), k5_app: deps.k5_app.clone() };
            let facts = match hold_to(&mut peer, &who, deps) {
                Ok(f) => f,
                Err(r) => return refuse(&mut stream, deps, r),
            };
            serve_bundle(&mut stream, deps, arm, peer, &who, facts)
        }
        other => {
            let v = other.unwrap_or("").chars().take(32).collect::<String>();
            refuse(&mut stream, deps, refusal("verb-not-allowed", format!("verb {v:?}")))
        }
    }
}

/// Serve on `listener` until the bundle went out, `deadline` passes, or
/// `stop` is set. One connection at a time.
pub fn serve_until(listener: &UnixListener, deps: &Deps, arm: &mut Arm, deadline: Instant, stop: &AtomicBool) -> Option<End> {
    if listener.set_nonblocking(true).is_err() {
        return None;
    }
    let mut last = None;
    while Instant::now() < deadline && !stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, _)) => {
                let _ = stream.set_nonblocking(false);
                let end = handle(stream, deps, arm);
                let done = matches!(end, End::Served { .. }) || arm.served();
                last = Some(end);
                if done {
                    break;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(100)),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    }
    arm.wipe();
    last
}

/// A server's `serverId` from its `/boot-status` body, counted only from
/// the full view (the answer to a valid credential); the compat and public
/// views, which answer anyone, never count (PRD 8; T17c). The id joins
/// saved entries for display only; it never moves a sign-in.
pub fn server_id_from_boot_status(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    if v.get("view").and_then(Value::as_str) != Some("full") {
        return None;
    }
    v.get("serverId").and_then(Value::as_str).filter(|s| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_hexdigit())).map(str::to_string)
}

/// K2's app's whole client side: check that the socket's listener is K2's
/// own daemon (its audit token, captured at connect), and only then send
/// the items. A listener that isn't (a program that took the path) gets
/// nothing.
pub fn send_app_set_to_k2_daemon(
    stream: &mut UnixStream,
    inspector: &dyn PeerInspector,
    own_uid: u32,
    hosts: Value,
    items: &[(SecretEntry, &[u8])],
) -> Result<serde_json::Map<String, Value>, String> {
    let mut peer = inspector.capture(stream)?;
    let who = Identity::K2Daemon;
    let facts = peer.facts(&who)?;
    check(&who, &facts, own_uid).map_err(|r| format!("the handover socket isn't K2's daemon ({r})"))?;
    send_app_set(stream, hosts, items)
}

/// The client side of `app-set`, unchecked: only
/// [`send_app_set_to_k2_daemon`] calls it, after the listener check.
fn send_app_set(stream: &mut UnixStream, hosts: Value, items: &[(SecretEntry, &[u8])]) -> Result<serde_json::Map<String, Value>, String> {
    let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
    write_frame(stream, json!({"v": PROTOCOL_V, "verb": VERB_APP_SET, "hosts": hosts}), items).map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    let reply = read_frame(stream).map_err(|e| e.to_string())?;
    if !reply.entries.is_empty() {
        return Err("the daemon's answer carried secrets".into());
    }
    Ok(reply.header)
}

#[cfg(test)]
#[path = "serve_tests.rs"]
mod tests;
