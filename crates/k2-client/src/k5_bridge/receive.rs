//! K5's side of the handover: the helper `K5 Handover.app`
//! (`dev.k5.app.handover`) that receives what K2 0.46.20 serves and writes
//! it as K5's own keychain items (PRD 6.3–6.7, 6.9 steps 2 and 6; C6).
//!
//! The helper is started by K5's app (the takeover engine) and takes three
//! verbs on its control pipe, one JSON object per line: `start`,
//! `write-vault`, `abort` ([`control`]). Nothing secret ever goes back up
//! the pipe: the answers carry names, counts, the server list and the
//! served session's SHA-256 (the handoff file's `session_sha`).
//!
//! **`start`** (step 2):
//! 1. refused when K5 already committed (its marker, or an import record
//!    that says `stored`);
//! 2. connects to `<real home>/.k2/run/k5-handover.sock` (the user
//!    record's home, never an environment variable) and holds the
//!    listener, by its audit token captured at connect, to K2's daemon at
//!    or above the bridge: Developer ID `dev.k2.app.daemon`, valid,
//!    hardened runtime, not debugged, no `get-task-allow`, a signed version
//!    of at least 0.46.20 read from the running code (cdhash match), brand
//!    mark `k2`, same user ([`Identity::K2Bridge`]). A program that took
//!    the socket's path is asked nothing;
//! 3. sends `receive` and reads the bundle into one locked buffer
//!    ([`super::secret_buf::SecretBuf`]); checks every item against K2's
//!    exact names ([`check_bundle`]): each sign-in names a saved host and
//!    is bound to that host's exact origin, the vault items are K2's
//!    `dev.k2.vault` ones, the retire secret is there once;
//! 4. writes the non-vault items (the K2 Connect sign-in, server sign-ins
//!    and passwords, voice device keys) under this build's names by
//!    **delete, add, check** ([`crate::keychain_exact::write_exact`]): any
//!    item at the name goes first, the new one trusts only its K5 readers
//!    (by designated requirement), and its access list and data are read
//!    back. A list that isn't exactly that deletes what this run wrote
//!    and refuses (`keychain-item-squatted`);
//! 5. holds the vault key in memory. It sends K2 no `stored`: K2 is
//!    stopped before K5 commits, so a `stored` would outlive a switch that
//!    is rolled back later and block the person's next try. With no ack,
//!    K2 keeps its refresh freeze (its serve record) and allows a new arm.
//!    A refused bundle is acked `refused`; an `abort` while K2 still
//!    listens is acked `rolled-back` (both lift K2's freeze: K5 never used
//!    the sign-in).
//!
//! **`write-vault`** (step 6) carries no payload, works once, only after a
//! checked bundle, only once the K2 daemon it received from is gone (pid
//! and pid version), and never after a commit. It writes `dev.k5.vault`:
//! `k2-retire`, `anchor`, `kek.next`, then `kek` last, each by delete, add,
//! check, trusting K5's daemon only; then wipes the buffer.
//!
//! **`abort`**, or the control pipe closing before `write-vault`: deletes
//! every item this run wrote (vault items first), acks `rolled-back` when
//! K2 still listens, wipes the buffer.
//!
//! Platform calls sit behind [`Env`]; the macOS one is [`mac_env`]. The
//! rules run in tests on any Unix against K2's real serve code.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use serde_json::{json, Value};

use super::frame::{read_frame, tag, write_header, Frame};
use super::peer::{check, CapturedPeer, Identity, PeerInspector, Refusal};
use super::version::Version;
use super::PROTOCOL_V;
use crate::keychain_exact::{write_exact_pinned, ExactError, ExactItems, PinnedReader, ReadBack};

pub mod control;

/// K2's names, exactly as K2 0.46.20 serves them (brand k2's).
pub mod k2 {
    /// K2's home folder under the user's home.
    pub const HOME_DIR: &str = ".k2";
    pub const VAULT: &str = "dev.k2.vault";
    pub const CONNECT: &str = "dev.k2.connect.account";
    /// The K2 Connect sign-in's account (`serve::CONNECT_ACCOUNT`).
    pub const CONNECT_ACCOUNT: &str = "session";
    pub const HOST_TOKEN: &str = "dev.k2.connect.host-token";
    pub const HOST_PASSWORD: &str = "dev.k2.connect.host-password";
    pub const VOICE: &str = "dev.k2.voice.device";
    /// The retire secret's line in the frame.
    pub const RETIRE_SERVICE: &str = "k5-handover";
    pub const RETIRE_ACCOUNT: &str = "retire";
}

/// K5's account for the retire secret, in its vault service (PRD 6.5).
pub const K5_RETIRE_ACCOUNT: &str = "k2-retire";
/// The vault's accounts, in the order `write-vault` writes them (`kek`
/// last, PRD 6.7).
pub const VAULT_WRITE_ORDER: [&str; 4] = [K5_RETIRE_ACCOUNT, "anchor", "kek.next", "kek"];
/// How long one request or reply may take on the K2 socket (K2 reads its
/// keychain between the two).
pub const IO_TIMEOUT: Duration = Duration::from_secs(60);
/// The longest host id, account name or server id taken.
const MAX_NAME: usize = 256;

/// The lowest K2 the helper takes a bundle from: the bridge
/// (`brand/k2-bridge-version.txt`).
pub fn k2_floor() -> Version {
    Version::parse(crate::takeover_marker::bridge_version()).expect("the bridge version parses")
}

/// The K5 names this build writes (the brand's keychain services).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct K5Names {
    pub vault: String,
    pub connect: String,
    pub host_token: String,
    pub host_password: String,
    pub voice: String,
}

impl K5Names {
    /// This build's (brand k5: `dev.k5.*`).
    pub fn this_build() -> K5Names {
        use crate::brand::ids;
        K5Names {
            vault: ids::KEYCHAIN_VAULT.into(),
            connect: ids::KEYCHAIN_CONNECT_ACCOUNT.into(),
            host_token: ids::KEYCHAIN_CONNECT_HOST_TOKEN.into(),
            host_password: ids::KEYCHAIN_CONNECT_HOST_PASSWORD.into(),
            voice: ids::KEYCHAIN_VOICE_DEVICE.into(),
        }
    }
}

/// Who reads a K5 item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reader {
    /// K5's app (server sign-ins, passwords, voice device keys).
    App,
    /// K5's app and daemon (the K2 Connect sign-in: both read and renew it).
    AppAndDaemon,
    /// K5's daemon (the vault key items).
    Daemon,
}

/// K5's two reader programs, each pinned to its code identity: the binary
/// at the path must carry exactly our team's Developer ID designated
/// requirement for its identifier (`dev.k5.app`, `dev.k5.app.daemon`), or
/// nothing is written. A copied helper in some other folder, with other
/// programs beside it, writes nothing for them (M1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Readers {
    pub app: PinnedReader,
    pub daemon: PinnedReader,
}

impl Readers {
    pub fn pinned(&self, r: Reader) -> Vec<PinnedReader> {
        match r {
            Reader::App => vec![self.app.clone()],
            Reader::AppAndDaemon => vec![self.app.clone(), self.daemon.clone()],
            Reader::Daemon => vec![self.daemon.clone()],
        }
    }

    /// The readers beside a helper running at `exe`
    /// (`K5.app/Contents/Helpers/K5 Handover.app/Contents/MacOS/…`): the
    /// app and its bundled daemon, as K5's own app names them for the
    /// sign-in item (`account_session::bundle_peer_binaries`), pinned to
    /// `dev.k5.app` and `dev.k5.app.daemon` of our team.
    pub fn beside(exe: &Path) -> Option<Readers> {
        use super::peer::{designated_requirement, K5_APP_ID, K5_DAEMON_ID};
        let peers = crate::account_session::bundle_peer_binaries(exe);
        match peers.as_slice() {
            [app, daemon] => Some(Readers {
                app: PinnedReader { path: app.clone(), requirement: designated_requirement(K5_APP_ID) },
                daemon: PinnedReader { path: daemon.clone(), requirement: designated_requirement(K5_DAEMON_ID) },
            }),
            _ => None,
        }
    }
}

/// One saved server, as K2's proven header lists it. Not secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub host_id: String,
    /// The exact origin (`https://host:port`) its sign-in is bound to.
    pub origin: String,
    pub secure: bool,
    /// From the full `/boot-status` view over verified TLS only (K2 sends
    /// it for secure hosts only); for joining entries on screen, never for
    /// moving a sign-in.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server_id: Option<String>,
    /// Whether a token and a password came for it.
    pub has_token: bool,
    pub has_password: bool,
}

/// When an item is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// At `start` (step 2).
    Now,
    /// At `write-vault` (step 6).
    Vault,
}

/// One K5 item to write from one bundle entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// The bundle entry's index.
    pub entry: usize,
    pub service: String,
    pub account: String,
    pub reader: Reader,
    pub phase: Phase,
    /// A server sign-in's origin, bound into the item's own data
    /// ([`bound_secret`]): K5 uses it only for that origin.
    pub bind_origin: Option<String>,
}

/// The prefix of a server sign-in bound to its origin inside the keychain
/// item's data: `k5o1\n<origin>\n<secret>`. The address lives in the
/// secret item itself, never only in a same-user file (the record, the
/// WebView's list), so an edited list can't send it elsewhere: K5's app
/// unwraps it only for that exact origin (`k5-k2-import.ts`).
pub const BOUND_PREFIX: &str = "k5o1\n";

/// `k5o1\n<origin>\n<secret>`, wiped on drop.
pub fn bound_secret(origin: &str, secret: &[u8]) -> zeroize::Zeroizing<Vec<u8>> {
    let mut v = zeroize::Zeroizing::new(Vec::with_capacity(BOUND_PREFIX.len() + origin.len() + 1 + secret.len()));
    v.extend_from_slice(BOUND_PREFIX.as_bytes());
    v.extend_from_slice(origin.as_bytes());
    v.push(b'\n');
    v.extend_from_slice(secret);
    v
}

/// A checked bundle: what to write, and the not-secret facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checked {
    pub from_version: String,
    pub hosts: Vec<Host>,
    /// Non-vault items in the bundle's order, then the vault items in
    /// [`VAULT_WRITE_ORDER`].
    pub plan: Vec<Planned>,
    /// The entry of the K2 Connect sign-in, if one came.
    pub connect_entry: Option<usize>,
    /// Whether K2 had a vault key.
    pub vault: bool,
}

fn refusal(code: &'static str, detail: impl Into<String>) -> Refusal {
    Refusal { code, detail: detail.into() }
}

fn bad(detail: impl Into<String>) -> Refusal {
    refusal("bad-bundle", detail)
}

/// A name the helper takes: not empty, not long, no control characters.
fn sane(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_NAME && !s.chars().any(char::is_control)
}

/// The origin rule K2's serve applies (`serve::plain_origin`): `https://`
/// or `http://`, a host, an explicit port, nothing after.
pub fn plain_origin(s: &str) -> bool {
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

fn header_u64(f: &Frame, key: &str) -> Option<u64> {
    f.header.get(key).and_then(Value::as_u64)
}

/// Check a bundle against K2's exact names and make the write plan under
/// `names`. Nothing is written here.
pub fn check_bundle(f: &Frame, names: &K5Names) -> Result<Checked, Refusal> {
    if header_u64(f, "v") != Some(PROTOCOL_V) || header_u64(f, "handover") != Some(1) {
        return Err(bad("not a handover v1 bundle"));
    }
    let from_version = f.str_field("fromVersion").ok_or_else(|| bad("no fromVersion"))?.to_string();
    if !super::version::meets_floor(&from_version, &k2_floor()) {
        return Err(refusal("k2-too-old", format!("K2 {from_version} is below {}", k2_floor())));
    }
    // The saved servers.
    let list = match f.header.get("hosts") {
        None => Vec::new(),
        Some(Value::Array(a)) => a.clone(),
        Some(_) => return Err(bad("hosts isn't a list")),
    };
    let mut hosts: Vec<Host> = Vec::with_capacity(list.len());
    for h in &list {
        let id = h.get("hostId").and_then(Value::as_str).filter(|s| sane(s)).ok_or_else(|| bad("a host without a usable id"))?;
        let origin = h.get("origin").and_then(Value::as_str).ok_or_else(|| bad("a host without an origin"))?;
        if !plain_origin(origin) {
            return Err(bad(format!("{origin:?} isn't an origin")));
        }
        let secure = h.get("secure").and_then(Value::as_bool).ok_or_else(|| bad("a host without its secure flag"))?;
        if secure != origin.starts_with("https://") {
            return Err(bad(format!("host {id}'s secure flag doesn't match its origin")));
        }
        if hosts.iter().any(|x| x.host_id == id) {
            return Err(bad(format!("host {id} twice")));
        }
        // An id is kept only for a secure host and only in its one form
        // (hex, as K2's reader takes it); anything else is dropped, never
        // a refusal: the id only joins entries on screen.
        let server_id = h
            .get("serverId")
            .and_then(Value::as_str)
            .filter(|s| secure && !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase);
        hosts.push(Host { host_id: id.to_string(), origin: origin.to_string(), secure, server_id, has_token: false, has_password: false });
    }
    // The items.
    let mut now: Vec<Planned> = Vec::new();
    let mut vault: [Option<usize>; 4] = [None; 4];
    let mut connect_entry = None;
    let mut seen_voice: Vec<&str> = Vec::new();
    for (i, (e, range)) in f.entries.iter().enumerate() {
        let len = range.len();
        if len == 0 {
            return Err(bad(format!("an empty {}/{}", e.service, e.account)));
        }
        let no_origin = || if e.origin.is_some() { Err(bad(format!("{}/{} carries an origin", e.service, e.account))) } else { Ok(()) };
        let slot = |account: &str| VAULT_WRITE_ORDER.iter().position(|a| *a == account).expect("a vault account");
        match e.tag {
            tag::VAULT_KEK | tag::VAULT_KEK_NEXT | tag::VAULT_ANCHOR => {
                let want = match e.tag {
                    tag::VAULT_KEK => "kek",
                    tag::VAULT_KEK_NEXT => "kek.next",
                    _ => "anchor",
                };
                if e.service != k2::VAULT || e.account != want {
                    return Err(bad(format!("a vault item named {}/{}", e.service, e.account)));
                }
                no_origin()?;
                if want != "anchor" && len != 32 {
                    return Err(bad(format!("a vault key of {len} bytes")));
                }
                if want == "anchor" && len > 4096 {
                    return Err(bad("an anchor larger than 4096 bytes"));
                }
                let s = slot(want);
                if vault[s].replace(i).is_some() {
                    return Err(bad(format!("{want} twice")));
                }
            }
            tag::RETIRE_SECRET => {
                if e.service != k2::RETIRE_SERVICE || e.account != k2::RETIRE_ACCOUNT {
                    return Err(bad("a retire secret under another name"));
                }
                no_origin()?;
                if len != 32 {
                    return Err(bad(format!("a retire secret of {len} bytes")));
                }
                if vault[0].replace(i).is_some() {
                    return Err(bad("the retire secret twice"));
                }
            }
            tag::CONNECT_ACCOUNT => {
                if e.service != k2::CONNECT || e.account != k2::CONNECT_ACCOUNT {
                    return Err(bad(format!("a K2 Connect sign-in named {}/{}", e.service, e.account)));
                }
                no_origin()?;
                if connect_entry.replace(i).is_some() {
                    return Err(bad("the K2 Connect sign-in twice"));
                }
                now.push(Planned { entry: i, service: names.connect.clone(), account: k2::CONNECT_ACCOUNT.into(), reader: Reader::AppAndDaemon, phase: Phase::Now, bind_origin: None });
            }
            tag::HOST_TOKEN | tag::HOST_PASSWORD => {
                let (service, target) = if e.tag == tag::HOST_TOKEN { (k2::HOST_TOKEN, &names.host_token) } else { (k2::HOST_PASSWORD, &names.host_password) };
                if e.service != service {
                    return Err(bad(format!("a server sign-in under {}", e.service)));
                }
                let host = hosts.iter_mut().find(|h| h.host_id == e.account).ok_or_else(|| bad(format!("a sign-in for unknown host {}", e.account)))?;
                // Bound to the host's exact saved origin (PRD 8, M4).
                if e.origin.as_deref() != Some(host.origin.as_str()) {
                    return Err(bad(format!("host {}'s sign-in isn't bound to its saved origin", e.account)));
                }
                let seen = if e.tag == tag::HOST_TOKEN { &mut host.has_token } else { &mut host.has_password };
                if std::mem::replace(seen, true) {
                    return Err(bad(format!("host {}'s sign-in twice", e.account)));
                }
                now.push(Planned { entry: i, service: target.clone(), account: e.account.clone(), reader: Reader::App, phase: Phase::Now, bind_origin: Some(host.origin.clone()) });
            }
            tag::VOICE_DEVICE => {
                if e.service != k2::VOICE || !sane(&e.account) {
                    return Err(bad(format!("a voice key named {}/{}", e.service, e.account)));
                }
                no_origin()?;
                if seen_voice.contains(&e.account.as_str()) {
                    return Err(bad(format!("voice key {} twice", e.account)));
                }
                seen_voice.push(&e.account);
                now.push(Planned { entry: i, service: names.voice.clone(), account: e.account.clone(), reader: Reader::App, phase: Phase::Now, bind_origin: None });
            }
            other => return Err(bad(format!("an unknown item kind {other}"))),
        }
    }
    if vault[0].is_none() {
        return Err(bad("no retire secret"));
    }
    let has_kek = vault[3].is_some();
    if !has_kek && (vault[1].is_some() || vault[2].is_some()) {
        return Err(bad("vault items without the vault key"));
    }
    let mut plan = now;
    for (s, account) in VAULT_WRITE_ORDER.iter().enumerate() {
        if let Some(i) = vault[s] {
            plan.push(Planned { entry: i, service: names.vault.clone(), account: (*account).to_string(), reader: Reader::Daemon, phase: Phase::Vault, bind_origin: None });
        }
    }
    Ok(Checked { from_version, hosts, plan, connect_entry, vault: has_kek })
}

/// What the helper needs from the system.
pub trait Env {
    /// Connect to K2's handover socket in the real home.
    fn connect(&self) -> std::io::Result<UnixStream>;
    fn inspector(&self) -> &dyn PeerInspector;
    fn items(&self) -> &dyn ExactItems;
    fn uid(&self) -> u32;
    fn readers(&self) -> &Readers;
    fn names(&self) -> &K5Names;
    /// K5 has committed on this computer: its marker, or an import record
    /// that says `stored`, in the real K5 home. Fail closed: a check that
    /// can't be made answers `true`.
    fn committed(&self) -> bool;
}

/// A refusal on the control pipe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub reason: String,
    pub detail: String,
}

impl From<Refusal> for Refused {
    fn from(r: Refusal) -> Refused {
        Refused { reason: r.code.to_string(), detail: r.detail }
    }
}

fn refused(reason: impl Into<String>, detail: impl Into<String>) -> Refused {
    Refused { reason: reason.into(), detail: detail.into() }
}

/// `start`'s answer. Not secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Received {
    pub from_version: String,
    pub hosts: Vec<Host>,
    /// `service/account` of each item written now.
    pub written: Vec<String>,
    /// Whether a vault key came (it is written at `write-vault`).
    pub vault: bool,
    /// Hex SHA-256 of the served K2 Connect sign-in, as K2's serve record
    /// keeps it (the handoff file's `session_sha`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_sha256: Option<String>,
    /// The K2 daemon the bundle came from.
    pub k2_version: String,
    pub k2_cdhash: String,
}

/// `write-vault`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultWritten {
    pub written: Vec<String>,
}

/// `abort`'s answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Aborted {
    pub deleted: Vec<String>,
    /// Items that couldn't be deleted (K5's next launch retries, PRD 12.2).
    pub left: Vec<String>,
    /// Whether K2 got `rolled-back`.
    pub acked: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Fresh,
    Received,
    Done,
    Ended,
}

/// One handover, from `start` to `write-vault` or `abort`.
pub struct Receiver<'a> {
    env: &'a dyn Env,
    state: State,
    bundle: Option<Frame>,
    checked: Option<Checked>,
    /// The connection to K2's daemon, kept for an ack until `abort` or the
    /// end.
    k2: Option<UnixStream>,
    k2_peer: Option<Box<dyn CapturedPeer>>,
    /// `(service, account)` of every item this run wrote, in order.
    written: Vec<(String, String)>,
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn write_error(service: &str, account: &str, e: &ExactError) -> Refused {
    match e {
        ExactError::AccessMismatch(d) | ExactError::Verify(d) => refused("keychain-item-squatted", format!("{service}/{account}: {d}")),
        ExactError::Exists => refused("keychain-item-squatted", format!("{service}/{account}: an item came back at the name")),
        // errSecInteractionNotAllowed / errSecAuthFailed: a write that would ask.
        ExactError::Status { status: -25308 | -25293, .. } => refused("keychain-would-prompt", format!("{service}/{account}: {e}")),
        ExactError::NoIdentity(d) => refused(READERS_NOT_OURS, format!("{service}/{account}: {d}")),
        other => refused("keychain-error", format!("{service}/{account}: {other}")),
    }
}

/// The refusal when K5's app or daemon beside the helper isn't our signed
/// program (M1).
pub const READERS_NOT_OURS: &str = "k5-readers-not-ours";

impl<'a> Receiver<'a> {
    pub fn new(env: &'a dyn Env) -> Receiver<'a> {
        Receiver { env, state: State::Fresh, bundle: None, checked: None, k2: None, k2_peer: None, written: Vec::new() }
    }

    /// Whether the vault key was written (the run is done).
    pub fn done(&self) -> bool {
        self.state == State::Done
    }

    /// Step 2.
    pub fn start(&mut self) -> Result<Received, Refused> {
        if self.state != State::Fresh {
            return Err(refused("start-again", "this helper already started"));
        }
        // Whatever happens next, a second start is refused.
        self.state = State::Ended;
        if self.env.committed() {
            return Err(refused("already-committed", "K5 already took over on this computer"));
        }
        // K5's app and daemon beside this helper must be our signed
        // programs before K2 is asked for anything (M1).
        let r = self.env.readers();
        if let Err(e) = crate::keychain_exact::pinned_apps(self.env.items(), &[r.app.clone(), r.daemon.clone()]) {
            return Err(refused(READERS_NOT_OURS, e.to_string()));
        }
        let mut stream = self.env.connect().map_err(|e| refused("k2-not-armed", format!("K2 isn't waiting for the handover ({e})")))?;
        let _ = stream.set_read_timeout(Some(IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(IO_TIMEOUT));
        // The listener, as it was when this helper connected.
        let mut peer = self.env.inspector().capture(&stream).map_err(|e| refused("peer-check:capture", e))?;
        let who = Identity::K2Bridge { floor: k2_floor() };
        let facts = peer.facts(&who).map_err(|e| refused("peer-check:read", e))?;
        check(&who, &facts, self.env.uid())?;
        write_header(&mut stream, json!({"v": PROTOCOL_V, "verb": super::VERB_RECEIVE})).map_err(|e| refused("k2-socket", e.to_string()))?;
        let frame = read_frame(&mut stream).map_err(|e| refused("k2-socket", e.to_string()))?;
        if frame.str_field("result") == Some("refused") {
            let why = frame.str_field("reason").unwrap_or("").chars().filter(|c| !c.is_control()).take(80).collect::<String>();
            return Err(refused(format!("k2-refused:{why}"), "K2's daemon refused this helper"));
        }
        let checked = match check_bundle(&frame, self.env.names()) {
            Ok(c) => c,
            Err(r) => {
                let _ = write_header(&mut stream, json!({"v": PROTOCOL_V, "result": super::records::ACK_REFUSED, "reason": r.code, "counts": {}}));
                return Err(r.into());
            }
        };
        // Step 2's items, delete-add-check each.
        for p in checked.plan.iter().filter(|p| p.phase == Phase::Now) {
            let readers = self.env.readers().pinned(p.reader);
            let bound = p.bind_origin.as_deref().map(|o| bound_secret(o, frame.secret(p.entry)));
            let data: &[u8] = bound.as_deref().map(|v| v.as_slice()).unwrap_or_else(|| frame.secret(p.entry));
            // The sign-in item lands under this build's label, the one its
            // own session writes use: nothing ever relabels it later.
            let label = (checked.connect_entry == Some(p.entry)).then_some(crate::account_session::ACCOUNT_KEYCHAIN_LABEL);
            if let Err(e) = write_exact_pinned(self.env.items(), &p.service, &p.account, label, data, &readers, ReadBack::AccessOnly) {
                let why = write_error(&p.service, &p.account, &e);
                self.undo_written();
                let _ = write_header(&mut stream, json!({"v": PROTOCOL_V, "result": super::records::ACK_REFUSED, "reason": why.reason, "counts": {}}));
                return Err(why);
            }
            self.written.push((p.service.clone(), p.account.clone()));
        }
        let session_sha256 = checked.connect_entry.map(|i| super::records::session_sha256(frame.secret(i)));
        let received = Received {
            from_version: checked.from_version.clone(),
            hosts: checked.hosts.clone(),
            written: self.written.iter().map(|(s, a)| format!("{s}/{a}")).collect(),
            vault: checked.vault,
            session_sha256,
            k2_version: facts.signed_version.clone().unwrap_or_default(),
            k2_cdhash: facts.running_cdhash.as_deref().map(hex).unwrap_or_default(),
        };
        self.bundle = Some(frame);
        self.checked = Some(checked);
        self.k2 = Some(stream);
        self.k2_peer = Some(peer);
        self.state = State::Received;
        Ok(received)
    }

    /// Step 6.
    pub fn write_vault(&mut self) -> Result<VaultWritten, Refused> {
        match self.state {
            State::Received => {}
            State::Done => return Err(refused("write-vault-again", "the vault key was already written")),
            _ => return Err(refused("write-vault-before-bundle", "no checked bundle")),
        }
        if self.env.committed() {
            return Err(refused("already-committed", "K5 already took over on this computer"));
        }
        // Only once the K2 daemon the bundle came from is gone. Not final:
        // the engine asks again after it stopped K2.
        let running = self.k2_peer.as_ref().map(|p| p.running()).unwrap_or(Ok(true));
        match running {
            Ok(false) => {}
            Ok(true) => return Err(refused("k2-still-running", "K2's daemon still runs; the vault key is written once it has stopped")),
            Err(e) => return Err(refused("k2-still-running", format!("can't tell whether K2's daemon stopped ({e})"))),
        }
        let (Some(frame), Some(checked)) = (self.bundle.as_ref(), self.checked.as_ref()) else {
            return Err(refused("write-vault-before-bundle", "no checked bundle"));
        };
        let mut wrote = Vec::new();
        let mut failed = None;
        for p in checked.plan.iter().filter(|p| p.phase == Phase::Vault) {
            let readers = self.env.readers().pinned(p.reader);
            match write_exact_pinned(self.env.items(), &p.service, &p.account, None, frame.secret(p.entry), &readers, ReadBack::AccessOnly) {
                Ok(()) => wrote.push((p.service.clone(), p.account.clone())),
                Err(e) => {
                    failed = Some(write_error(&p.service, &p.account, &e));
                    break;
                }
            }
        }
        if let Some(why) = failed {
            // Whatever of the vault went in goes again, `kek` first (the
            // reverse of the write order). The run ends here; the engine
            // undoes the rest.
            for (s, a) in wrote.iter().rev() {
                let _ = self.env.items().delete(s, a);
            }
            self.state = State::Ended;
            self.wipe();
            return Err(why);
        }
        let names: Vec<String> = wrote.iter().map(|(s, a)| format!("{s}/{a}")).collect();
        self.written.extend(wrote);
        self.state = State::Done;
        self.wipe();
        Ok(VaultWritten { written: names })
    }

    /// Undo: every item this run wrote goes (vault items first, `kek`
    /// first among them), K2 gets `rolled-back` if it still listens.
    pub fn abort(&mut self) -> Aborted {
        let (deleted, left) = self.undo_written();
        let mut acked = false;
        if let Some(mut s) = self.k2.take() {
            acked = write_header(&mut s, json!({"v": PROTOCOL_V, "result": super::records::ACK_ROLLED_BACK, "reason": "aborted", "counts": {}})).is_ok();
            let _ = s.flush();
        }
        self.state = State::Ended;
        self.wipe();
        Aborted { deleted, left, acked }
    }

    /// The control pipe closed: a run that wrote its vault key leaves it
    /// (the engine's journal owns it now); any other run is aborted.
    pub fn end(&mut self) -> Option<Aborted> {
        match self.state {
            State::Done | State::Fresh => {
                self.wipe();
                None
            }
            _ => Some(self.abort()),
        }
    }

    fn undo_written(&mut self) -> (Vec<String>, Vec<String>) {
        let (mut deleted, mut left) = (Vec::new(), Vec::new());
        let vault = self.env.names().vault.clone();
        let mut order: Vec<(String, String)> = std::mem::take(&mut self.written);
        order.reverse();
        // Vault items first (PRD 12.3.7 item 3), then the rest.
        order.sort_by_key(|(s, _)| *s != vault);
        for (s, a) in order {
            match self.env.items().delete(&s, &a) {
                Ok(()) => deleted.push(format!("{s}/{a}")),
                Err(e) => left.push(format!("{s}/{a}: {e}")),
            }
        }
        (deleted, left)
    }

    /// Wipe the bundle (its locked buffer zeroizes on drop) and drop the
    /// connection to K2.
    fn wipe(&mut self) {
        if let Some(mut f) = self.bundle.take() {
            f.secrets.wipe();
        }
        self.checked = None;
        self.k2 = None;
    }
}

impl Drop for Receiver<'_> {
    fn drop(&mut self) {
        self.wipe();
    }
}

/// Delete every item of K5's vault service, any account (PRD 12.2: K5's
/// next launch after an undo, before anything else; the undo itself).
/// Reads attributes only. Returns the accounts deleted.
pub fn delete_k5_vault_items(kc: &dyn super::keychain::Keychain, vault_service: &str) -> Result<Vec<String>, String> {
    let mut gone = Vec::new();
    let mut failed = Vec::new();
    // Every account is tried, past a failure; each failure is named.
    for a in kc.accounts(vault_service).map_err(|e| e.to_string())? {
        match kc.delete(vault_service, &a) {
            Ok(true) => gone.push(a),
            Ok(false) => {}
            Err(e) => failed.push(format!("{vault_service}/{a}: {e}")),
        }
    }
    let left = kc.accounts(vault_service).map_err(|e| e.to_string())?;
    if !failed.is_empty() || !left.is_empty() {
        return Err(left_error(failed, vault_service, &left));
    }
    Ok(gone)
}

/// The undo's error: each failed delete, and what is still there.
fn left_error(mut failed: Vec<String>, service: &str, left: &[String]) -> String {
    for a in left {
        if !failed.iter().any(|f| f.starts_with(&format!("{service}/{a}:"))) {
            failed.push(format!("{service}/{a}: still there after the delete"));
        }
    }
    failed.join("; ")
}

/// Delete every item the handover can have written under K5's names (the
/// undo, PRD 12.2 / 12.3.7): the vault items first, then the K2 Connect
/// session, the hosts' tokens and passwords and the voice keys, every
/// account of each service. Decided from the keychain, not from a file a
/// same-user program could edit. Attributes only. Refused once K5 has
/// committed (`committed`): K5's own sign-ins are never swept after that.
/// Returns `service/account` of each item deleted; one that can't be
/// deleted is an error naming it (the undo stays unfinished).
///
/// Kept wide on purpose, for the takeover lane (its caller, not wired
/// yet): before the commit K5 has written nothing of its own under these
/// five services (it isn't running as K5 yet), and a narrower list would
/// come from a same-user file or miss items a stopped handover wrote
/// before its record. `committed` is the caller's word: pass
/// [`committed_in`] for the real home, read just before the call.
pub fn delete_k5_handover_items(kc: &dyn super::keychain::Keychain, names: &K5Names, committed: bool) -> Result<Vec<String>, String> {
    if committed {
        return Err("K5 has committed: the handover's items are K5's own now".into());
    }
    let mut gone = Vec::new();
    // 0.47.3: every item of every service is tried, past a failure (one
    // refused delete left the vault key behind, 12-09), and each failure
    // is named in the error.
    let mut failed = Vec::new();
    for service in [&names.vault, &names.connect, &names.host_token, &names.host_password, &names.voice] {
        let accounts = match kc.accounts(service) {
            Ok(a) => a,
            Err(e) => {
                failed.push(format!("{service}: {e}"));
                continue;
            }
        };
        let mut this = Vec::new();
        for a in accounts {
            match kc.delete(service, &a) {
                Ok(true) => gone.push(format!("{service}/{a}")),
                Ok(false) => {}
                Err(e) => this.push(format!("{service}/{a}: {e}")),
            }
        }
        match kc.accounts(service) {
            Ok(left) if left.is_empty() && this.is_empty() => {}
            Ok(left) => failed.push(left_error(this, service, &left)),
            Err(e) => {
                failed.extend(this);
                failed.push(format!("{service}: {e}"));
            }
        }
    }
    if failed.is_empty() { Ok(gone) } else { Err(failed.join("; ")) }
}

/// The socket in `real_home`: `<real home>/.k2/run/k5-handover.sock`.
pub fn socket_in(real_home: &Path) -> PathBuf {
    real_home.join(k2::HOME_DIR).join(super::RUN_DIR).join(super::SOCKET_NAME)
}

/// Whether K5 has committed in `real_home`: a marker file at the top of
/// the real `~/.k5` (any file there counts: fail closed), or K5's import
/// record saying `stored`.
pub fn committed_in(real_home: &Path) -> bool {
    let k5 = crate::paths::k5_home_in(real_home);
    match std::fs::symlink_metadata(k5.join(crate::takeover_marker::MARKER_FILE)) {
        Ok(_) => return true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return true,
    }
    super::records::import_stored(&k5)
}

/// The real system: the login keychain in this process, the user record's
/// home, audit tokens through Security.framework.
#[cfg(target_os = "macos")]
pub mod mac_env {
    use super::*;

    pub struct MacEnv {
        pub real_home: PathBuf,
        pub readers: Readers,
        pub names: K5Names,
        items: crate::macos_keychain_exact::MacItems,
        inspector: super::super::mac::code::MacInspector,
    }

    impl MacEnv {
        /// From this process: the user record's home, the readers beside
        /// this helper's own executable, this build's names.
        pub fn this_process() -> Result<MacEnv, Refused> {
            let real_home = super::super::real_home::real_user_home().ok_or_else(|| refused("no-home", "this user has no home in the user record"))?;
            let exe = std::env::current_exe().map_err(|e| refused("no-readers", e.to_string()))?;
            let exe = std::fs::canonicalize(&exe).unwrap_or(exe);
            let readers = Readers::beside(&exe).ok_or_else(|| refused("no-readers", format!("{} isn't inside K5.app's Helpers", exe.display())))?;
            for p in [&readers.app.path, &readers.daemon.path] {
                if !p.is_file() {
                    return Err(refused("no-readers", format!("{} is missing", p.display())));
                }
            }
            Ok(MacEnv {
                real_home,
                readers,
                names: K5Names::this_build(),
                items: crate::macos_keychain_exact::MacItems::default(),
                inspector: super::super::mac::code::MacInspector,
            })
        }
    }

    impl Env for MacEnv {
        fn connect(&self) -> std::io::Result<UnixStream> {
            UnixStream::connect(socket_in(&self.real_home))
        }
        fn inspector(&self) -> &dyn PeerInspector {
            &self.inspector
        }
        fn items(&self) -> &dyn ExactItems {
            &self.items
        }
        fn uid(&self) -> u32 {
            // SAFETY: getuid has no preconditions.
            unsafe { libc::getuid() }
        }
        fn readers(&self) -> &Readers {
            &self.readers
        }
        fn names(&self) -> &K5Names {
            &self.names
        }
        fn committed(&self) -> bool {
            committed_in(&self.real_home)
        }
    }
}

#[cfg(test)]
#[path = "receive_tests.rs"]
mod tests;
