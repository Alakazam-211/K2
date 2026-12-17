//! This box's names, as data from the control plane (multi-zone step A1).
//!
//! The relay-list answer ([`super::relay_list`]) may carry the names the
//! box has in each zone. This module parses them, keeps the last good set
//! in memory and on disk, and exposes it read-only. Step A2 adds the only
//! way the rest of the daemon reads them: the switch ([`Mode`]) and the
//! seam ([`primary_host`], [`hosts`]). With the switch off, the seam
//! builds `<label>.k2.dev` exactly as before. Step A7 sends the primary
//! name in `X-K2-Subdomain` when the switch is on ([`identity_header`]),
//! and every later use comes with its own sign-off. So with the fields absent, which is every answer today,
//! behaviour is the same as before this module existed.
//!
//! **Wire** (additive under the relay list's `v:1`; unknown fields stay
//! ignored):
//!
//! ```json
//! {"names":[{"zone":"globex.example","fqdn":"alice.globex.example",
//!            "features":{"e2e":true,"voice":true,"mail":false},
//!            "turn":"turn.alice.globex.example"}],
//!  "primaryZone":"globex.example","namesVersion":7,"namesStatus":"ok"}
//! ```
//!
//! - `namesStatus: "ok"`: replace the stored names with this list.
//! - `namesStatus: "none"`, with an empty or missing `names` and a newer
//!   `namesVersion`: the box has no names any more ([`BoxNames::Revoked`]).
//!   With the switch on, [`super::names_release`] acts on it (step A8):
//!   the box stops serving and keeps its files. Off, it is only recorded.
//! - `namesVersion`: a hash of the names (a JSON integer, 0 or more; K2 Web
//!   keeps it below 2^53), not a counter: there is no order. A different
//!   one REPLACES what is stored, never merges with it; the same one is a
//!   no-op. It goes back to
//!   the control plane on every fetch as [`HEADER_NAMES_VERSION`], so the
//!   answer can leave the names out when nothing changed.
//! - Anything else keeps what the box has: no `namesStatus`, an empty list
//!   without it, a malformed block, a non-200, a timeout, a 401.
//!
//! **Validation**, per entry: `zone` a lowercase hostname with at least two
//! labels; `fqdn` a lowercase hostname strictly under `zone` (never the
//! zone itself, never a wildcard: no field allows one); `turn`, when
//! present, the same rule; `features` an object of short lowercase words
//! to `true` or `false` (the ones that are true are the box's; unknown words
//! are kept for later steps; any other value drops the entry); one entry
//! per zone. A bad
//! entry is dropped with a log line and the rest kept. The whole block is
//! refused (and the stored names kept) only when it is malformed: no usable
//! version, `names` not a list, more than [`MAX_NAMES`] entries, no valid
//! entry left, or `primaryZone` not one of the kept zones.
//!
//! **The tenant check**: in a brand that isn't ours, every entry's zone
//! must be the brand's own box zone ([`TENANT_ZONE`]). One entry in any
//! other zone (k2.dev, k5.dev, another brand's) refuses the whole block,
//! and the box keeps the names it had: the answer is not for this tenant.
//! Our own brands take any zone (K2 Web's multi-zone names).
//!
//! **Store**: `tunnel-names.json` in the K2 home, 0600, written atomically,
//! holding the same wire block plus the fingerprint of the tunnel token it
//! was fetched with. It is read back through the same validator, and only
//! for the same token: a re-paired box (a new token) starts empty, and its
//! first answer replaces the store whatever its version. The stored names
//! are used only until the relay-list endpoint answers again.

use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::config::TunnelConfig;

/// Request header carrying the stored `namesVersion` back on each
/// relay-list fetch. Absent when the box holds no names.
pub const HEADER_NAMES_VERSION: &str = "X-K2-Names-Version";

/// Most entries accepted in one answer.
pub const MAX_NAMES: usize = 32;

/// Most feature words kept per entry.
const MAX_FEATURES: usize = 16;

/// The store file's own format version.
const STORE_V: u32 = 1;

/// One name of this box.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct NameEntry {
    /// The zone apex, lowercase (`globex.example`).
    pub zone: String,
    /// The box's name in that zone, lowercase (`alice.globex.example`).
    pub fqdn: String,
    /// The gates the control plane says the daemon may offer in this zone
    /// (`e2e`, `voice`, `nested`, `apps_edge`, `mail`, and any later word).
    /// A word that is absent means "don't offer it". On the wire (and in
    /// the store) an object of word to `true`/`false`; only the true ones
    /// are kept here, sorted.
    #[serde(serialize_with = "features_as_object")]
    pub features: Vec<String>,
    /// The voice (TURN) name in this zone, when the zone has one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub turn: Option<String>,
}

/// Write the enabled features as the wire's object (`{"e2e": true, ...}`).
fn features_as_object<S: serde::Serializer>(f: &[String], ser: S) -> Result<S::Ok, S::Error> {
    use serde::ser::SerializeMap;
    let mut m = ser.serialize_map(Some(f.len()))?;
    for w in f {
        m.serialize_entry(w, &true)?;
    }
    m.end()
}

/// A validated list of this box's names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Names {
    /// `namesVersion`.
    pub version: u64,
    /// `primaryZone`; always the zone of one entry.
    pub primary_zone: String,
    /// The entries, in the order received.
    pub entries: Vec<NameEntry>,
}

impl Names {
    /// The entry of the primary zone.
    pub fn primary(&self) -> &NameEntry {
        self.entries
            .iter()
            .find(|e| e.zone == self.primary_zone)
            .expect("a validated list holds its primary zone")
    }
}

/// What the box knows about its names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BoxNames {
    /// `namesStatus: "ok"`: these are the box's names.
    Active(Names),
    /// `namesStatus: "none"`: the control plane says the box has no names
    /// any more, as of this version.
    Revoked {
        /// The `namesVersion` that said so.
        version: u64,
    },
}

impl BoxNames {
    /// The `namesVersion` behind this state.
    pub fn version(&self) -> u64 {
        match self {
            BoxNames::Active(n) => n.version,
            BoxNames::Revoked { version } => *version,
        }
    }
}

/// What one relay-list answer said about the names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NamesAnswer {
    /// No names block (every server today, or "unchanged"): keep.
    Absent,
    /// A names block that can't be used: keep, and log why.
    Malformed(String),
    /// A usable answer, with a line for each entry that was dropped.
    Usable {
        /// The new state.
        names: BoxNames,
        /// Why each dropped entry was dropped.
        dropped: Vec<String>,
    },
}

/// The names fields as they arrive. Loose types on purpose: a bad names
/// block is reported here and never fails the relay list around it.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub(crate) struct WireNames {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) names: Option<Value>,
    #[serde(
        default,
        rename = "primaryZone",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) primary_zone: Option<Value>,
    #[serde(
        default,
        rename = "namesVersion",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) names_version: Option<Value>,
    #[serde(
        default,
        rename = "namesStatus",
        skip_serializing_if = "Option::is_none"
    )]
    pub(crate) names_status: Option<Value>,
}

// ── Parse + validate ──────────────────────────────────────────────────

/// A lowercase DNS hostname (no IP literal, no wildcard).
fn lower_hostname(s: &str) -> bool {
    !s.bytes().any(|b| b.is_ascii_uppercase())
        && s.parse::<std::net::IpAddr>().is_err()
        && super::relay_list::valid_host(s)
}

/// `name` is a lowercase hostname strictly under `zone`.
fn under_zone(name: &str, zone: &str) -> bool {
    lower_hostname(name)
        && name.len() > zone.len() + 1
        && name.ends_with(zone)
        && name.as_bytes()[name.len() - zone.len() - 1] == b'.'
}

fn feature_word(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 32
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

fn parse_entry(v: &Value) -> Result<NameEntry, String> {
    let obj = v.as_object().ok_or("not an object")?;
    let text = |k: &str| obj.get(k).and_then(Value::as_str);
    let zone = text("zone").ok_or("no zone")?;
    if !lower_hostname(zone) || !zone.contains('.') {
        return Err(format!(
            "zone {zone:?} is not a lowercase hostname with two labels"
        ));
    }
    let fqdn = text("fqdn").ok_or("no fqdn")?;
    if !under_zone(fqdn, zone) {
        return Err(format!(
            "fqdn {fqdn:?} is not a lowercase hostname under {zone}"
        ));
    }
    let turn = match obj.get("turn") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) if under_zone(t, zone) => Some(t.clone()),
        Some(t) => return Err(format!("turn {t} is not a lowercase hostname under {zone}")),
    };
    let mut features: Vec<String> = Vec::new();
    match obj.get("features") {
        None | Some(Value::Null) => {}
        Some(Value::Object(map)) => {
            if map.len() > MAX_FEATURES {
                return Err(format!("{} features (at most {MAX_FEATURES})", map.len()));
            }
            for (w, on) in map {
                if !feature_word(w) {
                    return Err(format!("feature {w:?} is not a short lowercase word"));
                }
                match on {
                    Value::Bool(true) => features.push(w.clone()),
                    Value::Bool(false) => {}
                    other => return Err(format!("feature {w} is {other}, not true or false")),
                }
            }
            features.sort();
        }
        Some(_) => return Err("features is not an object of true or false".to_string()),
    }
    Ok(NameEntry {
        zone: zone.to_string(),
        fqdn: fqdn.to_string(),
        features,
        turn,
    })
}

/// The one zone a names entry may be in, in a brand that isn't ours: the
/// brand's box zone (`zones.label`). `None` in ours (k2 and k5), where the
/// control plane may give a box names in any zone. Follows
/// [`crate::hosts::PLATFORM_ZONE`]: a brand with no platform zone is a
/// tenant of the shared control plane, and only its own zone is its.
pub const TENANT_ZONE: Option<&str> = match crate::hosts::PLATFORM_ZONE {
    Some(_) => None,
    None => Some(crate::hosts::PRIMARY_ZONE),
};

/// Why a tenant's names entry is not a server's own name, if it isn't: its
/// name is exactly one label under its zone, that label is not reserved
/// ([`crate::brand::label_is_reserved`]: the control plane's list and rules
/// and the brand's own extras), and its `turn` name, if any, sits under it.
fn tenant_name_refusal(e: &NameEntry) -> Option<String> {
    let label = e.fqdn.strip_suffix(e.zone.as_str()).and_then(|l| l.strip_suffix('.')).unwrap_or("");
    if label.is_empty() || label.contains('.') {
        return Some(format!("fqdn {} is not one label under {}: the names are not a server's", e.fqdn, e.zone));
    }
    if crate::brand::label_is_reserved(label) {
        return Some(format!("fqdn {} is the reserved label {label}: no server takes it", e.fqdn));
    }
    match &e.turn {
        Some(t) if !under_zone(t, &e.fqdn) => Some(format!("turn {t} is not under {}", e.fqdn)),
        _ => None,
    }
}

/// Read the names fields of one answer (or of the store), with this
/// build's tenant check ([`TENANT_ZONE`]).
pub(crate) fn parse(w: &WireNames) -> NamesAnswer {
    parse_for(w, TENANT_ZONE)
}

/// [`parse`] with the tenant zone given: `Some(zone)` refuses the whole
/// block when any entry is in another zone; `None` takes any zone.
fn parse_for(w: &WireNames, tenant: Option<&str>) -> NamesAnswer {
    let list = match &w.names {
        None | Some(Value::Null) => None,
        Some(Value::Array(a)) => Some(a.as_slice()),
        Some(_) => return NamesAnswer::Malformed("names is not a list".to_string()),
    };
    let has_entries = list.is_some_and(|a| !a.is_empty());
    let status = match &w.names_status {
        None | Some(Value::Null) if !has_entries => return NamesAnswer::Absent,
        None | Some(Value::Null) => {
            return NamesAnswer::Malformed("names without namesStatus".to_string())
        }
        Some(Value::String(s)) => s.as_str(),
        Some(other) => {
            return NamesAnswer::Malformed(format!("namesStatus {other} is not a string"))
        }
    };
    let Some(version) = w.names_version.as_ref().and_then(Value::as_u64) else {
        return NamesAnswer::Malformed("namesVersion is missing or not an integer".to_string());
    };
    match status {
        "none" if has_entries => {
            NamesAnswer::Malformed("namesStatus \"none\" with a non-empty list".to_string())
        }
        "none" => NamesAnswer::Usable {
            names: BoxNames::Revoked { version },
            dropped: Vec::new(),
        },
        "ok" => {
            let list = list.unwrap_or_default();
            if list.is_empty() {
                return NamesAnswer::Malformed("namesStatus \"ok\" with no names".to_string());
            }
            if list.len() > MAX_NAMES {
                return NamesAnswer::Malformed(format!(
                    "{} names (at most {MAX_NAMES})",
                    list.len()
                ));
            }
            let mut entries: Vec<NameEntry> = Vec::new();
            let mut dropped = Vec::new();
            for (i, v) in list.iter().enumerate() {
                match parse_entry(v) {
                    Ok(e) if entries.iter().any(|k| k.zone == e.zone) => {
                        dropped.push(format!("name #{i}: a second entry for zone {}", e.zone))
                    }
                    Ok(e) => entries.push(e),
                    Err(why) => dropped.push(format!("name #{i}: {why}")),
                }
            }
            if entries.is_empty() {
                return NamesAnswer::Malformed(format!(
                    "no valid name left ({})",
                    dropped.join("; ")
                ));
            }
            if let Some(own) = tenant {
                if let Some(e) = entries.iter().find(|e| e.zone != own) {
                    return NamesAnswer::Malformed(format!(
                        "zone {} is not this brand's zone {own}: the names are not this server's",
                        e.zone
                    ));
                }
                if let Some(why) = entries.iter().find_map(tenant_name_refusal) {
                    return NamesAnswer::Malformed(why);
                }
            }
            let primary = w.names_primary_zone();
            let Some(primary_zone) = primary.filter(|p| entries.iter().any(|e| e.zone == *p))
            else {
                return NamesAnswer::Malformed(format!(
                    "primaryZone {primary:?} is not one of the valid names' zones"
                ));
            };
            NamesAnswer::Usable {
                names: BoxNames::Active(Names {
                    version,
                    primary_zone: primary_zone.to_string(),
                    entries,
                }),
                dropped,
            }
        }
        other => NamesAnswer::Malformed(format!("unknown namesStatus {other:?}")),
    }
}

impl WireNames {
    fn names_primary_zone(&self) -> Option<&str> {
        self.primary_zone.as_ref().and_then(Value::as_str)
    }

    /// The wire block for `names` (what the store holds).
    fn from_state(names: &BoxNames) -> Self {
        match names {
            BoxNames::Active(n) => WireNames {
                names: Some(serde_json::to_value(&n.entries).expect("entries serialize")),
                primary_zone: Some(Value::String(n.primary_zone.clone())),
                names_version: Some(Value::from(n.version)),
                names_status: Some(Value::String("ok".to_string())),
            },
            BoxNames::Revoked { version } => WireNames {
                names: Some(Value::Array(Vec::new())),
                primary_zone: None,
                names_version: Some(Value::from(*version)),
                names_status: Some(Value::String("none".to_string())),
            },
        }
    }
}

// ── State + store ─────────────────────────────────────────────────────

#[derive(Debug, Default)]
struct State {
    /// The token fingerprint the state below belongs to, once the store
    /// has been read for it. `Some(None)` = read for an unpaired box.
    loaded_for: Option<Option<String>>,
    /// The names in use.
    held: Option<BoxNames>,
    /// The last problem logged (log-once).
    logged: Option<String>,
    /// The shadow disagreements already logged (each once, see
    /// [`Mode::Shadow`]).
    shadow_logged: Vec<String>,
    /// While [`State::held`] is revoked: the primary zone of the list the
    /// box held before, so a partner box keeps its switch on (step A8).
    /// Learned from this box's own earlier list, never from a `none`
    /// answer.
    revoked_from: Option<String>,
    /// While no list is held: the zone a server that kept K2's home is
    /// under ([`super::kept_home_zone`]), learned with the store read.
    unnamed_zone: Option<&'static str>,
}

static STATE: Mutex<State> = Mutex::new(State {
    loaded_for: None,
    held: None,
    logged: None,
    shadow_logged: Vec::new(),
    revoked_from: None,
    unnamed_zone: None,
});

fn lock() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|p| p.into_inner())
}

/// The store file.
pub fn store_path() -> PathBuf {
    crate::paths::k2_home().join("tunnel-names.json")
}

#[derive(Debug, Serialize, Deserialize)]
struct StoreFile {
    v: u32,
    /// Fingerprint of the tunnel token the names were fetched with.
    owner: String,
    /// Revoked state only: [`State::revoked_from`]. Not a wire field.
    #[serde(default, rename = "revokedFrom", skip_serializing_if = "Option::is_none")]
    revoked_from: Option<String>,
    #[serde(flatten)]
    names: WireNames,
}

fn owner_of(cfg: &TunnelConfig) -> Option<String> {
    let t = cfg.token.trim();
    (!t.is_empty()).then(|| super::unpair::token_fingerprint(t))
}

fn log_once(st: &mut State, msg: String) {
    if st.logged.as_deref() != Some(msg.as_str()) {
        crate::log_debug!("[tunnel/names] {msg}");
        st.logged = Some(msg);
    }
}

/// The stored names for `owner` and, when revoked, the zone they were
/// revoked from; `None` for no file, another token, or a file that does
/// not validate (logged).
fn read_store(st: &mut State, owner: &str) -> Option<(BoxNames, Option<String>)> {
    let path = store_path();
    let raw = match fs::read_to_string(&path) {
        Ok(r) => r,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return None,
        Err(e) => {
            log_once(st, format!("stored names unreadable, ignored: {e}"));
            return None;
        }
    };
    let file: StoreFile = match serde_json::from_str(&raw) {
        Ok(f) => f,
        Err(e) => {
            log_once(st, format!("stored names malformed, ignored: {e}"));
            return None;
        }
    };
    if file.v != STORE_V || file.owner != owner {
        return None;
    }
    match parse(&file.names) {
        NamesAnswer::Usable { names, .. } => {
            let from = match names {
                BoxNames::Revoked { .. } => file
                    .revoked_from
                    .filter(|z| lower_hostname(z) && z.contains('.')),
                BoxNames::Active(_) => None,
            };
            Some((names, from))
        }
        NamesAnswer::Absent => None,
        NamesAnswer::Malformed(why) => {
            log_once(st, format!("stored names invalid, ignored: {why}"));
            None
        }
    }
}

fn write_store(owner: &str, names: &BoxNames, revoked_from: Option<&str>) -> Result<(), String> {
    let path = store_path();
    let dir = path.parent().ok_or("store path has no folder")?;
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let body = serde_json::to_string_pretty(&StoreFile {
        v: STORE_V,
        owner: owner.to_string(),
        revoked_from: revoked_from.map(str::to_string),
        names: WireNames::from_state(names),
    })
    .map_err(|e| format!("serialize names: {e}"))?;
    let tmp = dir.join(format!("tunnel-names.json.tmp.{}", std::process::id()));
    fs::write(&tmp, body.as_bytes()).map_err(|e| format!("write {}: {e}", tmp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("chmod {}: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, &path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("rename into place {}: {e}", path.display())
    })
}

/// Make the in-memory state belong to `cfg`'s token, reading the store
/// once per token. An unreadable token changes nothing.
fn sync_locked(st: &mut State, cfg: &TunnelConfig) {
    if cfg.token_unreadable() {
        return;
    }
    let owner = owner_of(cfg);
    if st.loaded_for.as_ref() == Some(&owner) {
        return;
    }
    let stored = owner.as_deref().and_then(|o| read_store(st, o));
    (st.held, st.revoked_from) = match stored {
        Some((names, from)) => (Some(names), from),
        None => (None, None),
    };
    st.unnamed_zone = if st.held.is_none() { super::kept_home_zone::unnamed_zone_here() } else { None };
    st.loaded_for = Some(owner);
}

/// Load the stored names for `cfg`'s token, if not loaded yet (the relay
/// refresh calls it before each fetch, so the version goes out with it).
pub(crate) fn sync(cfg: &TunnelConfig) {
    sync_locked(&mut lock(), cfg);
}

/// What [`apply`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// Nothing usable in the answer, or no token: what the box had stays.
    Kept,
    /// The same `namesVersion` as stored: nothing changed.
    Unchanged,
    /// Stored names replaced (the store write may have failed; logged).
    Replaced,
}

/// Apply one relay-list answer's names for `cfg`'s token.
pub(crate) fn apply(answer: &NamesAnswer, cfg: &TunnelConfig) -> ApplyOutcome {
    let mut st = lock();
    sync_locked(&mut st, cfg);
    let Some(Some(owner)) = st.loaded_for.clone() else {
        return ApplyOutcome::Kept;
    };
    let (names, dropped) = match answer {
        NamesAnswer::Absent => return ApplyOutcome::Kept,
        NamesAnswer::Malformed(why) => {
            log_once(
                &mut st,
                format!("names in the relay list not used, keeping the old ones: {why}"),
            );
            return ApplyOutcome::Kept;
        }
        NamesAnswer::Usable { names, dropped } => (names, dropped),
    };
    // namesVersion is a hash, not a counter: only "the same" means
    // anything. A different one replaces what is held, whatever its value.
    if st.held.as_ref().map(BoxNames::version) == Some(names.version()) {
        return ApplyOutcome::Unchanged;
    }
    for d in dropped {
        crate::log_debug!("[tunnel/names] dropped {d}");
    }
    match names {
        BoxNames::Active(n) => crate::log_debug!(
            "[tunnel/names] names v{} from the relay list: {} (primary {})",
            n.version,
            n.entries
                .iter()
                .map(|e| e.fqdn.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            n.primary_zone
        ),
        BoxNames::Revoked { version } => crate::log_debug!(
            "[tunnel/names] names v{version}: the control plane says this box has no names"
        ),
    }
    let revoked_from = match (names, &st.held) {
        (BoxNames::Active(_), _) => None,
        (BoxNames::Revoked { .. }, Some(BoxNames::Active(old))) => Some(old.primary_zone.clone()),
        (BoxNames::Revoked { .. }, _) => st.revoked_from.clone(),
    };
    if let Err(e) = write_store(&owner, names, revoked_from.as_deref()) {
        crate::log_debug!("[tunnel/names] WARN could not save the names, kept in memory: {e}");
    }
    st.held = Some(names.clone());
    st.revoked_from = revoked_from;
    st.logged = None;
    drop(st);
    if let Some(hook) = ON_CHANGE.get() {
        hook();
    }
    ApplyOutcome::Replaced
}

/// What runs after the held names were replaced: the daemon's zone
/// certificates (multi-zone A3) stop serving a released name at once.
pub type OnChange = dyn Fn() + Send + Sync + 'static;

static ON_CHANGE: std::sync::OnceLock<Box<OnChange>> = std::sync::OnceLock::new();

/// Register the hook [`apply`] calls after it replaced the names (first
/// write wins; the daemon calls it once at boot). It runs on the relay
/// refresh's thread, outside the names lock, and must be quick.
pub fn register_on_change(hook: Box<OnChange>) {
    let _ = ON_CHANGE.set(hook);
}

// ── Read-only accessors ───────────────────────────────────────────────

/// This box's active names, or `None` (none learned, or revoked). Memory
/// only, never I/O. Code that needs a name reads it through the seam
/// ([`primary_host`], [`hosts`]), which honours the switch.
pub fn current() -> Option<Names> {
    match &lock().held {
        Some(BoxNames::Active(n)) => Some(n.clone()),
        _ => None,
    }
}

/// The full state, revoked included: `None` = no names learned. Memory
/// only. [`super::names_release`] acts on [`BoxNames::Revoked`] when the
/// switch is on.
pub fn state() -> Option<BoxNames> {
    lock().held.clone()
}

/// The stored `namesVersion` ([`HEADER_NAMES_VERSION`]), memory only.
pub fn version() -> Option<u64> {
    lock().held.as_ref().map(BoxNames::version)
}

/// Whether this box's names come only from the control plane: the list
/// held for `cfg`'s token is active and its primary zone is not one of our
/// platform zones (`hosts::PLATFORM_ZONES`: k2.dev and k5.dev in either of
/// our brands, so a K5 box that kept its k2.dev names is still ours; none
/// in a brand that isn't, so there any list's zone): a partner box. The owner never
/// binds another label or token there (step A2b). The stored list is
/// loaded first, as the relay refresh does, so the answer holds from the
/// daemon's start. No list, a revoked one, or a platform-zone primary:
/// false.
pub fn managed_by_provider(cfg: &TunnelConfig) -> bool {
    sync(cfg);
    current().is_some_and(|n| !crate::hosts::is_platform_zone(&n.primary_zone))
}

// The shared names vectors (K2 Web's block), run through the parser.
#[cfg(test)]
#[path = "names_vectors_tests.rs"]
mod vectors_tests;

// ── The switch and the seam (step A2) ─────────────────────────────────

/// Env var that overrides the switch, for tests only (`off`, `shadow`,
/// `on`): a release build never reads it ([`MODE_ENV_HONOURED`]). The
/// switch itself is `tunnel.json` `names_mode`. No route, CLI verb or agent
/// writes it: `/cli/tunnel/config` takes only its own fields.
pub const MODE_ENV: &str = "K5_TUNNEL_NAMES";

/// Whether this build reads [`MODE_ENV`]: debug builds (tests and dev
/// daemons) only. A release daemon takes the switch from `tunnel.json`.
pub const MODE_ENV_HONOURED: bool = cfg!(debug_assertions);

fn env_override() -> Option<String> {
    env_override_in(MODE_ENV_HONOURED, || std::env::var(MODE_ENV).ok())
}

fn env_override_in(honoured: bool, read: impl FnOnce() -> Option<String>) -> Option<String> {
    if honoured {
        read()
    } else {
        None
    }
}

/// Whether the box takes its names from the list ([`current`]) or builds
/// them from its label, as before.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Today's path: every name is `<label>.k2.dev`, built. The default for
    /// a box whose primary zone is k2.dev.
    #[default]
    Off,
    /// Works out both answers, uses the built one, and logs each
    /// disagreement once.
    Shadow,
    /// Uses the list. With no list (an older control plane) it falls back
    /// to the built name.
    On,
}

impl Mode {
    /// The `tunnel.json` value or the env var. `None` = not recognised.
    pub fn parse(raw: &str) -> Option<Mode> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" => Some(Mode::Off),
            "shadow" => Some(Mode::Shadow),
            "on" => Some(Mode::On),
            _ => None,
        }
    }

    /// The log name (and the `tunnel.json` value).
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Shadow => "shadow",
            Mode::On => "on",
        }
    }

    /// The name status shows: `on` or `off`. Shadow is an internal rollout
    /// stage that changes nothing a client sees, so it reads `off`; the
    /// daemon log says when a box is in it.
    pub fn public_str(self) -> &'static str {
        match self {
            Mode::On => "on",
            Mode::Off | Mode::Shadow => "off",
        }
    }
}

/// The mode last logged, so the log says once when it changes.
static MODE_LOGGED: Mutex<Option<Mode>> = Mutex::new(None);

/// Log the mode in force when it changes: the start line for shadow (the
/// only place shadow shows), and a line for each later change.
fn note_mode(m: Mode) {
    let mut last = MODE_LOGGED.lock().unwrap_or_else(|p| p.into_inner());
    if *last == Some(m) {
        return;
    }
    if m == Mode::Shadow {
        crate::log_debug!("[tunnel/names] names switch: shadow; the list is compared, not used");
    } else if last.is_some() {
        crate::log_debug!("[tunnel/names] names switch: {}", m.as_str());
    }
    *last = Some(m);
}

/// The switch in force for `cfg`, in this order:
/// 1. a recognised [`MODE_ENV`] (the test override, debug builds only);
/// 2. `on` when the list's primary zone is not the zone this build names
///    boxes under (`hosts::is_built_platform_zone`: k2.dev in brand k2,
///    k5.dev in brand k5): such a box has no built name that works, so it
///    never waits for the rollout. Our other zone counts here too: a K5 box
///    that kept its k2.dev names serves them from the list, never from a
///    built k5.dev name. Whose the names are is
///    [`managed_by_provider`]'s question, where both of ours are ours;
/// 3. a recognised `tunnel.json` `names_mode`;
/// 4. `off`.
///
/// An unknown value is ignored, never fatal.
pub fn mode_for(cfg: &TunnelConfig) -> Mode {
    let env = env_override();
    let zone = mode_zone();
    let m = mode_from_zone(env.as_deref(), cfg.names_mode.as_deref(), zone.as_deref());
    note_mode(m);
    m
}

/// [`mode_for`] the `tunnel.json` on disk, read without the token (never
/// the vault). A missing or unreadable file counts as no setting.
pub fn mode() -> Mode {
    mode_for(&super::config::load_without_token().unwrap_or_default())
}

#[cfg(test)]
fn mode_from(env: Option<&str>, stored: Option<&str>, names: Option<&Names>) -> Mode {
    mode_from_zone(env, stored, names.map(|n| n.primary_zone.as_str()))
}

/// [`mode_for`]'s rule over the primary zone the partner rule looks at
/// ([`mode_zone`]).
fn mode_from_zone(env: Option<&str>, stored: Option<&str>, zone: Option<&str>) -> Mode {
    if let Some(m) = env.and_then(Mode::parse) {
        return m;
    }
    if let Some(z) = zone {
        // A provider's zone (not one of ours): its names come from the
        // control plane alone.
        if !crate::hosts::is_platform_zone(z) {
            return Mode::On;
        }
        // Our other zone (a K5 box that kept its k2.dev names): ours, but
        // every name built from the label is under the build's zone, so
        // the box serves the list's names, never built ones.
        if !crate::hosts::is_built_platform_zone(z) {
            return Mode::On;
        }
    }
    stored.and_then(Mode::parse).unwrap_or_default()
}

/// The zone this box's own names are under, for the paths that build a
/// name from its label (the legacy tunnel certificate and its broker
/// request; TURN asks the relay in [`box_turn_zone`]): the held list's primary zone when it is one of
/// our platform zones (`hosts::PLATFORM_ZONES`), so a K5 box that kept its
/// k2.dev names (or a K2 box moved to k5.dev) keeps them; else the build's
/// platform zone (`hosts::PLATFORM_ZONE`), except on a server that kept
/// K2's home and has no names file yet: the zone K2 named it under
/// ([`super::kept_home_zone`]). None in a brand that isn't ours, whose
/// names all come from the list. Memory only: the list held now.
pub fn box_platform_zone() -> Option<String> {
    let st = lock();
    if let (None, Some(z)) = (&st.held, st.unnamed_zone) {
        return Some(z.to_string());
    }
    let names = match &st.held {
        Some(BoxNames::Active(n)) => Some(n),
        _ => None,
    };
    box_platform_zone_in(names).map(str::to_string)
}

/// Load the stored names list for the box's tunnel token once, when none
/// has been loaded in this process yet (a daemon start, before the first
/// relay refresh), so a name asked for that early (the renewer's first
/// check, a TURN request) follows the box's own zone, never the build's by
/// default. After the first load (or a relay refresh's) it reads nothing.
pub fn ensure_loaded() {
    if lock().loaded_for.is_some() {
        return;
    }
    if let Ok(cfg) = super::config::load() {
        sync(&cfg);
    }
}

/// [`box_platform_zone`] for a given list.
pub fn box_platform_zone_in(names: Option<&Names>) -> Option<&str> {
    match names {
        Some(n) if crate::hosts::is_platform_zone(&n.primary_zone) => Some(n.primary_zone.as_str()),
        _ => crate::hosts::PLATFORM_ZONE,
    }
}

/// The box TURN zone: the zone the control plane assigns this box's voice
/// (TURN) names in. The held list's primary zone, ours (k2.dev, k5.dev) or
/// a partner's own label zone; with no list held, our build's platform
/// zone ([`crate::hosts::PLATFORM_ZONE`]: k2.dev boxes keep TURN as before),
/// none in a brand that isn't ours. A box holding a partner's list never
/// gets the build's zone, k2.dev or k5.dev here. The relay picks the TURN
/// names in it and returns them; nothing here builds one. Memory only.
pub fn box_turn_zone() -> Option<String> {
    box_turn_zone_in(current().as_ref()).map(str::to_string)
}

/// [`box_turn_zone`] for a given list.
pub fn box_turn_zone_in(names: Option<&Names>) -> Option<&str> {
    match names {
        Some(n) => Some(n.primary_zone.as_str()),
        None => crate::hosts::PLATFORM_ZONE,
    }
}

/// The held list's primary `turn` (`names[].turn`): the tunnel TURN name
/// the control plane assigned (`turn.<label>.<zone>`), if any. Memory only.
pub fn held_turn_host() -> Option<String> {
    current().and_then(|n| n.primary().turn.clone())
}

/// The zone a name built from this box's label goes under:
/// [`box_platform_zone`], else (a brand that isn't ours) its box zone.
/// `hosts::ZONE` byte for byte unless the held list is in our other zone.
pub fn box_zone() -> String {
    box_platform_zone().unwrap_or_else(|| crate::hosts::ZONE.to_string())
}

/// `<label>.<box zone>` ([`box_zone`]).
pub fn label_in_box_zone(label: &str) -> String {
    format!("{label}.{}", box_zone())
}

/// The primary zone the switch's partner rule reads: the held list's, or,
/// while revoked, the zone the box's names were revoked from (step A8: a
/// partner box keeps acting on its released names). Memory only.
fn mode_zone() -> Option<String> {
    let st = lock();
    match &st.held {
        Some(BoxNames::Active(n)) => Some(n.primary_zone.clone()),
        Some(BoxNames::Revoked { .. }) => st.revoked_from.clone(),
        None => None,
    }
}

/// This box's primary name. `label` is the label the caller has always
/// built from; with the switch off, or no list held, the answer is
/// `<label>.k2.dev` byte for byte, as `hosts::box_host` builds it.
pub fn primary_host(cfg: &TunnelConfig, label: &str) -> String {
    let mode = mode_for(cfg);
    primary_host_in(mode, current().as_ref(), label)
}

/// [`primary_host`] for a caller that has no config at hand: the switch
/// comes from the `tunnel.json` on disk ([`mode`]).
pub fn this_primary_host(label: &str) -> String {
    let mode = mode();
    primary_host_in(mode, current().as_ref(), label)
}

/// The `X-K2-Subdomain` value this box sends with its tunnel bearer (the
/// push gateway, the identity assert), step A7. With the switch on: its
/// primary name, the list's (else the built `<label>.k2.dev`). Off, or in
/// shadow (a header can't be compared), the bare label, as before.
pub fn identity_header(cfg: &TunnelConfig, label: &str) -> String {
    sync(cfg);
    identity_header_in(mode_for(cfg), current().as_ref(), label)
}

/// The answer a full name in `X-K2-Subdomain` gets when its zone is no
/// longer this box's (a names list gone stale). Senders retry once with the
/// bare label ([`zone_not_owned`]); never on `subdomain_not_owned`.
pub const ZONE_NOT_OWNED: &str = "subdomain_zone_not_owned";

static ZONE_REFRESHES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A sender's full name was refused as [`ZONE_NOT_OWNED`]: ask the relay-list
/// refresher for a fresh names list now (async; no loop runs in unit tests).
pub fn zone_not_owned(who: &str) {
    ZONE_REFRESHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    crate::log_debug!(
        "[tunnel/names] {who}: the full name was refused ({ZONE_NOT_OWNED}); retrying once with the label and refreshing the names"
    );
    super::relay_list::request_refresh(&format!("{who}: {ZONE_NOT_OWNED}"));
}

/// How many times [`zone_not_owned`] asked for a refresh (tests).
pub fn zone_refresh_requests() -> u64 {
    ZONE_REFRESHES.load(std::sync::atomic::Ordering::SeqCst)
}

fn identity_header_in(mode: Mode, names: Option<&Names>, label: &str) -> String {
    match mode {
        Mode::On => primary_host_in(Mode::On, names, label),
        Mode::Off | Mode::Shadow => label.to_string(),
    }
}

/// Every name of this box, primary first. With the switch off, or no list
/// held, that is the one built name, `<label>.k2.dev`.
pub fn hosts(cfg: &TunnelConfig, label: &str) -> Vec<String> {
    let mode = mode_for(cfg);
    hosts_in(mode, current().as_ref(), label)
}

/// The primary zone of the held list (`None`: no active list). Memory
/// only. Status shows it; a value other than k2.dev means the control
/// plane manages this box's names.
pub fn held_primary_zone() -> Option<String> {
    current().map(|n| n.primary_zone)
}

fn primary_host_in(mode: Mode, names: Option<&Names>, label: &str) -> String {
    let built = crate::hosts::box_host(label);
    let listed = names.map(|n| n.primary().fqdn.clone());
    pick(mode, built, listed)
}

fn hosts_in(mode: Mode, names: Option<&Names>, label: &str) -> Vec<String> {
    let built = vec![crate::hosts::box_host(label)];
    pick(mode, built, listed_hosts(names))
}

/// This box's TURN host for `cfg`: the primary entry's `turn` when the
/// switch is on and the held list gives one; else `built`, the name the
/// caller has always built from its label, byte for byte. In shadow, a
/// list that disagrees is logged once. Memory only: the list held now.
pub fn turn_host_for(cfg: &TunnelConfig, built: String) -> String {
    turn_host_in(mode_for(cfg), current().as_ref(), built)
}

/// [`turn_host_for`] for a caller with no config at hand: the switch comes
/// from the `tunnel.json` on disk ([`mode`]).
pub fn this_turn_host(built: String) -> String {
    turn_host_in(mode(), current().as_ref(), built)
}

/// This box's voice host: `voice.` and its primary name when the switch
/// is on and a list is held; else `hosts::voice_host(label)`
/// (`voice.<label>.<zone>`), byte for byte. The switch comes from the
/// `tunnel.json` on disk ([`mode`]).
pub fn this_voice_host(label: &str) -> String {
    voice_host_in(mode(), current().as_ref(), label)
}

/// The gate word for an app (sign-in) edge in a zone.
pub const FEATURE_APPS_EDGE: &str = "apps_edge";

/// The zone of this box's primary name when the switch is on and the
/// control plane says an app edge serves that zone (`apps_edge`): people
/// then sign in at `<label>.app.<zone>`. `None` otherwise (no list, the
/// switch off or in shadow, or no edge there). Memory only.
pub fn primary_app_edge_zone(cfg: &TunnelConfig) -> Option<String> {
    app_edge_zone_in(mode_for(cfg), current().as_ref())
}

/// [`primary_app_edge_zone`] on a given switch and list.
pub fn app_edge_zone_in(mode: Mode, names: Option<&Names>) -> Option<String> {
    if mode != Mode::On {
        return None;
    }
    let p = names?.primary();
    p.features.iter().any(|f| f == FEATURE_APPS_EDGE).then(|| p.zone.clone())
}

fn turn_host_in(mode: Mode, names: Option<&Names>, built: String) -> String {
    let listed = names.and_then(|n| n.primary().turn.clone());
    pick(mode, built, listed)
}

fn voice_host_in(mode: Mode, names: Option<&Names>, label: &str) -> String {
    let built = crate::hosts::voice_host(label);
    let listed = names.map(|n| format!("voice.{}", n.primary().fqdn));
    pick(mode, built, listed)
}

/// The list's names, primary first, then the rest in list order.
fn listed_hosts(names: Option<&Names>) -> Option<Vec<String>> {
    names.map(|n| {
        let primary = n.primary();
        std::iter::once(primary.fqdn.clone())
            .chain(n.entries.iter().filter(|e| e.zone != primary.zone).map(|e| e.fqdn.clone()))
            .collect::<Vec<_>>()
    })
}

/// The answer for `mode`: the list's when on and a list is held, else the
/// built one. In shadow, a list that disagrees is logged once.
fn pick<T: PartialEq + std::fmt::Debug>(mode: Mode, built: T, listed: Option<T>) -> T {
    match (mode, listed) {
        (Mode::On, Some(l)) => l,
        (Mode::Shadow, Some(l)) if l != built => {
            let line = format!("built {built:?}, the list says {l:?}");
            shadow_log(line.clone(), line);
            built
        }
        _ => built,
    }
}

/// Most shadow disagreements remembered for log-once.
const SHADOW_LOG_MAX: usize = 32;

/// Log `line` once per `key` (the key leaves out what varies per call,
/// such as the host a visitor sent, so a stream of hosts can't flood the
/// log).
fn shadow_log(key: String, line: String) {
    let mut st = lock();
    if st.shadow_logged.iter().any(|k| *k == key) {
        return;
    }
    crate::log_debug!("[tunnel/names] shadow: {line}");
    if st.shadow_logged.len() >= SHADOW_LOG_MAX {
        st.shadow_logged.remove(0);
    }
    st.shadow_logged.push(key);
}

// ── Host checks (step A4a) ────────────────────────────────────────────

/// What a check on an incoming host compares against: the switch in force
/// and, when a list is held, its names (primary first). Callers keep their
/// old check beside the new one and let [`HostView::decide`] pick.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostView {
    /// The switch in force.
    pub mode: Mode,
    /// The held list's names, primary first; `None` with no list.
    pub listed: Option<Vec<String>>,
}

impl HostView {
    /// The answer for this view: `new` over the list's names when on and a
    /// list is held; else `old`, today's check. In shadow both run, `old`
    /// is used, and a disagreement is logged once per kind (`what` and the
    /// two answers; the host is shown but is not part of the key).
    pub fn decide<T: PartialEq + std::fmt::Debug>(
        &self,
        what: &str,
        host: &str,
        old: impl FnOnce() -> T,
        new: impl FnOnce(&[String]) -> T,
    ) -> T {
        match (self.mode, self.listed.as_deref()) {
            (Mode::On, Some(own)) => new(own),
            (Mode::Shadow, Some(own)) => {
                let (a, b) = (old(), new(own));
                if a != b {
                    shadow_log(
                        format!("{what}: built {a:?}, list {b:?}"),
                        format!("{what} for {host:?}: built {a:?}, the list says {b:?}"),
                    );
                }
                a
            }
            _ => old(),
        }
    }
}

/// [`HostView`] for `cfg`, read now (no cache).
pub fn host_view_for(cfg: &TunnelConfig) -> HostView {
    HostView { mode: mode_for(cfg), listed: listed_hosts(current().as_ref()) }
}

/// [`HostView`] for the hot paths (every TLS handshake, every routed
/// connection): the `tunnel.json` switch is read at most once per
/// [`LIVE_MODE_TTL`]; the list and the partner rule are read live.
pub fn host_view() -> HostView {
    let names = current();
    let env = env_override();
    let zone = mode_zone();
    let mode = mode_from_zone(env.as_deref(), live_stored_mode().as_deref(), zone.as_deref());
    note_mode(mode);
    HostView { mode, listed: listed_hosts(names.as_ref()) }
}

/// How long [`host_view`] keeps the `tunnel.json` switch it read.
pub const LIVE_MODE_TTL: std::time::Duration = std::time::Duration::from_secs(1);

static LIVE_STORED: Mutex<Option<(std::time::Instant, Option<String>)>> = Mutex::new(None);

fn live_stored_mode() -> Option<String> {
    let mut slot = LIVE_STORED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((at, stored)) = slot.as_ref() {
        if at.elapsed() < LIVE_MODE_TTL {
            return stored.clone();
        }
    }
    let stored = super::config::load_without_token().ok().and_then(|c| c.names_mode);
    *slot = Some((std::time::Instant::now(), stored.clone()));
    stored
}

/// Whether `host` is `name` or a name under it. Exact names only, with a
/// dot boundary: `xalice.partner.example` is not under
/// `alice.partner.example`. Both are compared as given (callers lower and
/// trim the host first).
pub fn is_or_under(host: &str, name: &str) -> bool {
    host == name || label_under(host, name).is_some()
}

/// The non-empty label `host` names under `name`: `x` for
/// `x.alice.partner.example` under `alice.partner.example`, `a.b` for
/// `a.b.alice.partner.example`. `None` for `name` itself and for anything
/// not under it.
pub fn label_under<'a>(host: &'a str, name: &str) -> Option<&'a str> {
    host.strip_suffix(name)
        .and_then(|rest| rest.strip_suffix('.'))
        .filter(|label| !label.is_empty())
}

/// Forget the in-memory state, as at a daemon start (tests).
#[cfg(any(test, feature = "test-util"))]
pub fn reset_for_test() {
    *lock() = State::default();
    *LIVE_STORED.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Hold a names block (the relay list's JSON fields) for `cfg`'s token, as
/// a relay-list answer would (tests in other crates).
#[cfg(any(test, feature = "test-util"))]
pub fn apply_json_for_test(body: &str, cfg: &TunnelConfig) -> ApplyOutcome {
    let wire: WireNames = serde_json::from_str(body).expect("a names block");
    apply(&parse(&wire), cfg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::test_support::with_temp_home;

    const ZONE: &str = "globex.example";

    /// A zone accepted by `parse` in this build: the brand's tenant zone in a
    /// partner build, else the fixture `ZONE`.
    fn test_zone() -> &'static str {
        TENANT_ZONE.unwrap_or(ZONE)
    }

    /// A full active names block accepted by `parse` in this build (v7):
    /// multi-zone in our brands, single-zone in a partner brand's own box zone.
    fn full_for_brand() -> String {
        match TENANT_ZONE {
            None => full(),
            Some(own) => format!(
                r#"{{"names":[{{"zone":"{own}","fqdn":"alice.{own}","features":{{"e2e":true,"voice":true,"nested":true,"apps_edge":true,"mail":true}},"turn":"turn.alice.{own}"}}],"primaryZone":"{own}","namesVersion":7,"namesStatus":"ok"}}"#
            ),
        }
    }

    fn wire(body: &str) -> WireNames {
        serde_json::from_str(body).expect("test body is JSON")
    }

    fn entry(zone: &str, fqdn: &str) -> String {
        format!(r#"{{"zone":"{zone}","fqdn":"{fqdn}","features":{{"e2e":true,"voice":false}}}}"#)
    }

    fn ok_body(version: u64, primary: &str, entries: &[String]) -> String {
        format!(
            r#"{{"names":[{}],"primaryZone":"{primary}","namesVersion":{version},"namesStatus":"ok"}}"#,
            entries.join(",")
        )
    }

    fn full() -> String {
        format!(
            r#"{{"names":[
                {{"zone":"{ZONE}","fqdn":"alice.{ZONE}","features":{{"e2e":true,"voice":true,"nested":true,"apps_edge":true,"mail":true}},"turn":"turn.alice.{ZONE}"}},
                {{"zone":"partner.example","fqdn":"alice.partner.example","features":{{"e2e":false,"voice":false}}}}
              ],"primaryZone":"partner.example","namesVersion":7,"namesStatus":"ok"}}"#
        )
    }

    fn active(a: NamesAnswer) -> (Names, Vec<String>) {
        match a {
            NamesAnswer::Usable {
                names: BoxNames::Active(n),
                dropped,
            } => (n, dropped),
            other => panic!("expected an active list, got {other:?}"),
        }
    }

    fn malformed(a: NamesAnswer) -> String {
        match a {
            NamesAnswer::Malformed(why) => why,
            other => panic!("expected Malformed, got {other:?}"),
        }
    }

    fn cfg(token: &str) -> TunnelConfig {
        TunnelConfig {
            token: token.to_string(),
            ..Default::default()
        }
    }

    // ── parse ──

    #[test]
    fn a_full_list_parses_in_order() {
        let (n, dropped) = active(parse_for(&wire(&full()), None));
        assert!(dropped.is_empty(), "{dropped:?}");
        assert_eq!(n.version, 7);
        assert_eq!(n.primary_zone, "partner.example");
        assert_eq!(
            n.entries,
            vec![
                NameEntry {
                    zone: ZONE.to_string(),
                    fqdn: format!("alice.{ZONE}"),
                    features: ["apps_edge", "e2e", "mail", "nested", "voice"]
                        .map(String::from)
                        .to_vec(),
                    turn: Some(format!("turn.alice.{ZONE}")),
                },
                NameEntry {
                    zone: "partner.example".to_string(),
                    fqdn: "alice.partner.example".to_string(),
                    features: vec![],
                    turn: None,
                },
            ]
        );
        assert_eq!(n.primary().fqdn, "alice.partner.example");
        if let Some(own) = TENANT_ZONE {
            assert!(malformed(parse(&wire(&full()))).contains("is not this brand's zone"));
            let (n, dropped) = active(parse(&wire(&full_for_brand())));
            assert!(dropped.is_empty(), "{dropped:?}");
            assert_eq!(n.version, 7);
            assert_eq!(n.primary_zone, own);
            assert_eq!(n.primary().fqdn, format!("alice.{own}"));
            assert_eq!(n.primary().features, ["apps_edge", "e2e", "mail", "nested", "voice"]);
            assert_eq!(n.primary().turn.as_deref(), Some(format!("turn.alice.{own}").as_str()));
        }
    }

    /// The app edge counts only on the PRIMARY zone, and only with the
    /// switch on: `full()`'s edge is on its other zone.
    #[test]
    fn the_app_edge_zone_is_the_primary_zone_s_own() {
        let (n, _) = active(parse_for(&wire(&full()), None));
        assert_eq!(app_edge_zone_in(Mode::On, Some(&n)), None, "the edge is on globex.example, not the primary");
        let mut edged = n.clone();
        edged.primary_zone = ZONE.to_string();
        assert_eq!(app_edge_zone_in(Mode::On, Some(&edged)).as_deref(), Some(ZONE));
        assert_eq!(app_edge_zone_in(Mode::Off, Some(&edged)), None);
        assert_eq!(app_edge_zone_in(Mode::Shadow, Some(&edged)), None);
        assert_eq!(app_edge_zone_in(Mode::On, None), None);
    }

    #[test]
    fn absent_fields_are_absent() {
        assert_eq!(parse(&wire("{}")), NamesAnswer::Absent);
        // "Unchanged" as the server may say it: only the version.
        assert_eq!(parse(&wire(r#"{"namesVersion":7}"#)), NamesAnswer::Absent);
        // An empty list without namesStatus keeps what the box has.
        assert_eq!(
            parse(&wire(r#"{"names":[],"namesVersion":8}"#)),
            NamesAnswer::Absent
        );
        assert_eq!(parse(&wire(r#"{"names":null}"#)), NamesAnswer::Absent);
    }

    #[test]
    fn invalid_entries_are_dropped_and_the_rest_kept() {
        let bad = [
            entry(ZONE, "Alice.globex.example"),   // not lowercase
            entry(ZONE, "alice.other.example"),    // not under its zone
            entry(ZONE, "xalice.globex.examplex"), // suffix, not a label
            entry(ZONE, ZONE),                     // the zone itself
            entry(ZONE, "*.alice.globex.example"), // a wildcard
            entry(ZONE, "*.globex.example"),       // a zone-wide wildcard
            entry("example", "alice.example"),     // a one-label zone
            entry("10.0.0.0", "1.10.0.0.0"),       // IP literals
            entry("Globex.example", "alice.Globex.example"),
            r#"{"zone":"globex.example","fqdn":"bob.globex.example","turn":"turn.other.example"}"#
                .to_string(),
            r#"{"zone":"globex.example","fqdn":"bob.globex.example","features":"e2e"}"#.to_string(),
            // The old list form is not the wire any more.
            r#"{"zone":"globex.example","fqdn":"bob.globex.example","features":["e2e"]}"#
                .to_string(),
            r#"{"zone":"globex.example","fqdn":"bob.globex.example","features":{"E2E":true}}"#
                .to_string(),
            // A value that is not true or false drops the entry.
            r#"{"zone":"globex.example","fqdn":"bob.globex.example","features":{"e2e":1}}"#
                .to_string(),
            r#"{"zone":"globex.example","fqdn":"bob.globex.example","features":{"e2e":"true"}}"#
                .to_string(),
            r#"{"fqdn":"bob.globex.example"}"#.to_string(),
            r#""bob.globex.example""#.to_string(),
        ];
        let z = test_zone();
        let mut list: Vec<String> = bad.to_vec();
        list.push(entry(z, &format!("alice.{z}")));
        list.push(entry(z, &format!("bob.{z}"))); // second entry, same zone
        let (n, dropped) = active(parse(&wire(&ok_body(3, z, &list))));
        assert_eq!(n.entries.len(), 1, "{n:?}");
        assert_eq!(n.entries[0].fqdn, format!("alice.{z}"));
        assert_eq!(
            dropped.len(),
            bad.len() + 1,
            "one line per dropped entry: {dropped:?}"
        );
        assert!(
            dropped.last().expect("dropped").contains("second entry"),
            "{dropped:?}"
        );
    }

    #[test]
    fn a_malformed_block_is_refused_whole() {
        let z = test_zone();
        let one = [entry(z, &format!("alice.{z}"))];
        assert!(malformed(parse(&wire(
            r#"{"names":"x","namesStatus":"ok","namesVersion":1}"#
        )))
        .contains("not a list"));
        let no_status = format!(
            r#"{{"names":[{}],"primaryZone":"{z}","namesVersion":1}}"#,
            one[0]
        );
        assert!(malformed(parse(&wire(&no_status))).contains("without namesStatus"));
        for v in [r#""7""#, "-1", "1.5", "null"] {
            let body = ok_body(1, z, &one)
                .replace(r#""namesVersion":1"#, &format!(r#""namesVersion":{v}"#));
            assert!(
                malformed(parse(&wire(&body))).contains("namesVersion"),
                "{v}"
            );
        }
        let status = ok_body(1, z, &one).replace(r#""ok""#, r#""maybe""#);
        assert!(malformed(parse(&wire(&status))).contains("unknown namesStatus"));
        assert!(
            malformed(parse(&wire(&ok_body(1, "partner.example", &one)))).contains("primaryZone")
        );
        let no_primary = ok_body(1, z, &one).replace(&format!(r#""primaryZone":"{z}","#), "");
        assert!(malformed(parse(&wire(&no_primary))).contains("primaryZone"));
        // The primary's own entry was invalid: no usable primary (needs a
        // surviving entry in a second zone, so tested without the single-zone
        // tenant filter).
        let list = [
            entry(ZONE, "ALICE.globex.example"),
            entry("partner.example", "alice.partner.example"),
        ];
        assert!(malformed(parse_for(&wire(&ok_body(1, ZONE, &list)), None)).contains("primaryZone"));
        assert!(
            malformed(parse(&wire(&ok_body(1, z, &[entry(z, "x")]))))
                .contains("no valid name")
        );
        let many: Vec<String> = (0..=MAX_NAMES)
            .map(|i| entry(&format!("z{i}.example"), &format!("a.z{i}.example")))
            .collect();
        assert!(malformed(parse(&wire(&ok_body(1, "z0.example", &many)))).contains("at most"));
        let ok_empty = format!(
            r#"{{"names":[],"primaryZone":"{z}","namesVersion":2,"namesStatus":"ok"}}"#
        );
        assert!(malformed(parse(&wire(&ok_empty))).contains("no names"));
    }

    #[test]
    fn names_status_none_is_revoked() {
        for body in [
            r#"{"names":[],"namesVersion":9,"namesStatus":"none"}"#,
            r#"{"namesVersion":9,"namesStatus":"none"}"#,
        ] {
            assert_eq!(
                parse(&wire(body)),
                NamesAnswer::Usable {
                    names: BoxNames::Revoked { version: 9 },
                    dropped: vec![]
                },
                "{body}"
            );
        }
        let with_list = format!(
            r#"{{"names":[{}],"namesVersion":9,"namesStatus":"none"}}"#,
            entry(ZONE, &format!("alice.{ZONE}"))
        );
        assert!(malformed(parse(&wire(&with_list))).contains("non-empty"));
        assert!(
            malformed(parse(&wire(r#"{"names":[],"namesStatus":"none"}"#)))
                .contains("namesVersion")
        );
    }

    // ── apply + store ──

    fn v(version: u64) -> NamesAnswer {
        let z = test_zone();
        parse(&wire(&ok_body(
            version,
            z,
            &[entry(z, &format!("alice{version}.{z}"))],
        )))
    }

    fn fqdns() -> Vec<String> {
        current()
            .expect("active names")
            .entries
            .into_iter()
            .map(|e| e.fqdn)
            .collect()
    }

    #[test]
    fn absent_or_malformed_answers_leave_the_state_and_the_store_untouched() {
        with_temp_home(|| {
            reset_for_test();
            let c = cfg("k2c_good");
            assert_eq!(apply(&v(3), &c), ApplyOutcome::Replaced);
            let before = fs::read(store_path()).expect("store written");
            let held = state();
            for a in [
                NamesAnswer::Absent,
                parse(&wire(r#"{"names":[],"namesVersion":8}"#)),
                parse(&wire(
                    r#"{"names":"x","namesStatus":"ok","namesVersion":8}"#,
                )),
            ] {
                assert_eq!(apply(&a, &c), ApplyOutcome::Kept, "{a:?}");
                assert_eq!(state(), held);
                assert_eq!(fs::read(store_path()).expect("store"), before);
            }
        });
    }

    #[test]
    fn absent_fields_on_a_fresh_box_write_nothing() {
        with_temp_home(|| {
            reset_for_test();
            assert_eq!(
                apply(&NamesAnswer::Absent, &cfg("k2c_good")),
                ApplyOutcome::Kept
            );
            assert_eq!(state(), None);
            assert_eq!(version(), None);
            assert!(!store_path().exists(), "no names, no file");
        });
    }

    #[test]
    fn a_newer_version_replaces_and_never_merges() {
        with_temp_home(|| {
            reset_for_test();
            let c = cfg("k2c_good");
            if let Some(own) = TENANT_ZONE {
                let first = format!(
                    r#"{{"names":[{{"zone":"{own}","fqdn":"alice.{own}","features":{{"e2e":true,"voice":true}},"turn":"turn.alice.{own}"}}],"primaryZone":"{own}","namesVersion":3,"namesStatus":"ok"}}"#
                );
                assert_eq!(apply(&parse(&wire(&first)), &c), ApplyOutcome::Replaced);
                assert_eq!(fqdns(), vec![format!("alice.{own}")]);
                let one = [entry(own, &format!("bob.{own}"))];
                assert_eq!(
                    apply(&parse(&wire(&ok_body(4, own, &one))), &c),
                    ApplyOutcome::Replaced
                );
                let held = current().expect("active");
                assert_eq!(fqdns(), vec![format!("bob.{own}")], "the new list only, nothing kept from v3");
                assert_eq!(held.entries[0].features, vec!["e2e"], "v3 features are not merged");
                assert_eq!(held.entries[0].turn, None, "v3 turn is not kept");
                assert_eq!(version(), Some(4));
            } else {
                let two = [
                    entry(ZONE, &format!("alice.{ZONE}")),
                    entry("partner.example", "alice.partner.example"),
                ];
                assert_eq!(
                    apply(&parse(&wire(&ok_body(3, ZONE, &two))), &c),
                    ApplyOutcome::Replaced
                );
                assert_eq!(fqdns().len(), 2);
                let one = [entry("partner.example", "bob.partner.example")];
                assert_eq!(
                    apply(&parse(&wire(&ok_body(4, "partner.example", &one))), &c),
                    ApplyOutcome::Replaced
                );
                assert_eq!(
                    fqdns(),
                    vec!["bob.partner.example"],
                    "the new list only, nothing kept from v3"
                );
                assert_eq!(version(), Some(4));
            }
        });
    }

    #[test]
    fn the_same_version_is_a_no_op_and_any_other_one_replaces() {
        with_temp_home(|| {
            reset_for_test();
            let z = test_zone();
            let c = cfg("k2c_good");
            assert_eq!(apply(&v(5), &c), ApplyOutcome::Replaced);
            let before = fs::read(store_path()).expect("store");
            let same_version_other_list = parse(&wire(&ok_body(
                5,
                z,
                &[entry(z, &format!("carol.{z}"))],
            )));
            assert_eq!(apply(&same_version_other_list, &c), ApplyOutcome::Unchanged);
            assert_eq!(fqdns(), vec![format!("alice5.{z}")]);
            assert_eq!(fs::read(store_path()).expect("store"), before);
            // namesVersion is a hash: a lower value is just another list.
            assert_eq!(apply(&v(4), &c), ApplyOutcome::Replaced);
            assert_eq!(fqdns(), vec![format!("alice4.{z}")]);
            assert_eq!(version(), Some(4));
        });
    }

    #[test]
    fn none_revokes_the_names_and_a_later_list_brings_them_back() {
        with_temp_home(|| {
            reset_for_test();
            let z = test_zone();
            let c = cfg("k2c_good");
            assert_eq!(apply(&v(5), &c), ApplyOutcome::Replaced);
            let none = |ver: u64| {
                parse(&wire(&format!(
                    r#"{{"names":[],"namesVersion":{ver},"namesStatus":"none"}}"#
                )))
            };
            assert_eq!(
                apply(&none(5), &c),
                ApplyOutcome::Unchanged,
                "none needs a bumped version"
            );
            assert!(current().is_some());
            assert_eq!(apply(&none(6), &c), ApplyOutcome::Replaced);
            assert_eq!(current(), None, "revoked: no active names");
            assert_eq!(state(), Some(BoxNames::Revoked { version: 6 }));
            assert_eq!(
                version(),
                Some(6),
                "the version still goes back on the fetch"
            );
            reset_for_test();
            sync(&c);
            assert_eq!(
                state(),
                Some(BoxNames::Revoked { version: 6 }),
                "revoked survives a restart"
            );
            assert_eq!(apply(&v(7), &c), ApplyOutcome::Replaced);
            assert_eq!(fqdns(), vec![format!("alice7.{z}")]);
        });
    }

    #[test]
    fn the_store_survives_a_restart() {
        with_temp_home(|| {
            reset_for_test();
            let c = cfg("k2c_good");
            assert_eq!(apply(&parse(&wire(&full_for_brand())), &c), ApplyOutcome::Replaced);
            let held = state().expect("held");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(store_path())
                    .expect("stat")
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(mode, 0o600);
            }
            let raw = fs::read_to_string(store_path()).expect("read store");
            assert!(
                !raw.contains("k2c_good"),
                "the token itself is never stored: {raw}"
            );
            reset_for_test(); // a daemon restart
            assert_eq!(state(), None, "memory starts empty");
            sync(&c);
            assert_eq!(state(), Some(held));
            assert_eq!(version(), Some(7));
        });
    }

    #[test]
    fn a_new_token_starts_empty_and_its_first_list_replaces_whatever_the_version() {
        with_temp_home(|| {
            reset_for_test();
            assert_eq!(apply(&v(9), &cfg("k2c_old")), ApplyOutcome::Replaced);
            reset_for_test();
            sync(&cfg("k2c_new"));
            assert_eq!(
                state(),
                None,
                "another token's store is not this box's names"
            );
            assert_eq!(apply(&v(2), &cfg("k2c_new")), ApplyOutcome::Replaced);
            assert_eq!(version(), Some(2));
            // Unpaired: nothing held, nothing applied.
            sync(&cfg(""));
            assert_eq!(state(), None);
            assert_eq!(apply(&v(10), &cfg("")), ApplyOutcome::Kept);
        });
    }

    #[test]
    fn a_hand_edited_store_goes_through_the_same_checks() {
        with_temp_home(|| {
            reset_for_test();
            let c = cfg("k2c_good");
            assert_eq!(apply(&v(3), &c), ApplyOutcome::Replaced);
            let raw = fs::read_to_string(store_path()).expect("read");
            fs::write(store_path(), raw.replace("alice3.", "ALICE3.")).expect("edit");
            reset_for_test();
            sync(&c);
            assert_eq!(state(), None, "an invalid store is ignored");
            fs::write(store_path(), "not json").expect("edit");
            reset_for_test();
            sync(&c);
            assert_eq!(state(), None);
        });
    }

    /// Features are an object of word to true or false: the true ones are
    /// kept (sorted), false ones are not, unknown words are kept for later
    /// steps, and the store writes the same object form back.
    #[test]
    fn features_are_an_object_of_true_or_false_and_the_store_keeps_that_form() {
        with_temp_home(|| {
            reset_for_test();
            let z = test_zone();
            let body = format!(
                r#"{{"names":[{{"zone":"{z}","fqdn":"alice.{z}","features":{{"voice":true,"e2e":true,"mail":false,"later_word":true}}}}],"primaryZone":"{z}","namesVersion":9007199254740991,"namesStatus":"ok"}}"#
            );
            let (n, dropped) = active(parse(&wire(&body)));
            assert!(dropped.is_empty(), "{dropped:?}");
            assert_eq!(n.version, 9_007_199_254_740_991, "a 53-bit version");
            assert_eq!(n.entries[0].features, vec!["e2e", "later_word", "voice"]);
            let c = cfg("k2c_feat");
            assert_eq!(apply(&parse(&wire(&body)), &c), ApplyOutcome::Replaced);
            let stored: Value = serde_json::from_str(&fs::read_to_string(store_path()).expect("store")).expect("json");
            assert_eq!(
                stored["names"][0]["features"],
                serde_json::json!({"e2e": true, "later_word": true, "voice": true}),
                "the store holds the wire's object form: {stored}"
            );
            reset_for_test();
            sync(&c);
            assert_eq!(current().expect("read back").entries[0].features, vec!["e2e", "later_word", "voice"]);
            // No features key, or null: the entry is kept with none.
            let none = format!(
                r#"{{"names":[{{"zone":"{z}","fqdn":"alice.{z}"}}],"primaryZone":"{z}","namesVersion":1,"namesStatus":"ok"}}"#
            );
            assert!(active(parse(&wire(&none))).0.entries[0].features.is_empty());
            reset_for_test();
        });
    }

    /// A store written by the pre-fix code (features as a list) is set aside
    /// once, never retried in a loop: it is ignored with one log line, the
    /// box holds nothing until the relay list answers, and that answer
    /// replaces it (whatever its version) and is written in today's form.
    #[test]
    fn a_store_in_the_old_list_form_is_set_aside_once_and_replaced() {
        with_temp_home(|| {
            reset_for_test();
            let z = test_zone();
            let c = cfg("k2c_old");
            let owner = super::super::unpair::token_fingerprint("k2c_old");
            let old = format!(
                r#"{{"v":1,"owner":"{owner}","names":[{{"zone":"{z}","fqdn":"alice.{z}","features":["e2e"]}}],"primaryZone":"{z}","namesVersion":5,"namesStatus":"ok"}}"#
            );
            fs::create_dir_all(store_path().parent().expect("dir")).expect("mkdir");
            fs::write(store_path(), &old).expect("write the old store");
            sync(&c);
            assert_eq!(state(), None, "an old-form store is not used");
            assert_eq!(version(), None, "so no X-K2-Names-Version goes out: the answer is a full list");
            sync(&c);
            assert_eq!(state(), None, "read once per token, not again");
            // The same version as the old file still replaces it: nothing is held.
            let body = format!(
                r#"{{"names":[{{"zone":"{z}","fqdn":"alice.{z}","features":{{"e2e":true}}}}],"primaryZone":"{z}","namesVersion":5,"namesStatus":"ok"}}"#
            );
            assert_eq!(apply(&parse(&wire(&body)), &c), ApplyOutcome::Replaced);
            let raw = fs::read_to_string(store_path()).expect("store");
            assert!(raw.contains(r#""features": {"#) && !raw.contains(r#""features": ["#), "rewritten in today's form: {raw}");
            reset_for_test();
            sync(&c);
            assert_eq!(version(), Some(5), "today's form reads back");
            assert_eq!(current().expect("held").entries[0].features, vec!["e2e"]);
            reset_for_test();
        });
    }

    // ── The switch and the seam (A2) ──

    fn names_of(primary: &str, list: &[(&str, &str)]) -> Names {
        Names {
            version: 1,
            primary_zone: primary.to_string(),
            entries: list
                .iter()
                .map(|(zone, fqdn)| NameEntry {
                    zone: zone.to_string(),
                    fqdn: fqdn.to_string(),
                    features: vec!["e2e".to_string()],
                    turn: None,
                })
                .collect(),
        }
    }

    fn k2_box() -> Names {
        names_of("k2.dev", &[("k2.dev", "acme.k2.dev"), ("partner.example", "acme.partner.example")])
    }

    fn partner_box() -> Names {
        names_of("partner.example", &[("k2.dev", "acme.k2.dev"), ("partner.example", "acme.partner.example")])
    }

    /// Step A7: the `X-K2-Subdomain` value. Off and shadow send the bare
    /// label, byte for byte as before; on sends the primary name: the
    /// list's when one is held (never `<label>.k2.dev` then), else the
    /// built name.
    #[test]
    fn the_identity_header_is_the_label_off_and_the_primary_name_on() {
        let built = crate::hosts::box_host("acme");
        assert_eq!(identity_header_in(Mode::Off, None, "acme"), "acme");
        assert_eq!(identity_header_in(Mode::Off, Some(&partner_box()), "acme"), "acme");
        assert_eq!(identity_header_in(Mode::Shadow, Some(&partner_box()), "acme"), "acme");
        assert_eq!(identity_header_in(Mode::On, None, "acme"), built, "on, no list: the built name");
        let on = identity_header_in(Mode::On, Some(&partner_box()), "acme");
        assert_eq!(on, "acme.partner.example", "on: the list's primary");
        assert_ne!(on, built, "never the built name while a list is held");
        // A held list with a k2.dev primary (a server that keeps its k2.dev
        // name): that name, in every brand (the built name in brand k2).
        assert_eq!(identity_header_in(Mode::On, Some(&k2_box()), "acme"), "acme.k2.dev", "a k2.dev primary");
    }

    #[test]
    fn the_switch_reads_off_shadow_and_on_and_nothing_else() {
        assert_eq!(Mode::parse("off"), Some(Mode::Off));
        assert_eq!(Mode::parse(" Shadow "), Some(Mode::Shadow));
        assert_eq!(Mode::parse("ON"), Some(Mode::On));
        assert_eq!(Mode::parse("yes"), None);
        assert_eq!(Mode::parse(""), None);
        for m in [Mode::Off, Mode::Shadow, Mode::On] {
            assert_eq!(Mode::parse(m.as_str()), Some(m));
        }
        assert_eq!(Mode::default(), Mode::Off);
    }

    /// Status shows only `on` or `off`: shadow changes nothing a client
    /// sees, so it reads `off` (the daemon log says when a box is in it).
    #[test]
    fn status_shows_shadow_as_off() {
        assert_eq!(Mode::On.public_str(), "on");
        assert_eq!(Mode::Off.public_str(), "off");
        assert_eq!(Mode::Shadow.public_str(), "off");
    }

    /// A box in the build's zone (k2.dev in brand k2, k5.dev in brand k5) is
    /// off unless tunnel.json says otherwise; a box whose primary zone is
    /// a partner's, or our other zone, is on by itself; the env var
    /// overrides both (tests only); unknown values are ignored.
    #[test]
    fn the_switch_defaults_off_for_k2_dev_and_on_for_a_partner_primary() {
        let p = crate::hosts::PRIMARY_ZONE;
        let own_name = format!("acme.{p}");
        let own_box = names_of(p, &[(p, own_name.as_str()), ("partner.example", "acme.partner.example")]);
        assert_eq!(mode_from(None, None, None), Mode::Off, "no list, no setting");
        if crate::brand::IS_OURS {
            assert_eq!(mode_from(None, None, Some(&own_box)), Mode::Off, "a primary in the build's zone");
            assert_eq!(mode_from(None, Some("shadow"), Some(&own_box)), Mode::Shadow);
            assert_eq!(mode_from(None, Some("bogus"), Some(&own_box)), Mode::Off);
        } else {
            // A partner brand has no platform zone: any held list turns the
            // switch on by itself, and tunnel.json cannot turn it off.
            assert_eq!(mode_from(None, None, Some(&own_box)), Mode::On, "partner brand: own zone is on by itself");
            assert_eq!(mode_from(None, Some("shadow"), Some(&own_box)), Mode::On, "partner brand: tunnel.json cannot hold shadow");
            assert_eq!(mode_from(None, Some("off"), Some(&own_box)), Mode::On, "partner brand: tunnel.json cannot turn it off");
            assert_eq!(mode_from(None, Some("shadow"), None), Mode::Shadow);
            assert_eq!(mode_from(None, Some("bogus"), None), Mode::Off);
        }
        assert_eq!(mode_from(None, Some("on"), None), Mode::On);
        assert_eq!(mode_from(None, None, Some(&partner_box())), Mode::On, "partner primary");
        assert_eq!(
            mode_from(None, Some("off"), Some(&partner_box())),
            Mode::On,
            "tunnel.json cannot turn a partner box off: it has no built name that works"
        );
        let other = if p == "k2.dev" { "k5.dev" } else { "k2.dev" };
        let other_name = format!("acme.{other}");
        let other_box = names_of(other, &[(other, other_name.as_str())]);
        assert_eq!(mode_from(None, None, Some(&other_box)), Mode::On, "only the build's zone builds");
        if crate::brand::BRAND_ID == "k2" {
            assert_eq!(mode_from(None, None, Some(&k2_box())), Mode::Off, "a k2.dev primary, as before");
        }
        assert_eq!(mode_from(Some("off"), Some("on"), Some(&partner_box())), Mode::Off, "env wins");
        assert_eq!(mode_from(Some("shadow"), None, None), Mode::Shadow);
        assert_eq!(mode_from(Some("nope"), Some("on"), None), Mode::On, "bad env: tunnel.json");
    }

    /// The env override is never even read when the build does not honour
    /// it, and only debug builds do.
    #[test]
    fn the_env_override_is_read_only_when_the_build_honours_it() {
        assert_eq!(
            env_override_in(false, || panic!("a build that does not honour {MODE_ENV} read it")),
            None
        );
        assert_eq!(env_override_in(true, || Some("on".to_string())).as_deref(), Some("on"));
        assert_eq!(MODE_ENV_HONOURED, cfg!(debug_assertions));
    }

    /// Run in a release-profile test build (`cargo test --release`): the
    /// override is off there, so a release daemon ignores the env var.
    #[cfg(not(debug_assertions))]
    #[test]
    fn a_release_build_ignores_the_env_override() {
        assert!(!MODE_ENV_HONOURED);
        assert_eq!(env_override(), None);
    }

    #[test]
    fn the_seam_builds_the_old_name_when_off_or_without_a_list() {
        // The built name: under this build's box zone (k2.dev in brand k2).
        let built = crate::hosts::box_host("acme");
        for mode in [Mode::Off, Mode::Shadow, Mode::On] {
            assert_eq!(primary_host_in(mode, None, "acme"), built, "{mode:?}");
            assert_eq!(hosts_in(mode, None, "acme"), vec![built.clone()], "{mode:?}");
        }
        let p = partner_box();
        assert_eq!(primary_host_in(Mode::Off, Some(&p), "acme"), built);
        assert_eq!(hosts_in(Mode::Off, Some(&p), "acme"), vec![built.clone()]);
        // Byte for byte what box_host builds, odd labels included.
        for label in ["", "Acme", " acme ", "acme.k2.dev"] {
            assert_eq!(primary_host_in(Mode::Off, None, label), crate::hosts::box_host(label));
        }
    }

    #[test]
    fn the_seam_reads_the_list_when_on_primary_first() {
        let p = partner_box();
        assert_eq!(primary_host_in(Mode::On, Some(&p), "acme"), "acme.partner.example");
        assert_eq!(
            hosts_in(Mode::On, Some(&p), "acme"),
            vec!["acme.partner.example", "acme.k2.dev"],
            "primary first, then the rest in list order"
        );
        let k = k2_box();
        assert_eq!(primary_host_in(Mode::On, Some(&k), "acme"), "acme.k2.dev");
        assert_eq!(hosts_in(Mode::On, Some(&k), "acme"), vec!["acme.k2.dev", "acme.partner.example"]);
    }

    #[test]
    fn shadow_uses_the_built_name_even_when_the_list_disagrees() {
        // The built name: this build's box zone (acme.k2.dev in brand k2).
        let built = crate::hosts::box_host("acme");
        let p = partner_box();
        assert_eq!(primary_host_in(Mode::Shadow, Some(&p), "acme"), built);
        assert_eq!(hosts_in(Mode::Shadow, Some(&p), "acme"), vec![built.clone()]);
        let k = k2_box();
        assert_eq!(primary_host_in(Mode::Shadow, Some(&k), "acme"), built);
    }

    /// The seam reads what the relay list stored, and the switch in
    /// tunnel.json, end to end.
    #[test]
    fn the_seam_follows_the_stored_list_and_the_tunnel_json_switch() {
        if env_override().is_some() {
            panic!("{MODE_ENV} is set in the test environment; unset it to run this test");
        }
        with_temp_home(|| {
            reset_for_test();
            let mut c = cfg("k2c_seam");
            let p = crate::hosts::PRIMARY_ZONE;
            let renamed = format!("renamed.{p}");
            if crate::brand::IS_OURS {
                let built = crate::hosts::box_host("acme");
                let body = ok_body(
                    4,
                    ZONE,
                    &[entry(ZONE, &format!("acme.{ZONE}")), entry("k2.dev", "acme.k2.dev")],
                );
                assert_eq!(apply(&parse(&wire(&body)), &c), ApplyOutcome::Replaced);
                assert_eq!(mode_for(&c), Mode::On, "a non-k2.dev primary is on by itself");
                assert_eq!(primary_host(&c, "acme"), format!("acme.{ZONE}"));
                assert_eq!(hosts(&c, "acme"), vec![format!("acme.{ZONE}"), "acme.k2.dev".to_string()]);

                // A list in the build's zone (k2.dev in brand k2, k5.dev in k5).
                reset_for_test();
                let body = ok_body(5, p, &[entry(p, &renamed)]);
                assert_eq!(apply(&parse(&wire(&body)), &c), ApplyOutcome::Replaced);
                assert_eq!(mode_for(&c), Mode::Off);
                assert_eq!(primary_host(&c, "acme"), built, "off: built from the label");
                c.names_mode = Some("shadow".to_string());
                assert_eq!(primary_host(&c, "acme"), built, "shadow: built, disagreement logged");
                c.names_mode = Some("on".to_string());
                assert_eq!(primary_host(&c, "acme"), renamed, "on: the list");
                // The public URL (status, /boot-status publicHost) follows it.
                c.subdomain = " acme ".to_string();
                assert_eq!(c.public_url(), Some(format!("https://{renamed}")));
                assert_eq!(held_primary_zone().as_deref(), Some(p));
                c.names_mode = Some("off".to_string());
                assert_eq!(c.public_url(), Some(format!("https://{built}")), "off: as before");
                c.subdomain = String::new();
                assert_eq!(c.public_url(), None);
                c.names_mode = Some("on".to_string());

                // this_primary_host reads the switch from tunnel.json on disk.
                crate::tunnel::config::save(&c).expect("save");
                assert_eq!(mode(), Mode::On);
                assert_eq!(this_primary_host("acme"), renamed);
                c.names_mode = None;
                crate::tunnel::config::save(&c).expect("save");
                assert_eq!(mode(), Mode::Off);
                assert_eq!(this_primary_host("acme"), built);
            } else {
                // A partner brand has no platform zone: any held list in its
                // own box zone turns the switch on by itself, and tunnel.json
                // cannot turn it off. Use a non-reserved server label ("acme"
                // is reserved by the tenant check).
                let built_zoe = crate::hosts::box_host("zoe");
                let body = ok_body(4, p, &[entry(p, &format!("zoe.{p}"))]);
                assert_eq!(apply(&parse(&wire(&body)), &c), ApplyOutcome::Replaced);
                assert_eq!(mode_for(&c), Mode::On, "partner brand: held list is on by itself");
                assert_eq!(primary_host(&c, "zoe"), format!("zoe.{p}"));
                assert_eq!(hosts(&c, "zoe"), vec![format!("zoe.{p}")]);

                let body = ok_body(5, p, &[entry(p, &renamed)]);
                assert_eq!(apply(&parse(&wire(&body)), &c), ApplyOutcome::Replaced);
                assert_eq!(mode_for(&c), Mode::On);
                assert_eq!(primary_host(&c, "zoe"), renamed);
                c.subdomain = " zoe ".to_string();
                assert_eq!(c.public_url(), Some(format!("https://{renamed}")));
                assert_eq!(held_primary_zone().as_deref(), Some(p));
                c.names_mode = Some("off".to_string());
                assert_eq!(mode_for(&c), Mode::On, "tunnel.json cannot turn a partner box off");
                assert_eq!(c.public_url(), Some(format!("https://{renamed}")));
                c.subdomain = String::new();
                assert_eq!(c.public_url(), None);
                crate::tunnel::config::save(&c).expect("save");
                assert_eq!(this_primary_host("zoe"), renamed);

                // With no held list, tunnel.json controls mode() and built host applies.
                fs::remove_file(store_path()).expect("remove store");
                reset_for_test();
                c.names_mode = Some("on".to_string());
                crate::tunnel::config::save(&c).expect("save");
                assert_eq!(mode(), Mode::On);
                assert_eq!(this_primary_host("zoe"), built_zoe);
                c.names_mode = None;
                crate::tunnel::config::save(&c).expect("save");
                assert_eq!(mode(), Mode::Off);
                assert_eq!(this_primary_host("zoe"), built_zoe);
            }

            // A list in our OTHER zone (a K5 box that kept k2.dev): on by
            // itself, whatever tunnel.json says, so the box serves its list.
            if let Some(other) = crate::hosts::PLATFORM_ZONES.get(1) {
                reset_for_test();
                let body = ok_body(6, other, &[entry(other, &format!("acme.{other}"))]);
                assert_eq!(apply(&parse(&wire(&body)), &c), ApplyOutcome::Replaced);
                assert_eq!(mode_for(&c), Mode::On, "{other}: on by itself");
                assert_eq!(this_primary_host("acme"), format!("acme.{other}"));
                assert!(!managed_by_provider(&c), "{other} is ours");
                assert_eq!(box_zone(), *other);
            }
            reset_for_test();
        });
    }

    /// No route writes the switch: the /cli/tunnel/config update has no
    /// such field, so a body that names it changes nothing.
    #[test]
    fn the_config_route_cannot_set_the_switch() {
        with_temp_home(|| {
            let mut c = cfg("k2c_route");
            c.names_mode = Some("off".to_string());
            crate::tunnel::config::save(&c).expect("save");
            let upd: crate::tunnel::TunnelConfigUpdate = serde_json::from_str(
                r#"{"namesMode":"on","names_mode":"on","subdomain":"acme"}"#,
            )
            .expect("an update body");
            crate::tunnel::set_config(upd).expect("set_config");
            let back = crate::tunnel::config::load_without_token().expect("load");
            assert_eq!(back.subdomain, "acme", "the update itself applied");
            assert_eq!(back.names_mode.as_deref(), Some("off"), "the switch did not move");
        });
    }

    /// Step A2b: a box is managed by its provider only while it holds an
    /// active list for its token whose primary zone is not k2.dev. After a
    /// restart the answer comes from the store.
    #[test]
    fn managed_by_provider_only_with_a_held_partner_primary() {
        with_temp_home(|| {
            reset_for_test();
            let p = crate::hosts::PRIMARY_ZONE;
            let c = cfg("k2c_partner");
            assert!(!managed_by_provider(&c), "no list");
            if crate::brand::IS_OURS {
                let ours = entry(p, &format!("acme.{p}"));
                let theirs = entry("partner.example", "acme.partner.example");
                let k2_primary = parse(&wire(&ok_body(1, p, &[ours.clone(), theirs.clone()])));
                assert_eq!(apply(&k2_primary, &c), ApplyOutcome::Replaced);
                assert!(!managed_by_provider(&c), "a platform-zone primary");
                let partner = parse(&wire(&ok_body(2, "partner.example", &[ours, theirs])));
                assert_eq!(apply(&partner, &c), ApplyOutcome::Replaced);
            } else {
                let partner = parse(&wire(&ok_body(2, p, &[entry(p, &format!("zoe.{p}"))])));
                assert_eq!(apply(&partner, &c), ApplyOutcome::Replaced);
            }
            assert!(managed_by_provider(&c), "a partner primary");
            reset_for_test(); // a daemon restart
            assert!(managed_by_provider(&c), "the stored list, read at once");
            assert!(
                !managed_by_provider(&cfg("k2c_other")),
                "another token's list is not this box's"
            );
            assert!(managed_by_provider(&c), "back on the partner token");
            let none = parse(&wire(r#"{"names":[],"namesVersion":3,"namesStatus":"none"}"#));
            assert_eq!(apply(&none, &c), ApplyOutcome::Replaced);
            assert!(!managed_by_provider(&c), "a revoked list");
            reset_for_test();
        });
    }

    /// After a daemon start, before any relay refresh, the first ask (the
    /// renewer's first check, a TURN request) reads the STORED list: the box
    /// zone of a box that kept its names in our other zone is that zone from
    /// the first ask, never the build's by default.
    #[test]
    fn brand_rule_the_stored_list_is_read_before_the_first_ask() {
        let Some(other) = crate::hosts::PLATFORM_ZONES.get(1) else {
            return; // a brand that isn't ours has no platform zone
        };
        with_temp_home(|| {
            reset_for_test();
            let c = cfg("k2c_first_ask");
            crate::tunnel::config::save(&c).expect("save tunnel.json");
            let list = parse(&wire(&ok_body(1, other, &[entry(other, &format!("zoe.{other}"))])));
            assert_eq!(apply(&list, &c), ApplyOutcome::Replaced, "stored");
            reset_for_test(); // a daemon start: memory empty, the store on disk
            assert_eq!(box_platform_zone().as_deref(), crate::hosts::PLATFORM_ZONE, "memory alone: not loaded yet");
            ensure_loaded();
            assert_eq!(box_platform_zone().as_deref(), Some(*other), "the stored list, from the first ask");
            assert_eq!(super::super::tls::sans_for("zoe"), [format!("zoe.{other}"), format!("*.zoe.{other}")]);
            // Once loaded it reads nothing more: a later store change waits for
            // the relay refresh, as before.
            ensure_loaded();
            assert_eq!(box_zone(), *other);
            reset_for_test();
        });
    }

    /// Both of our zones are ours in either of our brands: a list whose
    /// primary is our OTHER zone (a K5 box that kept its k2.dev names, a K2
    /// box moved to k5.dev) is not a provider's, while its switch is still
    /// on by itself (no built name in that zone works). A partner's list is
    /// always its provider's, and a partner's own zone is never ours.
    #[test]
    fn brand_rule_both_of_our_zones_are_ours_and_the_switch_follows_the_built_zone() {
        with_temp_home(|| {
            reset_for_test();
            let c = cfg("k2c_both_zones");
            assert_eq!(box_platform_zone().as_deref(), crate::hosts::PLATFORM_ZONE, "no list: the build's");
            assert_eq!(box_zone(), crate::hosts::ZONE);
            for (i, zone) in crate::hosts::BOX_NAME_ZONES.iter().enumerate() {
                let fqdn = format!("zoe.{zone}");
                let list = parse(&wire(&ok_body(i as u64 + 1, zone, &[entry(zone, &fqdn)])));
                assert_eq!(apply(&list, &c), ApplyOutcome::Replaced, "{zone}");
                let built = *zone == crate::hosts::PRIMARY_ZONE;
                if crate::brand::IS_OURS {
                    // An owner's rebind is not refused as the provider's
                    // (tunnel::identity), and names follow the box's zone.
                    assert!(!managed_by_provider(&c), "{zone} is ours in brand {}", crate::brand::BRAND_ID);
                    assert_eq!(box_platform_zone().as_deref(), Some(*zone), "{zone}: the box's own zone");
                    assert_eq!(box_zone(), *zone);
                    assert_eq!(label_in_box_zone("zoe"), fqdn);
                } else {
                    assert!(managed_by_provider(&c), "a partner's list is its provider's: {zone}");
                    assert_eq!(box_platform_zone(), None, "a partner has no platform zone");
                    assert_eq!(box_zone(), crate::hosts::ZONE);
                }
                let names = names_of(zone, &[(zone, fqdn.as_str())]);
                let want = if built && crate::brand::IS_OURS { Mode::Off } else { Mode::On };
                assert_eq!(mode_from(None, None, Some(&names)), want, "{zone}: the switch follows the built zone");
                assert_eq!(mode_from(None, Some("off"), Some(&names)), want, "{zone}: tunnel.json can't turn it off");
            }
            // A provider's zone on one of our boxes: the provider's, and the
            // box's own names stay in the build's zone.
            if crate::brand::IS_OURS {
                let list = parse(&wire(&ok_body(10, "partner.example", &[entry("partner.example", "zoe.partner.example")])));
                assert_eq!(apply(&list, &c), ApplyOutcome::Replaced);
                assert!(managed_by_provider(&c), "a provider's zone is never ours");
                assert_eq!(box_platform_zone().as_deref(), crate::hosts::PLATFORM_ZONE);
                assert_eq!(box_zone(), crate::hosts::ZONE);
            }
            match crate::brand::BRAND_ID {
                "k5" => {
                    // The upgraded box: a K5 build holding a k2.dev list.
                    let list = parse(&wire(&ok_body(20, "k2.dev", &[entry("k2.dev", "zoe.k2.dev")])));
                    assert_eq!(apply(&list, &c), ApplyOutcome::Replaced);
                    assert!(!managed_by_provider(&c), "its owner's rebind is not refused");
                    assert_eq!(box_zone(), "k2.dev", "its names, certificate and TURN stay under k2.dev");
                    let names = names_of("k2.dev", &[("k2.dev", "zoe.k2.dev")]);
                    assert_eq!(mode_from(None, Some("off"), Some(&names)), Mode::On, "a k2.dev list on a K5 box serves its names");
                }
                "k2" => {
                    let list = parse(&wire(&ok_body(20, "k5.dev", &[entry("k5.dev", "zoe.k5.dev")])));
                    assert_eq!(apply(&list, &c), ApplyOutcome::Replaced);
                    assert!(!managed_by_provider(&c));
                    assert_eq!(box_zone(), "k5.dev");
                }
                _ => {}
            }
            reset_for_test();
        });
    }

    /// Step A8: a partner box keeps its switch on after its names are
    /// revoked, from the zone of its own earlier list, across a restart.
    /// A k2.dev box stays off, and a `none` answer never sets the zone
    /// itself (its `primaryZone` is not read).
    #[test]
    fn a_revoked_partner_box_keeps_its_switch_on() {
        with_temp_home(|| {
            reset_for_test();
            let _env = crate::test_env::EnvVar::remove(MODE_ENV);
            let c = cfg("k2c_partner");
            let pz = TENANT_ZONE.unwrap_or("partner.example");
            let none = |v: u64| {
                parse(&wire(&format!(
                    r#"{{"names":[],"namesVersion":{v},"namesStatus":"none","primaryZone":"{pz}"}}"#
                )))
            };
            assert_eq!(apply(&none(1), &c), ApplyOutcome::Replaced);
            assert_eq!(mode_for(&c), Mode::Off, "no list before: the answer's zone is not read");

            let partner = entry(pz, &format!("zoe.{pz}"));
            let ok = parse(&wire(&ok_body(2, pz, std::slice::from_ref(&partner))));
            assert_eq!(apply(&ok, &c), ApplyOutcome::Replaced);
            assert_eq!(apply(&none(3), &c), ApplyOutcome::Replaced);
            assert_eq!(state(), Some(BoxNames::Revoked { version: 3 }));
            assert_eq!(mode_for(&c), Mode::On, "the zone the names were revoked from");
            assert_eq!(held_primary_zone(), None, "status shows no list");
            let stored = fs::read_to_string(store_path()).expect("stored");
            assert!(stored.contains(&format!("\"revokedFrom\": \"{pz}\"")), "{stored}");
            reset_for_test(); // a daemon restart
            sync(&c); // the first relay refresh (or released()) loads the store
            assert_eq!(mode_for(&c), Mode::On, "read back from the store");
            assert_eq!(apply(&none(4), &c), ApplyOutcome::Replaced);
            assert_eq!(mode_for(&c), Mode::On, "a second none keeps the zone");
            let back = parse(&wire(&ok_body(5, pz, &[partner])));
            assert_eq!(apply(&back, &c), ApplyOutcome::Replaced);
            let stored = fs::read_to_string(store_path()).expect("stored");
            assert!(!stored.contains("revokedFrom"), "an active list has none: {stored}");

            if let Some(plat) = crate::hosts::PLATFORM_ZONE {
                let ours = parse(&wire(&ok_body(6, plat, &[entry(plat, &format!("acme.{plat}"))])));
                assert_eq!(apply(&ours, &c), ApplyOutcome::Replaced);
                assert_eq!(apply(&none(7), &c), ApplyOutcome::Replaced);
                assert_eq!(mode_for(&c), Mode::Off, "a platform-zone box stays on its tunnel.json setting");
            }
            reset_for_test();
        });
    }

    // ── The tenant check (a brand that isn't ours) ──

    /// The box zone of a stand-in partner brand (brand/xy's).
    const TENANT: &str = "box.desk.example.invalid";

    /// A partner refuses ANY names entry outside its own box zone, k2.dev
    /// above all: one such entry refuses the whole block, wherever it sits
    /// in the list and whatever the primary is. Its own zone alone is taken.
    #[test]
    fn brand_rule_a_partner_refuses_any_names_entry_outside_its_zone() {
        assert!(!crate::brand::label_is_reserved("zoe"), "the sample label is a name a server can take");
        let own = entry(TENANT, &format!("zoe.{TENANT}"));
        let foreign = [
            ("k2.dev", "zoe.k2.dev"),
            ("k5.dev", "zoe.k5.dev"),
            ("app.desk.example.invalid", "zoe.app.desk.example.invalid"),
            ("desk.example.invalid", "zoe.desk.example.invalid"),
            ("eu.box.desk.example.invalid", "zoe.eu.box.desk.example.invalid"),
            ("box.desk.example.invalid.k2.dev", "zoe.box.desk.example.invalid.k2.dev"),
            ("partner.example", "zoe.partner.example"),
        ];
        for (zone, fqdn) in foreign {
            let other = entry(zone, fqdn);
            for body in [
                ok_body(1, zone, std::slice::from_ref(&other)),
                ok_body(2, TENANT, &[own.clone(), other.clone()]),
                ok_body(3, zone, &[other.clone(), own.clone()]),
            ] {
                let why = malformed(parse_for(&wire(&body), Some(TENANT)));
                assert!(
                    why.contains(&format!("zone {zone} is not this brand's zone {TENANT}")),
                    "{zone}: {why}"
                );
            }
        }
        let (n, dropped) = active(parse_for(&wire(&ok_body(4, TENANT, &[own])), Some(TENANT)));
        assert_eq!(n.primary().fqdn, format!("zoe.{TENANT}"));
        assert!(dropped.is_empty(), "{dropped:?}");
        // Ours take any zone: K2 Web's multi-zone names.
        let both = [entry("k2.dev", "zoe.k2.dev"), entry("partner.example", "zoe.partner.example")];
        let (n, _) = active(parse_for(&wire(&ok_body(5, "partner.example", &both)), None));
        assert_eq!(n.entries.len(), 2);
    }

    /// A partner whose boxes sit directly under its own domain takes a
    /// server's name there (one label, not reserved) and refuses the whole
    /// block for any other: its site and mail labels, a `_` name, a label of
    /// fewer than 3 characters, an all-digit label, a nested name, the
    /// brand's own extras, and a `turn` name outside the server's name.
    #[test]
    fn brand_rule_a_partner_names_list_refuses_a_reserved_label() {
        const APEX: &str = "partner.example";
        let one = |fqdn: &str| ok_body(1, APEX, &[entry(APEX, fqdn)]);
        let (n, dropped) = active(parse_for(&wire(&one("box1.partner.example")), Some(APEX)));
        assert_eq!(n.primary().fqdn, "box1.partner.example");
        assert!(dropped.is_empty(), "{dropped:?}");
        let mut refused: Vec<String> = ["www", "mail", "autodiscover", "app", "edge", "_dmarc", "b1", "b", "42", "turn-box1", "x.box1"]
            .iter()
            .map(|l| format!("{l}.{APEX}"))
            .collect();
        refused.extend(crate::hosts::RESERVED_EXTRAS.iter().map(|l| format!("{l}.{APEX}")));
        for fqdn in &refused {
            let got = parse_for(&wire(&one(fqdn)), Some(APEX));
            assert!(matches!(got, NamesAnswer::Malformed(_)), "{fqdn} is not a server's name: {got:?}");
        }
        let why = malformed(parse_for(&wire(&one("www.partner.example")), Some(APEX)));
        assert!(why.contains("fqdn www.partner.example is the reserved label www"), "{why}");
        let why = malformed(parse_for(&wire(&one("x.box1.partner.example")), Some(APEX)));
        assert!(why.contains("is not one label under partner.example"), "{why}");
        let with_turn = |turn: &str| {
            let e = format!(r#"{{"zone":"{APEX}","fqdn":"box1.{APEX}","turn":"{turn}","features":{{"voice":true}}}}"#);
            ok_body(2, APEX, &[e])
        };
        assert!(matches!(parse_for(&wire(&with_turn("turn.box1.partner.example")), Some(APEX)), NamesAnswer::Usable { .. }));
        let why = malformed(parse_for(&wire(&with_turn("turn-box1.partner.example")), Some(APEX)));
        assert!(why.contains("turn turn-box1.partner.example is not under box1.partner.example"), "{why}");
        // Ours take any label: the control plane's own names.
        assert!(matches!(parse_for(&wire(&one("www.partner.example")), None), NamesAnswer::Usable { .. }));
    }

    /// The compiled rule follows the brand: ours take a k2.dev names block,
    /// a brand that isn't ours refuses it, keeps nothing and writes no
    /// store. Under `K2_BRAND_DIR=brand/xy` this is the xy build fed a
    /// k2.dev names block.
    #[test]
    fn brand_rule_a_k2_dev_block_is_refused_unless_the_brand_is_ours() {
        let ours = crate::brand::IS_OURS;
        assert_eq!(TENANT_ZONE, if ours { None } else { Some(crate::hosts::PRIMARY_ZONE) });
        assert_eq!(TENANT_ZONE.is_none(), crate::hosts::PLATFORM_ZONE.is_some());
        let body = ok_body(9, "k2.dev", &[entry("k2.dev", "acme.k2.dev")]);
        match parse(&wire(&body)) {
            NamesAnswer::Usable { .. } if ours => {}
            NamesAnswer::Malformed(why) if !ours => {
                assert!(why.contains("zone k2.dev is not this brand's zone"), "{why}")
            }
            other => panic!("ours={ours}: a k2.dev block gave {other:?}"),
        }
        with_temp_home(|| {
            reset_for_test();
            let c = cfg("k2c_tenant");
            let got = apply(&parse(&wire(&body)), &c);
            if ours {
                assert_eq!(got, ApplyOutcome::Replaced);
            } else {
                assert_eq!(got, ApplyOutcome::Kept, "a partner keeps what it had");
                assert_eq!(state(), None, "nothing is held");
                assert!(!store_path().exists(), "nothing is stored");
            }
            reset_for_test();
        });
    }

    // ── TURN and voice (the names list's `turn`) ──

    fn with_turn(mut n: Names, turn: &str) -> Names {
        let primary = n.primary_zone.clone();
        n.entries.iter_mut().find(|e| e.zone == primary).expect("primary").turn = Some(turn.to_string());
        n
    }

    /// TURN prefers the list's `turn` only with the switch on and a list
    /// that has one; voice is `voice.` and the list's primary name when on.
    /// Off, in shadow or with no list: the built names, byte for byte.
    #[test]
    fn turn_and_voice_prefer_the_list_when_the_switch_is_on() {
        let built = crate::hosts::turn_host("acme");
        let p = with_turn(partner_box(), "turn.acme.partner.example");
        assert_eq!(turn_host_in(Mode::On, Some(&p), built.clone()), "turn.acme.partner.example");
        assert_eq!(turn_host_in(Mode::Shadow, Some(&p), built.clone()), built);
        assert_eq!(turn_host_in(Mode::Off, Some(&p), built.clone()), built);
        assert_eq!(turn_host_in(Mode::On, None, built.clone()), built);
        assert_eq!(turn_host_in(Mode::On, Some(&partner_box()), built.clone()), built, "a list with no turn");
        let voice = crate::hosts::voice_host("acme");
        assert_eq!(voice_host_in(Mode::On, Some(&p), "acme"), "voice.acme.partner.example");
        assert_eq!(voice_host_in(Mode::Shadow, Some(&p), "acme"), voice);
        assert_eq!(voice_host_in(Mode::Off, Some(&p), "acme"), voice);
        assert_eq!(voice_host_in(Mode::On, None, "acme"), voice);
    }

    /// The box TURN zone is the held list's primary zone, ours or a
    /// partner's, never the build's zone for a partner's list; with no list,
    /// our build's platform zone, none in a brand that isn't ours.
    #[test]
    fn brand_rule_the_box_turn_zone_is_the_held_primary_zone() {
        assert_eq!(box_turn_zone_in(None), crate::hosts::PLATFORM_ZONE);
        assert_eq!(box_turn_zone_in(Some(&k2_box())), Some("k2.dev"));
        assert_eq!(box_turn_zone_in(Some(&partner_box())), Some("partner.example"), "a partner's own zone");
        assert!(!box_turn_zone_in(Some(&partner_box())).is_some_and(crate::hosts::is_platform_zone), "never one of ours");
    }

    /// TURN names are the relay's alone, in every zone: no server takes a
    /// `turn-*` label (the shared rule, `k2_brand`'s `reserved.rs`, so a
    /// brand's `zones.reserved` need not and may not list it), and nothing
    /// on a box takes the nested `turn` label (`turn.<label>.<zone>`, the
    /// tunnel TURN name). A names list with such a server name is refused.
    #[test]
    fn brand_rule_turn_names_are_reserved_in_every_zone() {
        for l in ["turn-zoe", "turn-a1", "TURN-zoe", "turn-"] {
            assert!(crate::brand::label_is_reserved(l), "{l}");
        }
        assert!(!crate::brand::label_is_reserved("turnip"), "only the turn- prefix");
        assert!(crate::skin::is_reserved_nested_label("turn"), "the nested turn label");
        assert!(crate::skin::is_reserved_nested_label("TURN"));
        // A partner's list (the tenant check every partner build runs).
        let zone = TENANT_ZONE.unwrap_or("partner.example");
        let body = ok_body(1, zone, &[entry(zone, &format!("turn-zoe.{zone}"))]);
        assert!(matches!(parse_for(&wire(&body), Some(zone)), NamesAnswer::Malformed(_)), "a server named turn-zoe");
    }
}
