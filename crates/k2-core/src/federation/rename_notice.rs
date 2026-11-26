//! Workspace rename notices (0.46.19): when a workspace's handle or display
//! name changes, every paired peer that may hold a connection to it learns
//! the new names, so its `k2 connections list` follows the rename.
//!
//! ## Wire
//!
//! A notice is an ordinary federation envelope (the signed path messages
//! use, `POST /cli/federation/inbound`): [`SignalKind::Custom`] with `kind`
//! = [`WORKSPACE_RENAMED_KIND`] and a [`RenameNotice`] payload. `from` is
//! `Agent { workspace: <id>, name: <new handle> }` and `to` is
//! `Workspace { workspace: <id> }`, both the renamed workspace. A server
//! older than 0.46.19 answers 400 ("not addressed to an agent") and the
//! sender's outbox dead-letters it; nothing reaches a chat there.
//!
//! The envelope proves which PEER sent it (signature against the pinned key,
//! `Trusted` + `inbound`, replay / skew / ttl). It does not prove the
//! workspace id is that peer's: [`check_notice`] binds the payload to the
//! signal's own `from` / `to`, and [`apply_to_connections`] updates only
//! rows that point at that peer AND are already bound to that workspace id
//! (from the peer's signed roster). A row is never matched by a name alone,
//! and a notice naming a workspace id that is bound only under another peer
//! is refused ([`RenameRefusal::NotYourWorkspace`]).
//!
//! ## Sender ([`observe`])
//!
//! The names each workspace last had are kept in
//! `~/.k2/federation/workspace-names.json` (0600). The daemon compares the
//! live names with it (after every identity write, and on a periodic sweep
//! that catches any other path), and for each change hands a [`NameChange`]
//! to its issuer, which seals one envelope per peer into the durable
//! federation outbox. The first observation only records a baseline, so an
//! upgrade sends nothing.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};

use crate::awareness::{AgentAddress, AgentSignal, Delivery, SignalKind, WorkspaceId};
use crate::db::schema::WorkspaceRemoteConnection;
use crate::workspace::handle::RosterPeerScope;

/// `SignalKind::Custom.kind` of a rename notice.
pub const WORKSPACE_RENAMED_KIND: &str = "workspace-renamed";

/// Payload version. The receiver accepts only this one.
pub const RENAME_NOTICE_VERSION: u32 = 1;

/// Longest workspace id a notice may name (K2 ids are UUIDs).
const WORKSPACE_ID_MAX: usize = 128;
/// Longest handle (the federation handle cap).
const HANDLE_MAX: usize = 64;
/// Longest display name accepted before it is capped for storage.
const DISPLAY_MAX: usize = 256;

/// The payload of a rename notice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RenameNotice {
    pub v: u32,
    /// The renamed workspace's `projects.id` on the sending server.
    pub workspace_id: String,
    /// Its handle now.
    pub handle: String,
    /// Its display name (`projects.name`) now.
    pub display_name: String,
    /// The handle before this change (equal to `handle` for a display-name
    /// change). Informational: rows are matched by workspace id.
    pub previous_handle: String,
    #[serde(default)]
    pub previous_display_name: String,
    /// The sender's version of this workspace's names: strictly increasing
    /// on that server (never below its clock in milliseconds). A receiver
    /// applies a notice only when it is newer than the last one it applied
    /// for that peer and workspace, so a late older notice never wins.
    pub seq: u64,
}

impl RenameNotice {
    pub fn from_change(c: &NameChange) -> Self {
        Self {
            v: RENAME_NOTICE_VERSION,
            workspace_id: c.workspace_id.clone(),
            handle: c.handle.clone(),
            display_name: c.display_name.clone(),
            previous_handle: c.previous_handle.clone(),
            previous_display_name: c.previous_display_name.clone(),
            seq: c.seq,
        }
    }

    /// The signal a sender seals: from the renamed workspace (by its new
    /// handle) to that same workspace.
    pub fn signal(&self) -> AgentSignal {
        AgentSignal {
            delivery: Delivery::Inbox,
            ..AgentSignal::new(
                AgentAddress::Agent {
                    workspace: WorkspaceId(self.workspace_id.clone()),
                    name: self.handle.clone(),
                },
                AgentAddress::Workspace { workspace: WorkspaceId(self.workspace_id.clone()) },
                SignalKind::Custom {
                    kind: WORKSPACE_RENAMED_KIND.to_string(),
                    payload: serde_json::to_value(self).unwrap_or(serde_json::Value::Null),
                },
            )
        }
    }
}

/// True for a signal carrying a rename notice.
pub fn is_rename_signal(signal: &AgentSignal) -> bool {
    matches!(&signal.kind, SignalKind::Custom { kind, .. } if kind == WORKSPACE_RENAMED_KIND)
}

/// Why a verified envelope's rename notice was refused. Every variant
/// changes nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenameRefusal {
    /// The payload is malformed, another version, or a name is not in shape.
    BadNotice(String),
    /// The payload's workspace id is not the signal's own `from` / `to`.
    Mismatch(String),
    /// The workspace id is bound here only under ANOTHER peer: this peer
    /// may not rename it.
    NotYourWorkspace,
    /// The local database failed.
    Store(String),
}

impl RenameRefusal {
    pub fn code(&self) -> &'static str {
        match self {
            Self::BadNotice(_) => "bad_rename_notice",
            Self::Mismatch(_) => "rename_mismatch",
            Self::NotYourWorkspace => "not_your_workspace",
            Self::Store(_) => "store_error",
        }
    }

    pub fn status(&self) -> &'static str {
        match self {
            Self::BadNotice(_) | Self::Mismatch(_) => "400 Bad Request",
            Self::NotYourWorkspace => "403 Forbidden",
            Self::Store(_) => "500 Internal Server Error",
        }
    }
}

impl std::fmt::Display for RenameRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadNotice(e) => write!(f, "malformed rename notice: {e}"),
            Self::Mismatch(e) => write!(f, "rename notice does not match its envelope: {e}"),
            Self::NotYourWorkspace => {
                write!(f, "that workspace is connected here under another server, not the sender")
            }
            Self::Store(e) => write!(f, "connections store: {e}"),
        }
    }
}

impl std::error::Error for RenameRefusal {}

fn is_handle(s: &str) -> bool {
    s.len() <= HANDLE_MAX && crate::workspace_session_handles::is_address_token(s)
}

fn is_workspace_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= WORKSPACE_ID_MAX
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn workspace_of(addr: &AgentAddress) -> Option<&str> {
    match addr {
        AgentAddress::Agent { workspace, .. } | AgentAddress::Workspace { workspace } => {
            Some(workspace.0.as_str())
        }
        _ => None,
    }
}

/// Decode and check a verified signal's rename notice: shape, version, and
/// that its workspace id is the signal's own `from` and `to` (and, when
/// `from` names an agent, that the name is the new handle).
pub fn check_notice(signal: &AgentSignal) -> Result<RenameNotice, RenameRefusal> {
    let SignalKind::Custom { kind, payload } = &signal.kind else {
        return Err(RenameRefusal::BadNotice("not a custom signal".to_string()));
    };
    if kind != WORKSPACE_RENAMED_KIND {
        return Err(RenameRefusal::BadNotice(format!("kind {kind:?} is not a rename notice")));
    }
    let n: RenameNotice =
        serde_json::from_value(payload.clone()).map_err(|e| RenameRefusal::BadNotice(e.to_string()))?;
    if n.v != RENAME_NOTICE_VERSION {
        return Err(RenameRefusal::BadNotice(format!("unsupported version {}", n.v)));
    }
    if n.seq == 0 {
        return Err(RenameRefusal::BadNotice("seq is missing".to_string()));
    }
    if !is_workspace_id(&n.workspace_id) {
        return Err(RenameRefusal::BadNotice("workspace_id is not an id".to_string()));
    }
    if !is_handle(&n.handle) {
        return Err(RenameRefusal::BadNotice("handle is not a handle".to_string()));
    }
    if !is_handle(&n.previous_handle) {
        return Err(RenameRefusal::BadNotice("previous_handle is not a handle".to_string()));
    }
    if n.display_name.chars().count() > DISPLAY_MAX || n.display_name.chars().any(char::is_control) {
        return Err(RenameRefusal::BadNotice("display_name is too long or has control characters".to_string()));
    }
    if workspace_of(&signal.from) != Some(n.workspace_id.as_str()) {
        return Err(RenameRefusal::Mismatch("the sender workspace is not the renamed workspace".to_string()));
    }
    if let AgentAddress::Agent { name, .. } = &signal.from {
        if !name.eq_ignore_ascii_case(&n.handle) {
            return Err(RenameRefusal::Mismatch("the sender name is not the new handle".to_string()));
        }
    }
    match &signal.to {
        AgentAddress::Workspace { workspace } if workspace.0 == n.workspace_id => {}
        _ => {
            return Err(RenameRefusal::Mismatch(
                "the notice is not addressed to the renamed workspace".to_string(),
            ))
        }
    }
    Ok(n)
}

/// What an accepted notice changed here.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenameApplied {
    /// Connection rows bound to that workspace on that peer.
    pub rows: usize,
    /// Rows whose cached handle / display name / address changed.
    pub updated: usize,
    /// Rows left under their old address because the source workspace
    /// already has a row under the new one (both stay; nothing is deleted).
    pub clashes: usize,
}

/// Receiver: apply a checked notice from the peer `scope` names. Only rows
/// that `scope` owns AND that are bound to `n.workspace_id` change: their
/// cached handle and display name, and their address (`agent`,
/// `remote_addr`) moves to the new handle. The old handle stays reachable
/// because the peer keeps it as an alias of the same workspace (its roster
/// lists it, and its receiver accepts it), and the send gate here decides by
/// workspace id. The `gone` mark (0159) is left as it is.
pub fn apply_to_connections(
    conn: &Connection,
    scope: &RosterPeerScope<'_>,
    n: &RenameNotice,
) -> Result<RenameApplied, RenameRefusal> {
    let rows = WorkspaceRemoteConnection::list_all(conn).map_err(|e| RenameRefusal::Store(e.to_string()))?;
    let bound_to = |r: &WorkspaceRemoteConnection| {
        r.remote_workspace_id.as_deref().map(str::trim) == Some(n.workspace_id.as_str())
    };
    let (mine, others): (Vec<&WorkspaceRemoteConnection>, Vec<&WorkspaceRemoteConnection>) =
        rows.iter().filter(|r| bound_to(*r)).partition(|r| scope.owns_row(&r.host, r.peer_fingerprint.as_deref()));
    if mine.is_empty() {
        if !others.is_empty() {
            return Err(RenameRefusal::NotYourWorkspace);
        }
        return Ok(RenameApplied::default());
    }
    let handle = n.handle.trim().to_ascii_lowercase();
    let display = crate::federation::escape_capped(n.display_name.trim(), crate::federation::PEER_TEXT_CAP);
    let display = (!display.is_empty()).then_some(display);
    let mut out = RenameApplied { rows: mine.len(), ..Default::default() };
    for row in mine {
        let cached_same = row.remote_handle.as_deref() == Some(handle.as_str())
            && row.remote_display_name.as_deref() == display.as_deref();
        if !cached_same {
            conn.execute(
                "UPDATE workspace_remote_connections SET remote_handle = ?1, remote_display_name = ?2 WHERE id = ?3",
                params![handle, display, row.id],
            )
            .map_err(|e| RenameRefusal::Store(e.to_string()))?;
        }
        let mut moved = false;
        if row.agent != handle {
            let new_addr = if row.remote_addr.contains("::") || !row.remote_addr.contains('@') {
                format!("{handle}::{}", row.host)
            } else {
                format!("{handle}@{}", row.host)
            };
            match conn.execute(
                "UPDATE workspace_remote_connections SET agent = ?1, remote_addr = ?2 WHERE id = ?3",
                params![handle, new_addr, row.id],
            ) {
                Ok(_) => moved = true,
                Err(e) if e.to_string().contains("UNIQUE") => {
                    out.clashes += 1;
                    crate::log_debug!(
                        "[federation/rename] row {}: {}::{} -> {handle} clashes with an existing row; kept both",
                        row.id,
                        row.agent,
                        row.host
                    );
                }
                Err(e) => return Err(RenameRefusal::Store(e.to_string())),
            }
        }
        if moved || !cached_same {
            out.updated += 1;
        }
    }
    Ok(out)
}

// ─────────────────────────────────────────────────────────────────────
// Sender: the names each workspace last had
// ─────────────────────────────────────────────────────────────────────

/// A workspace's two names.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceNames {
    pub handle: String,
    pub display_name: String,
}

/// One workspace whose names changed since the last observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameChange {
    pub workspace_id: String,
    pub handle: String,
    pub display_name: String,
    pub previous_handle: String,
    pub previous_display_name: String,
    /// The version the notice carries ([`RenameNotice::seq`]).
    pub seq: u64,
}

/// What [`observe`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObserveOutcome {
    /// First observation: recorded, nothing issued.
    Baseline(usize),
    /// Changes handed to the issuer (accepted ones) and refused by it.
    Observed { issued: Vec<NameChange>, failed: Vec<(NameChange, String)> },
}

const STATE_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct NamesState {
    version: u32,
    /// The last version issued (one counter for every workspace).
    #[serde(default)]
    last_seq: u64,
    #[serde(default)]
    workspaces: BTreeMap<String, WorkspaceNames>,
}

static STATE_LOCK: Mutex<()> = Mutex::new(());

/// `~/.k2/federation/workspace-names.json`.
pub fn state_path() -> PathBuf {
    super::identity::identity_dir().join("workspace-names.json")
}

fn load_state() -> Result<Option<NamesState>, String> {
    let path = state_path();
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let st: NamesState = serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
    if st.version != STATE_VERSION {
        return Err(format!("{} has unknown version {}", path.display(), st.version));
    }
    Ok(Some(st))
}

fn save_state(st: &NamesState) -> Result<(), String> {
    let dir = super::identity::identity_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let path = state_path();
    let tmp = dir.join(format!("workspace-names.json.tmp.{}", uuid::Uuid::new_v4()));
    let json = serde_json::to_vec_pretty(st).map_err(|e| format!("encode names state: {e}"))?;
    fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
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

/// Compare `current` (workspace id → names) with the last recorded names.
/// For each workspace whose handle or display name changed, call `issue`;
/// a change it accepts is recorded, one it refuses keeps the old names so
/// the next observation tries again. New workspaces are recorded without a
/// notice, removed ones are forgotten. The first observation on this box
/// records a baseline and issues nothing.
pub fn observe(
    current: &BTreeMap<String, WorkspaceNames>,
    mut issue: impl FnMut(&NameChange) -> Result<(), String>,
) -> Result<ObserveOutcome, String> {
    let _g = STATE_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let Some(mut st) = load_state()? else {
        save_state(&NamesState { version: STATE_VERSION, last_seq: 0, workspaces: current.clone() })?;
        return Ok(ObserveOutcome::Baseline(current.len()));
    };
    let mut dirty = false;
    let mut issued = Vec::new();
    let mut failed = Vec::new();
    for (id, now) in current {
        let Some(before) = st.workspaces.get(id).cloned() else {
            st.workspaces.insert(id.clone(), now.clone());
            dirty = true;
            continue;
        };
        if &before == now {
            continue;
        }
        // Strictly increasing, and never below the clock: a lost state
        // file can't make a later rename look older to a peer.
        let now_ms = u64::try_from(chrono::Utc::now().timestamp_millis()).unwrap_or(0);
        let seq = st.last_seq.saturating_add(1).max(now_ms);
        st.last_seq = seq;
        let change = NameChange {
            seq,
            workspace_id: id.clone(),
            handle: now.handle.clone(),
            display_name: now.display_name.clone(),
            previous_handle: before.handle.clone(),
            previous_display_name: before.display_name.clone(),
        };
        match issue(&change) {
            Ok(()) => {
                st.workspaces.insert(id.clone(), now.clone());
                dirty = true;
                issued.push(change);
            }
            Err(e) => failed.push((change, e)),
        }
    }
    let before_len = st.workspaces.len();
    st.workspaces.retain(|id, _| current.contains_key(id));
    dirty |= st.workspaces.len() != before_len;
    if dirty {
        save_state(&st)?;
    }
    Ok(ObserveOutcome::Observed { issued, failed })
}

// ─────────────────────────────────────────────────────────────────────
// Receiver: the last version applied per (peer, workspace)
// ─────────────────────────────────────────────────────────────────────

const VERSIONS_VERSION: u32 = 1;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct VersionsState {
    version: u32,
    /// `<peer fingerprint>:<workspace id>` → the last seq applied.
    #[serde(default)]
    applied: BTreeMap<String, u64>,
}

static VERSIONS_LOCK: Mutex<()> = Mutex::new(());

/// `~/.k2/federation/rename-versions.json`.
pub fn versions_path() -> PathBuf {
    super::identity::identity_dir().join("rename-versions.json")
}

/// Held across "is it newer" → apply → record, so two notices for the same
/// workspace can't both pass the check.
pub fn versions_lock() -> std::sync::MutexGuard<'static, ()> {
    VERSIONS_LOCK.lock().unwrap_or_else(|p| p.into_inner())
}

fn version_key(peer_fingerprint: &str, workspace_id: &str) -> String {
    format!("{peer_fingerprint}:{workspace_id}")
}

fn load_versions() -> Result<VersionsState, String> {
    let path = versions_path();
    if !path.exists() {
        return Ok(VersionsState { version: VERSIONS_VERSION, ..Default::default() });
    }
    let raw = fs::read_to_string(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let st: VersionsState = serde_json::from_str(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
    if st.version != VERSIONS_VERSION {
        return Err(format!("{} has unknown version {}", path.display(), st.version));
    }
    Ok(st)
}

/// The last seq applied from `peer_fingerprint` for `workspace_id` (0 =
/// none). Call under [`versions_lock`].
pub fn last_applied(peer_fingerprint: &str, workspace_id: &str) -> Result<u64, String> {
    Ok(load_versions()?.applied.get(&version_key(peer_fingerprint, workspace_id)).copied().unwrap_or(0))
}

/// Record `seq` as applied (kept at the maximum). Call under
/// [`versions_lock`], after the rows changed.
pub fn record_applied(peer_fingerprint: &str, workspace_id: &str, seq: u64) -> Result<(), String> {
    let mut st = load_versions()?;
    let slot = st.applied.entry(version_key(peer_fingerprint, workspace_id)).or_insert(0);
    if seq <= *slot {
        return Ok(());
    }
    *slot = seq;
    let dir = super::identity::identity_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let path = versions_path();
    let tmp = dir.join(format!("rename-versions.json.tmp.{}", uuid::Uuid::new_v4()));
    let json = serde_json::to_vec_pretty(&st).map_err(|e| format!("encode versions: {e}"))?;
    fs::write(&tmp, json).map_err(|e| format!("write {}: {e}", tmp.display()))?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tunnel::test_support::with_temp_home;

    fn names(h: &str, d: &str) -> WorkspaceNames {
        WorkspaceNames { handle: h.into(), display_name: d.into() }
    }

    fn notice() -> RenameNotice {
        RenameNotice {
            v: RENAME_NOTICE_VERSION,
            workspace_id: "ws-1".into(),
            handle: "k5-gardener".into(),
            display_name: "K5 Gardener".into(),
            previous_handle: "k2-gardener".into(),
            previous_display_name: "K2 Gardener".into(),
            seq: 1_760_000_000_000,
        }
    }

    #[test]
    fn first_observation_is_a_baseline_then_changes_are_issued_once() {
        with_temp_home(|| {
            let mut cur = BTreeMap::new();
            cur.insert("ws-1".to_string(), names("k2-gardener", "K2 Gardener"));
            let out = observe(&cur, |_| panic!("a baseline issues nothing")).expect("observe");
            assert_eq!(out, ObserveOutcome::Baseline(1));

            cur.insert("ws-1".to_string(), names("k5-gardener", "K5 Gardener"));
            let mut seen = Vec::new();
            let out = observe(&cur, |c| {
                seen.push(c.clone());
                Ok(())
            })
            .expect("observe");
            let ObserveOutcome::Observed { issued, failed } = out else { panic!("observed") };
            assert_eq!(issued.len(), 1);
            assert!(failed.is_empty());
            assert_eq!(seen[0].previous_handle, "k2-gardener");
            assert_eq!(seen[0].handle, "k5-gardener");
            assert_eq!(seen[0].previous_display_name, "K2 Gardener");
            let first_seq = seen[0].seq;
            assert!(first_seq > 0);

            // A second rename gets a newer version, even in the same ms.
            cur.insert("ws-1".to_string(), names("k6-gardener", "K6 Gardener"));
            observe(&cur, |c| {
                seen.push(c.clone());
                Ok(())
            })
            .expect("observe");
            assert!(seen[1].seq > first_seq, "{seen:?}");
            assert_eq!(seen[1].previous_handle, "k5-gardener");

            // Nothing changed since: nothing issued.
            observe(&cur, |_| panic!("no change, no notice")).expect("observe");
        });
    }

    #[test]
    fn a_refused_issue_is_tried_again_next_time() {
        with_temp_home(|| {
            let mut cur = BTreeMap::new();
            cur.insert("ws-1".to_string(), names("a", "A"));
            observe(&cur, |_| Ok(())).expect("baseline");
            cur.insert("ws-1".to_string(), names("b", "B"));
            let out = observe(&cur, |_| Err("disk full".to_string())).expect("observe");
            let ObserveOutcome::Observed { issued, failed } = out else { panic!("observed") };
            assert!(issued.is_empty());
            assert_eq!(failed.len(), 1);
            let mut again = 0;
            observe(&cur, |c| {
                assert_eq!(c.previous_handle, "a", "the old names were kept");
                again += 1;
                Ok(())
            })
            .expect("observe");
            assert_eq!(again, 1);
        });
    }

    #[test]
    fn check_notice_binds_the_payload_to_its_envelope() {
        let n = notice();
        assert_eq!(check_notice(&n.signal()).expect("ok"), n);

        // The payload names another workspace than the signal's from/to.
        let mut s = n.signal();
        s.from = AgentAddress::Agent { workspace: WorkspaceId("ws-2".into()), name: "k5-gardener".into() };
        assert_eq!(check_notice(&s).expect_err("from").code(), "rename_mismatch");
        let mut s = n.signal();
        s.to = AgentAddress::Workspace { workspace: WorkspaceId("ws-2".into()) };
        assert_eq!(check_notice(&s).expect_err("to").code(), "rename_mismatch");
        let mut s = n.signal();
        s.to = AgentAddress::Agent { workspace: WorkspaceId("ws-1".into()), name: "bob".into() };
        assert_eq!(check_notice(&s).expect_err("to agent").code(), "rename_mismatch");
        let mut s = n.signal();
        s.from = AgentAddress::Agent { workspace: WorkspaceId("ws-1".into()), name: "someone-else".into() };
        assert_eq!(check_notice(&s).expect_err("from name").code(), "rename_mismatch");

        // Names out of shape.
        for bad in ["K5 Gardener", "a/b", "", "x::y"] {
            let mut m = n.clone();
            m.handle = bad.into();
            let mut s = m.signal();
            if let AgentAddress::Agent { name, .. } = &mut s.from {
                *name = bad.into();
            }
            assert_eq!(check_notice(&s).expect_err(bad).code(), "bad_rename_notice", "{bad:?}");
        }
        let mut m = n.clone();
        m.display_name = "evil\u{1b}[2J".into();
        assert_eq!(check_notice(&m.signal()).expect_err("ctl").code(), "bad_rename_notice");
        let mut m = n.clone();
        m.seq = 0;
        assert_eq!(check_notice(&m.signal()).expect_err("seq").code(), "bad_rename_notice");
        let mut m = n.clone();
        m.v = 2;
        assert_eq!(check_notice(&m.signal()).expect_err("v").code(), "bad_rename_notice");
    }
}
